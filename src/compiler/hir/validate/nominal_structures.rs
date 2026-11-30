//! Independent equations for contextual operators over source structures.
use super::{
    capabilities::CheckedCapabilities, invalid, operations::relational_same, Error, Span, Type,
};
use crate::core::operation::{ContextCapability, ContextForm, ContextKind, ContextMethod, CoreOp};
use crate::types::checked_nominal_payload;

pub(super) fn signature(
    capabilities: &CheckedCapabilities<'_>,
    op: CoreOp,
    abstract_effect: Option<u32>,
    inputs: &[&Type],
    output: &Type,
    at: Span,
) -> Result<bool, Error> {
    let (role, traversal) = if op == CoreOp::Fold {
        (ContextMethod::Fold, None)
    } else if let Some(form) = ContextForm::alias(op)
        .or_else(|| op.context_signature().map(|sig| sig.form))
        .filter(|form| form.collects())
    {
        (ContextMethod::Traverse, Some(form))
    } else {
        return Ok(false);
    };
    let Some(source) = inputs.last().copied() else {
        return Ok(false);
    };
    if source.array_element().is_some() {
        return Ok(false);
    }
    let Some((owner, arguments)) = source.nominal_parts() else {
        return Ok(false);
    };
    let p = capabilities.program;
    let bad = || invalid(at, "invalid checked nominal structural signature");
    let position = *p.nominal_payload_positions.get(owner).ok_or_else(bad)?;
    let item = arguments.get(position).ok_or_else(bad)?;
    if capabilities.nominal_arity(owner) != Some(arguments.len())
        || !p.contextual_methods.contains_key(&(owner.clone(), role))
    {
        return Err(bad());
    }
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Ok(true);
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
                    effect_payload(capabilities, op, abstract_effect, result.as_ref())
                }
                (ContextForm::Collect, [_]) => {
                    effect_payload(capabilities, op, abstract_effect, item)
                }
                _ => None,
            };
            let (Some((inner, fixed_in)), Some((shape, fixed_out))) = (
                inner,
                effect_payload(capabilities, op, abstract_effect, output),
            ) else {
                return Err(bad());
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
    valid.then_some(()).ok_or_else(bad)?;
    capabilities.require_nominal_role(role, source, at)?;
    Ok(true)
}

fn effect_payload<'a>(
    capabilities: &CheckedCapabilities<'_>,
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
            capabilities
                .program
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
