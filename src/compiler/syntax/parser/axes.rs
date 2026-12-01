//! Bracket qualifiers attach to selected operators, never to data operands.
use super::{originated, Expr, Origin, PResult, Parser, SyntaxPolicy};
use crate::{builtins, lexer::Token, Error};

pub(crate) struct AxisForm {
    pub(crate) builtin: &'static str,
    pub(crate) minimum: usize,
    pub(crate) exact: bool,
    list: bool,
}

impl AxisForm {
    pub(super) const fn exact(builtin: &'static str, minimum: usize, list: bool) -> Self {
        Self {
            builtin,
            minimum,
            exact: true,
            list,
        }
    }

    const fn at_least(builtin: &'static str, minimum: usize) -> Self {
        Self {
            builtin,
            minimum,
            exact: false,
            list: true,
        }
    }

    fn accepts(&self, count: usize) -> bool {
        count == self.minimum || (!self.exact && count > self.minimum)
    }
}

/// One table drives qualifier recognition, lexical dispatch and help.
pub(crate) fn qualifier_forms(spelling: &str) -> &'static [AxisForm] {
    match spelling {
        "+/" => const { &[AxisForm::exact("arr.sum_axis", 1, false)] },
        "@/" => {
            const {
                &[
                    AxisForm::exact("arr.red", 1, false),
                    AxisForm::at_least("arr.reds", 2),
                ]
            }
        }
        "/:" => {
            const {
                &[
                    AxisForm::exact("arr.fold", 1, false),
                    AxisForm::at_least("arr.folds", 2),
                ]
            }
        }
        "\\:" => const { &[AxisForm::exact("arr.scana", 1, false)] },
        "|:" => const { &[AxisForm::at_least("arr.axes", 0)] },
        ".:" => const { &[AxisForm::exact("arr.gather", 1, false)] },
        ".=" => const { &[AxisForm::exact("arr.scatter", 1, false)] },
        "@[]" => const { &[AxisForm::at_least("arr.@[]", 1)] },
        "@:" => {
            const {
                &[
                    AxisForm::exact("arr.rankmap", 1, false),
                    AxisForm::exact("arr.rank2", 2, true),
                ]
            }
        }
        _ => &[],
    }
}

pub(crate) fn qualifier_head(spelling: &str) -> bool {
    !qualifier_forms(spelling).is_empty()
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
        self.axis_qualifier_forms_at(start, self.at(start), qualifier_forms(self.at(start)))
    }

    pub(super) fn axis_qualifier_forms_at(
        &self,
        start: usize,
        spelling: &str,
        forms: &[AxisForm],
    ) -> PResult<Option<(AxisQualifier, usize)>> {
        if self.surface_syntax() != SyntaxPolicy::Canonical || forms.is_empty() {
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
            if spelling != "@:" && n == 0 {
                return Err(
                    Error::new(token.start, "axes in attached qualifiers are one-based")
                        .with_excerpt(token.end),
                );
            }
            if dimensions.len() == crate::core::shape::MAX_RANK {
                return Err(Error::new(
                    token.start,
                    format!(
                        "axis/rank qualifier rank exceeds {}",
                        crate::core::shape::MAX_RANK
                    ),
                )
                .with_excerpt(token.end));
            }
            dimensions.push(Expr::Num(format!("{n}n")));
        }
        let form = forms
            .iter()
            .find(|form| form.accepts(dimensions.len()))
            .ok_or_else(|| {
                Error::new(
                    open.start,
                    "wrong number of literals in axis/rank qualifier",
                )
                .with_excerpt(self.toks[close].end)
            })?;
        Ok(Some((
            AxisQualifier {
                builtin: builtins::lookup(form.builtin)
                    .expect("registered qualified array operation"),
                dimensions,
                list: form.list,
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
