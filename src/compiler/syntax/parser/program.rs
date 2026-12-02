//! Parser entry points, module interfaces and whole-program assembly.

use super::ast::ContextDecl;
use super::{
    Binding, Expr, ImportDecl, ImportedModule, MemberKind, ModuleMember, PResult, Parser, Program,
    Stmt, SyntaxPolicy,
};
use crate::core::operation::ContextMethod;
use crate::{
    builtins, layout,
    lexer::{decode_literal, is_ident, is_ordinary_string_literal},
    standard_errors, Error,
};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Module-local syntax read before the loader resolves imported arities.
/// Both discovery and parsing consume the same normalized token stream.
pub(crate) struct ModuleSyntax(Parser);

/// Private readers for migration input. A profile selects punctuation,
/// canonical diagnostics and arity together instead of mixing switches.
#[derive(Clone, Copy)]
pub(crate) enum MigrationProfile {
    Concordia,
    Ordo,
    ViciniaOldArity,
    Vicinia,
    PreTextus,
    PreNumerus,
    PreBrevitas { comprehensions: bool },
    PreMorphology,
    PreConcordiaIV,
    PreApplicatio,
    PreEconomia,
    Current,
}

impl MigrationProfile {
    pub(super) fn surface_syntax(self) -> SyntaxPolicy {
        if matches!(self, Self::Concordia) {
            SyntaxPolicy::Historical
        } else {
            SyntaxPolicy::Canonical
        }
    }

    pub(super) fn infers_tacit_inputs(self) -> bool {
        !matches!(
            self,
            Self::Concordia | Self::Ordo | Self::ViciniaOldArity | Self::PreNumerus
        )
    }

    pub(super) fn applicatio(self) -> bool {
        matches!(self, Self::Current | Self::PreEconomia)
    }

    pub(super) fn economia(self) -> bool {
        matches!(self, Self::Current)
    }

    pub(crate) fn block_comments(self) -> bool {
        matches!(
            self,
            Self::Current | Self::PreApplicatio | Self::PreEconomia
        )
    }

    pub(crate) fn lex(self, source: &str) -> PResult<Vec<crate::lexer::Token>> {
        let (tokens, signa) = match self {
            Self::Concordia => return crate::lexer::lex_historical(source),
            Self::Current => return SyntaxPolicy::Canonical.lex_for_profile(source),
            Self::PreEconomia => {
                return super::canonical_tokens(
                    crate::lexer::lex_pre_economia(source)?,
                    true,
                    true,
                    false,
                )
            }
            Self::PreApplicatio => {
                return super::canonical_tokens(
                    crate::lexer::lex_pre_applicatio(source)?,
                    true,
                    true,
                    false,
                )
            }
            Self::PreConcordiaIV => {
                return super::canonical_tokens(
                    crate::lexer::lex_pre_comments(source)?,
                    true,
                    true,
                    false,
                )
            }
            Self::PreMorphology => {
                return super::canonical_tokens(
                    crate::lexer::lex_pre_morphology(source)?,
                    true,
                    true,
                    false,
                );
            }
            Self::PreBrevitas { comprehensions } => {
                return super::canonical_tokens(
                    crate::lexer::lex_pre_brevitas(source)?,
                    true,
                    comprehensions,
                    false,
                );
            }
            Self::Ordo => (crate::lexer::lex_ordo(source)?, false),
            Self::Vicinia | Self::ViciniaOldArity => (crate::lexer::lex_vicinia(source)?, true),
            Self::PreTextus | Self::PreNumerus => (crate::lexer::lex_pre_textus(source)?, true),
        };
        super::canonical_tokens(tokens, signa, false, false)
    }
}

impl ModuleSyntax {
    pub(crate) fn empty(syntax: SyntaxPolicy) -> Self {
        Self::empty_with_grammar(match syntax {
            SyntaxPolicy::Canonical => MigrationProfile::Current,
            SyntaxPolicy::Historical => MigrationProfile::Concordia,
        })
    }

    fn empty_with_grammar(grammar: MigrationProfile) -> Self {
        Self(Parser {
            grammar,
            migration_trace: None,
            toks: Vec::new(),
            group_ends: Vec::new(),
            pos: 0,
            eof: 0,
            scopes: Vec::new(),
            type_scopes: Vec::new(),
            type_aliases: super::type_aliases::Aliases::default(),
            standard: standard_errors::variants("ioerr")
                .iter()
                .map(|v| (v.name.to_owned(), Binding::Constructor(v.payload.len())))
                .collect(),
            native_type_names: HashSet::from(["ioerr".to_owned(), "array".to_owned()]),
            aliases: HashMap::new(),
            source_interfaces: Vec::new(),
            links: HashMap::new(),
            namespace: None,
            depth: 0,
            capture_depth: 0,
            constraints: BTreeMap::new(),
            frame_broadcasts: BTreeMap::new(),
            origins: Vec::new(),
            formatting_applications: None,
        })
    }

    pub(crate) fn new(source: &str, base: usize, policy: SyntaxPolicy) -> PResult<Self> {
        let mut syntax = Self::empty(policy);
        syntax.append(source, base)?;
        Ok(syntax)
    }

    pub(crate) fn migration(source: &str, base: usize, profile: MigrationProfile) -> PResult<Self> {
        let mut syntax = Self::empty_with_grammar(profile);
        syntax.append(source, base)?;
        Ok(syntax)
    }

    /// Each submitted source part closes its layout at its own EOF. A later
    /// REPL fragment cannot accidentally extend an earlier offside region.
    pub(crate) fn append(&mut self, source: &str, base: usize) -> PResult<()> {
        let eof = Self::source_end(source.len(), base)?;
        let tokens =
            Self::normalize(source, self.0.grammar).map_err(|error| error.offset_by(base))?;
        self.append_rebased(tokens, base, eof);
        Ok(())
    }

    pub(crate) fn normalize(
        source: &str,
        grammar: MigrationProfile,
    ) -> PResult<Vec<crate::lexer::Token>> {
        let tokens = grammar.lex(source)?;
        layout::translate_with_syntax(source, tokens, grammar.surface_syntax())
    }

    /// Normalized tokens are relative to an independent fragment. Global
    /// source bases belong to the current graph, not to a cached fragment.
    pub(crate) fn append_normalized(
        &mut self,
        tokens: Vec<crate::lexer::Token>,
        source_len: usize,
        base: usize,
    ) -> PResult<()> {
        let eof = Self::source_end(source_len, base)?;
        self.append_rebased(tokens, base, eof);
        Ok(())
    }

    fn source_end(source_len: usize, base: usize) -> PResult<usize> {
        source_len
            .checked_add(base)
            .ok_or_else(|| Error::new(base, "source location exceeds addressable size"))
    }

    fn append_rebased(&mut self, mut tokens: Vec<crate::lexer::Token>, base: usize, eof: usize) {
        for token in &mut tokens {
            token.start += base;
            token.end += base;
        }
        self.0.toks.append(&mut tokens);
        self.0.eof = eof;
    }

    pub(crate) fn parse(
        self,
        namespace: Option<&str>,
        imports: &[ImportedModule],
        formatting: bool,
    ) -> PResult<Program> {
        let mut p = self.0;
        p.namespace = namespace.map(str::to_owned);
        p.source_interfaces = imports.to_vec();
        p.formatting_applications = formatting.then(Vec::new);
        if formatting && !matches!(p.grammar, MigrationProfile::Current) {
            p.migration_trace = Some(Box::default());
        }
        p.index_groups();
        p.program()
    }

    pub(crate) fn imports(&mut self) -> PResult<Vec<ImportDecl>> {
        self.0.discover_imports()
    }
}

/// Parse an independently scoped module, with globally rebased locations.
pub fn parse_module(
    source: &str,
    base: usize,
    namespace: Option<&str>,
    imports: &[ImportedModule],
) -> PResult<Program> {
    ModuleSyntax::new(source, base, SyntaxPolicy::Canonical)?.parse(namespace, imports, false)
}

/// Parse a module with an explicit policy and globally rebased locations.
pub fn parse_module_with_syntax(
    source: &str,
    base: usize,
    namespace: Option<&str>,
    imports: &[ImportedModule],
    syntax: SyntaxPolicy,
) -> PResult<Program> {
    syntax.require_canonical(base)?;
    parse_module(source, base, namespace, imports)
}

/// Like `parse`, collecting original call ranges for source formatting.
pub fn parse_with_layout(source: &str) -> PResult<Program> {
    parse_for_format_with_profile(source, SyntaxPolicy::Canonical)
}

pub(crate) fn parse_for_format_with_profile(
    source: &str,
    syntax: SyntaxPolicy,
) -> PResult<Program> {
    ModuleSyntax::new(source, 0, syntax)?.parse(None, &[], true)
}

/// Parse source with the specified surface policy and collect formatting metadata.
pub fn parse_with_layout_and_syntax(source: &str, syntax: SyntaxPolicy) -> PResult<Program> {
    syntax.require_canonical(0)?;
    parse_with_layout(source)
}

/// Parse source with the specified surface policy.
pub fn parse_with_syntax(source: &str, syntax: SyntaxPolicy) -> PResult<Program> {
    syntax.require_canonical(0)?;
    parse(source)
}

/// Discover only top-level imports before binding interfaces. No imported
/// members or callable arities are needed for this lexical pass.
pub fn discover_imports(source: &str, base: usize) -> PResult<Vec<ImportDecl>> {
    ModuleSyntax::new(source, base, SyntaxPolicy::Canonical)?.imports()
}

/// Discover top-level imports with the selected admission policy.
pub fn discover_imports_with_syntax(
    source: &str,
    base: usize,
    syntax: SyntaxPolicy,
) -> PResult<Vec<ImportDecl>> {
    syntax.require_canonical(base)?;
    discover_imports(source, base)
}

/// Parse source under the current canonical syntax policy.
pub fn parse(source: &str) -> PResult<Program> {
    parse_module(source, 0, None, &[])
}

impl Parser {
    fn discover_imports(&mut self) -> PResult<Vec<ImportDecl>> {
        let mut imports = Vec::new();
        let mut i = 0;
        while !self.at(i).is_empty() {
            if self.at(i) == "<<" {
                let start = self.toks[i].start;
                self.pos = i + 1;
                let (path, alias, _) = self.import_decl()?;
                i = self.pos;
                imports.push(ImportDecl { path, alias, start });
            } else if let Some(end) = self.find(i, crate::layout::ITEM_BOUNDARIES, &[]) {
                i = end + 1;
            } else {
                break;
            }
        }
        self.pos = 0;
        Ok(imports)
    }

    fn program(mut self) -> PResult<Program> {
        let (hoisted, type_names, tacit_arities) = self.prepass(0, true)?;
        self.links = hoisted
            .keys()
            .map(|n| (n.clone(), self.own_name(n)))
            .collect();
        self.scopes.push(hoisted);
        self.type_scopes.push(
            type_names
                .iter()
                .map(|n| (n.clone(), self.own_name(n)))
                .collect(),
        );
        // Install lexical alias names with synthetic identity so a block-local
        // nominal type of the same spelling can still shadow the root alias.
        let mut i = 0;
        while let Some(end) = self.find(i, crate::layout::ITEM_BOUNDARIES, &[]) {
            if self.alias_head_at(i).is_some() {
                let name = self.at(i).to_owned();
                let linked = super::type_aliases::alias_key(&self.own_name(&name));
                self.type_scopes[0].insert(name, linked);
            }
            i = end + 1;
        }
        let mut used_interfaces = vec![false; self.source_interfaces.len()];
        let mut used_aliases = HashSet::new();
        let mut p = Program {
            defs: Vec::new(),
            imports: Vec::new(),
            entry: None,
            entry_start: None,
            constraints: BTreeMap::new(),
            frame_broadcasts: BTreeMap::new(),
            exports: Vec::new(),
            context_instances: Vec::new(),
            origins: Vec::new(),
            members: Vec::new(),
            formatting_applications: Vec::new(),
            migration_trace: None,
        };
        let mut exports = Vec::new();
        // Resolve top-level interfaces before any expression is parsed;
        // qualified callable arity is part of the interface, not the inferred type.
        let mut i = 0;
        while !self.at(i).is_empty() {
            let Some(end) = self.find(i, crate::layout::ITEM_BOUNDARIES, &[]) else {
                break;
            };
            if self.at(i) == "<<" {
                self.pos = i + 1;
                let (raw, alias, start) = self.import_decl()?;
                if !used_aliases.insert(alias.clone()) {
                    return Err(Error::new(
                        start,
                        format!("duplicate module alias `{alias}`"),
                    ));
                }
                if let Some((at, module)) = self
                    .source_interfaces
                    .iter()
                    .enumerate()
                    .find(|(i, m)| !used_interfaces[*i] && m.path == raw)
                {
                    used_interfaces[at] = true;
                    let members = module.members.clone();
                    for member in members {
                        let surface = format!("{alias}.{}", member.name);
                        let callbacks = member.unary_callback_slots;
                        let valid_roles = matches!(member.kind, MemberKind::Callable(width)
                            if width >= u64::BITS as usize || callbacks >> width == 0);
                        if callbacks != 0 && !valid_roles {
                            return Err(Error::new(
                                start,
                                format!("invalid callback operand metadata for `{surface}`"),
                            ));
                        }
                        let value = match member.kind {
                            MemberKind::Callable(n) => Some(Binding::Callable(n, callbacks)),
                            MemberKind::Value => Some(Binding::Value),
                            MemberKind::Record => Some(Binding::Record),
                            MemberKind::Constructor(n) => Some(Binding::Constructor(n)),
                            MemberKind::Sum => None,
                        };
                        if let Some(b) = value {
                            self.scope().insert(surface.clone(), b);
                            self.links.insert(surface.clone(), member.linked.clone());
                        }
                        if matches!(member.kind, MemberKind::Record | MemberKind::Sum) {
                            self.type_scopes[0].insert(surface, member.linked);
                        }
                    }
                } else {
                    let native = std::path::Path::new(&raw)
                        .file_stem()
                        .and_then(|x| x.to_str())
                        .unwrap_or("");
                    if self.namespace.is_some() && (raw.starts_with("./") || raw.starts_with("../"))
                    {
                        return Err(Error::new(
                            start,
                            format!("source module `{raw}` requires a loaded interface"),
                        ));
                    }
                    let items = builtins::module_items(native)
                        .ok_or_else(|| Error::new(start, format!("unknown module `{raw}`")))?;
                    self.aliases.insert(alias.clone(), native.to_owned());
                    for (name, arity) in items {
                        self.scope()
                            .insert(format!("{alias}.{name}"), Binding::direct(arity));
                    }
                    for &owner in standard_owners(native) {
                        self.native_type_names.insert(owner.to_owned());
                        for v in standard_errors::variants(owner) {
                            let binding = Binding::Constructor(v.payload.len());
                            self.standard.entry(v.name.to_owned()).or_insert(binding);
                            if standard_errors::variant_namespace(owner) == Some(native) {
                                self.standard.insert(format!("{alias}.{}", v.name), binding);
                            }
                        }
                    }
                    p.imports.push(native.to_owned());
                }
            }
            i = end + 1;
        }
        self.collect_type_aliases()?;
        self.infer_hoisted_tacit_arities(tacit_arities)?;
        self.pos = 0;
        while !self.peek().is_empty() {
            if self.eat("<<") {
                self.import_decl()?;
            } else if self.eat(">>") {
                if self.eat("(") {
                    loop {
                        exports.push(self.callable_name()?);
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.expect(")")?;
                } else {
                    // A module item boundary makes the compact list
                    // unambiguous without consulting a symbol's arity.
                    exports.push(self.callable_name()?);
                    while crate::lexer::is_callable_name(self.peek()) {
                        exports.push(self.callable_name()?);
                    }
                }
                self.expect_item_boundary()?;
            } else if matches!(self.peek(), "!" | "!{" | "!^{") {
                let start = self.offset();
                let e = self.expr(false)?;
                if !matches!(e, Expr::Action(..)) {
                    return Err(Error::new(start, "expected an anonymous entry action"));
                }
                self.expect_item_boundary()?;
                if !self.peek().is_empty() {
                    return self.err("anonymous entry action must be last and unique");
                }
                p.entry = Some(e);
                p.entry_start = Some(start);
            } else if (matches!(self.peek(), "instance" | "traversal")
                || ContextMethod::declaration(self.peek()).is_some())
                && (self.at(self.pos + 2) == "::"
                    || (self.at(self.pos + 2) == "["
                        && self.at(self.pos + 4) == "]"
                        && self.at(self.pos + 5) == "::"))
            {
                p.context_instances.push(self.context_declaration()?);
            } else if self.destructure_at(self.pos, ":=") {
                p.defs.extend(self.destructuring_definition(false)?);
            } else if self.alias_head_at(self.pos).is_some() {
                let Some(end) = self.find(self.pos, crate::layout::ITEM_BOUNDARIES, &[]) else {
                    return self.err("expected a complete type alias declaration");
                };
                self.pos = end + 1;
            } else if self.def_at(self.pos) {
                p.defs.push(self.definition(false)?);
            } else {
                return self.err(format!(
                    "expected declaration or anonymous entry action, found {}",
                    self.found()
                ));
            }
        }
        // Small interfaces are cheap to scan directly. For wider ones,
        // index definitions once rather than scanning the module at every
        // export. Stable sorting retains the declaration order of a sum
        // and a same-named value (their namespaces are distinct at parse).
        let mut by_name = Vec::new();
        let scan = if exports.len() <= 16 {
            p.defs.as_slice()
        } else {
            by_name.extend(p.defs.iter().filter_map(|definition| {
                let name = match definition {
                    Stmt::Def { name, .. } | Stmt::Schema { name, .. } | Stmt::Sum { name, .. } => {
                        name
                    }
                    Stmt::Effect { .. } => return None,
                };
                Some((name.as_str(), definition))
            }));
            by_name.sort_by_key(|&(name, _)| name);
            &[]
        };
        let mut seen = HashSet::new();
        for n in &exports {
            if !seen.insert(n.as_str()) {
                return self.err(format!("duplicate export `{n}`"));
            }
            let linked = self.own_name(n);
            let first = by_name.partition_point(|&(name, _)| name < linked.as_str());
            let matches = by_name[first..]
                .iter()
                .take_while(|&&(name, _)| name == linked)
                .map(|&(_, definition)| definition);
            let mut found = false;
            for d in scan.iter().chain(matches) {
                let kind = match d {
                    Stmt::Def {
                        name,
                        params,
                        result_type,
                        param_types,
                        ..
                    } if name == &linked => {
                        if result_type.is_none() || !param_types.iter().all(Option::is_some) {
                            return self.err(format!("export `{n}` requires a complete signature"));
                        }
                        if params.is_empty() {
                            MemberKind::Value
                        } else {
                            MemberKind::Callable(params.len())
                        }
                    }
                    Stmt::Schema { name, .. } if name == &linked => MemberKind::Record,
                    Stmt::Sum { name, variants, .. } if name == &linked => {
                        for v in variants {
                            let surface = if self.namespace.is_some() {
                                v.name.rsplit_once(':').unwrap().1
                            } else {
                                &v.name
                            };
                            p.members.push(ModuleMember {
                                name: surface.to_owned(),
                                linked: v.name.clone(),
                                kind: MemberKind::Constructor(v.payload.len()),
                                unary_callback_slots: 0,
                            });
                        }
                        MemberKind::Sum
                    }
                    _ => continue,
                };
                found = true;
                p.members.push(ModuleMember {
                    name: n.clone(),
                    linked: linked.clone(),
                    kind,
                    unary_callback_slots: match self.scopes[0].get(n) {
                        Some(Binding::Callable(_, slots)) => *slots,
                        _ => 0,
                    },
                });
            }
            if !found {
                if self.type_scopes[0]
                    .get(n)
                    .is_some_and(|link| link == &super::type_aliases::alias_key(&linked))
                {
                    return self.err(format!(
                        "type alias `{n}` is module-local and cannot be exported"
                    ));
                }
                return self.err(format!("unknown export `{n}`"));
            }
        }
        p.constraints = self.constraints;
        p.frame_broadcasts = self.frame_broadcasts;
        p.exports = exports;
        p.origins = self.origins;
        p.formatting_applications = self.formatting_applications.unwrap_or_default();
        p.migration_trace = self.migration_trace.filter(|trace| {
            !trace.scopes.is_empty()
                || !trace.tacit_residuals.is_empty()
                || !trace.key_separations.is_empty()
                || !trace.application_callees.is_empty()
        });
        Ok(p)
    }
    fn context_declaration(&mut self) -> PResult<ContextDecl> {
        let kind = self.next()?;
        let ordered_effect = kind.text == "traversal";
        let consolidated = kind.text == "instance";
        let expected = ContextMethod::declaration(&kind.text).unwrap_or_default();
        let owner = self.next()?;
        let bad = || {
            Error::new(
                owner.start,
                format!("{} owner must be declared in this source module", kind.text),
            )
        };
        if !is_ident(&owner.text) {
            return Err(bad());
        }
        let linked = self.own_name(&owner.text);
        if self.type_scopes[0].get(&owner.text) != Some(&linked) {
            return Err(bad());
        }
        let payload = if self.peek() == "[" {
            self.next()?;
            let slot = self.next()?;
            let zero_based = slot
                .text
                .parse::<usize>()
                .ok()
                .filter(|_| slot.text.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|index| index.checked_sub(1))
                .ok_or_else(|| {
                    Error::new(slot.start, "payload position must be a positive integer")
                })?;
            self.expect("]")?;
            Some(zero_based)
        } else {
            None
        };
        self.expect("::")?;
        let opener = self.next()?;
        if opener.text != "{" || opener.start != opener.end {
            return Err(Error::new(
                opener.start,
                format!("an {} declaration requires an indented body", kind.text),
            ));
        }
        if ordered_effect {
            if payload.is_some() {
                return Err(Error::new(
                    kind.start,
                    "an ordered traversal carrier must be unary",
                ));
            }
            self.expect("value")?;
            self.expect_item_boundary()?;
            self.expect("}")?;
            self.expect_item_boundary()?;
            return Ok(ContextDecl {
                owner: linked,
                payload: None,
                methods: Vec::new(),
                ordered_effect: true,
                start: kind.start,
            });
        }
        let mut methods = Vec::with_capacity(if consolidated { 6 } else { expected.len() });
        while self.peek() != "}" && !self.peek().is_empty() {
            let field = self.next()?;
            let role = if consolidated {
                ContextMethod::from_symbol(&field.text)
            } else {
                expected
                    .iter()
                    .copied()
                    .find(|role| role.name() == field.text)
            }
            .ok_or_else(|| {
                Error::new(
                    field.start,
                    format!("unexpected {} method `{}`", kind.text, field.text),
                )
            })?;
            if methods.iter().any(|(method, _)| *method == role) {
                return Err(Error::new(
                    field.start,
                    format!("duplicate {} method", role.name()),
                ));
            }
            self.expect(":=")?;
            let first = self.next()?;
            let (method, reference_ok) = if first.text == "&" {
                let next = self.next()?;
                let adjacent = first.end == next.start;
                (next, adjacent)
            } else {
                (first, consolidated)
            };
            if !reference_ok
                || !is_ident(&method.text)
                || !matches!(self.scopes[0].get(&method.text), Some(Binding::Callable(n, _)) if *n == role.arity())
            {
                return Err(Error::new(
                    method.start,
                    format!(
                        "{} must reference a local direct arity-{} callable",
                        role.name(),
                        role.arity()
                    ),
                ));
            }
            methods.push((role, self.own_name(&method.text)));
            if self.peek() != "}" {
                self.expect_item_boundary()?;
            }
        }
        self.expect("}")?;
        self.expect_item_boundary()?;
        if consolidated {
            if methods.is_empty() {
                return Err(Error::new(
                    kind.start,
                    "instance declaration requires at least one method",
                ));
            }
            let has = |wanted| methods.iter().any(|(role, _)| *role == wanted);
            if has(ContextMethod::Pure) != has(ContextMethod::Apply) {
                return Err(Error::new(
                    kind.start,
                    "an instance declaring Applicative methods must supply both `@1` and `@::`",
                ));
            }
        }
        if let Some(missing) = expected
            .iter()
            .find(|role| !methods.iter().any(|(actual, _)| actual == *role))
        {
            return Err(Error::new(
                kind.start,
                format!(
                    "{} declaration misses the {} method",
                    kind.text,
                    missing.name()
                ),
            ));
        }
        Ok(ContextDecl {
            owner: linked,
            payload,
            methods,
            ordered_effect: false,
            start: kind.start,
        })
    }

    fn import_decl(&mut self) -> PResult<(String, String, usize)> {
        let t = self.next()?;
        let raw = if is_ordinary_string_literal(&t.text) {
            decode_literal(&t)?
        } else if is_ident(&t.text) {
            if builtins::module_items(&t.text).is_none() {
                return Err(Error::new(
                    t.start,
                    format!(
                        "unknown native namespace `{}`; quote a relative source module path",
                        t.text
                    ),
                )
                .with_excerpt(t.end));
            }
            t.text
        } else {
            return Err(
                Error::new(t.start, "expected module name or quoted module path")
                    .with_excerpt(t.end),
            );
        };
        let stem = std::path::Path::new(&raw)
            .file_stem()
            .and_then(|x| x.to_str())
            .unwrap_or("");
        let alias = if self.eat(":") {
            self.ident()?
        } else {
            if !is_ident(stem) {
                return Err(Error::new(
                    t.start,
                    "module stem is not a valid default alias; supply an explicit alias",
                ));
            }
            stem.to_owned()
        };
        self.expect_item_boundary()?;
        Ok((raw, alias, t.start))
    }
}

pub(crate) fn standard_owners(module: &str) -> &'static [&'static str] {
    match module {
        "io" => &["ioerr", "csverr"],
        "csv" => &["ioerr", "csverr"],
        "arrow" | "parquet" => &["ioerr", "dataerr"],
        "rec" => &["lens"],
        "query" => &["query"],
        "stream" => &["stream"],
        "actres" => &["actres"],
        "actopt" => &["actopt"],
        "math" => &["numerr"],
        "num" => &["solvererr"],
        "lin" => &["linerr"],
        "stat" | "reg" => &["staterr"],
        "dist" => &["staterr", "distribution"],
        "rng" | "infer" => &["staterr", "rngstate", "distribution"],
        "fs" | "sys" => &["ioerr"],
        "rx" => &["rxerr"],
        "dt" => &["dterr"],
        "json" => &["jsonerr"],
        _ => &[],
    }
}
