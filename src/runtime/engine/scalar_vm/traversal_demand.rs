//! Collect narrow Optional/Result traversals by returning to the same native
//! demand packet as stream and query. A typed stop is ordinary data.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::TraversalSite,
    hir_eval::combinators::{PartialPending, PartialSequence, PartialStep},
};

struct Callback {
    value: V,
    signature: Type,
    span: Span,
}

pub(super) struct TraversalPending {
    prefix: PartialPending,
    callback: Callback,
}

impl TraversalPending {
    pub(super) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let next = self.prefix.accept(eval, value)?;
        step(next, self.callback, eval.backend)
    }
}

fn step(next: PartialStep, callback: Callback, backend: ExecutionBackend) -> R<NativeStep> {
    Ok(match next {
        PartialStep::Done(value) => NativeStep::Done(value),
        PartialStep::Call(argument, prefix) => {
            let request = NativeRequest::checked(
                &callback.value,
                &callback.signature,
                argument,
                callback.span,
                backend,
            )?;
            NativeStep::Call(
                request,
                NativePending::Traversal(TraversalPending { prefix, callback }),
            )
        }
    })
}

impl Machine<'_> {
    #[inline(never)]
    pub(super) fn traverse_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: TraversalSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified traversal call origin"))?;
        let [callback, _] = call.operands() else {
            return Err(invariant(span, "verified traversal origin has no callback"));
        };
        let CallArgs::Binary([value, V::Sequence(source)]) = args else {
            return Err(invariant(span, "verified traversal has no strict sequence"));
        };
        let signature = &eval.p.node(*callback).ty;
        if self.native_callback(&value, signature, span)? != site.callback {
            return Err(invariant(span, "verified traversal has a foreign callback"));
        }
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Traversal(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified traversal return owner"))?;
        // The canonical combinator ticks after both operands, then the cursor
        // charges each requested leaf before the callback. Empty input still
        // incurs the initial call, but has no callback activation.
        eval.tick(span)?;
        eval.record(Event::VmOwnedTraversal);
        let next = PartialSequence::open(site.operation, source, span)?.step(eval)?;
        let next = step(
            next,
            Callback {
                value,
                signature: signature.clone(),
                span,
            },
            eval.backend,
        )?;
        self.advance_native(eval, destination, NativeFamily::Traversal, next, None, span)
    }
}

#[cfg(test)]
mod tests;
