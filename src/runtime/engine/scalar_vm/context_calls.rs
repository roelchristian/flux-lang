//! Dispatch source-bound contextual calls through the verified VM continuations.
use super::super::{call_args::CallArgs, evidence::ContextualMethod, primitives::witnessed_op};
use super::{
    native_demand::{CallbackSignature, NativeFamily},
    *,
};
use crate::{
    core::operation::{ContextCapability, ContextForm, ContextKind, ContextMethod},
    hir::{
        executable::{
            ContextSite, ContextTraversalSite, NominalStructureSite, WitnessedContextSite,
        },
        NativeKernelSite,
    },
};

pub(super) fn supports_constructor_capability(
    program: &HirProgram,
    carrier: &Type,
    capability: ContextCapability,
) -> bool {
    if let Some(kind) = ContextKind::outer(carrier) {
        return kind.supports(capability);
    }
    let Some((owner, arguments)) = carrier.nominal_parts() else {
        return false;
    };
    if program
        .nominal_payload_positions
        .get(owner)
        .is_none_or(|position| *position >= arguments.len())
    {
        return false;
    }
    use ContextMethod::{Apply, Bind, Fold, Map, Pure, Traverse};
    let methods: &[ContextMethod] = match capability {
        ContextCapability::Functor => &[Map],
        ContextCapability::Applicative => &[Map, Pure, Apply],
        ContextCapability::Monad => &[Map, Pure, Apply, Bind],
        ContextCapability::Foldable => &[Fold],
        ContextCapability::Traversable => &[Map, Fold, Traverse],
        ContextCapability::TraversalEffect if program.ordered_effects.contains_key(owner) => {
            &[Map, Pure, Apply]
        }
        ContextCapability::TraversalEffect => return false,
    };
    methods.iter().all(|&method| {
        program
            .contextual_methods
            .contains_key(&(owner.clone(), method))
    })
}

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
                let role = ContextMethod::from_form(site.form).ok_or_else(invalid)?;
                return self.authored_context_call(
                    eval,
                    (site.origin, at, dest),
                    (role, method, None),
                    args,
                    mark,
                    span,
                );
            }
            Some(ContextualMethod::Native(selected)) => selected,
            Some(ContextualMethod::Ordered(owner)) => {
                return self.ordered_traversal_call(
                    eval,
                    (at, dest),
                    (Callee::WitnessedContext(site), Some(&owner)),
                    args,
                    mark,
                    span,
                );
            }
            _ => return Err(invalid()),
        };
        let signature = selected.context_signature().ok_or_else(invalid)?;
        if signature.form != site.form {
            return Err(invalid());
        }
        if site.source_head.is_some()
            && operands.last().is_some_and(|source| {
                eval.type_at(&eval.p.node(*source).ty, env)
                    .nominal_parts()
                    .is_some()
            })
        {
            let inputs = CallArgs::from_exact(
                operands
                    .iter()
                    .map(|id| eval.type_at(&eval.p.node(*id).ty, env)),
            );
            let output = eval.type_at(&node.ty, env);
            let (role, method, identity) =
                NominalStructureSite::live_selection(eval.p, selected, &inputs, &output)
                    .ok_or_else(invalid)?;
            let identity = identity.cloned();
            let (args, inputs) = captura::nominal_structure_args(args, inputs, identity, span)?;
            return self.transfer_authored_context_call(
                eval,
                (at, dest),
                (role, method, None),
                (args, inputs, output),
                mark,
                span,
            );
        }
        self.scopes.last_mut().ok_or_else(invalid)?.builtin = true;
        if signature.action() || matches!(signature.form, ContextForm::Pure | ContextForm::Collect)
        {
            let inputs = CallArgs::from_exact(
                operands
                    .iter()
                    .map(|id| eval.type_at(&eval.p.node(*id).ty, env)),
            );
            let output = eval.type_for_dispatch(&node.ty, env);
            if signature.form == ContextForm::Collect && !signature.action() {
                let [input] = &*inputs else {
                    return Err(invalid());
                };
                if !NativeKernelSite::passive_collection_signature(selected, &[input], &output) {
                    return Err(invalid());
                }
            }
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
            if site.form == ContextForm::Pure {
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
            CoreOp::OptTraverse | CoreOp::ResTraverse | CoreOp::SeqTraverse => {
                let [callback_origin, source_origin] = operands.as_slice() else {
                    return Err(invalid());
                };
                let CallArgs::Binary([value, source]) = args else {
                    return Err(invalid());
                };
                let callback_type = eval.type_at(&eval.p.node(*callback_origin).ty, env);
                let source_type = eval.type_at(&eval.p.node(*source_origin).ty, env);
                let output = eval.type_for_dispatch(&node.ty, env);
                let shape = ContextTraversalSite::checked_signature(
                    selected,
                    &callback_type,
                    &source_type,
                    &output,
                )
                .ok_or_else(invalid)?;
                (
                    NativeFamily::Traversal,
                    super::traversal_demand::prepare_context_traversal(
                        eval,
                        (selected, shape),
                        (value, source),
                        callback(0)?,
                        span,
                    )?,
                )
            }
            _ => return Err(invalid()),
        };
        self.advance_native(eval, destination, family, step, None, span)
    }
}
