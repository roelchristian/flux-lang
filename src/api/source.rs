//! In-memory compilation and execution.
use crate::{
    check, eval,
    parser::{self, SyntaxPolicy},
    semantic, Error, RuntimeOptions,
};

/// Parse and type-check source under the canonical syntax policy.
pub fn check_source(source: &str) -> Result<parser::Program, Error> {
    check_source_with_syntax(source, SyntaxPolicy::default())
}

/// Parse and type-check source using an explicit syntax policy.
pub fn check_source_with_syntax(
    source: &str,
    syntax: SyntaxPolicy,
) -> Result<parser::Program, Error> {
    let program = parser::parse_with_syntax(source, syntax)?;
    check::check(&program)?;
    Ok(program)
}

/// Check and execute canonical source with default runtime options.
pub fn run_source(source: &str) -> Result<eval::Output, Error> {
    run_source_with_syntax(source, SyntaxPolicy::default())
}

/// Check and execute source with the selected syntax and default runtime options.
pub fn run_source_with_syntax(source: &str, syntax: SyntaxPolicy) -> Result<eval::Output, Error> {
    run_source_with_options_and_syntax(source, RuntimeOptions::default(), syntax)
}

/// Check and run canonical source with explicit resources and optimization policy.
pub fn run_source_with_options(
    source: &str,
    options: RuntimeOptions,
) -> Result<eval::Output, Error> {
    run_source_with_options_and_syntax(source, options, SyntaxPolicy::default())
}

/// Check and execute source with independent runtime and syntax policies.
pub fn run_source_with_options_and_syntax(
    source: &str,
    options: RuntimeOptions,
    syntax: SyntaxPolicy,
) -> Result<eval::Output, Error> {
    semantic::prepare(
        &parser::parse_with_syntax(source, syntax)?,
        semantic::Mode::Script,
        semantic::Policy::TypedOnly,
    )?
    .run_with_options(options)
}
