//! Flux compiler and typed reference runtime.

mod api;
mod core;
#[path = "runtime/host/input.rs"]
mod csv;
#[path = "diagnostics/mod.rs"]
pub mod diagnostic;
#[path = "runtime/host/fault.rs"]
mod host_fault;
#[path = "compiler/symbol_name.rs"]
mod symbol_name;
mod tooling;

#[path = "core/registry/mod.rs"]
pub mod builtins;
#[path = "api/check.rs"]
pub mod check;
#[path = "api/eval.rs"]
pub mod eval;
#[path = "compiler/hir/mod.rs"]
pub mod hir;
#[path = "runtime/mod.rs"]
pub mod hir_eval;
#[path = "compiler/infer/mod.rs"]
pub mod infer;
#[path = "compiler/syntax/layout.rs"]
mod layout;
#[path = "compiler/syntax/lexer.rs"]
pub mod lexer;
#[path = "compiler/modules.rs"]
pub mod modules;
#[path = "compiler/syntax/parser/mod.rs"]
pub mod parser;
#[path = "compiler/resolve/mod.rs"]
pub mod resolve;
#[path = "compiler/driver.rs"]
pub mod semantic;
#[path = "compiler/types/mod.rs"]
pub mod types;

pub use api::{
    check_path, check_source, interface_path, interface_path_with_syntax, run_path,
    run_path_with_options, run_source, run_source_with_options, PathError,
};

pub use csv::{FsInput, OpenedInput, RuntimeInput};
pub use diagnostic::error::Error;
pub use hir_eval::{
    CancellationToken, EvaluationStats, FrameLimit, IoLimits, IoMetrics, NumericalMetrics,
    PresentationOptions, PresentedOutput, ResourceMemoryBreakdown, ResourceMetrics, ResourcePolicy,
    RuntimeOptions,
};
pub use tooling::{
    builtin_documentation, documentation_comments, format_path, format_path_with_syntax,
    format_source, format_source_with_syntax, migrate_path, DocComment, MigrationTarget,
};

/// Current language release, independent of the Cargo package version.
pub const LANGUAGE_DRAFT: &str = "0.44";
pub const LANGUAGE_RELEASE: &str = "Compositio";

pub(crate) use core::standard_errors;
pub(crate) use symbol_name::visible_symbol;
