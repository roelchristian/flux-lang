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
        && match &node.kind {
            ExprKind::Closure { formals, .. } => signature(&def.scheme, formals.len()),
            ExprKind::Load(_) | ExprKind::Reference(Target::Symbol(_)) => {
                signature(&def.scheme, arrow_arity(&node.ty))
            }
            ExprKind::Reference(Target::Builtin(_)) => numeric_reference_definition(def, node),
            ExprKind::Block { .. } => closure_block(source, def).is_some(),
            _ => closure_factory(source, def).is_some(),
        }
}

fn arrow_arity(mut ty: &Type) -> usize {
    let mut arity = 0;
    while let Type::Fun(_, result) = ty {
        arity += 1;
        ty = result;
    }
    arity
}

/// The callable's formals establish its residual row before the value runs.
pub(super) fn open_row_value(source: &HirProgram, def: &Definition) -> bool {
    let node = source.node(def.body);
    let arity = match &node.kind {
        ExprKind::Closure { formals, .. } => formals.len(),
        ExprKind::Reference(Target::Projection(_)) => 1,
        ExprKind::Load(_) | ExprKind::Reference(Target::Symbol(_)) => arrow_arity(&node.ty),
        ExprKind::Block { .. } => return closure_block(source, def).is_some(),
        _ => return false,
    };
    arity != 0 && structural_row_signature(&def.scheme, arity)
}

/// A plain block can evaluate its captures before publishing a generalized
/// closure. The ordinary block verifier checks the order and types of those
/// evaluations. The resulting closure gets the declaration's lexical scheme.
pub(super) fn closure_block(source: &HirProgram, def: &Definition) -> Option<ExprId> {
    let node = source.node(def.body);
    let ExprKind::Block {
        suspended: false,
        tail: Some(tail),
        ..
    } = node.kind
    else {
        return None;
    };
    let returned = source.node(tail);
    let ExprKind::Closure { formals, .. } = &returned.kind else {
        return None;
    };
    (def.formals.is_empty()
        && !def.scheme.vars.is_empty()
        && node.ty == def.scheme.ty
        && node.ty == returned.ty
        && (def.scheme.row_lacks.is_empty()
            || structural_row_signature(&def.scheme, formals.len()))
        && (def.scheme.constraints.is_empty() || signature(&def.scheme, formals.len())))
    .then_some(tail)
}

pub(super) fn numeric_reference_definition(
    def: &Definition,
    node: &super::super::ExprNode,
) -> bool {
    let ExprKind::Reference(Target::Builtin(operation)) = node.kind else {
        return false;
    };
    let Some(spec) = crate::builtins::for_operation(operation) else {
        return false;
    };
    def.formals.is_empty()
        && node.ty == def.scheme.ty
        && numeric_reference_in_scheme(node, &def.scheme)
        && signature(&def.scheme, spec.arity)
}

pub(super) fn numeric_reference_in_scheme(node: &super::super::ExprNode, scheme: &Scheme) -> bool {
    numeric_reference(node, |id| {
        scheme.vars.contains(&id)
            && scheme.constraints.iter().any(|constraint| {
                constraint.ty == Type::Var(id) && constraint.class.entails(Class::Num)
            })
    })
}

pub(super) fn numeric_reference(
    node: &super::super::ExprNode,
    numeric: impl Fn(u32) -> bool,
) -> bool {
    let ExprKind::Reference(Target::Builtin(operation)) = node.kind else {
        return false;
    };
    node.lift_mode.is_none()
        && node.callee_type.is_none()
        && node.table_schema.is_none()
        && match (operation, &node.ty) {
            (CoreOp::Add | CoreOp::Sub | CoreOp::Mul, Type::Fun(first, residual)) => {
                matches!(first.as_ref(), Type::Var(id) if numeric(*id))
                    && matches!(residual.as_ref(), Type::Fun(second, result)
                        if first == second && first == result)
            }
            _ => {
                NativeCallableContract::numeric_reduction_template(operation, &node.ty, &numeric)
                    || NativeCallableContract::numeric_math_template(operation, &node.ty, numeric)
            }
        }
}

pub(super) fn discarded_scalar_reference(node: &super::super::ExprNode) -> bool {
    if numeric_reference(node, |_| true) {
        return true;
    }
    matches!(
        node.kind,
        ExprKind::Reference(Target::Builtin(
            CoreOp::Equal
                | CoreOp::NotEqual
                | CoreOp::EqualWhole
                | CoreOp::Lt
                | CoreOp::Le
                | CoreOp::Gt
                | CoreOp::Ge
        ))
    ) && node.lift_mode.is_none()
        && node.callee_type.is_none()
        && node.table_schema.is_none()
        && matches!(&node.ty, Type::Fun(first, residual)
            if matches!(first.as_ref(), Type::Var(_))
                && matches!(residual.as_ref(), Type::Fun(second, result)
                    if first == second && **result == Type::Prim(Prim::B)))
}

pub(super) struct ClosureFactory<'a> {
    pub(super) returned: ExprId,
    pub(super) arguments: &'a [ExprId],
}

/// A saturated literal factory evaluates its arguments and constructs a
/// closure. Its quantified evidence becomes concrete when that closure runs.
pub(super) fn closure_factory<'a>(
    source: &'a HirProgram,
    def: &Definition,
) -> Option<ClosureFactory<'a>> {
    let node = source.node(def.body);
    let ExprKind::Call(Target::Builtin(operation @ (CoreOp::Apply | CoreOp::ApplyTuple)), operands) =
        &node.kind
    else {
        return None;
    };
    let [factory, operand] = operands.as_slice() else {
        return None;
    };
    let factory = source.node(*factory);
    let ExprKind::Closure { formals, body } = &factory.kind else {
        return None;
    };
    let returned = source.node(*body);
    let ExprKind::Closure {
        formals: result_formals,
        ..
    } = &returned.kind
    else {
        return None;
    };
    let (arguments, spelling) = match operation {
        CoreOp::Apply => (std::slice::from_ref(operand), "@"),
        CoreOp::ApplyTuple => {
            let bundle = source.node(*operand);
            let (ExprKind::Tuple(items), Type::Tuple(types)) = (&bundle.kind, &bundle.ty) else {
                return None;
            };
            if items.len() < 2
                || items.len() != types.len()
                || !items
                    .iter()
                    .zip(types)
                    .all(|(&item, ty)| source.node(item).ty == *ty)
            {
                return None;
            }
            (items.as_slice(), "@@")
        }
        _ => unreachable!("matched factory application"),
    };
    if !def.formals.is_empty()
        || def.scheme.vars.is_empty()
        || !def.scheme.row_lacks.is_empty()
        || node.ty != def.scheme.ty
        || node.ty != returned.ty
        || node.lift_mode.is_some()
        || node.table_schema.is_some()
        || node.callee_type.is_some()
        || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == spelling)
        || arguments.len() != formals.len()
        || !def.scheme.constraints.is_empty() && !signature(&def.scheme, result_formals.len())
    {
        return None;
    }
    let mut residual = &factory.ty;
    for &argument in arguments {
        let Type::Fun(input, output) = residual else {
            return None;
        };
        if **input != source.node(argument).ty {
            return None;
        }
        residual = output;
    }
    (residual == &node.ty).then_some(ClosureFactory {
        returned: *body,
        arguments,
    })
}

fn argument_witness(input: &Type, id: u32, open_rows: bool) -> bool {
    *input == Type::Var(id)
        || (value_transport_type(input) || open_rows && structural_value_type_in(input, true, true))
            && template_variables(input).contains(&id)
}

pub(super) fn signature(scheme: &Scheme, arity: usize) -> bool {
    signature_for(&scheme.ty, scheme, arity)
}

pub(super) fn signature_for(declared: &Type, scheme: &Scheme, arity: usize) -> bool {
    if arity == 0 || scheme.constraints.is_empty() {
        return false;
    }
    let open_rows = !scheme.row_lacks.is_empty();
    if open_rows && (declared != &scheme.ty || !structural_row_signature(scheme, arity)) {
        return false;
    }
    scheme.constraints.iter().all(|constraint| {
        let Some(id) = constrained_variable(constraint.class, &constraint.ty) else {
            return false;
        };
        if !scheme.vars.contains(&id) {
            return false;
        }
        let mut signature = declared;
        for _ in 0..arity {
            let Type::Fun(input, output) = signature else {
                return false;
            };
            if argument_witness(input, id, open_rows) {
                return true;
            }
            signature = output;
        }
        // Application fits the checked result instance as well as the actual
        // operands. A returned callable can receive its witness in that result.
        (value_transport_type(signature)
            || open_rows && structural_value_type_in(signature, true, true))
            && signature
                .find_map(|part| {
                    matches!(part, Type::Fun(input, _) if argument_witness(input, id, open_rows))
                        .then_some(())
                })
                .is_some()
    })
}

pub(super) fn structural_class(class: Class, ty: &Type, owner: Option<&Definition>) -> bool {
    structural_class_in(class, ty, owner, None)
}

pub(super) fn structural_class_in(
    class: Class,
    ty: &Type,
    owner: Option<&Definition>,
    lexical: Option<(&evidence_scope::EvidenceScopes, ExprId)>,
) -> bool {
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
    if let Some((scopes, body)) = lexical {
        return requirements.iter().all(|required| {
            matches!(required.ty, Type::Var(variable)
                if scopes.scalar_permits(body, variable, required.class))
        });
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
        CoreOp::Equal | CoreOp::NotEqual | CoreOp::EqualWhole => Some(Class::Eq),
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
