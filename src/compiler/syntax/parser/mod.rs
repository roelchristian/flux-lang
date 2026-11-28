//! Strict prefix parser and its stable public syntax API.
use crate::builtins;
use crate::layout::{is_item_boundary, ITEM_BOUNDARIES, ITEM_BOUNDARY};
use crate::lexer::{is_ident, lex, Delimiter, Token};
pub use crate::Error;
use std::collections::{BTreeMap, HashMap, HashSet};

mod annotation;
mod ast;
mod blocks;
mod combinators;
mod declarations;
mod expressions;
mod lookahead;
mod origins;
mod patterns;
mod program;
mod tacit;
#[cfg(test)]
mod tests;

pub use annotation::{
    parse_type_annotation, ArrayDimension, TypeAnnotation, TypeAnnotationKind, TypePrimitive,
};
pub use ast::{
    Expr, FormattingApplication, ImportDecl, ImportedModule, MatchCase, MatchPattern,
    MatchPatternKind, MemberKind, ModuleMember, Program, RecoveryCase, RecoveryPattern, Stmt,
    SyntaxId, Variant,
};
pub(crate) use combinators::combinator_operands;
use origins::{originated, Origin};
pub use program::{discover_imports, parse, parse_module, parse_with_layout};
pub(crate) use program::{standard_owners, ModuleSyntax};
pub(crate) use tacit::is_capture;

type PResult<T> = Result<T, Error>;
#[derive(Copy, Clone, Debug)]
enum Binding {
    Callable(usize),
    Constructor(usize),
    Value,
    Record,
}

type Prelude = (HashMap<String, Binding>, HashSet<String>);
struct Parser {
    toks: Vec<Token>,
    pos: usize,
    eof: usize,
    scopes: Vec<HashMap<String, Binding>>,
    type_scopes: Vec<HashMap<String, String>>,
    native_type_names: HashSet<String>,
    source_interfaces: Vec<ImportedModule>,
    links: HashMap<String, String>,
    namespace: Option<String>,
    standard: HashMap<String, Binding>,
    aliases: HashMap<String, String>,
    depth: usize,
    capture_depth: usize,
    constraints: BTreeMap<usize, Vec<(String, String)>>,
    origins: Vec<Origin>,
    formatting_applications: Option<Vec<FormattingApplication>>,
}
fn is_qualified_ident(s: &str) -> bool {
    s.split_once('.')
        .is_some_and(|(a, b)| is_ident(a) && is_ident(b))
}
/// A REPL submission needs more input if an explicit delimiter or offside
/// region is open. Input excludes the transport line terminator; an empty
/// final line commits a complete offside region. Bad tokens and mismatched
/// closing signs go to normal diagnostics.
pub fn needs_continuation(source: &str) -> bool {
    let Ok(tokens) = lex(source) else {
        return false;
    };
    let mut stack = Vec::new();
    for token in &tokens {
        if let Some(expected) = Delimiter::opening(&token.text) {
            stack.push(expected);
        } else if let Some(end) = Delimiter::closing(&token.text) {
            if stack.pop() != Some(end) {
                return false;
            }
        }
    }
    !stack.is_empty() || crate::layout::needs_continuation(source, &tokens)
}

// Lowered binders cannot collide with a bare identifier, module link or
// pipeline binding. Every synthetic lambda owns its own resolver scope.
const DIRECT_ARITY_LIMIT: usize = 64;

impl Parser {
    fn at(&self, i: usize) -> &str {
        self.toks.get(i).map_or("", |t| t.text.as_str())
    }
    fn peek(&self) -> &str {
        self.at(self.pos)
    }
    fn offset(&self) -> usize {
        self.toks.get(self.pos).map_or(self.eof, |t| t.start)
    }
    fn err<T>(&self, m: impl Into<String>) -> PResult<T> {
        Err(self.error_here(m))
    }
    fn error_here(&self, message: impl Into<String>) -> Error {
        let end = self.toks.get(self.pos).map_or(self.eof, |token| token.end);
        Error::new(self.offset(), message).with_excerpt(end)
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.peek() == s {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> PResult<()> {
        if self.eat(s) {
            Ok(())
        } else {
            let actual = self.found();
            Err(self
                .error_here(format!("expected `{s}`, found {actual}"))
                .with_expected(format!("`{s}`"), actual))
        }
    }
    fn eat_item_boundary(&mut self) -> bool {
        if is_item_boundary(self.peek()) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect_item_boundary(&mut self) -> PResult<()> {
        if self.eat_item_boundary() {
            Ok(())
        } else {
            let actual = self.found();
            Err(self
                .error_here(format!(
                    "expected newline or `;` between items, found {actual}"
                ))
                .with_expected("newline or `;`", actual))
        }
    }
    fn found(&self) -> String {
        match self.peek() {
            "" => "end of input".into(),
            ITEM_BOUNDARY => "end of layout item".into(),
            text => format!("`{text}`"),
        }
    }
    fn next(&mut self) -> PResult<Token> {
        let t = self
            .toks
            .get(self.pos)
            .cloned()
            .ok_or_else(|| Error::new(self.eof, "expected token, found end of input"))?;
        if t.text == ITEM_BOUNDARY {
            return self.err("expected token, found end of layout item");
        }
        self.pos += 1;
        Ok(t)
    }
    fn ident(&mut self) -> PResult<String> {
        if is_ident(self.peek()) {
            Ok(self.next()?.text)
        } else {
            self.err(format!("expected identifier, found {}", self.found()))
        }
    }
    fn lookup(&self, n: &str) -> Option<Binding> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(n).copied())
            .or_else(|| self.standard.get(n).copied())
            .or_else(|| {
                if n.strip_prefix('.').is_some_and(|x| {
                    is_ident(x) || (!x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
                }) {
                    Some(Binding::Callable(1))
                } else {
                    builtins::prelude_arity(n).map(Binding::Callable)
                }
            })
    }
    fn own_name(&self, n: &str) -> String {
        self.namespace
            .as_ref()
            .map_or_else(|| n.to_owned(), |m| format!("\0{m}:{n}"))
    }
    fn decl_link(&self, n: &str) -> String {
        if self.scopes.len() == 1 {
            self.own_name(n)
        } else {
            n.to_owned()
        }
    }
    fn canonical(&self, n: &str) -> String {
        if self.scopes.iter().skip(1).rev().any(|s| s.contains_key(n)) {
            return n.to_owned();
        }
        if let Some(link) = self.links.get(n) {
            return link.clone();
        }
        if let Some((alias, member)) = n.split_once('.') {
            if let Some(path) = self.aliases.get(alias) {
                let path = if path == "table" { "df" } else { path };
                return format!("{path}.{member}");
            }
        }
        n.to_owned()
    }

    fn scope(&mut self) -> &mut HashMap<String, Binding> {
        self.scopes.last_mut().expect("parser scope")
    }
}
