//! Resume eager table reshaping after each verified callback return.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::{executable::TableReshapeSite, TableSchema},
    hir_eval::{relational::window, resources, Table},
};
use std::rc::Rc;

pub(super) struct ReshapePending {
    source: Rc<Table>,
    target: Rc<TableSchema>,
    rows: window::Rows,
    callback: V,
    signature: Type,
    signature_storage: Option<resources::MemoryReservation>,
    active_row: Option<V>,
    next: usize,
    unpivot: bool,
    span: Span,
}

impl ReshapePending {
    fn step(mut self, eval: &mut Eval<'_>) -> R<NativeStep> {
        if self.next == self.source.len() {
            return Ok(NativeStep::Done(self.rows.finish(self.target)));
        }
        let row = self
            .source
            .get_tracked(self.next, self.span)?
            .ok_or_else(|| invariant(self.span, "checked reshape lost its source row"))?;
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
            row.clone(),
            self.span,
            eval.backend,
        )?;
        self.active_row = Some(row);
        Ok(NativeStep::Call(request, NativePending::TableReshape(self)))
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let row = self
            .active_row
            .take()
            .ok_or_else(|| invariant(self.span, "reshape returned without a source row"))?;
        self.rows
            .append_expansion(self.unpivot, &row, value, eval, self.span)?;
        drop(row);
        self.step(eval)
    }
}

impl Machine<'_> {
    pub(super) fn table_reshape_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: TableReshapeSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified table reshape origin"))?;
        let [callback, table] = call.operands() else {
            return Err(invariant(span, "invalid verified table reshape arity"));
        };
        let CallArgs::Binary([callback_value, source]) = args else {
            return Err(invariant(span, "verified table reshape lost its operands"));
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::TableReshape(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified table reshape destination"))?;

        eval.tick(span)?;
        let table_type = eval.type_at(&eval.p.node(*table).ty, self.active.env);
        window::table(&source, &table_type, span)?;
        let V::Table(source) = source else {
            return Err(invariant(span, "verified reshape lost its checked table"));
        };
        let target = crate::hir_eval::layout(call.schema(), span)?;
        eval.record(Event::VmOwnedTableReshape);
        let next = ReshapePending {
            source,
            target,
            rows: window::Rows::new(),
            callback: callback_value,
            signature: eval.type_at(&eval.p.node(*callback).ty, self.active.env),
            signature_storage: None,
            active_row: None,
            next: 0,
            unpivot: site.operation == CoreOp::TableUnpivot,
            span,
        }
        .step(eval)?;
        self.advance_native(
            eval,
            destination,
            NativeFamily::TableReshape,
            next,
            None,
            span,
        )
    }
}
