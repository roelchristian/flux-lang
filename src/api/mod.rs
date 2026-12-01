//! Host-facing checks and execution entry points for files and strings.

pub mod check;
pub mod eval;
mod path;
mod source;

#[allow(deprecated)]
pub use path::{
    check_path, check_path_with_syntax, interface_path, interface_path_with_syntax, run_path,
    run_path_with_options, run_path_with_options_and_syntax, run_path_with_syntax, PathError,
};
#[allow(deprecated)]
pub use source::{
    check_source, check_source_with_syntax, run_source, run_source_with_options,
    run_source_with_options_and_syntax, run_source_with_syntax,
};
