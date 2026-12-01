//! Owned static metadata for interactive inspection and embedding tools.
use super::{prepare_checked, public_text, resolve_and_infer, Mode, ModuleInterface, Timings};
use crate::{
    builtins,
    diagnostic::Span,
    hir::{CoreOp, EffectContract, ExprId, ExprKind, HirProgram, Target},
    infer::InferResult,
    modules::{ImportTarget, LoadedImport, LoadedProgram, SourceFile, SourceIdentity},
    parser::{self, MemberKind, Stmt},
    resolve::{Resolution, SymbolId},
    standard_errors,
    types::{NominalId, Row, Scheme, Type},
    Error,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InspectionLocation {
    pub path: PathBuf,
    /// Half-open byte span relative to the original source fragment, not the
    /// linked graph's synthetic address space.
    pub span: Span,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InspectionDoc {
    pub text: String,
    pub location: InspectionLocation,
}

#[derive(Clone, Debug)]
pub struct InspectionBinding {
    /// Spelling accepted in the root scope; source imports use their local alias.
    pub name: String,
    pub kind: MemberKind,
    /// Identity scoped to this snapshot's checked program, not to another load.
    pub symbol: Option<SymbolId>,
    /// Overloaded builtins may have no single checked type scheme.
    pub scheme: Option<Scheme>,
    /// Display form of the checked scheme, without unspellable linkage names.
    pub signature: Option<String>,
    pub row: Option<Row>,
    pub definition: Option<InspectionLocation>,
    /// Contiguous standalone triple-hyphen lines immediately above this name.
    pub docs: Vec<InspectionDoc>,
}

#[derive(Clone, Debug)]
pub struct SessionInspection {
    /// Visible root declarations, exported qualified imports, and prelude names,
    /// sorted by spelling. Type and value namespaces may share a spelling.
    pub bindings: Vec<InspectionBinding>,
    /// Direct imports in the root scope (including all its virtual fragments).
    pub imports: Vec<LoadedImport>,
    /// Checked module interfaces in dependency order, including the root.
    pub modules: Vec<ModuleInterface>,
    action_effects: HashMap<SymbolId, Vec<String>>,
    action_effect_parameters: HashMap<SymbolId, Vec<(usize, String)>>,
    source: SourceIdentity,
}

impl SessionInspection {
    /// Test a freshly loaded source graph for an exact match. A caller that
    /// mutates a loaded AST must inspect it again regardless of source bytes.
    pub fn matches_sources(&self, loaded: &LoadedProgram) -> bool {
        self.source.matches(loaded)
    }

    /// Independently checked, explicitly declared upper bound for this
    /// snapshot's action binding or callable result. No bound means unknown.
    pub fn action_effects(&self, symbol: SymbolId) -> Option<&[String]> {
        self.action_effects.get(&symbol).map(Vec::as_slice)
    }

    /// Whole effect variables by one-based direct parameter position.
    pub fn action_effect_parameters(&self, symbol: SymbolId) -> &[(usize, String)] {
        self.action_effect_parameters
            .get(&symbol)
            .map_or(&[], Vec::as_slice)
    }
}

pub(super) fn entry_action_effects(hir: &HirProgram) -> Option<Vec<String>> {
    if let Some(contract) = entry_action_contract(hir) {
        return Some(contract.labels());
    }
    let id = inspected_expression(hir)?;
    let symbol = match &hir.node(id).kind {
        ExprKind::Call(Target::Symbol(id), _) => *id,
        ExprKind::Call(Target::Builtin(CoreOp::Apply | CoreOp::ApplyTuple), args) => {
            match &hir.node(*args.first()?).kind {
                ExprKind::Reference(Target::Symbol(id)) => *id,
                _ => return None,
            }
        }
        _ => return None,
    };
    if !hir
        .action_effect_contracts()
        .get(&symbol)?
        .has_row_parameters()
    {
        return None;
    }
    hir.proved_action_effects(id)
}

pub(super) fn entry_action_effect_parameters(hir: &HirProgram) -> Vec<(usize, String)> {
    entry_action_contract(hir).map_or_else(Vec::new, EffectContract::parameter_rows)
}

fn inspected_expression(hir: &HirProgram) -> Option<ExprId> {
    let id = hir.entry?;
    // Inspection reports the value in the REPL's synthetic action wrapper.
    match &hir.node(id).kind {
        ExprKind::Block {
            steps,
            tail: Some(tail),
            suspended: true,
        } if steps.is_empty() => Some(*tail),
        _ => Some(id),
    }
}

/// Only follow a lexically known declaration in already admitted HIR.
/// In particular, do not infer an effect row for aliases or a forced result.
fn entry_action_contract(hir: &HirProgram) -> Option<&EffectContract> {
    let contracts = hir.action_effect_contracts();
    if contracts.is_empty() {
        return None;
    }
    let mut node = hir.node(inspected_expression(hir)?);
    let mut applied = false;
    loop {
        match &node.kind {
            ExprKind::Reference(Target::Symbol(id)) => {
                return contracts
                    .get(id)
                    .filter(|contract| !applied || !contract.has_row_parameters());
            }
            ExprKind::Load(id) | ExprKind::Call(Target::Symbol(id), _) => {
                // A generic result at an application is not its declaration
                // row. Expose only a finite instance through the separate proof.
                return contracts
                    .get(id)
                    .filter(|contract| !contract.has_row_parameters());
            }
            ExprKind::Call(Target::Builtin(CoreOp::Apply | CoreOp::ApplyTuple), args) => {
                applied = true;
                node = hir.node(*args.first()?);
            }
            _ => return None,
        }
    }
}

/// Compile and validate a script's ordinary typed HIR and collect static
/// metadata without retaining HIR or running any initializer or action.
pub fn inspect_session(loaded: &LoadedProgram) -> Result<SessionInspection, Error> {
    let mut timings = Timings::default();
    let (names, inferred) = resolve_and_infer(&loaded.program, &mut timings)?;
    let prepared = prepare_checked(
        &loaded.program,
        Mode::Script,
        &loaded.module_inputs,
        &mut timings,
        &names,
        &inferred,
    )?;
    let action_effects = prepared
        .hir
        .action_effect_contracts()
        .iter()
        .map(|(&id, contract)| (id, contract.labels()))
        .collect();
    let action_effect_parameters = prepared
        .hir
        .action_effect_contracts()
        .iter()
        .filter(|(_, contract)| contract.has_row_parameters())
        .map(|(&id, contract)| (id, contract.parameter_rows()))
        .collect();
    let modules = prepared.module_interfaces;
    let imports = loaded
        .imports()
        .iter()
        .filter(|edge| edge.importer == loaded.root)
        .cloned()
        .collect::<Vec<_>>();
    let mut metadata = Metadata {
        loaded,
        names: &names,
        inferred: &inferred,
        indices: HashMap::new(),
    };
    let mut bindings = Vec::new();
    for stmt in loaded.root_definitions() {
        let (link, kind) = match stmt {
            Stmt::Def { name, params, .. } => {
                let kind = if params.is_empty() {
                    MemberKind::Value
                } else {
                    MemberKind::Callable(params.len())
                };
                (name, kind)
            }
            Stmt::Schema { name, .. } => (name, MemberKind::Record),
            Stmt::Sum { name, variants, .. } => {
                for variant in variants {
                    if let Some(id) = names.variant(variant) {
                        bindings.push(metadata.binding(
                            crate::visible_symbol(&variant.name).to_owned(),
                            MemberKind::Constructor(variant.payload.len()),
                            id,
                        ));
                    }
                }
                (name, MemberKind::Sum)
            }
            Stmt::Effect { .. } => continue,
        };
        if let Some(id) = names.declaration(stmt) {
            bindings.push(metadata.binding(crate::visible_symbol(link).to_owned(), kind, id));
        }
    }
    let by_path = modules
        .iter()
        .map(|interface| (interface.path.as_path(), interface))
        .collect::<HashMap<_, _>>();
    for edge in &imports {
        let ImportTarget::Source(path) = &edge.target else {
            continue;
        };
        if let Some(module) = by_path.get(path.as_path()) {
            for member in &module.exports {
                bindings.push(metadata.binding(
                    format!("{}.{}", edge.alias, member.member.name),
                    member.member.kind.clone(),
                    member.symbol,
                ));
            }
        }
    }
    add_native_bindings(&mut bindings, &imports, &mut metadata);
    // Stable sorting retains parse order for the rare equal spelling in two
    // different namespaces. No hash-map iteration determines the output order.
    bindings.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(SessionInspection {
        bindings,
        imports,
        modules,
        action_effects,
        action_effect_parameters,
        source: loaded.source_identity(),
    })
}

struct Metadata<'a> {
    loaded: &'a LoadedProgram,
    names: &'a Resolution,
    inferred: &'a InferResult,
    indices: HashMap<usize, SourceIndex<'a>>,
}

impl Metadata<'_> {
    fn binding(&mut self, name: String, kind: MemberKind, id: SymbolId) -> InspectionBinding {
        let scheme = self.inferred.binding_type(id).cloned();
        let row = match scheme.as_ref().map(|sc| &sc.ty) {
            Some(ty) if kind == MemberKind::Record => self.inferred.instantiated_schema(ty),
            _ => None,
        };
        let start = self.names.symbol(id).start;
        let resolved_name = crate::visible_symbol(&self.names.symbol(id).name);
        let (definition, docs) = self
            .loaded
            .sources
            .file_at(start)
            .and_then(|file| {
                self.indices
                    .entry(file.base)
                    .or_insert_with(|| SourceIndex::new(file))
                    .declaration(start - file.base, resolved_name, &kind)
            })
            .map_or_else(
                || (None, Vec::new()),
                |(location, docs)| (Some(location), docs),
            );
        let signature = self
            .inferred
            .shape_signature(id)
            .map(public_text)
            .or_else(|| scheme.as_ref().map(|sc| public_text(&sc.to_string())));
        InspectionBinding {
            name,
            kind,
            symbol: Some(id),
            scheme,
            signature,
            row,
            definition,
            docs,
        }
    }
}

impl InspectionBinding {
    fn native(
        name: String,
        kind: MemberKind,
        symbol: Option<SymbolId>,
        scheme: Option<Scheme>,
    ) -> Self {
        Self {
            name,
            kind,
            symbol,
            signature: scheme.as_ref().map(|sc| public_text(&sc.to_string())),
            scheme,
            row: None,
            definition: None,
            docs: Vec::new(),
        }
    }
}

fn add_native_bindings(
    bindings: &mut Vec<InspectionBinding>,
    imports: &[LoadedImport],
    metadata: &mut Metadata<'_>,
) {
    let mut occupied_values = bindings
        .iter()
        .filter(|b| b.kind != MemberKind::Sum)
        .map(|binding| binding.name.clone())
        .collect::<HashSet<_>>();
    let mut occupied_types = bindings
        .iter()
        .filter(|b| matches!(b.kind, MemberKind::Record | MemberKind::Sum))
        .map(|b| b.name.clone())
        .collect::<HashSet<_>>();
    let native = imports
        .iter()
        .filter_map(|edge| match &edge.target {
            ImportTarget::Native(module) => Some((edge.alias.as_str(), module.as_str())),
            ImportTarget::Source(_) => None,
        })
        .collect::<Vec<_>>();
    let mut owners = HashSet::from(["ioerr"]);
    for &(alias, module) in &native {
        owners.extend(parser::standard_owners(module).iter().copied());
        if let Some(members) = builtins::module_items(module) {
            for (member, arity) in members {
                let name = format!("{alias}.{member}");
                if occupied_values.insert(name.clone()) {
                    bindings.push(InspectionBinding::native(
                        name,
                        MemberKind::Callable(arity),
                        None,
                        None,
                    ));
                }
            }
        }
    }
    for &owner in standard_errors::OWNERS {
        if !owners.contains(owner) {
            continue;
        }
        if let Some(id) = metadata.names.standard_owner(owner) {
            if occupied_types.insert(owner.to_owned()) {
                bindings.push(InspectionBinding::native(
                    owner.to_owned(),
                    MemberKind::Sum,
                    Some(id),
                    Some(Scheme::mono(Type::Nominal(NominalId {
                        id: id.0,
                        name: owner.to_owned(),
                    }))),
                ));
            }
        }
        for variant in standard_errors::variants(owner) {
            let Some(id) = metadata.names.standard_constructor(owner, variant.name) else {
                continue;
            };
            let kind = MemberKind::Constructor(variant.payload.len());
            let add = |bindings: &mut Vec<InspectionBinding>, name| {
                bindings.push(InspectionBinding::native(
                    name,
                    kind.clone(),
                    Some(id),
                    metadata.inferred.binding_type(id).cloned(),
                ));
            };
            if occupied_values.insert(variant.name.to_owned()) {
                add(bindings, variant.name.to_owned());
            }
            for &(alias, module) in &native {
                if standard_errors::variant_namespace(owner) == Some(module) {
                    let name = format!("{alias}.{}", variant.name);
                    if occupied_values.insert(name.clone()) {
                        add(bindings, name);
                    }
                }
            }
        }
    }
    for spec in builtins::REGISTRY {
        for name in std::iter::once(spec.canonical).chain(spec.aliases.iter().copied()) {
            if let Some(arity) = builtins::prelude_arity(name) {
                if occupied_values.insert(name.to_owned()) {
                    bindings.push(InspectionBinding::native(
                        name.to_owned(),
                        MemberKind::Callable(arity),
                        None,
                        None,
                    ));
                }
            }
        }
    }
}

struct SourceIndex<'a> {
    file: &'a SourceFile,
    line_starts: Vec<usize>,
}

impl<'a> SourceIndex<'a> {
    fn new(file: &'a SourceFile) -> Self {
        Self {
            file,
            line_starts: std::iter::once(0)
                .chain(file.text.match_indices('\n').map(|(i, _)| i + 1))
                .collect(),
        }
    }

    fn declaration(
        &self,
        start: usize,
        name: &str,
        kind: &MemberKind,
    ) -> Option<(InspectionLocation, Vec<InspectionDoc>)> {
        // The parser records the identifier token start on the resolved
        // declaration. Verify its authored spelling, without re-lexing the file.
        let end = start.checked_add(name.len())?;
        if self.file.text.get(start..end) != Some(name) {
            return None;
        }
        let line = self.line_starts.partition_point(|&n| n <= start) - 1;
        let definition = self.location(line, Span::new(start, end));
        let before_name = self.file.text[self.line_starts[line]..start].trim();
        if !(before_name.is_empty()
            || (matches!(kind, MemberKind::Constructor(_)) && before_name == "|"))
        {
            return Some((definition, Vec::new()));
        }
        let mut docs = Vec::new();
        for i in (0..line).rev() {
            let from = self.line_starts[i];
            let to = self.line_starts[i + 1];
            let line_text = self.file.text[from..to].trim_end_matches(['\r', '\n']);
            let marker = line_text.trim_start_matches([' ', '\t']);
            let Some(body) = marker
                .strip_prefix("---")
                .filter(|body| !body.starts_with('-'))
            else {
                break;
            };
            let marker_start = from + line_text.len() - marker.len();
            docs.push(InspectionDoc {
                text: body.strip_prefix(' ').unwrap_or(body).trim_end().to_owned(),
                location: self.location(i, Span::new(marker_start, from + line_text.len())),
            });
        }
        docs.reverse();
        Some((definition, docs))
    }

    fn location(&self, line: usize, span: Span) -> InspectionLocation {
        InspectionLocation {
            path: self.file.path.clone(),
            span,
            line: line + 1,
            column: span.start - self.line_starts[line] + 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{modules::load_with_syntax, SyntaxPolicy};
    use std::{
        fs,
        path::Path,
        sync::atomic::{AtomicUsize, Ordering},
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            loop {
                let dir = std::env::temp_dir().join(format!(
                    "flux-instrumenta-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed),
                ));
                match fs::create_dir(&dir) {
                    Ok(()) => return Self(dir),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("{e}"),
                }
            }
        }
        fn put(&self, file: &str, text: &str) -> PathBuf {
            let path = self.0.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn binding<'a>(snapshot: &'a SessionInspection, name: &str) -> &'a InspectionBinding {
        snapshot.bindings.iter().find(|b| b.name == name).unwrap()
    }

    #[test]
    fn session_metadata_is_owned_checked_and_uses_original_names_and_spans() {
        let fx = Fixture::new();
        fx.put("lib/shared.flx", ">> (a); a:z := 2;");
        let lib_source = r#"
<< "./shared.flx";
<< "rx";
>> (shape, poly);
--- Exterior shape.
shape :: { size:z; };
--- Double a numeric input.
--- Keeps its domain.
poly(x:~a):~a | num ~a := + x x;
hidden := shared.a;
"#;
        let dependency = fx.put("lib/data.flx", lib_source);
        let origin = fx.put("stage/snippet.flx", "");
        let fragment = r#"<< "../lib/data.flx" : data;
<< "math" : m;
marker := "--- literal"; --- inline
--- Detached by a blank line.

separate := 2;
---- Not documentation.
ruler := 1;
--- Checked but never evaluated.
danger := / 1q 0q;
kind :: {
    --- Original variant documentation.
    | child z;
};
"#;
        let session = fx.0.join("<repl>");
        let loaded = crate::modules::load_virtual_parts_with_syntax(
            &session,
            &[(origin.clone(), fragment.to_owned())],
            SyntaxPolicy::Historical,
        )
        .unwrap();
        let snapshot = inspect_session(&loaded).unwrap();
        assert_eq!(snapshot.imports.len(), 2);
        assert_eq!(snapshot.imports[0].alias, "data");
        assert_eq!(snapshot.imports[0].importer, loaded.root);
        assert_eq!(
            snapshot.imports[0].target,
            ImportTarget::Source(fs::canonicalize(&dependency).unwrap())
        );
        assert_eq!(loaded.imports().len(), 4);
        assert_eq!(snapshot.modules.len(), 3);
        assert!(snapshot.matches_sources(&loaded));
        drop(loaded);

        let poly = binding(&snapshot, "data.poly");
        assert_eq!(poly.kind, MemberKind::Callable(1));
        assert_eq!(poly.scheme.as_ref().unwrap().vars.len(), 1);
        assert_eq!(poly.scheme.as_ref().unwrap().constraints.len(), 1);
        assert!(poly.signature.as_ref().unwrap().contains("num"));
        assert_eq!(
            poly.docs
                .iter()
                .map(|d| d.text.as_str())
                .collect::<Vec<_>>(),
            ["Double a numeric input.", "Keeps its domain."]
        );
        let loc = poly.definition.as_ref().unwrap();
        assert_eq!(loc.path, fs::canonicalize(dependency).unwrap());
        assert_eq!(&lib_source[loc.span.start..loc.span.end], "poly");
        let first = &poly.docs[0].location;
        assert_eq!(
            &lib_source[first.span.start..first.span.end],
            "--- Double a numeric input."
        );
        assert_eq!(first.line, 7);
        let row = binding(&snapshot, "data.shape").row.as_ref().unwrap();
        assert_eq!(row.fields[0].0, "size");
        assert!(snapshot.bindings.iter().all(|b| ![
            "hidden",
            "data.hidden",
            "shared.a",
            "rx.find",
            "rxerr"
        ]
        .contains(&b.name.as_str())));

        let child = binding(&snapshot, "child");
        let child_loc = child.definition.as_ref().unwrap();
        assert_eq!(child.kind, MemberKind::Constructor(1));
        assert_eq!(child_loc.column, 7);
        assert_eq!(child_loc.path, fs::canonicalize(origin).unwrap());
        assert_eq!(&fragment[child_loc.span.start..child_loc.span.end], "child");
        assert_eq!(child.docs[0].text, "Original variant documentation.");
        assert!(binding(&snapshot, "marker").docs.is_empty());
        assert!(binding(&snapshot, "separate").docs.is_empty());
        assert!(binding(&snapshot, "ruler").docs.is_empty());
        assert_eq!(
            binding(&snapshot, "danger").docs[0].text,
            "Checked but never evaluated."
        );
        assert_eq!(binding(&snapshot, "m.sin").kind, MemberKind::Callable(1));
    }

    #[test]
    fn snapshot_revalidation_changes_with_dependency_content() {
        let fx = Fixture::new();
        fx.put("inner.flx", ">> (x); x:z := 2;");
        let root = fx.put("root.flx", r#"<< "./inner.flx" : m; y := m.x;"#);
        let snapshot =
            inspect_session(&load_with_syntax(&root, SyntaxPolicy::Historical).unwrap()).unwrap();
        assert!(
            snapshot.matches_sources(&load_with_syntax(&root, SyntaxPolicy::Historical).unwrap())
        );
        // Same size, path and public type. Exact comparison also notices doc edits.
        fx.put("inner.flx", ">> (x); x:z := 3;");
        assert!(
            !snapshot.matches_sources(&load_with_syntax(&root, SyntaxPolicy::Historical).unwrap())
        );
        fx.put("inner.flx", ">> (x); x:q := 3q;");
        let edited = load_with_syntax(&root, SyntaxPolicy::Historical).unwrap();
        assert!(!snapshot.matches_sources(&edited));
        let checked = inspect_session(&edited).unwrap();
        assert_eq!(binding(&checked, "y").signature.as_deref(), Some("q"));
        assert_eq!(binding(&snapshot, "y").signature.as_deref(), Some("z"));
        assert_eq!(
            checked.imports[0].path,
            Path::new("./inner.flx").to_string_lossy()
        );
    }
    #[cfg(unix)]
    #[test]
    fn identical_text_cannot_reuse_inspection_after_an_import_identity_change() {
        use std::os::unix::fs::symlink;

        let fx = Fixture::new();
        let source = ">> (x); x:z := 2;";
        let first = fx.put("one.flx", source);
        let replacement = fx.put("two.flx", source);
        let alias = fx.0.join("alias.flx");
        symlink(&first, &alias).unwrap();
        let root = fx.put("root.flx", r#"<< "./alias.flx" : m; y := m.x;"#);
        let snapshot =
            inspect_session(&load_with_syntax(&root, SyntaxPolicy::Historical).unwrap()).unwrap();
        fs::remove_file(&alias).unwrap();
        symlink(&replacement, &alias).unwrap();
        let changed = load_with_syntax(&root, SyntaxPolicy::Historical).unwrap();
        assert!(!snapshot.matches_sources(&changed));
        assert_eq!(
            changed.imports()[0].target,
            ImportTarget::Source(fs::canonicalize(replacement).unwrap())
        );
    }
}
