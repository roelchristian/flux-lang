//! Scalar arithmetic authorized by a checked callable's numeric constraints.
use super::*;
use crate::{core::operation::Operation, types::Class};

fn numeric_variable(class: Class, ty: &Type) -> Option<u32> {
    match (class, ty) {
        (Class::Num | Class::Exact, Type::Var(id)) => Some(*id),
        _ => None,
    }
}

pub(super) fn definition(def: &Definition) -> bool {
    if def.formals.is_empty()
        || def.scheme.constraints.is_empty()
        || !def.scheme.row_lacks.is_empty()
    {
        return false;
    }
    def.scheme.constraints.iter().all(|constraint| {
        let Some(id) = numeric_variable(constraint.class, &constraint.ty) else {
            return false;
        };
        if !def.scheme.vars.contains(&id) {
            return false;
        }
        let mut signature = &def.scheme.ty;
        for _ in &def.formals {
            let Type::Fun(input, output) = signature else {
                return false;
            };
            if **input == Type::Var(id) {
                return true;
            }
            signature = output;
        }
        false
    })
}

pub(super) fn scalar_call(
    source: &HirProgram,
    owner: Origin,
    node: &super::super::ExprNode,
) -> bool {
    let ExprKind::Call(Target::Builtin(op @ (CoreOp::Add | CoreOp::Mul)), operands) = &node.kind
    else {
        return false;
    };
    let [left, right] = operands.as_slice() else {
        return false;
    };
    let Type::Var(id) = node.ty else {
        return false;
    };
    let Some(Operation::Numeric { operator, result }) = &node.evidence else {
        return false;
    };
    matches!(node.lift_mode, None | Some(LiftMode::Scalar))
        && result == &node.ty
        && crate::builtins::lookup(operator).and_then(|spec| spec.op) == Some(*op)
        && source.node(*left).ty == node.ty
        && source.node(*right).ty == node.ty
        && owner.definition(source).is_some_and(|def| {
            definition(def)
                && def.scheme.constraints.iter().any(|constraint| {
                    numeric_variable(constraint.class, &constraint.ty) == Some(id)
                })
        })
}
