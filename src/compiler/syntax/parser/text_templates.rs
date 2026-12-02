//! Checked text template parsing and provenance-preserving lowering.

use super::{
    annotation::annotation_tokens, originated, Expr, PResult, Parser, TypeAnnotation,
    TypeAnnotationKind, DIRECT_ARITY_LIMIT,
};
use crate::{
    compiler::syntax::text_template::{decode_text, scan, Kind, Part},
    core::textus::{parse_options, RENDER_FORMAT, RENDER_SCALAR},
    layout,
    lexer::Token,
    Error,
};
use std::{mem, ops::Range};

impl Parser {
    pub(super) fn interpolated_string(&mut self, token: &Token) -> PResult<Expr> {
        let mut parts = Vec::new();
        let template = scan(
            &token.text,
            0,
            Kind::Interpolation,
            self.uses_current_morphology(),
            |part| parts.push(part),
        )
        .map_err(|err| err.offset_by(token.start))?;
        let mut segments = Vec::with_capacity(parts.len());
        for part in parts {
            let (segment, span) = match part {
                Part::Text(range) => {
                    let text = decode_text(&token.text, range.clone(), template.margin)
                        .map_err(|err| err.offset_by(token.start))?;
                    (
                        Expr::Str(text),
                        (token.start + range.start)..(token.start + range.end),
                    )
                }
                Part::Field(range) => {
                    let value = self.interpolated_expression(
                        &token.text[range.clone()],
                        token.start + range.start,
                    )?;
                    let render = Expr::Call(RENDER_SCALAR.to_owned(), vec![value]);
                    (
                        render,
                        (token.start + range.start - 1)..(token.start + range.end + 1),
                    )
                }
            };
            segments.push(originated(segment, Some(span), &mut self.origins));
        }
        Ok(self.finish_text_segments(segments))
    }

    fn finish_text_segments(&mut self, mut segments: Vec<Expr>) -> Expr {
        match segments.len() {
            0 => Expr::Str(String::new()),
            1 => {
                // The caller supplies the principal origin for a
                // transparent single piece; preserve its child's provenance.
                self.origins.pop();
                segments.pop().expect("one template segment")
            }
            _ => {
                let pieces = originated(Expr::Array(segments), None, &mut self.origins);
                Expr::Call("+/".to_owned(), vec![pieces])
            }
        }
    }

    fn interpolated_expression(&mut self, source: &str, base: usize) -> PResult<Expr> {
        let mut tokens = self
            .surface_syntax()
            .lex_for_profile(source)
            .and_then(|tokens| layout::translate_with_syntax(source, tokens, self.surface_syntax()))
            .map_err(|err| err.offset_by(base))?;
        if tokens.is_empty() {
            return Err(
                Error::new(base, "empty interpolation field").with_excerpt(base + source.len())
            );
        }
        for token in &mut tokens {
            token.start += base;
            token.end += base;
        }

        // Parse precisely one ordinary pure expression, using the containing
        // declaration's lexical scope and provenance stack. The opaque token
        // stays a single formatter lexeme, so no independently formatted
        // applications can escape the field.
        let old_tokens = mem::replace(&mut self.toks, tokens);
        let old_groups = mem::take(&mut self.group_ends);
        let old_pos = mem::replace(&mut self.pos, 0);
        let old_eof = mem::replace(&mut self.eof, base + source.len());
        let old_formatting = self.formatting_applications.take();
        self.index_groups();
        let parsed = self.expr(false).and_then(|expr| {
            // An offside expression may finish with a virtual item boundary
            // at the fragment's EOF. This does not introduce a second field.
            while self.toks.get(self.pos).is_some_and(|token| {
                token.text == layout::ITEM_BOUNDARY && token.start == token.end
            }) {
                self.pos += 1;
            }
            if self.pos == self.toks.len() {
                Ok(expr)
            } else {
                self.err("expected exactly one expression in interpolation field")
            }
        });
        self.toks = old_tokens;
        self.group_ends = old_groups;
        self.pos = old_pos;
        self.eof = old_eof;
        self.formatting_applications = old_formatting;
        parsed
    }
}

struct FormatHole {
    index: Option<usize>,
    annotation: Option<TypeAnnotation>,
    options: Option<(String, Range<usize>)>,
}

struct FormatParameter {
    span: Range<usize>,
    annotation: Option<TypeAnnotation>,
}

#[derive(Default)]
struct FormatParameters {
    slots: Vec<Option<FormatParameter>>,
    indexed: Option<bool>,
}

fn parameter_name(index: usize) -> String {
    // Not a source identifier. The lambda provides a new scope even for
    // nested formatting functions and repeated positions.
    format!("\0textus.hole.{index}")
}

impl FormatParameters {
    fn add(
        &mut self,
        index: Option<usize>,
        annotation: Option<TypeAnnotation>,
        span: Range<usize>,
    ) -> PResult<usize> {
        let indexed = index.is_some();
        if self.indexed.is_some_and(|previous| indexed != previous) {
            return Err(
                Error::new(span.start, "cannot mix anonymous and indexed format holes")
                    .with_excerpt(span.end),
            );
        }
        self.indexed = Some(indexed);
        let index = index.unwrap_or(self.slots.len() + 1);
        if !(1..=DIRECT_ARITY_LIMIT).contains(&index) {
            return Err(Error::new(
                span.start,
                format!("format argument index must be within 1..={DIRECT_ARITY_LIMIT}"),
            )
            .with_excerpt(span.end));
        }
        if self.slots.len() < index {
            self.slots.resize_with(index, || None);
        }
        let slot = &mut self.slots[index - 1];
        if let Some(previous) = slot {
            if let Some(annotation) = annotation {
                if let Some(first) = &previous.annotation {
                    if first.kind != annotation.kind {
                        return Err(Error::new(
                            span.start,
                            "conflicting types for repeated format index",
                        )
                        .with_excerpt(span.end)
                        .with_note(
                            crate::diagnostic::Span::new(first.span.start, first.span.end),
                            "first type annotation is here",
                        ));
                    }
                } else {
                    previous.annotation = Some(annotation);
                }
            }
        } else {
            *slot = Some(FormatParameter { span, annotation });
        }
        Ok(index)
    }

    fn finish(self, token: &Token) -> PResult<(Vec<String>, Vec<Option<TypeAnnotation>>)> {
        if self.slots.is_empty() {
            return Err(
                Error::new(token.start, "formatting function requires a hole")
                    .with_excerpt(token.end)
                    .with_help("write an ordinary string when no arguments are needed"),
            );
        }
        if let Some(missing) = self.slots.iter().position(Option::is_none) {
            let later = self.slots[missing + 1..]
                .iter()
                .flatten()
                .next()
                .expect("gap must precede indexed argument");
            return Err(Error::new(
                later.span.start,
                format!(
                    "format indices must be contiguous; missing argument {}",
                    missing + 1
                ),
            )
            .with_excerpt(later.span.end));
        }
        Ok(self
            .slots
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, parameter)| (parameter_name(i + 1), parameter.annotation))
            .unzip())
    }
}

impl Parser {
    pub(super) fn formatting_function(&mut self, token: &Token) -> PResult<Expr> {
        let mut parts = Vec::new();
        let template = scan(
            &token.text,
            0,
            Kind::Formatting,
            self.uses_current_morphology(),
            |part| parts.push(part),
        )
        .map_err(|err| err.offset_by(token.start))?;
        let mut parameters = FormatParameters::default();
        let mut segments = Vec::with_capacity(parts.len());
        for part in parts {
            let (segment, span) = match part {
                Part::Text(range) => {
                    let text = decode_text(&token.text, range.clone(), template.margin)
                        .map_err(|err| err.offset_by(token.start))?;
                    (
                        Expr::Str(text),
                        (token.start + range.start)..(token.start + range.end),
                    )
                }
                Part::Field(range) => {
                    let span = (token.start + range.start - 1)..(token.start + range.end + 1);
                    let hole =
                        self.format_hole(&token.text[range.clone()], token.start + range.start)?;
                    let index = parameters.add(hole.index, hole.annotation, span.clone())?;
                    let arg = originated(
                        Expr::Name(parameter_name(index)),
                        Some(span.clone()),
                        &mut self.origins,
                    );
                    let render = if let Some((options, option_span)) = hole.options {
                        let options =
                            originated(Expr::Str(options), Some(option_span), &mut self.origins);
                        Expr::Call(RENDER_FORMAT.to_owned(), vec![arg, options])
                    } else {
                        Expr::Call(RENDER_SCALAR.to_owned(), vec![arg])
                    };
                    (render, span)
                }
            };
            segments.push(originated(segment, Some(span), &mut self.origins));
        }
        let (names, annotations) = parameters.finish(token)?;
        let body = self.finish_text_segments(segments);
        let body = Box::new(originated(
            body,
            Some(token.start..token.end),
            &mut self.origins,
        ));
        if annotations.iter().any(Option::is_some) {
            Ok(Expr::TypedLambda(names, annotations, body))
        } else {
            Ok(Expr::Lambda(names, body))
        }
    }

    fn format_hole(&self, source: &str, base: usize) -> PResult<FormatHole> {
        let (index, specification) = match source.split_once(':') {
            Some((index, specification)) => (index, Some(specification)),
            None => (source, None),
        };
        let (annotation, options) = match specification {
            Some(specification) => match specification.split_once(':') {
                Some((annotation, options)) => (Some(annotation), Some(options)),
                None if specification.as_bytes().first().is_some_and(|byte| {
                    matches!(byte, b'<' | b'^' | b'>' | b'.' | b'0'..=b'9')
                }) =>
                {
                    (None, Some(specification))
                }
                None => (Some(specification), None),
            },
            None => (None, None),
        };
        let annotation_start = base + index.len() + 1;
        let position = index.trim_ascii();
        let index = if position.is_empty() {
            None
        } else {
            if !position.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(Error::new(base, "expected a decimal format index")
                    .with_excerpt(base + index.len()));
            }
            // Treat decimal overflow the same as the checked index bound.
            Some(position.parse::<usize>().unwrap_or(usize::MAX))
        };
        let annotation = annotation
            .map(|annotation| {
                let offset = annotation_start;
                let mut tokens = self
                    .surface_syntax()
                    .lex_for_profile(annotation)
                    .map_err(|err| err.offset_by(offset))?;
                for token in &mut tokens {
                    token.start += offset;
                    token.end += offset;
                }
                let ann = annotation_tokens(&tokens, offset + annotation.len())?;
                if !matches!(ann.kind, TypeAnnotationKind::Primitive(_)) {
                    return Err(Error::new(
                        ann.span.start,
                        "format hole annotation must name a scalar type",
                    )
                    .with_excerpt(ann.span.end));
                }
                Ok(ann)
            })
            .transpose()?;
        let options = options
            .map(|source_options| {
                let end = base + source.len();
                let span = (end - source_options.len())..end;
                parse_options(source_options)
                    .map_err(|why| Error::new(span.start, why).with_excerpt(span.end))?;
                Ok((source_options.to_owned(), span))
            })
            .transpose()?;
        Ok(FormatHole {
            index,
            annotation,
            options,
        })
    }
}
