//! Bracket qualifiers attach to selected operators, never to data operands.
use super::{originated, Expr, Origin, PResult, Parser, SyntaxPolicy};
use crate::{builtins, lexer::Token, Error};

pub(crate) fn qualifier_head(spelling: &str) -> bool {
    matches!(
        spelling,
        "+/" | "@/" | "/:" | "\\:" | "|:" | ".:" | ".=" | "@[]" | "@:"
    )
}

pub(super) struct AxisQualifier {
    pub builtin: &'static builtins::Builtin,
    dimensions: Vec<Expr>,
    list: bool,
    span: std::ops::Range<usize>,
}

impl AxisQualifier {
    pub(super) fn expression(&self, origins: &mut Vec<Origin>) -> Expr {
        if self.list {
            let dims = self
                .dimensions
                .iter()
                .cloned()
                .map(|dimension| originated(dimension, None, origins))
                .collect();
            originated(Expr::Array(dims), Some(self.span.clone()), origins)
        } else {
            originated(self.dimensions[0].clone(), Some(self.span.clone()), origins)
        }
    }
}

impl Parser {
    /// This is also called by the arity scanner before it reaches the
    /// operands, so lexical rank selection cannot depend on inference.
    pub(super) fn axis_qualifier_at(
        &self,
        start: usize,
    ) -> PResult<Option<(AxisQualifier, usize)>> {
        if self.syntax != SyntaxPolicy::Canonical || !qualifier_head(self.at(start)) {
            return Ok(None);
        }
        let Some(open) = self
            .toks
            .get(start + 1)
            .filter(|open| open.text == "[" && self.toks[start].end == open.start)
        else {
            return Ok(None);
        };
        let close = self.end_of_group(start + 1).ok_or_else(|| {
            Error::new(
                open.start,
                "expected a closing bracket for the attached axis qualifier",
            )
        })?;
        let mut dimensions = Vec::new();
        for token in &self.toks[start + 2..close] {
            let number = token.text.strip_suffix('n').unwrap_or(&token.text);
            let Some(n) = number
                .parse::<usize>()
                .ok()
                .filter(|_| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
            else {
                return Err(Error::new(
                    token.start,
                    "axis/rank qualifiers require natural literals",
                )
                .with_excerpt(token.end)
                .with_help("Use the named arr operation for computed axes or ranks."));
            };
            if self.at(start) != "@:" && n == 0 {
                return Err(
                    Error::new(token.start, "axes in attached qualifiers are one-based")
                        .with_excerpt(token.end),
                );
            }
            if dimensions.len() == crate::core::shape::MAX_RANK {
                return Err(
                    Error::new(token.start, "axis/rank qualifier rank exceeds 16")
                        .with_excerpt(token.end),
                );
            }
            dimensions.push(Expr::Num(format!("{n}n")));
        }
        let count = dimensions.len();
        let (name, list) = match (self.at(start), count) {
            ("+/", 1) => ("arr.sum_axis", false),
            ("@/", 1) => ("arr.red", false),
            ("@/", 2..) => ("arr.reds", true),
            ("/:", 1) => ("arr.fold", false),
            ("/:", 2..) => ("arr.folds", true),
            ("\\:", 1) => ("arr.scana", false),
            ("|:", _) => ("arr.axes", true),
            (".:", 1) => ("arr.gather", false),
            (".=", 1) => ("arr.scatter", false),
            ("@[]", 1..) => ("arr.@[]", true),
            ("@:", 1) => ("arr.rankmap", false),
            ("@:", 2) => ("arr.rank2", true),
            _ => {
                return Err(Error::new(
                    open.start,
                    "wrong number of literals in axis/rank qualifier",
                )
                .with_excerpt(self.toks[close].end));
            }
        };
        Ok(Some((
            AxisQualifier {
                builtin: builtins::lookup(name).expect("registered qualified array operation"),
                dimensions,
                list,
                span: open.start..self.toks[close].end,
            },
            close + 1,
        )))
    }

    pub(super) fn axis_qualifier(&mut self, operator: &Token) -> PResult<Option<AxisQualifier>> {
        debug_assert_eq!(self.toks[self.pos - 1].start, operator.start);
        let Some((qualifier, end)) = self.axis_qualifier_at(self.pos - 1)? else {
            return Ok(None);
        };
        self.pos = end;
        Ok(Some(qualifier))
    }
}
