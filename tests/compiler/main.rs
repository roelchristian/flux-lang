#[path = "../support/mod.rs"]
mod support;

mod builtin_coverage;
mod builtin_witnesses;
mod execution_ir;
mod forma;
mod generic_records;
mod hir_validation;
mod inference;
mod kind_hir;
mod local_dependency_inference;
mod match_hir;
mod modules;
mod nominal_capabilities;
mod nominal_functor_hir;
mod regressions;
mod runtime_regressions;
mod syntax_identity;
mod universalia;

use std::process::Output;
use support::{script_output, TempDir};

fn script(prefix: &str, source: &str) -> TempDir {
    TempDir::with_script(prefix, "test.flx", source)
}

fn run_script(dir: &TempDir, args: &[&str]) -> Output {
    script_output(dir.path(), args, "test.flx")
}

mod dictionary_hir;
mod record_optics_hir;
mod urgent_type_complexity;
