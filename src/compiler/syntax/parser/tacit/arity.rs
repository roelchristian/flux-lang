//! Lexical arity evidence for delimited tacit bodies. Only roots can be
//! applications; operands are self-delimiting branch atoms or groups.
//! This pass does not construct ASTs, lower expressions or look at types.

use super::{
    checked_number,
    modern::{boundary, modifier},
    MAX_DEPTH,
};
use crate::{
    builtins,
    lexer::{compact_tacit_prefix, is_ident},
    Error,
};
use std::collections::HashMap;

use super::super::{
    derivations::Derivative, Binding, PResult, Parser, DIRECT_ARITY_LIMIT, ITEM_BOUNDARY,
};

#[derive(Default)]
pub(in super::super) struct PendingArities {
    pub(in super::super) candidates: Vec<(usize, usize)>,
    pub(in super::super) local_values: Vec<usize>,
}

enum ScanFailure {
    Invalid(Error),
    Depends(usize),
}

impl From<Error> for ScanFailure {
    fn from(error: Error) -> Self {
        Self::Invalid(error)
    }
}

type ScanResult<T> = Result<T, ScanFailure>;

#[derive(Default)]
struct Evidence {
    index: usize,
    holes: usize,
    shared_input: bool,
    fixed: Option<usize>,
    last_required: usize,
}

impl Evidence {
    fn require(&mut self, p: &Parser, count: usize, at: usize) -> PResult<()> {
        if self.fixed.is_some_and(|other| other != count) {
            return Err(p.arity_error(at, "conflicting tacit arity evidence"));
        }
        self.fixed = Some(count);
        Ok(())
    }

    fn count(self, p: &Parser) -> PResult<usize> {
        let minimum = self.index.max(self.holes).max(1);
        if let Some(fixed) = self.fixed {
            if minimum > fixed {
                return Err(p.arity_error(
                    self.last_required,
                    "conflicting tacit arity evidence: positional inputs exceed the fixed input count",
                ));
            }
            return Ok(fixed);
        }
        Ok(minimum)
    }
}

struct Analyzer<'a> {
    parser: &'a Parser,
    lookup: &'a dyn Fn(&str) -> Option<Binding>,
    unresolved: &'a dyn Fn(&str) -> Option<usize>,
    ordinary_shadows: Vec<usize>,
    at: usize,
    evidence: Evidence,
}

impl Analyzer<'_> {
    fn text(&self) -> &str {
        self.parser.at(self.at)
    }

    fn group(&self, at: usize, end: usize) -> Option<usize> {
        self.parser.end_of_group(at).filter(|close| *close < end)
    }

    fn attached_comprehension_close(&self, head: usize, end: usize) -> Option<usize> {
        let word = self.parser.at(head);
        if !matches!(word, "stream" | "context")
            || (self.lookup)(word).is_some()
            || (self.unresolved)(word).is_some()
            || self
                .ordinary_shadows
                .iter()
                .rev()
                .any(|&i| self.parser.at(i) == word)
            || !self
                .parser
                .attached_comprehension_at(&self.parser.toks[head], head + 1)
        {
            return None;
        }
        self.group(head + 1, end)
    }

    fn grouped_item(&mut self, close: usize, depth: usize, collect: bool) -> ScanResult<()> {
        self.term(close, depth + 1, true, collect)
    }

    fn contraction(&self, at: usize) -> ScanResult<Option<(usize, usize)>> {
        let Some(lex) = self.parser.contraction_skeleton(at) else {
            return Ok(None);
        };
        let resolve = |i: usize| -> ScanResult<Option<Binding>> {
            let name = self.parser.at(i);
            if self
                .ordinary_shadows
                .iter()
                .any(|&j| self.parser.at(j) == name)
            {
                return Ok(Some(Binding::Value));
            }
            if let Some(dependency) = (self.unresolved)(name) {
                return Err(ScanFailure::Depends(dependency));
            }
            Ok((self.lookup)(name))
        };
        Ok(self
            .parser
            .contraction_at(lex, resolve(lex.reduction)?, resolve(lex.mapping)?)?
            .map(|form| (form.end, form.arity)))
    }

    fn derivative(&mut self, at: usize) -> ScanResult<Option<Derivative>> {
        if !self.parser.derivative_candidate(at) {
            return Ok(None);
        }
        let name = self.parser.at(at);
        if self
            .ordinary_shadows
            .iter()
            .any(|&j| self.parser.at(j) == name)
        {
            return Ok(None);
        }
        if let Some(dependency) = (self.unresolved)(name) {
            return Err(ScanFailure::Depends(dependency));
        }
        Ok(self.parser.derivative_at(at, (self.lookup)(name))?)
    }

    fn term(&mut self, end: usize, depth: usize, root: bool, collect: bool) -> ScanResult<()> {
        let start = self.at;
        if start >= end || boundary(self.text()) {
            return Ok(());
        }
        if depth >= MAX_DEPTH {
            return Err(self
                .parser
                .arity_error(start, "tacit expression depth limit exceeded")
                .into());
        }
        if let Some((next, width)) = self.contraction(start)? {
            self.at = next;
            if root && self.at < end && !boundary(self.text()) {
                for _ in 0..width {
                    self.term(end, depth + 1, false, collect)?;
                }
            } else if collect {
                self.evidence.require(self.parser, width, start)?;
            }
            return Ok(());
        }
        if let Some(form) = self.derivative(start)? {
            self.at = form.end;
            if root && self.at < end && !boundary(self.text()) {
                for _ in 0..form.source_arity() {
                    self.term(end, depth + 1, false, collect)?;
                }
            } else if let Some(width) = form.lift_arity().filter(|_| collect) {
                self.evidence.require(self.parser, width, start)?;
            }
            return Ok(());
        }
        if let Some((qualifier, operands)) = self.parser.axis_qualifier_at(start)? {
            self.at = operands;
            let roles = qualifier.builtin.tacit_operands();
            for i in 1..qualifier.builtin.arity {
                self.term(
                    end,
                    depth + 1,
                    false,
                    collect && roles.callback_arity(i).is_none(),
                )?;
            }
            return Ok(());
        }
        if let Some((qualifier, operands)) = self.parser.tacit_key_qualifier_at(start)? {
            self.at = operands;
            for _ in 0..qualifier.width() {
                self.term(end, depth + 1, false, collect)?;
            }
            return Ok(());
        }
        if let Some(close) = self.attached_comprehension_close(start, end) {
            let stage = self
                .parser
                .find(start + 2, &[";"], &["]"])
                .expect("attached opener requires a stage separator");
            self.at = stage + 1;
            if is_ident(self.text()) && self.parser.at(self.at + 1) == ":" {
                self.at += 2;
            }
            self.grouped_item(close, depth, collect)?;
            self.at = close + 1;
            return Ok(());
        }
        let word = self.parser.at(start);
        self.at += 1;
        match word {
            "(" => {
                if let Some(close) = self.group(start, end) {
                    while self.at < close {
                        self.grouped_item(close, depth, collect)?;
                        if self.text() != "," {
                            break;
                        }
                        self.at += 1;
                    }
                    self.at = close + 1;
                }
            }
            "[" | "#[" | "#{" | "[|" => {
                let closing = if word == "#{" { "}" } else { "]" };
                if let Some(close) = self.group(start, end) {
                    let stage = (word != "#{"
                        || self.parser.surface_syntax() == super::super::SyntaxPolicy::Canonical)
                        .then(|| self.parser.find(self.at, &[";"], &[closing]))
                        .flatten();
                    if let Some(stage) = stage {
                        self.at = stage + 1;
                        if is_ident(self.text()) && self.parser.at(self.at + 1) == ":" {
                            self.at += 2; // first named generator's source
                        }
                        self.grouped_item(close, depth, collect)?;
                    } else {
                        while self.at < close && !boundary(self.text()) {
                            self.term(close, depth + 1, false, collect)?;
                        }
                    }
                    self.at = close + 1;
                }
            }
            "&{" | "|>{" | "|>>{" => {
                self.at = self.group(start, end).map_or(end, |close| close + 1);
            }
            "&" => {
                if let Some((next, _)) = self.contraction(self.at)? {
                    self.at = next;
                } else if let Some(form) = self.derivative(self.at)? {
                    self.at = form.end;
                } else if let Some(width) =
                    compact_tacit_prefix(&self.parser.toks[start], &self.parser.toks[self.at..])
                {
                    self.at = self
                        .group(start + width, end)
                        .map_or(end, |close| close + 1);
                } else {
                    self.at = (self.at + 1).min(end);
                }
            }
            "$" => {
                if let Some(token) = self
                    .parser
                    .toks
                    .get(self.at)
                    .filter(|token| self.at < end && token.start == self.parser.toks[start].end)
                {
                    if let Some(index) = checked_number(token) {
                        self.at += 1;
                        if collect {
                            if !(1..=DIRECT_ARITY_LIMIT).contains(&index) {
                                return Err(self
                                    .parser
                                    .arity_error(
                                        start,
                                        format!("tacit argument index must be from 1 to {DIRECT_ARITY_LIMIT}"),
                                    )
                                    .into());
                            }
                            if self.evidence.holes > 0 {
                                return Err(self.parser.mixed_tacit_inputs(start).into());
                            }
                            if index > self.evidence.index {
                                self.evidence.index = index;
                                self.evidence.last_required = start;
                            }
                        }
                    }
                }
            }
            "_" if collect => {
                if self.evidence.index != 0 || self.evidence.shared_input {
                    return Err(self.parser.mixed_tacit_inputs(start).into());
                }
                self.evidence.holes += 1;
                self.evidence.last_required = start;
                if self.evidence.holes > DIRECT_ARITY_LIMIT {
                    return Err(self
                        .parser
                        .arity_error(
                            start,
                            format!(
                                "a tacit body admits at most {DIRECT_ARITY_LIMIT} argument holes"
                            ),
                        )
                        .into());
                }
            }
            "." if collect => {
                if self.evidence.holes > 0 {
                    return Err(self.parser.mixed_tacit_inputs(start).into());
                }
                // Binding mode and fixed arity are independent evidence.
                // A later unary modifier must not hide an earlier dot.
                self.evidence.shared_input = true;
                self.evidence.require(self.parser, 1, start)?;
            }
            "@" if self.text() == "="
                && self.parser.toks[start].end == self.parser.toks[self.at].start =>
            {
                self.at += 1;
                if root {
                    // No sibling follows this whole grouped capture.
                    self.at = end;
                } else {
                    self.ordinary(end, depth + 1)?;
                }
            }
            ".={" | ".@{" => {
                if let Some(close) = self.group(start, end) {
                    while self.at < close {
                        self.at += 1; // initial bare path token
                        while self.at < close
                            && super::super::structural::selector(self.text())
                            && self.parser.toks[self.at - 1].end == self.parser.toks[self.at].start
                        {
                            self.at += 1;
                        }
                        if self.text() != ":=" {
                            break;
                        }
                        self.at += 1;
                        self.term(close, depth + 1, false, collect && word == ".={")?;
                        if matches!(self.text(), "," | ITEM_BOUNDARY) {
                            self.at += 1;
                        } else {
                            break;
                        }
                    }
                    self.at = close + 1;
                }
                self.term(end, depth + 1, false, collect)?;
            }
            "*=:" | "*?:" | ".@" | ".=" => {
                self.term(end, depth + 1, false, false)?;
                self.term(end, depth + 1, false, collect && word != ".@")?;
                self.term(end, depth + 1, false, collect)?;
            }
            "@" | "@." | "@," if self.text() == "{" => {
                let open = self.at;
                if let Some(close) = self.group(open, end) {
                    self.at += 1;
                    let mut first = true;
                    while self.at < close {
                        let before = self.at;
                        let next_item = self.parser.find(self.at, &[ITEM_BOUNDARY, ";"], &["}"]);
                        let item_end = next_item.filter(|j| *j < close).unwrap_or(close);
                        let contributes = match word {
                            "@" => !first,
                            "@." => item_end == close || item_end + 1 == close,
                            _ => true,
                        };
                        self.grouped_item(item_end, depth, collect && contributes)?;
                        self.at = (item_end + 1).min(close);
                        debug_assert!(self.at > before);
                        first = false;
                    }
                    self.at = close + 1;
                }
            }
            "@." | "@>." | "@," | "@&" | "@*" | "@?" | "?" => {
                if collect && matches!(word, "@&" | "@?") {
                    self.evidence.require(self.parser, 1, start)?;
                }
                let count = if matches!(word, "@*" | "?") { 3 } else { 2 };
                for i in 0..count {
                    let callback =
                        word == "@&" || (matches!(word, "@." | "@>." | "@*" | "@?") && i == 0);
                    self.term(end, depth + 1, false, collect && !callback)?;
                }
            }
            _ if super::super::expressions::counted_application(word).is_some() => {
                if let Some(n) = super::super::expressions::counted_application(word).flatten() {
                    self.term(end, depth + 1, false, false)?;
                    for _ in 0..n {
                        self.term(end, depth + 1, false, collect)?;
                    }
                }
            }
            _ if super::super::applicative_lift_width(word).is_some() => {
                let width = super::super::applicative_lift_width(word).unwrap();
                self.term(end, depth + 1, false, collect && self.text() == "$")?;
                for _ in 0..width {
                    self.term(end, depth + 1, false, collect)?;
                }
            }
            _ if modifier(word).is_some() => {
                let (op, callback_arity) = modifier(word).expect("checked modifier spelling");
                if collect {
                    self.evidence
                        .require(self.parser, op.invocation_arity(), start)?;
                }
                if callback_arity == 1 {
                    self.term(end, depth + 1, false, collect)?;
                }
                self.term(end, depth + 1, false, false)?;
            }
            _ if root => {
                // Every remaining root operand is a branch atom, even if
                // the vocabulary of the user-defined head isn't solved yet.
                // Builtin callbacks instead get their own argument bundle.
                let roles = matches!((self.lookup)(word), Some(Binding::Callable(_)))
                    .then(|| self.parser.tacit_operation(word))
                    .flatten()
                    .map_or_else(Default::default, builtins::Builtin::tacit_operands);
                let mut index = 0;
                while self.at < end && !boundary(self.text()) {
                    let before = self.at;
                    self.term(
                        end,
                        depth + 1,
                        false,
                        collect && roles.callback_arity(index).is_none(),
                    )?;
                    debug_assert!(self.at > before);
                    index += 1;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Consume one ordinary capture expression without collecting its
    /// projections. Explicit delimiters protect complex expressions. This
    /// recognizes the prefix width of unparenthesized known call heads.
    fn ordinary(&mut self, end: usize, depth: usize) -> ScanResult<()> {
        if self.at >= end || boundary(self.text()) || depth >= MAX_DEPTH {
            return Ok(());
        }
        let start = self.at;
        if matches!(self.parser.at(start), ".={" | ".@{") {
            self.at = self.group(start, end).map_or(end, |close| close + 1);
            return self.ordinary(end, depth + 1);
        }
        if let Some(close) = self
            .group(start, end)
            .or_else(|| self.attached_comprehension_close(start, end))
        {
            self.at = close + 1;
            return Ok(());
        }
        if let Some((next, width)) = self.contraction(start)? {
            self.at = next;
            self.ordinary_operands(0..width, end, depth, |_| false)?;
            return Ok(());
        }
        if let Some(form) = self.derivative(start)? {
            self.at = form.end;
            for _ in 0..form.source_arity() {
                self.ordinary(end, depth + 1)?;
            }
            return Ok(());
        }
        if let Some((qualifier, operands)) = self.parser.axis_qualifier_at(start)? {
            self.at = operands;
            let roles = qualifier.builtin.tacit_operands();
            self.ordinary_operands(1..qualifier.builtin.arity, end, depth, |i| {
                roles.callback_arity(i).is_some()
            })?;
            return Ok(());
        }
        if let Some((qualifier, operands)) = self.parser.key_qualifier_at(start)? {
            self.at = operands;
            self.ordinary_operands(0..qualifier.width(), end, depth, |_| false)?;
            return Ok(());
        }
        let word = self.parser.at(start);
        self.at += 1;
        match word {
            "&" => {
                if let Some((next, _)) = self.contraction(self.at)? {
                    self.at = next;
                } else if let Some(form) = self.derivative(self.at)? {
                    self.at = form.end;
                } else if let Some(width) =
                    compact_tacit_prefix(&self.parser.toks[start], &self.parser.toks[self.at..])
                {
                    self.at = self
                        .group(start + width, end)
                        .map_or(end, |close| close + 1);
                } else if matches!(self.text(), "@*" | "@?") {
                    self.term(end, depth + 1, false, false)?;
                } else {
                    self.at = (self.at + 1).min(end);
                }
                return Ok(());
            }
            ":" => {
                self.at = (self.at + 1).min(end); // Numeric domain specifier.
                return self.ordinary(end, depth + 1);
            }
            "?=" | "^=" => {
                // Match/recovery patterns and arms are in a layout group.
                self.ordinary(end, depth + 1)?;
                if self.text() == "{" {
                    if let Some(close) = self.group(self.at, end) {
                        self.at = close + 1;
                    }
                }
                return Ok(());
            }
            "\\" => {
                if let Some(body) = self.parser.find(self.at, &["->"], &[]).filter(|i| *i < end) {
                    let shadow_start = self.ordinary_shadows.len();
                    if self.text() == "(" {
                        if let Some(close) = self.group(self.at, body) {
                            self.at += 1;
                            while self.at < close {
                                self.ordinary_shadows.push(self.at);
                                let Some(comma) = self.parser.find(self.at, &[","], &[")"]) else {
                                    break;
                                };
                                self.at = comma + 1;
                            }
                        }
                    } else {
                        self.ordinary_shadows.push(self.at);
                    }
                    self.at = body + 1;
                    let result = self.ordinary(end, depth + 1);
                    self.ordinary_shadows.truncate(shadow_start);
                    return result;
                }
                return Ok(());
            }
            "$" => {
                if self.at < end
                    && self.parser.toks[self.at].start == self.parser.toks[start].end
                    && checked_number(&self.parser.toks[self.at]).is_some()
                {
                    // The real parser reports illegal capture access.
                    self.at += 1;
                }
                return Ok(());
            }
            _ => {}
        }
        let binding = (self.lookup)(word);
        if self.text() == "{"
            && (matches!(word, "?" | "!") || matches!(binding, Some(Binding::Record)))
        {
            if let Some(close) = self.group(self.at, end) {
                self.at = close + 1;
                return Ok(());
            }
        }
        if self
            .ordinary_shadows
            .iter()
            .rev()
            .any(|&i| self.parser.at(i) == word)
        {
            return Ok(());
        }
        if let Some(dependency) = (self.unresolved)(word) {
            return Err(ScanFailure::Depends(dependency));
        }
        let width = match (word, binding) {
            ("?", _) => 3,
            ("^:" | "^?", _) => 1,
            (head, _) if super::super::expressions::counted_application(head).is_some() => {
                super::super::expressions::counted_application(head)
                    .flatten()
                    .map_or(0, |n| n + 1)
            }
            (head, _) if super::super::applicative_lift_width(head).is_some() => {
                super::super::applicative_lift_width(head).unwrap() + 1
            }
            (_, Some(Binding::Callable(n) | Binding::Constructor(n))) => n,
            _ => builtins::syntax_form(word)
                .filter(|form| form.ordinary)
                .and_then(|form| form.arity)
                .unwrap_or(0),
        };
        let operation = self.parser.tacit_operation(word);
        let counted = super::super::expressions::counted_application(word).is_some()
            || super::super::applicative_lift_width(word).is_some();
        self.ordinary_operands(0..width, end, depth, |i| {
            operation
                .and_then(|builtin| builtin.ordinary_callback_arity(i))
                .is_some()
                || i == 0 && counted
        })
    }

    fn ordinary_operands(
        &mut self,
        operands: std::ops::Range<usize>,
        end: usize,
        depth: usize,
        callback: impl Fn(usize) -> bool,
    ) -> ScanResult<()> {
        for i in operands {
            let before = self.at;
            if self.at < end
                && self.parser.surface_syntax() == super::super::SyntaxPolicy::Canonical
                && callback(i)
            {
                if let Some((next, _)) = self.contraction(self.at)? {
                    self.at = next;
                    continue;
                }
                if let Some(form) = self.derivative(self.at)? {
                    self.at = form.end;
                    continue;
                }
                let name = self.text();
                let shadowed = self
                    .ordinary_shadows
                    .iter()
                    .any(|&j| self.parser.at(j) == name);
                if !shadowed
                    && (matches!((self.lookup)(name), Some(Binding::Callable(n) | Binding::Constructor(n)) if n > 0)
                        || (self.unresolved)(name).is_some())
                {
                    self.at += 1;
                    continue;
                }
            }
            self.ordinary(end, depth + 1)?;
            if self.at == before {
                break;
            }
        }
        Ok(())
    }
}

impl Parser {
    pub(super) fn arity_error(&self, at: usize, message: impl Into<String>) -> Error {
        self.toks.get(at).map_or_else(
            || Error::new(self.eof, "expected a complete tacit body"),
            |token| Error::new(token.start, message).with_excerpt(token.end),
        )
    }

    pub(super) fn mixed_tacit_inputs(&self, at: usize) -> Error {
        self.arity_error(
            at,
            "tacit argument holes `_` cannot be mixed with `.` or `$N` in the same scope",
        )
        .with_help("use indexed projections for repeated or reordered inputs")
    }

    fn ungrouped_tacit_body(&self, mut start: usize, mut end: usize) -> (usize, usize) {
        while end > start && self.at(end - 1) == ITEM_BOUNDARY {
            end -= 1;
        }
        while self.at(start) == "(" && self.end_of_group(start) == end.checked_sub(1) {
            start += 1;
            end -= 1;
        }
        (start, end)
    }

    pub(in super::super) fn record_legacy_tacit_residual(&mut self, header: usize) {
        if self.infers_tacit_inputs() || self.migration_trace.is_none() {
            return;
        }
        let open = self.implicit_tacit_open_at(header).expect("implicit arrow");
        let Some(close) = self.end_of_group(open) else {
            return;
        };
        let (start, end) = self.ungrouped_tacit_body(open + 1, close);
        if start + 1 == end
            && matches!(self.lookup(self.at(start)),
                Some(Binding::Callable(n) | Binding::Constructor(n)) if n > 1)
        {
            self.migration_trace
                .as_mut()
                .expect("migration formatting")
                .tacit_residuals
                .push(self.toks[header].end);
        }
    }

    fn infer_tacit_arity(
        &self,
        start: usize,
        end: usize,
        lookup: &dyn Fn(&str) -> Option<Binding>,
        unresolved: &dyn Fn(&str) -> Option<usize>,
    ) -> ScanResult<usize> {
        let (start, end) = self.ungrouped_tacit_body(start, end);
        if start + 1 == end {
            let name = self.at(start);
            if let Some(dependency) = unresolved(name) {
                return Err(ScanFailure::Depends(dependency));
            }
            if let Some(Binding::Callable(n) | Binding::Constructor(n)) = lookup(name) {
                if n > DIRECT_ARITY_LIMIT {
                    return Err(self.arity_error(
                        start,
                        format!("cannot infer tacit arity above {DIRECT_ARITY_LIMIT}; use an explicit arity"),
                    ).into());
                }
                return Ok(n.max(1));
            }
        }
        let mut scan = Analyzer {
            parser: self,
            lookup,
            unresolved,
            ordinary_shadows: Vec::new(),
            at: start,
            evidence: Evidence::default(),
        };
        scan.term(end, 0, true, true)?;
        Ok(scan.evidence.count(self)?)
    }

    pub(super) fn infer_callback_section_arity(&self) -> PResult<usize> {
        let end = self.end_of_group(self.pos).unwrap_or(self.pos);
        let mut scan = Analyzer {
            parser: self,
            lookup: &|name| self.lookup(name),
            unresolved: &|_| None,
            ordinary_shadows: Vec::new(),
            at: self.pos,
            evidence: Evidence::default(),
        };
        // Start on the parenthesis so tuple members participate in one
        // evidence scope. The analyzer already walks grouped tacit terms.
        scan.term(end + 1, 0, false, true)
            .map_err(|error| match error {
                ScanFailure::Invalid(error) => error,
                ScanFailure::Depends(_) => unreachable!("callback section has a published scope"),
            })?;
        scan.evidence.count(self)
    }

    pub(super) fn infer_anonymous_arity(&self) -> PResult<usize> {
        if !self.infers_tacit_inputs() {
            return Ok(1);
        }
        let Some(end) = self.end_of_group(self.pos - 1) else {
            return Ok(1); // The parser reports the unclosed delimiter.
        };
        self.infer_tacit_arity(self.pos, end, &|name| self.lookup(name), &|_| None)
            .map_err(|error| match error {
                ScanFailure::Invalid(error) => error,
                ScanFailure::Depends(_) => unreachable!(
                    "anonymous body resolves against an already published lexical scope"
                ),
            })
    }

    pub(in super::super) fn infer_hoisted_tacit_arities(
        &mut self,
        pending: PendingArities,
    ) -> PResult<()> {
        let PendingArities {
            candidates,
            local_values,
        } = pending;
        if candidates.is_empty() {
            return Ok(());
        }
        let local_values: HashMap<_, _> = local_values
            .into_iter()
            .map(|at| (self.at(at), at))
            .collect();
        let names: HashMap<_, _> = candidates
            .iter()
            .enumerate()
            .map(|(i, &(header, _))| (self.at(header), i))
            .collect();
        let mut arities = vec![None; candidates.len()];
        let mut active = vec![false; candidates.len()];
        let mut retries = vec![0; candidates.len()];
        for seed in 0..candidates.len() {
            if arities[seed].is_some() {
                continue;
            }
            let mut stack = vec![seed];
            active[seed] = true;
            // A declaration normally needs one scan, or two for a bare
            // alias. A computed capture without a delimiter may also
            // need the width of a forward ordinary call to locate the
            // following branches. Bound rescans even for malformed input.
            while let Some(&i) = stack.last() {
                let (header, open) = candidates[i];
                let Some(end) = self.end_of_group(open) else {
                    return Err(self.arity_error(open, "unclosed tacit declaration body"));
                };
                let arity = self.infer_tacit_arity(
                    open + 1,
                    end,
                    &|name| {
                        if let Some(&at) = names.get(name) {
                            arities[at].map(Binding::Callable)
                        } else if local_values.get(name).is_some_and(|at| *at < header) {
                            Some(Binding::Value)
                        } else {
                            self.lookup(name)
                        }
                    },
                    &|name| names.get(name).copied().filter(|&at| arities[at].is_none()),
                );
                match arity {
                    Ok(arity) => {
                        arities[i] = Some(arity);
                        active[i] = false;
                        stack.pop();
                    }
                    Err(ScanFailure::Invalid(error)) => return Err(error),
                    Err(ScanFailure::Depends(next)) => {
                        if active[next] {
                            return Err(self.arity_error(
                                candidates[next].0,
                                "cyclic tacit arity inference: give a declaration an explicit `/N`",
                            ));
                        }
                        if retries[i] >= DIRECT_ARITY_LIMIT {
                            return Err(self
                                .arity_error(
                                    header,
                                    "tacit arity depends on too many pending call widths",
                                )
                                .with_help("group computed captures or write an explicit `/N`"));
                        }
                        retries[i] += 1;
                        active[next] = true;
                        stack.push(next);
                    }
                }
            }
        }
        for ((header, _), arity) in candidates.into_iter().zip(arities) {
            let name = self.at(header).to_owned();
            self.scope().insert(
                name,
                Binding::Callable(arity.expect("tacit arity was solved")),
            );
        }
        Ok(())
    }
}
