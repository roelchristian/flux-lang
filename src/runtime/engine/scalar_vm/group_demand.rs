//! Drive the shared partition and aggregation buffers on the checked return stack.
use super::{
    native_demand::{
        retain_native_storage, NativeFamily, NativePending, NativeRequest, NativeStep,
    },
    *,
};
use crate::{
    hir::{executable::GroupSite, TableSchema},
    hir_eval::{
        engine::{call_args::CallArgs, type_heap_bytes},
        relational::grouping::{
            AggregateGroup, AggregateSummaries, PartitionKeys, PartitionStart, PartitionedRows,
        },
        resources,
        value::collection,
        Collection,
    },
};

enum Work {
    Keys(PartitionKeys),
    Rows(AggregateSummaries),
    Prefix(AggregateSummaries, AggregateGroup),
    Keyed(AggregateSummaries, V),
}

enum Progress {
    Done(V),
    Call(NativeRequest),
}

pub(super) struct Summarizer {
    pub(super) callback: V,
    pub(super) signature: Type,
    pub(super) target: Rc<TableSchema>,
    pub(super) mode: SummaryMode,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum SummaryMode {
    Keyed,
    Curried,
    VerifiedCurried,
}

struct State {
    key: (V, Type),
    summary: Option<Summarizer>,
    work: Option<Work>,
    span: Span,
    _eager_source: Option<Collection>,
}

impl State {
    fn group(&mut self, mut groups: AggregateSummaries, eval: &Eval<'_>) -> R<Progress> {
        let summary = self.summary.as_ref().expect("checked grouping summary");
        let Some((key, group)) = groups.next() else {
            return Ok(Progress::Done(groups.finish()));
        };
        let (argument, work) = if summary.mode == SummaryMode::Keyed {
            (groups.table(group), Work::Keyed(groups, key))
        } else {
            (key, Work::Prefix(groups, group))
        };
        let request = NativeRequest::checked(
            &summary.callback,
            &summary.signature,
            argument,
            self.span,
            eval.backend,
        )?;
        self.work = Some(work);
        Ok(Progress::Call(request))
    }

    fn partitioned(&mut self, rows: PartitionedRows, eval: &Eval<'_>) -> R<Progress> {
        if let Some(summary) = &self.summary {
            self.group(rows.summaries(summary.target.clone(), self.span)?, eval)
        } else {
            Ok(Progress::Done(rows.dictionary(self.span)?))
        }
    }

    fn key(&mut self, keys: PartitionKeys, eval: &Eval<'_>) -> R<Progress> {
        if let Some(row) = keys.next()? {
            let request =
                NativeRequest::checked(&self.key.0, &self.key.1, row, self.span, eval.backend)?;
            self.work = Some(Work::Keys(keys));
            Ok(Progress::Call(request))
        } else {
            self.partitioned(keys.finish()?, eval)
        }
    }

    fn accept(&mut self, eval: &Eval<'_>, value: V) -> R<Progress> {
        match self.work.take().expect("live grouping return") {
            Work::Keys(mut keys) => {
                keys.accept(value)?;
                self.key(keys, eval)
            }
            Work::Rows(mut groups) => {
                groups.accept(value);
                self.group(groups, eval)
            }
            Work::Keyed(mut groups, key) => {
                groups.accept_keyed(key, value, self.span)?;
                self.group(groups, eval)
            }
            Work::Prefix(groups, group) => {
                let summary = self.summary.as_ref().expect("checked grouping summary");
                let Type::Fun(_, residual) = &summary.signature else {
                    return Err(invariant(
                        self.span,
                        "aggregate summary lost its residual signature",
                    ));
                };
                let request = NativeRequest::checked(
                    &value,
                    residual,
                    groups.table(group),
                    self.span,
                    eval.backend,
                )?;
                self.work = Some(Work::Rows(groups));
                Ok(Progress::Call(request))
            }
        }
    }

    fn retained_bytes(&self) -> R<usize> {
        let invalid = |why| error(self.span, why);
        std::iter::once(&self.key.1)
            .chain(self.summary.iter().map(|summary| &summary.signature))
            .try_fold(size_of::<Self>(), |total, ty| {
                let bytes = type_heap_bytes(ty).map_err(invalid)?;
                total
                    .checked_add(bytes)
                    .ok_or_else(|| invalid(resources::TRACKED_MEMORY_LIMIT))
            })
    }
}

pub(super) enum GroupStep {
    Done(V),
    Call(NativeRequest, GroupPending),
}

impl From<GroupStep> for NativeStep {
    fn from(step: GroupStep) -> Self {
        match step {
            GroupStep::Done(value) => Self::Done(value),
            GroupStep::Call(request, pending) => Self::Call(request, NativePending::Group(pending)),
        }
    }
}

pub(super) struct GroupPending {
    state: Box<State>,
    _memory: resources::MemoryReservation,
}

impl GroupPending {
    pub(super) fn curried_summary_signature(&self) -> Option<(&Type, Span)> {
        let summary = self.state.summary.as_ref()?;
        let Type::Fun(_, residual) = &summary.signature else {
            return None;
        };
        (summary.mode == SummaryMode::VerifiedCurried
            && matches!(&self.state.work, Some(Work::Prefix(..))))
        .then_some((residual.as_ref(), self.state.span))
    }

    pub(super) fn start(
        eval: &mut Eval<'_>,
        key: (V, Type),
        summary: Option<Summarizer>,
        source: Collection,
        eager: bool,
        argument_storage: Option<resources::MemoryReservation>,
        span: Span,
    ) -> R<GroupStep> {
        let partition = PartitionKeys::start(eval, &key.0, &source, span)?;
        let mut state = State {
            key,
            summary,
            work: None,
            span,
            // Eager grouping's source remains live through publication. Query
            // partitioning releases its source as soon as the views are built.
            _eager_source: eager.then_some(source),
        };
        let progress = match partition {
            PartitionStart::Keys(keys) => state.key(keys, eval)?,
            PartitionStart::Ready(rows) => state.partitioned(rows, eval)?,
        };
        match progress {
            Progress::Done(value) => Ok(GroupStep::Done(value)),
            Progress::Call(request) => {
                let bytes = if argument_storage.is_some() {
                    size_of::<State>()
                } else {
                    state.retained_bytes()?
                };
                let memory = retain_native_storage(bytes, argument_storage, span)?;
                Ok(GroupStep::Call(
                    request,
                    Self {
                        state: Box::new(state),
                        _memory: memory,
                    },
                ))
            }
        }
    }

    pub(super) fn accept(mut self, eval: &Eval<'_>, value: V) -> R<GroupStep> {
        Ok(match self.state.accept(eval, value)? {
            Progress::Done(value) => GroupStep::Done(value),
            Progress::Call(request) => GroupStep::Call(request, self),
        })
    }
}

impl Machine<'_> {
    pub(super) fn group_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: GroupSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified grouping origin"))?;
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Group(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified grouping destination"))?;
        let types = CallArgs::from_exact(
            call.operands()
                .iter()
                .map(|&operand| eval.type_at(&eval.p.node(operand).ty, self.active.env)),
        );
        let output = eval.type_at(call.result(), self.active.env);
        let step = prepare_group(eval, site.operation, args, types, &output, None, span)?;
        self.advance_native(eval, destination, NativeFamily::Group, step, None, span)
    }
}

pub(super) fn prepare_group(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    args: CallArgs<V>,
    types: CallArgs<Type>,
    output: &Type,
    argument_storage: Option<resources::MemoryReservation>,
    span: Span,
) -> R<NativeStep> {
    eval.tick(span)?;
    eval.record(Event::VmOwnedGroup);
    let source = collection(args.last().expect("verified group source").clone(), span)?;
    let mut operands = args.into_iter().zip(types);
    let key = operands.next().expect("verified group key");
    let summary = if operation == CoreOp::Group {
        None
    } else {
        let (callback, signature) = operands.next().expect("verified group summary");
        Some(Summarizer {
            callback,
            signature,
            target: eval
                .p
                .instance_schema(output)
                .ok_or_else(|| invariant(span, "grouped result lost its checked output layout"))?,
            mode: if operation == CoreOp::GroupedReduce {
                SummaryMode::Keyed
            } else {
                SummaryMode::Curried
            },
        })
    };
    GroupPending::start(eval, key, summary, source, true, argument_storage, span).map(Into::into)
}
