use super::formatter;
use crate::{
    modules,
    parser::{self, SyntaxPolicy},
    Error, PathError,
};

/// Parse a file and its local imports, then format only the original root text.
pub fn format_path(path: impl AsRef<std::path::Path>) -> Result<String, PathError> {
    format_path_with_syntax(path, SyntaxPolicy::Historical)
}

/// Format a root source with an explicit syntax policy for its whole graph.
pub fn format_path_with_syntax(
    path: impl AsRef<std::path::Path>,
    syntax: SyntaxPolicy,
) -> Result<String, PathError> {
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

/// Format original source without changing lexemes or adjacency-sensitive syntax.
pub fn format_source(source: &str) -> Result<String, Error> {
    format_source_with_syntax(source, SyntaxPolicy::Historical)
}

/// Format a source string under one syntax policy without executing it.
pub fn format_source_with_syntax(source: &str, syntax: SyntaxPolicy) -> Result<String, Error> {
    let program = parser::parse_with_layout_and_syntax(source, syntax)?;
    formatter::format(source, 0, program.formatting_applications(), syntax)
}
