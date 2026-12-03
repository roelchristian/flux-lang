//! Shape-only, irrefutable binding patterns shared by declaration discovery
//! and lowering. The existing checked match owns the shape proof.
use super::{
    originated, Binding, Expr, MatchCase, MatchPattern, MatchPatternKind, PResult, Parser, Stmt,
};
use crate::{lexer::is_ident, Error};
use std::collections::HashSet;

const PATTERN_DEPTH: usize = 32;
const PATTERN_NODES: usize = 256;

impl Parser {
    pub(super) fn destructure_at(&self, at: usize, delimiter: &str) -> bool {
        (matches!(self.at(at), "(" | ".{") || (delimiter == ":=" && self.at(at) == "[|"))
            && self
                .end_of_group(at)
                .is_some_and(|end| self.at(end + 1) == delimiter)
    }

    pub(super) fn binding_pattern(&self, at: usize) -> PResult<(MatchPattern, usize, Vec<usize>)> {
        let mut cursor = at;
        let mut binders = Vec::new();
        let mut names = HashSet::new();
        let mut work = 0;
        let pattern =
            self.binding_pattern_at(&mut cursor, &mut binders, &mut names, &mut work, 0)?;
        if !matches!(
            pattern.kind,
            MatchPatternKind::Tuple(_) | MatchPatternKind::Record(_)
        ) || binders.is_empty()
        {
            return Err(Error::new(
                pattern.span.start,
                "destructuring needs a tuple, record or dense vector pattern with at least one binding",
            )
            .with_excerpt(pattern.span.end));
        }
        Ok((pattern, cursor, binders))
    }

    fn binding_pattern_at<'a>(
        &'a self,
        at: &mut usize,
        binders: &mut Vec<usize>,
        names: &mut HashSet<&'a str>,
        work: &mut usize,
        depth: usize,
    ) -> PResult<MatchPattern> {
        use MatchPatternKind::*;
        let start = *at;
        let Some(token) = self.toks.get(start) else {
            return Err(Error::new(
                self.eof,
                "expected an irrefutable binding pattern",
            ));
        };
        if depth >= PATTERN_DEPTH || *work >= PATTERN_NODES {
            return Err(Error::new(
                token.start,
                "destructuring pattern is too complex",
            ));
        }
        *work += 1;
        *at += 1;
        let error = |at: usize, message: &str| {
            Error::new(self.toks.get(at).map_or(self.eof, |t| t.start), message)
        };
        let kind = match token.text.as_str() {
            "_" => Wildcard,
            "[|" if depth == 0 => {
                let mut fields = Vec::new();
                while self.at(*at) != "]" {
                    fields.push(self.binding_pattern_at(at, binders, names, work, depth + 1)?);
                }
                *at += 1;
                Tuple(fields)
            }
            "(" => {
                let first = self.binding_pattern_at(at, binders, names, work, depth + 1)?;
                if self.at(*at) != "," {
                    return Err(error(
                        *at,
                        "destructuring tuple needs at least two positions",
                    ));
                }
                let mut fields = vec![first];
                while self.at(*at) == "," {
                    *at += 1;
                    fields.push(self.binding_pattern_at(at, binders, names, work, depth + 1)?);
                }
                if self.at(*at) != ")" {
                    return Err(error(*at, "expected ')' after destructuring tuple"));
                }
                *at += 1;
                Tuple(fields)
            }
            ".{" => {
                let mut fields = Vec::new();
                let mut used = HashSet::new();
                loop {
                    let field_at = *at;
                    let field = self.at(*at);
                    if !is_ident(field) || !used.insert(field) {
                        return Err(error(
                            *at,
                            "expected a unique field in destructuring record",
                        ));
                    }
                    *at += 1;
                    let sub = if self.at(*at) == ":=" {
                        *at += 1;
                        self.binding_pattern_at(at, binders, names, work, depth + 1)?
                    } else {
                        if *work >= PATTERN_NODES {
                            return Err(error(field_at, "destructuring pattern is too complex"));
                        }
                        *work += 1;
                        if !names.insert(field) {
                            return Err(error(field_at, "duplicate destructuring binder"));
                        }
                        binders.push(field_at);
                        Bind(field.to_owned())
                            .with_span(self.toks[field_at].start..self.toks[field_at].end)
                    };
                    fields.push((field.to_owned(), sub));
                    if self.at(*at) != "," {
                        break;
                    }
                    *at += 1;
                }
                if self.at(*at) != "}" {
                    return Err(error(*at, "expected '}' after destructuring record"));
                }
                *at += 1;
                Record(fields)
            }
            name if is_ident(name) => {
                if !names.insert(name) {
                    return Err(error(start, "duplicate destructuring binder"));
                }
                binders.push(start);
                Bind(name.to_owned())
            }
            _ => return Err(error(
                start,
                "destructuring accepts only irrefutable tuple, record, binder or wildcard patterns",
            )),
        };
        Ok(kind.with_span(token.start..self.toks[*at - 1].end))
    }

    pub(super) fn destructuring_definition(&mut self, effect: bool) -> PResult<Vec<Stmt>> {
        let dense = self.at(self.pos) == "[|";
        let (pattern, end, binders) = self.binding_pattern(self.pos)?;
        let start = pattern.span.start;
        self.pos = end;
        self.expect(":=")?;
        let mut subject = self.expr(effect)?;
        let span = pattern.span.clone();
        if dense {
            let MatchPatternKind::Tuple(fields) = &pattern.kind else {
                unreachable!("dense binding lowers to a tuple pattern");
            };
            let width = originated(
                Expr::Num(format!("{}n", fields.len())),
                Some(span.clone()),
                &mut self.origins,
            );
            subject = originated(
                Expr::Call(
                    crate::core::shape::BIND_VECTOR.to_owned(),
                    vec![width, subject],
                ),
                Some(span.clone()),
                &mut self.origins,
            );
        }
        let names: Vec<String> = binders.iter().map(|&at| self.at(at).to_owned()).collect();
        let mut slots: Vec<_> = names
            .iter()
            .map(|name| {
                originated(
                    Expr::Name(name.clone()),
                    Some(span.clone()),
                    &mut self.origins,
                )
            })
            .collect();
        let multiple = slots.len() > 1;
        let body = if multiple {
            originated(Expr::Tuple(slots), Some(span.clone()), &mut self.origins)
        } else {
            slots.pop().expect("nonempty binders")
        };
        let matched = originated(
            Expr::Match(
                Box::new(subject),
                vec![MatchCase {
                    pattern,
                    body,
                    start,
                }],
            ),
            Some(span),
            &mut self.origins,
        );
        self.expect_item_boundary()?;
        let hidden = self.decl_link(&format!("\0vinculum:{start}"));
        let def = |name, body, start| Stmt::Def {
            name,
            params: Vec::new(),
            param_types: Vec::new(),
            result_type: None,
            body,
            start,
        };
        let mut defs = vec![def(hidden.clone(), matched, start)];
        for (slot, (name, at)) in names.into_iter().zip(binders).enumerate() {
            let token = &self.toks[at];
            let span = token.start..token.end;
            let body = originated(
                Expr::Name(hidden.clone()),
                Some(span.clone()),
                &mut self.origins,
            );
            let body = if multiple {
                originated(
                    Expr::Call(format!(".{}", slot + 1), vec![body]),
                    Some(span.clone()),
                    &mut self.origins,
                )
            } else {
                body
            };
            defs.push(def(self.decl_link(&name), body, span.start));
            self.scope().insert(name, Binding::Value);
        }
        Ok(defs)
    }
}

impl MatchPatternKind {
    fn with_span(self, span: std::ops::Range<usize>) -> MatchPattern {
        MatchPattern { span, kind: self }
    }
}
