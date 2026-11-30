//! Option and Result combinators. Callback evidence comes from checked call sites.
use super::{
    error, fun_arg, invariant, operation_arity, succeeded, CoreOp, Eval, Failure, Rc, Span, Type,
    R, V,
};
use crate::hir_eval::resources::{SharedValues, TrackedVec};

#[path = "contexts.rs"]
mod contexts;

pub(super) fn handles(op: CoreOp) -> bool {
    use CoreOp::*;
    op.pure_context_combinator()
        || matches!(
            op,
            OptMap
                | OptBind
                | OptResult
                | ResMap
                | ResBind
                | ResMapErr
                | ResCollect
                | ResPartition
                | ResOk
                | ResOptional
                | ResultSuccess
                | ResultFailure
        )
}

pub(super) fn apply(
    op: CoreOp,
    operands: Vec<V>,
    types: &[Type],
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    eval.tick(span)?;
    if operands.len() != operation_arity(op, span)? {
        return Err(invariant(span, "invalid checked combinator arity"));
    }
    if op.pure_context_combinator() || contexts::nonsequence_shape(op, types).is_some() {
        return contexts::apply(op, &operands, types, output, eval, span);
    }
    let wrong = || invariant(span, "invalid checked option/result combinator operands");
    let mut operands = operands.into_iter();
    let first = operands.next().ok_or_else(wrong)?;
    let optional = |operand| match operand {
        V::Optional(v) => Ok(v),
        _ => Err(wrong()),
    };
    let outcome = |operand| match operand {
        V::Outcome(v) => Ok(v),
        _ => Err(wrong()),
    };
    let invoke = |eval: &mut Eval<'_>, f, arg: &Rc<V>| {
        // The lowered callback signature and the independently checked
        // container type normally agree. Prefer the container type when the
        // callback is still polymorphic (e.g. a passed builtin reference).
        let container_input = match (op, types.get(1)) {
            (OptMap | OptBind, Some(Type::Optional(input)))
            | (ResMap | ResBind, Some(Type::Result(input, _)))
            | (ResMapErr, Some(Type::Result(_, input))) => Some(input.as_ref()),
            _ => None,
        };
        let callback_input = types.first().and_then(|sig| fun_arg(sig, 0));
        let input = container_input
            .filter(|t| !matches!(t, Type::Var(_)))
            .or(callback_input)
            .or(container_input)
            .cloned();
        let callback_output = types.first().and_then(|sig| match sig {
            Type::Fun(_, result) => Some(result.as_ref()),
            _ => None,
        });
        let result = match (op, output) {
            (OptMap, Type::Optional(result))
            | (ResMap, Type::Result(result, _))
            | (ResMapErr, Type::Result(_, result)) => Some(result.as_ref()),
            (OptBind, Type::Optional(_)) | (ResBind, Type::Result(..)) => Some(output),
            _ => None,
        };
        let result = result
            .filter(|t| !matches!(t, Type::Var(_)))
            .or(callback_output)
            .or(result);
        eval.apply_checked(
            f,
            vec![arg.as_ref().clone()],
            input.map(|t| vec![t]),
            result.cloned(),
            span,
        )
    };
    Ok(match op {
        OptMap | OptBind => {
            let Some(value) = optional(operands.next().ok_or_else(wrong)?)? else {
                return Ok(V::Optional(None));
            };
            let mapped = invoke(eval, first, &value)?;
            if op == OptMap {
                V::Optional(Some(Rc::new(mapped)))
            } else {
                V::Optional(optional(mapped)?)
            }
        }
        OptResult => match optional(operands.next().ok_or_else(wrong)?)? {
            Some(value) => V::Outcome(Ok(value)),
            None => V::Outcome(Err(Failure::new(Rc::new(first), span, None))),
        },
        ResultSuccess => succeeded(first),
        ResultFailure => V::Outcome(Err(Failure::new(Rc::new(first), span, None))),
        ResMap | ResBind => match outcome(operands.next().ok_or_else(wrong)?)? {
            Ok(value) => {
                let mapped = invoke(eval, first, &value)?;
                if op == ResBind {
                    V::Outcome(outcome(mapped)?)
                } else {
                    succeeded(mapped)
                }
            }
            Err(failure) => V::Outcome(Err(failure)),
        },
        ResMapErr => match outcome(operands.next().ok_or_else(wrong)?)? {
            Ok(value) => V::Outcome(Ok(value)),
            Err(mut failure) => {
                let mapped = invoke(eval, first, &failure.payload)?;
                Rc::make_mut(&mut failure).payload = Rc::new(mapped);
                V::Outcome(Err(failure))
            }
        },
        ResCollect | ResPartition => {
            let V::Sequence(items) = first else {
                return Err(wrong());
            };
            if op == ResCollect {
                // A typed failure has no sequence result. Find the first one
                // before reserving possible output, preserving work order.
                for item in items.iter() {
                    eval.tick(span)?;
                    match item {
                        V::Outcome(Ok(_)) => (),
                        V::Outcome(Err(failure)) => return Ok(V::Outcome(Err(Rc::clone(failure)))),
                        _ => return Err(wrong()),
                    }
                }
                let values = SharedValues::try_collect(
                    items.len(),
                    span,
                    items.iter().map(|item| match item {
                        V::Outcome(Ok(value)) => Ok(value.as_ref().clone()),
                        _ => Err(wrong()),
                    }),
                )?;
                return Ok(succeeded(V::Sequence(values)));
            }
            let mut values = TrackedVec::new();
            let mut failures = TrackedVec::new();
            for item in items.iter() {
                eval.tick(span)?;
                match item {
                    V::Outcome(Ok(value)) => values
                        .try_push(value.as_ref().clone())
                        .map_err(|why| error(span, why))?,
                    V::Outcome(Err(failure)) => failures
                        .try_push(failure.payload.as_ref().clone())
                        .map_err(|why| error(span, why))?,
                    _ => return Err(wrong()),
                }
            }
            V::Tuple(SharedValues::try_collect(
                2,
                span,
                [
                    Ok(V::Sequence(SharedValues::from_tracked(values))),
                    Ok(V::Sequence(SharedValues::from_tracked(failures))),
                ],
            )?)
        }
        ResOk => V::Bool(outcome(first)?.is_ok()),
        ResOptional => V::Optional(outcome(first)?.ok()),
        _ => return Err(wrong()),
    })
}
