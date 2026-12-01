//! Lexically attached derivatives of named binary functions and intrinsic scans.
use super::{axes, originated, Binding, Expr, Origin, PResult, Parser, SyntaxPolicy};
use crate::{core::derivatio, lexer::is_ident, Error};
use std::ops::Range;

fn derivation_head(name: &str) -> bool {
    name.split_once('.').map_or_else(
        || is_ident(name),
        |(module, member)| is_ident(module) && is_ident(member),
    )
}

pub(crate) fn derivation_pair(head: &str, suffix: &str) -> bool {
    (matches!(suffix, "/" | "\\") && derivation_head(head))
        || (suffix == "\\" && matches!(head, "+" | "*"))
}

pub(super) struct Derivative {
    pub(super) end: usize,
    pub(super) span: Range<usize>,
    pub(super) op: &'static str,
    pub(super) axis: Option<axes::AxisQualifier>,
}

impl Derivative {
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
        let mut args = self.operands(name, name_span, origins);
        let parameter = "\0derivatio.input";
        args.push(originated(Expr::Name(parameter.into()), None, origins));
        let body = originated(
            Expr::Call(self.op.into(), args),
            Some(self.span.clone()),
            origins,
        );
        Expr::Lambda(vec![parameter.into()], Box::new(body))
    }
}

impl Parser {
    pub(super) fn derivative_candidate(&self, start: usize) -> bool {
        self.syntax == SyntaxPolicy::Canonical
            && derivation_pair(self.at(start), self.at(start + 1))
            && self.toks[start].end == self.toks[start + 1].start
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
        let Some(Binding::Callable(arity)) = binding else {
            return Ok(None);
        };
        let name = &self.toks[start];
        let suffix = &self.toks[start + 1];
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
            op,
            axis,
        }))
    }
}
