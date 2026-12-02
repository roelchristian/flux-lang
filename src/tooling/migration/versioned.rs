//! Explicit forward conversion. All candidates are checked as one overlay at
//! the original path identities; no program is evaluated or file replaced.
use super::{
    alias_edits, apply_edits, checked, import_math_can_shadow, math_qualifier, spaced_op, Edit,
};
use crate::{
    builtins,
    diagnostic::{Category, Diagnostic, Span},
    lexer::{lex_canonical, migration_token_scopes, textus_boundary},
    modules::{self, LoadedProgram, SourceFile},
    parser::{applicatio_migration_derivative_edge, MigrationProfile},
    semantic::Prepared,
    Error, PathError, LANGUAGE_DRAFT,
};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

pub const MIGRATION_SOURCES: &str =
    "0.40–0.77, 0.85–0.88, or current (the 0.78–0.84 readers are unavailable)";

/// Complete replacement text for one changed source at its original path.
#[derive(Clone, Debug)]
pub struct MigrationFile {
    pub path: PathBuf,
    pub source: String,
}

/// The original root and deterministic, independently checked source overlays.
#[derive(Clone, Debug)]
pub struct MigrationGraph {
    pub root: PathBuf,
    pub from: String,
    pub to: &'static str,
    pub files: Vec<MigrationFile>,
}

type Sources = HashMap<PathBuf, Arc<str>>;

fn profile(version: &str) -> Option<MigrationProfile> {
    if version == "current"
        || (version == LANGUAGE_DRAFT && !matches!(version, "0.86" | "0.87" | "0.88"))
    {
        return Some(MigrationProfile::Current);
    }
    let minor = version.strip_prefix("0.")?;
    let n = minor.parse::<u8>().ok()?;
    if minor.len() != 2 || !minor.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(match n {
        40 => MigrationProfile::Concordia,
        41 => MigrationProfile::Ordo,
        42..=45 => MigrationProfile::ViciniaOldArity,
        46..=47 => MigrationProfile::Vicinia,
        48..=51 => MigrationProfile::PreTextus,
        52..=71 => MigrationProfile::PreBrevitas {
            comprehensions: n == 71,
        },
        72..=77 => MigrationProfile::PreMorphology,
        85..=86 => MigrationProfile::PreConcordiaIV,
        87 => MigrationProfile::PreApplicatio,
        88 => MigrationProfile::PreEconomia,
        _ => return None,
    })
}

fn migration_error(loaded: &LoadedProgram, at: usize, reason: &str) -> PathError {
    PathError::semantic(
        loaded,
        Diagnostic::new(Category::MigrationBoundary, Span::at(at), reason).into_error(),
    )
}

fn sources(loaded: &LoadedProgram) -> Sources {
    loaded
        .sources
        .files()
        .iter()
        .map(|file| (file.path.clone(), Arc::clone(&file.text)))
        .collect()
}

fn same_contract(old: &Prepared<'_>, new: &Prepared<'_>) -> bool {
    let left = old.module_interfaces();
    let right = new.module_interfaces();
    left.len() == right.len()
        && left.iter().zip(right).all(|(a, b)| {
            a.path == b.path
                && a.dependencies == b.dependencies
                && a.exports.len() == b.exports.len()
                && a.exports.iter().zip(&b.exports).all(|(a, b)| {
                    a.member == b.member
                        && a.symbol == b.symbol
                        && a.scheme == b.scheme
                        && a.nominal == b.nominal
                        && a.row == b.row
                        && a.constructor == b.constructor
                        && a.shape_signature == b.shape_signature
                        && a.action_effects == b.action_effects
                        && a.action_effect_parameters == b.action_effect_parameters
                })
        })
}

fn plan(
    loaded: &LoadedProgram,
    file: &SourceFile,
    selected: MigrationProfile,
) -> Result<String, Error> {
    let source = &file.text;
    let base = file.base;
    let mut edits = loaded
        .program
        .legacy_key_separations()
        .iter()
        .copied()
        .filter(|at| (base..base + source.len()).contains(at))
        .map(|at| Edit {
            span: at - base..at - base,
            replacement: " ".into(),
        })
        .collect::<Vec<_>>();
    for span in loaded.program.legacy_application_callees() {
        if base <= span.start && span.end <= base + source.len() {
            let (start, end) = (span.start - base, span.end - base);
            edits.extend([
                Edit {
                    span: start..start,
                    replacement: "(".into(),
                },
                Edit {
                    span: end..end,
                    replacement: ")".into(),
                },
            ]);
        }
    }
    let raw = selected
        .lex(source)
        .map_err(|error| error.offset_by(base))?;
    // Compare top-level token boundaries before and after migration. An
    // interpolation is one outer token, so repairs inside it belong only
    // to the final candidate checked against the original HIR.
    let mut boundaries = BTreeSet::new();
    let mut field_gaps = BTreeSet::new();
    migration_token_scopes(
        &raw,
        selected.block_comments(),
        |field| selected.lex(field),
        |tokens, scope_base| {
            let mut gap = |at: usize| {
                if scope_base == 0 {
                    boundaries.insert(at);
                } else {
                    field_gaps.insert(scope_base + at);
                }
            };
            let selector = |text: &str| {
                text.strip_prefix('.').is_some_and(|segments| {
                    segments.split('.').all(|part| {
                        !part.is_empty()
                            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    })
                })
            };
            for (i, token) in tokens.iter().enumerate() {
                if matches!(selected, MigrationProfile::PreApplicatio)
                    && applicatio_migration_derivative_edge(tokens, i)
                {
                    gap(token.start);
                }
                let Some(left) = i.checked_sub(1).and_then(|prev| tokens.get(prev)) else {
                    continue;
                };
                if left.end != token.start {
                    continue;
                }
                let (head, suffix) = (left.text.as_str(), token.text.as_str());
                let next = tokens.get(i + 1);
                let attached = |spelling: &str| {
                    next.is_some_and(|n| n.text == spelling && token.end == n.start)
                };
                if !selected.block_comments() && head.ends_with('{') && suffix.starts_with('-')
                    || matches!((head, suffix), ("#*", "[") | (".:", "#["))
                    || crate::parser::seeded_derivation_pair(head, suffix)
                    || (head == "."
                        && suffix == "["
                        && crate::parser::projection_bundle_close(tokens, i - 1).is_some())
                    || (head == ":" && suffix == "[" && attached("]"))
                    || (selector(head)
                        && suffix == "?"
                        && next.is_some_and(|n| selector(&n.text) && token.end == n.start))
                {
                    gap(token.start);
                }
            }
        },
    )
    .map_err(|e| e.offset_by(base))?;
    edits.extend(field_gaps.into_iter().map(|at| Edit {
        span: at..at,
        replacement: " ".into(),
    }));
    if matches!(
        selected,
        MigrationProfile::PreConcordiaIV
            | MigrationProfile::PreApplicatio
            | MigrationProfile::PreEconomia
    ) {
        edits.extend(boundaries.iter().map(|&at| Edit {
            span: at..at,
            replacement: " ".into(),
        }));
        return apply_edits(source, &mut edits).map_err(|err| err.offset_by(base));
    }
    let early = matches!(
        selected,
        MigrationProfile::Concordia | MigrationProfile::Ordo
    );
    let aliases = if matches!(selected, MigrationProfile::Concordia) {
        alias_edits(loaded, source, &raw, base)?
    } else {
        Default::default()
    };
    let needs_math = aliases.values().any(|site| site.canonical == "math.sqrt");
    let (qualifier, add_math) = if needs_math {
        math_qualifier(loaded, &file.path, &raw)
    } else {
        ("math".into(), false)
    };
    if add_math {
        // Inserting a native owner can change another file's lexical bindings;
        // the older 0.40 utility can propose the import for manual review.
        let note = if import_math_can_shadow(loaded)? {
            "adding Math could change a native error constructor owner"
        } else {
            "the candidate needs a new Math import"
        };
        return Err(
            Error::new(base, format!("cannot safely migrate automatically: {note}"))
                .with_help("apply the reviewed 0.40 migration to this file before retrying"),
        );
    }
    let source_end = base + source.len();
    for &at in loaded.program.legacy_tacit_residuals() {
        if (base..source_end).contains(&at) {
            edits.push(Edit {
                span: at - base..at - base,
                replacement: "/1".into(),
            });
        }
    }
    for (i, token) in raw.iter().enumerate() {
        if let Some(site) = aliases.get(&i) {
            let spelling = if site.canonical == "math.sqrt" {
                format!("{qualifier}.sqrt")
            } else {
                site.canonical.into()
            };
            edits.push(Edit {
                span: token.start..token.end,
                replacement: spaced_op(&raw, i, &spelling),
            });
            continue;
        }
        if early {
            if let Some(spelling) = builtins::historical_modifier_replacement(&token.text) {
                edits.push(Edit {
                    span: token.start..token.end,
                    replacement: spaced_op(&raw, i, spelling),
                });
            }
        }
    }
    for pair in raw.windows(2) {
        let [left, right] = pair else { unreachable!() };
        if left.end != right.start {
            continue;
        }
        let textus = !matches!(
            selected,
            MigrationProfile::PreBrevitas { .. } | MigrationProfile::PreMorphology
        );
        let adjacent_quotes = left.text == "\"\"" && right.text.starts_with('"');
        let attached_axis = right.text == "["
            && matches!(
                left.text.as_str(),
                "@:" | "@/"
                    | "/:"
                    | "\\:"
                    | "+/"
                    | "*/"
                    | ">/"
                    | "</"
                    | "@[]"
                    | ".:"
                    | ".="
                    | "\\|:"
            )
            && !matches!(selected, MigrationProfile::PreMorphology);
        // Old reductions could be followed immediately by a parenthesised
        // sequence, callable, or selector. Do not invent a mapped reduction.
        let attached_mapper = matches!(left.text.as_str(), "+/" | "*/")
            && (right.text == "("
                || right.text.starts_with('.')
                || right.text.starts_with(|c: char| c.is_ascii_lowercase()));
        let prefix_window = left.text == "@"
            && right.text == "["
            && matches!(
                selected,
                MigrationProfile::Concordia
                    | MigrationProfile::Ordo
                    | MigrationProfile::Vicinia
                    | MigrationProfile::ViciniaOldArity
            );
        if textus && (textus_boundary(left, right) || adjacent_quotes)
            || attached_axis
            || attached_mapper
            || prefix_window
        {
            boundaries.insert(right.start);
        }
    }
    // Detect compounds (including selectors) which consumed a historical
    // token boundary in the modern lexer. Known pre-Textus string collisions
    // were handled above so the modern scanner can safely read the candidate.
    let mut boundary_edits = boundaries
        .iter()
        .map(|&at| Edit {
            span: at..at,
            replacement: " ".into(),
        })
        .collect::<Vec<_>>();
    let separated = apply_edits(source, &mut boundary_edits).map_err(|e| e.offset_by(base))?;
    let current = lex_canonical(&separated).map_err(|e| e.offset_by(base))?;
    let mut shift = 0;
    let mut token = 0;
    for pair in raw.windows(2).filter(|pair| pair[0].end == pair[1].start) {
        let at = pair[1].start;
        if boundaries.contains(&at) {
            shift += 1;
            continue;
        }
        while current
            .get(token)
            .is_some_and(|token| token.end <= at + shift)
        {
            token += 1;
        }
        if current
            .get(token)
            .is_some_and(|token| token.start < at + shift)
        {
            edits.push(Edit {
                span: at..at,
                replacement: " ".into(),
            });
        }
    }
    edits.extend(boundary_edits);
    apply_edits(source, &mut edits).map_err(|e| e.offset_by(base))
}

fn candidate(path: &Path, from: &str) -> Result<(LoadedProgram, Sources), String> {
    let selected = profile(from).ok_or_else(|| {
        format!("unsupported migration source {from:?}; supported: {MIGRATION_SOURCES}; use the pinned historical tool for other drafts")
    })?;
    let old = modules::load_migration_graph(path, selected, Sources::new())
        .map_err(|error| error.diagnostic())?;
    let original = checked(&old).map_err(|error| error.diagnostic())?;
    let original_sources = sources(&old);
    let laid = if matches!(selected, MigrationProfile::Concordia) {
        let mut revised = original_sources.clone();
        for file in old.sources.files() {
            let text = super::super::ordo::migrate_source(&old, &file.text, file.base).map_err(
                |error| PathError::semantic(&old, error.offset_by(file.base)).diagnostic(),
            )?;
            revised.insert(file.path.clone(), text.into());
        }
        Some(
            modules::load_migration_graph(&old.root, selected, revised)
                .map_err(|error| error.diagnostic())?,
        )
    } else {
        None
    };
    let basis = laid.as_ref().unwrap_or(&old);
    let mut overlays = sources(basis);
    if !matches!(selected, MigrationProfile::Current) {
        for file in basis.sources.files() {
            let text = plan(basis, file, selected)
                .map_err(|error| PathError::semantic(basis, error).diagnostic())?;
            overlays.insert(file.path.clone(), text.into());
        }
    }
    let canonical =
        modules::load_migration_graph(&old.root, MigrationProfile::Current, overlays.clone())
            .map_err(|error| error.diagnostic())?;
    let admitted = checked(&canonical).map_err(|error| error.diagnostic())?;
    let old_edges = old
        .imports()
        .iter()
        .map(|e| (&e.importer, &e.alias, &e.path, &e.target));
    let new_edges = canonical
        .imports()
        .iter()
        .map(|e| (&e.importer, &e.alias, &e.path, &e.target));
    if !old_edges.eq(new_edges)
        || !same_contract(&original, &admitted)
        || !original
            .hir()
            .expect("typed only")
            .same_migration_execution(admitted.hir().expect("typed only"))
    {
        return Err(migration_error(&old, super::root_base(&old),
            "migration would change checked execution or module interfaces; convert this source manually").diagnostic());
    }
    Ok((old, overlays))
}

/// Convert one root without writing. Importing changed source requires graph
/// output, so an isolated root candidate cannot silently omit a dependency.
pub fn migrate_current(path: impl AsRef<Path>, from: &str) -> Result<String, String> {
    let (old, mut overlays) = candidate(path.as_ref(), from)?;
    if let Some(file) = old
        .sources
        .files()
        .iter()
        .find(|file| file.path != old.root && overlays[&file.path] != file.text)
    {
        return Err(format!(
            "{}: imported source needs migration; use --graph",
            file.path.display()
        ));
    }
    Ok(overlays
        .remove(&old.root)
        .expect("root candidate")
        .to_string())
}

/// Plan every changed source and validate their aggregate checked execution.
pub fn migrate_current_graph(path: impl AsRef<Path>, from: &str) -> Result<MigrationGraph, String> {
    let (old, mut overlays) = candidate(path.as_ref(), from)?;
    let mut files = old
        .sources
        .files()
        .iter()
        .filter_map(|file| {
            let text = overlays.remove(&file.path).expect("recorded overlay");
            (text != file.text).then(|| MigrationFile {
                path: file.path.clone(),
                source: text.to_string(),
            })
        })
        .collect::<Vec<_>>();
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(MigrationGraph {
        root: old.root,
        from: from.into(),
        to: LANGUAGE_DRAFT,
        files,
    })
}
