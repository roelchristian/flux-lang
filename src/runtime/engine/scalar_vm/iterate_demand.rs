//! Counted iteration returns each accumulator through the native scheduler.
use super::super::{call_args::CallArgs, type_heap_bytes};
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::IterateSite,
    hir_eval::{resources, wide},
};

pub(super) struct IteratePending {
    remaining: usize,
    callback: V,
    signature: Type,
    signature_storage: Option<resources::MemoryReservation>,
    span: Span,
}

impl IteratePending {
    pub(super) fn advance(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        if self.remaining == 0 {
            return Ok(NativeStep::Done(value));
        }
        eval.tick(self.span)?;
        if self.signature_storage.is_none() {
            let failure = |why| error(self.span, why);
            let bytes = type_heap_bytes(&self.signature).map_err(failure)?;
            self.signature_storage = Some(resources::reserve(bytes).map_err(failure)?);
        }
        self.remaining -= 1;
        let request = NativeRequest::checked(
            &self.callback,
            &self.signature,
            value,
            self.span,
            eval.backend,
        )?;
        Ok(NativeStep::Call(request, NativePending::Iterate(self)))
    }
}

impl Machine<'_> {
    pub(super) fn iterate_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: IterateSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified iteration");
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == CoreOp::Iterate && call.span() == span)
            .ok_or_else(invalid)?;
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Iterate(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        let [count, callback, seed]: [V; 3] = args.into_vec().try_into().map_err(|_| invalid())?;
        eval.tick(span)?;
        let remaining = wide::iteration_count(&count).map_err(|why| error(span, why))?;
        eval.record(Event::VmOwnedIterate);
        let step = if remaining == 0 {
            NativeStep::Done(seed)
        } else {
            let item = Box::new(eval.type_at(call.result(), self.active.env));
            IteratePending {
                remaining,
                callback,
                signature: Type::Fun(item.clone(), item),
                signature_storage: None,
                span,
            }
            .advance(eval, seed)?
        };
        self.advance_native(eval, destination, NativeFamily::Iterate, step, None, span)
    }
}
