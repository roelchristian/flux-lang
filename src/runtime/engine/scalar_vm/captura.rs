//! Use the checked reference-independent callable primitives, not Eval::eval.
use super::*;
use crate::hir::CoreOp;

/// Restrict initial dynamic ownership to callback-free, pure kernels. Other
/// instances are declined on image ingress, before evaluating any operand.
pub(super) fn injection(eval: &Eval<'_>, head: u32, env: usize) -> Option<CoreOp> {
    use super::super::evidence::ContextualMethod;
    match eval.contextual_method(CoreOp::ContextPure, head, env)? {
        ContextualMethod::Native(
            op @ (CoreOp::Present | CoreOp::ResultSuccess | CoreOp::SequencePure),
        ) => Some(op),
        _ => None,
    }
}

impl Machine<'_> {
    pub(super) fn capture(
        &mut self,
        eval: &mut Eval<'_>,
        source: ExprId,
        op: Capture,
        span: Span,
    ) -> R<()> {
        let env = self.active.env;
        let (dest, value, event) = match op {
            Capture::Make { dest, body } => (
                dest,
                eval.user_function(body, eval.capture_environment(source, env), span)?,
                Event::VmClosureConstruction,
            ),
            Capture::Reify { dest, symbol } => (
                dest,
                eval.snapshot_named_reference(eval.load_at(env, source, symbol, span)?),
                Event::VmNamedReification,
            ),
            Capture::Pure {
                dest,
                operand,
                head,
            } => {
                let op = injection(eval, head, env).ok_or_else(|| {
                    invariant(span, "admitted contextual injection changed witness")
                })?;
                let value = self.take(operand, span)?;
                let node = eval.p.node(source);
                let ExprKind::Call(_, args) = &node.kind else {
                    return Err(invariant(span, "missing contextual injection operand"));
                };
                let [operand] = args.as_slice() else {
                    return Err(invariant(span, "invalid contextual injection arity"));
                };
                let input = eval.type_at(&eval.p.node(*operand).ty, env);
                let ty = eval.type_for_dispatch(&node.ty, env);
                let op = super::super::primitives::witnessed_op(op)
                    .ok_or_else(|| invariant(span, "missing contextual value kernel"))?;
                self.scopes
                    .last_mut()
                    .ok_or_else(|| invariant(span, "missing contextual capture scope"))?
                    .builtin = true;
                eval.record(Event::DirectValueBuffer);
                (
                    dest,
                    eval.witnessed_core(op, vec![value], &[input], &ty, None, span)?,
                    Event::VmContextualInjection,
                )
            }
        };
        self.put(dest, value, span)?;
        eval.record(event);
        Ok(())
    }

    // Post-operand application is the same checked application protocol used
    // by the reference evaluator. No physical failure or transfer retries.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn captured_call(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        dest: Reg,
        (function, bound): (FunctionId, u16),
        (callable, arg): (V, V),
        mut mark: usize,
        span: Span,
    ) -> R<()> {
        use super::super::call_args::CallArgs;
        let invalid = || invariant(span, "verified captured call left its operand ownership");
        let V::Fun(fun) = &callable else {
            return Err(invalid());
        };
        let Function::User { descriptor, .. } = &fun.code else {
            return Err(invalid());
        };
        if descriptor.shape_contract.is_some()
            || self.image.body(descriptor.body) != Some(function)
            || fun.bound.as_ref().map_or(0, |prefix| prefix.values.len()) != usize::from(bound)
            || descriptor.formals.len()
                != self.image.code.functions[function.0 as usize].arity as usize
        {
            return Err(invalid());
        }
        let partial = usize::from(bound) + 1 < descriptor.formals.len();
        let source = self.image.code.code[at.0 as usize].source;
        let node = eval.p.node(source);
        let ExprKind::Call(Target::Builtin(crate::hir::CoreOp::Apply), args) = &node.kind else {
            return Err(invalid());
        };
        let [_, operand] = args.as_slice() else {
            return Err(invalid());
        };
        let input = eval.type_at(&eval.p.node(*operand).ty, self.active.env);
        let output = eval.type_at(&node.ty, self.active.env);
        let frame_free = !partial && self.call_result_frame_free(eval, dest);
        eval.record(Event::VmIndirectCall);
        let transfer = eval.prepare_apply(
            callable,
            CallArgs::unary(arg),
            Some(CallArgs::unary(input)),
            Some(output),
            span,
            Some(&mut mark),
        )?;
        match transfer {
            Evaluation::Value(value @ V::Fun(_)) if partial => {
                self.put(dest, value, span)?;
                eval.record(Event::VmPartialCall);
                Ok(())
            }
            Evaluation::Next(body, env) | Evaluation::Guarded(body, env)
                if !partial && self.image.body(body) == Some(function) =>
            {
                let guarded = matches!(transfer, Evaluation::Guarded(..));
                self.enter_checked_call(
                    eval,
                    function,
                    env,
                    at,
                    (mark, guarded, frame_free, None),
                    span,
                )
            }
            _ => Err(invalid()),
        }
    }
}
