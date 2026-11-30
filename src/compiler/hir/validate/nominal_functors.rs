//! Independent HIR admission for source contextual method evidence.
use super::{invalid, operations::relational_same, Error, HirProgram, Span};
use crate::{
    core::operation::ContextMethod,
    hir::program::NominalLayout,
    resolve::SymbolId,
    types::{valid_nominal_context_scheme, NominalId, Type},
};
use std::collections::HashMap;

pub(super) fn signature(
    p: &HirProgram,
    role: ContextMethod,
    method: SymbolId,
    inputs: &[&Type],
    output: &Type,
    span: Span,
) -> Result<(), Error> {
    let invalid = || {
        invalid(
            span,
            if role == ContextMethod::Map {
                "invalid nominal Functor map instance"
            } else {
                "invalid nominal contextual method instance"
            },
        )
    };
    let selector = if role == ContextMethod::Pure {
        output
    } else {
        inputs[1]
    };
    let Some((owner, [_])) = selector.nominal_parts() else {
        return Err(invalid());
    };
    if p.contextual_methods.get(&(owner.clone(), role)) != Some(&method) {
        return Err(invalid());
    }
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Ok(());
    }
    let result = super::contextual::contextual_equations(
        role.form(),
        inputs,
        output,
        nominal_contextual_parts(owner, output).ok_or_else(invalid)?,
        |ty| nominal_contextual_parts(owner, ty),
        |_| None,
        false,
    );
    (result == Some(true)).then_some(()).ok_or_else(invalid)
}

fn nominal_contextual_parts<'a>(owner: &NominalId, ty: &'a Type) -> Option<&'a Type> {
    let (actual, [item]) = ty.nominal_parts()? else {
        return None;
    };
    (actual == owner).then_some(item)
}

pub(super) fn reference(
    p: &HirProgram,
    role: ContextMethod,
    method: SymbolId,
    mut ty: &Type,
    at: Span,
) -> Result<(), Error> {
    let mut inputs = Vec::with_capacity(role.arity());
    for _ in 0..role.arity() {
        let Type::Fun(input, next) = ty else {
            return Err(invalid(
                at,
                "incomplete nominal contextual method reference",
            ));
        };
        inputs.push(input.as_ref());
        ty = next;
    }
    signature(p, role, method, &inputs, ty, at)
}

pub(super) fn validate(p: &HirProgram) -> Result<(), Error> {
    if p.contextual_methods.is_empty() {
        return Ok(());
    }
    let roots: HashMap<_, _> = p.groups.iter().flatten().map(|d| (d.symbol, d)).collect();
    for ((owner, role), symbol) in &p.contextual_methods {
        let registered = |method| p.contextual_methods.contains_key(&(owner.clone(), method));
        if matches!(
            role,
            ContextMethod::Pure | ContextMethod::Apply | ContextMethod::Bind
        ) && !(registered(ContextMethod::Map)
            && registered(ContextMethod::Pure)
            && registered(ContextMethod::Apply))
        {
            return Err(invalid(
                Span::default(),
                "incomplete checked nominal Applicative instance",
            ));
        }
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
            || def.formals.len() != role.arity()
            || !valid_nominal_context_scheme(owner, *role, &def.scheme)
        {
            return Err(invalid(
                def.span,
                "invalid checked nominal contextual method",
            ));
        }
        let mut output = &def.scheme.ty;
        for _ in &def.formals {
            let Type::Fun(_, next) = output else {
                unreachable!("admitted context method arity")
            };
            output = next;
        }
        let body = &p.arena[def.body.0];
        if body.ty != Type::Never && !relational_same(&body.ty, output) {
            return Err(invalid(
                body.span,
                "nominal map body disagrees with its checked signature",
            ));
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
    let registered = source.nominal_parts().is_some_and(|(owner, _)| {
        p.contextual_methods
            .contains_key(&(owner.clone(), ContextMethod::Map))
    });
    if matches!(source, Type::ApplyCtor(..)) || registered {
        return Err(invalid(
            span,
            "checked contextual map cannot use native collection fallback",
        ));
    }
    Ok(())
}
