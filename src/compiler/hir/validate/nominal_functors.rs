//! Independent HIR admission for source contextual method evidence.
use super::{
    capabilities::CheckedCapabilities, invalid, operations::relational_same, Error, HirProgram,
    Span,
};
use crate::{
    core::operation::ContextMethod,
    resolve::SymbolId,
    types::{checked_nominal_payload, valid_nominal_context_scheme, Type},
};
use std::collections::HashMap;

fn checked_selector<'ty>(
    program: &HirProgram,
    role: ContextMethod,
    method: SymbolId,
    inputs: &[&'ty Type],
    output: &'ty Type,
) -> Option<&'ty Type> {
    let selector = if role == ContextMethod::Pure {
        output
    } else {
        *inputs.get(1)?
    };
    let (owner, fixed_template) = selector.nominal_parts()?;
    let position = *program.nominal_payload_positions.get(owner)?;
    if position >= fixed_template.len()
        || program.contextual_methods.get(&(owner.clone(), role)) != Some(&method)
    {
        return None;
    }
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Some(selector);
    }
    let result = super::contextual::contextual_equations(
        role.form()?,
        inputs,
        output,
        checked_nominal_payload(output, owner, position, fixed_template, relational_same)?,
        |ty| checked_nominal_payload(ty, owner, position, fixed_template, relational_same),
        |_| None,
        false,
    );
    (result == Some(true)).then_some(selector)
}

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
    let selector =
        checked_selector(capabilities.program, role, method, inputs, output).ok_or_else(invalid)?;
    let (owner, arguments) = selector.nominal_parts().ok_or_else(invalid)?;
    if capabilities.nominal_arity(owner) != Some(arguments.len()) {
        return Err(invalid());
    }
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Ok(());
    }
    capabilities.require_nominal_role(role, selector, span)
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

pub(in crate::compiler::hir) fn nominal_method_arrow(
    program: &HirProgram,
    role: ContextMethod,
    method: SymbolId,
    mut signature: &Type,
) -> bool {
    let mut inputs = [signature; 2];
    let Some(inputs) = inputs.get_mut(..role.arity()) else {
        return false;
    };
    for operand in inputs.iter_mut() {
        let Type::Fun(input, next) = signature else {
            return false;
        };
        *operand = input;
        signature = next;
    }
    checked_selector(program, role, method, inputs, signature).is_some()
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
