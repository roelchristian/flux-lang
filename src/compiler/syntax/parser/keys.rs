//! Attached selector keys are grammar, not computed configuration operands.
use super::{originated, structural, Expr, Origin, PResult, Parser, SyntaxPolicy};
use crate::core::morphology::{key_form, KeyForm};
use std::ops::Range;

type GroupedSummary = (Expr, Vec<Origin>, Range<usize>);

pub(super) struct KeyQualifier {
    pub(super) head: &'static str,
    form: KeyForm,
    pub(super) span: Range<usize>,
    fields: Vec<(String, Range<usize>)>,
    pub(super) projection: Option<Range<usize>>,
    pub(super) summary_open: Option<usize>,
}

impl KeyQualifier {
    pub(super) fn sort(&self) -> bool {
        self.form.sort
    }

    pub(super) fn selector_keys(&self) -> impl DoubleEndedIterator<Item = KeyQualifier> + '_ {
        self.fields.iter().map(|(field, span)| Self {
            head: self.head,
            form: self.form,
            span: span.clone(),
            fields: vec![(field.clone(), span.clone())],
            projection: None,
            summary_open: None,
        })
    }

    pub(super) fn join(&self) -> bool {
        self.form.width == 2
    }

    pub(super) fn width(&self) -> usize {
        self.form.width
    }

    pub(super) fn builtin(&self) -> &str {
        self.form.target
    }

    pub(super) fn fields(&self) -> &[(String, Range<usize>)] {
        &self.fields
    }

    // Caller owns the key's root origin.
    pub(super) fn expression(&self, origins: &mut Vec<Origin>) -> Expr {
        if let [(field, span)] = self.fields.as_slice() {
            return if structural::path(field) {
                structural::reference(field, span.clone(), origins)
            } else {
                Expr::Ref(field.clone())
            };
        }

        let input = "\0qualified-key-input".to_owned();
        let fields = self
            .fields
            .iter()
            .map(|(field, span)| {
                let row = originated(Expr::Name(input.clone()), None, origins);
                let projection = structural::project(field, row, span.clone(), origins);
                originated(projection, Some(span.clone()), origins)
            })
            .collect();
        let body = originated(Expr::Tuple(fields), Some(self.span.clone()), origins);
        Expr::Lambda(vec![input], Box::new(body))
    }
}

impl Parser {
    pub(super) fn key_qualifier_at(&self, start: usize) -> PResult<Option<(KeyQualifier, usize)>> {
        self.key_qualifier(start)
    }

    pub(super) fn tacit_key_qualifier_at(
        &self,
        start: usize,
    ) -> PResult<Option<(KeyQualifier, usize)>> {
        if self.legacy_key_boundary_at(start).is_some() {
            return Ok(None);
        }
        self.key_qualifier(start)
    }

    // Used only by migration readers. The current grammar always interprets
    // an attached selector-only list as a qualifier, not a collection.
    pub(super) fn legacy_key_boundary_at(&self, start: usize) -> Option<usize> {
        if matches!(
            self.grammar,
            super::MigrationProfile::Current
                | super::MigrationProfile::PreApplicatio
                | super::MigrationProfile::PreEconomia
        ) || self.surface_syntax() != SyntaxPolicy::Canonical
            || self.at(start) != "=."
            || self.at(start + 1) != "["
            || self.toks[start].end != self.toks[start + 1].start
        {
            return None;
        }
        let close = self.end_of_group(start + 1)?;
        let selectors = &self.toks[start + 2..close];
        (!super::tacit::key_source_follows(self.at(close + 1))
            && selectors
                .first()
                .is_some_and(|t| structural::selector(&t.text))
            && selectors
                .iter()
                .all(|t| t.text == "," || structural::selector(&t.text)))
        .then_some(self.toks[start + 1].start)
    }

    fn key_qualifier(&self, start: usize) -> PResult<Option<(KeyQualifier, usize)>> {
        let head = self.at(start);
        if self.surface_syntax() != SyntaxPolicy::Canonical {
            return Ok(None);
        }
        let Some(form) = key_form(head) else {
            return Ok(None);
        };
        let Some(open) = self
            .toks
            .get(start + 1)
            .filter(|t| t.text == "[" && self.toks[start].end == t.start)
        else {
            return Ok(None);
        };
        let Some(close) = self.end_of_group(start + 1) else {
            return Ok(None);
        };
        let summary_open = if head == "=:/" {
            if !self.grammar.economia() {
                return Ok(None);
            }
            let next = close + 1;
            if self.at(next) != "{" || self.toks[close].end != self.toks[next].start {
                return Ok(None);
            }
            Some(next)
        } else {
            None
        };
        let authored = &self.toks[start + 2..close];
        // A non-selector operand keeps its old meaning even with no
        // whitespace, e.g. =.[1z 2z] or =.[.id row]. Never reinterpret it.
        if authored.is_empty()
            || authored
                .first()
                .is_some_and(|t| !structural::selector(&t.text))
            || authored
                .iter()
                .any(|t| t.text != "," && !structural::selector(&t.text))
        {
            if summary_open.is_some() {
                return Err(crate::Error::new(
                    open.start,
                    "grouped record requires one or more key selectors",
                )
                .with_excerpt(self.toks[close].end));
            }
            return Ok(None);
        }
        let mut fields = Vec::new();
        let mut separator = false;
        for field in authored {
            if field.text == "," && !separator {
                separator = true;
                continue;
            }
            if field.text == "," {
                return Err(
                    crate::Error::new(field.start, "expected a key selector after comma")
                        .with_excerpt(field.end),
                );
            }
            separator = false;
            if fields.len() == super::DIRECT_ARITY_LIMIT {
                return Err(
                    crate::Error::new(field.start, "attached key selector limit exceeded")
                        .with_excerpt(field.end),
                );
            }
            let span = field.start..field.end;
            structural::check_path(&field.text, span.clone())?;
            fields.push((field.text.clone(), span));
        }
        let projection = if self.grammar.economia()
            && matches!(head, "*=" | "*?")
            && self.at(close + 1) == "{"
            && self.toks[close].end == self.toks[close + 1].start
        {
            let end = self.end_of_group(close + 1).ok_or_else(|| {
                crate::Error::new(
                    self.toks[close + 1].start,
                    "unclosed join result projection",
                )
            })?;
            Some(close + 1..end + 1)
        } else {
            None
        };
        let end = if let Some(summary_open) = summary_open {
            self.end_of_group(summary_open).ok_or_else(|| {
                crate::Error::new(
                    self.toks[summary_open].start,
                    "unclosed grouped record summary",
                )
            })? + 1
        } else {
            projection.as_ref().map_or(close + 1, |range| range.end)
        };
        Ok(Some((
            KeyQualifier {
                head: form.spelling,
                form,
                span: open.start..self.toks[close].end,
                fields,
                projection,
                summary_open,
            },
            end,
        )))
    }

    pub(super) fn parse_join_projection(
        &mut self,
        qualifier: &KeyQualifier,
        level: usize,
    ) -> PResult<Option<GroupedSummary>> {
        let Some(range) = &qualifier.projection else {
            return Ok(None);
        };
        let end = self.pos;
        self.pos = range.start;
        let mark = self.origins.len();
        let callback = self.join_projection_callback(level);
        let span = self.toks[range.start].start..self.toks[range.end - 1].end;
        self.pos = end;
        Ok(Some((callback?, self.origins.split_off(mark), span)))
    }

    pub(super) fn ordinary_key_qualifier(
        &mut self,
        start: usize,
        qualifier: KeyQualifier,
        effect: bool,
    ) -> PResult<Expr> {
        let max_segments = qualifier
            .fields
            .iter()
            .map(|(field, _)| structural::segments(field))
            .max()
            .expect("admitted qualifier is nonempty");
        let nested = if qualifier.sort() {
            qualifier.fields.len() - 1
        } else {
            0
        };
        if self.depth + nested + max_segments + 2 >= 256 {
            return self.err("expanded key qualifier depth limit exceeded");
        }

        // Sort does not require a new tuple ordering type. Stable passes
        // from the least significant key to the most significant implement
        // lexicographic ordering and keep the written source single-use.
        if qualifier.sort() {
            let mark = self.origins.len();
            let mut keys = Vec::new();
            for selector in qualifier.selector_keys() {
                let key = selector.expression(&mut self.origins);
                let key = originated(key, Some(selector.span.clone()), &mut self.origins);
                keys.push((key, self.origins.split_off(mark)));
            }
            self.depth += nested;
            let source = self.expr(effect);
            self.depth -= nested;
            let mut source = source?;
            let mut source_origins = self.origins.split_off(mark);
            for (i, (key, origins)) in keys.into_iter().enumerate().rev() {
                self.origins.extend(origins);
                self.origins.extend(source_origins);
                source = Expr::Call(qualifier.builtin().into(), vec![key, source]);
                if i == 0 {
                    return Ok(source);
                }
                self.origins
                    .push(Origin::new(&source, Some(qualifier.span.clone())));
                source_origins = self.origins.split_off(mark);
            }
            unreachable!("admitted qualifier is nonempty");
        }
        let projection = self.parse_join_projection(&qualifier, 0)?;
        let mark = self.origins.len();
        let key = qualifier.expression(&mut self.origins);
        let key = originated(key, Some(qualifier.span.clone()), &mut self.origins);
        if let Some(open) = qualifier.summary_open {
            let summary = self.grouped_record_callback(&qualifier, open, 0)?;
            let source = self.expr(effect)?;
            return Ok(Expr::Call(
                qualifier.builtin().into(),
                vec![key, summary, source],
            ));
        }
        let operand_mark = self.origins.len();
        let first = self.expr(effect)?;
        if qualifier.join() {
            let second = self.expr(effect)?;
            let joined = structural::same_key_join(
                &format!("{}:", qualifier.builtin()),
                key,
                [first, second],
                start,
                mark..operand_mark,
                &mut self.origins,
            );
            return Ok(if let Some((callback, origins, span)) = projection {
                let join_span = start..self.toks[self.pos - 1].end;
                let joined = originated(joined, Some(join_span), &mut self.origins);
                lower_join_projection(joined, callback, origins, span, &mut self.origins)
            } else {
                joined
            });
        }
        Ok(Expr::Call(qualifier.builtin().into(), vec![key, first]))
    }
}

/// Keep the table join and row-view admission ahead of projection
/// construction, just as in an explicit table comprehension.
pub(super) fn lower_join_projection(
    joined: Expr,
    callback: Expr,
    children: Vec<Origin>,
    span: Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    let name = format!("\0relatio.join-rows:{}", span.start);
    let rows = originated(
        Expr::Call(crate::core::comprehensio::ROWS.into(), vec![joined]),
        Some(span.clone()),
        origins,
    );
    origins.extend(children);
    let callback = originated(callback, Some(span.clone()), origins);
    let source = originated(Expr::Name(name.clone()), None, origins);
    let projected = originated(
        Expr::Call("@:".into(), vec![callback, source]),
        Some(span.clone()),
        origins,
    );
    let table = originated(
        Expr::Call("#[".into(), vec![projected]),
        Some(span.clone()),
        origins,
    );
    Expr::Block(
        vec![super::Stmt::Def {
            name,
            params: vec![],
            param_types: vec![],
            result_type: None,
            body: rows,
            start: span.start,
        }],
        Some(Box::new(table)),
    )
}
