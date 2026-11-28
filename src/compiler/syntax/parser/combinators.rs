//! Hygienic lowering of ordinary function combinators.
use super::{originated, Expr, Origin, TypeAnnotation};
use std::ops::Range;

const LEFT: &str = "\0combinator:left";
const RIGHT: &str = "\0combinator:right";
const INPUT: &str = "\0combinator:input";

#[derive(Clone, Copy)]
pub(super) enum Combinator {
    Compose,
    Pair,
    Product,
}

impl Combinator {
    pub(super) fn spelling(token: &str) -> Option<Self> {
        Some(match token {
            "@." => Self::Compose,
            "@," => Self::Pair,
            "@&" => Self::Product,
            _ => return None,
        })
    }
}

fn name(name: &str, span: &Range<usize>, origins: &mut Vec<Origin>) -> Expr {
    originated(Expr::Name(name.to_owned()), Some(span.clone()), origins)
}

fn application(
    operator: &str,
    args: Vec<Expr>,
    span: &Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    originated(
        Expr::Call(operator.into(), args),
        Some(span.clone()),
        origins,
    )
}

pub(super) fn reference(op: Combinator, span: Range<usize>, origins: &mut Vec<Origin>) -> Expr {
    let result = match op {
        Combinator::Compose => {
            let f = name(LEFT, &span, origins);
            let g = name(RIGHT, &span, origins);
            let value = name(INPUT, &span, origins);
            let mapped = application("@", vec![g, value], &span, origins);
            application("@", vec![f, mapped], &span, origins)
        }
        Combinator::Pair | Combinator::Product => {
            let mut apply = |function, field: &str| {
                let function = name(function, &span, origins);
                let input = name(INPUT, &span, origins);
                let input = match op {
                    Combinator::Product => application(field, vec![input], &span, origins),
                    _ => input,
                };
                application("@", vec![function, input], &span, origins)
            };
            let first = apply(LEFT, ".1");
            let second = apply(RIGHT, ".2");
            originated(
                Expr::Tuple(vec![first, second]),
                Some(span.clone()),
                origins,
            )
        }
    };
    let parameters = vec![INPUT.to_owned()];
    let body = Box::new(result);
    let closure = match op {
        Combinator::Product => {
            let pair = TypeAnnotation::pair_of_holes(span.clone());
            Expr::TypedLambda(parameters, vec![Some(pair)], body)
        }
        _ => Expr::Lambda(parameters, body),
    };
    let closure = originated(closure, Some(span), origins);
    Expr::Lambda(vec![LEFT.to_owned(), RIGHT.to_owned()], Box::new(closure))
}

pub(super) fn construct(
    op: Combinator,
    operands: Vec<Expr>,
    operand_origins: Vec<Origin>,
    span: Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    debug_assert_eq!(operands.len(), 2);
    let constructor = reference(op, span.clone(), origins);
    let constructor = originated(constructor, Some(span), origins);
    origins.extend(operand_origins);
    let bundle = originated(Expr::Tuple(operands), None, origins);
    // Evaluate both supplied operand expressions in the caller's context.
    // Neither operand's function is applied to an input until the returned
    // closure is called. This uses the ordinary checked application path.
    Expr::Call("@@".into(), vec![constructor, bundle])
}

/// Only the generated, closure-returning application can be treated as
/// nonexpansive when both source operands are nonexpansive. Ordinary calls
/// and construction with expansive operands retain shared monotypes.
pub(crate) fn combinator_operands(expr: &Expr) -> Option<&[Expr]> {
    let Expr::Call(operator, args) = expr else {
        return None;
    };
    let [Expr::Lambda(params, output), Expr::Tuple(operands)] = args.as_slice() else {
        return None;
    };
    (operator == "@@"
        && params.iter().map(String::as_str).eq([LEFT, RIGHT])
        && matches!(output.as_ref(), Expr::Lambda(..) | Expr::TypedLambda(..))
        && operands.len() == 2)
        .then_some(operands)
}
