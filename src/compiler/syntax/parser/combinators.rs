//! Hygienic lowering of ordinary function combinators.
use super::{originated, Expr, Origin, PResult, Parser, SyntaxPolicy, TypeAnnotation};
use crate::Error;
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
            application(op.lowering_head(), vec![f, args], &span, origins)
        }
        Combinator::Iterate | Combinator::Rank | Combinator::WindowMap => {
            let count = name(LEFT, &span, origins);
            let callback = name(RIGHT, &span, origins);
            let seed = name(INPUT, &span, origins);
            application(
                op.lowering_head(),
                vec![count, callback, seed],
                &span,
                origins,
            )
        }
        Combinator::Outer => {
            let callback = name(LEFT, &span, origins);
            let first = name(INPUT, &span, origins);
            let second = name(SECOND, &span, origins);
            application(
                op.lowering_head(),
                vec![callback, first, second],
                &span,
                origins,
            )
        }
        Combinator::Compose | Combinator::BindCompose => {
            let f = name(op.parameters()[0], &span, origins);
            let g = name(RIGHT, &span, origins);
            let value = name(INPUT, &span, origins);
            let mapped = application("@", vec![g, value], &span, origins);
            application(op.lowering_head(), vec![f, mapped], &span, origins)
        }
        Combinator::Pair | Combinator::Product => {
            let mut apply = |function, field: &str| {
                let function = name(function, &span, origins);
                let input = name(INPUT, &span, origins);
                let input = match op {
                    Combinator::Product => application(field, vec![input], &span, origins),
                    _ => input,
                };
                application(op.lowering_head(), vec![function, input], &span, origins)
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

const COUNTED_OPERAND: &str = "\0combinator:operand:";
const COUNTED_COMPOSE: &str = "\0combinator:compose:";
const COUNTED_CONTINUATION: &str = "\0combinator:continuation:";
const PERMUTED_INPUT: &str = "\0combinator:input:";

fn generated_names(prefix: &str, width: usize) -> Vec<String> {
    (0..width).map(|index| format!("{prefix}{index}")).collect()
}

fn counted_head(spelling: &str) -> &str {
    spelling.trim_end_matches(|letter: char| letter.is_ascii_digit())
}

pub(super) fn counted_reference(
    spelling: &str,
    width: usize,
    span: Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    let spelling = counted_head(spelling);
    let parameters = generated_names(
        match spelling {
            "@>." => COUNTED_CONTINUATION,
            "@." => COUNTED_COMPOSE,
            _ => COUNTED_OPERAND,
        },
        width + usize::from(spelling == "@*"),
    );
    fn chain(
        functions: &[String],
        contextual: bool,
        span: &Range<usize>,
        origins: &mut Vec<Origin>,
    ) -> Expr {
        let Some((first, others)) = functions.split_first() else {
            return name(INPUT, span, origins);
        };
        let f = name(first, span, origins);
        let seed = chain(others, contextual, span, origins);
        let op = if contextual && !others.is_empty() {
            "@>>"
        } else {
            "@"
        };
        application(op, vec![f, seed], span, origins)
    }
    let mut annotation = None;
    let result = match spelling {
        "@." | "@>." => chain(&parameters, spelling == "@>.", &span, origins),
        "@," | "@&" | "@*" => {
            let fork = spelling == "@*";
            let product = spelling == "@&";
            let combiner = fork.then(|| name(&parameters[0], &span, origins));
            let branches = parameters[usize::from(fork)..]
                .iter()
                .enumerate()
                .map(|(index, parameter)| {
                    let f = name(parameter, &span, origins);
                    let mut arg = name(INPUT, &span, origins);
                    if product {
                        arg = application(&format!(".{}", index + 1), vec![arg], &span, origins);
                    }
                    application("@", vec![f, arg], &span, origins)
                })
                .collect();
            let bundle = originated(Expr::Tuple(branches), Some(span.clone()), origins);
            if let Some(f) = combiner {
                application("@@", vec![f, bundle], &span, origins)
            } else {
                if product {
                    annotation = Some(TypeAnnotation::tuple_of_holes(width, span.clone()));
                }
                bundle
            }
        }
        _ => unreachable!("unrecognized counted application combinator"),
    };
    let closure = if let Some(ty) = annotation {
        Expr::TypedLambda(vec![INPUT.into()], vec![Some(ty)], Box::new(result))
    } else {
        Expr::Lambda(vec![INPUT.into()], Box::new(result))
    };
    let closure = originated(closure, Some(span), origins);
    Expr::Lambda(parameters, Box::new(closure))
}

pub(super) fn counted_construct(
    spelling: &str,
    width: usize,
    operands: Vec<Expr>,
    operand_origins: Vec<Origin>,
    span: Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    debug_assert_eq!(
        operands.len(),
        width + usize::from(counted_head(spelling) == "@*")
    );
    let constructor = counted_reference(spelling, width, span.clone(), origins);
    let constructor = originated(constructor, Some(span), origins);
    origins.extend(operand_origins);
    let bundle = originated(Expr::Tuple(operands), None, origins);
    // The authored callbacks are evaluated exactly once, in written order,
    // before the returned closure can apply any callback to an input.
    Expr::Call("@@".into(), vec![constructor, bundle])
}

/// The order is a complete one-based permutation checked by syntax.
pub(super) fn permuted_reference(
    order: &[usize],
    span: Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    let parameters = generated_names(PERMUTED_INPUT, order.len());
    let f = name(LEFT, &span, origins);
    let inputs = order
        .iter()
        .map(|&i| name(&parameters[i - 1], &span, origins))
        .collect();
    let bundle = originated(Expr::Tuple(inputs), None, origins);
    let call = application("@@", vec![f, bundle], &span, origins);
    let closure = originated(
        Expr::Lambda(parameters, Box::new(call)),
        Some(span),
        origins,
    );
    Expr::Lambda(vec![LEFT.into()], Box::new(closure))
}

pub(super) fn permuted_construct(
    order: &[usize],
    operand: Expr,
    operand_origins: Vec<Origin>,
    span: Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    let constructor = permuted_reference(order, span.clone(), origins);
    let constructor = originated(constructor, Some(span), origins);
    origins.extend(operand_origins);
    Expr::Call("@".into(), vec![constructor, operand])
}

impl Parser {
    /// Inspect only a contiguous qualifier. A separated bracket remains a
    /// normal operand of the existing binary flip constructor.
    pub(super) fn permutation_at(&self, start: usize) -> PResult<Option<(Vec<usize>, usize)>> {
        if self.surface_syntax() != SyntaxPolicy::Canonical || self.at(start) != "@~" {
            return Ok(None);
        }
        let Some(open) = self
            .toks
            .get(start + 1)
            .filter(|token| token.text == "[" && token.start == self.toks[start].end)
        else {
            return Ok(None);
        };
        let end = self.end_of_group(start + 1).ok_or_else(|| {
            Error::new(
                open.start,
                "missing closing bracket in argument permutation",
            )
        })?;
        let tokens = &self.toks[start + 2..end];
        let width = tokens.len();
        if !(2..=super::DIRECT_ARITY_LIMIT).contains(&width) {
            return Err(Error::new(
                open.start,
                "argument permutation width must be from 2 to 64",
            )
            .with_excerpt(self.toks[end].end));
        }
        let mut seen = vec![false; width];
        let mut order = Vec::with_capacity(width);
        for token in tokens {
            let number = token.text.strip_suffix('n').unwrap_or(&token.text);
            let index = number
                .parse::<usize>()
                .ok()
                .filter(|i| (1..=width).contains(i) && number.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| {
                    Error::new(
                        token.start,
                        "argument permutation requires in-range one-based natural literals",
                    )
                    .with_excerpt(token.end)
                })?;
            if std::mem::replace(&mut seen[index - 1], true) {
                return Err(
                    Error::new(token.start, "argument permutation has a duplicate index")
                        .with_excerpt(token.end),
                );
            }
            order.push(index);
        }
        Ok(Some((order, end + 1)))
    }
}

fn counted_parameters(parameters: &[String], prefix: &str) -> bool {
    parameters.len() >= 2
        && parameters.iter().enumerate().all(|(index, name)| {
            name.strip_prefix(prefix)
                .and_then(|suffix| suffix.parse::<usize>().ok())
                == Some(index)
        })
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
            if operands.len() == params.len()
                && (params.iter().map(String::as_str).eq([LEFT, RIGHT])
                    || counted_parameters(params, COUNTED_OPERAND)
                    || counted_parameters(params, COUNTED_COMPOSE)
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
    ComposeMany(&'a [Expr]),
    Rank {
        rank: &'a Expr,
        callback: &'a Expr,
        operation: &'a Expr,
    },
}

pub(crate) fn shape_combinator(expr: &Expr) -> Option<ShapeCombinator<'_>> {
    let operands = combinator_operands(expr)?;
    let Expr::Call(_, args) = expr else {
        return None;
    };
    let Expr::Lambda(constructor, closure) = &args[0] else {
        return None;
    };
    if counted_parameters(constructor, COUNTED_COMPOSE) {
        return Some(ShapeCombinator::ComposeMany(operands));
    }
    let [first, second] = operands else {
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
        if params.iter().map(String::as_str).eq([CONTINUATION, RIGHT])
            || counted_parameters(params, COUNTED_CONTINUATION))
}

#[cfg(test)]
mod applicatio_tests {
    use crate::{check_source, run_source_with_options, RuntimeOptions};

    fn both(source: &str, expected: &str) {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let output = run_source_with_options(source, options)
                .unwrap_or_else(|error| panic!("counted combinator failed: {error:?}"));
            assert_eq!(output.stdout, expected);
        }
    }

    #[test]
    fn counted_products_forks_composition_and_permutations() {
        both(
            r#"inc(x: z): z := + x 1z
dbl(x: z): z := * x 2z
dec(x: z): z := - x 1z
sum3(a: z, b: z, c: z): z := + a (+ b c)
triple(a: z, b: z, c: z): (z, z, z) := (a, b, c)
chain := @.3 inc dbl dec
stats := @,3 inc dbl dec
product := @&3 inc dbl dec
fork := @*3 sum3 inc dbl dec
cycled := @~[3 1 2] triple
cycle => @~[3 1 2] triple
tacit => @.3 inc dbl dec
!^ =>
    ! print (@ chain 5z, @ stats 5z, @ product (2z, 5z, 9z), @ fork 5z)
    ! print (@@3 cycled 1z 2z 3z, cycle 1z 2z 3z, tacit 5z)
"#,
            "(9, (6, 10, 4), (3, 10, 8), 20)\n((3, 1, 2), (3, 1, 2), 9)\n",
        );
    }

    #[test]
    fn construction_order_is_distinct_from_invocation_order() {
        both(
            r#"make(label: s, value: z): !(z -> z) := ! =>
    printed := ! print label
    \(x: z) -> + (* 10z x) value
!^ =>
    composed := @.3 (! make "outer" 1z) (! make "middle" 2z) (! make "inner" 3z)
    ! print (@ composed 4z)
"#,
            "outer\nmiddle\ninner\n4321\n",
        );
    }

    #[test]
    fn kleisli_chain_retains_action_suspension_and_order() {
        both(
            r#"inner(x: z): !z := ! =>
    printed := ! print "inner"
    + x 1z
middle(x: z): !z := ! =>
    printed := ! print "middle"
    * x 2z
outer(x: z): !z := ! =>
    printed := ! print "outer"
    - x 3z
chain := @>.3 outer middle inner
pending := @ chain 5z
!^ =>
    ! print "constructed"
    ! print (! pending)
"#,
            "constructed\ninner\nmiddle\nouter\n9\n",
        );
    }

    #[test]
    fn counted_composition_retains_checked_result_shape() {
        both(
            r#"<< arr
preserve(x: [|z | 2]): [|z | 2] := x
chain := @.3 preserve preserve preserve
result : [|z | 2] := @ chain [|1z 2z]
!^ =>
    ! print (arr.get [2n] result)
"#,
            "2\n",
        );
    }

    #[test]
    fn counted_constructors_can_be_reified() {
        both(
            r#"inc(x: z): z := + x 1z
dbl(x: z): z := * x 2z
dec(x: z): z := - x 1z
triple(a: z, b: z, c: z): (z, z, z) := (a, b, c)
composition := &@.3
permutation := &@~[3 1 2]
chain := @@3 composition &inc &dbl &dec
permuted := @ permutation &triple
!^ =>
    ! print (@ chain 5z, @@3 permuted 1z 2z 3z)
"#,
            "(9, (3, 1, 2))\n",
        );
    }

    #[test]
    fn kleisli_chain_short_circuits_before_later_callbacks() {
        both(
            r#"absent(x: z): ?z := ?0
invalid(x: z): ?z := ?1 (// 1z x)
chain := @>.3 invalid invalid absent
!^ =>
    ! print (@ chain 0z)
"#,
            "?0\n",
        );
    }

    #[test]
    fn malformed_static_permutations_are_rejected() {
        for order in ["1", "1 1", "0 2", "1 3", "1z 2", "1, 2"] {
            let source = format!("bad := @~[{order}] +\n");
            let error = check_source(&source).expect_err("invalid permutation was accepted");
            assert!(
                format!("{error:?}").contains("argument permutation"),
                "{order}: {error:?}"
            );
        }
    }
}
