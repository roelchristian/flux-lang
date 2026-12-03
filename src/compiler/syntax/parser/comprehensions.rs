//! Lower comprehensions to checked, ordered collection operations.

use super::{
    originated, Binding, Expr, MatchCase, MatchPattern, Origin, PResult, Parser, Stmt,
    SyntaxPolicy, TypeAnnotation,
};
use crate::{lexer::is_ident, Error};
use std::{collections::HashMap, ops::Range};

mod dense;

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
    Generate(Generator, Piece),
    Bind(String, Piece),
    Select(Piece),
}

enum Generator {
    Name(String),
    Pattern(MatchPattern),
}

impl Parser {
    pub(super) fn named_generator_source_at(&self, at: usize) -> Option<usize> {
        if is_ident(self.at(at)) && self.at(at + 1) == ":" {
            Some(at + 2)
        } else if self.destructure_at(at, ":") {
            self.end_of_group(at).map(|end| end + 2)
        } else {
            None
        }
    }

    fn named_generator_at(&self, at: usize) -> bool {
        self.named_generator_source_at(at).is_some()
    }

    fn generator(&mut self) -> PResult<(Generator, Vec<String>)> {
        let (generator, names) = if self.destructure_at(self.pos, ":") {
            let (pattern, end, binders) = self.binding_pattern(self.pos)?;
            self.pos = end;
            let names = binders.iter().map(|&at| self.at(at).to_owned()).collect();
            (Generator::Pattern(pattern), names)
        } else {
            let name = self.ident()?;
            (Generator::Name(name.clone()), vec![name])
        };
        self.expect(":")?;
        Ok((generator, names))
    }

    fn generator_scope(names: Vec<String>) -> HashMap<String, Binding> {
        names
            .into_iter()
            .map(|name| (name, Binding::Value))
            .collect()
    }

    // Match only when this element is reached by the existing generator
    // callback. The source and stage boundaries remain untouched.
    fn generator_callback(&mut self, generator: Generator, mut body: Expr, mark: usize) -> Expr {
        let name = match generator {
            Generator::Name(name) => name,
            Generator::Pattern(pattern) => {
                let span = pattern.span.clone();
                let name = format!("\0vinculum:generator:{}", span.start);
                let body_origins = self.origins.split_off(mark);
                let subject = originated(
                    Expr::Name(name.clone()),
                    Some(span.clone()),
                    &mut self.origins,
                );
                self.origins.extend(body_origins);
                let case = MatchCase {
                    pattern,
                    body,
                    start: span.start,
                };
                body = originated(
                    Expr::Match(Box::new(subject), vec![case]),
                    Some(span),
                    &mut self.origins,
                );
                name
            }
        };
        originated(
            Expr::Lambda(vec![name], Box::new(body)),
            None,
            &mut self.origins,
        )
    }

    pub(super) fn comprehension_separator(&self, closing: &str) -> Option<usize> {
        self.find(self.pos, &[";"], &[closing])
    }

    /// A contextual opener is reserved only when adjacent to a bracket
    /// containing a top-level stage separator. The same names remain ordinary
    /// bindings and type names everywhere else; lexical bindings shadow it.
    pub(super) fn attached_comprehension(&self, head: &crate::lexer::Token) -> bool {
        self.lookup(&head.text).is_none() && self.attached_comprehension_at(head, self.pos)
    }

    /// Lexical test shared with the arity scan, which applies its own scope.
    pub(super) fn attached_comprehension_at(
        &self,
        head: &crate::lexer::Token,
        open: usize,
    ) -> bool {
        self.surface_syntax() == SyntaxPolicy::Canonical
            && matches!(head.text.as_str(), "stream" | "context")
            && self
                .toks
                .get(open)
                .is_some_and(|next| next.text == "[" && head.end == next.start)
            && self.find(open + 1, &[";"], &["]"]).is_some()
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

    pub(super) fn collection_comprehension(
        &mut self,
        level: usize,
        opener: &str,
        source: impl FnOnce(&mut Self) -> PResult<Expr>,
    ) -> PResult<Expr> {
        let dictionary = opener == "#{";
        let table = opener == "#[";
        let lazy = opener == "stream[";
        let closing = if dictionary { "}" } else { "]" };
        let separator = self
            .comprehension_separator(closing)
            .expect("caller checked for a stage separator");
        let opening = self.toks[self.pos - 1].start;
        let projection_start = self.pos;
        let named = self.named_generator_at(separator + 1);
        let mut stages = Vec::new();
        let mut name = if named {
            self.pos = separator + 1;
            let (first, names) = self.generator()?;
            let input = self.comprehension_piece(source)?;
            let input = self.dictionary_generator_input(&first, input, lazy);
            let input = push_stage(&mut stages, opening, self.comprehension_input(input, table));
            self.scopes.push(Self::generator_scope(names));
            let elements = self.named_comprehension_tail(projection_start, separator, opener);
            self.scopes.pop();
            let (qualifiers, projection) = elements?;
            let span = opening..self.offset();
            let generated =
                self.named_comprehension(first, input, qualifiers, projection, span, lazy);
            let pairs = push_stage(&mut stages, opening, generated);
            if dictionary {
                let position = self.offset();
                let key = self.dictionary_part_callback(".1", position);
                let value = self.dictionary_part_callback(".2", position);
                let result = self.dictionary_stage(key, value, pairs);
                push_stage(&mut stages, opening, result)
            } else {
                pairs
            }
        } else {
            // Parse the projection in its own scope, but emit its
            // construction only after the input and all prefilters.
            let projection =
                self.callback_piece(level, if dictionary { &[":"] } else { &[";"] })?;
            let value = if dictionary {
                self.expect(":")?;
                Some(self.callback_piece(level, &[";"])?)
            } else {
                None
            };
            self.expect(";")?;
            let input = self.comprehension_piece(source)?;
            let mut name = push_stage(&mut stages, opening, self.comprehension_input(input, table));
            let mut count = 0;
            while self.eat(",") {
                count += 1;
                self.limit_comprehension_qualifiers(count)?;
                let callback = self.callback_piece(level, &[",", ";", closing])?;
                name = push_stage(
                    &mut stages,
                    opening,
                    self.comprehension_stage("?:", callback, name),
                );
            }
            let projected = if let Some(value) = value {
                self.dictionary_stage(projection, value, name)
            } else {
                self.comprehension_stage("@:", projection, name)
            };
            push_stage(&mut stages, opening, projected)
        };
        if self.peek() == ";" && dictionary {
            return self.err(
                "dictionary comprehensions do not support postselection; filter the source instead",
            );
        }
        if self.eat(";") {
            let mut count = 1;
            loop {
                self.limit_comprehension_qualifiers(count)?;
                let callback = self.callback_piece(level, &[",", closing])?;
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
        self.expect(closing)?;
        let span = opening..self.toks[self.pos - 1].end;
        let body = self.finish_comprehension(stages, span.clone(), lazy);
        let body = if table {
            self.origins.push(Origin::new(&body, Some(span.clone())));
            Expr::Call("#[".into(), vec![body])
        } else {
            body
        };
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
        first: Generator,
        input: String,
        qualifiers: Vec<Qualifier>,
        projection: Piece,
        span: Range<usize>,
        lazy: bool,
    ) -> Piece {
        let mark = self.origins.len();
        let projection_span = projection.span.clone();
        let projected = projection.into_expr(&mut self.origins);
        let mut body = self.comprehension_leaf(vec![projected], Some(projection_span), lazy);
        let bind = if lazy {
            crate::core::comprehensio::STREAM_FLATMAP
        } else {
            "@>>"
        };
        for qualifier in qualifiers.into_iter().rev() {
            body = match qualifier {
                Qualifier::Select(predicate) => {
                    let body_origins = self.origins.split_off(mark);
                    let span = predicate.span.clone();
                    let predicate = predicate.into_expr(&mut self.origins);
                    self.origins.extend(body_origins);
                    let empty = self.comprehension_leaf(Vec::new(), None, lazy);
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
                    let callback = self.generator_callback(name, body, mark);
                    let span = source.span.clone();
                    let source = source.into_expr(&mut self.origins);
                    originated(
                        Expr::Call(bind.into(), vec![callback, source]),
                        Some(span),
                        &mut self.origins,
                    )
                }
            };
        }
        let callback = self.generator_callback(first, body, mark);
        let input = self.comprehension_name(input);
        Piece::detach(
            Expr::Call(bind.into(), vec![callback, input]),
            span,
            mark,
            &mut self.origins,
        )
    }

    fn comprehension_leaf(
        &mut self,
        items: Vec<Expr>,
        span: Option<Range<usize>>,
        lazy: bool,
    ) -> Expr {
        let array = originated(Expr::Array(items), span.clone(), &mut self.origins);
        if lazy {
            originated(
                Expr::Call(crate::core::comprehensio::STREAM_LEAF.into(), vec![array]),
                span,
                &mut self.origins,
            )
        } else {
            array
        }
    }

    /// Application takes the whole stage as its operand before invoking the
    /// synthetic continuation. Callback capture construction therefore runs
    /// in stage order, while expected types still flow through every stage
    /// (unlike a series of independently inferred value declarations).
    fn finish_comprehension(
        &mut self,
        mut stages: Vec<(String, Piece)>,
        span: Range<usize>,
        lazy: bool,
    ) -> Expr {
        let mark = self.origins.len();
        let (_, final_stage) = stages.pop().expect("comprehension has a projection");
        let mut body = final_stage.into_expr(&mut self.origins);
        for (name, input) in stages.into_iter().rev() {
            let source = input.span.clone();
            let annotation = if lazy {
                TypeAnnotation::stream_of_hole(source.clone())
            } else {
                TypeAnnotation::sequence_of_hole(source.clone())
            };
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
        projection_start: usize,
        separator: usize,
        opener: &str,
    ) -> PResult<(Vec<Qualifier>, Piece)> {
        let mut qualifiers = Vec::new();
        while self.eat(",") {
            self.limit_comprehension_qualifiers(qualifiers.len() + 1)?;
            if self.named_generator_at(self.pos) {
                let position = self.offset();
                let (generator, names) = self.generator()?;
                let value = self.ordinary_comprehension_piece(false)?;
                self.add_comprehension_bindings(names, position)?;
                let value = self.dictionary_generator_input(
                    &generator,
                    value,
                    matches!(opener, "stream[" | "context["),
                );
                qualifiers.push(Qualifier::Generate(
                    generator,
                    self.comprehension_input(value, opener == "#["),
                ));
            } else if is_ident(self.peek()) && self.at(self.pos + 1) == ":=" {
                let position = self.offset();
                let name = self.ident()?;
                self.expect(":=")?;
                let value = self.ordinary_comprehension_piece(false)?;
                self.add_comprehension_bindings(vec![name.clone()], position)?;
                qualifiers.push(Qualifier::Bind(name, value));
            } else {
                if opener == "context[" {
                    return self.err(
                        "contextual comprehensions do not admit guards; express rejection in the chosen context",
                    );
                }
                qualifiers.push(Qualifier::Select(self.ordinary_comprehension_piece(false)?));
            }
        }
        let end = self.pos;
        self.pos = projection_start;
        let projection = if opener == "#{" {
            let key = self.ordinary_comprehension_piece(false)?;
            self.expect(":")?;
            let value = self.ordinary_comprehension_piece(false)?;
            self.dictionary_projection(key, value)
        } else {
            self.ordinary_comprehension_piece(false)?
        };
        if self.pos != separator {
            return self.err("expected `;` after comprehension projection");
        }
        self.pos = end;
        Ok((qualifiers, projection))
    }

    fn add_comprehension_bindings(&mut self, names: Vec<String>, position: usize) -> PResult<()> {
        let bindings = self.scopes.last_mut().expect("named comprehension scope");
        for name in names {
            if bindings.insert(name.clone(), Binding::Value).is_some() {
                return Err(Error::new(
                    position,
                    format!("duplicate comprehension binding `{name}`"),
                ));
            }
        }
        Ok(())
    }

    fn dictionary_projection(&mut self, key: Piece, value: Piece) -> Piece {
        let mark = self.origins.len();
        let span = key.span.start..value.span.end;
        let parts = [key, value]
            .into_iter()
            .map(|part| {
                let expression = part.into_expr(&mut self.origins);
                self.dictionary_thunk(expression)
            })
            .collect();
        Piece::detach(Expr::Tuple(parts), span, mark, &mut self.origins)
    }

    fn dictionary_part_callback(&mut self, selector: &str, at: usize) -> Piece {
        // Named qualifiers have already produced delayed key/value pairs.
        // Apply exactly the selected thunk in the checked dictionary kernel.
        let mark = self.origins.len();
        let source = "\0comprehension:dictionary-item";
        let pair = self.comprehension_name(source.into());
        let thunk = originated(
            Expr::Call(selector.into(), vec![pair]),
            None,
            &mut self.origins,
        );
        let unit = originated(Expr::Unit, None, &mut self.origins);
        let body = originated(
            Expr::Call("@".into(), vec![thunk, unit]),
            None,
            &mut self.origins,
        );
        Piece::detach(
            Expr::Lambda(vec![source.into()], Box::new(body)),
            at..at,
            mark,
            &mut self.origins,
        )
    }

    fn dictionary_stage(&mut self, key: Piece, value: Piece, input: String) -> Piece {
        let mark = self.origins.len();
        let span = key.span.start..value.span.end;
        let key = key.into_expr(&mut self.origins);
        let value = value.into_expr(&mut self.origins);
        let input = self.comprehension_name(input);
        Piece::detach(
            Expr::Call(
                crate::core::comprehensio::DICTIONARY.into(),
                vec![key, value, input],
            ),
            span,
            mark,
            &mut self.origins,
        )
    }

    fn dictionary_thunk(&mut self, value: Expr) -> Expr {
        originated(
            Expr::TypedLambda(
                vec!["\0comprehension:dictionary-unit".into()],
                vec![Some(TypeAnnotation::unit())],
                Box::new(value),
            ),
            None,
            &mut self.origins,
        )
    }

    pub(super) fn dictionary_comprehension_here(&self) -> bool {
        // Older dictionary entries used semicolons, which are ambiguous with
        // named generators after a key:value projection. Preserve them here.
        self.surface_syntax() == super::SyntaxPolicy::Canonical
            && self.comprehension_separator("}").is_some()
    }

    fn dictionary_generator_input(
        &mut self,
        generator: &Generator,
        input: Piece,
        deferred: bool,
    ) -> Piece {
        if !self.uses_current_morphology()
            || deferred
            || !matches!(generator, Generator::Pattern(super::MatchPattern {
            kind: super::MatchPatternKind::Tuple(items), ..
        }) if items.len() == 2)
        {
            return input;
        }
        let mark = self.origins.len();
        let span = input.span.clone();
        let value = input.into_expr(&mut self.origins);
        Piece::detach(
            Expr::Call(crate::core::comprehensio::ENTRIES.into(), vec![value]),
            span,
            mark,
            &mut self.origins,
        )
    }

    fn comprehension_input(&mut self, input: Piece, table: bool) -> Piece {
        if !table {
            return input;
        }
        let mark = self.origins.len();
        let span = input.span.clone();
        let input = input.into_expr(&mut self.origins);
        Piece::detach(
            Expr::Call(crate::core::comprehensio::ROWS.into(), vec![input]),
            span,
            mark,
            &mut self.origins,
        )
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

    /// Expand an explicitly contextual comprehension into checked bind and
    /// introduction. No operator or rejection behavior is inferred by syntax.
    pub(super) fn contextual_comprehension(
        &mut self,
        opening: usize,
        source: impl FnOnce(&mut Self) -> PResult<Expr>,
    ) -> PResult<Expr> {
        let Some(separator) = self.comprehension_separator("]") else {
            return self.err("expected `;` and a named generator in contextual comprehension");
        };
        let projection_start = self.pos;
        self.pos = separator + 1;
        if !self.named_generator_at(self.pos) {
            return self.err("contextual comprehension requires a named generator `NAME : SOURCE`");
        }
        let (first, names) = self.generator()?;
        let input = self.comprehension_piece(source)?;
        self.scopes.push(Self::generator_scope(names));
        let tail = self.named_comprehension_tail(projection_start, separator, "context[");
        self.scopes.pop();
        let (qualifiers, projection) = tail?;
        if self.peek() == ";" {
            return self.err("contextual comprehensions do not admit postselection");
        }
        self.expect("]")?;
        let end = self.toks[self.pos - 1].end;
        let mark = self.origins.len();
        let projection_span = projection.span.clone();
        let payload = projection.into_expr(&mut self.origins);
        let mut body = originated(
            Expr::Call("@1".into(), vec![payload]),
            Some(projection_span),
            &mut self.origins,
        );
        for qualifier in qualifiers.into_iter().rev() {
            body = match qualifier {
                Qualifier::Generate(name, input) => {
                    self.contextual_generator(name, input, body, mark)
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
                Qualifier::Select(_) => unreachable!("contextual parsing rejects guards"),
            };
        }
        body = self.contextual_generator(first, input, body, mark);
        self.origins.pop(); // The ordinary or tacit parser owns the root.
        let mut pending = vec![(&body, self.depth)];
        while let Some((expr, depth)) = pending.pop() {
            if depth >= MAX_EXPANSION {
                return Err(
                    Error::new(opening, "expanded comprehension depth limit exceeded")
                        .with_excerpt(end),
                );
            }
            expr.for_each_child(|child| pending.push((child, depth + 1)));
        }
        Ok(body)
    }

    fn contextual_generator(
        &mut self,
        name: Generator,
        source: Piece,
        body: Expr,
        mark: usize,
    ) -> Expr {
        let callback = self.generator_callback(name, body, mark);
        let span = source.span.clone();
        let source = source.into_expr(&mut self.origins);
        originated(
            Expr::Call("@>>".into(), vec![callback, source]),
            Some(span),
            &mut self.origins,
        )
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
