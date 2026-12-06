//! Independent admission of concrete and constructor-polymorphic contextual operations.
use super::{
    invalid,
    operations::{fun_type, relational_same},
    CoreOp, Error, Prim, Span, Type,
};
use crate::core::operation::{ContextForm, ContextKind, TraversalShape};

pub(super) fn uses_contextual_signature(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        ComposedWrap | ComposedUnwrap | SequencePairMap | AlignedMap
    ) || op.context_signature().is_some()
        || op.optional_utility()
        || op.sequence_window_map()
        || matches!(op, Map | ResOk | ResultFailure | Iterate | Fold | Execute)
}

pub(in crate::compiler::hir) fn contextual_signature(
    op: CoreOp,
    inputs: &[&Type],
    output: &Type,
    span: Span,
) -> Result<(), Error> {
    use CoreOp::*;
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Ok(());
    }
    let contextual = |ty: &Type| {
        matches!(ty, Type::Optional(_) | Type::Result(..) | Type::Action(_))
            || ContextKind::outer(ty).is_some_and(|kind| kind.composed().is_some())
    };
    if op == Map {
        let needs_dispatch = |ty: &Type| contextual(ty) || ty.stream_element().is_some();
        if !inputs.get(1).is_some_and(|ty| needs_dispatch(ty)) && !needs_dispatch(output) {
            // Other existing overloads keep their present validator. Action
            // and stream mapping have their own admitted operation identities.
            return Ok(());
        }
    }
    let unary = |function: &Type, input: &Type, output: &Type| {
        fun_type(function)
            .is_some_and(|(a, b)| relational_same(a, input) && relational_same(b, output))
    };
    let op = match (op, output) {
        (Map, Type::Optional(_)) => OptMap,
        (Map, Type::Result(..)) => ResMap,
        _ => op,
    };
    let valid = if let Some(signature) = op.context_signature() {
        // Independently extract the constructor payloads from the admitted
        // types. Never trust the inference path's operation selection.
        let kind = signature.kind;
        let check = || {
            let output_kind = if signature.form == ContextForm::Unwrap {
                kind.composed()?.0
            } else {
                kind
            };
            let (payload, error) = output_kind.parts(output)?;
            let valid = match (signature.form, inputs) {
                (ContextForm::Wrap, [source]) => relational_same(
                    contextual_payload(kind.composed()?.0, source, error)?,
                    payload,
                ),
                (ContextForm::Unwrap, [source]) => {
                    relational_same(contextual_payload(kind, source, error)?, payload)
                }
                (ContextForm::Lift, [Type::Action(source)]) if kind.composed().is_some() => {
                    relational_same(source, payload)
                }
                (ContextForm::FromInner, [source]) => relational_same(
                    contextual_payload(kind.composed()?.1, source, error)?,
                    payload,
                ),
                (ContextForm::Recover, [handler, source]) if kind.composed().is_some() => {
                    let (incoming, incoming_error) = kind.parts(source)?;
                    let unit = Type::Prim(Prim::Unit);
                    relational_same(incoming, payload)
                        && unary(handler, incoming_error.unwrap_or(&unit), output)
                }
                (ContextForm::Bimap, [success, failure, source]) => {
                    let (input, incoming_error) = kind.parts(source)?;
                    unary(success, input, payload) && unary(failure, incoming_error?, error?)
                }
                _ => {
                    return contextual_equations(
                        signature.form,
                        inputs,
                        output,
                        payload,
                        |ty| contextual_payload(kind, ty, error),
                        |ty| signature.traversal_shape(ty),
                        op == Present,
                    )
                }
            };
            Some(valid)
        };
        check() == Some(true)
    } else {
        match (op, inputs, output) {
            (Fold, [callback, seed, source], out) => {
                // Existing sequence/dense admission stays untouched. The new
                // source shapes use the accumulator-first callback contract.
                TraversalShape::of(source)
                    .filter(|shape| {
                        !matches!(shape, TraversalShape::Sequence | TraversalShape::Dense)
                    })
                    .is_none_or(|shape| {
                        shape.parts(source).is_some_and(|(item, _)| {
                            relational_same(seed, out)
                                && fun_type(callback).is_some_and(|(first, rest)| {
                                    relational_same(first, seed) && unary(rest, item, out)
                                })
                        })
                    })
            }
            (OptOrElse, [deferred, source @ Type::Optional(_)], Type::Optional(_)) => {
                relational_same(source, output) && unary(deferred, &Type::Prim(Prim::Unit), output)
            }
            (OptFilter, [predicate, source @ Type::Optional(item)], Type::Optional(_)) => {
                relational_same(source, output) && unary(predicate, item, &Type::Prim(Prim::B))
            }
            (OptFold, [absent, present, Type::Optional(item)], _) => {
                unary(absent, &Type::Prim(Prim::Unit), output) && unary(present, item, output)
            }
            (OptJoin, [Type::Optional(inner)], Type::Optional(_)) => relational_same(inner, output),
            (OptZip, [Type::Optional(left), Type::Optional(right)], Type::Optional(item)) => {
                matches!(item.as_ref(), Type::Tuple(items) if matches!(items.as_slice(),
                    [a, b] if relational_same(a, left) && relational_same(b, right)))
            }
            (OptGuard, [Type::Prim(Prim::B)], Type::Optional(item)) => {
                item.as_ref() == &Type::Prim(Prim::Unit)
            }
            (Execute, [Type::Action(item)], _) => relational_same(item, output),
            (Execute, [source], Type::Result(item, error)) => {
                source
                    .actres_parts()
                    .is_some_and(|(source_error, source_item)| {
                        relational_same(source_error, error) && relational_same(source_item, item)
                    })
            }
            (Execute, [source], Type::Optional(item)) => source
                .actopt_item()
                .is_some_and(|source_item| relational_same(source_item, item)),
            (ResultFailure, [item], Type::Result(_, err)) => relational_same(item, err),
            (ResOk, [Type::Result(..)], Type::Prim(Prim::B)) => true,
            (
                SequenceWindowMap | SequenceBlockMap,
                [Type::Prim(Prim::N), callback, source @ Type::Seq(_)],
                Type::Seq(out),
            )
            | (
                PrefixWindowMap | SuffixWindowMap,
                [callback, source @ Type::Seq(_)],
                Type::Seq(out),
            ) => unary(callback, source, out),
            (AlignedMap, [callback, Type::Tuple(sources)], out) => {
                let part: fn(&Type) -> Option<&Type> = if matches!(out, Type::Seq(_)) {
                    |ty| match ty {
                        Type::Seq(item) => Some(item),
                        _ => None,
                    }
                } else {
                    Type::array_element
                };
                if !(2..=crate::core::applicatio::MAX_ALIGNED_WIDTH).contains(&sources.len()) {
                    false
                } else {
                    let rest = sources.iter().try_fold(*callback, |fun, source| {
                        let (formal, rest) = fun_type(fun)?;
                        relational_same(formal, part(source)?).then_some(rest)
                    });
                    rest.zip(part(out))
                        .is_some_and(|(result, out)| relational_same(result, out))
                }
            }
            (SequencePairMap, [callback, Type::Seq(left), Type::Seq(right)], Type::Seq(out)) => {
                fun_type(callback)
                    .is_some_and(|(a, next)| relational_same(a, left) && unary(next, right, out))
            }
            (Iterate, [Type::Prim(Prim::N), callback, seed], out) => {
                relational_same(seed, out) && unary(callback, seed, out)
            }
            _ => false,
        }
    };
    if valid {
        Ok(())
    } else {
        Err(invalid(
            span,
            "HIR contextual operation disagrees with its checked signature",
        ))
    }
}

/// Re-derive the equations of a same-constructor operation independently of
/// the inference signature. The supplied projection must verify the complete
/// context identity, including fixed type parameters, at each occurrence.
pub(super) fn contextual_equations<'a>(
    form: ContextForm,
    inputs: &[&'a Type],
    output: &Type,
    payload: &Type,
    contextual: impl Fn(&'a Type) -> Option<&'a Type>,
    structure: impl Fn(&'a Type) -> Option<TraversalShape>,
    allow_bottom_pure: bool,
) -> Option<bool> {
    let unary = |function: &Type, input: &Type, output: &Type| {
        fun_type(function)
            .is_some_and(|(a, b)| relational_same(a, input) && relational_same(b, output))
    };
    Some(match (form, inputs) {
        // The historical optional constructor can retain its wrapper type
        // for a diverging payload. A productive value must always match.
        (ContextForm::Pure, [value]) => {
            (allow_bottom_pure && **value == Type::Never) || relational_same(value, payload)
        }
        (ContextForm::Map, [callback, source]) => unary(callback, contextual(source)?, payload),
        (ContextForm::Apply, [function, argument]) => {
            unary(contextual(function)?, contextual(argument)?, payload)
        }
        (ContextForm::Join, [source]) => relational_same(contextual(source)?, output),
        (ContextForm::Lift2, [callback, left, right]) => {
            let (first, rest) = fun_type(callback)?;
            relational_same(first, contextual(left)?) && unary(rest, contextual(right)?, payload)
        }
        (ContextForm::Bind, [callback, source]) => unary(callback, contextual(source)?, output),
        (ContextForm::Traverse, [callback, source]) => {
            let shape = structure(source)?;
            let (source_item, source_fixed) = shape.parts(source)?;
            let (output_item, output_fixed) = shape.parts(payload)?;
            let (input, next) = fun_type(callback)?;
            same_fixed_parameter(source_fixed, output_fixed)
                && relational_same(input, source_item)
                && relational_same(contextual(next)?, output_item)
        }
        (ContextForm::Collect, [source]) => {
            let shape = structure(source)?;
            let (source_item, source_fixed) = shape.parts(source)?;
            let (output_item, output_fixed) = shape.parts(payload)?;
            same_fixed_parameter(source_fixed, output_fixed)
                && relational_same(contextual(source_item)?, output_item)
        }
        _ => false,
    })
}

/// An abstract target never carries a concrete identity. Check the head against
/// every contextual occurrence; the lexical capability is admitted separately.
pub(in crate::compiler::hir) fn abstract_contextual_signature(
    op: CoreOp,
    head: u32,
    inputs: &[&Type],
    output: &Type,
    at: Span,
) -> Result<crate::types::Class, Error> {
    let bad = || {
        invalid(
            at,
            "invalid HIR constructor evidence or contextual signature",
        )
    };
    let form = ContextForm::evidence_form(op).ok_or_else(bad)?;
    let capability = form.capability().ok_or_else(bad)?;
    fn payload(ty: &Type, head: u32) -> Option<&Type> {
        match ty {
            Type::ApplyCtor(actual, item) if *actual == head => Some(item.as_ref()),
            _ => None,
        }
    }
    if contextual_equations(
        form,
        inputs,
        output,
        payload(output, head).ok_or_else(bad)?,
        |ty| payload(ty, head),
        |ty| TraversalShape::of(ty).filter(|shape| *shape != TraversalShape::Dense),
        false,
    ) != Some(true)
    {
        return Err(bad());
    }
    Ok(crate::types::Class::from_contextual(capability))
}

/// Read a concrete context without losing its fixed error parameter.
fn contextual_payload<'a>(
    kind: ContextKind,
    ty: &'a Type,
    error: Option<&Type>,
) -> Option<&'a Type> {
    let (item, fixed) = kind.parts(ty)?;
    same_fixed_parameter(fixed, error).then_some(item)
}

// A structural Result and an effect Result each keep their own fixed
// error type. Compare the two instances *within* each layer only.
fn same_fixed_parameter(left: Option<&Type>, right: Option<&Type>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => relational_same(left, right),
        (None, None) => true,
        _ => false,
    }
}
