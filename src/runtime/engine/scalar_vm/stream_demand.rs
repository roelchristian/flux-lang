//! Source-owned linear stream terminal and its shared stage adapter.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::{executable::StreamSite, CoreOp},
    hir_eval::streams::{CollectCursor, CollectStep},
};

pub(super) fn stream_step(step: CollectStep, backend: ExecutionBackend) -> R<NativeStep> {
    Ok(match step {
        CollectStep::Done(value) => NativeStep::Done(value),
        CollectStep::Call { argument, pending } => {
            let (callback, signature, span) = pending.callback()?;
            let request = NativeRequest::checked(callback, signature, argument, span, backend)?;
            NativeStep::Call(request, NativePending::Stream(pending))
        }
    })
}

impl Machine<'_> {
    #[inline(never)]
    pub(super) fn stream_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: StreamSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified stream call origin"))?;
        eval.record(Event::DirectValueBuffer);
        eval.record(Event::NucleusStreamCall);
        if site.operation != CoreOp::StreamCollect {
            if let Some(owner) = site.callback {
                let (Some(f), Some(&id)) = (args.iter().next(), call.operands().first()) else {
                    return Err(invariant(span, "missing verified stream callback operand"));
                };
                if self.native_callback(f, &eval.p.node(id).ty, span)? != owner {
                    return Err(invariant(span, "stream constructor has a foreign callback"));
                }
            }
            let value =
                eval.invoke_kernel_call(site.origin, &call, self.active.env, args.into_vec())?;
            return self.put(dest, value, span);
        }

        let destination = self
            .image
            .code
            .stream_return_site(self.active.function, at, site)
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified stream collect return owner"))?;
        let CallArgs::Unary([V::Stream(plan)]) = args else {
            return Err(invariant(span, "verified collect lost its stream operand"));
        };
        // The ordinary native invocation charges the terminal before opening
        // a cursor. The whole immutable plan is checked before the first pull.
        eval.tick(span)?;
        let mut expected = site.stored.then_some(site.callback);
        let reader = CollectCursor::open(&plan, eval, span, |callback| {
            if let Some((f, ty, at)) = callback {
                let owner = self.native_callback(f, ty, at)?;
                if site.stored && expected.take() != Some(Some(owner)) {
                    return Err(invariant(at, "stored stream reaches a foreign callback"));
                }
            } else if matches!(expected, Some(Some(_))) {
                return Err(invariant(span, "stored stream lost its verified callback"));
            }
            Ok(())
        })?;
        eval.record(Event::VmOwnedStreamCollect);
        let step = stream_step(reader.step(eval)?, eval.backend)?;
        self.advance_native(eval, destination, NativeFamily::Stream, step, None, span)
    }
}
#[cfg(test)]
mod tests;
