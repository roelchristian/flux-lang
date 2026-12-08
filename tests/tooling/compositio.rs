//! Backend integration from startup through native continuations.
use crate::support::{configure_execution, flux, phase_count, TempDir};
use std::process::{Command, Output};

const QUERY: &str = include_str!("../../benchmarks/nucleus_ii/ready-in-query.flx");
const TRAVERSAL: &str = include_str!("../fixtures/traversal/owned-contextual.flx");
const STORED_STREAM: &str = include_str!("../../tests/fixtures/streams/opaque.flx");
const ROWS: &str = include_str!("../fixtures/compositio/rows-closed.flx");
const EMPTY_ROWS: &str = include_str!("../fixtures/compositio/rows-empty.flx");

fn cmd(dir: &TempDir, backend: &str, generic: bool, limits: &[(&str, &str)]) -> Command {
    let mut run = flux();
    configure_execution(&mut run, generic, limits);
    run.current_dir(dir.path())
        .args(["--backend", backend])
        .env_remove("FLUX_BACKEND_AUDIT_TRACE_LIMIT")
        .env_remove("FLUX_MACHINA_METRICS")
        .env("NO_COLOR", "1");
    run
}

fn cli(dir: &TempDir, backend: &str, generic: bool, limits: &[(&str, &str)]) -> Output {
    cmd(dir, backend, generic, limits)
        .args(["run-hir", "root.flx"])
        .output()
        .unwrap()
}

fn phases_command(dir: &TempDir, backend: &str, generic: bool) -> Command {
    let mut command = cmd(dir, backend, generic, &[]);
    command
        .args(["phases", "root.flx"])
        .env("FLUX_EXECUTION_METRICS", "1")
        .env("FLUX_MACHINA_METRICS", "1");
    command
}

fn whole_vm(output: &Output, initializers: usize) {
    for (name, expected) in [
        ("hir_dispatches", 0),
        ("hir_fallback_dispatches", 0),
        ("hir_root_action_entries", 0),
        ("vm_startup_initializer_entries", initializers),
        ("vm_startup_initializer_returns", initializers),
        ("vm_startup_initializer_publications", initializers),
        ("vm_root_action_constructed", 1),
        ("vm_root_action_forced", 1),
    ] {
        assert_eq!(phase_count(output, name), expected, "{name}: {output:?}");
    }
    assert!(phase_count(output, "scalar_vm_instructions") > 0);
}

#[cfg(feature = "backend-audit")]
fn strict_row(
    dir: &TempDir,
    generic: bool,
    limits: &[(&str, &str)],
) -> (Output, serde_json::Value) {
    run_with_strict_audit(
        cmd(dir, "vm", generic, limits).args(["run-hir", "root.flx"]),
        &dir.join("strict.jsonl"),
    )
}

#[cfg(feature = "backend-audit")]
fn run_with_strict_audit(
    command: &mut Command,
    audit: &std::path::Path,
) -> (Output, serde_json::Value) {
    if audit.exists() {
        std::fs::remove_file(audit).unwrap();
    }
    let out = command
        .env("FLUX_BACKEND_AUDIT", audit)
        .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
        .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "64")
        .output()
        .unwrap();
    let row = serde_json::from_str(&std::fs::read_to_string(audit).unwrap()).unwrap();
    (out, row)
}

#[cfg(feature = "backend-audit")]
fn no_reference(row: &serde_json::Value, unsupported: usize) {
    assert_eq!(row["schema"], 2);
    assert_eq!(row["reference_audit"], "strict");
    for key in [
        "hir_eval_entries",
        "hir_fallback_entries",
        "hir_root_action_entries",
        "reference_eval_entries",
        "reference_reentries_refused",
    ] {
        assert_eq!(row[key], 0, "{key}: {row}");
    }
    assert_eq!(row["unsupported_entries"], unsupported);
    let trace = row
        .get("reference_trace")
        .expect("missing requested reference trace");
    assert_eq!(trace["complete"], true);
    assert_eq!(trace["dropped"], 0);
    assert_eq!(trace["recorded"], 0);
    assert_eq!(trace["entries"], serde_json::json!([]));
}

#[test]
fn query_startup_to_final_print_stays_vm_owned_under_both_policies() {
    let minimized = QUERY
        .replace("[1z 2z]", "[1z]")
        .replace("    ! print \"before\"\n", "")
        .replace("    ! print \"after\"\n", "");
    for (source, expected, host_returns, expected_work) in [
        (QUERY, b"before\n[{id := 1}]\nafter\n".as_slice(), 3, 163),
        (minimized.as_str(), b"[{id := 1}]\n".as_slice(), 1, 150),
    ] {
        let dir = TempDir::with_script("compositio-query", "root.flx", source);
        for generic in [true, false] {
            let hir = cli(&dir, "hir", generic, &[]);
            let vm = cli(&dir, "vm", generic, &[]);
            assert_eq!(vm, hir);
            assert!(vm.status.success(), "{vm:?}");
            assert_eq!(vm.stdout, expected);
            let hir_phases = phases_command(&dir, "hir", generic).output().unwrap();
            let vm_phases = phases_command(&dir, "vm", generic).output().unwrap();
            assert!(vm_phases.status.success(), "{vm_phases:?}");
            assert_eq!(vm_phases.stdout, expected);
            assert_eq!(
                phase_count(&hir_phases, "work_units"),
                phase_count(&vm_phases, "work_units"),
            );
            assert_eq!(phase_count(&vm_phases, "work_units"), expected_work);
            whole_vm(&vm_phases, 3);
            for (name, expected) in [
                ("vm_owned_query_materialize", 1),
                ("vm_query_callback_entries", 1),
                ("vm_query_callback_returns", 1),
                ("vm_query_publications", 1),
                ("vm_owned_stream_collects", 1),
                ("vm_stream_callback_entries", 2),
                ("vm_stream_callback_returns", 2),
                ("vm_stream_publications", 1),
                // The current reducer's first application only binds an
                // argument. It settles twice without entering a Flux body.
                ("vm_seeded_prefix_entries", 0),
                ("vm_seeded_prefix_returns", 2),
                ("vm_seeded_element_entries", 2),
                ("vm_seeded_element_returns", 2),
                ("vm_seeded_fold_publications", 1),
                ("vm_ready_packed_commits", usize::from(!generic)),
                ("vm_ready_packed_replays", 0),
            ] {
                assert_eq!(
                    phase_count(&vm_phases, name),
                    expected,
                    "{name}: {vm_phases:?}"
                );
            }
            #[cfg(feature = "backend-audit")]
            {
                let (audited, row) = strict_row(&dir, generic, &[]);
                assert_eq!(audited, vm);
                no_reference(&row, 0);
                assert_eq!(row["backend"], "vm");
                assert_eq!(row["startup"]["initializers_published"], 3);
                assert_eq!(row["paths"]["host_leaf_returned"], host_returns);
            }
            #[cfg(not(feature = "backend-audit"))]
            let _ = host_returns;
        }
    }
}

fn short_circuit_traversal() -> String {
    TRAVERSAL
        .lines()
        .filter(|line| !line.starts_with("    ! print ") || line.contains("[16n 9n 0n]"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

#[test]
fn root_preserves_traversal_publications_and_typed_short_circuits() {
    let minimized = short_circuit_traversal();
    for (case, source, expected, publications, callbacks, expected_work) in [
        (
            "full",
            TRAVERSAL,
            b"?1 []\n?1 [2 4]\n?0\nok []\nok [2 4]\nerr 44\n".as_slice(),
            6,
            8,
            178,
        ),
        (
            "short circuit",
            minimized.as_str(),
            b"?0\nerr 44\n".as_slice(),
            2,
            4,
            76,
        ),
    ] {
        let dir = TempDir::with_script("compositio-traversal", "root.flx", source);
        for generic in [true, false] {
            let context = format!("{case} (generic = {generic})\n{source}");
            let vm = cli(&dir, "vm", generic, &[]);
            assert_eq!(vm, cli(&dir, "hir", generic, &[]), "{context}");
            assert!(vm.status.success(), "{context}: {vm:?}");
            assert_eq!(vm.stdout, expected, "{context}");

            let hir_phases = phases_command(&dir, "hir", generic).output().unwrap();
            let mut vm_command = phases_command(&dir, "vm", generic);
            #[cfg(feature = "backend-audit")]
            let (vm_phases, row) =
                run_with_strict_audit(&mut vm_command, &dir.join("phases.jsonl"));
            #[cfg(not(feature = "backend-audit"))]
            let vm_phases = vm_command.output().unwrap();
            for output in [&hir_phases, &vm_phases] {
                assert_eq!(output.status, vm.status, "{context}: {output:?}");
                assert_eq!(output.stdout, expected, "{context}");
                assert_eq!(
                    phase_count(output, "work_units"),
                    expected_work,
                    "{context}"
                );
            }
            whole_vm(&vm_phases, 0);
            for (name, count) in [
                ("vm_owned_sequence_traversals", publications),
                ("vm_traversal_publications", publications),
                ("vm_traversal_callback_entries", callbacks),
                ("vm_traversal_callback_returns", callbacks),
            ] {
                assert_eq!(phase_count(&vm_phases, name), count, "{context}: {name}");
            }
            #[cfg(feature = "backend-audit")]
            {
                assert_eq!(row["route"], "phases");
                assert_eq!(row["backend"], "vm");
                no_reference(&row, 0);

                let (audited, row) = strict_row(&dir, generic, &[]);
                assert_eq!(audited, vm, "{context}");
                assert_eq!(row["backend"], "vm");
                no_reference(&row, 0);
            }
        }
    }
}

#[test]
fn developer_preview_keeps_its_mixed_traversal_calibration() {
    let minimized = short_circuit_traversal();
    for (case, source, dispatches) in [
        ("full", TRAVERSAL, 42),
        ("short circuit", minimized.as_str(), 18),
    ] {
        let dir = TempDir::with_script("compositio-preview-traversal", "root.flx", source);
        for generic in [false, true] {
            let mut command = flux();
            configure_execution(&mut command, generic, &[]);
            let output = command
                .current_dir(dir.path())
                .args(["phases", "root.flx"])
                .env("FLUX_EXECUTION_METRICS", "1")
                .env("FLUX_REGISTRUM", "1")
                .output()
                .unwrap();
            let context = format!("{case} (generic = {generic})\n{source}");
            assert!(output.status.success(), "{context}: {output:?}");
            assert_eq!(
                phase_count(&output, "hir_dispatches"),
                dispatches,
                "{context}"
            );
            assert_eq!(
                phase_count(&output, "hir_root_action_entries"),
                1,
                "{context}"
            );
        }
    }
}

#[test]
fn rows_preserves_closed_schema_field_order_and_typed_empty_results() {
    for (source, expected) in [
        (
            ROWS,
            b"[{zed := 20; alpha := 1} {zed := 10; alpha := 2}]\n".as_slice(),
        ),
        (EMPTY_ROWS, b"[]\n".as_slice()),
    ] {
        let dir = TempDir::with_script("compositio-rows", "root.flx", source);
        for generic in [true, false] {
            let hir = cli(&dir, "hir", generic, &[]);
            let vm = cli(&dir, "vm", generic, &[]);
            assert_eq!(vm, hir);
            assert!(vm.status.success(), "{vm:?}");
            assert_eq!(vm.stdout, expected);
        }
    }
}

#[test]
fn composition_keeps_failure_source_and_effect_prefix() {
    let demand_fault = QUERY.replace(
        "inc(x: n): n := + x 1n",
        "inc(x: n): n := ? (< x 3n) (+ x 1n) (// 1n 0n)",
    );
    let unexpected_demand = demand_fault.replace("stream.take 2n", "stream.take 3n");
    let reducer_fault = QUERY.replace(
        "score(a: n, x: n): n := + (* a 10n) x",
        "score(a: n, x: n): n := ? (= x 3n) (// 1n 0n) (+ (* a 10n) x)",
    );
    let startup_fault = QUERY.replace("[1r -5r 3r 5r]", "[1r -5r 3r]");
    let shape_fault = QUERY.replace("form [2n 1n] [0r 4r]", "form [3n 1n] [0r 4r 1r]");
    for (source, prefix, succeeds) in [
        (
            &demand_fault,
            b"before\n[{id := 1}]\nafter\n".as_slice(),
            true,
        ),
        (&unexpected_demand, b"before\n".as_slice(), false),
        (&reducer_fault, b"before\n".as_slice(), false),
        (&startup_fault, b"".as_slice(), false),
        (&shape_fault, b"before\n".as_slice(), false),
    ] {
        let dir = TempDir::with_script("compositio-failure", "root.flx", source);
        for generic in [true, false] {
            let hir = cli(&dir, "hir", generic, &[]);
            let vm = cli(&dir, "vm", generic, &[]);
            assert_eq!(vm, hir);
            assert_eq!(vm.status.success(), succeeds, "{vm:?}");
            assert_eq!(vm.stdout, prefix);
            #[cfg(feature = "backend-audit")]
            {
                let (audited, row) = strict_row(&dir, generic, &[]);
                assert_eq!(audited, vm);
                no_reference(&row, 0);
                assert_eq!(row["backend"], "vm");
                if !succeeds {
                    assert_eq!(row["paths"]["query_published"], 0);
                }
            }
        }
    }
}

#[test]
fn output_budget_cannot_replay_a_completed_root_effect() {
    let dir = TempDir::with_script("compositio-output-budget", "root.flx", QUERY);
    for generic in [true, false] {
        let limits = [("FLUX_MAX_OUTPUT_BYTES", "7")];
        let hir = cli(&dir, "hir", generic, &limits);
        let vm = cli(&dir, "vm", generic, &limits);
        assert_eq!(vm, hir);
        assert!(!vm.status.success(), "{vm:?}");
        assert_eq!(vm.stdout, b"before\n");
        #[cfg(feature = "backend-audit")]
        {
            let (audited, row) = strict_row(&dir, generic, &limits);
            assert_eq!(audited, vm);
            no_reference(&row, 0);
            assert_eq!(row["paths"]["query_published"], 1);
        }
    }
}

#[test]
fn verified_startup_stream_drains_through_its_sealed_collector() {
    let dir = TempDir::with_script("compositio-stored-stream", "root.flx", STORED_STREAM);
    for generic in [true, false] {
        let hir = cli(&dir, "hir", generic, &[]);
        assert!(hir.status.success(), "{hir:?}");
        assert_eq!(hir.stdout, b"before\n[2 3]\nafter\n");
        let vm = cli(&dir, "vm", generic, &[]);
        assert_eq!(vm, hir);
        #[cfg(feature = "backend-audit")]
        {
            let (audit, row) = strict_row(&dir, generic, &[]);
            assert_eq!(audit, vm);
            no_reference(&row, 0);
            assert_eq!(row["startup"]["initializers_published"], 1);
            assert_eq!(row["paths"]["stream_owned"], 1);
            assert_eq!(row["paths"]["stream_callback_entered"], 2);
            assert_eq!(row["paths"]["stream_callback_returned"], 2);
            assert_eq!(row["paths"]["stream_published"], 1);
        }
    }
}

#[test]
fn verified_startup_composes_with_owned_dependent_streams() {
    const DEPENDENT_AFTER_STARTUP: &str = r#"<< stream
seed := 4n
twice(x:n):n := * x 2n
!^ =>
    ! print "before"
    initial := stream[x ; x: stream.from [1n 2n 3n 4n], y: stream.from [x]]
    plan := [: seed (stream.map &twice initial)
    ! print (stream.collect plan)
"#;
    let dir = TempDir::with_script(
        "compositio-dependent-after-startup",
        "root.flx",
        DEPENDENT_AFTER_STARTUP,
    );
    for generic in [true, false] {
        let hir = cli(&dir, "hir", generic, &[]);
        assert!(hir.status.success(), "{hir:?}");
        assert_eq!(hir.stdout, b"before\n[2 4 6 8]\n");
        let vm = cli(&dir, "vm", generic, &[]);
        assert_eq!(vm, hir);
        #[cfg(feature = "backend-audit")]
        {
            let (_, row) = strict_row(&dir, generic, &[]);
            no_reference(&row, 0);
            assert_eq!(row["startup"]["initializers_published"], 1);
            assert_eq!(row["static_unsupported_entries"], 0);
            assert_eq!(row["runtime_unsupported_entries"], 0);
            assert_eq!(row["paths"]["stream_owned"], 1);
            assert_eq!(row["paths"]["stream_published"], 1);
            assert!(row["vm_instructions"].as_u64().unwrap() > 0);
        }
    }
}

#[test]
fn composed_work_cutoffs_keep_the_first_failing_operation() {
    let dir = TempDir::with_script("compositio-work", "root.flx", QUERY);
    for generic in [true, false] {
        for work in ["4", "20", "40", "81", "100", "150", "162", "163"] {
            let limit = [("FLUX_MAX_WORK", work)];
            let reference = cli(&dir, "hir", generic, &limit);
            let candidate = cli(&dir, "vm", generic, &limit);
            assert_eq!(candidate, reference);
            assert_eq!(
                candidate.status.success(),
                work == "163",
                "{work}: {candidate:?}"
            );
        }
    }
}

#[test]
fn composed_root_respects_host_authority_and_cancels_after_prior_effect() {
    use flux_lang::{
        CancellationToken, ExecutionBackend, FsInput, HostCapabilities, HostEnvironment,
        RuntimeOptions,
    };
    use std::io::{self, Write};

    struct Console<'a> {
        token: Option<&'a CancellationToken>,
        bytes: Vec<u8>,
    }

    impl Write for Console<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(bytes);
            if self.bytes.ends_with(b"before\n") {
                if let Some(token) = self.token {
                    token.cancel();
                }
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let dir = TempDir::with_script("compositio-host", "root.flx", QUERY);
    let loaded = flux_lang::modules::load(dir.join("root.flx")).unwrap();
    let ready = loaded.prepare(flux_lang::semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        for cancel in [false, true] {
            let run = |backend: ExecutionBackend| {
                let token = CancellationToken::new();
                let mut console = Console {
                    token: cancel.then_some(&token),
                    bytes: Vec::new(),
                };
                let host = HostEnvironment {
                    files: &mut FsInput,
                    stdin: &mut io::empty(),
                    arguments: &[],
                    stdout: &mut console,
                    capabilities: if cancel {
                        HostCapabilities::ALL
                    } else {
                        HostCapabilities::NONE
                    },
                };
                let error = backend
                    .during(|| {
                        flux_lang::hir_eval::run_admitted_in_host(
                            ready.execution_ir(),
                            host,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            cancel.then_some(&token),
                        )
                    })
                    .unwrap_err();
                (error, console.bytes)
            };
            let (error, output) = run(ExecutionBackend::Vm);
            assert_eq!((error.clone(), output.clone()), run(ExecutionBackend::Hir));
            if cancel {
                assert!(error.message.contains("execution cancelled"), "{error:?}");
                assert_eq!(output, b"before\n");
            } else {
                assert!(
                    error.message.contains("uncaught operational failure"),
                    "{error:?}"
                );
                assert!(output.is_empty());
            }
        }
    }
}
