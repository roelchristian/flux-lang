//! Lexically attached collection derivatives of known callables.
use super::{
    axes, is_item_boundary, lower_applicative_lift, originated, Binding, Expr, Origin, PResult,
    Parser, APPLICATIVE_LIFT_LIMIT,
};
use crate::{
    core::derivatio,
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

pub(crate) fn derivation_pair(head: &str, suffix: &str) -> bool {
    (matches!(suffix, "/" | "\\" | "@") && derivation_head(head))
        || (matches!(suffix, "\\" | "@") && matches!(head, "+" | "*"))
}

/// Postfix @ needs a boundary on its right. A fully compact old prefix
/// application such as `consume@saved 3z` stays ordinary application.
pub(crate) fn lift_boundary(suffix: &Token, next: Option<&Token>) -> bool {
    suffix.text != "@"
        || next.is_none_or(|next| {
            suffix.end != next.start
                || is_item_boundary(&next.text)
                || matches!(next.text.as_str(), ")" | "]" | "}" | ",")
        })
}

enum Operation {
    Direct(&'static str),
    Lift(usize),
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
            Operation::Direct(op) => op.into(),
            Operation::Lift(1) => "@:".into(),
            Operation::Lift(n) => format!("@::{n}"),
        }
    }

    pub(super) fn lift_arity(&self) -> Option<usize> {
        match self.op {
            Operation::Lift(n) => Some(n),
            Operation::Direct(_) => None,
        }
    }

    pub(super) fn source_arity(&self) -> usize {
        self.lift_arity().unwrap_or(1)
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

    pub(super) fn call(&self, args: Vec<Expr>, mark: usize, origins: &mut Vec<Origin>) -> Expr {
        if self.source_arity() > 1 {
            let detached = origins.split_off(mark);
            lower_applicative_lift(args, detached, self.span.clone(), origins)
        } else {
            Expr::Call(self.operation(), args)
        }
    }
}

impl Parser {
    pub(super) fn derivative_candidate(&self, start: usize) -> bool {
        self.uses_current_morphology()
            && derivation_pair(self.at(start), self.at(start + 1))
            && self.toks[start].end == self.toks[start + 1].start
            && lift_boundary(&self.toks[start + 1], self.toks.get(start + 2))
            && !self.arity_header_at(start)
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
        let qualified = if suffix.text == "/" {
            self.axis_qualifier_forms_at(start + 1, "@/", axes::qualifier_forms("@/"))?
        } else {
            self.axis_qualifier_forms_at(
                start + 1,
                "\\:",
                const { &[axes::AxisForm::exact(derivatio::SCAN_AXIS, 1, false)] },
            )?
        };
        let (op, axis, end) = if let Some((axis, end)) = qualified {
            (axis.builtin.canonical, Some(axis), end)
        } else {
            (
                if suffix.text == "/" {
                    "@/"
                } else {
                    derivatio::SCAN
                },
                None,
                start + 2,
            )
        };
        Ok(Some(Derivative {
            end,
            span: name.start..self.toks[end - 1].end,
            op: Operation::Direct(op),
            axis,
        }))
    }
}
