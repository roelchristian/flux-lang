//! Hygienic lowering of ordinary function combinators.
use super::{originated, Expr, Origin, TypeAnnotation};
use std::ops::Range;

const LEFT: &str = "\0combinator:left";
const CONTINUATION: &str = "\0combinator:continuation";
const RIGHT: &str = "\0combinator:right";
const INPUT: &str = "\0combinator:input";
const SECOND: &str = "\0combinator:second";

pub(super) use crate::builtins::Combinator;

impl Combinator {
    fn parameters(self) -> &'static [&'static str] {
        match self {
            Self::Flip | Self::Outer => &[LEFT],
            Self::BindCompose => &[CONTINUATION, RIGHT],
            _ => &[LEFT, RIGHT],
        }
    }

    pub(super) fn invocation_arity(self) -> usize {
        match self {
            Self::Flip | Self::Outer => 2,
            _ => 1,
        }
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
        Combinator::Flip => {
            let f = name(LEFT, &span, origins);
            let second = name(SECOND, &span, origins);
            let first = name(INPUT, &span, origins);
            let args = originated(Expr::Tuple(vec![second, first]), None, origins);
            application("@@", vec![f, args], &span, origins)
        }
        Combinator::Iterate | Combinator::Rank | Combinator::WindowMap => {
            let count = name(LEFT, &span, origins);
            let callback = name(RIGHT, &span, origins);
            let seed = name(INPUT, &span, origins);
            let operation = match op {
                Combinator::Iterate => "iter.repeat",
                Combinator::Rank => "arr.rankmap",
                Combinator::WindowMap => crate::builtins::WINDOW_MAP,
                _ => unreachable!("counted modifier"),
            };
            application(operation, vec![count, callback, seed], &span, origins)
        }
        Combinator::Outer => {
            let callback = name(LEFT, &span, origins);
            let first = name(INPUT, &span, origins);
            let second = name(SECOND, &span, origins);
            application("arr.outer", vec![callback, first, second], &span, origins)
        }
        Combinator::Compose | Combinator::BindCompose => {
            let f = name(op.parameters()[0], &span, origins);
            let g = name(RIGHT, &span, origins);
            let value = name(INPUT, &span, origins);
            let mapped = application("@", vec![g, value], &span, origins);
            let application_head = match op {
                Combinator::BindCompose => "@>>",
                _ => "@",
            };
            application(application_head, vec![f, mapped], &span, origins)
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
    let parameters = [INPUT, SECOND][..op.invocation_arity()]
        .iter()
        .map(|p| (*p).into())
        .collect();
    let body = Box::new(result);
    let closure = match op {
        Combinator::Product => {
            let pair = TypeAnnotation::pair_of_holes(span.clone());
            Expr::TypedLambda(parameters, vec![Some(pair)], body)
        }
        _ => Expr::Lambda(parameters, body),
    };
    let closure = originated(closure, Some(span), origins);
    Expr::Lambda(
        op.parameters().iter().map(|p| (*p).into()).collect(),
        Box::new(closure),
    )
}

pub(super) fn construct(
    op: Combinator,
    operands: Vec<Expr>,
    operand_origins: Vec<Origin>,
    span: Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    debug_assert_eq!(operands.len(), op.parameters().len());
    let constructor = reference(op, span.clone(), origins);
    let constructor = originated(constructor, Some(span), origins);
    origins.extend(operand_origins);
    if operands.len() == 1 {
        return Expr::Call(
            "@".into(),
            vec![constructor, operands.into_iter().next().unwrap()],
        );
    }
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
    let [Expr::Lambda(params, output), arg] = args.as_slice() else {
        return None;
    };
    if !matches!(output.as_ref(), Expr::Lambda(..) | Expr::TypedLambda(..)) {
        return None;
    }
    match (operator.as_str(), arg) {
        ("@", _) if params.iter().map(String::as_str).eq([LEFT]) => Some(std::slice::from_ref(arg)),
        ("@@", Expr::Tuple(operands))
            if operands.len() == 2
                && (params.iter().map(String::as_str).eq([LEFT, RIGHT])
                    || is_context_composition(&args[0])) =>
        {
            Some(operands)
        }
        _ => None,
    }
}

/// A parser-lowered modifier with a result-shape rule. Compile-time
/// inspection consumes the original operands, never executes the modifier.
pub(crate) enum ShapeCombinator<'a> {
    Compose(&'a Expr, &'a Expr),
    Rank {
        rank: &'a Expr,
        callback: &'a Expr,
        operation: &'a Expr,
    },
}

pub(crate) fn shape_combinator(expr: &Expr) -> Option<ShapeCombinator<'_>> {
    let [first, second] = combinator_operands(expr)? else {
        return None;
    };
    let Expr::Call(_, args) = expr else {
        return None;
    };
    let Expr::Lambda(_, closure) = &args[0] else {
        return None;
    };
    let Expr::Lambda(params, body) = closure.as_ref() else {
        return None;
    };
    if !params.iter().map(String::as_str).eq([INPUT]) {
        return None;
    }
    let Expr::Call(op, args) = body.as_ref() else {
        return None;
    };
    match (op.as_str(), args.as_slice()) {
        ("@", [Expr::Name(left), Expr::Call(nested, args)]) if left == LEFT && nested == "@" => {
            match args.as_slice() {
                [Expr::Name(right), Expr::Name(input)] if right == RIGHT && input == INPUT => {
                    Some(ShapeCombinator::Compose(first, second))
                }
                _ => None,
            }
        }
        ("arr.rankmap", [Expr::Name(left), Expr::Name(right), Expr::Name(input)])
            if left == LEFT && right == RIGHT && input == INPUT =>
        {
            // The checker must still resolve the operation's binding.
            Some(ShapeCombinator::Rank {
                rank: first,
                callback: second,
                operation: body,
            })
        }
        _ => None,
    }
}

/// The context used in a generated bind-composition body must be learned
/// from the supplied functions before checking the synthetic lambda itself.
pub(crate) fn is_context_composition(expr: &Expr) -> bool {
    matches!(expr, Expr::Lambda(params, _)
        if params.iter().map(String::as_str).eq([CONTINUATION, RIGHT]))
}
