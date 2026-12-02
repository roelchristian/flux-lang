//! Bracket qualifiers attach to selected operators, never to data operands.
use super::{originated, Expr, Origin, PResult, Parser, SyntaxPolicy};
use crate::{
    builtins,
    core::applicatio::{MAX_ALIGNED_WIDTH, RANK_MAP},
    Error,
};

pub(crate) use crate::core::morphology::{axis_forms as qualifier_forms, AxisForm};

pub(super) struct AxisQualifier {
    pub builtin: &'static builtins::Builtin,
    dimensions: Vec<usize>,
    list: bool,
    span: std::ops::Range<usize>,
}

impl AxisQualifier {
    pub(super) fn wide_rank(&self) -> Option<usize> {
        (self.builtin.canonical == RANK_MAP).then_some(self.dimensions.len())
    }

    pub(super) fn call(&self, mut args: Vec<Expr>, origins: &mut Vec<Origin>) -> Expr {
        if self.wide_rank().is_some() {
            let sources = args.split_off(2);
            args.push(originated(Expr::Tuple(sources), None, origins));
        }
        Expr::Call(self.builtin.canonical.into(), args)
    }

    pub(super) fn expression(&self, origins: &mut Vec<Origin>) -> Expr {
        if self.list {
            let dims = self
                .dimensions
                .iter()
                .cloned()
                .map(|dimension| originated(Expr::Num(format!("{dimension}n")), None, origins))
                .collect();
            originated(Expr::Array(dims), Some(self.span.clone()), origins)
        } else {
            originated(
                Expr::Num(format!("{}n", self.dimensions[0])),
                Some(self.span.clone()),
                origins,
            )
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
        let head = self.at(start);
        if !self.uses_current_morphology()
            && (head == "#*" || head == ".:" && self.at(start + 1) == "#[")
        {
            return Ok(None);
        }
        // The lexer retains the ordinary table opener. Only this particular
        // adjacent pair reuses it as a coordinate qualifier.
        let spelling = if head == ".:" && self.at(start + 1) == "#[" {
            ".:#"
        } else {
            head
        };
        self.axis_qualifier_forms_at(start, spelling, qualifier_forms(spelling))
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
        let bracket = if spelling == ".:#" { "#[" } else { "[" };
        let Some(open) = self
            .toks
            .get(start + 1)
            .filter(|open| open.text == bracket && self.toks[start].end == open.start)
        else {
            return Ok(None);
        };
        let close = self.end_of_group(start + 1).ok_or_else(|| {
            Error::new(
                open.start,
                "expected a closing bracket for the attached axis qualifier",
            )
        })?;
        let tokens = &self.toks[start + 2..close];
        let wildcard = self.uses_current_morphology()
            && spelling == "+/"
            && matches!(tokens, [one] if one.text == "*");
        let noun = match spelling {
            "#*" => "shape",
            ".:#" => "coordinate",
            _ => "axis/rank",
        };
        let mut dimensions = Vec::new();
        let limit = if spelling == "@:" {
            MAX_ALIGNED_WIDTH
        } else {
            crate::core::shape::MAX_RANK
        };
        for token in tokens.iter().filter(|_| !wildcard) {
            let number = token.text.strip_suffix('n').unwrap_or(&token.text);
            let Some(n) = number
                .parse::<usize>()
                .ok()
                .filter(|_| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
            else {
                return Err(Error::new(
                    token.start,
                    format!("{noun} qualifiers require natural literals"),
                )
                .with_excerpt(token.end)
                .with_help(match spelling {
                    "#*" => "Use spaced `#* DIMS VALUES` for a computed shape.",
                    ".:#" => "Use `arr.get COORDS ARRAY` for already established coordinates, or `arr.at` for optional dynamic lookup.",
                    _ => "Use the named arr operation for computed axes or ranks.",
                }));
            };
            if !matches!(spelling, "@:" | "#*") && n == 0 {
                let label = if spelling == ".:#" {
                    "coordinates"
                } else {
                    "axes"
                };
                return Err(Error::new(
                    token.start,
                    format!("{label} in attached qualifiers are one-based"),
                )
                .with_excerpt(token.end));
            }
            if dimensions.len() == limit {
                return Err(Error::new(
                    token.start,
                    format!("{noun} qualifier rank exceeds {limit}"),
                )
                .with_excerpt(token.end));
            }
            dimensions.push(n);
        }
        let form = forms
            .iter()
            .find(|form| {
                if wildcard {
                    form.builtin == crate::core::derivatio::SUM_AXES
                } else {
                    (self.uses_current_morphology()
                        || form.builtin != crate::core::derivatio::SUM_AXES)
                        && form.accepts(dimensions.len())
                }
            })
            .ok_or_else(|| {
                Error::new(
                    open.start,
                    format!("wrong number of literals in {noun} qualifier"),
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
}
