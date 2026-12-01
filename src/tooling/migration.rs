//! Lossless source migration for historical spellings. The migration planner
//! uses bound expression origins, not substrings or reconstructed source.
mod versioned;
use crate::{
    builtins,
    lexer::{
        legacy_boundary, lex_historical as lex, lex_ordo, lex_pre_textus, lex_vicinia,
        migration_boundary, textus_boundary, vicinitas_boundary, Token,
    },
    modules::{self, ImportTarget, LoadedProgram},
    parser::{standard_owners, Expr, SyntaxId, SyntaxPolicy},
    resolve::{resolve_live, SymbolKind},
    semantic::{self, Mode, Policy},
    standard_errors, Error, PathError,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
};
pub use versioned::{migrate_current, migrate_current_graph, MigrationFile, MigrationGraph};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MigrationTarget {
    Concordia,
    Ordo,
    Signa,
    Constantia,
    Numerus,
    Vicinitas,
    Textus,
}

impl MigrationTarget {
    pub fn from_version(version: &str) -> Option<Self> {
        match version {
            "0.40" => Some(Self::Concordia),
            "0.41" => Some(Self::Ordo),
            "0.42" => Some(Self::Signa),
            "0.45" => Some(Self::Constantia),
            "0.46" => Some(Self::Numerus),
            "0.48" => Some(Self::Vicinitas),
            "0.52" => Some(Self::Textus),
            _ => None,
        }
    }
}

pub(super) struct Edit {
    pub(super) span: Range<usize>,
    pub(super) replacement: String,
}

pub(super) fn apply_edits(source: &str, edits: &mut [Edit]) -> Result<String, Error> {
    edits.sort_by_key(|edit| (edit.span.start, edit.span.end));
    let mut out = String::with_capacity(source.len());
    let mut start = 0;
    for edit in edits {
        if edit.span.start < start
            || edit.span.end < edit.span.start
            || edit.span.end > source.len()
        {
            return Err(Error::new(start, "overlapping source migration edits"));
        }
        out.push_str(&source[start..edit.span.start]);
        out.push_str(&edit.replacement);
        start = edit.span.end;
    }
    out.push_str(&source[start..]);
    Ok(out)
}

pub(super) fn root_base(loaded: &LoadedProgram) -> usize {
    loaded
        .sources
        .files()
        .iter()
        .find(|file| file.path == loaded.root)
        .expect("the original root belongs to the loaded source graph")
        .base
}

fn head_token(tokens: &[Token], span: &Range<usize>) -> Option<usize> {
    let start = tokens.partition_point(|token| token.start < span.start);
    tokens[start..]
        .iter()
        // A grouped compound or reference shares its whole authored range.
        .position(|token| !matches!(token.text.as_str(), "(" | "&"))
        .map(|offset| start + offset)
        .filter(|&i| tokens[i].end <= span.end)
}

struct AliasSite {
    canonical: &'static str,
    syntax: SyntaxId,
}

fn alias_edits(
    loaded: &LoadedProgram,
    source: &str,
    tokens: &[Token],
    base: usize,
) -> Result<BTreeMap<usize, AliasSite>, Error> {
    let program = &loaded.program;
    let bound = resolve_live(program)?;
    let mut edits = BTreeMap::new();
    let end = base + source.len();
    for (syntax, expr, span) in program.identified_origins() {
        let (Expr::Call(name, _) | Expr::Ref(name)) = expr else {
            continue;
        };
        let Some(replacement) = builtins::concordia_replacement(name) else {
            continue;
        };
        if span.start < base || span.end > end {
            continue;
        }
        let Some(symbol) = bound.reference_at(syntax).map(|id| bound.symbol(id)) else {
            continue;
        };
        if symbol.kind != SymbolKind::External || symbol.name != replacement {
            continue;
        }
        let local = span.start - base..span.end - base;
        if let Some(i) = head_token(tokens, &local).filter(|&i| tokens[i].text == *name) {
            edits.insert(
                i,
                AliasSite {
                    canonical: replacement,
                    syntax,
                },
            );
        }
    }
    Ok(edits)
}

fn math_qualifier<'a>(
    loaded: &'a LoadedProgram,
    root: &Path,
    tokens: &[Token],
) -> (std::borrow::Cow<'a, str>, bool) {
    let imports = loaded.imports().iter().filter(|i| i.importer == root);
    if let Some(native) = imports
        .clone()
        .find(|i| i.target == ImportTarget::Native("math".into()))
    {
        return (native.alias.as_str().into(), false);
    }
    if !imports.clone().any(|i| i.alias == "math") {
        return ("math".into(), true);
    }
    let mut n = 1;
    loop {
        let candidate = format!("concordia_math{n}");
        if !imports.clone().any(|i| i.alias == candidate)
            && !tokens.iter().any(|token| {
                token
                    .text
                    .split_once('.')
                    .is_some_and(|(qualifier, _)| qualifier == candidate)
            })
        {
            return (candidate.into(), true);
        }
        n += 1;
    }
}

fn import_math_can_shadow(loaded: &LoadedProgram) -> Result<bool, Error> {
    // Native constructors are visible unqualified. Adding Math would change
    // the owner of an overlapping name (such as `range` from Statistica),
    // including inside a linked dependency. Do not guess whether each
    // occurrence denotes a constructor, field, or user binding.
    for variant in standard_errors::variants("numerr") {
        let overlapping_owner = loaded
            .program
            .imports
            .iter()
            .flat_map(|module| standard_owners(module))
            .any(|owner| {
                *owner != "numerr" && standard_errors::lookup(owner, variant.name).is_some()
            });
        if overlapping_owner {
            for file in loaded.sources.files() {
                if lex(&file.text)
                    .map_err(|error| error.offset_by(file.base))?
                    .iter()
                    .any(|token| token.text == variant.name)
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn unsafe_binding(base: usize, token: &Token, canonical: &str) -> Error {
    Error::new(
        base + token.start,
        format!(
            "cannot safely migrate `{}` to `{canonical}`: the replacement changes lexical resolution or call structure",
            token.text
        ),
    )
    .with_excerpt(base + token.end)
    .with_help("disambiguate the shadowing name or retain this compatibility spelling")
}

fn verify_alias_bindings(
    original: &LoadedProgram,
    rewritten: &str,
    aliases: &BTreeMap<usize, AliasSite>,
    tokens: &[Token],
    base: usize,
) -> Result<(), Error> {
    let first_failure = || {
        let (i, site) = aliases.first_key_value().expect("a rewritten alias exists");
        unsafe_binding(base, &tokens[*i], site.canonical)
    };
    let candidate = modules::load_virtual_historical_for_migration(&original.root, rewritten)
        .map_err(|_| first_failure())?;
    let bound = resolve_live(&candidate.program).map_err(|_| first_failure())?;
    // Alias replacements keep lexical arities. Changing expression shape
    // would invalidate the postorder positions used for auditing.
    if original.program.identified_expressions().count()
        != candidate.program.identified_expressions().count()
    {
        return Err(first_failure());
    }
    for (i, site) in aliases {
        let same_builtin = bound.reference_at(site.syntax).is_some_and(|id| {
            let symbol = bound.symbol(id);
            symbol.kind == SymbolKind::External && symbol.name == site.canonical
        });
        if !same_builtin {
            return Err(unsafe_binding(base, &tokens[*i], site.canonical));
        }
    }
    Ok(())
}

fn spaced_op(tokens: &[Token], i: usize, op: &str) -> String {
    let token = &tokens[i];
    let separate_left = i > 0
        && tokens[i - 1].end == token.start
        && !matches!(tokens[i - 1].text.as_str(), "&" | "(" | "[" | "#[");
    let separate_right = tokens.get(i + 1).is_some_and(|next| {
        next.start == token.end && !matches!(next.text.as_str(), ")" | "]" | "}" | ";" | ",")
    });
    format!(
        "{}{op}{}",
        if separate_left { " " } else { "" },
        if separate_right { " " } else { "" }
    )
}

fn concordia(loaded: &LoadedProgram, keep_forks: bool) -> Result<String, Error> {
    let source = loaded.root_source();
    let base = root_base(loaded);
    let tokens = lex(source).map_err(|error| error.offset_by(base))?;
    // Do not turn a first-class/possibly captured combiner into a direct
    // prefix call. That could change which callable is invoked and when.
    if let Some(token) = tokens
        .iter()
        .find(|t| t.text == "@?" || !keep_forks && t.text == "@*")
    {
        return Err(Error::new(
            base + token.start,
            format!("cannot safely migrate first-class tacit `{}` automatically", token.text),
        )
        .with_excerpt(base + token.end)
        .with_help(
            "use direct prefix application for a statically known combiner; retain an explicit              generalized fork for a computed combiner, adding `.` as the hook's first branch",
        ));
    }
    let aliases = alias_edits(loaded, source, &tokens, base)?;
    if aliases.is_empty() {
        return canonical_boundaries(source).map_err(|error| error.offset_by(base));
    }
    let (qualifier, add_math) = if aliases.values().any(|site| site.canonical == "math.sqrt") {
        math_qualifier(loaded, &loaded.root, &tokens)
    } else {
        ("math".into(), false)
    };
    let mut edits: Vec<_> = aliases
        .iter()
        .map(|(&i, site)| {
            let token = &tokens[i];
            let op = site.canonical;
            let canonical = (op == "math.sqrt").then(|| format!("{qualifier}.sqrt"));
            Edit {
                span: token.start..token.end,
                replacement: spaced_op(&tokens, i, canonical.as_deref().unwrap_or(op)),
            }
        })
        .collect();
    if add_math {
        if import_math_can_shadow(loaded)? {
            let (&i, _) = aliases
                .iter()
                .find(|(_, site)| site.canonical == "math.sqrt")
                .expect("only the square root replacement requires importing Math");
            let token = &tokens[i];
            return Err(Error::new(
                base + token.start,
                "cannot safely add the Math import: it could change a native error constructor's owner",
            )
            .with_excerpt(base + token.end)
            .with_help("qualify any ambiguous constructors before adding the Math import"));
        }
        let newline = if source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        edits.push(Edit {
            span: 0..0,
            replacement: if qualifier == "math" {
                format!("<< \"math\"{newline}")
            } else {
                format!("<< \"math\" : {qualifier}{newline}")
            },
        });
    }
    let rewritten = apply_edits(source, &mut edits).map_err(|error| error.offset_by(base))?;
    verify_alias_bindings(loaded, &rewritten, &aliases, &tokens, base)?;
    canonical_boundaries(&rewritten).map_err(|error| error.offset_by(base))
}

// Keep the entire historical token stream, adding a separator only where
// a registered compound would otherwise consume part of the next token.
fn canonical_boundaries(source: &str) -> Result<String, Error> {
    let tokens = lex(source)?;
    let mut edits: Vec<_> = tokens
        .windows(2)
        .filter(|pair| migration_boundary(source, &pair[0], &pair[1], false))
        .map(|pair| Edit {
            span: pair[1].start..pair[1].start,
            replacement: " ".to_owned(),
        })
        .collect();
    apply_edits(source, &mut edits)
}

/// Migrate the original root of a source graph. This never writes a file or
/// executes its program. Imports are loaded for lexical and arity resolution;
/// their authored source remains untouched.
pub fn migrate_path(path: impl AsRef<Path>, target: MigrationTarget) -> Result<String, PathError> {
    match target {
        MigrationTarget::Concordia => {
            let loaded = modules::load_historical_for_migration(path.as_ref(), false)?;
            concordia(&loaded, false).map_err(|error| PathError::semantic(&loaded, error))
        }
        MigrationTarget::Ordo => ordo(path.as_ref()),
        MigrationTarget::Signa => symbolic(path.as_ref(), false),
        MigrationTarget::Constantia => symbolic(path.as_ref(), true),
        MigrationTarget::Numerus => numerus(path.as_ref()),
        MigrationTarget::Vicinitas => vicinitas(path.as_ref()),
        MigrationTarget::Textus => textus(path.as_ref()),
    }
}

fn checked(loaded: &LoadedProgram) -> Result<semantic::Prepared<'_>, PathError> {
    semantic::prepare_modules(
        &loaded.program,
        Mode::Script,
        Policy::TypedOnly,
        &loaded.module_inputs,
    )
    .map_err(|error| PathError::semantic(loaded, error))
}

fn numerus(path: &Path) -> Result<String, PathError> {
    use crate::diagnostic::{Category, Diagnostic, Span};

    let old = modules::load_for_numerus_migration(path)?;
    let prepared = checked(&old)?;
    let base = root_base(&old);
    let source = old.root_source();
    let mut edits: Vec<_> = old
        .program
        .legacy_tacit_residuals()
        .iter()
        .filter_map(|at| at.checked_sub(base).filter(|at| *at < source.len()))
        .map(|at| Edit {
            span: at..at,
            replacement: "/1".to_owned(),
        })
        .collect();
    let migrated = apply_edits(source, &mut edits)
        .map_err(|error| PathError::semantic(&old, error.offset_by(base)))?;
    let candidate = modules::load_pre_textus_for_migration(&old.root, Some(&migrated))?;
    let canonical = checked(&candidate)?;
    if !prepared
        .hir()
        .expect("typed-only preparation")
        .same_migration_execution(canonical.hir().expect("typed-only preparation"))
    {
        let diagnostic = Diagnostic::new(
            Category::MigrationBoundary,
            Span::at(base),
            "Numerus migration could change checked execution; write the intended arity explicitly",
        );
        return Err(PathError::semantic(&old, diagnostic.into_error()));
    }
    Ok(migrated)
}

fn vicinitas(path: &Path) -> Result<String, PathError> {
    let old = modules::load_vicinia_for_migration(path)?;
    migrate_compact_boundaries(
        &old,
        lex_vicinia,
        vicinitas_boundary,
        |path, source| modules::load_pre_textus_for_migration(path, Some(source)),
        "Vicinitas migration could change checked execution",
        "separate the legacy application and list opener as `@ [`",
    )
}

fn textus(path: &Path) -> Result<String, PathError> {
    let old = modules::load_pre_textus_for_migration(path, None)?;
    migrate_compact_boundaries(
        &old,
        lex_pre_textus,
        |_, left, right| textus_boundary(left, right),
        |path, source| modules::load_virtual_with_syntax(path, source, SyntaxPolicy::Canonical),
        "Textus migration could change checked execution",
        "separate the legacy cardinality and string opener, including in imported files",
    )
}

fn migrate_compact_boundaries(
    old: &LoadedProgram,
    lex: impl Fn(&str) -> Result<Vec<Token>, Error>,
    boundary: impl Fn(&str, &Token, &Token) -> bool,
    load: impl Fn(&Path, &str) -> Result<LoadedProgram, modules::LoadError>,
    failure: &str,
    help: &str,
) -> Result<String, PathError> {
    use crate::diagnostic::{Category, Diagnostic, Span};

    let original = checked(old)?;
    let source = old.root_source();
    let base = root_base(old);
    let tokens = lex(source).map_err(|error| PathError::semantic(old, error.offset_by(base)))?;
    let mut edits: Vec<_> = tokens
        .windows(2)
        .filter(|pair| boundary(source, &pair[0], &pair[1]))
        .map(|pair| Edit {
            span: pair[1].start..pair[1].start,
            replacement: " ".to_owned(),
        })
        .collect();
    let migrated = apply_edits(source, &mut edits)
        .map_err(|error| PathError::semantic(old, error.offset_by(base)))?;
    let candidate = load(&old.root, &migrated)?;
    let canonical = checked(&candidate)?;
    if !original
        .hir()
        .expect("typed-only preparation")
        .same_migration_execution(canonical.hir().expect("typed-only preparation"))
    {
        let at = base + edits.first().map_or(0, |edit| edit.span.start);
        let error = Diagnostic::new(Category::MigrationBoundary, Span::at(at), failure)
            .into_error()
            .with_help(help);
        return Err(PathError::semantic(old, error));
    }
    Ok(migrated)
}

fn ordo(path: &Path) -> Result<String, PathError> {
    let old = modules::load_historical_for_migration(path, true)?;
    let prepared = checked(&old)?;
    let source = super::ordo::rewrite(&old).map_err(|error| PathError::semantic(&old, error))?;
    let intermediate = (source != old.root_source())
        .then(|| modules::load_virtual_historical_for_migration(&old.root, &source))
        .transpose()?;
    let laid_out = intermediate.as_ref().unwrap_or(&old);
    let migrated =
        concordia(laid_out, true).map_err(|error| PathError::semantic(laid_out, error))?;
    // Only the root is an overlay. Dependencies must already be canonical;
    // every source edge is still resolved from its authored module directory.
    let candidate = modules::load_ordo_for_migration(&old.root, Some(&migrated))?;
    let canonical = checked(&candidate)?;
    if !prepared
        .hir()
        .expect("typed-only preparation")
        .same_migration_execution(canonical.hir().expect("typed-only preparation"))
    {
        let has_math = |program: &LoadedProgram| {
            program.imports().iter().any(|edge| {
                edge.importer == program.root && edge.target == ImportTarget::Native("math".into())
            })
        };
        let help = if !has_math(&old) && has_math(&candidate) {
            "run `flux migrate --to 0.40 FILE` first, review the added math import, then migrate that candidate to 0.41"
        } else {
            "compare the old and new program in both evaluation modes"
        };
        let mut diagnostic = crate::diagnostic::Diagnostic::new(
            crate::diagnostic::Category::MigrationBoundary,
            crate::diagnostic::Span::at(root_base(&old)),
            "migration could change checked execution; this source needs a manual conversion",
        );
        diagnostic.suggestion = Some(help.into());
        return Err(PathError::semantic(&old, diagnostic.into_error()));
    }

    Ok(migrated)
}

/// Resolve the qualified operation before considering an authored name. A
/// project can import a local module as `arr`, alias the native module, or
/// shadow `dim` and `form`. Token spelling alone cannot distinguish them.
fn array_edits(
    loaded: &LoadedProgram,
    tokens: &[Token],
    base: usize,
) -> Result<BTreeMap<usize, &'static str>, Error> {
    let array_aliases: BTreeSet<_> = loaded
        .imports()
        .iter()
        .filter(|import| {
            import.importer == loaded.root
                && matches!(&import.target, ImportTarget::Native(native) if native == "arr")
        })
        .map(|import| import.alias.as_str())
        .collect();
    let bound = resolve_live(&loaded.program)?;
    let end = base + loaded.root_source().len();
    let mut sites = BTreeMap::new();
    for (syntax, expr, span) in loaded.program.identified_origins() {
        if !matches!(expr, Expr::Call(..) | Expr::Ref(_)) || span.start < base || span.end > end {
            continue;
        }
        let Some(symbol) = bound.reference_at(syntax).map(|id| bound.symbol(id)) else {
            continue;
        };
        if symbol.kind != SymbolKind::External {
            continue;
        }
        let Some(operation) = builtins::lookup(&symbol.name) else {
            continue;
        };
        let Some(&replacement) = operation
            .aliases
            .iter()
            .find(|symbol| builtins::TENSOR_SYMBOLS.contains(symbol))
        else {
            continue;
        };
        let local = span.start - base..span.end - base;
        let Some(i) = head_token(tokens, &local) else {
            continue;
        };
        let authored = &tokens[i].text;
        let matching = match authored.split_once('.') {
            Some((qualifier, member)) => {
                array_aliases.contains(qualifier)
                    && symbol.name.strip_prefix("arr.") == Some(member)
            }
            None => matches!(
                (authored.as_str(), symbol.name.as_str()),
                ("dim", "arr.shape") | ("form", "form")
            ),
        };
        if matching {
            sites.insert(i, replacement);
        }
    }
    Ok(sites)
}

fn symbolic(path: &Path, normalize_arrays: bool) -> Result<String, PathError> {
    let old = modules::load_ordo_for_migration(path, None)?;
    let prepared = checked(&old)?;
    let source = old.root_source();
    let base = root_base(&old);
    let tokens =
        lex_ordo(source).map_err(|error| PathError::semantic(&old, error.offset_by(base)))?;
    let arrays = if normalize_arrays {
        array_edits(&old, &tokens, base)
            .map_err(|error| PathError::semantic(&old, error.offset_by(base)))?
    } else {
        BTreeMap::new()
    };
    let mut edits = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if let Some(replacement) = builtins::historical_modifier_replacement(&token.text)
            .or_else(|| arrays.get(&i).copied())
        {
            edits.push(Edit {
                span: token.start..token.end,
                replacement: spaced_op(&tokens, i, replacement),
            });
            continue;
        }
        if let Some(next) = tokens.get(i + 1) {
            if legacy_boundary(source, token, next) {
                edits.push(Edit {
                    span: next.start..next.start,
                    replacement: " ".to_owned(),
                });
            }
        }
    }
    let migrated = apply_edits(source, &mut edits)
        .map_err(|error| PathError::semantic(&old, error.offset_by(base)))?;
    let candidate = modules::load_virtual_for_pre_numerus_migration(&old.root, &migrated)?;
    let canonical = checked(&candidate)?;
    if !prepared
        .hir()
        .expect("typed-only preparation")
        .same_migration_execution(canonical.hir().expect("typed-only preparation"))
    {
        let first = edits.first().map_or(0..0, |edit| edit.span.clone());
        let start = base + first.start;
        let error = crate::diagnostic::Diagnostic::new(
            crate::diagnostic::Category::MigrationBoundary,
            crate::diagnostic::Span::at(start),
            "migration could change checked execution; this source needs a manual conversion",
        )
        .into_error()
        .with_excerpt(base + first.end)
        .with_help("confirm that the input uses 0.41 syntax; otherwise retain its spelling and migrate the affected expression by hand");
        return Err(PathError::semantic(&old, error));
    }
    Ok(migrated)
}
