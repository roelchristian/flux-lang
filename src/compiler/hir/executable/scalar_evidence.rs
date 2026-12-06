//! Lexical evidence for checked callable value constraints.
use super::*;
use crate::{
    core::operation::Operation,
    types::{Capabilities, Class, Scheme},
};

fn constrained_variable(class: Class, ty: &Type) -> Option<u32> {
    match (class, ty) {
        (Class::Num | Class::Exact | Class::Eq | Class::Ord | Class::Hash, Type::Var(id)) => {
            Some(*id)
        }
        _ => None,
    }
}

pub(super) fn definition(def: &Definition) -> bool {
    signature(&def.scheme, def.formals.len())
}

pub(super) fn value_definition(source: &HirProgram, def: &Definition) -> bool {
    if !def.formals.is_empty() || def.scheme.constraints.is_empty() {
        return false;
    }
    let node = source.node(def.body);
    node.ty == def.scheme.ty
        && matches!(&node.kind, ExprKind::Closure { formals, .. }
            if signature(&def.scheme, formals.len()))
}

pub(super) fn signature(scheme: &Scheme, arity: usize) -> bool {
    if arity == 0 || scheme.constraints.is_empty() || !scheme.row_lacks.is_empty() {
        return false;
    }
    scheme.constraints.iter().all(|constraint| {
        let Some(id) = constrained_variable(constraint.class, &constraint.ty) else {
            return false;
        };
        if !scheme.vars.contains(&id) {
            return false;
        }
        let mut signature = &scheme.ty;
        for _ in 0..arity {
            let Type::Fun(input, output) = signature else {
                return false;
            };
            if **input == Type::Var(id)
                || value_transport_type(input) && template_variables(input).contains(&id)
            {
                return true;
            }
            signature = output;
        }
        false
    })
}

pub(super) fn structural_class(class: Class, ty: &Type, owner: Option<&Definition>) -> bool {
    if !crate::types::admissible_owned_type(ty) {
        return false;
    }
    let mut requirements = Vec::new();
    if Capabilities::default()
        .obligations(class, ty, &mut requirements)
        .is_err()
    {
        return false;
    }
    requirements.is_empty()
        || owner.filter(|def| definition(def)).is_some_and(|def| {
            requirements.iter().all(|required| {
                def.scheme.constraints.iter().any(|constraint| {
                    constraint.ty == required.ty && constraint.class.entails(required.class)
                })
            })
        })
}

pub(super) fn scalar_call(
    source: &HirProgram,
    body: ExprId,
    node: &super::super::ExprNode,
    scopes: &evidence_scope::EvidenceScopes,
) -> bool {
    let ExprKind::Call(Target::Builtin(op), operands) = &node.kind else {
        return false;
    };
    if !matches!(node.lift_mode, None | Some(LiftMode::Scalar)) {
        return false;
    }
    let operation_matches =
        |name: &str| crate::builtins::lookup(name).and_then(|spec| spec.op) == Some(*op);
    let has_class =
        |ty: &Type, class| matches!(ty, Type::Var(id) if scopes.scalar_permits(body, *id, class));
    let comparison_class = match op {
        CoreOp::EqualWhole => Some(Class::Eq),
        CoreOp::Lt | CoreOp::Le | CoreOp::Gt | CoreOp::Ge => Some(Class::Ord),
        _ => None,
    };
    if let Some(class) = comparison_class {
        let [left, right] = operands.as_slice() else {
            return false;
        };
        let input = &source.node(*left).ty;
        return node.ty == Type::Prim(Prim::B)
            && matches!(input, Type::Var(_))
            && &source.node(*right).ty == input
            && has_class(input, class)
            && matches!(&node.evidence, Some(Operation::Builtin(name)) if operation_matches(name));
    }
    let Some(Operation::Numeric { operator, result }) = &node.evidence else {
        return false;
    };
    if result != &node.ty || !operation_matches(operator) {
        return false;
    }
    let admits = |ty: &Type, class| match ty {
        Type::Var(_) => has_class(ty, class),
        Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D) => true,
        Type::Prim(Prim::R) => class == Class::Num,
        _ => false,
    };
    let same_numeric_result = |id| {
        matches!(result, Type::Var(_))
            && &source.node(id).ty == result
            && admits(result, Class::Num)
    };
    match (op, operands.as_slice()) {
        (CoreOp::Add | CoreOp::Sub | CoreOp::Mul, [left, right]) => {
            same_numeric_result(*left) && &source.node(*right).ty == result
        }
        (CoreOp::Abs, [operand]) => same_numeric_result(*operand),
        (CoreOp::Pow, [base, exponent]) => {
            same_numeric_result(*base) && source.node(*exponent).ty == Type::Prim(Prim::N)
        }
        (CoreOp::Div, [left, right]) => {
            *result == Type::Prim(Prim::Q)
                && admits(&source.node(*left).ty, Class::Exact)
                && admits(&source.node(*right).ty, Class::Exact)
        }
        _ => false,
    }
}
