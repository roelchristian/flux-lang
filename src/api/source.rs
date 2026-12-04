//! In-memory compilation and execution.
use crate::{check, eval, parser, semantic, Error, RuntimeOptions};

/// Parse and type-check canonical source without evaluating.
pub fn check_source(source: &str) -> Result<parser::Program, Error> {
    let program = parser::parse(source)?;
    check::check(&program)?;
    Ok(program)
}

/// Check and execute canonical source with default runtime options.
pub fn run_source(source: &str) -> Result<eval::Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Source);
    run_source_with_options(source, RuntimeOptions::default())
}

/// Check and run canonical source with explicit resources and optimization policy.
pub fn run_source_with_options(
    source: &str,
    options: RuntimeOptions,
) -> Result<eval::Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Source);
    run_program(&parser::parse(source)?, options)
}

fn run_program(program: &parser::Program, options: RuntimeOptions) -> Result<eval::Output, Error> {
    semantic::prepare(program, semantic::Mode::Script)?.run_with_options(options)
}
