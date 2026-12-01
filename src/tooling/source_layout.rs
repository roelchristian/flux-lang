use super::formatter;
use crate::{
    modules,
    parser::{self, SyntaxPolicy},
    Error, PathError,
};

/// Parse a file and its local imports, then format only the original root text.
pub fn format_path(path: impl AsRef<std::path::Path>) -> Result<String, PathError> {
    let syntax = SyntaxPolicy::Canonical;
    let loaded = modules::load_for_format_with_syntax(path, syntax)?;
    let base = loaded
        .sources
        .files()
        .iter()
        .find(|file| file.path == loaded.root)
        .map_or(0, |file| file.base);
    formatter::format(
        loaded.root_source(),
        base,
        loaded.program.formatting_applications(),
        syntax,
    )
    .map_err(|error| PathError::semantic(&loaded, error))
}

/// Compatibility wrapper; rejects historical syntax without loading.
#[deprecated(note = "use format_path; historical syntax now requires migration")]
pub fn format_path_with_syntax(
    path: impl AsRef<std::path::Path>,
    syntax: SyntaxPolicy,
) -> Result<String, PathError> {
    PathError::require_canonical(path.as_ref(), syntax)?;
    format_path(path)
}

/// Format canonical source without changing lexemes or adjacency-sensitive syntax.
pub fn format_source(source: &str) -> Result<String, Error> {
    format_source_in(source, SyntaxPolicy::Canonical)
}

/// Compatibility wrapper; rejects historical syntax without parsing.
#[deprecated(note = "use format_source; historical syntax now requires migration")]
pub fn format_source_with_syntax(source: &str, syntax: SyntaxPolicy) -> Result<String, Error> {
    syntax.require_canonical(0)?;
    format_source(source)
}

fn format_source_in(source: &str, syntax: SyntaxPolicy) -> Result<String, Error> {
    let program = parser::parse_for_format_with_profile(source, syntax)?;
    formatter::format(source, 0, program.formatting_applications(), syntax)
}

#[cfg(test)]
pub(crate) fn format_source_for_fixture(
    source: &str,
    syntax: SyntaxPolicy,
) -> Result<String, Error> {
    format_source_in(source, syntax)
}
