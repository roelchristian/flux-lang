//! Lower sequence comprehensions to checked, ordered collection operations.

use super::{originated, Binding, Expr, Origin, PResult, Parser, Stmt, TypeAnnotation};
use crate::{lexer::is_ident, Error};
use std::{collections::HashMap, ops::Range};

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

enum Qualifier {
    Generate(String, Piece),
    Bind(String, Piece),
    Select(Piece),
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

    fn ordinary_comprehension_piece(&mut self, effect: bool) -> PResult<Piece> {
        self.comprehension_piece(|p| {
            let expr = p.expr(effect)?;
            p.origins.pop(); // The piece owns its root's source envelope.
            Ok(expr)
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
        let separator = self
            .comprehension_separator("]")
            .expect("caller checked for a stage separator");
        let opening = self.toks[self.pos - 1].start;
        let projection_start = self.pos;
        let named = is_ident(self.at(separator + 1)) && self.at(separator + 2) == ":";
        let mut stages = Vec::new();
        let mut name = if named {
            self.pos = separator + 1;
            let first = self.ident()?;
            self.expect(":")?;
            let input = push_stage(&mut stages, opening, self.comprehension_piece(source)?);
            self.scopes
                .push(HashMap::from([(first.clone(), Binding::Value)]));
            let elements = self.named_comprehension_tail(false, projection_start, separator);
            self.scopes.pop();
            let (qualifiers, projection) = elements?;
            let span = opening..self.offset();
            let generated = self.named_comprehension(first, input, qualifiers, projection, span);
            push_stage(&mut stages, opening, generated)
        } else {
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
            push_stage(
                &mut stages,
                opening,
                self.comprehension_stage("@:", projection, name),
            )
        };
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

    fn named_comprehension(
        &mut self,
        first: String,
        input: String,
        qualifiers: Vec<Qualifier>,
        projection: Piece,
        span: Range<usize>,
    ) -> Piece {
        let mark = self.origins.len();
        let projection_span = projection.span.clone();
        let projected = projection.into_expr(&mut self.origins);
        let mut body = originated(
            Expr::Array(vec![projected]),
            Some(projection_span),
            &mut self.origins,
        );
        for qualifier in qualifiers.into_iter().rev() {
            body = match qualifier {
                Qualifier::Select(predicate) => {
                    let body_origins = self.origins.split_off(mark);
                    let span = predicate.span.clone();
                    let predicate = predicate.into_expr(&mut self.origins);
                    self.origins.extend(body_origins);
                    let empty = originated(Expr::Array(vec![]), None, &mut self.origins);
                    originated(
                        Expr::Cases(vec![(predicate, body)], Box::new(empty)),
                        Some(span),
                        &mut self.origins,
                    )
                }
                Qualifier::Bind(name, value) => {
                    let body_origins = self.origins.split_off(mark);
                    let span = value.span.clone();
                    let value = value.into_expr(&mut self.origins);
                    self.origins.extend(body_origins);
                    originated(
                        Expr::Block(
                            vec![generated_binding(name, value, span.clone())],
                            Some(Box::new(body)),
                        ),
                        Some(span),
                        &mut self.origins,
                    )
                }
                Qualifier::Generate(name, source) => {
                    let callback = originated(
                        Expr::Lambda(vec![name], Box::new(body)),
                        None,
                        &mut self.origins,
                    );
                    let span = source.span.clone();
                    let source = source.into_expr(&mut self.origins);
                    originated(
                        Expr::Call("@>>".into(), vec![callback, source]),
                        Some(span),
                        &mut self.origins,
                    )
                }
            };
        }
        let callback = originated(
            Expr::Lambda(vec![first], Box::new(body)),
            None,
            &mut self.origins,
        );
        let input = self.comprehension_name(input);
        Piece::detach(
            Expr::Call("@>>".into(), vec![callback, input]),
            span,
            mark,
            &mut self.origins,
        )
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
            let source = input.span.clone();
            let annotation = TypeAnnotation::sequence_of_hole(source.clone());
            let step = originated(
                Expr::TypedLambda(vec![name], vec![Some(annotation)], Box::new(body)),
                Some(source),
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

    fn named_comprehension_tail(
        &mut self,
        effect: bool,
        projection_start: usize,
        separator: usize,
    ) -> PResult<(Vec<Qualifier>, Piece)> {
        let mut qualifiers = Vec::new();
        while self.eat(",") {
            self.limit_comprehension_qualifiers(qualifiers.len() + 1)?;
            if is_ident(self.peek()) && matches!(self.at(self.pos + 1), ":" | ":=") {
                let position = self.offset();
                let name = self.ident()?;
                let generate = self.eat(":");
                if !generate {
                    self.expect(":=")?;
                }
                let value = self.ordinary_comprehension_piece(effect)?;
                let bindings = self.scopes.last_mut().expect("named comprehension scope");
                if bindings.insert(name.clone(), Binding::Value).is_some() {
                    return Err(Error::new(
                        position,
                        format!("duplicate comprehension binding `{name}`"),
                    ));
                }
                qualifiers.push(if generate {
                    Qualifier::Generate(name, value)
                } else {
                    Qualifier::Bind(name, value)
                });
            } else {
                qualifiers.push(Qualifier::Select(
                    self.ordinary_comprehension_piece(effect)?,
                ));
            }
        }
        let end = self.pos;
        self.pos = projection_start;
        let projection = self.ordinary_comprehension_piece(effect)?;
        if self.pos != separator {
            return self.err("expected `;` after comprehension projection");
        }
        self.pos = end;
        Ok((qualifiers, projection))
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

fn generated_binding(name: String, body: Expr, span: Range<usize>) -> Stmt {
    Stmt::Def {
        name,
        params: Vec::new(),
        param_types: Vec::new(),
        result_type: None,
        body,
        start: span.start,
    }
}
