//! File-backed source module graph for the single typed Flux frontend.
use crate::{
    builtins,
    diagnostic::{Category, Diagnostic, Related, Span},
    lexer::Token,
    parser::{
        ImportedModule, MigrationProfile, ModuleMember, ModuleSyntax, Program, Stmt, SyntaxPolicy,
    },
    semantic::ModuleInput,
    Error,
};
use std::{
    collections::HashMap,
    fmt, fs,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

const MAX_DEPTH: usize = 128;
const MAX_FILES: usize = 1024;
const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
const MAX_GRAPH_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHED_LAYOUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHED_LAYOUTS: usize = 2 * MAX_FILES;

pub use crate::diagnostic::source_map::{SourceFile, SourceMap};

/// A resolved import retaining its lexical importer and authored graph offset.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoadedImport {
    pub importer: PathBuf,
    pub alias: String,
    pub path: String,
    pub target: ImportTarget,
    /// Global byte offset, mappable to the original fragment with SourceMap.
    pub start: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ImportTarget {
    Native(String),
    Source(PathBuf),
}

/// Parsing alone does not execute or typecheck initializers. Use
/// `semantic::prepare_modules` to check this graph and produce one typed HIR.
#[derive(Debug)]
pub struct LoadedProgram {
    pub program: Program,
    pub sources: SourceMap,
    pub root: PathBuf,
    pub module_inputs: Vec<ModuleInput>,
    root_text: Arc<str>,
    imports: Vec<LoadedImport>,
    dependency_definitions: usize,
}
impl LoadedProgram {
    pub fn root_source(&self) -> &str {
        &self.root_text
    }
    pub fn diagnostic(&self, error: &Error) -> String {
        self.sources.diagnostic(error)
    }
    /// Import edges in module dependency order, then in authored order.
    pub fn imports(&self) -> &[LoadedImport] {
        &self.imports
    }
    pub(crate) fn root_definitions(&self) -> &[Stmt] {
        self.program
            .defs
            .get(self.dependency_definitions..)
            .unwrap_or_default()
    }
    pub(crate) fn source_identity(&self) -> SourceIdentity {
        SourceIdentity {
            root: self.root.clone(),
            imports: self.imports.clone(),
            files: self.sources.clone(),
        }
    }
}

// Retain shared source text, not a digest, mtime or parsed/evaluated frames.
// Compared against a newly loaded graph: changing a symlink's canonical
// destination invalidates inspection even when both sources have equal text.
#[derive(Clone, Debug)]
pub(crate) struct SourceIdentity {
    root: PathBuf,
    imports: Vec<LoadedImport>,
    files: SourceMap,
}

impl SourceIdentity {
    pub(crate) fn matches(&self, loaded: &LoadedProgram) -> bool {
        let old = self.files.files();
        let new = loaded.sources.files();
        self.root == loaded.root
            && self.imports == loaded.imports
            && old.len() == new.len()
            && old
                .iter()
                .zip(new)
                .all(|(a, b)| a.path == b.path && a.base == b.base && a.text == b.text)
    }
}

#[derive(Debug)]
pub struct LoadError {
    pub error: Error,
    pub sources: SourceMap,
    pub path: PathBuf,
}
impl LoadError {
    pub fn diagnostic(&self) -> String {
        if self.sources.locate(self.error.start).is_some() {
            self.sources.diagnostic(&self.error)
        } else {
            format!("{}: {}", self.path.display(), self.error.message)
        }
    }
}
impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.diagnostic())
    }
}
impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

fn issue(at: usize, message: impl Into<String>) -> Error {
    Diagnostic::new(Category::Resolution, Span::at(at), message).into_error()
}

#[derive(Debug)]
struct LoadedFile {
    path: PathBuf,
    program: Program,
    members: Vec<ModuleMember>,
    deps: Vec<PathBuf>,
    imports: Vec<LoadedImport>,
}
struct Active {
    path: PathBuf,
    import: Option<usize>,
}
#[derive(Default)]
struct Loader<'a> {
    sources: SourceMap,
    next_base: usize,
    graph_bytes: usize,
    active: Vec<Active>,
    files: Vec<LoadedFile>,
    complete: HashMap<PathBuf, usize>,
    root_text: Option<Arc<str>>,
    formatting: bool,
    profile: LoadProfile,
    migration_sources: Option<HashMap<PathBuf, Arc<str>>>,
    repl_cache: Option<&'a mut ReplSourceCache>,
}

#[derive(Clone, Copy, Default)]
enum LoadProfile {
    #[default]
    Canonical,
    Migration(MigrationProfile),
    OrdoRoot,
}

impl LoadProfile {
    fn read(self, source: &str, base: usize, is_root: bool) -> Result<ModuleSyntax, Error> {
        match self {
            Self::Canonical => ModuleSyntax::new(source, base, SyntaxPolicy::Canonical),
            Self::Migration(profile) => ModuleSyntax::migration(source, base, profile),
            Self::OrdoRoot => ModuleSyntax::migration(
                source,
                base,
                if is_root {
                    MigrationProfile::Ordo
                } else {
                    MigrationProfile::PreNumerus
                },
            ),
        }
    }
}

/// Read a bounded, regular UTF-8 source fragment without parsing or executing it.
pub fn read_fragment(path: impl AsRef<Path>) -> Result<(PathBuf, String), LoadError> {
    let requested = path.as_ref();
    let root = fs::canonicalize(requested).map_err(|e| LoadError {
        error: issue(0, format!("cannot resolve source fragment: {e}")),
        sources: SourceMap::default(),
        path: requested.to_owned(),
    })?;
    let text = read_source(&root, 0).map_err(|error| LoadError {
        error,
        sources: SourceMap::default(),
        path: root.clone(),
    })?;
    Ok((root, text.to_string()))
}

fn require_canonical(path: &Path, syntax: SyntaxPolicy) -> Result<(), LoadError> {
    syntax.require_canonical(0).map_err(|error| LoadError {
        error,
        sources: SourceMap::default(),
        path: path.to_owned(),
    })
}

/// Load a root program and its explicit local source imports.
pub fn load(path: impl AsRef<Path>) -> Result<LoadedProgram, LoadError> {
    load_path(path.as_ref(), false, LoadProfile::default())
}

/// Load a file graph with an explicit surface syntax policy.
pub fn load_with_syntax(
    path: impl AsRef<Path>,
    syntax: SyntaxPolicy,
) -> Result<LoadedProgram, LoadError> {
    require_canonical(path.as_ref(), syntax)?;
    load(path)
}

/// Load a graph with root-only formatting and migration metadata.
pub fn load_for_format_with_syntax(
    path: impl AsRef<Path>,
    syntax: SyntaxPolicy,
) -> Result<LoadedProgram, LoadError> {
    require_canonical(path.as_ref(), syntax)?;
    load_path(path.as_ref(), true, LoadProfile::default())
}

/// Read historical source solely as input to checked migration.
pub(crate) fn load_historical_for_migration(
    path: impl AsRef<Path>,
    formatting: bool,
) -> Result<LoadedProgram, LoadError> {
    load_path(
        path.as_ref(),
        formatting,
        LoadProfile::Migration(MigrationProfile::Concordia),
    )
}

/// Canonical spelling from before Numerus, keeping the omitted-unary rule.
pub(crate) fn load_for_numerus_migration(path: &Path) -> Result<LoadedProgram, LoadError> {
    load_path(
        path,
        true,
        LoadProfile::Migration(MigrationProfile::PreNumerus),
    )
}

/// Check source overlays together, at the original paths, without writing or
/// falling back to newer syntax for a dependency.
pub(crate) fn load_migration_graph(
    path: &Path,
    profile: MigrationProfile,
    overlays: HashMap<PathBuf, Arc<str>>,
) -> Result<LoadedProgram, LoadError> {
    let mut loader = Loader {
        profile: LoadProfile::Migration(profile),
        migration_sources: Some(overlays),
        ..Loader::default()
    };
    let result = fs::canonicalize(path)
        .map_err(|error| issue(0, format!("cannot resolve root file: {error}")))
        .and_then(|root| {
            let root_index = loader.visit(root.clone(), None, None, None)?;
            Ok((root, root_index))
        });
    finish(path, loader, result)
}

fn load_path(
    path: &Path,
    formatting: bool,
    profile: LoadProfile,
) -> Result<LoadedProgram, LoadError> {
    let mut loader = Loader {
        formatting,
        profile,
        ..Loader::default()
    };
    let begin =
        || fs::canonicalize(path).map_err(|e| issue(0, format!("cannot resolve root file: {e}")));
    let result = begin().and_then(|root| {
        let root_index = loader.visit(root.clone(), None, None, None)?;
        Ok((root, root_index))
    });
    finish(path, loader, result)
}

/// Load a source string with an explicit path identity and import base. The
/// root file itself is not opened; only its declared dependencies are.
pub fn load_virtual(path: impl AsRef<Path>, source: &str) -> Result<LoadedProgram, LoadError> {
    load_virtual_with_profile(path.as_ref(), source, LoadProfile::default())
}

/// Load an in-memory root source and its imports in the selected syntax.
pub fn load_virtual_with_syntax(
    path: impl AsRef<Path>,
    source: &str,
    syntax: SyntaxPolicy,
) -> Result<LoadedProgram, LoadError> {
    require_canonical(path.as_ref(), syntax)?;
    load_virtual(path, source)
}

pub(crate) fn load_virtual_historical_for_migration(
    path: &Path,
    source: &str,
) -> Result<LoadedProgram, LoadError> {
    load_virtual_with_profile(
        path,
        source,
        LoadProfile::Migration(MigrationProfile::Concordia),
    )
}

pub(crate) fn load_virtual_for_pre_numerus_migration(
    path: &Path,
    source: &str,
) -> Result<LoadedProgram, LoadError> {
    load_virtual_with_profile(
        path,
        source,
        LoadProfile::Migration(MigrationProfile::PreNumerus),
    )
}

fn load_virtual_with_profile(
    path: &Path,
    source: &str,
    profile: LoadProfile,
) -> Result<LoadedProgram, LoadError> {
    let mut loader = Loader {
        profile,
        ..Loader::default()
    };
    let result = virtual_path(path).and_then(|root| {
        let root_index = loader.visit(root.clone(), None, Some(source.into()), None)?;
        Ok((root, root_index))
    });
    finish(path, loader, result)
}

/// Read a 0.41 candidate or an Ordo root with already migrated dependencies.
pub(crate) fn load_ordo_for_migration(
    path: &Path,
    overlay: Option<&str>,
) -> Result<LoadedProgram, LoadError> {
    let mut loader = Loader {
        profile: if overlay.is_some() {
            LoadProfile::Migration(MigrationProfile::Ordo)
        } else {
            LoadProfile::OrdoRoot
        },
        ..Loader::default()
    };
    let result = virtual_path(path).and_then(|root| {
        let root_index = loader.visit(root.clone(), None, overlay.map(Arc::from), None)?;
        Ok((root, root_index))
    });
    finish(path, loader, result)
}

/// Read the complete input graph using canonical 0.47 tokens, never guessing
/// whether a new neighborhood sign was meant as a legacy application.
pub(crate) fn load_vicinia_for_migration(path: &Path) -> Result<LoadedProgram, LoadError> {
    let mut loader = Loader {
        profile: LoadProfile::Migration(MigrationProfile::Vicinia),
        ..Loader::default()
    };
    let result = virtual_path(path).and_then(|root| {
        let root_index = loader.visit(root.clone(), None, None, None)?;
        Ok((root, root_index))
    });
    finish(path, loader, result)
}

/// Read an entire canonical 0.51 graph, or check a prior draft migration
/// candidate as that version admitted it, without interpreting Textus fences.
pub(crate) fn load_pre_textus_for_migration(
    path: &Path,
    overlay: Option<&str>,
) -> Result<LoadedProgram, LoadError> {
    let mut loader = Loader {
        profile: LoadProfile::Migration(MigrationProfile::PreTextus),
        ..Loader::default()
    };
    let result = virtual_path(path).and_then(|root| {
        let root_index = loader.visit(root.clone(), None, overlay.map(Arc::from), None)?;
        Ok((root, root_index))
    });
    finish(path, loader, result)
}

/// A single virtual lexical module assembled from pieces that retain their
/// own source locations and directories for resolving relative imports.
/// This is useful for transactional REPL submissions and loaded declarations.
pub fn load_virtual_parts(
    path: impl AsRef<Path>,
    parts: &[(PathBuf, String)],
) -> Result<LoadedProgram, LoadError> {
    load_parts(path.as_ref(), parts, false, None, |s| Arc::from(s.as_str()))
}

/// Assemble a virtual module with an explicit admission policy for all parts
/// and imported modules.
pub fn load_virtual_parts_with_syntax(
    path: impl AsRef<Path>,
    parts: &[(PathBuf, String)],
    syntax: SyntaxPolicy,
) -> Result<LoadedProgram, LoadError> {
    require_canonical(path.as_ref(), syntax)?;
    load_virtual_parts(path, parts)
}

/// Assemble independently complete REPL submissions. Finish each part's
/// offside scopes before admitting the next submission into the same module.
#[doc(hidden)]
pub fn load_repl_parts(
    path: impl AsRef<Path>,
    parts: &[(PathBuf, String)],
) -> Result<LoadedProgram, LoadError> {
    load_parts(path.as_ref(), parts, true, None, |s| Arc::from(s.as_str()))
}

/// Assemble REPL fragments under a selected surface mode without mixing policies
/// between a submission and its imported modules.
#[doc(hidden)]
pub fn load_repl_parts_with_syntax(
    path: impl AsRef<Path>,
    parts: &[(PathBuf, String)],
    syntax: SyntaxPolicy,
) -> Result<LoadedProgram, LoadError> {
    require_canonical(path.as_ref(), syntax)?;
    load_repl_parts(path, parts)
}

/// Session-local normalized source cache. Entries are canonical, relative
/// tokens keyed by exact text, never parsed declarations or evaluated values.
#[doc(hidden)]
#[derive(Default)]
pub struct ReplSourceCache {
    layouts: HashMap<Arc<str>, Vec<Token>>,
    bytes: usize,
    #[cfg(test)]
    hits: usize,
}

impl ReplSourceCache {
    fn append(
        &mut self,
        syntax: &mut ModuleSyntax,
        source: Arc<str>,
        base: usize,
    ) -> Result<(), Error> {
        if let Some(tokens) = self.layouts.get(source.as_ref()) {
            #[cfg(test)]
            {
                self.hits += 1;
            }
            return syntax.append_normalized(tokens.clone(), source.len(), base);
        }
        let tokens = ModuleSyntax::normalize(&source, MigrationProfile::Current)
            .map_err(|error| error.offset_by(base))?;
        let bytes = tokens.iter().fold(
            source
                .len()
                .saturating_add(tokens.len().saturating_mul(std::mem::size_of::<Token>())),
            |n, token| n.saturating_add(token.text.len()),
        );
        let len = source.len();
        if bytes <= MAX_CACHED_LAYOUT_BYTES {
            if self.layouts.len() >= MAX_CACHED_LAYOUTS
                || self.bytes > MAX_CACHED_LAYOUT_BYTES - bytes
            {
                // Keep retention bounded even across failed submissions and
                // dependencies edited or replaced during a long session.
                self.layouts.clear();
                self.bytes = 0;
            }
            self.bytes += bytes;
            self.layouts.insert(source, tokens.clone());
        }
        syntax.append_normalized(tokens, len, base)
    }
}

/// Assembles the same graph as `load_repl_parts`, reusing only lex/layout
/// results for unchanged pieces. Import paths, file bytes, imported arities,
/// lexical namespace, and all checking remain fresh on each submission.
#[doc(hidden)]
pub fn load_repl_parts_cached(
    path: impl AsRef<Path>,
    parts: &[(PathBuf, Arc<str>)],
    cache: &mut ReplSourceCache,
) -> Result<LoadedProgram, LoadError> {
    load_parts(path.as_ref(), parts, true, Some(cache), Arc::clone)
}

fn load_parts<S: AsRef<str>>(
    path: &Path,
    parts: &[(PathBuf, S)],
    flush_layout: bool,
    repl_cache: Option<&mut ReplSourceCache>,
    share_source: impl Fn(&S) -> Arc<str>,
) -> Result<LoadedProgram, LoadError> {
    if parts.is_empty() {
        return load_virtual_with_profile(path, "", LoadProfile::Canonical);
    }
    let mut loader = Loader {
        repl_cache,
        ..Loader::default()
    };
    let result = virtual_path(path).and_then(|root| {
        let bytes = parts
            .iter()
            .map(|(_, s)| s.as_ref().len() + 1)
            .try_fold(0usize, usize::checked_add)
            .filter(|n| *n <= MAX_SOURCE_BYTES + 1)
            .ok_or_else(|| issue(0, "virtual root exceeds source byte limit"))?;
        if parts.len() > MAX_FILES {
            return Err(issue(0, "virtual root source part count limit exceeded"));
        }
        let mut text = String::with_capacity(bytes);
        let base = loader.next_base;
        let mut syntax = flush_layout.then(|| ModuleSyntax::empty(SyntaxPolicy::Canonical));
        for (i, (origin, piece)) in parts.iter().enumerate() {
            if i > 0 {
                text.push('\n');
            }
            let origin = virtual_path(origin)?;
            let piece_base = base + text.len();
            let source = share_source(piece);
            loader.source(origin, source.clone(), piece_base)?;
            if let Some(syntax) = &mut syntax {
                if let Some(cache) = &mut loader.repl_cache {
                    cache.append(syntax, source, piece_base)?;
                } else {
                    syntax.append(piece.as_ref(), piece_base)?;
                }
            }
            text.push_str(piece.as_ref());
        }
        let syntax = match syntax {
            Some(syntax) => syntax,
            None => ModuleSyntax::new(&text, base, SyntaxPolicy::Canonical)?,
        };
        let idx = loader.visit(
            root.clone(),
            None,
            Some(Arc::from(text)),
            Some((base, syntax)),
        )?;
        Ok((root, idx))
    });
    finish(path, loader, result)
}

fn module_input(f: &LoadedFile) -> ModuleInput {
    ModuleInput {
        path: f.path.clone(),
        dependencies: f.deps.clone(),
        exports: f.members.clone(),
        nominal_types: f
            .program
            .defs
            .iter()
            .filter_map(|d| match d {
                Stmt::Schema { name, .. } | Stmt::Sum { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect(),
    }
}

fn finish(
    path: &Path,
    mut loader: Loader<'_>,
    result: Result<(PathBuf, usize), Error>,
) -> Result<LoadedProgram, LoadError> {
    let (root, i) = match result {
        Ok(x) => x,
        Err(error) => {
            return Err(LoadError {
                error,
                sources: loader.sources,
                path: path.to_owned(),
            })
        }
    };
    debug_assert_eq!(i + 1, loader.files.len());
    let root_text = loader
        .root_text
        .take()
        .expect("successful load records root source");
    let inputs = loader.files.iter().map(module_input).collect();
    let imports = loader
        .files
        .iter_mut()
        .flat_map(|file| std::mem::take(&mut file.imports))
        .collect();
    let main = loader.files.pop().expect("successful load includes a root");
    let mut program = main.program;
    let root_definitions = program.defs.len();
    program.merge_libraries(loader.files.into_iter().map(|f| f.program));
    let dependency_definitions = program.defs.len() - root_definitions;

    Ok(LoadedProgram {
        program,
        sources: loader.sources,
        root,
        module_inputs: inputs,
        root_text,
        imports,
        dependency_definitions,
    })
}

fn virtual_path(path: &Path) -> Result<PathBuf, Error> {
    if let Ok(real) = fs::canonicalize(path) {
        return Ok(real);
    }
    let name = path
        .file_name()
        .ok_or_else(|| issue(0, "virtual root requires a file name"))?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::canonicalize(parent)
        .map(|dir| dir.join(name))
        .map_err(|e| {
            issue(
                0,
                format!(
                    "cannot resolve virtual root directory {}: {e}",
                    parent.display()
                ),
            )
        })
}

fn canonical_import(from: &Path, name: &str, at: usize) -> Result<PathBuf, Error> {
    let requested = Path::new(name);
    if name.contains([':', '\\', '\0'])
        || requested.is_absolute()
        || requested
            .components()
            .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
        || requested.extension().and_then(|s| s.to_str()) != Some("flx")
    {
        return Err(issue(at,format!("source import {name:?} must be a local relative .flx path; absolute, remote and URL imports are not supported")));
    }
    let parent = from
        .parent()
        .ok_or_else(|| issue(at, "importing file has no directory"))?;
    let path = parent.join(requested);
    fs::canonicalize(&path).map_err(|e| {
        issue(
            at,
            format!(
                "cannot resolve source import {name:?} from {}: {e}",
                from.display()
            ),
        )
    })
}

fn read_source(path: &Path, at: usize) -> Result<Arc<str>, Error> {
    let unreadable =
        |e: std::io::Error| issue(at, format!("cannot read source {}: {e}", path.display()));
    let meta = fs::metadata(path).map_err(unreadable)?;
    if !meta.is_file() {
        return Err(issue(
            at,
            format!("source {} is not a regular file", path.display()),
        ));
    }
    if meta.len() > MAX_SOURCE_BYTES as u64 {
        return Err(issue(
            at,
            format!(
                "source {} exceeds the {} byte limit",
                path.display(),
                MAX_SOURCE_BYTES
            ),
        ));
    }
    let f = fs::File::open(path).map_err(unreadable)?;
    if !f.metadata().map_err(unreadable)?.is_file() {
        return Err(issue(
            at,
            format!("source {} is not a regular file", path.display()),
        ));
    }
    let mut raw = Vec::new();
    f.take(MAX_SOURCE_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(unreadable)?;
    if raw.len() > MAX_SOURCE_BYTES {
        return Err(issue(
            at,
            format!(
                "source {} exceeds the {} byte limit",
                path.display(),
                MAX_SOURCE_BYTES
            ),
        ));
    }
    let text = String::from_utf8(raw)
        .map_err(|_| issue(at, format!("source {} is not UTF-8", path.display())))?;
    Ok(Arc::from(text))
}

fn namespace(path: &Path) -> String {
    // Injective path byte encoding, not a hash or discovery-order identifier.
    // The parser separately marks linked names unspellable by source code.
    const HEX: &[u8] = b"0123456789abcdef";
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut tag = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        tag.push(HEX[(b >> 4) as usize] as char);
        tag.push(HEX[(b & 15) as usize] as char);
    }
    tag
}

impl Loader<'_> {
    fn source(&mut self, path: PathBuf, text: Arc<str>, at: usize) -> Result<usize, Error> {
        if text.len() > MAX_SOURCE_BYTES {
            return Err(issue(
                at,
                format!(
                    "source {} exceeds the {} byte limit",
                    path.display(),
                    MAX_SOURCE_BYTES
                ),
            ));
        }
        self.graph_bytes = self.graph_bytes.saturating_add(text.len());
        if self.graph_bytes > MAX_GRAPH_BYTES {
            return Err(issue(at, "source module graph exceeds total byte limit"));
        }
        let base = self.next_base;
        // A distinct byte position for each file's EOF, including empty files.
        self.next_base += text.len() + 1;
        let label = path.display().to_string();
        self.sources.files.push(SourceFile {
            path,
            base,
            text,
            label,
        });
        Ok(base)
    }

    fn visit(
        &mut self,
        path: PathBuf,
        import: Option<usize>,
        source: Option<Arc<str>>,
        overlay: Option<(usize, ModuleSyntax)>,
    ) -> Result<usize, Error> {
        if let Some(&index) = self.complete.get(&path) {
            return Ok(index);
        }
        let at = import.unwrap_or(0);
        if let Some(first) = self.active.iter().position(|x| x.path == path) {
            let mut chain = self.active[first..]
                .iter()
                .map(|x| x.path.display().to_string())
                .collect::<Vec<_>>();
            chain.push(path.display().to_string());
            let mut d = Diagnostic::new(
                Category::Resolution,
                Span::at(at),
                format!("source import cycle: {}", chain.join(" -> ")),
            );
            d.related
                .extend(self.active[first + 1..].iter().filter_map(|x| {
                    x.import.map(|i| Related {
                        span: Span::at(i),
                        label: format!("imports {}", x.path.display()),
                    })
                }));
            return Err(d.into_error());
        }
        if self.active.len() >= MAX_DEPTH {
            return Err(issue(at, "source import depth limit exceeded"));
        }
        if self.sources.files.len() >= MAX_FILES {
            return Err(issue(at, "source module file count limit exceeded"));
        }
        let text = match source {
            Some(source) => source,
            None => match self.migration_sources.as_ref().and_then(|s| s.get(&path)) {
                Some(source) => Arc::clone(source),
                None => read_source(&path, at)?,
            },
        };
        let (base, mut syntax) = match overlay {
            Some(overlay) => overlay,
            None => {
                let base = self.source(path.clone(), text.clone(), at)?;
                let syntax = if let Some(cache) = &mut self.repl_cache {
                    let mut syntax = ModuleSyntax::empty(SyntaxPolicy::Canonical);
                    cache.append(&mut syntax, text.clone(), base)?;
                    syntax
                } else {
                    self.profile.read(&text, base, import.is_none())?
                };
                (base, syntax)
            }
        };
        if import.is_none() {
            self.root_text = Some(text.clone());
        }
        self.active.push(Active {
            path: path.clone(),
            import,
        });
        let mut dependencies = Vec::new();
        let mut interfaces = Vec::new();
        let mut imports = Vec::new();
        for import in syntax.imports()? {
            let target = if builtins::module_items(&import.path).is_some() {
                ImportTarget::Native(import.path.clone())
            } else {
                let from = self
                    .sources
                    .file_at(import.start)
                    .map_or(path.as_path(), |src| src.path.as_path());
                let dep = canonical_import(from, &import.path, import.start)?;
                let index = self.visit(dep.clone(), Some(import.start), None, None)?;
                if !dependencies.contains(&dep) {
                    dependencies.push(dep.clone());
                }
                interfaces.push(ImportedModule {
                    path: import.path.clone(),
                    members: self.files[index].members.clone(),
                });
                ImportTarget::Source(dep)
            };
            imports.push(LoadedImport {
                importer: path.clone(),
                alias: import.alias,
                path: import.path,
                target,
                start: import.start,
            });
        }
        let tag = namespace(&path);
        let metadata = self.migration_sources.is_some() || (self.formatting && import.is_none());
        let program = syntax.parse(Some(&tag), &interfaces, metadata)?;
        if import.is_some() && program.entry.is_some() {
            return Err(issue(
                program.entry_start.unwrap_or(base),
                format!(
                    "source library {} cannot contain an executable script entry",
                    path.display()
                ),
            ));
        }
        let members = program.module_members();
        self.active.pop();
        let index = self.files.len();
        self.files.push(LoadedFile {
            path: path.clone(),
            program,
            members,
            deps: dependencies,
            imports,
        });
        self.complete.insert(path, index);
        Ok(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::{self, Mode, Policy};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            loop {
                let dir = std::env::temp_dir().join(format!(
                    "flux-043-loader-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&dir) {
                    Ok(()) => return Self(dir),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("{e}"),
                }
            }
        }
        fn put(&self, path: &str, source: &str) -> PathBuf {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, source).unwrap();
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn local_diamond_has_one_canonical_initializer_and_typed_root() {
        let fx = Fixture::new();
        fx.put("shared.flx", "k:n := 4n\n>> (k)\n");
        fx.put(
            "left.flx",
            "<< \"./shared.flx\" : s\nvalue:n := s.k\n>> (value)\n",
        );
        fx.put(
            "sub/right.flx",
            "<< \"../shared.flx\" : s\nvalue:n := + s.k 1n\n>> (value)\n",
        );
        let main = fx.put(
            "main.flx",
            r#"
            << "./left.flx" : a
            << "./sub/right.flx" : b
            ! =>
                + a.value b.value
        "#,
        );
        let loaded = load(main).unwrap();
        assert_eq!(loaded.module_inputs.len(), 4);
        assert_eq!(loaded.sources.files().len(), 4);
        assert_eq!(loaded.program.defs.len(), 3);
        let ready = semantic::prepare_modules(
            &loaded.program,
            Mode::Script,
            Policy::TypedOnly,
            &loaded.module_inputs,
        )
        .unwrap();
        assert_eq!(ready.run().unwrap().status, 9);
    }

    #[test]
    fn original_file_paths_report_cycles_and_executable_library() {
        let fx = Fixture::new();
        let a = fx.put("a.flx", "\n<< \"./b.flx\"\n");
        fx.put("b.flx", "\n\n<< \"./a.flx\"\n");
        let cycle = load(&a).unwrap_err().diagnostic();
        assert!(
            cycle.contains("b.flx:3:")
                && cycle.contains("source import cycle")
                && cycle.contains("a.flx:2:"),
            "{cycle}"
        );

        fx.put("b.flx", "\n! =>\n    ()\n");
        let entry = load(&a).unwrap_err().diagnostic();
        assert!(
            entry.contains("b.flx:2:") && entry.contains("executable script entry"),
            "{entry}"
        );
    }

    #[test]
    fn rejects_remote_absolute_and_nonregular_source_imports() {
        let fx = Fixture::new();
        let main = fx.0.join("root.flx");
        // Use source spellings valid on every runner: raw Windows paths can
        // contain backslashes that would be parsed as string escapes instead.
        for target in [
            "https://example.invalid/a.flx",
            "/flux-test-root/a.flx",
            "C:/flux-test-root/a.flx",
        ] {
            let source = format!("<< \"{target}\" : a\n");
            let err = load_virtual(&main, &source).unwrap_err().diagnostic();
            assert!(err.contains("local relative .flx path"), "{err}");
        }
        fs::create_dir(fx.0.join("dir.flx")).unwrap();
        let err = load_virtual(&main, "<< \"./dir.flx\" : d\n")
            .unwrap_err()
            .diagnostic();
        assert!(err.contains("not a regular file"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn canonical_symlink_imports_are_parsed_once() {
        let fx = Fixture::new();
        let real = fx.put("lib.flx", "x:n := 1n\n>> (x)\n");
        std::os::unix::fs::symlink(real, fx.0.join("other.flx")).unwrap();
        let main = fx.put(
            "main.flx",
            r#"
            << "lib.flx" : a
            << "other.flx" : b
            ! =>
                + a.x b.x
        "#,
        );
        let loaded = load(main).unwrap();
        assert_eq!(loaded.sources.files().len(), 2);
        assert_eq!(loaded.module_inputs.last().unwrap().dependencies.len(), 1);
        assert_eq!(loaded.program.defs.len(), 1);
    }

    #[test]
    fn virtual_parts_resolve_identical_spelling_from_each_origins_directory() {
        let fx = Fixture::new();
        fx.put("one/util.flx", "val:n := 4n\n>> (val)\n");
        fx.put("two/util.flx", "val:n := 5n\n>> (val)\n");
        let main = fx.0.join("virtual.flx");
        let a = fx.0.join("one/chunk.flx");
        let b = fx.0.join("two/chunk.flx");
        let parts = [
            (a, "<< \"./util.flx\" : a".into()),
            (b, "<< \"./util.flx\" : b\n! =>\n    + a.val b.val".into()),
        ];
        let loaded = load_virtual_parts(&main, &parts).unwrap();
        assert_eq!(loaded.module_inputs.len(), 3);
        assert_eq!(loaded.sources.files().len(), 4);
        let ready = semantic::prepare_modules(
            &loaded.program,
            Mode::Script,
            Policy::TypedOnly,
            &loaded.module_inputs,
        )
        .unwrap();
        assert_eq!(ready.run().unwrap().status, 9);
    }

    #[test]
    fn layout_modules_share_tokens_between_import_discovery_and_typed_parsing() {
        let fx = Fixture::new();
        fx.put(
            "library.flx",
            "plus(a,b:n):n :=\n    total := + a b\n    total\n>> (plus)\n",
        );
        let root = fx.put(
            "main.flx",
            "prior := =>\n    base := 1n\n    base\n<< \"./library.flx\" : m\n! =>\n    m.plus prior 4n\n",
        );
        let loaded = load(root).unwrap();
        assert_eq!(loaded.imports().len(), 1);
        let ready = semantic::prepare_modules(
            &loaded.program,
            Mode::Script,
            Policy::TypedOnly,
            &loaded.module_inputs,
        )
        .unwrap();
        assert_eq!(ready.run().unwrap().status, 5);
    }

    #[test]
    fn each_virtual_part_flushes_its_layout_before_the_next_part() {
        let fx = Fixture::new();
        let root = fx.0.join("virtual.flx");
        let parts = [
            (fx.0.join("function.flx"), "copy(a:n):n :=\n    a".into()),
            (fx.0.join("value.flx"), "    value:n := copy 7n".into()),
            (fx.0.join("action.flx"), "! =>\n    value".into()),
        ];
        let loaded = load_repl_parts(&root, &parts).unwrap();
        assert_eq!(loaded.program.defs.len(), 2);
        let ready = semantic::prepare_modules(
            &loaded.program,
            Mode::Script,
            Policy::TypedOnly,
            &loaded.module_inputs,
        )
        .unwrap();
        assert_eq!(ready.run().unwrap().status, 7);
    }

    #[test]
    fn cached_repl_layout_reuses_fragments_but_refreshes_imported_arity() {
        let fx = Fixture::new();
        let root = fx.0.join("virtual.flx");
        let lib = fx.put("dep.flx", "read(a:n):n := a\n>> (read)\n");
        let parts = [
            (root.clone(), "<< \"./dep.flx\" : dep".into()),
            (root.clone(), "copy => dep.read".into()),
            (root.clone(), "! =>\n    copy 7n".into()),
        ];
        let mut cache = ReplSourceCache::default();
        for hits in [0, 4] {
            let loaded = load_repl_parts_cached(&root, &parts, &mut cache).unwrap();
            let ready = semantic::prepare_modules(
                &loaded.program,
                Mode::Script,
                Policy::TypedOnly,
                &loaded.module_inputs,
            )
            .unwrap();
            assert_eq!(ready.run().unwrap().status, 7);
            assert_eq!(cache.hits, hits);
        }

        // Existing root fragments retain the same normalized tokens; their
        // callable arities must nevertheless come from today's import.
        fs::write(&lib, "read(a,b:n):n := + a b\n>> (read)\n").unwrap();
        let mut updated = parts;
        updated[2].1 = "! =>\n    copy 7n 5n".into();
        let loaded = load_repl_parts_cached(&root, &updated, &mut cache).unwrap();
        let ready = semantic::prepare_modules(
            &loaded.program,
            Mode::Script,
            Policy::TypedOnly,
            &loaded.module_inputs,
        )
        .unwrap();
        assert_eq!(ready.run().unwrap().status, 12);
        assert_eq!(cache.hits, 6);
    }

    #[test]
    fn cached_repl_layout_refreshes_imported_callback_roles_at_the_same_arity() {
        let fx = Fixture::new();
        let root = fx.0.join("virtual.flx");
        let marked = "apply(f/1: n -> n, x: n): n := @ f x\n>> (apply)\n";
        let lib = fx.put("dep.flx", marked);
        let parts = [
            (root.clone(), "<< \"./dep.flx\" : dep".into()),
            (root.clone(), "bump : n -> n => + . 1n".into()),
            (root.clone(), "! =>\n    dep.apply bump 3n".into()),
        ];
        let mut cache = ReplSourceCache::default();
        for _ in 0..2 {
            let loaded = load_repl_parts_cached(&root, &parts, &mut cache).unwrap();
            let ready = semantic::prepare_modules(
                &loaded.program,
                Mode::Script,
                Policy::TypedOnly,
                &loaded.module_inputs,
            )
            .unwrap();
            assert_eq!(ready.run().unwrap().status, 4);
        }
        assert!(cache.hits > 0);
        fs::write(&lib, marked.replace("f/1", "f")).unwrap();
        let result = load_repl_parts_cached(&root, &parts, &mut cache);
        assert!(matches!(result, Err(e) if e.diagnostic().contains("missing operand 2")));
    }

    #[test]
    fn cached_repl_layout_rebases_identical_text_for_each_origin() {
        let fx = Fixture::new();
        let root = fx.0.join("virtual.flx");
        let first = fx.0.join("first.flx");
        let second = fx.0.join("second.flx");
        let source: Arc<str> = r#"value:n := "text""#.into();
        let mut cache = ReplSourceCache::default();
        load_repl_parts_cached(&root, &[(first, source.clone())], &mut cache).unwrap();
        let parts = [
            (root.clone(), Arc::from("-- a preceding fragment")),
            (second, source),
        ];
        let load_and_check = |loaded: LoadedProgram| {
            let error = match semantic::prepare_modules(
                &loaded.program,
                Mode::Inspection,
                Policy::TypedOnly,
                &loaded.module_inputs,
            ) {
                Err(error) => error,
                Ok(_) => panic!("a string cannot satisfy a natural annotation"),
            };
            loaded.diagnostic(&error)
        };
        let cold_parts = parts
            .clone()
            .map(|(path, source)| (path, source.to_string()));
        let cold = load_and_check(load_repl_parts(&root, &cold_parts).unwrap());
        let warm = load_and_check(load_repl_parts_cached(&root, &parts, &mut cache).unwrap());
        assert_eq!(warm, cold);
        assert!(warm.contains("second.flx"), "{warm}");
        assert_eq!(cache.hits, 1);
    }

    #[test]
    fn lexical_virtual_parts_can_split_explicit_delimiters_and_prefix_applications() {
        let fx = Fixture::new();
        let root = fx.0.join("virtual.flx");
        let parts = [
            (fx.0.join("head.flx"), "delta := + 1n".into()),
            (fx.0.join("body.flx"), " 2n\ninc(a:n):n := (+ a".into()),
            (fx.0.join("tail.flx"), "    delta)\n! =>\n    inc 5n".into()),
        ];
        let loaded = load_virtual_parts(&root, &parts).unwrap();
        let ready = semantic::prepare_modules(
            &loaded.program,
            Mode::Script,
            Policy::TypedOnly,
            &loaded.module_inputs,
        )
        .unwrap();
        assert_eq!(ready.run().unwrap().status, 8);
    }

    #[test]
    fn formatting_layout_uses_loaded_arity_and_stays_in_root_file() {
        let fx = Fixture::new();
        fx.put("library.flx", ">> (plus)\nplus(a,b:n):n := + a b\n");
        let source = "<< \"./library.flx\" : m\nval := m.plus 1n (+ 2n 3n)\n";
        fx.put("root.flx", source);
        let root = fx.0.join("root.flx");
        assert!(load(&root)
            .unwrap()
            .program
            .formatting_applications()
            .is_empty());
        let loaded = load_for_format_with_syntax(&root, SyntaxPolicy::Canonical).unwrap();
        let apps = loaded.program.formatting_applications();
        assert_eq!(apps.len(), 2);
        assert_eq!(&source[apps[0].operator.clone()], "+");
        assert_eq!(&source[apps[1].operator.clone()], "m.plus");
        assert_eq!(&source[apps[1].operands[1].clone()], "(+ 2n 3n)");
    }
}
