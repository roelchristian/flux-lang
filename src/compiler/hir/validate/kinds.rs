//! Independently admit unary-head slots in nominal types and templates.
use super::{capabilities::CheckedCapabilities, invalid, Error, HirProgram, Span};
use crate::hir::program::NominalLayout;
use crate::types::{ConstructorHead, NominalId, Type};

pub(super) fn value(caps: &CheckedCapabilities<'_>, ty: &Type, at: Span) -> Result<(), Error> {
    checked(caps, ty, false)
        .then_some(())
        .ok_or_else(|| invalid(at, "invalid HIR unary constructor argument kind"))
}

fn constructor_slot(program: &HirProgram, owner: &NominalId, index: usize) -> bool {
    program
        .nominal_constructor_positions
        .get(owner)
        .is_some_and(|positions| positions.contains(&index))
}

fn checked(caps: &CheckedCapabilities<'_>, ty: &Type, head_slot: bool) -> bool {
    use Type::*;
    if head_slot {
        let Constructor(head) = ty else {
            return false;
        };
        return match head.as_ref() {
            ConstructorHead::Named(owner) => {
                caps.nominal_arity(owner) == Some(1) && !constructor_slot(caps.program, owner, 0)
            }
            ConstructorHead::NamedFixed(head) => {
                caps.nominal_arity(&head.owner) == Some(head.fixed.len() + 1)
                    && caps.program.nominal_payload_positions.get(&head.owner)
                        == Some(&head.position)
                    && head.position <= head.fixed.len()
                    && !constructor_slot(caps.program, &head.owner, head.position)
                    && head.fixed.iter().enumerate().all(|(i, fixed)| {
                        let slot = i + usize::from(i >= head.position);
                        checked(
                            caps,
                            fixed,
                            constructor_slot(caps.program, &head.owner, slot),
                        )
                    })
            }
            _ => head
                .fixed_arguments()
                .iter()
                .all(|arg| checked(caps, arg, false)),
        };
    }
    match ty {
        Constructor(_) => false,
        Seq(t) | Table(t) | Optional(t) | Action(t) | ApplyCtor(_, t) => checked(caps, t, false),
        Dict(a, b) | Fun(a, b) | Result(a, b) => checked(caps, a, false) && checked(caps, b, false),
        Tuple(items) => items.iter().all(|item| checked(caps, item, false)),
        Record(row) => row
            .fields
            .iter()
            .all(|(_, field)| checked(caps, field, false)),
        Applied(owner, args) => match caps.program.nominal_constructor_positions.get(owner) {
            Some(positions) => {
                caps.nominal_arity(owner) == Some(args.len())
                    && args
                        .iter()
                        .enumerate()
                        .all(|(i, arg)| checked(caps, arg, positions.contains(&i)))
            }
            None => args.iter().all(|arg| checked(caps, arg, false)),
        },
        Nominal(owner) => !caps
            .program
            .nominal_constructor_positions
            .contains_key(owner),
        Var(_) | Prim(_) | Never => true,
    }
}

fn parameter_uses(
    caps: &CheckedCapabilities<'_>,
    owner: &NominalId,
    params: &[u32],
    template: &Type,
) -> bool {
    template
        .find_map(|ty| {
            let wrong = match ty {
                Type::Var(id) => params
                    .iter()
                    .position(|p| p == id)
                    .is_none_or(|i| constructor_slot(caps.program, owner, i)),
                t if t.constructor_variable_id().is_some() => {
                    let id = t.constructor_variable_id().expect("constructor variable");
                    params
                        .iter()
                        .position(|p| *p == id)
                        .is_none_or(|i| !constructor_slot(caps.program, owner, i))
                }
                Type::Record(row) => row.tail.is_some(),
                _ => false,
            };
            wrong.then_some(())
        })
        .is_none()
}

pub(super) fn templates(caps: &CheckedCapabilities<'_>) -> Result<(), Error> {
    let p = caps.program;
    let at = Span::default();
    for (owner, positions) in &p.nominal_constructor_positions {
        if positions.is_empty()
            || !caps
                .nominal_arity(owner)
                .is_some_and(|arity| positions.iter().all(|&i| i < arity))
            || p.nominal_payload_positions
                .get(owner)
                .is_some_and(|position| positions.contains(position))
        {
            return Err(invalid(
                at,
                "invalid HIR nominal constructor parameter declaration",
            ));
        }
    }
    for (owner, layout) in &p.nominal_schemas {
        let (params, fields) = match layout {
            NominalLayout::Parametric { params, template } => {
                (params.as_slice(), template.fields.as_slice())
            }
            NominalLayout::Closed(layout) => match layout.as_ref() {
                crate::hir::TableSchema::Named(fields) => (&[][..], fields.as_slice()),
                _ => continue,
            },
        };
        for (_, ty) in fields {
            value(caps, ty, at)?;
            if !parameter_uses(caps, owner, params, ty) {
                return Err(invalid(
                    at,
                    "HIR nominal field uses the wrong parameter kind",
                ));
            }
        }
    }
    for (id, ctor) in &p.constructors {
        let params = p
            .constructor_parameters
            .get(id)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for ty in &ctor.payload {
            value(caps, ty, at)?;
            if !parameter_uses(caps, &ctor.owner, params, ty) {
                return Err(invalid(
                    at,
                    "HIR nominal variant uses the wrong parameter kind",
                ));
            }
        }
    }
    Ok(())
}

/// Verify the concrete payload substitution, not just the kind of its
/// nominal result. Constructor calls and references can be edited directly.
pub(super) fn variant(
    p: &HirProgram,
    id: crate::resolve::SymbolId,
    args: Option<&[crate::hir::ExprId]>,
    mut ty: &Type,
    at: Span,
) -> Result<(), Error> {
    if p.nominal_constructor_positions.is_empty() {
        return Ok(());
    }
    let ctor = super::constructor(p, id, at)?;
    let subject = p.nominal_constructor_positions.contains_key(&ctor.owner);
    let mut input = Vec::new();
    if let Some(args) = args {
        input.extend(args.iter().map(|id| &p.node(*id).ty));
    } else {
        for _ in &ctor.payload {
            let Type::Fun(head, tail) = ty else {
                return if subject {
                    Err(invalid(at, "incomplete HIR kinded constructor reference"))
                } else {
                    Ok(())
                };
            };
            input.push(head.as_ref());
            ty = tail;
        }
    }
    let output = ty.nominal_parts();
    if !subject
        && !output.is_some_and(|(owner, _)| p.nominal_constructor_positions.contains_key(owner))
    {
        return Ok(());
    }
    if *ty == Type::Never && args.is_some() && input.contains(&&Type::Never) {
        return Ok(());
    }
    let failure = || {
        invalid(
            at,
            "HIR variant payload does not match its kinded nominal instance",
        )
    };
    let (_, actual) = output
        .filter(|(owner, _)| *owner == &ctor.owner)
        .ok_or_else(failure)?;
    let formals = p
        .constructor_parameters
        .get(&id)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let payload =
        Type::instantiate_templates(&ctor.payload, formals, actual).ok_or_else(failure)?;
    (payload.len() == input.len()
        && payload
            .iter()
            .zip(input)
            .all(|(expected, actual)| super::operations::relational_same(expected, actual)))
    .then_some(())
    .ok_or_else(failure)
}
