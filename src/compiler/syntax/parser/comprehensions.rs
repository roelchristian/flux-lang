//! Lower sequence comprehensions to checked, ordered collection operations.

use super::{originated, Expr, Origin, PResult, Parser, TypeAnnotation};
use crate::Error;
use std::ops::Range;

// Generated nested closures have constant size per qualifier. Bound the
// depth introduced by a long flat qualifier list before recursively checking it.
const MAX_QUALIFIERS: usize = 24;
const MAX_EXPANSION: usize = 128;

pub(super) struct Piece {
    expr: Expr,
    children: Vec<Origin>,
    span: Range<usize>,
}

impl Piece {
    fn into_expr(self, origins: &mut Vec<Origin>) -> Expr {
        origins.extend(self.children);
        originated(self.expr, Some(self.span), origins)
    }

    fn detach(expr: Expr, span: Range<usize>, mark: usize, origins: &mut Vec<Origin>) -> Self {
        Self {
            expr,
            children: origins.split_off(mark),
            span,
        }
    }
}

impl Parser {
    pub(super) fn comprehension_separator(&self, closing: &str) -> Option<usize> {
        self.find(self.pos, &[";"], &[closing])
    }

    fn comprehension_piece(
        &mut self,
        parse: impl FnOnce(&mut Self) -> PResult<Expr>,
    ) -> PResult<Piece> {
        let start = self.offset();
        let mark = self.origins.len();
        let expr = parse(self)?;
        let end = self.toks[self.pos - 1].end;
        Ok(Piece {
            expr,
            children: self.origins.split_off(mark),
            span: start..end,
        })
    }

    fn callback_piece(&mut self, level: usize, ends: &[&str]) -> PResult<Piece> {
        self.comprehension_piece(|p| p.comprehension_callback(level, ends))
    }

    pub(super) fn sequence_comprehension(
        &mut self,
        level: usize,
        source: impl FnOnce(&mut Self) -> PResult<Expr>,
    ) -> PResult<Expr> {
        let opening = self.toks[self.pos - 1].start;
        let mut stages = Vec::new();
        // Parse the projection in its own scope, but emit its
        // construction only after the input and all prefilters.
        let projection = self.callback_piece(level, &[";"])?;
        self.expect(";")?;
        let mut name = push_stage(&mut stages, opening, self.comprehension_piece(source)?);
        let mut count = 0;
        while self.eat(",") {
            count += 1;
            self.limit_comprehension_qualifiers(count)?;
            let callback = self.callback_piece(level, &[",", ";", "]"])?;
            name = push_stage(
                &mut stages,
                opening,
                self.comprehension_stage("?:", callback, name),
            );
        }
        name = push_stage(
            &mut stages,
            opening,
            self.comprehension_stage("@:", projection, name),
        );
        if self.eat(";") {
            let mut count = 1;
            loop {
                self.limit_comprehension_qualifiers(count)?;
                let callback = self.callback_piece(level, &[",", "]"])?;
                name = push_stage(
                    &mut stages,
                    opening,
                    self.comprehension_stage("?:", callback, name),
                );
                if !self.eat(",") {
                    break;
                }
                count += 1;
            }
        }
        self.expect("]")?;
        let span = opening..self.toks[self.pos - 1].end;
        let body = self.finish_comprehension(stages, span.clone());
        let mut pending = vec![(&body, self.depth)];
        while let Some((expr, depth)) = pending.pop() {
            if depth >= MAX_EXPANSION {
                return Err(
                    Error::new(opening, "expanded comprehension depth limit exceeded")
                        .with_excerpt(span.end),
                );
            }
            expr.for_each_child(|child| pending.push((child, depth + 1)));
        }
        Ok(body)
    }

    /// Application takes the whole stage as its operand before invoking the
    /// synthetic continuation. Callback capture construction therefore runs
    /// in stage order, while expected types still flow through every stage
    /// (unlike a series of independently inferred value declarations).
    fn finish_comprehension(
        &mut self,
        mut stages: Vec<(String, Piece)>,
        span: Range<usize>,
    ) -> Expr {
        let mark = self.origins.len();
        let (_, final_stage) = stages.pop().expect("comprehension has a projection");
        let mut body = final_stage.into_expr(&mut self.origins);
        for (name, input) in stages.into_iter().rev() {
            let annotation = TypeAnnotation::sequence_of_hole(input.span.clone());
            let step = originated(
                Expr::TypedLambda(vec![name], vec![Some(annotation)], Box::new(body)),
                None,
                &mut self.origins,
            );
            let input = input.into_expr(&mut self.origins);
            body = originated(
                Expr::Call("@".into(), vec![step, input]),
                Some(span.clone()),
                &mut self.origins,
            );
        }
        debug_assert!(self.origins.len() > mark);
        self.origins.pop(); // The ordinary or tacit parser owns the root.
        body
    }

    fn comprehension_name(&mut self, name: String) -> Expr {
        originated(Expr::Name(name), None, &mut self.origins)
    }

    fn comprehension_stage(&mut self, op: &str, callback: Piece, input: String) -> Piece {
        let mark = self.origins.len();
        let span = callback.span.clone();
        let callback = callback.into_expr(&mut self.origins);
        let input = self.comprehension_name(input);
        Piece::detach(
            Expr::Call(op.into(), vec![callback, input]),
            span,
            mark,
            &mut self.origins,
        )
    }

    pub(super) fn ordinary_comprehension_source(&mut self, effect: bool) -> PResult<Expr> {
        let expr = self.expr(effect)?;
        self.origins.pop(); // The piece owns its root's source envelope.
        Ok(expr)
    }

    fn limit_comprehension_qualifiers(&self, count: usize) -> PResult<()> {
        if count > MAX_QUALIFIERS {
            return self.err("comprehension qualifier limit exceeded");
        }
        Ok(())
    }
}

fn push_stage(stages: &mut Vec<(String, Piece)>, opening: usize, value: Piece) -> String {
    let name = format!("\0comprehension:{opening}:{}", stages.len());
    stages.push((name.clone(), value));
    name
}
