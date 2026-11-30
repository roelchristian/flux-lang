//! Dense comprehensions never filter an axis or infer a ragged shape.
use super::{originated, push_stage, Binding, Expr, PResult, Parser, TypeAnnotation};
use crate::lexer::is_ident;
use std::collections::HashMap;

impl Parser {
    pub(in super::super) fn dense_comprehension(
        &mut self,
        level: usize,
        effect: bool,
        source: impl FnOnce(&mut Self) -> PResult<Expr>,
    ) -> PResult<Expr> {
        let opening = self.toks[self.pos - 1].start;
        let separator = self
            .comprehension_separator("]")
            .expect("checked dense comprehension separator");
        if is_ident(self.at(separator + 1)) && self.at(separator + 2) == ":" {
            self.dense_generators(opening, separator, effect, source)
        } else {
            let projection = self.callback_piece(level, &[";"])?;
            self.expect(";")?;
            let input = self.comprehension_piece(source)?;
            self.reject_dense_selection()?;
            self.expect("]")?;
            let span = opening..self.toks[self.pos - 1].end;

            // Stage the input outside the callback's construction: captures
            // in the projection are evaluated after the source, not before.
            let name = format!("\0comprehension:{opening}:dense");
            let projection = projection.into_expr(&mut self.origins);
            let operand = originated(Expr::Name(name.clone()), None, &mut self.origins);
            let mapping = originated(
                Expr::Call("arr.map".into(), vec![projection, operand]),
                Some(span.clone()),
                &mut self.origins,
            );
            let continuation = originated(
                Expr::Lambda(vec![name], Box::new(mapping)),
                Some(span),
                &mut self.origins,
            );
            let input = input.into_expr(&mut self.origins);
            self.check_dense_expansion(
                Expr::Call("@".into(), vec![continuation, input]),
                opening..self.toks[self.pos - 1].end,
            )
        }
    }

    fn dense_generators(
        &mut self,
        opening: usize,
        separator: usize,
        effect: bool,
        first_source: impl FnOnce(&mut Self) -> PResult<Expr>,
    ) -> PResult<Expr> {
        let projection_start = self.pos;
        self.pos = separator + 1;
        let mut stages = Vec::new();
        let first = self.ident()?;
        self.expect(":")?;
        let input = self.comprehension_piece(first_source)?;
        let mut generators = vec![(first, push_stage(&mut stages, opening, input))];

        while self.eat(",") {
            if !is_ident(self.peek()) || self.at(self.pos + 1) != ":" {
                return self.err(
                    "dense comprehension requires independent generators; guards and local bindings are not supported",
                );
            }
            if generators.len() == crate::core::shape::MAX_RANK {
                return self.err("dense comprehension rank exceeds 16");
            }
            let name = self.ident()?;
            if generators.iter().any(|(bound, _)| bound == &name) {
                return self.err(format!("duplicate comprehension binding `{name}`"));
            }
            self.expect(":")?;
            // Do not introduce any generator item into a source's lexical
            // scope. Each axis has one independent, strict sequence.
            let input = self.ordinary_comprehension_piece(effect)?;
            generators.push((name, push_stage(&mut stages, opening, input)));
        }
        self.reject_dense_selection()?;
        self.expect("]")?;
        let end = self.pos;
        self.pos = projection_start;
        self.scopes.push(
            generators
                .iter()
                .map(|(name, _)| (name.clone(), Binding::Value))
                .collect::<HashMap<_, _>>(),
        );
        let projection = self.ordinary_comprehension_piece(false);
        self.scopes.pop();
        let projection = projection?;
        if self.pos != separator {
            return self.err("expected `;` after dense comprehension projection");
        }
        self.pos = end;
        let span = opening..self.toks[end - 1].end;

        let dimensions = generators
            .iter()
            .map(|(_, source)| {
                let source = originated(Expr::Name(source.clone()), None, &mut self.origins);
                originated(
                    Expr::Call("#".into(), vec![source]),
                    None,
                    &mut self.origins,
                )
            })
            .collect();
        let dimensions = originated(Expr::Array(dimensions), None, &mut self.origins);
        let projection = projection.into_expr(&mut self.origins);
        let mut cells = originated(Expr::Array(vec![projection]), None, &mut self.origins);
        for (name, source) in generators.into_iter().rev() {
            let callback = originated(
                Expr::Lambda(vec![name], Box::new(cells)),
                None,
                &mut self.origins,
            );
            let source = originated(Expr::Name(source), None, &mut self.origins);
            cells = originated(
                Expr::Call("@>>".into(), vec![callback, source]),
                Some(span.clone()),
                &mut self.origins,
            );
        }
        let construct = originated(
            Expr::Call("#*".into(), vec![dimensions, cells]),
            Some(span.clone()),
            &mut self.origins,
        );
        // Saturate a single continuation with all source operands. No later
        // source crosses a closure boundary: explicit execution/propagation
        // remains in the caller's action scope.
        let names = stages.iter().map(|(name, _)| name.clone()).collect();
        let types = stages
            .iter()
            .map(|(_, source)| Some(TypeAnnotation::sequence_of_hole(source.span.clone())))
            .collect();
        let continuation = originated(
            Expr::TypedLambda(names, types, Box::new(construct)),
            Some(span.clone()),
            &mut self.origins,
        );
        let body = if stages.len() == 1 {
            let (_, source) = stages.pop().expect("one generator");
            let source = source.into_expr(&mut self.origins);
            Expr::Call("@".into(), vec![continuation, source])
        } else {
            let sources = stages
                .into_iter()
                .map(|(_, source)| source.into_expr(&mut self.origins))
                .collect();
            let bundle = originated(Expr::Tuple(sources), None, &mut self.origins);
            Expr::Call("@@".into(), vec![continuation, bundle])
        };
        self.check_dense_expansion(body, span)
    }

    fn check_dense_expansion(&self, body: Expr, span: std::ops::Range<usize>) -> PResult<Expr> {
        let mut pending = vec![(&body, self.depth)];
        while let Some((expr, depth)) = pending.pop() {
            if depth >= super::MAX_EXPANSION {
                return Err(crate::Error::new(
                    span.start,
                    "expanded dense comprehension depth limit exceeded",
                )
                .with_excerpt(span.end));
            }
            expr.for_each_child(|child| pending.push((child, depth + 1)));
        }
        Ok(body)
    }

    fn reject_dense_selection(&self) -> PResult<()> {
        if matches!(self.peek(), "," | ";") {
            return self.err("dense comprehensions do not support filters or guards");
        }
        Ok(())
    }
}
