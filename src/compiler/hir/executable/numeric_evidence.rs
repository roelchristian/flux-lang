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
    let ExprKind::Call(Target::Builtin(op), operands) = &node.kind else {
        return false;
    };
    let Some(Operation::Numeric { operator, result }) = &node.evidence else {
        return false;
    };
    if !matches!(node.lift_mode, None | Some(LiftMode::Scalar))
        || result != &node.ty
        || crate::builtins::lookup(operator).and_then(|spec| spec.op) != Some(*op)
    {
        return false;
    }
    let Some(def) = owner.definition(source).filter(|def| definition(def)) else {
        return false;
    };
    let admits = |ty: &Type, class| match ty {
        Type::Var(_) => def
            .scheme
            .constraints
            .iter()
            .any(|constraint| constraint.ty == *ty && constraint.class.entails(class)),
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
