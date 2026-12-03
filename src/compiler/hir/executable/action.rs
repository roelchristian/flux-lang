//! Source-side admission of a plain authored suspension. The structural
//! raw-HIR boundary does not, on its own, prove the exact payload relation.

use super::*;
use crate::core::operation::ContextForm;

#[derive(Clone, Copy)]
pub(super) struct PlainAction<'a> {
    pub(super) scope: ExprId,
    pub(super) layout: LayoutId,
    pub(super) steps: &'a [Step],
    pub(super) tail: Option<ExprId>,
    pub(super) payload: &'a Type,
}

impl<'a> PlainAction<'a> {
    pub(super) fn admit(source: &'a HirProgram, scope: ExprId) -> Option<Self> {
        let node = source.arena.get(scope.0)?;
        let ExprKind::Block {
            suspended: true,
            steps,
            tail,
        } = &node.kind
        else {
            return None;
        };
        let Type::Action(payload) = &node.ty else {
            return None;
        };
        let actual = if let Some(tail) = tail {
            &source.arena.get(tail.0)?.ty
        } else {
            &Type::Prim(Prim::Unit)
        };
        if actual != payload.as_ref() {
            return None;
        }
        Some(Self {
            scope,
            layout: source.lexical_slots()?.block(scope)?,
            steps,
            tail: *tail,
            payload,
        })
    }
}

/// A suspended, ordinary contextual operation with no traversal, open
/// evidence, or native callback. The callback register gets a separate
/// checked executable owner, not just a matching type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ContextSite {
    pub(crate) origin: ExprId,
    pub(crate) op: CoreOp,
    pub(crate) callback: Option<FunctionId>,
}

impl ContextSite {
    pub(crate) fn leaf(op: CoreOp) -> bool {
        matches!(op, CoreOp::IoRead | CoreOp::IoPrint)
    }

    pub(super) fn supports(op: CoreOp) -> bool {
        Self::leaf(op) || matches!(op, CoreOp::ActionPure | CoreOp::Absent) || Self::callback_op(op)
    }

    pub(super) fn callback_op(op: CoreOp) -> bool {
        matches!(
            op,
            CoreOp::ActionMap
                | CoreOp::ActionBind
                | CoreOp::ActionMapResult
                | CoreOp::ActionBindResult
                | CoreOp::ActionMapOptional
                | CoreOp::ActionBindOptional
        )
    }

    /// This whitelist deliberately excludes native callback demands,
    /// arbitrary process operations, writes, and all structured I/O.
    pub(super) fn leaf_source(source: &HirProgram, id: ExprId) -> bool {
        let node = source.node(id);
        let ExprKind::Call(Target::Builtin(op), args) = &node.kind else {
            return false;
        };
        let [input] = args.as_slice() else {
            return false;
        };
        let (ok_type, guard) = match op {
            CoreOp::IoRead if source.node(*input).ty == Type::Prim(Prim::S) => {
                (Prim::S, crate::HostCapability::FileRead)
            }
            CoreOp::IoPrint => (Prim::Unit, crate::HostCapability::ConsoleOutput),
            _ => return false,
        };
        let Type::Action(output) = &node.ty else {
            return false;
        };
        let Type::Result(ok, error) = output.as_ref() else {
            return false;
        };
        let builtin = crate::builtins::for_operation(*op);
        **ok == Type::Prim(ok_type)
            && matches!(error.as_ref(), Type::Nominal(owner)
                if owner.name == "ioerr"
                    && Some(owner.id) == crate::standard_errors::owner_id("ioerr"))
            && op
                .native_host_effect()
                .is_some_and(|effect| effect.complete && effect.guard == guard)
            && node.lift_mode.is_none()
            && matches!((&node.evidence, builtin), (Some(Operation::Builtin(name)), Some(b))
                if name == b.canonical && b.arity == 1)
    }

    pub(super) fn admit(
        source: &HirProgram,
        id: ExprId,
        bindings: &super::captura::CapturaBindings,
        owner: impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<Self> {
        let node = source.arena.get(id.0)?;
        let ExprKind::Call(Target::Builtin(op), args) = &node.kind else {
            return None;
        };
        let builtin = crate::builtins::for_operation(*op)?;
        if node.lift_mode.is_some()
            || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == builtin.canonical)
        {
            return None;
        }
        let callback = match (*op, args.as_slice()) {
            // Closed Optional absence belongs to this cohort solely so
            // Optional action phases can test an authored short circuit.
            (CoreOp::Absent, []) if matches!(&node.ty, Type::Optional(item) if scalar(item).is_some()) => {
                None
            }
            (CoreOp::ActionPure, [value]) if matches!(&node.ty, Type::Action(output) if source.node(*value).ty == **output) => {
                None
            }
            (op, [_]) if Self::leaf(op) && Self::leaf_source(source, id) => None,
            (op, [callback, input]) if Self::callback_op(op) => {
                let signature = &source.node(*callback).ty;
                let Type::Fun(from, to) = signature else {
                    return None;
                };
                let context = op.context_signature()?;
                let (input_payload, input_error) = context.kind.parts(&source.node(*input).ty)?;
                let (output_payload, output_error) = context.kind.parts(&node.ty)?;
                let binding = context.form == ContextForm::Bind;
                if input_payload != from.as_ref()
                    || input_error != output_error
                    || (!binding && to.as_ref() != output_payload)
                    || (binding && to.as_ref() != &node.ty)
                {
                    return None;
                }
                let flow = bindings.flow(source, *callback)?;
                let descriptor = source.callable_descriptor(flow.body)?;
                if flow.arity != 1
                    || flow.bound != 0
                    || &descriptor.declared != signature
                    || !bindings.owns_action(source, *input, 32)
                    || (binding && !bindings.owns_action(source, flow.body, 32))
                {
                    return None;
                }
                Some(owner(flow.body)?)
            }
            _ => return None,
        };
        Some(Self {
            origin: id,
            op: *op,
            callback,
        })
    }
}

pub(super) fn action_force_ownership(
    source: &HirProgram,
    image: &ExecutableModule,
    bindings: &super::captura::CapturaBindings,
) -> Result<(), Span> {
    // A guarded host leaf is a genuine action producer in its own right.
    // Do not require an unrelated contextual site merely to permit one.
    // Images with native/contextual action producers must prove what each
    // actual Force can consume. Construction alone, including an unforced
    // REPL result, is inert. Keep the exact-force check even if closed
    // Optional absence is the only contextual instruction: it isn't an
    // action producer and cannot admit previously unsupported dynamic force.
    let guarded = image
        .sites
        .iter()
        .any(|call| matches!(call.callee, Callee::Context(_)));
    if !guarded {
        return Ok(());
    }
    for instruction in &image.code {
        if matches!(
            instruction.op,
            Instruction::Action(ActionInstruction::Force { .. })
        ) {
            let node = source.node(instruction.source);
            let ExprKind::Call(Target::Builtin(CoreOp::Execute), args) = &node.kind else {
                return Err(node.span);
            };
            if !matches!(args.as_slice(), [operand] if bindings.owns_action(source, *operand, 32)) {
                return Err(node.span);
            }
        }
    }
    Ok(())
}

/// The lexical owner is checked separately by the instruction walk.
pub(super) fn action_force_type(source: &HirProgram, id: ExprId, operand: ExprId) -> bool {
    let node = source.node(id);
    matches!(&source.node(operand).ty, Type::Action(item) if **item == node.ty)
        && node.lift_mode.is_none()
        && matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "!")
}
