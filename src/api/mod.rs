//! Host-facing checks and execution entry points for files and strings.

pub mod check;
pub mod eval;
mod path;
mod source;

pub use path::{
    check_path, interface_path, interface_path_with_syntax, run_path, run_path_with_options,
    PathError,
};
pub use source::{check_source, run_source, run_source_with_options};
