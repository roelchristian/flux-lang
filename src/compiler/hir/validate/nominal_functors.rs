//! Independent HIR admission for source contextual method evidence.
use super::{
    capabilities::CheckedCapabilities, invalid, operations::relational_same, Error, HirProgram,
    Span,
};
use crate::{
    core::operation::ContextMethod,
    resolve::SymbolId,
    types::{
        checked_nominal_payload, nominal_functor_requirements, valid_nominal_context_scheme, Class,
        Prim, Type,
    },
};
use std::collections::HashMap;

pub(super) fn signature(
    capabilities: &CheckedCapabilities<'_>,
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
    let p = capabilities.program;
    let selector = if role == ContextMethod::Pure {
        output
    } else {
        inputs.get(1).copied().ok_or_else(invalid)?
    };
    let (owner, fixed_template) = selector.nominal_parts().ok_or_else(invalid)?;
    let position = p
        .nominal_payload_positions
        .get(owner)
        .copied()
        .ok_or_else(invalid)?;
    if capabilities.nominal_arity(owner) != Some(fixed_template.len())
        || position >= fixed_template.len()
        || p.contextual_methods.get(&(owner.clone(), role)) != Some(&method)
    {
        return Err(invalid());
    }
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Ok(());
    }
    let result = super::contextual::contextual_equations(
        role.form().ok_or_else(invalid)?,
        inputs,
        output,
        checked_nominal_payload(output, owner, position, fixed_template, relational_same)
            .ok_or_else(invalid)?,
        |ty| checked_nominal_payload(ty, owner, position, fixed_template, relational_same),
        |_| None,
        false,
    );
    (result == Some(true)).then_some(()).ok_or_else(invalid)?;
    if role == ContextMethod::Map && p.nominal_constructor_positions.contains_key(owner) {
        let mut instance = fixed_template.to_vec();
        instance[position] = Type::Prim(Prim::Unit);
        capabilities.require(
            Class::Functor,
            &Type::Applied(owner.clone(), instance),
            span,
        )?;
    }
    Ok(())
}

pub(super) fn reference(
    capabilities: &CheckedCapabilities<'_>,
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
    signature(capabilities, role, method, &inputs, ty, at)
}

pub(super) fn validate(capabilities: &CheckedCapabilities<'_>) -> Result<(), Error> {
    let p = capabilities.program;
    if p.nominal_payload_positions.keys().any(|owner| {
        ![ContextMethod::Map, ContextMethod::Fold]
            .iter()
            .any(|role| p.contextual_methods.contains_key(&(owner.clone(), *role)))
    }) {
        return Err(invalid(
            Span::default(),
            "unexpected nominal payload registration",
        ));
    }
    if p.contextual_methods.is_empty() {
        return Ok(());
    }
    let roots: HashMap<_, _> = p.groups.iter().flatten().map(|d| (d.symbol, d)).collect();
    for ((owner, role), symbol) in &p.contextual_methods {
        let registered = |method| p.contextual_methods.contains_key(&(owner.clone(), method));

        if *role == ContextMethod::Traverse
            && !(registered(ContextMethod::Map) && registered(ContextMethod::Fold))
        {
            return Err(invalid(
                Span::default(),
                "incomplete checked nominal Traversable instance",
            ));
        }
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
        let shape = capabilities
            .nominal_arity(owner)
            .zip(p.nominal_payload_positions.get(owner).copied());
        if def.formals.len() != role.arity()
            || !shape.is_some_and(|(arity, position)| {
                position < arity
                    && valid_nominal_context_scheme(
                        owner,
                        arity,
                        position,
                        p.nominal_constructor_positions.get(owner),
                        *role,
                        &def.scheme,
                    )
            })
        {
            return Err(invalid(
                def.span,
                "invalid checked nominal contextual method",
            ));
        }
        if *role == ContextMethod::Map {
            let position = p.nominal_payload_positions[owner];
            let requirements = nominal_functor_requirements(
                position,
                p.nominal_constructor_positions.get(owner),
                &def.scheme,
            )
            .expect("admitted map scheme");
            if !requirements.is_empty()
                && p.contextual_methods
                    .keys()
                    .any(|(candidate, role)| candidate == owner && *role != ContextMethod::Map)
            {
                return Err(invalid(
                    def.span,
                    "a conditional nominal Functor cannot register other contextual methods",
                ));
            }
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
