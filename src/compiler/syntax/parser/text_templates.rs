//! Checked text template parsing and provenance-preserving lowering.

use super::{originated, Expr, PResult, Parser};
use crate::{
    compiler::syntax::text_template::{decode_text, scan, Kind, Part},
    core::textus::RENDER_SCALAR,
    layout,
    lexer::Token,
    Error,
};
use std::mem;

impl Parser {
    pub(super) fn interpolated_string(&mut self, token: &Token) -> PResult<Expr> {
        let mut parts = Vec::new();
        let template = scan(&token.text, 0, Kind::Interpolation, |part| parts.push(part))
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
        Ok(match segments.len() {
            0 => Expr::Str(String::new()),
            1 => {
                // The outer token supplies the principal origin for a
                // transparent single piece; preserve its child's provenance.
                self.origins.pop();
                segments.pop().expect("one template segment")
            }
            _ => {
                let pieces = originated(Expr::Array(segments), None, &mut self.origins);
                Expr::Call("+/".to_owned(), vec![pieces])
            }
        })
    }

    fn interpolated_expression(&mut self, source: &str, base: usize) -> PResult<Expr> {
        let mut tokens = self
            .syntax
            .lex(source)
            .and_then(|tokens| layout::translate_with_syntax(source, tokens, self.syntax))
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
