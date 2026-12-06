//! Dispatch source-bound contextual calls through the verified VM continuations.
use super::super::{call_args::CallArgs, evidence::ContextualMethod, primitives::witnessed_op};
use super::{
    native_demand::{CallbackSignature, NativeFamily},
    *,
};
use crate::{
    core::operation::{ContextForm, ContextMethod},
    hir::executable::{ContextSite, WitnessedContextSite},
};

pub(super) fn construct_witnessed_action(
    eval: &mut Eval<'_>,
    (origin, operation): (ExprId, CoreOp),
    args: CallArgs<V>,
    inputs: &[Type],
    output: &Type,
    span: Span,
) -> R<V> {
    let owner = ContextSite::admit_witnessed_call(eval.p, origin, operation, inputs, output)
        .ok_or_else(|| invariant(span, "invalid verified contextual action construction"))?;
    let mut value = eval.suspend_context(operation, args.into_vec(), inputs, output, span)?;
    eval.install_context_owner(&mut value, owner, span)?;
    Ok(value)
}

impl Machine<'_> {
    pub(super) fn witnessed_context_call(
        &mut self,
        eval: &mut Eval<'_>,
        (at, dest): (Pc, Reg),
        site: WitnessedContextSite,
        args: CallArgs<V>,
        mark: usize,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified contextual call");
        let node = eval.p.node(site.origin);
        let ExprKind::Call(Target::Contextual(operation, head), operands) = &node.kind else {
            return Err(invalid());
        };
        if node.span != span
            || (*operation, *head) != (site.operation, site.head)
            || operands.len() != site.arity()
            || args.len() != site.arity()
        {
            return Err(invalid());
        }
        let env = self.active.env;
        let selected = match eval.contextual_method(*operation, *head, env) {
            Some(ContextualMethod::Source(method)) => {
                return self.authored_context_call(
                    eval,
                    (site.origin, at, dest),
                    (site.role, method, None),
                    args,
                    mark,
                    span,
                );
            }
            Some(ContextualMethod::Native(selected)) => selected,
            _ => return Err(invalid()),
        };
        let signature = selected.context_signature().ok_or_else(invalid)?;
        if ContextMethod::from_form(signature.form) != Some(site.role) {
            return Err(invalid());
        }
        self.scopes.last_mut().ok_or_else(invalid)?.builtin = true;
        if signature.action() || signature.form == ContextForm::Pure {
            let inputs = CallArgs::from_exact(
                operands
                    .iter()
                    .map(|id| eval.type_at(&eval.p.node(*id).ty, env)),
            );
            let output = eval.type_for_dispatch(&node.ty, env);
            eval.record(Event::DirectValueBuffer);
            let value = if signature.action() {
                construct_witnessed_action(
                    eval,
                    (site.origin, selected),
                    args,
                    &inputs,
                    &output,
                    span,
                )?
            } else {
                let kernel = witnessed_op(selected).ok_or_else(invalid)?;
                eval.witnessed_core(kernel, args.into_vec(), &inputs, &output, None, span)?
            };
            if site.role == ContextMethod::Pure {
                eval.record(Event::VmContextualInjection);
            }
            return self.put(dest, value, span);
        }
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::WitnessedContext(site))
            .filter(|owner| owner.resume == self.active.pc && owner.dest == dest)
            .ok_or_else(invalid)?;
        let callback = |index: usize| {
            operands
                .get(index)
                .copied()
                .map(|origin| CallbackSignature::Lexical { origin, env })
                .ok_or_else(invalid)
        };
        let (family, step) = match selected {
            CoreOp::OptAp | CoreOp::ResAp | CoreOp::OptBind | CoreOp::ResBind => (
                NativeFamily::PartialContext,
                super::partial_context_demand::prepare_partial_context(
                    eval, selected, args, callback, span,
                )?,
            ),
            CoreOp::SeqAp => (
                NativeFamily::SequenceApplicative,
                super::sequence_applicative_demand::prepare_sequence_applicative(
                    eval,
                    args,
                    callback(0)?,
                    span,
                )?,
            ),
            CoreOp::SeqBind => {
                let CallArgs::Binary([callback, V::Sequence(source)]) = args else {
                    return Err(invalid());
                };
                let signature = eval.type_at(&eval.p.node(operands[0]).ty, env);
                (
                    NativeFamily::SeqBind,
                    super::seq_bind_demand::prepare_seq_bind(
                        eval,
                        (callback, source),
                        (signature, None),
                        span,
                    )?,
                )
            }
            _ => return Err(invalid()),
        };
        self.advance_native(eval, destination, family, step, None, span)
    }
}
