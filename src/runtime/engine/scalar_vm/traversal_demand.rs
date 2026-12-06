//! Collect narrow Optional/Result traversals by returning to the same native
//! demand packet as stream and query. A typed stop is ordinary data.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{CallbackSignature, NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::TraversalSite,
    hir_eval::{
        combinators::{PartialPending, PartialSequence, PartialStep, SequenceChoices},
        resources::SharedValues,
    },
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

struct SequenceCallback {
    value: V,
    signature: CallbackSignature,
    span: Span,
}

enum SequenceTraversalStage {
    Partial(PartialPending),
    Choices {
        source: SharedValues<V>,
        prefix: SequenceChoices,
        next: usize,
    },
}

pub(super) struct SequenceTraversalPending {
    callback: SequenceCallback,
    stage: SequenceTraversalStage,
}

// Keep the return envelope's original billing independent of the type
// witness carried by an indirect traversal.
#[allow(dead_code)]
pub(super) struct OriginalSequenceTraversalLayout {
    callback: OriginalSequenceCallbackLayout,
    stage: SequenceTraversalStage,
}

#[allow(dead_code)]
struct OriginalSequenceCallbackLayout {
    value: V,
    origin: ExprId,
    env: usize,
    span: Span,
}

impl SequenceTraversalPending {
    pub(super) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        match self.stage {
            SequenceTraversalStage::Partial(prefix) => {
                let next = prefix.accept(eval, value)?;
                self.callback.partial(eval, next)
            }
            SequenceTraversalStage::Choices {
                source,
                mut prefix,
                next,
            } => {
                if let Some(empty) = prefix.accept(value, self.callback.span)? {
                    return Ok(NativeStep::Done(empty));
                }
                self.callback.choices(eval, source, prefix, next)
            }
        }
    }
}

impl SequenceCallback {
    fn request(self, eval: &Eval<'_>, argument: V, stage: SequenceTraversalStage) -> R<NativeStep> {
        let request = {
            let signature = self.signature.resolve(eval);
            NativeRequest::checked(&self.value, &signature, argument, self.span, eval.backend)?
        };
        Ok(NativeStep::Call(
            request,
            NativePending::SequenceTraversal(SequenceTraversalPending {
                callback: self,
                stage,
            }),
        ))
    }

    fn partial(self, eval: &Eval<'_>, next: PartialStep) -> R<NativeStep> {
        match next {
            PartialStep::Done(value) => Ok(NativeStep::Done(value)),
            PartialStep::Call(argument, prefix) => {
                self.request(eval, argument, SequenceTraversalStage::Partial(prefix))
            }
        }
    }

    fn choices(
        self,
        eval: &mut Eval<'_>,
        source: SharedValues<V>,
        prefix: SequenceChoices,
        next: usize,
    ) -> R<NativeStep> {
        let Some(value) = source.get(next) else {
            return prefix.finish(eval, self.span).map(NativeStep::Done);
        };
        eval.tick(self.span)?;
        self.request(
            eval,
            value.clone(),
            SequenceTraversalStage::Choices {
                source,
                prefix,
                next: next + 1,
            },
        )
    }
}

impl Machine<'_> {
    pub(super) fn sequence_traversal_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: crate::hir::executable::SequenceTraversalSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified sequence traversal");
        let ExprKind::Call(_, nodes) = &eval.p.node(site.origin).kind else {
            return Err(invalid());
        };
        let [origin, _] = nodes.as_slice() else {
            return Err(invalid());
        };
        let CallArgs::Binary([value, V::Sequence(source)]) = args else {
            return Err(invalid());
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::SequenceTraversal(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        let next = prepare_sequence_traversal(
            eval,
            site.operation,
            (value, source),
            CallbackSignature::Lexical {
                origin: *origin,
                env: self.active.env,
            },
            span,
        )?;
        self.advance_native(eval, destination, NativeFamily::Traversal, next, None, span)
    }
}

pub(super) fn prepare_sequence_traversal(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    (value, source): (V, SharedValues<V>),
    signature: CallbackSignature,
    span: Span,
) -> R<NativeStep> {
    eval.tick(span)?;
    eval.record(Event::VmOwnedTraversal);
    let callback = SequenceCallback {
        value,
        signature,
        span,
    };
    if operation == CoreOp::SeqTraverse {
        callback.choices(eval, source, SequenceChoices::new(), 0)
    } else {
        let next = PartialSequence::open(operation, source, span)?.step(eval)?;
        callback.partial(eval, next)
    }
}
