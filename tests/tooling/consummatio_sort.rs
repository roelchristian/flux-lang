//! General stable sort uses the VM scheduler for every reached selector.
use flux_lang::{
    parser,
    semantic::{prepare, Mode},
    ExecutionBackend, FsInput, RuntimeOptions,
};
use std::io;

const FORMS: &str = include_str!("../fixtures/consummatio/sort-callable-forms.flx");
const TABLE: &str = include_str!("../fixtures/consummatio/sort-table.flx");
const STACKED: &str = include_str!("../fixtures/consummatio/sort-stacked-table.flx");
const EAGER: &str = include_str!("../fixtures/consummatio/sort-eager.flx");
const EMPTY_FAULT: &str = include_str!("../fixtures/consummatio/sort-empty-factory-fault.flx");
const FIRST_FAULT: &str = include_str!("../fixtures/consummatio/sort-first-fault.flx");
const SHAPE_FAULT: &str = include_str!("../fixtures/consummatio/sort-shape-fault.flx");

#[test]
fn stable_sort_owns_bound_captured_native_and_table_selectors() {
    for (source, expected) in [
        (FORMS, b"[3 6 4 1 2]\n[2 4 1 3 6]\n[1 1 -2]\n[3 6 4]\n".as_slice()),
        (TABLE, b"[2 4 1 3]\n[1 3 2 4]\n".as_slice()),
        (STACKED, b"[12 4 16 8 20 9 1 13 5 17 6 18 10 2 14 3 15 7 19 11]\n[11 7 19 3 15 2 14 10 6 18 5 17 1 13 9 8 20 4 16 12]\n".as_slice()),
        (EAGER, b"[3 6 4 1 2]\n".as_slice()),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let (result, metrics, logical) = backend
                    .during(|| {
                        prepared.run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                    })
                    .unwrap_or_else(|error| panic!("{backend:?}: {error}; {source}"));
                assert_eq!(result.status, 0);
                assert_eq!(output, expected);
                (metrics, logical.unwrap().work_units)
            };
            let (hir, work) = run(ExecutionBackend::Hir);
            let (vm, actual) = run(ExecutionBackend::Vm);
            assert!(hir.hir_dispatches > 0);
            assert_eq!(actual, work);
            assert!(vm.vm_sort_owned > 0);
            assert_eq!(vm.vm_sort_owned, vm.vm_sort_publications);
            assert_eq!(vm.vm_sort_callback_entries, vm.vm_sort_callback_returns);
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);
        }
    }
}

#[test]
fn stable_sort_preserves_every_work_cutoff_and_first_failure() {
    for source in [
        FORMS,
        TABLE,
        STACKED,
        EAGER,
        EMPTY_FAULT,
        FIRST_FAULT,
        SHAPE_FAULT,
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, work| {
                let mut output = Vec::new();
                let mut options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                options.resources.max_work = work;
                let result = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut io::empty(),
                            &[],
                            &mut output,
                            options,
                        )
                    })
                    .map(|result| result.status);
                (result, output)
            };
            let expected = run(ExecutionBackend::Hir, 1_000_000);
            if [EMPTY_FAULT, FIRST_FAULT].contains(&source) {
                assert!(expected
                    .0
                    .as_ref()
                    .unwrap_err()
                    .message
                    .contains("division by zero"));
                assert_eq!(expected.1, b"begin\n");
            } else if source == SHAPE_FAULT {
                assert!(expected
                    .0
                    .as_ref()
                    .unwrap_err()
                    .message
                    .contains("dimension mismatch"));
                assert_eq!(expected.1, b"begin\n");
            }
            let mut reached = false;
            for cutoff in 1..=1024 {
                let reference = run(ExecutionBackend::Hir, cutoff);
                assert_eq!(
                    run(ExecutionBackend::Vm, cutoff),
                    reference,
                    "optimize={optimize}, work={cutoff}; {source}"
                );
                if reference == expected {
                    reached = true;
                    break;
                }
            }
            assert!(reached, "keep the complete work sweep bounded; {source}");
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn stable_sort_selectors_have_complete_empty_reference_traces() {
    use crate::support::{configure_execution, flux, TempDir};
    for source in [FORMS, TABLE, STACKED, EAGER] {
        let directory = TempDir::with_script("consummatio-stable-sort", "main.flx", source);
        for optimize in [false, true] {
            let sidecar = directory.join(if optimize {
                "optimized.jsonl"
            } else {
                "generic.jsonl"
            });
            let mut command = flux();
            configure_execution(&mut command, !optimize, &[]);
            let result = command
                .current_dir(directory.path())
                .args(["--backend", "vm", "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &sidecar)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
                .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            assert!(result.stderr.is_empty(), "{result:?}");
            let raw = std::fs::read_to_string(sidecar).unwrap();
            assert_eq!(raw.lines().count(), 1);
            let row: serde_json::Value = serde_json::from_str(raw.trim()).unwrap();
            assert_eq!(row["backend"], "vm");
            assert!(row["vm_instructions"].as_u64().unwrap() > 0);
            for key in [
                "hir_eval_entries",
                "hir_fallback_entries",
                "hir_root_action_entries",
                "unsupported_entries",
                "reference_eval_entries",
                "reference_reentries_refused",
            ] {
                assert_eq!(row[key], 0, "{key}: {row}");
            }
            assert_eq!(row["reference_trace"]["complete"], true);
            assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        }
    }
}
