//! Attached structural syntax lowers to checked projections and lenses.
use super::{originated, Expr, Origin, PResult, Parser};
use crate::{
    lexer::{is_ident, Token},
    Error,
};
use std::ops::Range;

const MAX_PATH: usize = 24;

pub(super) fn selector(text: &str) -> bool {
    text.strip_prefix('.').is_some_and(|rest| {
        rest.split('.').all(|part| {
            is_ident(part) || (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
    })
}

pub(super) fn path(text: &str) -> bool {
    selector(text) && text[1..].contains('.')
}

pub(super) fn segments(text: &str) -> usize {
    text.bytes().filter(|&byte| byte == b'.').count()
}

pub(super) fn check_path(text: &str, span: Range<usize>) -> PResult<()> {
    if segments(text) > MAX_PATH {
        return Err(Error::new(
            span.start,
            "attached projection path exceeds the segment limit",
        )
        .with_excerpt(span.end));
    }
    Ok(())
}

// Input origin already emitted. Return the last projection without its root
// origin, which belongs to the enclosing authored expression.
pub(super) fn project(
    text: &str,
    mut input: Expr,
    span: Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    let mut fields = text[1..].split('.').peekable();
    while let Some(field) = fields.next() {
        input = Expr::Call(format!(".{field}"), vec![input]);
        if fields.peek().is_some() {
            origins.push(Origin::new(&input, Some(span.clone())));
        }
    }
    input
}

pub(super) fn reference(text: &str, span: Range<usize>, origins: &mut Vec<Origin>) -> Expr {
    let name = "\0projection-path-input".to_owned();
    let input = originated(Expr::Name(name.clone()), None, origins);
    let body = project(text, input, span.clone(), origins);
    let body = originated(body, Some(span), origins);
    Expr::Lambda(vec![name], Box::new(body))
}

pub(super) fn lens(token: &Token, origins: &mut Vec<Origin>) -> PResult<Expr> {
    let span = token.start..token.end;
    check_path(&token.text, span.clone())?;
    let Some(fields) = token
        .text
        .strip_prefix('.')
        .filter(|s| s.split('.').all(is_ident))
    else {
        return Err(Error::new(
            token.start,
            "structural update requires an attached named field path",
        )
        .with_excerpt(token.end));
    };
    let mut result = None;
    for field in fields.split('.') {
        let select = originated(Expr::Ref(format!(".{field}")), Some(span.clone()), origins);
        let step = originated(
            Expr::Call("rec.path".into(), vec![select]),
            Some(span.clone()),
            origins,
        );
        result = Some(if let Some(previous) = result {
            originated(
                Expr::Call("rec.then".into(), vec![previous, step]),
                Some(span.clone()),
                origins,
            )
        } else {
            step
        });
    }
    Ok(result.expect("nonempty field path"))
}

impl Parser {
    pub(super) fn structural_update(&mut self, token: &Token, effect: bool) -> PResult<Expr> {
        let field = self.next()?;
        if self.depth + segments(&field.text) >= 256 {
            return self.err("expression depth limit exceeded");
        }
        let lens = lens(&field, &mut self.origins)?;
        let over = token.text == ".@";
        let value = if over {
            self.callback_operand(effect)?
        } else {
            self.expr(effect)?
        };
        let root = self.expr(effect)?;
        Ok(Expr::Call(
            if over { "rec.over" } else { "rec.set" }.into(),
            vec![lens, value, root],
        ))
    }
}
