use crate::support::{configure_execution, flux, piped_output, TempDir};
use flux_lang::{
    hir::ExecutionIr,
    hir_eval, parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend as Backend, FsInput, HostCapabilities, HostEnvironment,
    RuntimeOptions,
};
use std::io::{self, Write};

const TRAVERSAL: &str = include_str!("../../benchmarks/traversatio_v/owned-contextual.flx");
const MIN_TRAVERSAL: &str = r#"pick(x:n):?n := ? (= x 9n) ?0 (?1 (// 32n x))
check(x:n):n^n := ^ =>
    ? (= x 9n) (^: 44n) (// 32n x)
optional(xs:[n]):?[n] := @>/ pick xs
result(xs:[n]):[n]^n := @>/ check xs
!^ =>
    ! print (optional [16n 9n 0n])
    ! print (result [16n 9n 0n])
"#;
const EFFECT: &str = r#"<< io
!^ =>
    ! print "before"
    text := ^? ! io.read "missing.flx"
    ! print text
"#;

#[test]
fn strict_root_owns_the_full_and_minimized_traversal_and_its_ordered_prints() {
    for (source, stdout, traversals, callbacks) in [
        (
            TRAVERSAL,
            b"?1 []\n?1 [2 4]\n?0\nok []\nok [2 4]\nerr 44\n".as_slice(),
            "6",
            "8",
        ),
        (MIN_TRAVERSAL, b"?0\nerr 44\n".as_slice(), "2", "4"),
    ] {
        let dir = TempDir::with_script("radix-traversal", "root.flx", source);
        for generic in [false, true] {
            let mut command = flux();
            configure_execution(&mut command, generic, &[]);
            let measured = command
                .current_dir(dir.path())
                .args(["--backend", "vm", "phases", "root.flx"])
                .env("FLUX_EXECUTION_METRICS", "1")
                .env("FLUX_MACHINA_METRICS", "1");
            #[cfg(feature = "backend-audit")]
            let sidecar = dir.join(format!("strict-{generic}.jsonl"));
            #[cfg(feature = "backend-audit")]
            measured
                .env("FLUX_BACKEND_AUDIT", &sidecar)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict");

            let vm = measured.output().unwrap();
            assert!(vm.status.success(), "{vm:?}");
            assert_eq!(vm.stdout, stdout);
            let stderr = std::str::from_utf8(&vm.stderr).unwrap();
            for (key, count) in [
                ("hir_dispatches", "0"),
                ("hir_fallback_dispatches", "0"),
                ("hir_root_action_entries", "0"),
                ("vm_root_action_constructed", "1"),
                ("vm_root_action_forced", "1"),
                ("vm_owned_sequence_traversals", traversals),
                ("vm_traversal_publications", traversals),
                ("vm_traversal_callback_entries", callbacks),
                ("vm_traversal_callback_returns", callbacks),
            ] {
                assert!(
                    stderr
                        .lines()
                        .any(|line| line.split_once('\t') == Some((key, count))),
                    "missing {key}={count}: {stderr}"
                );
            }

            #[cfg(feature = "backend-audit")]
            {
                let row: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
                assert_eq!(row["backend"], "vm");
                for key in [
                    "reference_eval_entries",
                    "reference_reentries_refused",
                    "unsupported_entries",
                    "hir_root_action_entries",
                ] {
                    assert_eq!(row[key], 0, "{key}: {row}");
                }
            }

            let mut command = flux();
            configure_execution(&mut command, generic, &[]);
            let hir = command
                .current_dir(dir.path())
                .args(["--backend", "hir", "phases", "root.flx"])
                .env("FLUX_MACHINA_METRICS", "1")
                .output()
                .unwrap();
            assert_eq!(hir.status, vm.status);
            assert_eq!(hir.stdout, vm.stdout);
            fn work(bytes: &[u8]) -> &str {
                std::str::from_utf8(bytes)
                    .unwrap()
                    .lines()
                    .find_map(|line| line.strip_prefix("work_units\t"))
                    .unwrap()
            }
            assert_eq!(work(&vm.stderr), work(&hir.stderr));
        }
    }
}

#[test]
fn developer_preview_keeps_its_mixed_traversal_calibration() {
    for (source, expected) in [(TRAVERSAL, "42"), (MIN_TRAVERSAL, "18")] {
        let dir = TempDir::with_script("radix-preview", "root.flx", source);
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
            assert!(output.status.success(), "{output:?}");
            let counters = std::str::from_utf8(&output.stderr).unwrap();
            assert!(
                counters
                    .lines()
                    .any(|line| { line.split_once('\t') == Some(("hir_dispatches", expected)) }),
                "{counters}"
            );
            assert!(counters
                .lines()
                .any(|line| line == "hir_root_action_entries\t1"));
        }
    }
}

#[test]
fn inspection_publishes_non_integral_structured_and_suspended_values_without_forcing_them() {
    let input = b":type io.print \"inert\"\n(2.5r, \"x\")\n:view .{yes := 1b, values := [1n 2n]}\nio.print \"inert\"\n:quit\n";
    let hir = piped_output(flux().args(["--backend", "hir", "repl"]), input);
    let vm = piped_output(flux().args(["--backend", "vm", "repl"]), input);
    assert!(vm.status.success() && vm.stderr.is_empty(), "{vm:?}");
    assert_eq!(vm.stdout, hir.stdout);
    let stdout = std::str::from_utf8(&vm.stdout).unwrap();
    assert!(stdout.contains("(2.5, \"x\") : (r,s)") && stdout.contains("<action>"));
    assert!(!stdout.contains("inert"), "{stdout}");
}

#[test]
fn guarded_root_preserves_ordered_output_typed_failure_and_cancellation() {
    struct Sink<'a> {
        token: Option<&'a CancellationToken>,
        bytes: Vec<u8>,
    }
    impl Write for Sink<'_> {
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

    // Inject the file failure to avoid depending on cwd or any real file.
    struct Missing;
    impl flux_lang::RuntimeInput for Missing {
        fn open(&mut self, name: &str) -> io::Result<flux_lang::OpenedInput> {
            assert_eq!(name, "missing.flx");
            Err(io::ErrorKind::NotFound.into())
        }
    }

    let dir = TempDir::with_script("radix-effects", "root.flx", EFFECT);
    let loaded = flux_lang::modules::load(dir.join("root.flx")).unwrap();
    let prepared = loaded.prepare(Mode::Script).unwrap();
    let ir = ExecutionIr::admit(prepared.hir()).unwrap();
    for optimize in [false, true] {
        for (capabilities, cancel) in [
            (HostCapabilities::ALL, false),
            (HostCapabilities::NONE, false),
            (HostCapabilities::ALL, true),
        ] {
            let run = |backend: Backend| {
                let token = CancellationToken::new();
                let mut output = Sink {
                    token: cancel.then_some(&token),
                    bytes: Vec::new(),
                };
                let error = backend
                    .during(|| {
                        hir_eval::run_admitted_in_host(
                            ir,
                            HostEnvironment {
                                files: &mut Missing,
                                stdin: &mut io::empty(),
                                arguments: &[],
                                stdout: &mut output,
                                capabilities,
                            },
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            cancel.then_some(&token),
                        )
                    })
                    .unwrap_err();
                (error, output.bytes)
            };
            let (error, output) = run(Backend::Vm);
            assert_eq!((error.clone(), output.clone()), run(Backend::Hir));
            if cancel {
                assert_eq!(error.message, "R0001: execution cancelled");
            } else {
                assert!(
                    error.message.contains("uncaught operational failure"),
                    "{error:?}"
                );
            }
            let expected = if capabilities == HostCapabilities::NONE {
                b"".as_slice()
            } else {
                b"before\n"
            };
            assert_eq!(output, expected);
        }
    }
}

#[test]
fn generic_force_preserves_action_formals_with_guarded_leaves_and_absence() {
    const PLAIN: &str = r#"make(x:n):!n := ! =>
    x
relay(step:!n):!n := ! =>
    ! step
! =>
    ! (relay (make 13n))
"#;
    let vm = Backend::Vm.during(|| flux_lang::run_source(PLAIN)).unwrap();
    assert_eq!(vm.status, 13);

    let guarded = PLAIN.replace("! (relay", "shown := ! print \"before\"\n    ! (relay");
    let absence = PLAIN.replace("    ! step", "    optional:?n := ?0\n    ! step");
    for (source, expected) in [(guarded, b"before\n".as_slice()), (absence, b"".as_slice())] {
        let parsed = parser::parse(&source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: Backend, max_work| {
                let mut stdout = Vec::new();
                let result = backend.during(|| {
                    prepared.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut io::empty(),
                        &[],
                        &mut stdout,
                        RuntimeOptions {
                            optimize,
                            resources: flux_lang::ResourcePolicy {
                                max_work,
                                ..flux_lang::ResourcePolicy::default()
                            },
                        },
                        true,
                    )
                });
                (result, stdout)
            };
            let (reference, stdout) = run(Backend::Hir, usize::MAX);
            let (reference, _, logical) = reference.unwrap();
            assert_eq!(reference.status, 13);
            assert_eq!(stdout, expected);
            let work = logical.unwrap().work_units;
            let (candidate, stdout) = run(Backend::Vm, usize::MAX);
            let (candidate, metrics, logical) = candidate.unwrap();
            assert_eq!(candidate.status, 13);
            assert_eq!(stdout, expected);
            assert_eq!(logical.unwrap().work_units, work);
            assert_eq!(
                metrics.hir_dispatches
                    + metrics.hir_fallback_dispatches
                    + metrics.hir_root_action_entries,
                0
            );
            for limit in 1..=work {
                let outcome = |backend| {
                    let (result, stdout) = run(backend, limit);
                    (result.map(|(out, _, _)| out.status), stdout)
                };
                assert_eq!(outcome(Backend::Vm), outcome(Backend::Hir), "work={limit}");
            }
        }
    }
}

#[test]
fn absent_entry_and_raw_non_action_use_the_original_result_contract() {
    let callable_only = "answer(x:n):n := + x 1n\n";
    for source in ["", callable_only] {
        let result = Backend::Vm
            .during(|| flux_lang::run_source(source))
            .unwrap();
        assert_eq!(result.status, 0);
        assert!(result.stdout.is_empty());
    }

    for (source, diagnostic) in [
        ("root := 42n\n", "expected a suspended action"),
        ("root := // 1n 0n\n", "division by zero"),
    ] {
        let source = parser::parse(source).unwrap();
        let prepared = prepare(&source, Mode::Script).unwrap();
        let mut raw = prepared.hir().clone();
        raw.entry = Some(raw.groups.remove(0).remove(0).body);
        let linked = ExecutionIr::admit(&raw).unwrap();
        let run = |backend: Backend| {
            let mut stdout = Vec::new();
            let result = backend.during(|| {
                hir_eval::run_admitted_in_host(
                    linked,
                    HostEnvironment {
                        files: &mut FsInput,
                        stdin: &mut io::empty(),
                        arguments: &[],
                        stdout: &mut stdout,
                        capabilities: HostCapabilities::ALL,
                    },
                    RuntimeOptions::default(),
                    None,
                )
            });
            assert!(stdout.is_empty());
            result.unwrap_err()
        };
        let actual = run(Backend::Vm);
        assert_eq!(actual, run(Backend::Hir));
        assert!(actual.message.contains(diagnostic), "{actual:?}");
    }
}
