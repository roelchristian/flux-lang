//! Strict prefix parser and its stable public syntax API.
use crate::builtins;
use crate::layout::{is_item_boundary, ITEM_BOUNDARY};
use crate::lexer::{is_ident, lex, lex_historical, Delimiter, Token};
pub use crate::Error;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
};

mod annotation;
mod ast;
mod axes;
mod blocks;
mod combinators;
mod comprehensions;
mod contractions;
mod declarations;
mod dense_literals;
mod derivations;
mod destructuring;
mod expressions;
pub(crate) mod keys;
mod lookahead;
mod operator_form;
pub(crate) use derivations::{applicatio_migration_derivative_edge, seeded_derivation_pair};
pub(crate) use operator_form::attached_operator_edge;
mod origins;
mod patterns;
mod pipelines;
mod products;
mod program;
mod structural;
pub(crate) use structural::{
    is_same_key_scope, projection_bundle_close, update_builtin as structural_update_builtin,
};
mod tacit;
#[cfg(test)]
mod tests;
mod text_templates;
mod type_aliases;

pub use annotation::{
    parse_type_annotation, parse_type_annotation_with_syntax, ActionEffectRow, ArrayDimension,
    DimOp, DimOperand, TypeAnnotation, TypeAnnotationKind, TypePrimitive,
};
pub(crate) use ast::ContextDecl;
pub use ast::{
    Expr, FormattingApplication, ImportDecl, ImportedModule, LegacyScope, MatchCase, MatchPattern,
    MatchPatternKind, MemberKind, ModuleMember, Program, RecoveryCase, RecoveryPattern, Stmt,
    SyntaxId, Variant,
};
pub(crate) use combinators::{
    combinator_operands, is_context_composition, shape_combinator, ShapeCombinator,
};
use origins::{originated, Origin};
pub use program::{
    discover_imports, discover_imports_with_syntax, parse, parse_module, parse_module_with_syntax,
    parse_with_layout, parse_with_layout_and_syntax, parse_with_syntax,
};
pub(crate) use program::{
    parse_for_format_with_profile, standard_owners, MigrationProfile, ModuleSyntax,
};

/// Explicit opt-in for historical compiler and runtime fixtures.
#[cfg(test)]
pub(crate) fn parse_historical(source: &str) -> PResult<Program> {
    ModuleSyntax::new(source, 0, SyntaxPolicy::Historical)?.parse(None, &[], false)
}
pub(crate) use tacit::is_capture;

/// Surface syntax selector retained for transition callers. Ordinary entry
/// points admit only canonical source; migrate older files before use.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SyntaxPolicy {
    Historical,
    #[default]
    Canonical,
}

impl SyntaxPolicy {
    /// Admit canonical tokens with original byte spans.
    pub fn lex(self, source: &str) -> PResult<Vec<Token>> {
        self.require_canonical(0)?;
        self.lex_for_profile(source)
    }

    pub(crate) fn require_canonical(self, at: usize) -> PResult<()> {
        if self == Self::Canonical {
            Ok(())
        } else {
            Err(
                Error::new(at, "historical syntax is only available through migration")
                    .with_help("run `flux migrate --from VERSION --to current FILE` before parsing or executing this source"),
            )
        }
    }

    pub(crate) fn lex_for_profile(self, source: &str) -> PResult<Vec<Token>> {
        match self {
            Self::Historical => lex_historical(source),
            Self::Canonical => canonical_tokens(lex(source)?, true, true, true),
        }
    }
}

fn canonical_tokens(
    tokens: Vec<Token>,
    signa: bool,
    comprehensions: bool,
    economia: bool,
) -> PResult<Vec<Token>> {
    let stages = if comprehensions && tokens.iter().any(|token| token.text == ";") {
        crate::lexer::stage_separators(&tokens, true, economia)
    } else {
        HashSet::new()
    };
    for token in &tokens {
        if token.text == ";" && !stages.contains(&token.start) {
            return Err(Error::new(
                token.start,
                "`;` is reserved in Ordo outside comprehension stages or compact pipelines; use a newline between items, a comma in compact data, or `|` before array dimensions",
            )
            .with_excerpt(token.end));
        }
        if signa && token.text.starts_with("@>") && token.text.len() == 3 {
            if let Some(replacement) = builtins::historical_modifier_replacement(&token.text) {
                return Err(Error::new(
                    token.start,
                    format!(
                        "legacy modifier `{}`; write `{replacement}` in Signa",
                        token.text
                    ),
                )
                .with_excerpt(token.end)
                .with_help("run `flux migrate FILE` before using this legacy modifier"));
            }
        }
    }
    Ok(tokens)
}

type PResult<T> = Result<T, Error>;
#[derive(Copy, Clone, Debug)]
enum Binding {
    Callable(usize, u64),
    Constructor(usize),
    Value,
    Record,
}

impl Binding {
    fn direct(arity: usize) -> Self {
        Self::Callable(arity, 0)
    }

    fn callback_arity(self, index: usize) -> Option<usize> {
        match self {
            Self::Callable(arity, callbacks)
                if index < arity && index < u64::BITS as usize && callbacks & (1 << index) != 0 =>
            {
                Some(1)
            }
            _ => None,
        }
    }
}

type Prelude = (
    HashMap<String, Binding>,
    HashSet<String>,
    tacit::PendingArities,
);
struct Parser {
    grammar: MigrationProfile,
    migration_trace: Option<Box<ast::MigrationTrace>>,
    toks: Vec<Token>,
    group_ends: Vec<usize>,
    pos: usize,
    eof: usize,
    scopes: Vec<HashMap<String, Binding>>,
    type_scopes: Vec<HashMap<String, String>>,
    type_aliases: type_aliases::Aliases,
    native_type_names: HashSet<String>,
    source_interfaces: Vec<ImportedModule>,
    links: HashMap<String, String>,
    namespace: Option<String>,
    standard: HashMap<String, Binding>,
    aliases: HashMap<String, String>,
    depth: usize,
    capture_depth: usize,
    constraints: BTreeMap<usize, Vec<(String, String)>>,
    frame_broadcasts: BTreeMap<usize, [String; 3]>,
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
    needs_continuation_with_syntax(source, SyntaxPolicy::default())
}

/// Transition alias for `needs_continuation`; Historical is not admitted.
pub fn needs_continuation_with_syntax(source: &str, syntax: SyntaxPolicy) -> bool {
    let tokens = match syntax.lex(source) {
        Ok(tokens) => tokens,
        Err(error) => {
            return error.message == crate::lexer::UNTERMINATED_MULTILINE_LITERAL
                || error.message == crate::lexer::UNTERMINATED_MULTILINE_COMMENT
                || super::text_template::is_unterminated_multiline(&error);
        }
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
    !stack.is_empty() || crate::layout::needs_continuation(source, &tokens, syntax)
}

// Lowered binders cannot collide with a bare identifier, module link or
// pipeline binding. Every synthetic lambda owns its own resolver scope.
const DIRECT_ARITY_LIMIT: usize = crate::core::applicatio::MAX_DIRECT_WIDTH;
// One slot in the generated application bundle is occupied by the callback.
const APPLICATIVE_LIFT_LIMIT: usize = DIRECT_ARITY_LIMIT - 1;

/// Virtual layout token selecting the pattern clause grammar.
pub(crate) const CLAUSAL_BODY: &str = "\0clausal-body";

const APPLICATIVE_LIFT_BINDING_PREFIX: &str = "\0applicative.";

pub(crate) fn is_applicative_lift_bundle(expr: &Expr) -> bool {
    matches!(expr, Expr::Lambda(params, _) if params.first()
        .is_some_and(|param| param.starts_with(APPLICATIVE_LIFT_BINDING_PREFIX)))
}

fn lower_counted_tuple(
    form: crate::core::applicatio::ApplicationForm,
    operands: &mut Vec<Expr>,
    origins: &mut Vec<Origin>,
) -> Expr {
    lower_counted_tuple_at(form, operands, None, origins)
}

fn lower_counted_tuple_at(
    form: crate::core::applicatio::ApplicationForm,
    operands: &mut Vec<Expr>,
    tuple_span: Option<std::ops::Range<usize>>,
    origins: &mut Vec<Origin>,
) -> Expr {
    let arguments = operands.split_off(1);
    operands.push(originated(Expr::Tuple(arguments), tuple_span, origins));
    use crate::core::applicatio::{ApplicationForm, ALIGNED_MAP, CARTESIAN_MAP};
    let name = match form {
        ApplicationForm::Direct => "@@",
        ApplicationForm::Aligned => ALIGNED_MAP,
        ApplicationForm::Cartesian => CARTESIAN_MAP,
        _ => unreachable!("only tuple-backed application forms lower here"),
    };
    Expr::Call(name.into(), std::mem::take(operands))
}

// Bind authored operands exactly once, in function-first source order,
// before any callback can run. The generated body then uses the existing
// first-class contextual map/apply machinery (including checked evidence).
fn lower_applicative_lift(
    operands: Vec<Expr>,
    operand_origins: Vec<Origin>,
    span: std::ops::Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    let params = (0..operands.len())
        .map(|i| format!("{APPLICATIVE_LIFT_BINDING_PREFIX}{}.{}", span.start, i))
        .collect::<Vec<_>>();
    let mut names = params.iter().map(|s| Expr::Name(s.clone()));
    let callback = originated(names.next().expect("callback"), None, origins);
    let source = originated(names.next().expect("first context"), None, origins);
    let mut body = originated(
        Expr::Call("@:".into(), vec![callback, source]),
        Some(span.clone()),
        origins,
    );
    for next in names {
        let next = originated(next, None, origins);
        body = originated(
            Expr::Call("@::".into(), vec![body, next]),
            Some(span.clone()),
            origins,
        );
    }
    let function = originated(Expr::Lambda(params, Box::new(body)), None, origins);
    origins.extend(operand_origins);
    let bundle = originated(Expr::Tuple(operands), None, origins);
    Expr::Call("@@".into(), vec![function, bundle])
}

impl Parser {
    fn surface_syntax(&self) -> SyntaxPolicy {
        self.grammar.surface_syntax()
    }

    fn infers_tacit_inputs(&self) -> bool {
        self.grammar.infers_tacit_inputs()
    }

    fn uses_current_morphology(&self) -> bool {
        matches!(
            self.grammar,
            MigrationProfile::Current
                | MigrationProfile::PreConcordiaIV
                | MigrationProfile::PreApplicatio
                | MigrationProfile::PreEconomia
        )
    }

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
            let expected = if self.surface_syntax() == SyntaxPolicy::Canonical {
                "newline"
            } else {
                "newline or `;`"
            };
            Err(self
                .error_here(format!("expected {expected} between items, found {actual}"))
                .with_expected(expected, actual))
        }
    }
    /// The same lowered token is accepted when virtual or when a caller
    /// explicitly requests compatibility. Historical formatting/migration
    /// retains a trace of genuine computational openers, not data braces.
    fn computational_opener(&mut self, opener: &Token, replacement: &'static str) -> PResult<()> {
        self.computational_span(opener.start..opener.end, replacement)
    }

    fn computational_span(&mut self, span: Range<usize>, replacement: &'static str) -> PResult<()> {
        self.computational_scope(span.start, span, replacement)
    }

    fn computational_scope(
        &mut self,
        expression_start: usize,
        span: Range<usize>,
        replacement: &'static str,
    ) -> PResult<()> {
        if span.is_empty() {
            return Ok(());
        }
        if self.surface_syntax() == SyntaxPolicy::Canonical {
            return Err(Error::new(
                span.start,
                format!("legacy computational braces; write `{replacement}` with an indented body"),
            )
            .with_excerpt(span.end));
        }
        if let Some(trace) = &mut self.migration_trace {
            trace.scopes.push(LegacyScope {
                opener: span,
                expression_start,
                replacement,
            });
        }
        Ok(())
    }

    fn expect_computational_brace(&mut self, expression_start: usize) -> PResult<()> {
        self.expect("{")?;
        let brace = &self.toks[self.pos - 1];
        self.computational_scope(expression_start, brace.start..brace.end, "=>")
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
    fn callable_name(&mut self) -> PResult<String> {
        if self.surface_syntax() == SyntaxPolicy::Canonical
            && self.peek() == crate::lexer::NOTATIO_SYMBOL
        {
            return Ok(self.next()?.text);
        }
        self.ident()
    }

    fn ident(&mut self) -> PResult<String> {
        if is_ident(self.peek()) {
            Ok(self.next()?.text)
        } else {
            self.err(format!("expected identifier, found {}", self.found()))
        }
    }
    fn scoped_binding(&self, n: &str) -> Option<Binding> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(n).copied())
            .or_else(|| self.standard.get(n).copied())
    }

    fn prelude_binding(n: &str) -> Option<Binding> {
        if structural::selector(n) || structural::optional_path(n) {
            Some(Binding::direct(1))
        } else {
            builtins::prelude_arity(n).map(Binding::direct)
        }
    }

    fn ordinary_callback_slots(
        &self,
        head: &str,
        binding: Option<Binding>,
    ) -> impl Fn(usize) -> Option<usize> + use<> {
        let operation = self.tacit_operation(head);
        let direct_application = self.grammar.applicatio() && matches!(head, "@" | "@@");
        move |index| {
            binding.and_then(|b| b.callback_arity(index)).or_else(|| {
                let builtin = operation?;
                if direct_application {
                    builtin.tacit_operands().callback_arity(index)
                } else {
                    builtin.ordinary_callback_arity(index)
                }
            })
        }
    }

    fn tacit_callback_slots(
        &self,
        head: &str,
        binding: Option<Binding>,
    ) -> (impl Fn(usize) -> Option<usize> + use<>, bool) {
        let native = if matches!(binding, Some(Binding::Callable(..))) {
            self.tacit_operation(head)
        } else {
            None
        };
        let roles = native.map_or_else(Default::default, builtins::Builtin::tacit_operands);
        (
            move |index| {
                binding
                    .and_then(|b| b.callback_arity(index))
                    .or_else(|| roles.callback_arity(index))
            },
            roles.implicit_unary_source,
        )
    }

    fn lookup(&self, n: &str) -> Option<Binding> {
        self.scoped_binding(n).or_else(|| Self::prelude_binding(n))
    }

    /// These spellings are errors only when they would be resolved as a
    /// compatibility builtin. Declaration names, local shadows, type
    /// punctuation and qualified library members keep their meaning.
    fn expression_binding(&self, token: &Token) -> PResult<Option<Binding>> {
        if let Some(binding) = self.scoped_binding(&token.text) {
            return Ok(Some(binding));
        }
        if self.surface_syntax() == SyntaxPolicy::Canonical {
            if let Some(replacement) = builtins::concordia_replacement(&token.text) {
                let error = Error::new(
                    token.start,
                    format!(
                        "legacy builtin `{}`; write `{replacement}` in Ordo",
                        token.text
                    ),
                )
                .with_excerpt(token.end);
                return Err(if replacement == "math.sqrt" {
                    error.with_help("import the Math namespace before calling its square root")
                } else {
                    error
                });
            }
        }
        Ok(Self::prelude_binding(&token.text))
    }

    fn admit_tacit_hook(&self, token: &Token) -> PResult<()> {
        if self.surface_syntax() == SyntaxPolicy::Canonical && token.text == "@?" {
            return Err(Error::new(
                token.start,
                "legacy tacit hook `@?`; write the identity branch explicitly in Ordo",
            )
            .with_excerpt(token.end)
            .with_help(
                "use a direct prefix call with `.` as its first branch, or an explicit fork",
            ));
        }
        Ok(())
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
