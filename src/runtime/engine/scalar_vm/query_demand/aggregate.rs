//! Drive the shared grouping kernel without recursively applying callbacks.
use super::{NativeRequest, RowPending, RowStep};
use crate::{
    hir::{Span, TableSchema},
    hir_eval::{
        engine::type_heap_bytes,
        error, invariant,
        relational::grouping::{AggregateGroup, AggregateKeys, AggregateStart, AggregateSummaries},
        resources, Eval, R, V,
    },
    types::Type,
};
use std::rc::Rc;

enum Work {
    Keys(AggregateKeys),
    Summaries(AggregateSummaries),
    Prefix(AggregateSummaries, AggregateGroup),
}

enum Progress {
    Done(V),
    Call(NativeRequest),
}

struct State {
    key: (V, Type),
    summary: (V, Type),
    work: Option<Work>,
    span: Span,
}

impl State {
    fn next(&mut self, eval: &mut Eval<'_>) -> R<Progress> {
        let mut summaries = match self.work.take().expect("live aggregate") {
            Work::Keys(keys) => {
                if let Some(row) = keys.next()? {
                    let request = NativeRequest::checked(
                        &self.key.0,
                        &self.key.1,
                        row,
                        self.span,
                        eval.backend,
                    )?;
                    self.work = Some(Work::Keys(keys));
                    return Ok(Progress::Call(request));
                }
                keys.finish()?
            }
            Work::Summaries(summaries) => summaries,
            Work::Prefix(..) => {
                return Err(invariant(self.span, "aggregate prefix has not returned"))
            }
        };
        let Some((key, group)) = summaries.next() else {
            return Ok(Progress::Done(summaries.finish()));
        };
        let request = NativeRequest::checked(
            &self.summary.0,
            &self.summary.1,
            key,
            self.span,
            eval.backend,
        )?;
        self.work = Some(Work::Prefix(summaries, group));
        Ok(Progress::Call(request))
    }

    fn accept(&mut self, eval: &mut Eval<'_>, value: V) -> R<Progress> {
        match self.work.take().expect("live aggregate return") {
            Work::Keys(mut keys) => {
                keys.accept(value)?;
                self.work = Some(Work::Keys(keys));
            }
            Work::Summaries(mut summaries) => {
                summaries.accept(value);
                self.work = Some(Work::Summaries(summaries));
            }
            Work::Prefix(summaries, group) => {
                let Type::Fun(_, residual) = &self.summary.1 else {
                    return Err(invariant(
                        self.span,
                        "aggregate summary lost its residual signature",
                    ));
                };
                let request = NativeRequest::checked(
                    &value,
                    residual,
                    summaries.table(group),
                    self.span,
                    eval.backend,
                )?;
                self.work = Some(Work::Summaries(summaries));
                return Ok(Progress::Call(request));
            }
        }
        self.next(eval)
    }
}

pub(super) struct AggregatePending {
    state: Box<State>,
    _memory: resources::MemoryReservation,
}

impl AggregatePending {
    pub(super) fn start(
        eval: &mut Eval<'_>,
        key: (V, Type),
        summary: (V, Type),
        source: V,
        target: Rc<TableSchema>,
        span: Span,
    ) -> R<RowStep> {
        let V::Table(source) = source else {
            return Err(invariant(span, "query aggregate lost its checked table"));
        };
        let work = match AggregateKeys::start(eval, &key.0, source, target, span)? {
            AggregateStart::Keys(keys) => Work::Keys(keys),
            AggregateStart::Summaries(summaries) => Work::Summaries(summaries),
        };
        let mut state = State {
            key,
            summary,
            work: Some(work),
            span,
        };
        match state.next(eval)? {
            Progress::Done(value) => Ok(RowStep::Done(value)),
            Progress::Call(request) => {
                let invalid = |why| error(span, why);
                let key = type_heap_bytes(&state.key.1).map_err(invalid)?;
                let summary = type_heap_bytes(&state.summary.1).map_err(invalid)?;
                let size = size_of::<State>()
                    .checked_add(key)
                    .and_then(|size| size.checked_add(summary))
                    .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))?;
                let memory = resources::reserve(size).map_err(invalid)?;
                Ok(RowStep::Call(
                    request,
                    RowPending::Aggregate(Self {
                        state: Box::new(state),
                        _memory: memory,
                    }),
                ))
            }
        }
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<RowStep> {
        Ok(match self.state.accept(eval, value)? {
            Progress::Done(value) => RowStep::Done(value),
            Progress::Call(request) => RowStep::Call(request, RowPending::Aggregate(self)),
        })
    }
}
