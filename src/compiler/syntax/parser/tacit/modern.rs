//! Tacit prefix applications are delimited syntactically, not inferred from types.
use super::{
    branch, capture_definitions, checked_number, function, input_name, Capture, Context, Kind,
    Tacit, CAPTURE_PREFIX, MAX_BRANCHES, MAX_DEPTH,
};
use crate::{
    builtins,
    core::applicatio::ApplicationForm,
    lexer::{compact_tacit_prefix, Delimiter, Token},
    Error,
};

use super::super::{
    combinators, expressions::scalar_literal, keys::KeyQualifier, originated, structural, Binding,
    Expr, FormattingApplication, PResult, Parser, SyntaxPolicy, DIRECT_ARITY_LIMIT,
};

use std::cell::Cell;

#[derive(Clone, Copy)]
enum Position {
    Root,
    Branch,
    Callback,
}

#[derive(Clone, Copy, Default)]
struct Projections {
    holes: usize,
    indexed_or_identity: bool,
}

#[derive(Clone, Copy)]
struct Modern<'a> {
    cx: Context,
    projections: &'a Cell<Projections>,
    // Old anonymous callback projections retain their lexical interpretation.
    anonymous_compat: bool,
}

impl Modern<'_> {
    fn with_arity(self, arity: usize, projections: &Cell<Projections>) -> Modern<'_> {
        Modern {
            cx: Context { arity, ..self.cx },
            projections,
            anonymous_compat: self.anonymous_compat,
        }
    }
}

struct PrefixCall<'a> {
    operator: &'a Token,
    name: String,
    arity: usize,
}

const MAX_LOWERED_DEPTH: usize = 128;

fn expansion_error(span: &std::ops::Range<usize>) -> Error {
    Error::new(span.start, "expanded tacit expression depth limit exceeded").with_excerpt(span.end)
}

fn validate_nested_expression(
    root: &Expr,
    depth: usize,
    span: &std::ops::Range<usize>,
) -> PResult<()> {
    let mut pending = vec![(root, depth)];
    while let Some((expr, depth)) = pending.pop() {
        if depth >= MAX_LOWERED_DEPTH {
            return Err(expansion_error(span));
        }
        expr.for_each_child(|child| pending.push((child, depth + 1)));
    }
    Ok(())
}

fn validate_expansion(root: &Tacit, surrounding_depth: usize) -> PResult<()> {
    let mut pending = vec![(root, surrounding_depth)];
    while let Some((term, depth)) = pending.pop() {
        if depth >= MAX_LOWERED_DEPTH {
            return Err(expansion_error(&term.span));
        }
        let depth = depth + 1;
        match &term.kind {
            Kind::Chain(stages) => {
                // Each successive function is within one more application
                // of the right-associated chain.
                pending.extend(
                    stages
                        .iter()
                        .enumerate()
                        .map(|(i, stage)| (stage, depth + i)),
                );
            }
            Kind::Dense(_, args) => {
                pending.extend(args.iter().map(|term| (term, depth + 1)));
            }
            Kind::Direct(name, args) if structural::path(name) => {
                pending.extend(
                    args.iter()
                        .map(|term| (term, depth + structural::segments(name) - 1)),
                );
            }
            Kind::Reference(name) if structural::path(name) => {
                if depth + structural::segments(name) + 1 >= MAX_LOWERED_DEPTH {
                    return Err(expansion_error(&term.span));
                }
            }
            Kind::Direct(_, args) | Kind::Pair(args) | Kind::Sequence(args) => {
                pending.extend(args.iter().map(|term| (term, depth)));
            }
            Kind::EditBundle(_, edits) => {
                let depth = depth + edits.len() / 2 + 3;
                pending.extend(edits.iter().map(|term| (term, depth)));
            }
            Kind::Record(fields) => pending.extend(fields.iter().map(|(_, term)| (term, depth))),
            Kind::Fork(f, args) => {
                pending.push((f, depth));
                pending.extend(args.iter().map(|term| (term, depth + 1)));
            }
            Kind::Nested(expr, _) | Kind::Embedded(expr, _) => {
                validate_nested_expression(expr, depth, &term.span)?;
            }
            Kind::Permuted(_, term) => pending.push((term, depth + 6)),
            Kind::FunctionArg(term, _) | Kind::JoinProjection(term, ..) => {
                pending.push((term, depth))
            }
            Kind::Modifier(_, count, callback) => {
                pending.extend(
                    count
                        .iter()
                        .chain(std::iter::once(callback))
                        .map(|t| (t.as_ref(), depth + 4)),
                );
            }
            Kind::Conditional(c, yes, no) | Kind::SameKeyJoin(_, c, yes, no) => pending.extend([
                (c.as_ref(), depth),
                (yes.as_ref(), depth),
                (no.as_ref(), depth),
            ]),
            Kind::Compose(f, g)
            | Kind::BindCompose(f, g)
            | Kind::Product(f, g)
            | Kind::Hook(f, g) => pending.extend([(f.as_ref(), depth), (g.as_ref(), depth)]),
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn boundary(token: &str) -> bool {
    matches!(
        token,
        "" | ")" | "]" | "}" | ";" | "," | ":" | crate::layout::ITEM_BOUNDARY
    )
}

pub(super) fn modifier(spelling: &str) -> Option<(combinators::Combinator, usize)> {
    let (op, _) = builtins::combinator(spelling)?;
    Some((op, op.modifier_callback_arity()?))
}

impl Parser {
    pub(in super::super) fn tacit_operation(
        &self,
        head: &str,
    ) -> Option<&'static builtins::Builtin> {
        let native = head
            .split_once('.')
            .is_some_and(|(alias, _)| self.aliases.contains_key(alias))
            || !self
                .scopes
                .iter()
                .rev()
                .any(|scope| scope.contains_key(head));
        native
            .then(|| builtins::lookup(&self.canonical(head)))
            .flatten()
    }

    /// The declaration parser already consumed a virtual opening delimiter.
    pub(in super::super) fn modern_tacit_body(
        &mut self,
        arity: usize,
        level: usize,
    ) -> PResult<Expr> {
        let projections = Cell::default();
        let cx = Modern {
            projections: &projections,
            cx: Context {
                arity,
                extended: true,
            },
            anonymous_compat: false,
        };
        let mut captures = Vec::new();
        let tacit = self.modern_root(level, cx, arity, "}", &mut captures)?;
        let span = tacit.span.clone();
        let root = self.finish_tacit_closure(tacit, cx.cx, captures);
        Ok(originated(root, Some(span), &mut self.origins))
    }

    pub(in super::super) fn standalone_tacit_operand(&mut self) -> PResult<Expr> {
        let cx = Context::LEGACY;
        let projections = Cell::default();
        let mut captures = Vec::new();
        let term = self.modern_term(
            0,
            Modern {
                projections: &projections,
                cx,
                anonymous_compat: false,
            },
            Position::Callback,
            &mut captures,
        )?;
        self.validate_tacit_closure(&term, 0, &captures)?;
        if captures.is_empty() {
            Ok(function(term, cx, &mut self.origins, false))
        } else {
            Ok(self.finish_tacit_closure(term, cx, captures))
        }
    }

    /// Layout-delimited anonymous forms use the same modern body as the
    /// compact form. Historical mode keeps its legacy callback contexts.
    pub(in super::super) fn modern_anonymous_tacit(&mut self, level: usize) -> PResult<Expr> {
        let implicit = self.at(self.pos + 1) != ":";
        let cx = if implicit {
            self.implicit_anonymous_context()?
        } else {
            self.anonymous_tacit_context()?
        };
        self.anonymous_tacit(level, cx, "}", implicit)
    }

    /// An authored parenthesis delimitates the same anonymous tacit body
    /// as layout. Its opener may be preceded by an explicit arity.
    pub(in super::super) fn compact_anonymous_tacit(
        &mut self,
        prefix_width: usize,
        level: usize,
    ) -> PResult<Expr> {
        let explicit = (prefix_width == 3)
            .then(|| self.anonymous_tacit_context())
            .transpose()?;
        self.expect("(")?;
        let cx = match explicit {
            Some(cx) => cx,
            None => self.implicit_anonymous_context()?,
        };
        self.anonymous_tacit(level, cx, ")", prefix_width != 3)
    }

    pub(in super::super) fn implicit_callback_section(&mut self) -> PResult<Expr> {
        self.callback_section(false)
    }

    pub(in super::super) fn unary_callback_section(&mut self) -> PResult<Expr> {
        self.callback_section(true)
    }

    fn callback_section(&mut self, unary: bool) -> PResult<Expr> {
        let start = self.offset();
        let arity = self.infer_callback_section_arity()?;
        if unary && arity != 1 {
            return Err(Error::new(
                start,
                "a contraction mapper section must be unary",
            ));
        }
        let cx = Context {
            arity,
            extended: arity > 1,
        };
        let projections = Cell::default();
        let mut captures = Vec::new();
        self.expect("(")?;
        let kind = self.modern_parenthesized(
            0,
            Modern {
                projections: &projections,
                cx,
                anonymous_compat: false,
            },
            &mut captures,
        )?;
        let tacit = Tacit {
            kind,
            span: start..self.toks[self.pos - 1].end,
        };
        self.validate_tacit_closure(&tacit, 0, &captures)?;
        if captures.is_empty() {
            Ok(function(tacit, cx, &mut self.origins, false))
        } else {
            Ok(self.finish_tacit_closure(tacit, cx, captures))
        }
    }

    fn implicit_anonymous_context(&self) -> PResult<Context> {
        let arity = self.infer_anonymous_arity()?;
        Ok(Context {
            arity,
            extended: arity > 1,
        })
    }

    fn anonymous_tacit_context(&mut self) -> PResult<Context> {
        let token = self.next()?;
        self.expect(":")?;
        let arity = checked_number(&token)
            .filter(|n| (1..=DIRECT_ARITY_LIMIT).contains(n))
            .ok_or_else(|| {
                Error::new(
                    token.start,
                    format!(
                        "tacit arity must be an unsuffixed integer from 1 to {DIRECT_ARITY_LIMIT}"
                    ),
                )
                .with_excerpt(token.end)
            })?;
        Ok(Context {
            arity,
            extended: true,
        })
    }

    fn anonymous_tacit(
        &mut self,
        level: usize,
        cx: Context,
        closing: &str,
        implicit: bool,
    ) -> PResult<Expr> {
        let mut captures = Vec::new();
        let projections = Cell::default();
        let tacit = self.modern_root(
            level,
            Modern {
                projections: &projections,
                cx,
                anonymous_compat: self.surface_syntax() == SyntaxPolicy::Historical,
            },
            0,
            closing,
            &mut captures,
        )?;
        // Implicit forms construct a function-valued root directly,
        // even in canonical syntax: wrapping a nested function or modifier in
        // an invocation-time closure would delay its own eager captures.
        // The canonical callback parsing rules above are independent of this.
        if captures.is_empty() && implicit {
            Ok(function(tacit, cx, &mut self.origins, false))
        } else {
            Ok(self.finish_tacit_closure(tacit, cx, captures))
        }
    }

    /// Parse authored summaries with the structural product grammar's unary
    /// group input, then build one flat, curried `df.agg` callback.
    pub(in super::super) fn grouped_record_callback(
        &mut self,
        qualifier: &KeyQualifier,
        open: usize,
        level: usize,
    ) -> PResult<Expr> {
        let opening = self.toks[open].start;
        self.pos = open + 1;
        let group = Context::LEGACY;
        let projections = Cell::default();
        let cx = Modern {
            cx: group,
            projections: &projections,
            anonymous_compat: false,
        };
        let mut captures = Vec::new();
        let key_name = format!("\0grouped-record:key:{opening}");
        let mut names = std::collections::HashSet::new();
        let mut keys = Vec::with_capacity(qualifier.fields().len());
        for (index, (path, span)) in qualifier.fields().iter().enumerate() {
            let label = path.rsplit('.').next().expect("checked selector");
            if !crate::lexer::is_ident(label) {
                return Err(
                    Error::new(span.start, "grouped key needs a final named field")
                        .with_excerpt(span.end),
                );
            }
            if !names.insert(label.to_owned()) {
                return Err(Error::new(
                    span.start,
                    format!("duplicate grouped key label `{label}`"),
                )
                .with_excerpt(span.end));
            }
            keys.push((label.to_owned(), index, span.clone()));
        }
        let mut summaries = Vec::new();
        while !self.eat("}") {
            if keys.len() + summaries.len() >= MAX_BRANCHES {
                return self.err("grouped record field limit exceeded");
            }
            let label = self.next()?;
            if !crate::lexer::is_ident(&label.text) {
                return Err(Error::new(label.start, "expected a named summary field")
                    .with_excerpt(label.end));
            }
            if !names.insert(label.text.clone()) {
                return Err(Error::new(
                    label.start,
                    format!(
                        "grouped record field `{}` conflicts with an existing key or summary",
                        label.text
                    ),
                )
                .with_excerpt(label.end));
            }
            self.expect(":=")?;
            let prior_captures = captures.len();
            let summary = self.modern_product_member(level + 1, cx, &mut captures)?;
            self.validate_tacit_closure(&summary, 1, &captures[prior_captures..])?;
            summaries.push((label.text, summary));
            self.data_separator()?;
        }
        if summaries.is_empty() {
            return Err(Error::new(
                opening,
                "grouped record requires at least one summary",
            ));
        }
        let span = opening..self.toks[self.pos - 1].end;
        let defs = capture_definitions(captures, &mut self.origins);
        let single = keys.len() == 1;
        let mut fields = Vec::with_capacity(keys.len() + summaries.len());
        for (label, index, span) in keys {
            let name = Expr::Name(key_name.clone());
            let value = if single {
                originated(name, Some(span), &mut self.origins)
            } else {
                let key = originated(name, None, &mut self.origins);
                originated(
                    Expr::Call(format!(".{}", index + 1), vec![key]),
                    Some(span),
                    &mut self.origins,
                )
            };
            fields.push((label, value));
        }
        for (label, summary) in summaries {
            fields.push((label, branch(summary, group, &mut self.origins)));
        }
        let body = originated(Expr::Record(fields), Some(span.clone()), &mut self.origins);
        let lambda = Expr::Lambda(vec![key_name, input_name(0)], Box::new(body));
        let result = if defs.is_empty() {
            lambda
        } else {
            let lambda = originated(lambda, Some(span.clone()), &mut self.origins);
            Expr::Block(defs, Some(Box::new(lambda)))
        };
        Ok(originated(result, Some(span), &mut self.origins))
    }

    /// Each stage has its own fixed unary input: Numeric arity evidence or
    /// holes inside it never contribute to an enclosing tacit function.
    pub(in super::super) fn comprehension_callback(
        &mut self,
        level: usize,
        ends: &[&str],
    ) -> PResult<Expr> {
        self.unary_stage_callback(
            level,
            ends,
            "expected a comprehension qualifier or stage separator",
        )
    }

    pub(in super::super) fn unary_stage_callback(
        &mut self,
        level: usize,
        ends: &[&str],
        expected_end: &'static str,
    ) -> PResult<Expr> {
        let cx = Context::LEGACY;
        let projections = Cell::default();
        let mut captures = Vec::new();
        let tacit = self.modern_term(
            level,
            Modern {
                projections: &projections,
                cx,
                anonymous_compat: false,
            },
            Position::Root,
            &mut captures,
        )?;
        if !ends.contains(&self.peek()) {
            return self.err(expected_end);
        }
        self.validate_tacit_closure(&tacit, 0, &captures)?;
        if captures.is_empty() {
            Ok(function(tacit, cx, &mut self.origins, false))
        } else {
            Ok(self.finish_tacit_closure(tacit, cx, captures))
        }
    }

    fn modern_root(
        &mut self,
        level: usize,
        cx: Modern,
        direct_arity: usize,
        closing: &str,
        captures: &mut Vec<Capture>,
    ) -> PResult<Tacit> {
        let tacit = self.modern_term(level, cx, Position::Root, captures)?;
        if closing == "}" {
            self.eat_item_boundary();
        }
        if self.peek() != closing {
            if closing == ")" && (self.peek().is_empty() || matches!(self.peek(), "}" | "]")) {
                self.expect(closing)?;
            }
            return self.err("unexpected additional tacit operand; group a nested application or indent its operands");
        }
        self.expect(closing)?;
        self.validate_tacit_closure(&tacit, direct_arity, captures)?;
        Ok(tacit)
    }

    fn validate_tacit_closure(
        &self,
        tacit: &Tacit,
        direct_arity: usize,
        captures: &[Capture],
    ) -> PResult<()> {
        // A locally safe tape can still overflow the compiler when it is
        // embedded in ordinary applications or a high-arity declaration.
        // Each generated direct-application wrapper adds one AST ancestor;
        // the closure and (when present) its capture block add one each.
        let enclosing = self.depth + direct_arity;
        let has_captures = !captures.is_empty();
        validate_expansion(tacit, enclosing + 1 + usize::from(has_captures))?;
        for capture in captures {
            validate_nested_expression(
                &capture.body,
                enclosing + 1,
                &(capture.start..tacit.span.end),
            )?;
        }
        Ok(())
    }

    fn modern_term(
        &mut self,
        level: usize,
        cx: Modern,
        position: Position,
        captures: &mut Vec<Capture>,
    ) -> PResult<Tacit> {
        if level >= MAX_DEPTH || self.depth + level >= 256 {
            return self.err("tacit expression depth limit exceeded");
        }
        let level = level + 1;
        if boundary(self.peek()) {
            return self.err("expected tacit operand");
        }
        let token = self.next()?;
        let start = token.start;
        let adjacent = self.offset() == token.end;
        use super::super::operator_form::{OperatorForm, OperatorPosition};
        if let Some(at) = self.legacy_key_boundary_at(self.pos - 1) {
            if let Some(trace) = &mut self.migration_trace {
                trace.key_separations.push(at);
            }
        }
        let operator = self.resolved_operator_form(self.pos - 1, OperatorPosition::Tacit)?;
        let layout = operator
            .as_ref()
            .map(OperatorForm::layout)
            .unwrap_or_default();
        let kind = if let Some(OperatorForm::Product(form)) = operator {
            if matches!(position, Position::Callback) {
                let mark = self.origins.len();
                let reference = form.reference(&mut self.origins);
                Kind::Nested(reference, self.origins.split_off(mark))
            } else {
                let explicit = matches!(position, Position::Root) && !boundary(self.peek());
                let mut args = Vec::with_capacity(form.width);
                if explicit {
                    for _ in 0..form.width {
                        args.push(self.modern_term(level, cx, Position::Branch, captures)?);
                    }
                    self.record_operator_application(
                        form.span.clone(),
                        args.iter().map(|arg| arg.span.clone()),
                        true,
                    );
                } else {
                    if cx.cx.arity != form.width {
                        return Err(
                            Error::new(start, "a bare product needs matching tacit arity")
                                .with_excerpt(form.span.end),
                        );
                    }
                    args.extend((0..form.width).map(|i| Tacit {
                        kind: Kind::Input(i),
                        span: form.span.clone(),
                    }));
                }
                Kind::Direct(
                    form.operation.into(),
                    vec![Tacit {
                        kind: Kind::Pair(args),
                        span: form.span,
                    }],
                )
            }
        } else if let Some(OperatorForm::Contraction(form)) = operator {
            let mark = self.origins.len();
            let mapper = self.contraction_mapper(&form)?;
            let mapper = (mapper, self.origins.split_off(mark));
            let reference = self.contraction_reference(&form, mapper);
            let f = Tacit {
                kind: Kind::Nested(reference, self.origins.split_off(mark)),
                span: form.span.clone(),
            };
            if matches!(position, Position::Callback) {
                f.kind
            } else {
                let explicit = matches!(position, Position::Root) && !boundary(self.peek());
                let mut args = Vec::with_capacity(layout.authored().len());
                if explicit {
                    for _ in layout.authored() {
                        args.push(self.modern_term(level, cx, Position::Branch, captures)?);
                    }
                    self.record_operator_application(
                        form.span.clone(),
                        args.iter().map(|arg| arg.span.clone()),
                        true,
                    );
                } else {
                    if cx.cx.arity != layout.authored().len() {
                        return Err(Error::new(
                            start,
                            "a bare contraction needs matching tacit arity",
                        )
                        .with_excerpt(form.span.end));
                    }
                    args.extend(layout.authored().map(|index| Tacit {
                        kind: Kind::Input(index),
                        span: form.span.clone(),
                    }));
                }
                Kind::Fork(Box::new(f), args)
            }
        } else if let Some(OperatorForm::Derivative(derived)) = operator {
            self.pos = derived.end;
            let mark = self.origins.len();
            let name = self.canonical(&token.text);
            let name_span = token.start..token.end;
            if matches!(position, Position::Callback) {
                let reference = derived.reference(name, name_span, &mut self.origins);
                Kind::Nested(reference, self.origins.split_off(mark))
            } else {
                let width = layout.authored().len();
                let mut args = Vec::with_capacity(width + 1 + usize::from(derived.axis.is_some()));
                if let Some(axis) = &derived.axis {
                    let axis = axis.expression(&mut self.origins);
                    args.push(Tacit {
                        kind: Kind::Embedded(axis, self.origins.split_off(mark)),
                        span: derived.span.clone(),
                    });
                }
                let callback = super::super::derivations::Derivative::callback(
                    name,
                    name_span.clone(),
                    &mut self.origins,
                );
                args.push(Tacit {
                    kind: Kind::Embedded(callback, self.origins.split_off(mark)),
                    span: name_span,
                });
                let operands = args.len();
                let explicit = matches!(position, Position::Root) && !boundary(self.peek());
                if explicit {
                    for _ in 0..width {
                        args.push(self.modern_term(level, cx, Position::Branch, captures)?);
                    }
                    self.record_operator_application(
                        derived.span.clone(),
                        args[operands..].iter().map(|arg| arg.span.clone()),
                        true,
                    );
                } else {
                    if cx.cx.arity != width {
                        return Err(Error::new(start, derived.implicit_arity_message())
                            .with_excerpt(derived.span.end));
                    }
                    args.extend((0..width).map(|index| Tacit {
                        kind: Kind::Input(index),
                        span: derived.span.clone(),
                    }));
                }
                let op = derived.operation();
                if op == crate::core::applicatio::RANK_MAP {
                    let sources = args.split_off(2);
                    let span =
                        sources.first().unwrap().span.start..sources.last().unwrap().span.end;
                    args.push(Tacit {
                        kind: Kind::Pair(sources),
                        span,
                    });
                }
                Kind::Direct(op, args)
            }
        } else if let Some(scalar) = scalar_literal(&token) {
            Kind::Constant(scalar?)
        } else if let Some(OperatorForm::Key(qualifier, end)) = operator {
            self.pos = end;
            let projection = self.parse_join_projection(&qualifier, level)?;
            let implicit = || Tacit {
                kind: Kind::Input(0),
                span: token.start..token.end,
            };
            let mut key_for = |selector: &super::super::keys::KeyQualifier| {
                let mark = self.origins.len();
                let expression = selector.expression(&mut self.origins);
                Tacit {
                    kind: Kind::Nested(expression, self.origins.split_off(mark)),
                    span: selector.span.clone(),
                }
            };
            if let Some(open) = qualifier.summary_open {
                let key = key_for(&qualifier);
                let key_span = key.span.clone();
                let mark = self.origins.len();
                let summary = self.grouped_record_callback(&qualifier, open, level)?;
                self.origins.pop(); // The embedded root owns its outer origin.
                let summary = Tacit {
                    kind: Kind::Embedded(summary, self.origins.split_off(mark)),
                    span: self.toks[open].start..self.toks[self.pos - 1].end,
                };
                let source = if cx.cx.arity == 1 && boundary(self.peek()) {
                    implicit()
                } else {
                    self.modern_term(level, cx, Position::Branch, captures)?
                };
                Kind::Direct(
                    qualifier.builtin().into(),
                    vec![
                        Tacit {
                            kind: Kind::FunctionArg(Box::new(key), 1),
                            span: key_span,
                        },
                        summary,
                        source,
                    ],
                )
            } else if qualifier.sort() {
                let candidates = qualifier
                    .selector_keys()
                    .rev()
                    .map(|item| key_for(&item))
                    .collect::<Vec<_>>();
                let mut source = if cx.cx.arity == 1 && boundary(self.peek()) {
                    implicit()
                } else {
                    self.modern_term(level, cx, Position::Branch, captures)?
                };
                for key in candidates {
                    let key_span = key.span.clone();
                    let span = token.start..source.span.end;
                    source = Tacit {
                        kind: Kind::Direct(
                            qualifier.builtin().into(),
                            vec![
                                Tacit {
                                    kind: Kind::FunctionArg(Box::new(key), 1),
                                    span: key_span,
                                },
                                source,
                            ],
                        ),
                        span,
                    };
                }
                source.kind
            } else if qualifier.join() {
                let key = key_for(&qualifier);
                let as_table = |mut term: Tacit| {
                    if let Kind::Value(name) = term.kind {
                        term.kind = Kind::Constant(Expr::Name(name));
                    }
                    term
                };
                let first = as_table(self.modern_term(level, cx, Position::Branch, captures)?);
                let (left, right) = if boundary(self.peek()) && cx.cx.arity == 1 {
                    (implicit(), first)
                } else {
                    (
                        first,
                        as_table(self.modern_term(level, cx, Position::Branch, captures)?),
                    )
                };
                let join = Kind::SameKeyJoin(
                    format!("{}:", qualifier.builtin()),
                    Box::new(key),
                    Box::new(left),
                    Box::new(right),
                );
                if let Some((callback, origins, span)) = projection {
                    Kind::JoinProjection(
                        Box::new(Tacit {
                            kind: join,
                            span: start..self.toks[self.pos - 1].end,
                        }),
                        callback,
                        origins,
                        span,
                    )
                } else {
                    join
                }
            } else {
                let key = key_for(&qualifier);
                let source = if cx.cx.arity == 1 && boundary(self.peek()) {
                    implicit()
                } else {
                    self.modern_term(level, cx, Position::Branch, captures)?
                };
                let key_span = key.span.clone();
                Kind::Direct(
                    qualifier.builtin().into(),
                    vec![
                        Tacit {
                            kind: Kind::FunctionArg(Box::new(key), 1),
                            span: key_span,
                        },
                        source,
                    ],
                )
            }
        } else if let Some(OperatorForm::Axis(qualifier, end)) = operator {
            self.pos = end;
            let mark = self.origins.len();
            let axis = qualifier.expression(&mut self.origins);
            let detached = self.origins.split_off(mark);
            let mut args = vec![Tacit {
                kind: Kind::Embedded(axis, detached),
                span: token.start..self.toks[self.pos - 1].end,
            }];
            for i in layout.authored() {
                let arg = if boundary(self.peek()) {
                    if cx.cx.arity != 1 || !layout.implicit_unary_source(i) {
                        return self.err("missing operand after axis/rank qualifier");
                    }
                    Tacit {
                        kind: Kind::Input(0),
                        span: token.start..token.end,
                    }
                } else if let Some(count) = layout.callback(i) {
                    let callback = self.modern_callback(level, cx, count, captures)?;
                    let span = callback.span.clone();
                    Tacit {
                        kind: Kind::FunctionArg(Box::new(callback), count),
                        span,
                    }
                } else {
                    self.modern_term(level, cx, Position::Branch, captures)?
                };
                args.push(arg);
            }
            if qualifier.wide_rank().is_some() {
                let sources = args.split_off(2);
                args.push(Tacit {
                    span: sources[0].span.start..sources.last().expect("rank operands").span.end,
                    kind: Kind::Pair(sources),
                });
            }
            Kind::Direct(qualifier.builtin.canonical.into(), args)
        } else {
            match token.text.as_str() {
                "." if self.projection_bundle_end(self.pos - 1).is_some() => {
                    let dot = self.pos - 1;
                    let close = self.projection_bundle_end(dot).expect("selector list");
                    let mark = self.origins.len();
                    let bundle = self.projection_bundle_reference(dot, close)?;
                    let span = token.start..self.toks[close].end;
                    let detached = self.origins.split_off(mark);
                    if matches!(position, Position::Callback) {
                        return Ok(Tacit {
                            kind: Kind::Nested(bundle, detached),
                            span,
                        });
                    }
                    let bundle = Tacit {
                        kind: Kind::Embedded(bundle, detached),
                        span: span.clone(),
                    };
                    let root = if matches!(position, Position::Root) && !boundary(self.peek()) {
                        self.modern_term(level, cx, Position::Branch, captures)?
                    } else {
                        if cx.cx.arity != 1 {
                            return Err(Error::new(
                                start,
                                "a bare projection bundle needs unary input",
                            )
                            .with_excerpt(span.end));
                        }
                        self.mark_tacit_projection(cx)?;
                        Tacit {
                            kind: Kind::Input(0),
                            span,
                        }
                    };
                    Kind::Direct("@".into(), vec![bundle, root])
                }
                "." => {
                    self.mark_tacit_projection(cx)?;
                    if cx.cx.arity != 1 {
                        return Err(Error::new(
                            start,
                            "bare `.` needs a unary tacit input; use `$1` etc.",
                        ));
                    }
                    Kind::Input(0)
                }
                "_" if self.infers_tacit_inputs() => {
                    let mut used = cx.projections.get();
                    if used.indexed_or_identity {
                        return Err(self.mixed_tacit_inputs(self.pos - 1));
                    }
                    let index = used.holes;
                    if index >= cx.cx.arity {
                        return Err(Error::new(start, format!(
                            "tacit argument hole {} is outside arity {}", index + 1, cx.cx.arity,
                        ))
                        .with_excerpt(token.end)
                        .with_help("use an explicit arity or group a computed capture before more operands"));
                    }
                    used.holes += 1;
                    cx.projections.set(used);
                    Kind::Input(index)
                }
                "$" => {
                    self.mark_tacit_projection(cx)?;
                    if matches!(position, Position::Callback) && !cx.anonymous_compat {
                        return Err(Error::new(start,
                            "a tacit argument projection is not an implicit callback; use an explicit application"));
                    }
                    let Some(index) = self
                        .toks
                        .get(self.pos)
                        .filter(|next| adjacent && next.start == token.end)
                        .and_then(checked_number)
                    else {
                        return Err(Error::new(start, "bare `$` is a pipeline placeholder; use an adjacent tacit argument index such as `$1`"));
                    };
                    if !(1..=cx.cx.arity).contains(&index) {
                        return Err(Error::new(
                            start,
                            format!("tacit argument `${index}` is outside arity {}", cx.cx.arity),
                        ));
                    }
                    self.pos += 1;
                    Kind::Input(index - 1)
                }
                "(" if self.eat(")") => Kind::Constant(Expr::Unit),
                "(" => self.modern_parenthesized(level, cx, captures)?,
                spelling
                    if (matches!(spelling, "[" | "#[")
                        && self.comprehension_separator("]").is_some())
                        || (spelling == "#{" && self.dictionary_comprehension_here())
                        || self.attached_comprehension(&token) =>
                {
                    let mark = self.origins.len();
                    let source = |p: &mut Self| {
                        // A plain lexical collection is an ordinary value at
                        // this boundary, not a function to apply to the input.
                        if boundary(p.at(p.pos + 1))
                            && matches!(p.lookup(p.peek()), Some(Binding::Value))
                        {
                            return p.ordinary_comprehension_source(false);
                        }
                        let source = p.modern_term(level, cx, Position::Root, captures)?;
                        let expression = branch(source, cx.cx, &mut p.origins);
                        p.origins.pop();
                        Ok(expression)
                    };
                    let expression = match spelling {
                        "stream" => {
                            self.expect("[")?;
                            self.collection_comprehension(level, "stream[", source)?
                        }
                        "context" => {
                            self.expect("[")?;
                            self.contextual_comprehension(token.start, source)?
                        }
                        _ => self.collection_comprehension(level, spelling, source)?,
                    };
                    Kind::Embedded(expression, self.origins.split_off(mark))
                }
                "[|" if self.comprehension_separator("]").is_some() => {
                    let mark = self.origins.len();
                    let expression = self.dense_comprehension(level, false, |p| {
                        if boundary(p.at(p.pos + 1))
                            && matches!(p.lookup(p.peek()), Some(Binding::Value))
                        {
                            return p.ordinary_comprehension_source(false);
                        }
                        let source = p.modern_term(level, cx, Position::Root, captures)?;
                        let expression = branch(source, cx.cx, &mut p.origins);
                        p.origins.pop();
                        Ok(expression)
                    })?;
                    Kind::Embedded(expression, self.origins.split_off(mark))
                }
                "[|" => {
                    let mut elements = Vec::new();
                    let shape = self.dense_literal(0, &mut elements, &mut |p| {
                        p.modern_term(level, cx, Position::Branch, captures)
                    })?;
                    Kind::Dense(shape, elements)
                }
                "[" => {
                    let mut elements = Vec::new();
                    while !self.eat("]") {
                        if elements.len() >= MAX_BRANCHES {
                            return self.err("tacit sequence element limit exceeded");
                        }
                        elements.push(self.modern_term(level, cx, Position::Branch, captures)?);
                    }
                    Kind::Sequence(elements)
                }
                ".{" if self.surface_syntax() == SyntaxPolicy::Canonical
                    && self.has_nested_selection() =>
                {
                    if cx.cx.arity != 1 {
                        return Err(Error::new(
                            start,
                            "nested record selection requires a unary input",
                        ));
                    }
                    Kind::Record(self.nested_selection("", 0)?)
                }
                ".{" if self.surface_syntax() == SyntaxPolicy::Canonical => {
                    Kind::Record(self.modern_record_fields(level, cx, captures)?)
                }
                "*=:" | "*?:" => {
                    let key = self.modern_callback(level, cx, 1, captures)?;
                    let as_table = |mut term: Tacit| {
                        if let Kind::Value(name) = term.kind {
                            term.kind = Kind::Constant(Expr::Name(name));
                        }
                        term
                    };
                    let first =
                        as_table(self.modern_term(level, cx, Position::Branch, captures)?);
                    let (left, right) = if boundary(self.peek()) && cx.cx.arity == 1 {
                        (
                            Tacit {
                                kind: Kind::Input(0),
                                span: token.start..token.end,
                            },
                            first,
                        )
                    } else {
                        (
                            first,
                            as_table(self.modern_term(level, cx, Position::Branch, captures)?),
                        )
                    };
                    Kind::SameKeyJoin(
                        token.text.clone(),
                        Box::new(key),
                        Box::new(left),
                        Box::new(right),
                    )
                }
                ".={" | ".@{" if self.surface_syntax() == SyntaxPolicy::Canonical => {
                    let mut fields = Vec::new();
                    let mut edits = Vec::new();
                    let mut operations = Vec::new();
                    while !self.eat("}") {
                        let field = self.bundled_path()?;
                        structural::check_edit_path(&mut fields, &field)?;
                        let mark = self.origins.len();
                        let lens = structural::lens(&field, &mut self.origins)?;
                        self.origins.pop();
                        edits.push(Tacit {
                            kind: Kind::Embedded(lens, self.origins.split_off(mark)),
                            span: field.start..field.end,
                        });
                        let op = self.bundle_entry_operator(&token.text)?;
                        operations.push(
                            structural::update_builtin(op)
                                .expect("edit operation")
                                .canonical,
                        );
                        let value = if op == ".@" {
                            let callback = self.modern_callback(level, cx, 1, captures)?;
                            let span = callback.span.clone();
                            Tacit {
                                kind: Kind::FunctionArg(Box::new(callback), 1),
                                span,
                            }
                        } else {
                            self.modern_term(level, cx, Position::Branch, captures)?
                        };
                        edits.push(value);
                        self.data_separator()?;
                    }
                    if fields.is_empty() {
                        return self.err("structural edit bundle requires at least one field");
                    }
                    edits.push(if boundary(self.peek()) && cx.cx.arity == 1 {
                        Tacit {
                            kind: Kind::Input(0),
                            span: start..token.end,
                        }
                    } else {
                        self.modern_term(level, cx, Position::Branch, captures)?
                    });
                    Kind::EditBundle(operations, edits)
                }
                ".=" | ".@" => {
                    let field = self.next()?;
                    let mark = self.origins.len();
                    let lens = structural::lens(&field, &mut self.origins)?;
                    self.origins.pop();
                    let source = Tacit {
                        kind: Kind::Embedded(lens, self.origins.split_off(mark)),
                        span: field.start..field.end,
                    };
                    let builtin = structural::update_builtin(&token.text)
                        .expect("registered structural update");
                    let value = if builtin.op == Some(crate::core::operation::CoreOp::RecOver) {
                        let f = self.modern_callback(level, cx, 1, captures)?;
                        let span = f.span.clone();
                        Tacit {
                            kind: Kind::FunctionArg(Box::new(f), 1),
                            span,
                        }
                    } else {
                        self.modern_term(level, cx, Position::Branch, captures)?
                    };
                    let root = if boundary(self.peek()) && cx.cx.arity == 1 {
                        Tacit {
                            kind: Kind::Input(0),
                            span: start..token.end,
                        }
                    } else {
                        self.modern_term(level, cx, Position::Branch, captures)?
                    };
                    Kind::Direct(builtin.canonical.into(), vec![source, value, root])
                }
                spelling if spelling.starts_with("&\"") => {
                    let mark = self.origins.len();
                    let nested = self.formatting_function(&token)?;
                    Kind::Nested(nested, self.origins.split_off(mark))
                }
                "|>" | "|>>" | "|>{" | "|>>{"
                    if matches!(token.text.as_str(), "|>{" | "|>>{")
                        || self.compact_pipeline_at(self.pos - 1) =>
                {
                    if cx.cx.arity != 1 {
                        return Err(Error::new(start, "a reusable pipeline needs one input"));
                    }
                    let mark = self.origins.len();
                    let nested =
                        self.implicit_pipeline(&token, false, Some(super::input_name(0)), level)?;
                    Kind::Embedded(nested, self.origins.split_off(mark))
                }
                "&{" => {
                    self.computational_opener(&token, "& =>")?;
                    let mark = self.origins.len();
                    let nested = if token.start == token.end {
                        self.modern_anonymous_tacit(level)?
                    } else {
                        self.tacit_block(level)?
                    };
                    Kind::Nested(nested, self.origins.split_off(mark))
                }
                "&" if compact_tacit_prefix(&token, &self.toks[self.pos..]).is_some() => {
                    let mark = self.origins.len();
                    let width = compact_tacit_prefix(&token, &self.toks[self.pos..])
                        .expect("recognized compact tacit prefix");
                    let nested = self.compact_anonymous_tacit(width, level)?;
                    Kind::Nested(nested, self.origins.split_off(mark))
                }
                "&" if matches!(position, Position::Callback)
                    || self.projection_bundle_end(self.pos).is_some()
                    || self.derivative_candidate(self.pos)
                    || self.contraction_skeleton(self.pos).is_some() =>
                {
                    let mark = self.origins.len();
                    self.pos -= 1;
                    let expr = self.expr(false)?;
                    self.origins.pop();
                    Kind::Nested(expr, self.origins.split_off(mark))
                }
                "@~" if self.permutation_at(self.pos - 1)?.is_some() => {
                    let (order, end) = self.permutation_at(self.pos - 1)?.expect("permutation");
                    self.pos = end;
                    if !matches!(position, Position::Callback) && cx.cx.arity != order.len() {
                        return Err(Error::new(
                            start,
                            "argument permutation must match the tacit input width",
                        ));
                    }
                    let callback = self.modern_callback(level, cx, order.len(), captures)?;
                    Kind::Permuted(order, Box::new(callback))
                }
                op if ApplicationForm::counted(op).is_some_and(|(form, _)| !form.is_mapping()) => {
                    if !matches!(position, Position::Callback) && cx.cx.arity != 1 {
                        return Err(Error::new(
                            start,
                            "counted combinator needs one tacit input",
                        ));
                    }
                    let (form, _) = ApplicationForm::counted(op).expect("counted combinator");
                    let width = form.width(&token)?;
                    let mut args = Vec::with_capacity(form.operand_count(width));
                    for i in 0..form.operand_count(width) {
                        let n = form.callback_arity(width, i).expect("callback operand");
                        let callback = self.modern_callback(level, cx, n, captures)?;
                        args.push(Tacit {
                            span: callback.span.clone(),
                            kind: Kind::FunctionArg(Box::new(callback), n),
                        });
                    }
                    self.format_modern_call(&token, &args);
                    Kind::Direct(op.to_owned(), args)
                }
                op if ApplicationForm::counted(op).is_some_and(|(form, _)| form.is_mapping()) => {
                    let (form, _) = ApplicationForm::counted(op).expect("counted mapping");
                    let width = form.width(&token)?;
                    let callback = if form == ApplicationForm::Applicative && self.peek() == "$" {
                        self.modern_term(level, cx, Position::Branch, captures)?
                    } else {
                        let callback = self.modern_callback(level, cx, width, captures)?;
                        Tacit {
                            span: callback.span.clone(),
                            kind: Kind::FunctionArg(Box::new(callback), width),
                        }
                    };
                    let mut args = vec![callback];
                    for _ in 0..width {
                        args.push(self.modern_term(level, cx, Position::Branch, captures)?);
                    }
                    self.format_modern_call(&token, &args);
                    Kind::Direct(op.to_owned(), args)
                }
                "@" if adjacent && self.eat("=") => self.modern_capture(start, captures)?,
                "@" if adjacent && self.eat("{") => {
                    let brace = &self.toks[self.pos - 1];
                    self.computational_scope(start, brace.start..brace.end, "=>")?;
                    let combiner = self.modern_callback(level, cx, 1, captures)?;
                    self.expect_item_boundary()?;
                    let branches = self.tacit_many(level, cx, 1, false, captures)?;
                    Kind::Fork(Box::new(combiner), branches)
                }
                "@," if self.eat("{") => {
                    let brace = &self.toks[self.pos - 1];
                    self.computational_scope(start, brace.start..brace.end, "=>")?;
                    Kind::Pair(self.tacit_many(level, cx, 2, false, captures)?)
                }
                "@." if self.eat("{") => {
                    let brace = &self.toks[self.pos - 1];
                    self.computational_scope(start, brace.start..brace.end, "=>")?;
                    Kind::Chain(self.tacit_many(level, cx, 2, true, captures)?)
                }
                op if op.starts_with('@') && modifier(op).is_some() => {
                    let (op, callback_arity) = modifier(op).expect("known modifier");
                    let has_count = callback_arity == 1;
                    let count = if has_count {
                        let count = self.modern_term(level, cx, Position::Branch, captures)?;
                        if !matches!(count.kind, Kind::Constant(_) | Kind::Capture(_)) {
                            return Err(Error::new(
                                count.span.start,
                                "modifier count must be a literal or an @= capture",
                            )
                            .with_excerpt(count.span.end));
                        }
                        Some(Box::new(count))
                    } else {
                        None
                    };
                    let callback = self.modern_callback(level, cx, callback_arity, captures)?;
                    Kind::Modifier(op, count, Box::new(callback))
                }
                "@." | "@>." | "@," | "@&" | "@*" | "@?" => {
                    self.modern_operator(&token, level, cx, captures)?
                }
                "?" => {
                    let test = self.modern_term(level, cx, Position::Branch, captures)?;
                    let yes = self.modern_term(level, cx, Position::Branch, captures)?;
                    let no = self.modern_term(level, cx, Position::Branch, captures)?;
                    Kind::Conditional(Box::new(test), Box::new(yes), Box::new(no))
                }
                "!" | "!{" | "!^{" | "^:" | "^?" | "^=" => {
                    return Err(Error::new(
                        start,
                        "effect execution and error handling are not tacit operations",
                    ));
                }
                atom => {
                    if structural::path(atom) {
                        structural::check_path(atom, start..token.end)?;
                    }
                    match self.expression_binding(&token)? {
                        Some(Binding::Callable(0, _)) => {
                            Kind::Direct(self.canonical(atom), Vec::new())
                        }
                        Some(Binding::Constructor(0)) => {
                            Kind::Constant(Expr::Name(self.canonical(atom)))
                        }
                        Some(Binding::Callable(arity, _) | Binding::Constructor(arity)) => {
                            let name = self.canonical(atom);
                            if matches!(position, Position::Root) && !boundary(self.peek()) {
                                self.modern_call(
                                    PrefixCall {
                                        operator: &token,
                                        name,
                                        arity,
                                    },
                                    level,
                                    cx,
                                    captures,
                                )?
                            } else {
                                Kind::Reference(name)
                            }
                        }
                        Some(Binding::Value) => Kind::Value(self.canonical(atom)),
                        _ => {
                            return Err(Error::new(
                                start,
                                format!("expected tacit operand, found `{atom}`"),
                            )
                            .with_excerpt(token.end))
                        }
                    }
                }
            }
        };
        if let Kind::Modifier(op, ..) = &kind {
            if !matches!(position, Position::Callback) && op.invocation_arity() != cx.cx.arity {
                return Err(Error::new(start, format!(
                    "tacit modifier `{}` needs {} input(s); use a nested callback or explicit application",
                    token.text, op.invocation_arity()
                )).with_excerpt(token.end));
            }
        }
        Ok(Tacit {
            kind,
            span: start..self.toks[self.pos - 1].end,
        })
    }

    fn modern_parenthesized(
        &mut self,
        level: usize,
        cx: Modern,
        captures: &mut Vec<Capture>,
    ) -> PResult<Kind> {
        let explicit_first =
            self.explicit_product_reference() && self.find(self.pos, &[","], &[")"]).is_some();
        let mut first = self.modern_term(
            level,
            cx,
            if explicit_first {
                Position::Callback
            } else {
                Position::Root
            },
            captures,
        )?;
        if self.eat(",") {
            if explicit_first {
                first = Self::as_product_value(first);
            }
            let mut terms = vec![first];
            loop {
                if terms.len() >= MAX_BRANCHES {
                    return self.err("tacit tuple arity limit exceeded");
                }
                terms.push(self.modern_product_member(level, cx, captures)?);
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(")")?;
            Ok(Kind::Pair(terms))
        } else {
            self.expect(")")?;
            Ok(first.kind)
        }
    }

    pub(in super::super) fn join_projection_callback(&mut self, level: usize) -> PResult<Expr> {
        let start = self.offset();
        self.expect("{")?;
        let context = Context::LEGACY;
        let projections = Cell::default();
        let cx = Modern {
            projections: &projections,
            cx: context,
            anonymous_compat: false,
        };
        let mut captures = Vec::new();
        let fields = self.modern_record_fields(level, cx, &mut captures)?;
        if fields.is_empty() {
            return self.err("join result projection requires at least one field");
        }
        let tacit = Tacit {
            kind: Kind::Record(fields),
            span: start..self.toks[self.pos - 1].end,
        };
        self.validate_tacit_closure(&tacit, 0, &captures)?;
        Ok(if captures.is_empty() {
            function(tacit, context, &mut self.origins, false)
        } else {
            self.finish_tacit_closure(tacit, context, captures)
        })
    }

    fn modern_record_fields(
        &mut self,
        level: usize,
        cx: Modern,
        captures: &mut Vec<Capture>,
    ) -> PResult<Vec<(String, Tacit)>> {
        let mut fields = Vec::new();
        let mut seen = std::collections::HashSet::new();
        while !self.eat("}") {
            if fields.len() >= MAX_BRANCHES {
                return self.err("tacit record field limit exceeded");
            }
            let field = self.next()?;
            let (label, branch) = if structural::selector(&field.text) {
                structural::check_path(&field.text, field.start..field.end)?;
                let label = field.text.rsplit('.').next().expect("selector").to_owned();
                if !crate::lexer::is_ident(&label) {
                    return Err(Error::new(
                        field.start,
                        "record projection pun requires a final named field",
                    ));
                }
                let branch = Tacit {
                    kind: Kind::Reference(field.text),
                    span: field.start..field.end,
                };
                (label, branch)
            } else if crate::lexer::is_ident(&field.text) {
                let label = field.text.clone();
                let branch = if self.eat(":=") {
                    self.modern_product_member(level, cx, captures)?
                } else if matches!(
                    self.expression_binding(&field)?,
                    Some(Binding::Value | Binding::Constructor(0))
                ) {
                    Tacit {
                        kind: Kind::Constant(Expr::Name(self.canonical(&field.text))),
                        span: field.start..field.end,
                    }
                } else {
                    return Err(Error::new(
                        field.start,
                        format!("no value in scope for record field pun `{label}`"),
                    ));
                };
                (label, branch)
            } else {
                return Err(Error::new(
                    field.start,
                    "expected a record field or attached projection",
                ));
            };
            if !seen.insert(label.clone()) {
                return Err(Error::new(
                    field.start,
                    format!("duplicate record field `{label}`"),
                ));
            }
            fields.push((label, branch));
            self.data_separator()?;
        }
        Ok(fields)
    }

    // A written nested group disambiguates projection-selection from a
    // record of lexical puns. Never inspect identifiers or their value types.
    fn has_nested_selection(&self) -> bool {
        let mut index = self.pos;
        while index < self.toks.len() && self.at(index) != "}" {
            if crate::lexer::is_ident(self.at(index))
                && self.at(index + 1) == ".{"
                && self.toks[index].end == self.toks[index + 1].start
            {
                return true;
            }
            if Delimiter::opening(self.at(index)).is_some() {
                let Some(end) = self.end_of_group(index) else {
                    return false;
                };
                index = end;
            }
            index += 1;
        }
        false
    }

    fn nested_selection(&mut self, prefix: &str, depth: usize) -> PResult<Vec<(String, Tacit)>> {
        if depth >= MAX_DEPTH {
            return self.err("nested record selection depth limit exceeded");
        }
        let mut fields = Vec::new();
        let mut seen = std::collections::HashSet::new();
        while !self.eat("}") {
            if fields.len() >= MAX_BRANCHES {
                return self.err("nested record selection field limit exceeded");
            }
            let field = self.next()?;
            if !crate::lexer::is_ident(&field.text) {
                return Err(Error::new(
                    field.start,
                    "expected a named field in nested record selection",
                )
                .with_excerpt(field.end));
            }
            if !seen.insert(field.text.clone()) {
                return Err(Error::new(
                    field.start,
                    format!("duplicate record field `{}`", field.text),
                )
                .with_excerpt(field.end));
            }
            let path = format!("{prefix}.{}", field.text);
            structural::check_path(&path, field.start..field.end)?;
            let kind = if self.offset() == field.end && self.eat(".{") {
                Kind::Record(self.nested_selection(&path, depth + 1)?)
            } else {
                Kind::Reference(path)
            };
            let span = field.start..self.toks[self.pos - 1].end;
            fields.push((field.text, Tacit { kind, span }));
            self.data_separator()?;
        }
        if fields.is_empty() {
            return self.err("nested record selection requires at least one field");
        }
        Ok(fields)
    }

    fn explicit_product_reference(&self) -> bool {
        self.surface_syntax() == SyntaxPolicy::Canonical
            && (matches!(self.peek(), "&" | "&{") || self.peek().starts_with("&\""))
    }

    fn as_product_value(mut term: Tacit) -> Tacit {
        if let Kind::Nested(expr, origins) = term.kind {
            term.kind = Kind::Embedded(expr, origins);
        }
        term
    }

    fn modern_product_member(
        &mut self,
        level: usize,
        cx: Modern,
        captures: &mut Vec<Capture>,
    ) -> PResult<Tacit> {
        let explicit = self.explicit_product_reference();
        let position = if explicit {
            Position::Callback
        } else {
            Position::Root
        };
        let term = self.modern_term(level, cx, position, captures)?;
        Ok(if explicit {
            Self::as_product_value(term)
        } else {
            term
        })
    }

    fn mark_tacit_projection(&self, cx: Modern) -> PResult<()> {
        if self.infers_tacit_inputs() {
            let mut used = cx.projections.get();
            if used.holes > 0 {
                return Err(self.mixed_tacit_inputs(self.pos - 1));
            }
            used.indexed_or_identity = true;
            cx.projections.set(used);
        }
        Ok(())
    }

    fn modern_callback(
        &mut self,
        level: usize,
        cx: Modern,
        arity: usize,
        captures: &mut Vec<Capture>,
    ) -> PResult<Tacit> {
        let projections = Cell::default();
        let mut callback = self.modern_term(
            level,
            cx.with_arity(arity, &projections),
            Position::Callback,
            captures,
        )?;
        if self.surface_syntax() == SyntaxPolicy::Canonical && !cx.cx.extended {
            // The older extended contexts already use the value directly.
            // Root and imported values are dependency-ordered, but a hoisted
            // local callable can run before an enclosing local is initialized.
            // Keep the old wrapper there: an empty/absent input may never
            // actually need the local callback.
            callback.kind = match callback.kind {
                Kind::Value(name)
                    if !self
                        .scopes
                        .iter()
                        .skip(1)
                        .any(|scope| scope.contains_key(&name)) =>
                {
                    Kind::Nested(Expr::Name(name), Vec::new())
                }
                kind => kind,
            };
        }
        Ok(callback)
    }

    fn modern_capture(&mut self, start: usize, captures: &mut Vec<Capture>) -> PResult<Kind> {
        let mark = self.origins.len();
        self.capture_depth += 1;
        let checked = self.expr(false);
        self.capture_depth -= 1;
        let body = checked?;
        let name = format!("{CAPTURE_PREFIX}{start}");
        captures.push(Capture {
            start,
            name: name.clone(),
            body,
            origins: self.origins.split_off(mark),
        });
        Ok(Kind::Capture(name))
    }

    fn modern_call(
        &mut self,
        call: PrefixCall<'_>,
        level: usize,
        cx: Modern,
        captures: &mut Vec<Capture>,
    ) -> PResult<Kind> {
        let PrefixCall {
            operator,
            name,
            arity,
        } = call;
        let mut args = Vec::with_capacity(arity);
        let (callback, implicit_unary_source) =
            self.tacit_callback_slots(&operator.text, self.lookup(&operator.text));
        for i in 0..arity {
            if boundary(self.peek()) {
                if i + 1 == arity && cx.cx.arity == 1 && implicit_unary_source {
                    args.push(Tacit {
                        kind: Kind::Input(0),
                        span: operator.start..operator.end,
                    });
                    break;
                }
                return Err(Error::new(
                    self.offset(),
                    format!(
                        "missing tacit operand {} for `{}` (arity {arity})",
                        i + 1,
                        operator.text
                    ),
                )
                .with_excerpt(self.toks.get(self.pos).map_or(self.eof, |next| next.end)));
            }
            let arg = if let Some(count) = callback(i) {
                let f = self.modern_callback(level, cx, count, captures)?;
                let span = f.span.clone();
                Tacit {
                    kind: Kind::FunctionArg(Box::new(f), count),
                    span,
                }
            } else {
                self.modern_term(level, cx, Position::Branch, captures)?
            };
            args.push(arg);
        }
        self.format_modern_call(operator, &args);
        Ok(Kind::Direct(name, args))
    }

    fn format_modern_call(&mut self, operator: &Token, args: &[Tacit]) {
        if let (Some(layout), Some(last)) = (&mut self.formatting_applications, args.last()) {
            layout.push(FormattingApplication {
                span: operator.start..last.span.end,
                operator: operator.start..operator.end,
                operands: args.iter().map(|arg| arg.span.clone()).collect(),
                tacit: true,
            });
        }
    }

    fn modern_operator(
        &mut self,
        token: &Token,
        level: usize,
        cx: Modern,
        captures: &mut Vec<Capture>,
    ) -> PResult<Kind> {
        self.admit_tacit_hook(token)?;
        let op = token.text.as_str();
        if cx.cx.arity != 1 && matches!(op, "@&" | "@?") {
            return Err(Error::new(
                token.start,
                format!("tacit `{op}` requires unary input"),
            ));
        }
        let callback = match op {
            "@*" | "@?" if !cx.anonymous_compat => Some(2),
            "@." | "@>." | "@&" | "@*" | "@?" => Some(1),
            _ => None,
        };
        let mut first = if let Some(count) = callback {
            self.modern_callback(level, cx, count, captures)?
        } else {
            self.modern_term(level, cx, Position::Branch, captures)?
        };
        if let Some(count) = callback.filter(|&count| count != 1) {
            let span = first.span.clone();
            first = Tacit {
                kind: Kind::FunctionArg(Box::new(first), count),
                span,
            };
        }
        let second = if op == "@&" {
            self.modern_callback(level, cx, 1, captures)?
        } else {
            self.modern_term(level, cx, Position::Branch, captures)?
        };
        let kind = match op {
            "@." => Kind::Compose(Box::new(first), Box::new(second)),
            "@>." => Kind::BindCompose(Box::new(first), Box::new(second)),
            "@," => Kind::Pair(vec![first, second]),
            "@&" => Kind::Product(Box::new(first), Box::new(second)),
            "@*" => {
                let third = self.modern_term(level, cx, Position::Branch, captures)?;
                Kind::Fork(Box::new(first), vec![second, third])
            }
            "@?" => Kind::Hook(Box::new(first), Box::new(second)),
            _ => unreachable!(),
        };
        Ok(kind)
    }

    fn tacit_many(
        &mut self,
        level: usize,
        cx: Modern,
        minimum: usize,
        compose: bool,
        captures: &mut Vec<Capture>,
    ) -> PResult<Vec<Tacit>> {
        let mut items = Vec::new();
        while self.peek() != "}" {
            if items.len() >= MAX_BRANCHES {
                return self.err(format!(
                    "tacit layout supports at most {MAX_BRANCHES} operands"
                ));
            }
            // Only the last composition operand receives the outer argument
            // bundle; preceding functions each receive one intermediate.
            let projections = Cell::default();
            let item_cx = if compose
                && self
                    .find(self.pos, crate::layout::ITEM_BOUNDARIES, &["}"])
                    .is_some_and(|sep| self.at(sep + 1) != "}")
            {
                cx.with_arity(1, &projections)
            } else {
                cx
            };
            items.push(self.modern_term(level, item_cx, Position::Root, captures)?);
            if self.peek() != "}" {
                self.expect_item_boundary()?;
            }
        }
        self.expect("}")?;
        if items.len() < minimum {
            return self.err(format!("tacit layout requires at least {minimum} operands"));
        }
        Ok(items)
    }
}
