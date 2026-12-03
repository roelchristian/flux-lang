//! Lexically attached collection derivatives of known callables.
use super::{
    axes, is_item_boundary, lower_applicative_lift, lower_counted_tuple, originated, Binding, Expr,
    Origin, PResult, Parser, APPLICATIVE_LIFT_LIMIT,
};
use crate::{
    builtins,
    core::{
        applicatio::{ApplicationForm, MAX_ALIGNED_WIDTH},
        derivatio,
    },
    lexer::{is_callable_name, is_ident, Token},
    Error,
};
use std::ops::Range;

fn derivation_head(name: &str) -> bool {
    name.split_once('.').map_or_else(
        || is_callable_name(name),
        |(module, member)| is_ident(module) && is_callable_name(member),
    )
}

pub(crate) fn seeded_derivation_pair(head: &str, suffix: &str) -> bool {
    matches!(suffix, "/:" | "\\:") && derivation_head(head)
}

pub(crate) fn derivation_pair(head: &str, suffix: &str) -> bool {
    seeded_derivation_pair(head, suffix)
        || (matches!(suffix, "/" | "\\" | "@") && derivation_head(head))
        || (matches!(suffix, "\\" | "@") && matches!(head, "+" | "*"))
}

fn application_pair(head: &str, suffix: &str) -> bool {
    matches!(suffix, "@:" | "@>" | "@>/" | "@")
        && (derivation_head(head) || builtins::lookup(head).is_some())
}

fn postfix_boundary(suffix: &Token, next: Option<&Token>) -> bool {
    next.is_none_or(|next| {
        suffix.end != next.start
            || is_item_boundary(&next.text)
            || matches!(next.text.as_str(), ")" | "]" | "}" | ",")
    })
}

/// Postfix @ needs a boundary on its right. A fully compact old prefix
/// application such as `consume@saved 3z` stays ordinary application.
pub(crate) fn lift_boundary(suffix: &Token, next: Option<&Token>) -> bool {
    suffix.text != "@" || postfix_boundary(suffix, next)
}

fn rank_open(suffix: &Token, following: &[Token]) -> bool {
    if suffix.text != "@" {
        return false;
    }
    matches!(following, [open, first, ..]
        if open.text == "[" && suffix.end == open.start && open.end == first.start
            && first.text.as_bytes().first().is_some_and(u8::is_ascii_digit))
}

fn application_postfix(head: &Token, suffix: &Token, following: &[Token]) -> bool {
    if !application_pair(&head.text, &suffix.text) {
        return false;
    }
    if suffix.text == "@" {
        rank_open(suffix, following)
            || (builtins::lookup(&head.text).is_some()
                && postfix_boundary(suffix, following.first()))
    } else {
        postfix_boundary(suffix, following.first())
    }
}

/// Recognize only authored attachments, so formatting cannot turn an
/// expanded callee expression or an ordinary sequence operand into a suffix.
pub(crate) fn application_edge(tokens: &[Token], i: usize) -> bool {
    let Some(left) = i.checked_sub(1).and_then(|j| tokens.get(j)) else {
        return false;
    };
    let Some(right) = tokens.get(i) else {
        return false;
    };
    if left.end != right.start {
        return false;
    }
    if application_postfix(left, right, &tokens[i + 1..]) {
        return true;
    }
    i >= 2
        && tokens[i - 2].end == left.start
        && application_pair(&tokens[i - 2].text, &left.text)
        && rank_open(left, &tokens[i..])
}

/// Separate old adjacent prefix operands that now spell postfix application.
/// The migration reader, not this lexical filter, proves checked equivalence.
pub(crate) fn applicatio_migration_derivative_edge(tokens: &[Token], i: usize) -> bool {
    let Some(head) = i.checked_sub(1).and_then(|j| tokens.get(j)) else {
        return false;
    };
    let Some(suffix) = tokens.get(i) else {
        return false;
    };
    let following = &tokens[i + 1..];
    head.end == suffix.start
        && application_postfix(head, suffix, following)
        && (!derivation_pair(&head.text, &suffix.text) || rank_open(suffix, following))
}

enum Operation {
    Direct(&'static str),
    Seeded(&'static str),
    Lift(usize),
    Aligned(usize),
    Rank(usize, &'static str),
}

pub(super) struct Derivative {
    pub(super) end: usize,
    pub(super) span: Range<usize>,
    op: Operation,
    pub(super) axis: Option<axes::AxisQualifier>,
}

impl Derivative {
    pub(super) fn operation(&self) -> String {
        match self.op {
            Operation::Direct(op) | Operation::Seeded(op) => op.into(),
            Operation::Lift(1) => "@:".into(),
            Operation::Lift(n) => format!("@::{n}"),
            Operation::Aligned(n) => format!("@:{n}"),
            Operation::Rank(_, op) => op.into(),
        }
    }

    pub(super) fn source_arity(&self) -> usize {
        match self.op {
            Operation::Lift(n) | Operation::Aligned(n) | Operation::Rank(n, _) => n,
            Operation::Seeded(_) => 2,
            Operation::Direct(_) => 1,
        }
    }

    pub(super) fn implicit_arity_message(&self) -> String {
        let kind = match self.op {
            Operation::Lift(_) => "applicative lift",
            Operation::Aligned(_) => "aligned map",
            Operation::Rank(_, _) => "rank map",
            Operation::Direct("@>>") => "bind",
            Operation::Direct("@>/") => "traversal",
            Operation::Direct(_) | Operation::Seeded(_) => "fold or scan",
        };
        format!(
            "an implicit {kind} needs {} tacit input(s)",
            self.source_arity()
        )
    }

    pub(super) fn callback(name: String, span: Range<usize>, origins: &mut Vec<Origin>) -> Expr {
        originated(Expr::Ref(name), Some(span), origins)
    }

    pub(super) fn operands(
        &self,
        name: String,
        name_span: Range<usize>,
        origins: &mut Vec<Origin>,
    ) -> Vec<Expr> {
        let mut args = Vec::with_capacity(3);
        if let Some(axis) = &self.axis {
            args.push(axis.expression(origins));
        }
        args.push(Self::callback(name, name_span, origins));
        args
    }

    pub(super) fn reference(
        &self,
        name: String,
        name_span: Range<usize>,
        origins: &mut Vec<Origin>,
    ) -> Expr {
        let mark = origins.len();
        let mut args = self.operands(name, name_span, origins);
        let formals = (0..self.source_arity())
            .map(|i| {
                if i == 0 {
                    "\0derivatio.input".to_owned()
                } else {
                    format!("\0derivatio.input.{i}")
                }
            })
            .collect::<Vec<_>>();
        for formal in &formals {
            args.push(originated(Expr::Name(formal.clone()), None, origins));
        }
        let body = self.call(args, mark, origins);
        let body = originated(body, Some(self.span.clone()), origins);
        Expr::Lambda(formals, Box::new(body))
    }

    pub(super) fn call(&self, mut args: Vec<Expr>, mark: usize, origins: &mut Vec<Origin>) -> Expr {
        match self.op {
            Operation::Lift(n) if n > 1 => {
                let detached = origins.split_off(mark);
                lower_applicative_lift(args, detached, self.span.clone(), origins)
            }
            Operation::Aligned(_) => {
                lower_counted_tuple(ApplicationForm::Aligned, &mut args, origins)
            }
            Operation::Rank(_, _) => self
                .axis
                .as_ref()
                .expect("rank derivative qualifier")
                .call(args, origins),
            _ => Expr::Call(self.operation(), args),
        }
    }
}

impl Parser {
    pub(super) fn derivative_candidate(&self, start: usize) -> bool {
        if !self.uses_current_morphology() || self.arity_header_at(start) {
            return false;
        }
        let [head, suffix, following @ ..] = self.toks.get(start..).unwrap_or_default() else {
            return false;
        };
        head.end == suffix.start
            && ((derivation_pair(&head.text, &suffix.text)
                && lift_boundary(suffix, following.first())
                && (matches!(self.grammar, super::MigrationProfile::Current)
                    || !seeded_derivation_pair(&head.text, &suffix.text)))
                || (matches!(self.grammar, super::MigrationProfile::Current)
                    && application_postfix(head, suffix, following)))
    }

    pub(super) fn derivative_at(
        &self,
        start: usize,
        binding: Option<Binding>,
    ) -> PResult<Option<Derivative>> {
        if !self.derivative_candidate(start) {
            return Ok(None);
        }
        let Some(Binding::Callable(arity, _)) = binding else {
            return Ok(None);
        };
        let name = &self.toks[start];
        let suffix = &self.toks[start + 1];
        let current = matches!(self.grammar, super::MigrationProfile::Current);
        if current && rank_open(suffix, &self.toks[start + 2..]) {
            let (axis, end) = self
                .axis_qualifier_forms_at(start + 1, "@:", axes::qualifier_forms("@:"))?
                .expect("attached rank qualifier");
            let width = end - start - 4;
            if arity != width {
                return Err(Error::new(
                    name.start,
                    "attached rank count must match callable arity",
                )
                .with_excerpt(self.toks[end - 1].end));
            }
            return Ok(Some(Derivative {
                end,
                span: name.start..self.toks[end - 1].end,
                op: Operation::Rank(width, axis.builtin.canonical),
                axis: Some(axis),
            }));
        }
        if current && matches!(suffix.text.as_str(), "@:" | "@>" | "@>/") {
            let op = match suffix.text.as_str() {
                "@:" if (2..=MAX_ALIGNED_WIDTH).contains(&arity) => Operation::Aligned(arity),
                "@:" => {
                    return Err(Error::new(
                        name.start,
                        format!(
                    "an attached aligned map needs callable arity 2 through {MAX_ALIGNED_WIDTH}"
                ),
                    )
                    .with_excerpt(suffix.end))
                }
                "@>" | "@>/" if arity != 1 => {
                    return Err(Error::new(
                        name.start,
                        "attached bind or traversal needs a unary callable",
                    )
                    .with_excerpt(suffix.end))
                }
                "@>" => Operation::Direct("@>>"),
                "@>/" => Operation::Direct("@>/"),
                _ => unreachable!(),
            };
            return Ok(Some(Derivative {
                end: start + 2,
                span: name.start..suffix.end,
                op,
                axis: None,
            }));
        }
        if suffix.text == "@" {
            if !(1..=APPLICATIVE_LIFT_LIMIT).contains(&arity) {
                return Err(Error::new(
                    name.start,
                    format!("an attached applicative lift needs callable arity 1 through {APPLICATIVE_LIFT_LIMIT}"),
                )
                .with_excerpt(suffix.end));
            }
            return Ok(Some(Derivative {
                end: start + 2,
                span: name.start..suffix.end,
                op: Operation::Lift(arity),
                axis: None,
            }));
        }
        if arity != 2 {
            return Err(Error::new(
                name.start,
                "an attached fold or scan needs a binary callable",
            )
            .with_excerpt(suffix.end));
        }
        let seeded = matches!(suffix.text.as_str(), "/:" | "\\:");
        let qualified = match suffix.text.as_str() {
            "/" => self.axis_qualifier_forms_at(start + 1, "@/", axes::qualifier_forms("@/"))?,
            "/:" => self.axis_qualifier_forms_at(start + 1, "/:", axes::qualifier_forms("/:"))?,
            "\\:" => {
                self.axis_qualifier_forms_at(start + 1, "\\:", axes::qualifier_forms("\\:"))?
            }
            _ => self.axis_qualifier_forms_at(
                start + 1,
                "\\:",
                const { &[axes::AxisForm::exact(derivatio::SCAN_AXIS, 1, false)] },
            )?,
        };
        let (op, axis, end) = if let Some((axis, end)) = qualified {
            (axis.builtin.canonical, Some(axis), end)
        } else {
            let target = match suffix.text.as_str() {
                "/" => "@/",
                "/:" => "/:",
                "\\:" => "\\:",
                _ => derivatio::SCAN,
            };
            (target, None, start + 2)
        };
        Ok(Some(Derivative {
            end,
            span: name.start..self.toks[end - 1].end,
            op: if seeded {
                Operation::Seeded(op)
            } else {
                Operation::Direct(op)
            },
            axis,
        }))
    }
}
