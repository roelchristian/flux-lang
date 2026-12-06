//! Source-owned descriptors for checked shape contracts.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ShapeSite {
    pub(crate) target: FunctionId,
    pub(crate) origin: ExprId,
    pub(crate) body: ExprId,
    pub(crate) returns_shape: bool,
}

pub(super) fn shaped_declaration(
    source: &HirProgram,
    owner: Origin,
    typed: bool,
) -> Option<&Definition> {
    if !matches!(owner, Origin::Named { .. }) {
        return None;
    }
    let def = owner.definition(source)?;
    source.shape_contracts(def.symbol)?;
    if !def.scheme.row_lacks.is_empty() {
        return None;
    }
    if typed {
        return (!def.formals.is_empty() && value_transport_type(&def.scheme.ty)).then_some(def);
    }
    if !def.scheme.vars.is_empty()
        || !def.scheme.constraints.is_empty()
        || !matches!(
            crate::hir::EvidencePlan::checked(&def.scheme.ty, def.formals.len()),
            crate::hir::EvidencePlan::Closed
        )
    {
        return None;
    }
    let supported = |ty: &Type| {
        scalar(ty).is_some()
            || ty
                .array_element()
                .is_some_and(|element| scalar(element).is_some())
            || matches!(ty, Type::Seq(item) if scalar(item).is_some())
    };
    let mut ty = &def.scheme.ty;
    for _ in &def.formals {
        let Type::Fun(input, output) = ty else {
            return None;
        };
        if !supported(input) {
            return None;
        }
        ty = output;
    }
    (!def.formals.is_empty() && supported(ty)).then_some(def)
}

impl ShapeSite {
    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        owner: Origin,
        target: FunctionId,
        typed: bool,
    ) -> Option<Self> {
        let def = shaped_declaration(source, owner, typed)?;
        let node = source.node(origin);
        let ExprKind::Call(Target::Symbol(symbol), args) = &node.kind else {
            return None;
        };
        if *symbol != def.symbol || args.len() != def.formals.len() {
            return None;
        }
        Some(Self {
            target,
            origin,
            body: def.body,
            returns_shape: source.shape_contracts(def.symbol)?.output.is_some(),
        })
    }
}
