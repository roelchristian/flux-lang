#[path = "../support/mod.rs"]
mod support;

mod builtin_coverage;
mod generic_records;
mod hir_validation;
mod inference;
mod local_dependency_inference;
mod match_hir;
mod modules;
mod nominal_capabilities;
mod regressions;
mod runtime_regressions;
mod syntax_identity;

use std::{fs, process::Output};
use support::{flux, TempDir};

fn script(prefix: &str, source: &str) -> TempDir {
    let dir = TempDir::new(prefix);
    fs::write(dir.join("test.flx"), source).expect("write compiler test script");
    dir
}

fn run_script(dir: &TempDir, args: &[&str]) -> Output {
    flux()
        .current_dir(dir.path())
        .args(args)
        .arg("test.flx")
        .output()
        .expect("invoke Flux CLI")
}

mod dictionary_hir;
mod record_optics_hir;
