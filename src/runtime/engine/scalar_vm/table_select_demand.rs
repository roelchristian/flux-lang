//! Checked row construction for eager and deferred table projection.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::hir::executable::TableSelectSite;
use crate::{
    hir::{Span, TableSchema},
    hir_eval::{
        error, invariant, relations,
        resources::{self, SharedValues, TrackedVec},
        Eval, Table, R, V,
    },
    types::Type,
};
use std::rc::Rc;

pub(super) enum ProjectStep {
    Done(V),
    Call(NativeRequest, ProjectPending),
}

impl From<ProjectStep> for NativeStep {
    fn from(step: ProjectStep) -> Self {
        match step {
            ProjectStep::Done(value) => Self::Done(value),
            ProjectStep::Call(request, pending) => {
                Self::Call(request, NativePending::TableSelect(pending))
            }
        }
    }
}

pub(super) struct ProjectPending {
    source: Rc<Table>,
    target: Rc<TableSchema>,
    output: TrackedVec<V>,
    callback: V,
    signature: Type,
    signature_storage: Option<resources::MemoryReservation>,
    next: usize,
    span: Span,
}

impl ProjectPending {
    pub(super) fn start(
        eval: &mut Eval<'_>,
        callback: V,
        (signature, signature_storage): (Type, Option<resources::MemoryReservation>),
        source: V,
        target: Rc<TableSchema>,
        span: Span,
    ) -> R<ProjectStep> {
        let V::Table(source) = source else {
            return Err(invariant(span, "query projection lost its checked table"));
        };
        let output = TrackedVec::try_with_capacity(source.len()).map_err(|why| error(span, why))?;
        Self {
            source,
            target,
            output,
            callback,
            signature,
            signature_storage,
            next: 0,
            span,
        }
        .step(eval)
    }

    fn step(mut self, eval: &mut Eval<'_>) -> R<ProjectStep> {
        if self.next == self.source.len() {
            return Ok(ProjectStep::Done(Table::try_from_rows(
                SharedValues::from_tracked(self.output),
                self.target,
                self.span,
            )?));
        }
        let row = self
            .source
            .get_tracked(self.next, self.span)?
            .ok_or_else(|| invariant(self.span, "checked query projection lost its row"))?;
        self.next += 1;
        if self.signature_storage.is_none() {
            let bytes = crate::hir_eval::engine::type_heap_bytes(&self.signature)
                .map_err(|why| error(self.span, why))?;
            self.signature_storage =
                Some(resources::reserve(bytes).map_err(|why| error(self.span, why))?);
        }
        let request = NativeRequest::checked(
            &self.callback,
            &self.signature,
            row,
            self.span,
            eval.backend,
        )?;
        Ok(ProjectStep::Call(request, self))
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, row: V) -> R<ProjectStep> {
        if !relations::fits(&row, &self.target) {
            return Err(invariant(
                self.span,
                "df.select result disagrees with its checked schema",
            ));
        }
        self.output
            .try_push(row)
            .map_err(|why| error(self.span, why))?;
        self.step(eval)
    }
}

impl Machine<'_> {
    pub(super) fn table_select_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: TableSelectSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == CoreOp::TableSelect && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified table projection origin"))?;
        let [callback, _] = call.operands() else {
            return Err(invariant(span, "invalid verified table projection arity"));
        };
        let CallArgs::Binary([mapper, source]) = args else {
            return Err(invariant(
                span,
                "verified table projection lost its operands",
            ));
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::TableSelect(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified table projection destination"))?;

        let next = prepare_table_select(
            eval,
            (mapper, source),
            |eval| {
                let output = eval.type_at(call.result(), self.active.env);
                eval.p
                    .instance_schema(&output)
                    .or_else(|| call.schema().cloned())
            },
            |eval| {
                (
                    eval.type_at(&eval.p.node(*callback).ty, self.active.env),
                    None,
                )
            },
            span,
        )?;
        self.advance_native(
            eval,
            destination,
            NativeFamily::TableSelect,
            next,
            None,
            span,
        )
    }
}

pub(super) fn prepare_table_select(
    eval: &mut Eval<'_>,
    (mapper, source): (V, V),
    layout: impl FnOnce(&Eval<'_>) -> Option<Rc<TableSchema>>,
    signature: impl FnOnce(&Eval<'_>) -> (Type, Option<resources::MemoryReservation>),
    span: Span,
) -> R<NativeStep> {
    let V::Table(table) = &source else {
        return Err(invariant(span, "verified table projection lost its table"));
    };
    eval.tick(span)?;
    eval.record(Event::VmOwnedTableSelect);
    let target = layout(eval)
        .ok_or_else(|| invariant(span, "table projection lost its checked output layout"))?;
    if let Some(result) = crate::hir_eval::relational::project(eval, &mapper, table, &target, span)
    {
        return result.map(NativeStep::Done);
    }
    let signature = signature(eval);
    ProjectPending::start(eval, mapper, signature, source, target, span).map(Into::into)
}
