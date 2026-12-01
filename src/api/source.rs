//! In-memory compilation and execution.
use crate::{
    check, eval,
    parser::{self, SyntaxPolicy},
    semantic, Error, RuntimeOptions,
};

/// Parse and type-check canonical source without evaluating.
pub fn check_source(source: &str) -> Result<parser::Program, Error> {
    let program = parser::parse(source)?;
    check::check(&program)?;
    Ok(program)
}

/// Compatibility wrapper; rejects historical syntax without parsing.
#[deprecated(note = "use check_source; historical syntax now requires migration")]
pub fn check_source_with_syntax(
    source: &str,
    syntax: SyntaxPolicy,
) -> Result<parser::Program, Error> {
    syntax.require_canonical(0)?;
    check_source(source)
}

/// Check and execute canonical source with default runtime options.
pub fn run_source(source: &str) -> Result<eval::Output, Error> {
    run_source_with_options(source, RuntimeOptions::default())
}

/// Compatibility wrapper; rejects historical syntax without executing.
#[deprecated(note = "use run_source; historical syntax now requires migration")]
pub fn run_source_with_syntax(source: &str, syntax: SyntaxPolicy) -> Result<eval::Output, Error> {
    syntax.require_canonical(0)?;
    run_source(source)
}

/// Check and run canonical source with explicit resources and optimization policy.
pub fn run_source_with_options(
    source: &str,
    options: RuntimeOptions,
) -> Result<eval::Output, Error> {
    run_program(&parser::parse(source)?, options)
}

/// Compatibility wrapper; rejects historical syntax without executing.
#[deprecated(note = "use run_source_with_options; historical syntax now requires migration")]
pub fn run_source_with_options_and_syntax(
    source: &str,
    options: RuntimeOptions,
    syntax: SyntaxPolicy,
) -> Result<eval::Output, Error> {
    syntax.require_canonical(0)?;
    run_source_with_options(source, options)
}

fn run_program(program: &parser::Program, options: RuntimeOptions) -> Result<eval::Output, Error> {
    semantic::prepare(program, semantic::Mode::Script, semantic::Policy::TypedOnly)?
        .run_with_options(options)
}
