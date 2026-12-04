//! Registered callable formals use exact, verified runtime producers.
use crate::support::{configure_execution, flux};
use std::{
    path::PathBuf,
    process::{Command, Output},
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/transitus/vocatio-formals")
        .join(format!("{name}.flx"))
}

fn run(name: &str, backend: &str, generic: bool, caps: &[(&str, &str)]) -> Command {
    let mut command = flux();
    configure_execution(&mut command, generic, caps);
    command
        .env_remove("FLUX_BACKEND")
        .env_remove("FLUX_REGISTRUM");
    if backend == "preview" {
        command.env("FLUX_REGISTRUM", "1");
    } else {
        command.args(["--backend", backend]);
    }
    command
        .arg("run-hir")
        .arg(fixture(name))
        .env("NO_COLOR", "1")
        .env_remove("FLUX_BACKEND_AUDIT")
        .env_remove("FLUX_BACKEND_AUDIT_REFERENCE")
        .env_remove("FLUX_BACKEND_AUDIT_TRACE_LIMIT")
        .env_remove("FLUX_EXECUTION_METRICS");
    command
}

fn same(a: &Output, b: &Output) {
    assert_eq!(a.status, b.status, "left: {a:?}; right: {b:?}");
    assert_eq!(a.stdout, b.stdout);
    assert_eq!(a.stderr, b.stderr);
}

#[test]
fn vocatio_formals_preserve_partial_escape_and_ordered_fault() {
    for generic in [false, true] {
        for (name, expected, success) in [
            ("closed", b"before\n(18, 23)\n43\n".as_slice(), true),
            ("tail", b"before\n(22, 17)\n".as_slice(), true),
            ("failure", b"before\n18\n".as_slice(), false),
        ] {
            let hir = run(name, "hir", generic, &[]).output().unwrap();
            let vm = run(name, "vm", generic, &[]).output().unwrap();
            same(&hir, &vm);
            assert_eq!(vm.stdout, expected);
            assert_eq!(vm.status.success(), success);
            if !success {
                assert!(String::from_utf8_lossy(&vm.stderr).contains("division by zero"));
            }
            for cap in ["1", "8", "19", "29", "41", "57", "100"] {
                let limits = [("FLUX_MAX_WORK", cap)];
                let hir = run(name, "hir", generic, &limits).output().unwrap();
                let vm = run(name, "vm", generic, &limits).output().unwrap();
                same(&hir, &vm);
            }
        }
    }
}

#[test]
fn vocatio_formals_generic_invocation_owns_projected_reified_and_captured_donors() {
    for generic in [false, true] {
        for (name, expected) in [
            ("opaque", b"before\n23\n".as_slice()),
            ("reified-recipient", b"before\n43\n".as_slice()),
            ("inherited-donor", b"before\n6\n".as_slice()),
        ] {
            let hir = run(name, "hir", generic, &[]).output().unwrap();
            assert!(hir.status.success());
            assert!(hir.stdout.starts_with(b"before\n"));
            let vm = run(name, "vm", generic, &[]).output().unwrap();
            same(&hir, &vm);
            assert_eq!(vm.stdout, expected);
            for cap in ["1", "8", "19", "29", "41", "57", "100"] {
                let limits = [("FLUX_MAX_WORK", cap)];
                same(
                    &run(name, "hir", generic, &limits).output().unwrap(),
                    &run(name, "vm", generic, &limits).output().unwrap(),
                );
            }
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn vocatio_formals_use_strict_vm_without_changing_preview() {
    let dir = crate::support::TempDir::new("vocatio-formals");
    let receipt = dir.join("audit.jsonl");
    for generic in [false, true] {
        for (name, backend) in [
            ("closed", "vm"),
            ("closed", "preview"),
            ("tail", "vm"),
            ("startup-formal", "vm"),
            ("startup-formal", "preview"),
        ] {
            if receipt.exists() {
                std::fs::remove_file(&receipt).unwrap();
            }
            let mut command = run(name, backend, generic, &[]);
            command.env("FLUX_BACKEND_AUDIT", &receipt);
            if backend == "vm" {
                command
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
                    .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "64");
            }
            let seen = command.output().unwrap();
            let reference = run(name, "hir", generic, &[]).output().unwrap();
            same(&seen, &reference);
            let row: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&receipt).unwrap()).unwrap();
            if backend == "vm" {
                for key in [
                    "hir_eval_entries",
                    "hir_fallback_entries",
                    "hir_root_action_entries",
                    "reference_eval_entries",
                    "reference_reentries_refused",
                    "unsupported_entries",
                ] {
                    assert_eq!(row[key], 0, "{key}: {row}");
                }
                assert_eq!(row["reference_trace"]["complete"], true);
                assert_eq!(row["reference_trace"]["dropped"], 0);
                assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
                assert_eq!(row["paths"]["root_action_forced"], 1);
                assert!(row["paths"]["indirect_call"].as_u64().unwrap() > 0);
                if name == "tail" {
                    assert!(row["paths"]["tail_transfer"].as_u64().unwrap() >= 2);
                }
                if name == "startup-formal" {
                    assert_eq!(row["startup"]["initializers_published"], 3);
                    assert_eq!(row["paths"]["indirect_call"], 3);
                }
            } else {
                assert_eq!(row["hir_root_action_entries"], 1);
                assert_eq!(row["paths"]["root_action_forced"], 0);
            }
        }
    }
}

#[test]
fn vocatio_formals_startup_aliases_and_generic_factory_results_are_owned() {
    for generic in [false, true] {
        let hir = run("startup-formal", "hir", generic, &[]).output().unwrap();
        let vm = run("startup-formal", "vm", generic, &[]).output().unwrap();
        same(&hir, &vm);
        assert_eq!(vm.stdout, b"before\n(8, 8, 6)\n");
        assert!(vm.status.success());
        for cap in ["1", "8", "19", "29", "41", "57", "100"] {
            let limits = [("FLUX_MAX_WORK", cap)];
            same(
                &run("startup-formal", "hir", generic, &limits)
                    .output()
                    .unwrap(),
                &run("startup-formal", "vm", generic, &limits)
                    .output()
                    .unwrap(),
            );
        }
        for (name, output) in [
            ("startup-computed", b"before\n22\n".as_slice()),
            ("startup-opaque", b"before\n8\n".as_slice()),
        ] {
            let hir = run(name, "hir", generic, &[]).output().unwrap();
            assert!(hir.status.success());
            assert_eq!(hir.stdout, output);
            let vm = run(name, "vm", generic, &[]).output().unwrap();
            same(&hir, &vm);
            for cap in ["1", "8", "19", "29", "41", "57", "100"] {
                let limits = [("FLUX_MAX_WORK", cap)];
                same(
                    &run(name, "hir", generic, &limits).output().unwrap(),
                    &run(name, "vm", generic, &limits).output().unwrap(),
                );
            }
        }
    }
}
