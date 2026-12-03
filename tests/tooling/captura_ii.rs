//! T.04 baseline: checked semantics through CLI and embedding. Body-entry
//! witnesses are intentionally not used to attest closure construction.
use crate::support::{configure_execution, flux, TempDir};
use flux_lang::{hir_eval::with_registrum, parser, semantic, FsInput, RuntimeOptions};
use std::process::Output;

const INDEPENDENT: &str = include_str!("../fixtures/captura-ii/independent.flx");
const RECURSIVE: &str = include_str!("../fixtures/captura-ii/recursive.flx");
const EVIDENCE: &str = include_str!("../fixtures/captura-ii/evidence.flx");
const FAULT: &str = include_str!("../fixtures/captura-ii/fault.flx");

const SUCCESSES: [(&str, &str, &[u8]); 3] = [
    ("independent", INDEPENDENT, b"(23, 25, 9, -1)\n(14, 15)\n"),
    ("recursive", RECURSIVE, b"(18, 37, 14, 33)\n(12, 32)\n"),
    (
        "evidence",
        EVIDENCE,
        b"(?1 12, [7 10], ok 35, err missing, ?0)\n([4 7], ?1 17)\n",
    ),
];

fn assert_same(reference: &Output, opted_in: &Output, case: &str) {
    assert_eq!(reference.status, opted_in.status, "{case}");
    assert_eq!(reference.stdout, opted_in.stdout, "{case}");
    assert_eq!(reference.stderr, opted_in.stderr, "{case}");
}

#[test]
fn separate_closures_match_on_both_cli_routes() {
    for (name, source, expected) in SUCCESSES {
        let dir = TempDir::with_script("captura-ii", "main.flx", source);
        for route in [None, Some("run-hir")] {
            for generic in [false, true] {
                let run = |vm| {
                    let mut cmd = flux();
                    configure_execution(&mut cmd, generic, &[]);
                    cmd.env("FLUX_REGISTRUM", vm)
                        .current_dir(dir.path())
                        .args(route)
                        .arg("main.flx")
                        .output()
                        .unwrap()
                };
                let reference = run("0");
                let opted_in = run("1");
                assert!(reference.status.success(), "{name}: {reference:?}");
                assert_eq!(reference.stdout, expected, "{name}");
                assert!(reference.stderr.is_empty(), "{name}: {reference:?}");
                assert_same(&reference, &opted_in, name);
            }
        }
    }
}

#[test]
fn embedding_preserves_capture_modes_evidence_and_logical_work() {
    for (name, source, expected) in SUCCESSES {
        let parsed = parser::parse(source).unwrap();
        let prepared = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run = |vm| {
                let mut output = Vec::new();
                let (exit, metrics, numerical) = with_registrum(vm, || {
                    prepared.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        options,
                        true,
                    )
                })
                .unwrap_or_else(|error| panic!("{name}: {error}"));
                (exit.status, output, metrics, numerical.unwrap().work_units)
            };
            let (status, output, reference, work) = run(false);
            assert_eq!(status, 0, "{name}");
            assert_eq!(output, expected, "{name}");
            assert_eq!(reference.scalar_vm_instructions, 0, "{name}");
            for _ in 0..2 {
                let (actual_status, actual_output, candidate, actual_work) = run(true);
                assert_eq!(actual_status, status, "{name}");
                assert_eq!(actual_output, output, "{name}");
                assert_eq!(actual_work, work, "{name}");
                // This only proves a body entered the VM. Both shared shell
                // helpers and legacy dispatch can build the callable.
                assert!(candidate.scalar_vm_instructions > 0, "{name}");
                assert!(candidate.user_closure_builds > 0, "{name}");
                match name {
                    "independent" if optimize => {
                        assert!(candidate.vm_owned_capture_reads > 0);
                    }
                    "independent" => {
                        assert!(candidate.vm_linked_capture_reads > 0);
                    }
                    "recursive" => {
                        assert!(candidate.vm_linked_capture_reads > 0);
                        assert!(candidate.vm_direct_calls > 0);
                    }
                    "evidence" => {
                        assert_eq!(candidate.vm_owned_capture_reads, 0);
                        assert!(candidate.vm_linked_capture_reads > 0);
                        assert!(candidate.structural_instance_frames > 0);
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
}

#[test]
fn partial_first_fault_keeps_span_and_does_not_repeat_prints() {
    let dir = TempDir::with_script("captura-ii-fault", "main.flx", FAULT);
    for route in [None, Some("run-hir")] {
        for generic in [false, true] {
            for work in ["20", "44", "61", "80", "100000"] {
                let run = |vm| {
                    let mut cmd = flux();
                    configure_execution(&mut cmd, generic, &[("FLUX_MAX_WORK", work)]);
                    cmd.env("FLUX_REGISTRUM", vm)
                        .current_dir(dir.path())
                        .args(route)
                        .arg("main.flx")
                        .output()
                        .unwrap()
                };
                let reference = run("0");
                let opted_in = run("1");
                assert!(!reference.status.success(), "work limit {work}");
                assert_same(&reference, &opted_in, work);
                if work == "100000" {
                    assert_eq!(opted_in.stdout, b"before\n10\n");
                    let diagnostic = std::str::from_utf8(&opted_in.stderr).unwrap();
                    assert!(
                        diagnostic.contains("main.flx:1:36: R0001: division by zero"),
                        "{diagnostic}"
                    );
                }
            }
        }
    }
}
