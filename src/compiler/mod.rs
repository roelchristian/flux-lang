//! Compiler passes from authored source to admitted typed HIR.

pub mod driver;
pub mod hir;
pub mod infer;
pub mod modules;
pub mod resolve;
pub(crate) mod symbol_name;
pub mod syntax;
pub mod types;
