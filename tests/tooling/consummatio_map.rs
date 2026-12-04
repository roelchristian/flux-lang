//! Generic map must transport checked values and schedule authored callbacks.
//! These regressions intentionally include non-scalar results and deferred
//! action forcing; a scalar-only fast path cannot satisfy this contract.
#[cfg(feature = "backend-audit")]
use crate::support::{configure_execution, flux, TempDir};
use flux_lang::{
    parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend, FrameLimit, FsInput, RuntimeOptions,
};
use std::io::{self, Write};

const RECORDS: &str = include_str!("../fixtures/consummatio/map-record-optional.flx");
const ACTIONS: &str = include_str!("../fixtures/consummatio/map-suspension.flx");
const FACTORY_FAULT: &str = include_str!("../fixtures/consummatio/map-empty-factory-fault.flx");
const SHAPE_FAULT: &str = include_str!("../fixtures/consummatio/map-shape-fault.flx");
const FORMS: &str = include_str!("../fixtures/consummatio/map-callable-forms.flx");
const RECORD_ORDER: &str = include_str!("../fixtures/consummatio/map-record-order.flx");
const ACTION_OUTPUT: &[u8] = b"begin\n1\n1\n2\n(2, 2, 3)\nend\n";
const RECORD_ORDER_OUTPUT: &[u8] = b"[{second := 2; first := 1} {second := 4; first := 3}]\n[{second := 5; first := 5} {second := 6; first := 6}]\n[{second := 5; first := 5} {second := 6; first := 6}]\n";

#[test]
fn generic_map_owns_structural_values_and_returned_action_forcing() {
    for (source, expected) in [
        (RECORDS, b"[?1 1 ?1 2]\n".as_slice()),
        (ACTIONS, ACTION_OUTPUT),
        (FORMS, b"[8 9]\n[-1 2]\n".as_slice()),
        (RECORD_ORDER, RECORD_ORDER_OUTPUT),
    ] {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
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
                    .unwrap_or_else(|error| panic!("{backend:?}: {error}, source={source}"));
                assert_eq!(result.status, 0);
                assert_eq!(output, expected);
                (metrics, logical.unwrap().work_units)
            };
            let (hir, work) = run(ExecutionBackend::Hir);
            assert!(hir.hir_dispatches > 0);
            assert_eq!(hir.scalar_vm_instructions, 0);
            let (vm, actual_work) = run(ExecutionBackend::Vm);
            assert_eq!(actual_work, work);
            assert!(vm.scalar_vm_instructions > 0);
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);
        }
    }
}

#[test]
fn empty_input_still_evaluates_callback_factory_and_shape_fault_precedes_later_body() {
    for (source, message) in [
        (FACTORY_FAULT, "division by zero"),
        (SHAPE_FAULT, "dimension mismatch"),
    ] {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let error = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                        )
                    })
                    .unwrap_err();
                (error, output)
            };
            let expected = run(ExecutionBackend::Hir);
            assert_eq!(expected.1, b"begin\n");
            assert!(expected.0.message.contains(message), "{:?}", expected.0);
            assert_eq!(run(ExecutionBackend::Vm), expected);
        }
    }
}

#[test]
fn generic_map_preserves_every_bounded_work_failure_and_effect_prefix() {
    for source in [
        RECORDS,
        ACTIONS,
        FORMS,
        RECORD_ORDER,
        FACTORY_FAULT,
        SHAPE_FAULT,
    ] {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, cutoff| {
                let mut output = Vec::new();
                let mut options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                options.resources.max_work = cutoff;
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
            let mut reached = false;
            for cutoff in 1..=256 {
                let reference = run(ExecutionBackend::Hir, cutoff);
                assert_eq!(
                    run(ExecutionBackend::Vm, cutoff),
                    reference,
                    "optimize={optimize}, work={cutoff}, source={source}"
                );
                if reference == expected {
                    reached = true;
                    break;
                }
            }
            assert!(reached, "keep each entire work sweep bounded: {source}");
        }
    }
}

#[test]
fn scalar_map_reclaims_each_callback_frame_under_a_fixed_host_limit() {
    for optimize in [false, true] {
        let measure = |backend: ExecutionBackend, count: usize| {
            let source = format!(
                "increment(x:z):z := + x 1z\n!^ =>\n    ! print (@: &increment (.. 1z {count}z))\n"
            );
            let parsed = parser::parse(&source).unwrap();
            let prepared = prepare(&parsed, Mode::Script).unwrap();
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let mut output = Vec::new();
            let (result, resources) = FrameLimit::new(16)
                .unwrap()
                .during(|| {
                    backend.during(|| {
                        prepared.run_with_host_resource_metrics(
                            &mut FsInput,
                            &mut io::empty(),
                            &[],
                            &mut output,
                            options,
                        )
                    })
                })
                .unwrap_or_else(|error| panic!("{backend:?}, count={count}: {error}"));
            assert_eq!(result.status, 0);
            let values = (2..=count + 1)
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
                .join(" ");
            assert_eq!(output, format!("[{values}]\n").as_bytes());
            (
                resources.work_units,
                resources.retained_frames,
                resources.peak_frames,
            )
        };
        let small = measure(ExecutionBackend::Vm, 10);
        let large = measure(ExecutionBackend::Vm, 1000);
        assert_eq!(small.0, measure(ExecutionBackend::Hir, 10).0);
        assert_eq!(large.0, measure(ExecutionBackend::Hir, 1000).0);
        assert_eq!((small.1, small.2), (large.1, large.2));
        assert!(large.2 <= 16);
    }
}

struct CancelAfterLines {
    bytes: Vec<u8>,
    lines: usize,
    token: CancellationToken,
}

impl Write for CancelAfterLines {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        if self.bytes.iter().filter(|byte| **byte == b'\n').count() >= self.lines {
            self.token.cancel();
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn mapped_action_cancellation_stops_repeated_forcing_at_the_same_effect_and_span() {
    let parsed = parser::parse(ACTIONS).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        for lines in 0..6 {
            let run = |backend: ExecutionBackend| {
                let token = CancellationToken::new();
                if lines == 0 {
                    token.cancel();
                }
                let mut output = CancelAfterLines {
                    bytes: Vec::new(),
                    lines,
                    token: token.clone(),
                };
                let error = backend
                    .during(|| {
                        prepared.run_with_host_cancellation(
                            &mut FsInput,
                            &mut io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            &token,
                        )
                    })
                    .unwrap_err();
                assert!(token.is_cancelled(), "{backend:?}: {error:?}");
                assert_eq!(error.message, "R0001: execution cancelled");
                assert!(ACTION_OUTPUT.starts_with(&output.bytes));
                (error, output.bytes)
            };
            assert_eq!(
                run(ExecutionBackend::Vm),
                run(ExecutionBackend::Hir),
                "optimize={optimize}, completed_lines={lines}"
            );
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn generic_map_callbacks_and_returned_actions_have_no_reference_entry() {
    for (source, expected) in [
        (RECORDS, b"[?1 1 ?1 2]\n".as_slice()),
        (ACTIONS, ACTION_OUTPUT),
        (FORMS, b"[8 9]\n[-1 2]\n".as_slice()),
        (RECORD_ORDER, RECORD_ORDER_OUTPUT),
    ] {
        let directory = TempDir::with_script("consummatio-generic-map", "main.flx", source);
        for optimize in [false, true] {
            let sidecar = directory.join(if optimize {
                "optimized.jsonl"
            } else {
                "generic.jsonl"
            });
            let mut command = flux();
            configure_execution(&mut command, !optimize, &[]);
            let output = command
                .current_dir(directory.path())
                .args(["--backend", "vm", "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &sidecar)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
                .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, expected);
            assert!(output.stderr.is_empty());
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
