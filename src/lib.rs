//! Flux compiler and typed reference runtime.

mod api;
mod compiler;
mod core;
mod tooling;

// These facade names intentionally differ from their source directories.
#[path = "runtime/host/input.rs"]
mod csv;
#[path = "diagnostics/mod.rs"]
pub mod diagnostic;
#[path = "runtime/mod.rs"]
pub mod hir_eval;
#[path = "runtime/host/capabilities.rs"]
mod host_capabilities;
#[path = "runtime/host/fault.rs"]
mod host_fault;

// Keep the embedding API's original paths while declaring modules inside
// their owning subsystems.
pub use api::{check, eval};
pub use compiler::{
    driver as semantic, hir, infer, modules, resolve,
    syntax::{lexer, parser},
    types,
};
pub(crate) use compiler::{symbol_name, syntax::layout};
pub use core::registry as builtins;

#[allow(deprecated)]
pub use api::{
    check_path, check_path_with_syntax, check_source, check_source_with_syntax, interface_path,
    interface_path_with_syntax, run_path, run_path_with_options, run_path_with_options_and_syntax,
    run_path_with_syntax, run_source, run_source_with_options, run_source_with_options_and_syntax,
    run_source_with_syntax, PathError,
};
pub use parser::SyntaxPolicy;

pub use csv::{FsInput, OpenedInput, RuntimeInput};
pub use diagnostic::error::Error;
pub use hir_eval::{
    CancellationToken, EvaluationStats, FrameLimit, IoLimits, IoMetrics, NumericalMetrics,
    PresentationOptions, PresentedOutput, ResourceMemoryBreakdown, ResourceMetrics, ResourcePolicy,
    RuntimeOptions,
};
pub use host_capabilities::{HostCapabilities, HostCapability, HostEnvironment};
#[allow(deprecated)]
pub use tooling::{
    builtin_documentation, documentation_comments, format_path, format_path_with_syntax,
    format_source, format_source_with_syntax, migrate_current, migrate_current_graph, migrate_path,
    DocComment, MigrationFile, MigrationGraph, MigrationTarget,
};

/// Current language release, independent of the Cargo package version.
pub const LANGUAGE_DRAFT: &str = env!("FLUX_LANGUAGE_DRAFT");
/// Name of the current language draft.
pub const LANGUAGE_RELEASE: &str = env!("FLUX_LANGUAGE_RELEASE");

pub(crate) use core::standard_errors;
pub(crate) use symbol_name::visible_symbol;
