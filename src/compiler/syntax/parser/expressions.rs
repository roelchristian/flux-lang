//! Prefix expression parsing and source application layout.
use super::operator_form::{OperatorForm, OperatorPosition};

use super::{
    combinators, structural, tacit, Binding, Expr, FormattingApplication, Origin, PResult, Parser,
    SyntaxPolicy,
};
use crate::{
    core::applicatio::ApplicationForm,
    diagnostic::Span,
    lexer::{compact_tacit_prefix, decode_literal, is_string_literal, Delimiter, Token},
    visible_symbol, Error,
};
use std::{collections::HashSet, ops::Range};

/// Shared scalar-token decoding for ordinary and tacit value terms.
pub(super) fn scalar_literal(token: &Token) -> Option<PResult<Expr>> {
    let text = token.text.as_str();
    Some(match text {
        "0b" => Ok(Expr::Bool(false)),
        "1b" => Ok(Expr::Bool(true)),
        s if is_string_literal(s) => decode_literal(token).map(Expr::Str),
        s if s.starts_with('\'') && s.ends_with('\'') && s.len() >= 3 => decode_literal(token)
            .and_then(|decoded| {
                let mut chars = decoded.chars();
                let ch = chars
                    .next()
                    .ok_or_else(|| Error::new(token.start, "empty character literal"))?;
                if chars.next().is_some() {
                    return Err(Error::new(
                        token.start,
                        "character literal contains multiple scalars",
                    ));
                }
                Ok(Expr::Char(ch))
            }),
        s if s
            .trim_start_matches('-')
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_digit) =>
        {
            // The lexer validated the entire token. Retain large and typed
            // spellings, including a decimal's authored scale.
            Ok(text
                .parse::<i128>()
                .map_or_else(|_| Expr::Num(text.to_owned()), Expr::Int))
        }
        _ => return None,
    })
}

fn ordinary_combinator(spelling: &str) -> Option<(combinators::Combinator, usize)> {
    let (op, form) = crate::builtins::combinator(spelling)?;
    Some((op, form.arity?))
}

impl Parser {
    pub(super) fn scoped_expression(
        &mut self,
        names: impl IntoIterator<Item = String>,
        effect: bool,
    ) -> PResult<Expr> {
        self.scopes.push(
            names
                .into_iter()
                .map(|name| (name, Binding::Value))
                .collect(),
        );
        let result = self.expr(effect);
        self.scopes.pop();
        result
    }

    pub(super) fn expr(&mut self, effect: bool) -> PResult<Expr> {
        if self.depth >= 256 {
            return self.err("expression depth limit exceeded");
        }
        let start = self.offset();
        self.depth += 1;
        let r = self.atom(effect);
        self.depth -= 1;
        if let Ok(expr) = &r {
            let end = self.toks[self.pos - 1].end;
            self.origins.push(Origin::new(expr, Some(start..end)));
        }
        r
    }
    fn atom(&mut self, effect: bool) -> PResult<Expr> {
        let t = self.next()?;
        if let Some(literal) = scalar_literal(&t) {
            return literal;
        }
        if t.text.starts_with("$\"") {
            return self.interpolated_string(&t);
        }
        if t.text.starts_with("&\"") {
            return self.formatting_function(&t);
        }
        let operator = self.resolved_operator_form(self.pos - 1, OperatorPosition::Ordinary)?;
        let layout = operator
            .as_ref()
            .map(OperatorForm::layout)
            .unwrap_or_default();
        if let Some(OperatorForm::Product(form)) = operator {
            let Expr::Call(_, sources) =
                self.call(t.text, form.width, effect, form.span.clone())?
            else {
                unreachable!("product operands parse as a call")
            };
            return Ok(form.call(sources, &mut self.origins));
        }
        if let Some(OperatorForm::Contraction(form)) = operator {
            let mark = self.origins.len();
            let mapper = self.contraction_mapper(&form)?;
            let mapper = (mapper, self.origins.split_off(mark));
            let mut inputs = Vec::with_capacity(layout.authored().len());
            let mut operands = Vec::with_capacity(layout.authored().len());
            for _ in layout.authored() {
                let start = self.offset();
                let input = self.expr(effect)?;
                inputs.push((input, self.origins.split_off(mark)));
                operands.push(start..self.toks[self.pos - 1].end);
            }
            self.record_operator_application(form.span.clone(), operands, false);
            return Ok(self.lower_contraction(&form, mapper, inputs));
        }
        if let Some(OperatorForm::Derivative(derived)) = operator {
            self.pos = derived.end;
            let mark = self.origins.len();
            let mut args =
                derived.operands(self.canonical(&t.text), t.start..t.end, &mut self.origins);
            let mut operands = self.formatting_applications.as_ref().map(|_| Vec::new());
            for _ in layout.authored() {
                let start = self.offset();
                args.push(self.expr(effect)?);
                if let Some(spans) = &mut operands {
                    spans.push(start..self.toks[self.pos - 1].end);
                }
            }
            if let Some(operands) = operands {
                self.record_operator_application(derived.span.clone(), operands, false);
            }
            return Ok(derived.call(args, mark, &mut self.origins));
        }
        if let Some(OperatorForm::Axis(qualifier, end)) = operator {
            self.pos = end;
            let mut args = vec![qualifier.expression(&mut self.origins)];
            for i in layout.authored() {
                args.push(if layout.callback(i).is_some() {
                    self.callback_operand(effect)?
                } else {
                    self.expr(effect)?
                });
            }
            return Ok(qualifier.call(args, &mut self.origins));
        }
        if let Some(OperatorForm::Key(qualifier, end)) = operator {
            self.pos = end;
            return self.ordinary_key_qualifier(t.start, qualifier, effect);
        }
        if let Some((order, end)) = self.permutation_at(self.pos - 1)? {
            self.pos = end;
            let span = t.start..self.toks[end - 1].end;
            let mark = self.origins.len();
            let start = self.offset();
            let callback = self.callback_operand(effect)?;
            let callback_end = self.toks[self.pos - 1].end;
            self.record_operator_application(
                span.clone(),
                std::iter::once(start..callback_end),
                false,
            );
            let detached = self.origins.split_off(mark);
            return Ok(combinators::permuted_construct(
                &order,
                callback,
                detached,
                span,
                &mut self.origins,
            ));
        }
        if self.attached_comprehension(&t) {
            self.expect("[")?;
            return if t.text == "stream" {
                self.collection_comprehension(0, "stream[", |p| {
                    p.ordinary_comprehension_source(effect)
                })
            } else {
                self.contextual_comprehension(t.start, |p| p.ordinary_comprehension_source(effect))
            };
        }
        match t.text.as_str() {
            "(" => {
                if self.eat(")") {
                    return Ok(Expr::Unit);
                }
                let first = self.expr(effect)?;
                if self.eat(",") {
                    let mut row = vec![first];
                    loop {
                        row.push(self.expr(effect)?);
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.expect(")")?;
                    Ok(Expr::Tuple(row))
                } else {
                    self.expect(")")?;
                    // Grouping is transparent in the AST; replace the inner
                    // node's source envelope rather than add an extra node.
                    self.origins.pop();
                    Ok(first)
                }
            }
            "[|" if self.comprehension_separator("]").is_some() => {
                self.dense_comprehension(0, effect, |p| p.ordinary_comprehension_source(effect))
            }
            "[|" => {
                let mark = self.origins.len();
                let mut cells = Vec::new();
                let shape = self.dense_literal(0, &mut cells, &mut |p| p.expr(effect))?;
                let origins = self.origins.split_off(mark);
                Ok(super::dense_literals::lower(
                    shape,
                    cells,
                    origins,
                    &mut self.origins,
                ))
            }
            "[" | "#[" if self.comprehension_separator("]").is_some() => self
                .collection_comprehension(0, &t.text, |p| p.ordinary_comprehension_source(effect)),
            "#{" if self.dictionary_comprehension_here() => {
                self.collection_comprehension(0, &t.text, |p| {
                    p.ordinary_comprehension_source(effect)
                })
            }
            "[" | "#[" => {
                let mut xs = Vec::new();
                while !self.eat("]") {
                    xs.push(self.expr(effect)?);
                }
                if t.text == "#[" {
                    let rows = Expr::Array(xs);
                    // The table wrapper has a source token; the synthetic
                    // array operand has no independent opener or range.
                    self.origins.push(Origin::new(&rows, None));
                    Ok(Expr::Call(t.text, vec![rows]))
                } else {
                    Ok(Expr::Array(xs))
                }
            }
            "{" => {
                self.computational_opener(&t, "=>")?;
                self.block(false)
            }
            ".{" => {
                let historical_dot = (self.surface_syntax() == super::SyntaxPolicy::Historical
                    && t.start == t.end)
                    .then_some(t.start);
                if self.grammar.economia() {
                    self.expanded_structural_record(effect, t.start)
                } else {
                    self.record_fields(effect, historical_dot).map(Expr::Record)
                }
            }
            "{." => Err(Error::new(
                t.start,
                "write `.{` to start an anonymous record",
            )),
            "|{" => {
                self.computational_opener(&t, "| =>")?;
                self.explicit_pipeline(&t, effect)
            }
            "|" if self.compact_pipeline_at(self.pos - 1) => self.explicit_pipeline(&t, effect),
            "|>" | "|>>" if self.compact_pipeline_at(self.pos - 1) => {
                self.implicit_pipeline(&t, effect, None, 0)
            }
            "|>{" | "|>>{" => self.implicit_pipeline(&t, effect, None, 0),
            "$" if self.capture_depth > 0
                && self.toks.get(self.pos).is_some_and(|next| {
                    t.end == next.start && tacit::checked_number(next).is_some()
                }) =>
            {
                Err(Error::new(
                    t.start,
                    "a computed capture cannot access tacit arguments",
                ))
            }
            "_" if self.capture_depth > 0 && self.infers_tacit_inputs() => Err(Error::new(
                t.start,
                "a computed capture cannot access tacit arguments",
            )
            .with_excerpt(t.end)),
            "$" if matches!(self.lookup("$"), Some(Binding::Value)) => Ok(Expr::Name(t.text)),
            "$" => Err(Error::new(
                t.start,
                "`$` is only bound in pipeline stages after the source",
            )
            .with_excerpt(t.end)),
            "^{" => {
                self.computational_opener(&t, "^ =>")?;
                self.fallible(effect)
            }
            "^:" => Ok(Expr::Raise(Box::new(self.expr(effect)?))),
            "^?" => Ok(Expr::Propagate(Box::new(self.expr(effect)?))),
            "^=" => self.recover(effect, t.start),
            "!{" => {
                self.computational_opener(&t, "! =>")?;
                self.block(true)
            }
            "!^{" => {
                self.computational_opener(&t, "!^ =>")?;
                self.combined_action(t.start)
            }
            "!" if self.grammar.economia()
                && self
                    .toks
                    .get(self.pos)
                    .is_some_and(|next| next.text == "^" && t.end == next.start) =>
            {
                if !effect {
                    return Err(Error::new(
                        t.start,
                        "action execution is only legal inside an action block",
                    ));
                }
                self.pos += 1;
                let value = self.expr(effect)?;
                let force = Expr::Call("!".into(), vec![value]);
                self.origins.push(Origin::new(
                    &force,
                    Some(t.start..self.toks[self.pos - 1].end),
                ));
                Ok(Expr::Propagate(Box::new(force)))
            }
            "!" if self.eat("{") => {
                let end = self.toks[self.pos - 1].end;
                self.computational_span(t.start..end, "! =>")?;
                self.block(true)
            }
            "!" if effect => self.call(t.text, 1, effect, t.start..t.end),
            "!" => Err(Error::new(
                t.start,
                "action execution is only legal inside an action block",
            )),
            "\\" => {
                let (params, types) = if self.peek() == "(" {
                    self.parameters(false)?
                } else {
                    (vec![self.ident()?], vec![None])
                };
                self.expect("->")?;
                let body = Box::new(self.scoped_expression(params.iter().cloned(), false)?);
                if types.iter().any(Option::is_some) {
                    Ok(Expr::TypedLambda(params, types, body))
                } else {
                    Ok(Expr::Lambda(params, body))
                }
            }
            "?" | "?{" => {
                let mut pairs = Vec::new();
                if t.text == "?{" || self.eat("{") {
                    let end = if t.text == "?{" {
                        t.end
                    } else {
                        self.toks[self.pos - 1].end
                    };
                    self.computational_span(t.start..end, "? =>")?;
                    while !self.eat("_") {
                        let c = self.expr(effect)?;
                        self.expect(":")?;
                        let v = self.expr(effect)?;
                        self.expect_item_boundary()?;
                        pairs.push((c, v));
                    }
                    self.expect(":")?;
                    let default = self.expr(effect)?;
                    self.expect_item_boundary()?;
                    self.expect("}")?;
                    Ok(Expr::Cases(pairs, Box::new(default)))
                } else {
                    let c = self.expr(effect)?;
                    let v = self.expr(effect)?;
                    let default = self.expr(effect)?;
                    Ok(Expr::Cases(vec![(c, v)], Box::new(default)))
                }
            }
            "!<" | "!>" if self.surface_syntax() == super::SyntaxPolicy::Canonical => {
                self.call(t.text, 1, effect, t.start..t.end)
            }
            "<@" | "@>" | "!>" => Err(Error::new(
                t.start,
                "retired I/O operator; use a qualified module action",
            )),
            "<-" => Err(Error::new(
                t.start,
                "mutation with `<-` is reserved, not implemented",
            )),
            "?=" => self.match_expression(effect, t.start),
            "#{" => {
                let mut entries = Vec::new();
                while !self.eat("}") {
                    let key = self.expr(effect)?;
                    self.expect(":")?;
                    let value = self.expr(effect)?;
                    entries.push((key, value));
                    self.data_separator()?;
                }
                Ok(Expr::Dictionary(entries))
            }
            "&{" if t.start == t.end => self.modern_anonymous_tacit(0),
            "&{" => {
                self.computational_opener(&t, "& =>")?;
                self.tacit_block(0)
            }
            op if ApplicationForm::counted(op).is_some() => self.counted_application(&t, effect),
            op if op.starts_with('@') && ordinary_combinator(op).is_some() => {
                let (op, arity) = ordinary_combinator(op).expect("ordinary combinator syntax");
                let mark = self.origins.len();
                let Expr::Call(_, operands) = self.call(t.text, arity, effect, t.start..t.end)?
                else {
                    unreachable!("prefix operands parse as a call")
                };
                let operand_origins = self.origins.split_off(mark);
                Ok(combinators::construct(
                    op,
                    operands,
                    operand_origins,
                    t.start..t.end,
                    &mut self.origins,
                ))
            }
            "*=:" | "*?:" => self.ordinary_same_key_join(&t, effect),
            "=:/" => {
                let key = self.callback_operand(effect)?;
                let summary = self.callback_operand(effect)?;
                let input = self.expr(effect)?;
                Ok(Expr::Call(t.text, vec![key, summary, input]))
            }
            ".=" | ".@" => self.structural_update(&t, effect),
            ".={" | ".@{" if self.surface_syntax() == SyntaxPolicy::Canonical => {
                self.structural_update_bundle(&t, effect)
            }
            p if structural::path(p) => {
                structural::check_path(p, t.start..t.end)?;
                let additional = structural::segments(p) - 1;
                self.depth += additional;
                let input = self.expr(effect);
                self.depth -= additional;
                let input = input?;
                Ok(structural::project(
                    p,
                    input,
                    t.start..t.end,
                    &mut self.origins,
                ))
            }
            "." if self.projection_bundle_end(self.pos - 1).is_some() => {
                let dot = self.pos - 1;
                let close = self.projection_bundle_end(dot).expect("selector list");
                let bundle = self.projection_bundle_reference(dot, close)?;
                let bundle = super::originated(
                    bundle,
                    Some(t.start..self.toks[close].end),
                    &mut self.origins,
                );
                let root = self.expr(effect)?;
                Ok(Expr::Call("@".into(), vec![bundle, root]))
            }
            "." => Ok(tacit::identity(t.start..t.end, &mut self.origins)),
            "@*" | "@?" => {
                self.admit_tacit_hook(&t)?;
                Err(Error::new(
                    t.start,
                    format!("`{}` is only valid inside a tacit expression", t.text),
                ))
            }
            // Ordinary combinator references (`& @.`, `& @,`, `& @&`)
            // retain their meaning. Only a tacit-only fixed-arity head is
            // unambiguous without delimiters.
            "&" if matches!(self.peek(), "@*" | "@?") => self.inline_tacit(),
            "&" => {
                if let Some(width) = compact_tacit_prefix(&t, &self.toks[self.pos..]) {
                    return self.compact_anonymous_tacit(width, 0);
                }
                let n = self.next()?;
                if let Some((order, end)) = self.permutation_at(self.pos - 1)? {
                    self.pos = end;
                    return Ok(combinators::permuted_reference(
                        &order,
                        n.start..self.toks[end - 1].end,
                        &mut self.origins,
                    ));
                }
                if let Some((form, _)) = ApplicationForm::counted(&n.text) {
                    if !form.is_mapping() {
                        return Ok(combinators::counted_reference(
                            &n.text,
                            form.width(&n)?,
                            n.start..n.end,
                            &mut self.origins,
                        ));
                    }
                }
                let dot = self.pos - 1;
                if n.text == "." {
                    if let Some(close) = self.projection_bundle_end(dot) {
                        return self.projection_bundle_reference(dot, close);
                    }
                }
                let operator =
                    self.resolved_operator_form(self.pos - 1, OperatorPosition::Reference)?;
                if let Some(OperatorForm::Product(form)) = operator {
                    return Ok(form.reference(&mut self.origins));
                }
                if let Some(OperatorForm::Contraction(form)) = operator {
                    let mark = self.origins.len();
                    let mapper = self.contraction_mapper(&form)?;
                    let mapper = (mapper, self.origins.split_off(mark));
                    return Ok(self.contraction_reference(&form, mapper));
                }
                if let Some(OperatorForm::Derivative(derived)) = operator {
                    self.pos = derived.end;
                    return Ok(derived.reference(
                        self.canonical(&n.text),
                        n.start..n.end,
                        &mut self.origins,
                    ));
                }
                if self.surface_syntax() == super::SyntaxPolicy::Historical
                    && n.text == ".{"
                    && n.start == n.end
                    && t.end == n.start
                {
                    return Err(Error::new(
                        t.start,
                        "if `&.` was an identity reference before a separate pure scope, write `(&.) =>`",
                    )
                    .with_excerpt(n.start + 1));
                }
                if structural::path(&n.text) {
                    structural::check_path(&n.text, n.start..n.end)?;
                    if self.depth + structural::segments(&n.text) >= 256 {
                        return self.err("expression depth limit exceeded");
                    }
                    return Ok(structural::reference(
                        &n.text,
                        n.start..n.end,
                        &mut self.origins,
                    ));
                }
                if n.text == "." && t.end == n.start {
                    return Ok(tacit::identity(n.start..n.end, &mut self.origins));
                }
                if let Some((op, _)) =
                    crate::builtins::combinator(&n.text).filter(|(_, form)| form.referenceable)
                {
                    return Ok(combinators::reference(
                        op,
                        n.start..n.end,
                        &mut self.origins,
                    ));
                }
                let binding = self.expression_binding(&n)?;
                if matches!(binding,Some(Binding::Callable(k, _)|Binding::Constructor(k)) if k>0) {
                    Ok(Expr::Ref(self.canonical(&n.text)))
                } else {
                    let error = Error::new(
                        n.start,
                        format!("not a referenceable callable: `{}`", n.text),
                    )
                    .with_excerpt(n.end);
                    Err(if matches!(binding, Some(Binding::Value)) {
                        error.with_help("if the binding contains a function, apply it with `@` or `@@` without `&`")
                    } else {
                        error
                    })
                }
            }
            ":" => {
                let s = self.next()?;
                if !matches!(s.text.as_str(), "n" | "z" | "q" | "d" | "r") {
                    return Err(Error::new(
                        s.start,
                        "expected numeric conversion target n, z, q, d, or r",
                    ));
                }
                self.call(format!(":{}", s.text), 1, effect, t.start..s.end)
            }
            _ => match self.expression_binding(&t)? {
                Some(Binding::Value | Binding::Constructor(0)) => {
                    Ok(Expr::Name(self.canonical(&t.text)))
                }
                Some(Binding::Constructor(n) | Binding::Callable(n, _)) => {
                    self.call(self.canonical(&t.text), n, effect, t.start..t.end)
                }
                Some(Binding::Record) => self.record(self.canonical(&t.text), effect),
                None => Err(Error::new(
                    t.start,
                    format!("unknown name or invalid expression token `{}`", t.text),
                )
                .with_excerpt(t.end)),
            },
        }
    }
    pub(super) fn data_separator(&mut self) -> PResult<()> {
        if self.peek() == "}" || self.eat(",") || self.eat_item_boundary() {
            return Ok(());
        }
        self.err("expected `,` or `}` after a data member")
    }

    fn record(&mut self, name: String, effect: bool) -> PResult<Expr> {
        self.expect("{")?;
        self.record_fields(effect, None)
            .map(|f| Expr::NamedRecord(name, f))
    }
    fn record_fields(
        &mut self,
        effect: bool,
        historical_dot: Option<usize>,
    ) -> PResult<Vec<(String, Expr)>> {
        let mut fields = Vec::new();
        let mut seen = HashSet::new();
        while !self.eat("}") {
            if let Some(dot) = historical_dot.filter(|_| self.at(self.pos + 1) != ":=") {
                return Err(Error::new(
                    dot,
                    "`. =>` opens a structural record; if `.` was an identity operand, write `(.) =>` to keep the following pure scope separate",
                )
                .with_excerpt(dot + 1));
            }
            fields.push(self.record_entry(effect, historical_dot, &mut seen)?);
            self.data_separator()?;
        }
        Ok(fields)
    }
    fn record_entry(
        &mut self,
        effect: bool,
        historical_dot: Option<usize>,
        seen: &mut HashSet<String>,
    ) -> PResult<(String, Expr)> {
        let n = self.ident()?;
        if !seen.insert(n.clone()) {
            return self.err(format!("duplicate record field `{n}`"));
        }
        let value = if historical_dot.is_none()
            && self.surface_syntax() == super::SyntaxPolicy::Canonical
            && matches!(self.peek(), "," | "}" | super::ITEM_BOUNDARY)
        {
            let token = &self.toks[self.pos - 1];
            if !matches!(
                self.expression_binding(token)?,
                Some(Binding::Value | Binding::Constructor(0))
            ) {
                return Err(Error::new(
                    token.start,
                    format!("no value in scope for record field pun `{n}`"),
                )
                .with_excerpt(token.end));
            }
            let value = Expr::Name(self.canonical(&n));
            self.origins
                .push(Origin::new(&value, Some(token.start..token.end)));
            value
        } else {
            self.expect(":=")?;
            self.expr(effect)?
        };
        Ok((n, value))
    }

    // Track each left-associative merge in postorder. Complete record
    // chunks and each spread operand run once, in written order.
    fn expanded_structural_record(&mut self, effect: bool, start: usize) -> PResult<Expr> {
        let mut left = None;
        let mut local = Vec::new();
        let mut seen = HashSet::new();
        let mut spreads = 0;
        while !self.eat("}") {
            if self.eat("..") {
                spreads += 1;
                let span = self.toks[self.pos - 1].start..self.toks[self.pos - 1].end;
                if spreads > structural::MAX_EDITS || self.depth + spreads * 2 >= 256 {
                    return Err(Error::new(
                        span.start,
                        "record expansion exceeds the spread limit",
                    )
                    .with_excerpt(span.end));
                }
                if !local.is_empty() {
                    let fields = Expr::Record(std::mem::take(&mut local));
                    let fields = super::originated(fields, None, &mut self.origins);
                    left = Some(self.append_record_chunk(left, fields, span.clone()));
                }
                if left.is_none() {
                    left = Some(super::originated(
                        Expr::Record(Vec::new()),
                        None,
                        &mut self.origins,
                    ));
                }
                let operand = self.expr(effect)?;
                left = Some(self.append_record_chunk(left, operand, span));
            } else {
                local.push(self.record_entry(effect, None, &mut seen)?);
            }
            self.data_separator()?;
        }
        if spreads == 0 {
            return Ok(Expr::Record(local));
        }
        if !local.is_empty() {
            let fields = super::originated(Expr::Record(local), None, &mut self.origins);
            let span = start..self.toks[self.pos - 1].end;
            left = Some(self.append_record_chunk(left, fields, span));
        }
        // The enclosing ordinary expression applies the final source span.
        self.origins.pop();
        let result = left.expect("at least one spread");
        // Even a lone spread is structural-record construction, not an
        // unchecked identity on an arbitrary value.
        Ok(result)
    }

    fn append_record_chunk(&mut self, left: Option<Expr>, right: Expr, span: Range<usize>) -> Expr {
        match left {
            Some(left) => super::originated(
                Expr::Call("rec.merge".into(), vec![left, right]),
                Some(span),
                &mut self.origins,
            ),
            None => right,
        }
    }

    fn counted_application(&mut self, operator: &Token, effect: bool) -> PResult<Expr> {
        let spelling = operator.text.as_str();
        let (form, _) = ApplicationForm::counted(spelling).expect("counted application");
        let width = form.width(operator)?;
        let span = operator.start..operator.end;
        let mark = self.origins.len();
        let arity = form.operand_count(width);
        let Expr::Call(_, mut operands) =
            self.call_with_roles(operator.text.clone(), arity, effect, span.clone(), |i| {
                form.callback_arity(width, i)
            })?
        else {
            unreachable!("counted application reads ordinary prefix operands")
        };
        Ok(match form {
            ApplicationForm::Direct | ApplicationForm::Aligned | ApplicationForm::Cartesian => {
                super::lower_counted_tuple(form, &mut operands, &mut self.origins)
            }
            ApplicationForm::Applicative => {
                let origins = self.origins.split_off(mark);
                super::lower_applicative_lift(operands, origins, span, &mut self.origins)
            }
            _ => {
                let origins = self.origins.split_off(mark);
                combinators::counted_construct(
                    form.head(),
                    width,
                    operands,
                    origins,
                    span,
                    &mut self.origins,
                )
            }
        })
    }

    fn call(
        &mut self,
        n: String,
        arity: usize,
        effect: bool,
        operator: Range<usize>,
    ) -> PResult<Expr> {
        let authored = self
            .toks
            .binary_search_by_key(&operator.start, |token| token.start)
            .ok()
            .map_or(n.as_str(), |i| self.at(i));
        let binding = self.scoped_binding(authored);
        let roles = self.ordinary_callback_slots(authored, binding);
        self.call_with_roles(n, arity, effect, operator, roles)
    }

    /// Only callback positions explicitly registered by a native operation or
    /// a named source declaration opt into implicit reification. A section must have visible tacit
    /// input syntax; any other parenthesized expression is an ordinary
    /// expression computing a function value.
    pub(super) fn callback_operand(&mut self, effect: bool) -> PResult<Expr> {
        if self.surface_syntax() == SyntaxPolicy::Canonical {
            if let Some(close) = self.projection_bundle_end(self.pos) {
                let dot = self.pos;
                let span = self.toks[dot].start..self.toks[close].end;
                let bundle = self.projection_bundle_reference(dot, close)?;
                return Ok(super::originated(bundle, Some(span), &mut self.origins));
            }
            if self.peek() == ".{" {
                let start = self.offset();
                let expression = self.standalone_tacit_operand()?;
                let end = self.toks[self.pos - 1].end;
                return Ok(super::originated(
                    expression,
                    Some(start..end),
                    &mut self.origins,
                ));
            }
            if self.peek() == "(" && self.section_here() {
                let start = self.offset();
                let expression = self.implicit_callback_section()?;
                self.origins.push(Origin::new(
                    &expression,
                    Some(start..self.toks[self.pos - 1].end),
                ));
                return Ok(expression);
            }
            let operator = self.resolved_operator_form(self.pos, OperatorPosition::Reference)?;
            if let Some(OperatorForm::Product(form)) = operator {
                self.pos = form.end;
                let expression = form.reference(&mut self.origins);
                return Ok(super::originated(
                    expression,
                    Some(form.span),
                    &mut self.origins,
                ));
            }
            if let Some(OperatorForm::Contraction(form)) = operator {
                let mark = self.origins.len();
                let mapper = self.contraction_mapper(&form)?;
                let mapper = (mapper, self.origins.split_off(mark));
                let expr = self.contraction_reference(&form, mapper);
                return Ok(super::originated(expr, Some(form.span), &mut self.origins));
            }
            if let Some(t) = self.toks.get(self.pos) {
                if let Some(OperatorForm::Derivative(derived)) = operator {
                    let start = t.start;
                    let span = t.start..t.end;
                    let name = self.canonical(&t.text);
                    self.pos = derived.end;
                    let expr = derived.reference(name, span, &mut self.origins);
                    return Ok(super::originated(
                        expr,
                        Some(start..derived.span.end),
                        &mut self.origins,
                    ));
                }
                if structural::path(&t.text) {
                    let t = self.next()?;
                    let span = t.start..t.end;
                    structural::check_path(&t.text, span.clone())?;
                    let expr = structural::reference(&t.text, span.clone(), &mut self.origins);
                    return Ok(super::originated(expr, Some(span), &mut self.origins));
                }
                if matches!(self.expression_binding(t)?, Some(Binding::Callable(n, _) | Binding::Constructor(n)) if n > 0)
                {
                    let t = self.next()?;
                    let expr = Expr::Ref(self.canonical(&t.text));
                    return Ok(super::originated(
                        expr,
                        Some(t.start..t.end),
                        &mut self.origins,
                    ));
                }
            }
        }
        self.expr(effect)
    }

    /// Scan a section's own lexical scope; callback bodies introduced by
    /// explicit reification and non-parenthesized groups are opaque. An
    /// operand-less selector at a group boundary is a tacit projection.
    fn section_here(&self) -> bool {
        let Some(end) = self.end_of_group(self.pos) else {
            return false;
        };
        let product = self.find(self.pos + 1, &[","], &[")"]).is_some();
        let mut i = self.pos + 1;
        while i < end {
            let word = self.at(i);
            match word {
                "\\" => return false,
                "&" => {
                    if let Some(width) = compact_tacit_prefix(&self.toks[i], &self.toks[i + 1..]) {
                        i = self.end_of_group(i + width).map_or(end, |n| n + 1);
                    } else {
                        i += 2;
                    }
                    continue;
                }
                "_" | "." => return true,
                "$" if self.toks[i].end == self.toks[i + 1].start
                    && tacit::checked_number(&self.toks[i + 1]).is_some() =>
                {
                    return true
                }
                op if ((Self::prelude_binding(op).is_some() && op.starts_with('.'))
                    || structural::path(op))
                    && matches!(self.at(i + 1), ")" | ",") =>
                {
                    return true
                }
                _ if product
                    && matches!(self.at(i - 1), "(" | ",")
                    && matches!(self.at(i + 1), ")" | ",")
                    && matches!(self.expression_binding(&self.toks[i]),
                        Ok(Some(Binding::Callable(n, _) | Binding::Constructor(n))) if n > 0) =>
                {
                    return true;
                }
                op if op != "(" && Delimiter::opening(op).is_some() => {
                    i = self.end_of_group(i).map_or(end, |n| n + 1);
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn call_with_roles(
        &mut self,
        n: String,
        arity: usize,
        effect: bool,
        operator: Range<usize>,
        callback: impl Fn(usize) -> Option<usize>,
    ) -> PResult<Expr> {
        let mut args = Vec::with_capacity(arity);
        let mut spans = self
            .formatting_applications
            .is_some()
            .then(|| Vec::with_capacity(arity));
        for i in 0..arity {
            if matches!(
                self.peek(),
                "" | super::ITEM_BOUNDARY | ";" | "}" | ")" | "]" | ","
            ) {
                let name = if visible_symbol(&n) != n {
                    // For imported or linked callables use the exact surface
                    // spelling, not the generated namespace or path.
                    self.toks
                        .binary_search_by_key(&operator.start, |token| token.start)
                        .ok()
                        .map_or_else(|| visible_symbol(&n), |index| self.at(index))
                } else {
                    n.as_str()
                };
                let operand = format!("operand {} of {arity}", i + 1);
                return Err(self
                    .error_here(format!("missing {operand} for `{name}`"))
                    .with_expected(operand, self.found())
                    .with_note(
                        Span::new(operator.start, operator.end),
                        "prefix application starts here",
                    ));
            }
            let start = self.offset();
            let trace_callee = i == 0
                && self.migration_trace.is_some()
                && !self.grammar.applicatio()
                && matches!(n.as_str(), "@" | "@@")
                && !matches!(self.peek(), "(" | "&");
            let arg = if callback(i).is_some() {
                self.callback_operand(effect)?
            } else {
                self.expr(effect)?
            };
            if trace_callee && matches!(arg, Expr::Call(..)) {
                let end = self.toks[self.pos - 1].end;
                if let Some(trace) = &mut self.migration_trace {
                    trace.application_callees.push(start..end);
                }
            }
            args.push(arg);
            if let Some(spans) = &mut spans {
                spans.push(start..self.toks[self.pos - 1].end);
            }
        }
        if let (Some(layout), Some(operands)) = (&mut self.formatting_applications, spans) {
            if let Some(last) = operands.last() {
                layout.push(FormattingApplication {
                    span: operator.start..last.end,
                    operator,
                    operands,
                    tacit: false,
                });
            }
        }
        Ok(Expr::Call(n, args))
    }
}
