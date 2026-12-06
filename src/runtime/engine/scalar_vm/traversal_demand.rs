//! Collect narrow Optional/Result traversals by returning to the same native
//! demand packet as stream and query. A typed stop is ordinary data.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{CallbackSignature, NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    core::operation::TraversalShape,
    hir::executable::TraversalSite,
    hir_eval::{
        array::Dense,
        combinators::{
            PartialPending, PartialSequence, PartialStep, PartialTraversal, SequenceChoices,
            SingleTraversal,
        },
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

struct TraversalCallback {
    value: V,
    signature: CallbackSignature,
    span: Span,
}

enum ContextTraversalStage {
    Partial(PartialPending),
    Dense(PartialPending<Rc<Dense>>),
    Single(SingleTraversal),
    Choices {
        source: SharedValues<V>,
        prefix: SequenceChoices,
        next: usize,
    },
}

pub(super) struct ContextTraversalPending {
    callback: TraversalCallback,
    stage: ContextTraversalStage,
}

// Keep the return envelope's original billing independent of the type
// witness carried by an indirect traversal.
#[allow(dead_code)]
pub(super) struct OriginalSequenceTraversalLayout {
    callback: OriginalSequenceCallbackLayout,
    stage: OriginalSequenceTraversalStage,
}

#[allow(dead_code)]
enum OriginalSequenceTraversalStage {
    Partial(PartialPending),
    Choices {
        source: SharedValues<V>,
        prefix: SequenceChoices,
        next: usize,
    },
}

#[allow(dead_code)]
struct OriginalSequenceCallbackLayout {
    value: V,
    origin: ExprId,
    env: usize,
    span: Span,
}

impl ContextTraversalPending {
    pub(super) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        match self.stage {
            ContextTraversalStage::Partial(prefix) => {
                let next = prefix.accept(eval, value)?;
                self.callback
                    .partial(eval, next, ContextTraversalStage::Partial)
            }
            ContextTraversalStage::Dense(prefix) => {
                let next = prefix.accept(eval, value)?;
                self.callback
                    .partial(eval, next, ContextTraversalStage::Dense)
            }
            ContextTraversalStage::Single(cursor) => {
                cursor.accept(value, eval).map(NativeStep::Done)
            }
            ContextTraversalStage::Choices {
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

impl TraversalCallback {
    fn request(self, eval: &Eval<'_>, argument: V, stage: ContextTraversalStage) -> R<NativeStep> {
        let request = {
            let signature = self.signature.resolve(eval);
            NativeRequest::checked(&self.value, &signature, argument, self.span, eval.backend)?
        };
        Ok(NativeStep::Call(
            request,
            NativePending::ContextTraversal(ContextTraversalPending {
                callback: self,
                stage,
            }),
        ))
    }

    fn partial<T>(
        self,
        eval: &Eval<'_>,
        next: PartialStep<T>,
        stage: impl FnOnce(PartialPending<T>) -> ContextTraversalStage,
    ) -> R<NativeStep> {
        match next {
            PartialStep::Done(value) => Ok(NativeStep::Done(value)),
            PartialStep::Call(argument, prefix) => self.request(eval, argument, stage(prefix)),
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
            ContextTraversalStage::Choices {
                source,
                prefix,
                next: next + 1,
            },
        )
    }
}

impl Machine<'_> {
    pub(super) fn context_traversal_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: crate::hir::executable::ContextTraversalSite,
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
        let CallArgs::Binary([value, source]) = args else {
            return Err(invalid());
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::ContextTraversal(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        let next = prepare_context_traversal(
            eval,
            (site.operation, site.shape),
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

pub(super) fn prepare_context_traversal(
    eval: &mut Eval<'_>,
    (operation, shape): (CoreOp, TraversalShape),
    (value, source): (V, V),
    signature: CallbackSignature,
    span: Span,
) -> R<NativeStep> {
    eval.tick(span)?;
    eval.record(Event::VmOwnedTraversal);
    let callback = TraversalCallback {
        value,
        signature,
        span,
    };
    match (shape, source) {
        (TraversalShape::Sequence, V::Sequence(source)) if operation == CoreOp::SeqTraverse => {
            callback.choices(eval, source, SequenceChoices::new(), 0)
        }
        (TraversalShape::Sequence, V::Sequence(source)) => {
            let next = PartialSequence::open(operation, source, span)?.step(eval)?;
            callback.partial(eval, next, ContextTraversalStage::Partial)
        }
        (TraversalShape::Dense, V::Dense(source)) => {
            let next = PartialTraversal::open(operation, source, span)?.step(eval)?;
            callback.partial(eval, next, ContextTraversalStage::Dense)
        }
        (TraversalShape::Optional | TraversalShape::Result, source) => {
            match SingleTraversal::open(operation, shape, &source, span)? {
                Ok((cursor, item)) => {
                    eval.tick(span)?;
                    callback.request(eval, item.clone(), ContextTraversalStage::Single(cursor))
                }
                Err(value) => Ok(NativeStep::Done(value)),
            }
        }
        _ => Err(invariant(span, "invalid verified traversal shape")),
    }
}
