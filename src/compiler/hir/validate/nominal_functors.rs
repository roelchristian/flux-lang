//! Independent HIR admission for nominal Functor method evidence.
use super::{invalid, operations::relational_same, Error, HirProgram, Span};
use crate::{
    hir::{program::NominalLayout, ExprKind, Target},
    resolve::SymbolId,
    types::{valid_nominal_map_scheme, Type},
};
use std::collections::HashMap;

pub(super) fn signature(
    p: &HirProgram,
    method: SymbolId,
    callback: &Type,
    input: &Type,
    output: &Type,
    span: Span,
) -> Result<(), Error> {
    let invalid = || invalid(span, "invalid nominal Functor map instance");
    let Some((owner, [source])) = input.nominal_parts() else {
        return Err(invalid());
    };
    if p.functor_methods.get(owner) != Some(&method) {
        return Err(invalid());
    }
    if *callback == Type::Never && *output == Type::Never {
        return Ok(());
    }
    let Type::Fun(a, b) = callback else {
        return Err(invalid());
    };
    let Some((actual, [mapped])) = output.nominal_parts() else {
        return Err(invalid());
    };
    if actual != owner || !relational_same(source, a) || !relational_same(mapped, b) {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn reference(
    p: &HirProgram,
    method: SymbolId,
    ty: &Type,
    at: Span,
) -> Result<(), Error> {
    let Type::Fun(callback, rest) = ty else {
        return Err(invalid(at, "nominal map reference needs two arguments"));
    };
    let Type::Fun(input, output) = rest.as_ref() else {
        return Err(invalid(at, "nominal map reference needs two arguments"));
    };
    signature(p, method, callback, input, output, at)
}

pub(super) fn validate(p: &HirProgram, begins: &[usize]) -> Result<(), Error> {
    if p.functor_methods.is_empty() {
        return Ok(());
    }
    let roots: HashMap<_, _> = p.groups.iter().flatten().map(|d| (d.symbol, d)).collect();
    for (owner, symbol) in &p.functor_methods {
        let def = roots
            .get(symbol)
            .ok_or_else(|| invalid(Span::default(), "nominal map has no root callable"))?;
        let record = matches!(p.nominal_schemas.get(owner),
            Some(NominalLayout::Parametric { params, .. }) if params.len() == 1);
        let sum = p.constructors.iter().any(|(id, constructor)| {
            &constructor.owner == owner
                && p.constructor_parameters
                    .get(id)
                    .is_some_and(|params| params.len() == 1)
        });
        if !(record || sum)
            || def.formals.len() != 2
            || !valid_nominal_map_scheme(owner, &def.scheme)
        {
            return Err(invalid(def.span, "invalid checked nominal Functor method"));
        }
        let Type::Fun(_, rest) = &def.scheme.ty else {
            unreachable!("admitted map scheme")
        };
        let Type::Fun(_, output) = rest.as_ref() else {
            unreachable!("admitted map arity")
        };
        let body = &p.arena[def.body.0];
        if body.ty != Type::Never && !relational_same(&body.ty, output) {
            return Err(invalid(
                body.span,
                "nominal map body disagrees with its checked signature",
            ));
        }
        // Methods may be called by an eager initializer without an authored
        // dependency edge. They are preinstalled as closures, so a selected
        // method cannot read any other root binding. Local lexical recursion,
        // parameter-callback calls, constructors and direct self recursion are
        // admitted. Opaque witness dispatch is not admitted inside a method.
        for node in &p.arena[begins[def.body.0]..=def.body.0] {
            let references_root = match &node.kind {
                ExprKind::Load(id)
                | ExprKind::Call(Target::Symbol(id), _)
                | ExprKind::Reference(Target::Symbol(id)) => id != symbol && roots.contains_key(id),
                ExprKind::Call(Target::NominalMap(_) | Target::Contextual(..), _)
                | ExprKind::Reference(Target::NominalMap(_) | Target::Contextual(..)) => true,
                _ => false,
            };
            if references_root {
                return Err(invalid(
                    node.span,
                    "nominal Functor map cannot capture another root binding or contextual method",
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn reject_native_fallback(
    p: &HirProgram,
    inputs: &[&Type],
    output: &Type,
    span: Span,
) -> Result<(), Error> {
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Ok(());
    }
    let source = inputs[1];
    let registered = source
        .nominal_parts()
        .is_some_and(|(owner, _)| p.functor_methods.contains_key(owner));
    if matches!(source, Type::ApplyCtor(..)) || registered {
        return Err(invalid(
            span,
            "checked contextual map cannot use native collection fallback",
        ));
    }
    Ok(())
}
