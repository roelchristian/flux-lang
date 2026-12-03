//! Source-side admission of a plain authored suspension. The structural
//! raw-HIR boundary does not, on its own, prove the exact payload relation.

use super::*;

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

/// The lexical owner is checked separately by the instruction walk.
pub(super) fn action_force_type(source: &HirProgram, id: ExprId, operand: ExprId) -> bool {
    let node = source.node(id);
    matches!(&source.node(operand).ty, Type::Action(item) if **item == node.ty)
        && node.lift_mode.is_none()
        && matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "!")
}
