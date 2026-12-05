//! The callback runs between field lookup and immutable record reconstruction.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{hir::executable::RecordUpdateSite, hir_eval::records::RecordUpdate};

impl Machine<'_> {
    pub(super) fn record_update_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: RecordUpdateSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified record update origin"))?;
        let [_, callback_source, _] = call.operands() else {
            return Err(invariant(span, "invalid record update arity"));
        };
        let CallArgs::Owned(args) = args else {
            return Err(invariant(span, "verified record update lost its operands"));
        };
        let [lens, callback, row]: [V; 3] = args
            .try_into()
            .map_err(|_| invariant(span, "invalid verified record update operands"))?;
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::RecordUpdate(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified record update destination"))?;

        eval.tick(span)?;
        eval.record(Event::VmOwnedRecordUpdate);
        let next = match RecordUpdate::prepare(&lens, &row, site.optional, eval, span)? {
            Some((focus, update)) => {
                let signature = eval.type_at(&eval.p.node(*callback_source).ty, self.active.env);
                let request =
                    NativeRequest::checked(&callback, &signature, focus, span, eval.backend)?;
                NativeStep::Call(request, NativePending::RecordUpdate(update, span))
            }
            None => NativeStep::Done(V::Optional(None)),
        };
        self.advance_native(
            eval,
            destination,
            NativeFamily::RecordUpdate,
            next,
            None,
            span,
        )
    }
}
