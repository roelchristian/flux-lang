//! Canonical annotation AST, token normalisation and type grammar.

use super::{is_qualified_ident, PResult, SyntaxPolicy};
pub use crate::core::shape::DimOp;
use crate::lexer::{is_ident, Token};
use crate::Error;
use std::{collections::HashSet, ops::Range};

/// Canonical, syntax-only annotation with a half-open source byte range.
#[derive(Debug, Clone, PartialEq, Hash)]
pub struct TypeAnnotation {
    pub kind: TypeAnnotationKind,
    pub span: Range<usize>,
    source: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypePrimitive {
    N,
    Z,
    Q,
    D,
    R,
    S,
    B,
    C,
    Unit,
    Cx,
}
#[derive(Debug, Clone, PartialEq, Hash)]
pub enum TypeAnnotationKind {
    Primitive(TypePrimitive),
    Named(String),
    NamedApply(String, Vec<TypeAnnotation>),
    ConstructorApply(String, Box<TypeAnnotation>),
    ShapedArray(Box<TypeAnnotation>, Vec<ArrayDimension>),
    Variable(String),
    Hole,
    Optional(Box<TypeAnnotation>),
    Action(Box<TypeAnnotation>),
    EffectAction(ActionEffectRow, Box<TypeAnnotation>),
    EffectComposedAction(ActionEffectRow, Box<TypeAnnotation>),
    ComposedAction(Box<TypeAnnotation>),
    Table(Box<TypeAnnotation>),
    PositionalTable(Vec<TypeAnnotation>),
    Sequence(Box<TypeAnnotation>),
    Tuple(Vec<TypeAnnotation>),
    Dictionary(Box<TypeAnnotation>, Box<TypeAnnotation>),
    Record(Vec<(String, TypeAnnotation)>),
    OpenRecord(Vec<(String, TypeAnnotation)>, String),
    Result(Box<TypeAnnotation>, Box<TypeAnnotation>),
    Function(Vec<TypeAnnotation>, Box<TypeAnnotation>),
}
/// Unelaborated effect-row terms. A variable name is stored without its tilde.
/// Fixed capability names are checked during elaboration, not by the grammar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ActionEffectRow {
    pub capabilities: Vec<String>,
    pub variables: Vec<String>,
}

/// An axis extent, including an optional computed result dimension.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DimOperand {
    Exact(u64),
    Symbol(String),
    Computed(DimOp, Box<DimOperand>, Box<DimOperand>),
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ArrayDimension {
    Exact(u64),
    Symbol(String),
    Computed(DimOp, DimOperand, DimOperand),
    Frame(String),
    Any,
}

impl TypeAnnotation {
    pub(super) fn rebuild(&self, kind: TypeAnnotationKind) -> Self {
        Self {
            kind,
            span: self.span.clone(),
            source: self.source.clone(),
        }
    }

    pub(super) fn unit() -> Self {
        Self {
            kind: TypeAnnotationKind::Primitive(TypePrimitive::Unit),
            span: 0..0,
            source: "()".into(),
        }
    }

    pub(super) fn sequence_of_hole(span: Range<usize>) -> Self {
        let element = Self {
            kind: TypeAnnotationKind::Hole,
            span: span.clone(),
            source: "_".into(),
        };
        Self {
            kind: TypeAnnotationKind::Sequence(Box::new(element)),
            span,
            source: "[_]".into(),
        }
    }

    pub(super) fn stream_of_hole(span: Range<usize>) -> Self {
        let item = Self {
            kind: TypeAnnotationKind::Hole,
            span: span.clone(),
            source: "_".into(),
        };
        Self {
            kind: TypeAnnotationKind::NamedApply(
                crate::core::comprehensio::STREAM_TYPE.into(),
                vec![item],
            ),
            span,
            source: "stream[_]".into(),
        }
    }

    pub(super) fn pair_of_holes(span: Range<usize>) -> Self {
        Self::tuple_of_holes(2, span)
    }

    pub(super) fn tuple_of_holes(width: usize, span: Range<usize>) -> Self {
        let hole = Self {
            kind: TypeAnnotationKind::Hole,
            span: span.clone(),
            source: "_".into(),
        };
        Self {
            kind: TypeAnnotationKind::Tuple(vec![hole; width]),
            span,
            source: format!("({})", vec!["_"; width].join(",")),
        }
    }

    /// Type spelling with normalized token spacing.
    pub fn source(&self) -> &str {
        &self.source
    }
}
impl std::ops::Deref for TypeAnnotation {
    type Target = str;
    fn deref(&self) -> &Self::Target {
        self.source()
    }
}
impl std::fmt::Display for TypeAnnotation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.source())
    }
}

/// Standalone type syntax for static library metadata. Program annotations
/// consume their original tokens directly and retain program-relative spans.
pub fn parse_type_annotation(source: &str) -> PResult<TypeAnnotation> {
    annotation_tokens(&SyntaxPolicy::Canonical.lex(source)?, source.len())
}

/// Parse a standalone type annotation under an explicit syntax policy.
pub fn parse_type_annotation_with_syntax(
    source: &str,
    syntax: SyntaxPolicy,
) -> PResult<TypeAnnotation> {
    syntax.require_canonical(0)?;
    parse_type_annotation(source)
}

/// Shared recognition for annotations, row tails, sum headers and
/// qualifiers. The general lexer still emits the Boolean operator `~` as a
/// separate token and does not invent a notation in value expressions.
pub(super) fn adjacent_type_variable(tokens: &[Token], i: usize, eof: usize) -> PResult<Token> {
    let Some(sign) = tokens.get(i).filter(|t| t.text == "~") else {
        return Err(Error::new(
            tokens.get(i).map_or(eof, |t| t.start),
            "expected a type variable such as `~a`",
        ));
    };
    let Some(name) = tokens
        .get(i + 1)
        .filter(|t| sign.end == t.start && is_ident(&t.text))
    else {
        return Err(Error::new(
            sign.start,
            "write the type variable with adjacent tilde and name, such as `~a`",
        ));
    };
    Ok(Token {
        text: format!("~{}", name.text),
        start: sign.start,
        end: name.end,
    })
}

pub(super) fn annotation_tokens(input: &[Token], end: usize) -> PResult<TypeAnnotation> {
    let mut ts: Vec<Token> = Vec::with_capacity(input.len());
    let mut i = 0;
    while let Some(token) = input.get(i) {
        if token.text == "~" {
            let mut variable = adjacent_type_variable(input, i, end)?;
            i += 2;
            if let Some(dots) = input.get(i..i + 2).filter(|dots| {
                dots[0].text == ".."
                    && dots[1].text == "."
                    && variable.end == dots[0].start
                    && dots[0].end == dots[1].start
            }) {
                variable.text.push_str("...");
                variable.end = dots[1].end;
                i += 2;
            }
            ts.push(variable);
            continue;
        }
        i += 1;
        // Punctuation which is compound in expressions is separate in types.
        let words: &[&str] = match token.text.as_str() {
            "^?" => &["^", "?"],
            ">>" => &[">", ">"],
            "^{" => &["^", "{"],
            "?{" => &["?", "{"],
            ":#" => &[":", "#"],
            _ => &[],
        };
        if words.is_empty() {
            if token.text == "["
                && ts
                    .last()
                    .is_some_and(|t| t.text == "#" && t.end == token.start)
            {
                let t = ts.last_mut().unwrap();
                t.text.push('[');
                t.end = token.end;
            } else {
                ts.push(token.clone());
            }
        } else {
            let mut start = token.start;
            for &word in words {
                ts.push(Token {
                    text: word.to_owned(),
                    start,
                    end: start + word.len(),
                });
                start += word.len();
            }
        }
    }
    let mut p = AnnotationParser {
        t: &ts,
        i: 0,
        eof: end,
        depth: 0,
    };
    let ty = p.arrow(&[])?;
    if p.i != ts.len() {
        return p.err("trailing type annotation tokens");
    }
    Ok(ty)
}

struct AnnotationParser<'a> {
    t: &'a [Token],
    i: usize,
    eof: usize,
    depth: usize,
}
impl AnnotationParser<'_> {
    fn peek(&self) -> &str {
        self.t.get(self.i).map_or("", |t| t.text.as_str())
    }
    fn err<T>(&self, m: impl Into<String>) -> PResult<T> {
        Err(Error::new(
            self.t.get(self.i).map_or(self.eof, |t| t.start),
            m,
        ))
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.peek() == s {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> PResult<()> {
        if self.eat(s) {
            Ok(())
        } else {
            self.err(format!("expected `{s}` in type annotation"))
        }
    }
    fn node(&self, start: usize, kind: TypeAnnotationKind) -> TypeAnnotation {
        let ts = &self.t[start..self.i];
        TypeAnnotation {
            kind,
            span: ts[0].start..ts[ts.len() - 1].end,
            source: ts
                .iter()
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        }
    }
    fn dimension_operand(
        &mut self,
        depth: usize,
        budget: &mut crate::core::shape::DimensionBudget,
    ) -> PResult<DimOperand> {
        if !budget.admit(depth) {
            return self.err(crate::core::shape::dimension_limit_message());
        }
        if self.eat("(") {
            let op = match self.peek() {
                "+" => DimOp::Add,
                "*" => DimOp::Multiply,
                _ => return self.err("computed dimensions require `+` or `*`"),
            };
            self.i += 1;
            let left = self.dimension_operand(depth + 1, budget)?;
            let right = self.dimension_operand(depth + 1, budget)?;
            self.expect(")")?;
            return Ok(DimOperand::Computed(op, Box::new(left), Box::new(right)));
        }
        let word = self.peek();
        let operand = if word.strip_prefix('~').is_some_and(is_ident) {
            DimOperand::Symbol(word.to_owned())
        } else if !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit()) {
            DimOperand::Exact(word.parse().map_err(|_| {
                Error::new(
                    self.t[self.i].start,
                    "array dimension exceeds 64-bit natural range",
                )
            })?)
        } else {
            return self.err("expected a natural dimension or dimension variable");
        };
        self.i += 1;
        Ok(operand)
    }

    fn array_dimension(&mut self) -> PResult<ArrayDimension> {
        if self.eat("_") {
            return Ok(ArrayDimension::Any);
        }
        if let Some(frame) = self
            .peek()
            .strip_suffix("...")
            .filter(|name| name.strip_prefix('~').is_some_and(is_ident))
        {
            let name = frame.to_owned();
            self.i += 1;
            return Ok(ArrayDimension::Frame(name));
        }
        let mut budget = crate::core::shape::DimensionBudget::new();
        Ok(match self.dimension_operand(0, &mut budget)? {
            DimOperand::Exact(n) => ArrayDimension::Exact(n),
            DimOperand::Symbol(name) => ArrayDimension::Symbol(name),
            DimOperand::Computed(op, left, right) => ArrayDimension::Computed(op, *left, *right),
        })
    }
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        if self.depth >= 128 {
            return self.err("type annotation depth limit exceeded");
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }
    fn arrow(&mut self, ends: &[&str]) -> PResult<TypeAnnotation> {
        self.nested(|p| {
            let start = p.i;
            let mut args = vec![p.result()?];
            while !p.peek().is_empty() && !ends.contains(&p.peek()) {
                if p.eat("->") {
                    let rhs = p.arrow(ends)?;
                    return Ok(p.node(start, TypeAnnotationKind::Function(args, Box::new(rhs))));
                }
                args.push(p.result()?);
            }
            if args.len() == 1 {
                Ok(args.remove(0))
            } else {
                p.err("multiple type components need an arrow")
            }
        })
    }
    fn result(&mut self) -> PResult<TypeAnnotation> {
        let start = self.i;
        let lhs = self.atom()?;
        if !self.eat("^") {
            return Ok(lhs);
        }
        let rhs = self.atom()?;
        if self.peek() == "^" {
            return self.err("result caret chains need explicit parentheses");
        }
        Ok(self.node(
            start,
            TypeAnnotationKind::Result(Box::new(lhs), Box::new(rhs)),
        ))
    }
    fn effect_row(&mut self) -> PResult<ActionEffectRow> {
        let mut row = ActionEffectRow::default();
        let mut seen = HashSet::new();
        while self.peek() != "}" {
            let term = self.peek();
            let (terms, name, duplicate) = match term.strip_prefix('~') {
                Some(name) if is_ident(name) => (
                    &mut row.variables,
                    name,
                    "duplicate row variable in action effect annotation",
                ),
                None if is_ident(term) => (
                    &mut row.capabilities,
                    term,
                    "duplicate host capability in action annotation",
                ),
                _ => {
                    return self
                        .err("expected a host capability name or action effect row variable")
                }
            };
            if !seen.insert(term.to_owned()) {
                return self.err(duplicate);
            }
            terms.push(name.to_owned());
            self.i += 1;
            if self.peek() == "}" {
                break;
            }
            self.expect(",")?;
            if self.peek() == "}" {
                return self
                    .err("expected a host capability or action effect row variable after comma");
            }
        }
        self.expect("}")?;
        Ok(row)
    }

    fn composed_payload(&mut self) -> PResult<Box<TypeAnnotation>> {
        let inner = self.arrow(&[">"])?;
        if !matches!(
            inner.kind,
            TypeAnnotationKind::Optional(_) | TypeAnnotationKind::Result(_, _)
        ) {
            return self.err("composed action type requires an Optional or Result payload");
        }
        self.expect(">")?;
        Ok(Box::new(inner))
    }

    fn array_shape(&mut self) -> PResult<Vec<ArrayDimension>> {
        let mut dims = Vec::new();
        while !self.eat("]") {
            let frame = matches!(dims.first(), Some(ArrayDimension::Frame(_)));
            if dims.len() - usize::from(frame) == crate::core::shape::MAX_RANK {
                return self.err("array shape rank exceeds 16");
            }
            let axis = self.array_dimension()?;
            if matches!(axis, ArrayDimension::Frame(_)) && !dims.is_empty() {
                return self.err("a variadic array frame must be the first shape component");
            }
            dims.push(axis);
        }
        Ok(dims)
    }

    fn atom(&mut self) -> PResult<TypeAnnotation> {
        self.nested(Self::atom_impl)
    }
    fn atom_impl(&mut self) -> PResult<TypeAnnotation> {
        use TypeAnnotationKind::*;
        let start = self.i;
        let token = self.peek().to_owned();
        if token.is_empty() {
            return self.err("expected a type");
        }
        self.i += 1;
        let kind = match token.as_str() {
            "n" => Primitive(TypePrimitive::N),
            "z" => Primitive(TypePrimitive::Z),
            "q" => Primitive(TypePrimitive::Q),
            "d" => Primitive(TypePrimitive::D),
            "r" => Primitive(TypePrimitive::R),
            "s" => Primitive(TypePrimitive::S),
            "b" => Primitive(TypePrimitive::B),
            "c" => Primitive(TypePrimitive::C),
            "cx" => Primitive(TypePrimitive::Cx),
            "_" => Hole,
            "?" => Optional(Box::new(self.atom()?)),
            "!" if self.peek() == "{" => {
                return self.err("write an attached effect annotation, such as !{file_read}");
            }
            "!{" => {
                let row = self.effect_row()?;
                if self.eat("<") {
                    EffectComposedAction(row, self.composed_payload()?)
                } else {
                    EffectAction(row, Box::new(self.atom()?))
                }
            }
            "!" => Action(Box::new(self.atom()?)),
            "!<" => ComposedAction(self.composed_payload()?),
            "#" => Table(Box::new(self.atom()?)),
            "[" => {
                let v = self.arrow(&["]"])?;
                self.expect("]")?;
                Sequence(Box::new(v))
            }
            "[|" => {
                let payload = Box::new(self.arrow(&["|", "]"])?);
                if self.eat("|") {
                    ShapedArray(payload, self.array_shape()?)
                } else {
                    self.expect("]")?;
                    NamedApply("array".into(), vec![*payload])
                }
            }
            "#[" => {
                let mut fields = Vec::new();
                while !self.eat("]") {
                    fields.push(self.result()?);
                    self.eat(",");
                }
                PositionalTable(fields)
            }
            "(" => {
                if self.eat(")") {
                    Primitive(TypePrimitive::Unit)
                } else {
                    let first = self.arrow(&[",", ")"])?;
                    if self.eat(")") {
                        return Ok(self.node(start, first.kind));
                    }
                    self.expect(",")?;
                    let mut fields = vec![first];
                    loop {
                        fields.push(self.arrow(&[",", ")"])?);
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.expect(")")?;
                    Tuple(fields)
                }
            }
            "{" => {
                let k = self.arrow(&[":"])?;
                self.expect(":")?;
                let v = self.arrow(&["}"])?;
                self.expect("}")?;
                Dictionary(Box::new(k), Box::new(v))
            }
            ".{" => {
                let mut fields = Vec::new();
                let mut seen = HashSet::new();
                loop {
                    if self.eat("}") {
                        break Record(fields);
                    }
                    if self.eat("|") {
                        let row = self.peek().to_owned();
                        if !row.strip_prefix('~').is_some_and(is_ident) {
                            return self.err("expected a row type variable such as `~r` after `|`");
                        }
                        self.i += 1;
                        self.expect("}")?;
                        break OpenRecord(fields, row);
                    }
                    let name = self.peek().to_owned();
                    if !is_ident(&name) {
                        return self.err("expected field name in structural record type");
                    }
                    if !seen.insert(name.clone()) {
                        return self.err(format!("duplicate field {name}"));
                    }
                    self.i += 1;
                    self.expect(":")?;
                    let value = self.arrow(&[",", ";", "}", "|"])?;
                    fields.push((name, value));
                    if !(self.peek() == "}" || self.eat(",") || self.eat(";")) {
                        return self.err("expected `,` or `}` after a structural record field");
                    }
                }
            }
            name if name.strip_prefix('~').is_some_and(is_ident) => {
                if self.peek() == "[" && self.t[start].end == self.t[self.i].start {
                    self.i += 1;
                    if self.peek() == "]" {
                        return self
                            .err("a constructor variable expects exactly one type argument");
                    }
                    let payload = self.arrow(&[",", "]"])?;
                    if self.peek() == "," {
                        return self
                            .err("a constructor variable expects exactly one type argument");
                    }
                    self.expect("]")?;
                    ConstructorApply(name.to_owned(), Box::new(payload))
                } else {
                    Variable(name.to_owned())
                }
            }
            name if is_ident(name) || is_qualified_ident(name) => {
                if self.peek() == "[" && self.t[start].end == self.t[self.i].start {
                    self.i += 1;
                    let ends: &[&str] = if name == "array" {
                        &[",", "|", ";", "]"]
                    } else {
                        &[",", "]"]
                    };
                    let first = self.arrow(ends)?;
                    if name == "array" && (self.eat("|") || self.eat(";")) {
                        let dims = self.array_shape()?;
                        return Ok(self.node(start, ShapedArray(Box::new(first), dims)));
                    }
                    let mut args = vec![first];
                    while self.eat(",") {
                        args.push(self.arrow(&[",", "]"])?);
                    }
                    self.expect("]")?;
                    NamedApply(name.to_owned(), args)
                } else {
                    Named(name.to_owned())
                }
            }
            _ => {
                self.i = start;
                return self.err(format!("unexpected token `{token}` in type annotation"));
            }
        };
        Ok(self.node(start, kind))
    }
}

// Post-order traversal mirrors the parser's expression completion order.
// These entries are owned by Program, so cloning/moving it does not move or
// invalidate any pointer keys. A later resolver associates current AST nodes.
pub(super) fn split_callable_annotation(
    signature: TypeAnnotation,
    arity: usize,
) -> PResult<(Vec<Option<TypeAnnotation>>, TypeAnnotation)> {
    fn complete(ty: &TypeAnnotation) -> bool {
        use TypeAnnotationKind::*;
        match &ty.kind {
            Hole => false,
            Optional(t)
            | Action(t)
            | EffectAction(_, t)
            | EffectComposedAction(_, t)
            | ComposedAction(t)
            | Table(t)
            | Sequence(t)
            | ShapedArray(t, _)
            | ConstructorApply(_, t) => complete(t),
            NamedApply(_, ts) | Tuple(ts) | PositionalTable(ts) => ts.iter().all(complete),
            Dictionary(a, b) | Result(a, b) => complete(a) && complete(b),
            Record(fields) | OpenRecord(fields, _) => fields.iter().all(|(_, t)| complete(t)),
            Function(args, ret) => args.iter().all(complete) && complete(ret),
            Named(_) | Variable(_) | Primitive(_) => true,
        }
    }
    if !complete(&signature) {
        return Err(Error::new(
            signature.span.start,
            "callable arity declaration requires a complete type; `_` is not allowed",
        ));
    }
    let start = signature.span.start;
    let mut params = Vec::with_capacity(arity);
    let mut tail = signature;
    while params.len() < arity {
        let TypeAnnotationKind::Function(mut args, out) = tail.kind else {
            return Err(Error::new(start, format!("callable arity /{arity} requires a type with at least {arity} argument domains")));
        };
        let take = (arity - params.len()).min(args.len());
        params.extend(args.drain(..take).map(Some));
        tail = if args.is_empty() {
            *out
        } else {
            let mut source = args
                .iter()
                .map(TypeAnnotation::source)
                .collect::<Vec<_>>()
                .join(" ");
            source.push_str(" -> ");
            source.push_str(out.source());
            TypeAnnotation {
                span: args[0].span.start..tail.span.end,
                kind: TypeAnnotationKind::Function(args, out),
                source,
            }
        };
    }
    Ok((params, tail))
}
