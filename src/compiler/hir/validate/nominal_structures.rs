//! Independent equations for contextual operators over source structures.
use super::{
    capabilities::CheckedCapabilities, invalid, operations::relational_same, Error, Span, Type,
};
use crate::core::operation::{ContextCapability, ContextForm, ContextKind, ContextMethod, CoreOp};
use crate::resolve::SymbolId;
use crate::types::checked_nominal_payload;

pub(in crate::compiler::hir) fn authored_structure_method<'a>(
    program: &super::HirProgram,
    op: CoreOp,
    inputs: &[&'a Type],
    output: &Type,
) -> Option<(ContextMethod, SymbolId, Option<&'a Type>)> {
    if op != CoreOp::Fold
        && !op
            .context_signature()
            .is_some_and(|sig| sig.form.collects())
    {
        return None;
    }
    let selected = checked_signature(program, op, None, inputs, output).ok()??;
    Some((selected.role, selected.symbol, selected.identity_item))
}

pub(in crate::compiler::hir) fn authored_structure_arrow(
    program: &super::HirProgram,
    role: ContextMethod,
    method: SymbolId,
    mut arrow: &Type,
) -> bool {
    let mut inputs = [arrow; 3];
    let Some(inputs) = inputs.get_mut(..role.arity()) else {
        return false;
    };
    for input in inputs.iter_mut() {
        let Type::Fun(operand, output) = arrow else {
            return false;
        };
        *input = operand;
        arrow = output;
    }
    let selected = match role {
        ContextMethod::Fold => Some(CoreOp::Fold),
        ContextMethod::Traverse => {
            ContextKind::outer(arrow).and_then(|kind| ContextForm::Traverse.builtin_kernel(kind))
        }
        _ => None,
    };
    selected.is_some_and(|operation| {
        authored_structure_method(program, operation, inputs, arrow)
            .is_some_and(|selected| selected == (role, method, None))
    })
}

pub(super) fn signature(
    capabilities: &CheckedCapabilities<'_>,
    op: CoreOp,
    abstract_effect: Option<u32>,
    inputs: &[&Type],
    output: &Type,
    at: Span,
) -> Result<bool, Error> {
    let bad = || invalid(at, "invalid checked nominal structural signature");
    let Some(selected) =
        checked_signature(capabilities.program, op, abstract_effect, inputs, output)
            .map_err(|()| bad())?
    else {
        return Ok(false);
    };
    let source = inputs.last().copied().ok_or_else(bad)?;
    let (owner, arguments) = source.nominal_parts().ok_or_else(bad)?;
    if capabilities.nominal_arity(owner) != Some(arguments.len()) {
        return Err(bad());
    }
    if *output != Type::Never || !inputs.contains(&&Type::Never) {
        capabilities.require_nominal_role(selected.role, source, at)?;
    }
    Ok(true)
}

struct StructuralMethod<'a> {
    role: ContextMethod,
    symbol: SymbolId,
    identity_item: Option<&'a Type>,
}

fn checked_signature<'a>(
    program: &super::HirProgram,
    op: CoreOp,
    abstract_effect: Option<u32>,
    inputs: &[&'a Type],
    output: &Type,
) -> Result<Option<StructuralMethod<'a>>, ()> {
    let (role, traversal) = if op == CoreOp::Fold {
        (ContextMethod::Fold, None)
    } else if let Some(form) = ContextForm::alias(op)
        .or_else(|| op.context_signature().map(|sig| sig.form))
        .filter(|form| form.collects())
    {
        (ContextMethod::Traverse, Some(form))
    } else {
        return Ok(None);
    };
    let Some(source) = inputs.last().copied() else {
        return Ok(None);
    };
    if source.array_element().is_some() {
        return Ok(None);
    }
    let Some((owner, arguments)) = source.nominal_parts() else {
        return Ok(None);
    };
    let position = *program.nominal_payload_positions.get(owner).ok_or(())?;
    let item = arguments.get(position).ok_or(())?;
    let selected = StructuralMethod {
        role,
        symbol: *program
            .contextual_methods
            .get(&(owner.clone(), role))
            .ok_or(())?,
        identity_item: (traversal == Some(ContextForm::Collect)).then_some(item),
    };
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Ok(Some(selected));
    }
    let valid = match (traversal, inputs) {
        (None, [Type::Fun(acc, tail), seed, _]) => match tail.as_ref() {
            Type::Fun(a, next) => {
                relational_same(acc, seed)
                    && relational_same(a, item)
                    && relational_same(next, seed)
                    && relational_same(seed, output)
            }
            _ => false,
        },
        (Some(form), _) => {
            let inner = match (form, inputs) {
                (ContextForm::Traverse, [Type::Fun(input, result), _])
                    if relational_same(input, item) =>
                {
                    effect_payload(program, op, abstract_effect, result.as_ref())
                }
                (ContextForm::Collect, [_]) => effect_payload(program, op, abstract_effect, item),
                _ => None,
            };
            let (Some((inner, fixed_in)), Some((shape, fixed_out))) =
                (inner, effect_payload(program, op, abstract_effect, output))
            else {
                return Err(());
            };
            let fixed = match (fixed_in, fixed_out) {
                (None, None) => true,
                (Some(a), Some(b)) => relational_same(a, b),
                _ => false,
            };
            fixed
                && checked_nominal_payload(shape, owner, position, arguments, relational_same)
                    .is_some_and(|value| relational_same(inner, value))
        }
        _ => false,
    };
    valid.then_some(Some(selected)).ok_or(())
}

fn effect_payload<'a>(
    program: &super::HirProgram,
    op: CoreOp,
    head: Option<u32>,
    ty: &'a Type,
) -> Option<(&'a Type, Option<&'a Type>)> {
    match (head, ty) {
        (Some(head), Type::ApplyCtor(actual, value)) if head == *actual => {
            Some((value.as_ref(), None))
        }
        (None, ty) if matches!(op, CoreOp::ContextTraverse | CoreOp::ContextCollect) => {
            let (owner, args) = ty.nominal_parts()?;
            let [item] = args else { return None };
            program
                .ordered_effects
                .contains_key(owner)
                .then_some((item, None))
        }
        (None, ty) => {
            let kind = op.context_signature()?.kind;
            if ContextKind::outer(ty) == Some(kind)
                && kind.supports(ContextCapability::TraversalEffect)
            {
                kind.parts(ty)
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "nominal_structures_tests.rs"]
mod tests;
