//! Permanent regressions distilled from the typed Consummatio generator.
//! Explicit HIR is the same-revision oracle; these do not replace the pinned
//! external historical oracle or independent release qualification.
#[cfg(feature = "backend-audit")]
use crate::support::{configure_execution, flux, TempDir};
use flux_lang::{
    hir::ExecutionIr,
    hir_eval, parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend, FsInput, HostCapabilities, HostCapability,
    HostEnvironment, RuntimeOptions,
};
use std::io::{self, Write};

const OPTIONALS: &str = include_str!("../fixtures/consummatio/startup-optionals.flx");
const COMPOSED: &str = include_str!("../fixtures/consummatio/startup-optional-closure.flx");
const STARTUP: &str = include_str!("../fixtures/consummatio/startup-composition.flx");
const COMPOSED_OUTPUT: &[u8] = b"begin\nforced\n9\nforced\n9\nend\n";
const STARTUP_OUTPUT: &[u8] = b"(?0, ?1 7, (?0, ?1 7, 16))\n20\n20\n(21, 21)\n";

#[test]
fn optional_eager_initializers_compose_with_closures_and_repeated_forcing() {
    for (name, source, expected) in [
        ("optional", OPTIONALS, b"(?0, ?1 7)\n".as_slice()),
        ("optional-closure", COMPOSED, COMPOSED_OUTPUT),
        ("startup-composition", STARTUP, STARTUP_OUTPUT),
        (
            "unused-optional",
            "absent:?z := ?0\n!^ =>\n    ! print 0z\n",
            b"0\n".as_slice(),
        ),
        (
            "selected-startup-branch",
            "choose(flag:b):z := ? flag 7z (// 1z 0z)\nsaved := choose 1b\n!^ =>\n    ! print saved\n",
            b"7\n".as_slice(),
        ),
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
                    .unwrap_or_else(|error| panic!("{name} {backend:?}: {error}"));
                assert_eq!(result.status, 0);
                assert_eq!(output, expected, "{name} {backend:?}");
                (metrics, logical.unwrap().work_units)
            };
            let (hir, work) = run(ExecutionBackend::Hir);
            assert!(hir.hir_dispatches > 0);
            assert_eq!(hir.scalar_vm_instructions, 0);
            let (vm, vm_work) = run(ExecutionBackend::Vm);
            assert_eq!(vm_work, work, "{name}, optimize={optimize}");
            assert!(vm.scalar_vm_instructions > 0);
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);
        }
    }
}

#[test]
fn eager_function_faults_keep_pre_root_order_and_exact_source_attribution() {
    for (source, message) in [
        (
            "bad(x:z):z := // x 0z\nsaved := bad 1z\n!^ =>\n    ! print \"never\"\n",
            "division by zero",
        ),
        (
            "grow(x:z):z := * (* x x) 0z\nsaved := grow 8z\n!^ =>\n    ! print \"never\"\n",
            "bit limit",
        ),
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
                options.resources.max_exact_bits = 6;
                let error = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut io::empty(),
                            &[],
                            &mut output,
                            options,
                        )
                    })
                    .unwrap_err();
                assert!(output.is_empty(), "eager failure must precede the root");
                error
            };
            assert!(run(ExecutionBackend::Hir, 128).message.contains(message));
            for cutoff in 1..=128 {
                assert_eq!(
                    run(ExecutionBackend::Vm, cutoff),
                    run(ExecutionBackend::Hir, cutoff),
                    "optimize={optimize}, cutoff={cutoff}, source={source}"
                );
            }
        }
    }
}

#[test]
fn prepared_and_readmitted_startup_reapply_current_host_authority() {
    let parsed = parser::parse(STARTUP).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let console = HostCapabilities::NONE.with(HostCapability::ConsoleOutput);
    for optimize in [false, true] {
        for capabilities in [HostCapabilities::NONE, console, HostCapabilities::NONE] {
            let run = |backend: ExecutionBackend, readmit| {
                let mut output = Vec::new();
                let result = backend
                    .during(|| {
                        let host = HostEnvironment {
                            files: &mut FsInput,
                            stdin: &mut io::empty(),
                            arguments: &[],
                            stdout: &mut output,
                            capabilities,
                        };
                        let options = RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        };
                        if readmit {
                            hir_eval::run_admitted_in_host(
                                ExecutionIr::admit(prepared.hir()).unwrap(),
                                host,
                                options,
                                None,
                            )
                        } else {
                            prepared.run_in_host(host, options)
                        }
                    })
                    .map(|result| result.status);
                (result, output)
            };
            let expected = run(ExecutionBackend::Hir, false);
            if capabilities == console {
                assert_eq!(expected, (Ok(0), STARTUP_OUTPUT.to_vec()));
            } else {
                assert!(expected
                    .0
                    .as_ref()
                    .unwrap_err()
                    .message
                    .contains("denied stdout"));
                assert!(expected.1.is_empty());
            }
            for (backend, readmit) in [
                (ExecutionBackend::Hir, true),
                (ExecutionBackend::Vm, false),
                (ExecutionBackend::Vm, true),
            ] {
                assert_eq!(
                    run(backend, readmit),
                    expected,
                    "{backend:?}, readmit={readmit}"
                );
            }
        }
    }
}

#[test]
fn optional_startup_and_forcing_preserve_all_logical_work_failure_prefixes() {
    for (source, expected) in [(COMPOSED, COMPOSED_OUTPUT), (STARTUP, STARTUP_OUTPUT)] {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let mut output = Vec::new();
            let (_, resource) = ExecutionBackend::Hir
                .during(|| {
                    prepared.run_with_host_resource_metrics(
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
                .unwrap();
            assert_eq!(output, expected);
            assert!(resource.work_units < 512, "keep every-cutoff sweep bounded");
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
            for cutoff in 1..=resource.work_units + 1 {
                assert_eq!(
                    run(ExecutionBackend::Vm, cutoff),
                    run(ExecutionBackend::Hir, cutoff),
                    "optimize={optimize}, cutoff={cutoff}"
                );
            }
        }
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
fn composed_forcing_cancellation_stops_at_the_same_host_effect_and_source_span() {
    for (source, expected) in [(COMPOSED, COMPOSED_OUTPUT), (STARTUP, STARTUP_OUTPUT)] {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let total_lines = expected.iter().filter(|byte| **byte == b'\n').count();
        for optimize in [false, true] {
            for lines in 0..total_lines {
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
                    let result = backend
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
                        .map(|result| result.status);
                    assert!(
                        token.is_cancelled(),
                        "{backend:?}, result={result:?}, output={:?}",
                        output.bytes
                    );
                    assert!(expected.starts_with(&output.bytes));
                    assert_eq!(
                        result.as_ref().unwrap_err().message,
                        "R0001: execution cancelled"
                    );
                    (result, output.bytes)
                };
                assert_eq!(
                    run(ExecutionBackend::Vm),
                    run(ExecutionBackend::Hir),
                    "optimize={optimize}, completed lines={lines}"
                );
            }
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn composed_optional_startup_has_complete_empty_strict_reference_trace() {
    for (source, expected) in [(COMPOSED, COMPOSED_OUTPUT), (STARTUP, STARTUP_OUTPUT)] {
        let directory = TempDir::with_script("consummatio-optional-audit", "main.flx", source);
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
            assert_eq!(result.stdout, expected);
            assert!(result.stderr.is_empty());
            let raw = std::fs::read_to_string(sidecar).unwrap();
            let records: Vec<serde_json::Value> = raw
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(records.len(), 1);
            let row = &records[0];
            assert_eq!(row["backend"], "vm");
            assert!(row["vm_instructions"].as_u64().unwrap() > 0);
            for field in [
                "hir_eval_entries",
                "hir_root_action_entries",
                "hir_fallback_entries",
                "unsupported_entries",
                "reference_eval_entries",
                "reference_reentries_refused",
            ] {
                assert_eq!(row[field], 0, "{field}: {row}");
            }
            assert_eq!(row["reference_audit"], "strict");
            assert_eq!(row["reference_trace"]["complete"], true);
            assert_eq!(row["reference_trace"]["recorded"], 0);
            assert_eq!(row["reference_trace"]["dropped"], 0);
            assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        }
    }
}
