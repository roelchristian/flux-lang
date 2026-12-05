//! Resume stable first-row selection after each VM-owned key callback.
use super::super::{call_args::CallArgs, type_heap_bytes};
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::DistinctBySite,
    hir_eval::{relational::grouping::DistinctRows, resources, value::collection},
};

pub(super) struct DistinctByPending {
    rows: DistinctRows,
    selector: V,
    signature: Type,
    awaiting: V,
    span: Span,
    _memory: resources::MemoryReservation,
}

impl DistinctByPending {
    pub(super) fn accept(mut self: Box<Self>, eval: &mut Eval<'_>, key: V) -> R<NativeStep> {
        self.rows
            .accept(std::mem::replace(&mut self.awaiting, V::Unit), key)?;
        let Some(row) = self.rows.next()? else {
            return Ok(NativeStep::Done(self.rows.finish()));
        };
        let request = NativeRequest::checked(
            &self.selector,
            &self.signature,
            row.clone(),
            self.span,
            eval.backend,
        )?;
        self.awaiting = row;
        Ok(NativeStep::Call(request, NativePending::DistinctBy(self)))
    }
}

impl Machine<'_> {
    pub(super) fn distinct_by_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: DistinctBySite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == CoreOp::DistinctBy && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified distinct-by origin"))?;
        let [key, _] = call.operands() else {
            return Err(invariant(span, "verified distinct-by arity changed"));
        };
        let CallArgs::Binary([selector, source]) = args else {
            return Err(invariant(span, "verified distinct-by lost its operands"));
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::DistinctBy(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified distinct-by destination"))?;

        eval.tick(span)?;
        eval.record(Event::VmOwnedDistinctBy);
        let mut rows = DistinctRows::new(collection(source, span)?, span)?;
        let next = if let Some(row) = rows.next()? {
            let signature = eval.type_at(&eval.p.node(*key).ty, self.active.env);
            let bytes = type_heap_bytes(&signature)
                .map_err(|why| error(span, why))?
                .checked_add(size_of::<DistinctByPending>())
                .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))?;
            let memory = resources::reserve(bytes).map_err(|why| error(span, why))?;
            let request =
                NativeRequest::checked(&selector, &signature, row.clone(), span, eval.backend)?;
            NativeStep::Call(
                request,
                NativePending::DistinctBy(Box::new(DistinctByPending {
                    rows,
                    selector,
                    signature,
                    awaiting: row,
                    span,
                    _memory: memory,
                })),
            )
        } else {
            NativeStep::Done(rows.finish())
        };
        self.advance_native(
            eval,
            destination,
            NativeFamily::DistinctBy,
            next,
            None,
            span,
        )
    }
}
