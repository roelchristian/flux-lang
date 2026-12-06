//! Backend selection does not imply executable closure or change the default.
use crate::support::{configure_execution, flux, piped_output, TempDir};
use flux_lang::{
    hir::ExecutionIr,
    hir_eval, parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend as Backend, FsInput, HostCapabilities, HostCapability,
    HostEnvironment, OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::{io, panic::catch_unwind, process::Output};

const CLOSED: &str = "base := + 20n 21n\n! =>\n    + base 1n\n";
const UNOWNED_STARTUP: &str = r#"<< lin
opts := .{basis:=1n, max_restarts:=0n, tolerance:=1e-10r}
collection := # [(@@ &lin.eigsh_apply (1n, 1n, &-:, opts)) (@@ &lin.eigsh_apply (1n, 1n, &-:, opts))]
!^ =>
    ! print "before"
    ! print collection
"#;
const UNOWNED_ROOT: &str = r#"<< lin
!^ =>
    opts := .{basis:=1n, max_restarts:=0n, tolerance:=1e-10r}
    ! print "before"
    ! print (# [(@@ &lin.eigsh_apply (1n, 1n, &-:, opts)) (@@ &lin.eigsh_apply (1n, 1n, &-:, opts))])
"#;
const GUARDED: &str =
    include_str!("../../benchmarks/qualification/transitus/actio-ii/guarded-pid.flx");

fn stderr(output: &Output) -> &str {
    std::str::from_utf8(&output.stderr).unwrap()
}

fn count(output: &Output, key: &str) -> usize {
    stderr(output)
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once('\t')?;
            (name == key).then(|| value.parse().unwrap())
        })
        .unwrap_or_else(|| panic!("missing {key} in {output:?}"))
}

#[test]
fn cli_switch_precedence_and_profiling_routes() {
    let dir = TempDir::with_script("electio-cli", "closed.flx", CLOSED);
    for optimize in [false, true] {
        for mode in [None, Some("run-hir"), Some("profile"), Some("phases")] {
            let mut command = flux();
            configure_execution(&mut command, !optimize, &[]);
            let vm = command
                .current_dir(dir.path())
                .args(["--backend", "vm"])
                .args(mode)
                .arg("closed.flx")
                .env("FLUX_BACKEND", "hir")
                .env("FLUX_EXECUTION_METRICS", "1")
                .output()
                .unwrap();
            assert_eq!(
                vm.status.code(),
                Some(if mode == Some("phases") { 0 } else { 42 }),
                "{mode:?}: {vm:?}"
            );
            assert!(vm.stdout.is_empty(), "{vm:?}");
            match mode {
                Some("profile") => assert!(stderr(&vm).contains("Resource profile")),
                Some("phases") => {
                    assert!(count(&vm, "scalar_vm_instructions") > 0);
                    assert_eq!(count(&vm, "hir_dispatches"), 0);
                    assert_eq!(count(&vm, "hir_root_action_entries"), 0);
                }
                _ => assert!(vm.stderr.is_empty(), "{vm:?}"),
            }
        }
    }

    for (flag, env, preview, vm) in [
        (None, None, false, false),
        (None, None, true, true),
        (None, Some("vm"), false, true),
        (None, Some("default"), true, false),
        (None, Some("hir"), true, false),
        (Some("hir"), Some("vm"), true, false),
        (Some("default"), Some("vm"), true, false),
        (Some("vm"), Some("invalid-but-overridden"), true, true),
    ] {
        let mut command = flux();
        if let Some(flag) = flag {
            command.args(["--backend", flag]);
        }
        if let Some(env) = env {
            command.env("FLUX_BACKEND", env);
        }
        let output = command
            .current_dir(dir.path())
            .args(["phases", "closed.flx"])
            .env("FLUX_REGISTRUM", if preview { "1" } else { "0" })
            .env("FLUX_EXECUTION_METRICS", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(count(&output, "scalar_vm_instructions") > 0, vm);
        assert_eq!(count(&output, "hir_dispatches") > 0, !vm);
        assert_eq!(count(&output, "hir_root_action_entries"), usize::from(!vm));
    }

    for backend in ["preview", "invalid", ""] {
        let flag_error = flux().args(["--backend", backend]).output().unwrap();
        assert!(!flag_error.status.success());
        assert!(stderr(&flag_error).contains("--backend: expected default, hir, or vm"));
        let env_error = flux()
            .current_dir(dir.path())
            .arg("closed.flx")
            .env("FLUX_BACKEND", backend)
            .output()
            .unwrap();
        assert!(!env_error.status.success());
        assert!(stderr(&env_error).contains("FLUX_BACKEND: expected default, hir, or vm"));
    }
}

#[test]
fn strict_vm_refuses_before_effects_without_an_audit_sidecar() {
    for (source, output_prefix, refusal) in [
        (
            UNOWNED_STARTUP,
            b"before\n".as_slice(),
            "VM backend cannot own an eager initializer",
        ),
        (
            UNOWNED_ROOT,
            b"before\n".as_slice(),
            "VM backend cannot own this program entry",
        ),
    ] {
        let dir = TempDir::with_script("electio-refusal", "root.flx", source);
        for optimize in [false, true] {
            for mode in [None, Some("run-hir"), Some("profile"), Some("phases")] {
                let mut command = flux();
                configure_execution(&mut command, !optimize, &[]);
                command.current_dir(dir.path()).args(mode).arg("root.flx");
                let hir = command.env("FLUX_BACKEND", "hir").output().unwrap();
                assert!(hir.status.success(), "{hir:?}");
                assert!(hir.stdout.starts_with(output_prefix), "{hir:?}");

                let vm = command.env("FLUX_BACKEND", "vm").output().unwrap();
                assert!(!vm.status.success(), "{vm:?}");
                assert!(vm.stdout.is_empty(), "{vm:?}");
                assert!(stderr(&vm).contains(refusal), "{vm:?}");
            }
        }
    }
}

#[test]
fn repl_runs_value_presentation_and_timing_in_the_selected_scope() {
    let mut command = flux();
    let repl = piped_output(
        command.args(["--backend", "vm", "repl"]),
        b"base := 6z\npoly(x:z):z := + (* x x) base\n:type poly 6z\npoly 6z\n:view poly 3z\n:time poly 3z\n:quit\n",
    );
    assert!(repl.status.success(), "{repl:?}");
    assert!(repl.stderr.is_empty(), "{repl:?}");
    let out = std::str::from_utf8(&repl.stdout).unwrap();
    assert!(
        out.starts_with("z\n42 : z\n15 : z\n15 : z\nelapsed: "),
        "{repl:?}"
    );

    let rejected = piped_output(
        flux().env("FLUX_BACKEND", "vm"),
        b"<< lin\nopts := .{basis:=1n, max_restarts:=0n, tolerance:=1e-10r}\ncollection := # [(@@ &lin.eigsh_apply (1n, 1n, &-:, opts)) (@@ &lin.eigsh_apply (1n, 1n, &-:, opts))]\n:type collection\ncollection\n:reset\n+ 2n 3n\n:quit\n",
    );
    assert!(rejected.status.success(), "{rejected:?}");
    assert!(stderr(&rejected).contains("VM backend cannot own an eager initializer"));
    let out = std::str::from_utf8(&rejected.stdout).unwrap();
    assert!(out.starts_with("n\n"), "{rejected:?}");
    assert!(!out.contains("2 : n"), "{rejected:?}");
    assert!(out.contains("5 : n"), "{rejected:?}");
}

#[test]
fn prepared_execution_is_scoped_per_thread_and_restored_after_unwinding() {
    let parsed = parser::parse(CLOSED).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = || {
            let mut output = Vec::new();
            let (value, metrics, numerical) = prepared
                .run_with_host_execution_metrics(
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
                .unwrap();
            assert_eq!(value.status, 42);
            assert!(output.is_empty());
            (metrics, numerical.unwrap().work_units)
        };
        let (initial, hir_work) = run();
        assert!(initial.hir_dispatches > 0);
        assert_eq!(initial.scalar_vm_instructions, 0);

        Backend::Vm.during(|| {
            let (vm, vm_work) = run();
            assert!(vm.scalar_vm_instructions > 0);
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);
            assert_eq!(vm_work, hir_work);

            let (hir, _) = Backend::Hir.during(run);
            assert!(hir.hir_dispatches > 0);
            assert_eq!(hir.scalar_vm_instructions, 0);
            let (default, _) = Backend::Default.during(run);
            assert!(default.hir_dispatches > 0);
            assert_eq!(default.scalar_vm_instructions, 0);

            assert!(catch_unwind(|| Backend::Hir.during(|| panic!("nested host unwind"))).is_err());
            assert!(run().0.scalar_vm_instructions > 0);
        });
        assert_eq!(run().0.scalar_vm_instructions, 0);
        assert!(Backend::Preview.during(run).0.scalar_vm_instructions > 0);
        for backend in [Backend::Hir, Backend::Default] {
            let (reference, _) = backend.during(|| hir_eval::with_registrum(true, run));
            assert_eq!(reference.scalar_vm_instructions, 0);
            assert!(reference.hir_dispatches > 0);
        }
        let (strict, _) = Backend::Vm.during(|| hir_eval::with_registrum(false, run));
        assert!(strict.scalar_vm_instructions > 0);
        assert_eq!(strict.hir_dispatches, 0);

        hir_eval::with_registrum(true, || {
            assert!(run().0.scalar_vm_instructions > 0);
            let (reference, _) = hir_eval::with_registrum(false, run);
            assert_eq!(reference.scalar_vm_instructions, 0);
            assert_eq!(Backend::Default.during(run).0.scalar_vm_instructions, 0);
            assert!(run().0.scalar_vm_instructions > 0);
        });
        assert_eq!(run().0.scalar_vm_instructions, 0);
    }
}

#[test]
fn registrum_scope_cannot_downgrade_explicit_vm_or_repeat_effects() {
    let parsed = parser::parse(UNOWNED_STARTUP).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let mut output = Vec::new();
    let rejected = Backend::Vm
        .during(|| hir_eval::with_registrum(true, || prepared.run_with_output(&mut output)))
        .unwrap_err();
    assert!(rejected
        .message
        .contains("VM backend cannot own an eager initializer"));
    assert!(output.is_empty());

    hir_eval::with_registrum(true, || prepared.run_with_output(&mut output)).unwrap();
    assert_eq!(output, b"before\n2\n");
}

#[test]
fn independent_hir_host_grants_cancellation_and_entry_diagnostics() {
    let parsed = parser::parse(GUARDED).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let run = |backend: Backend, capabilities, token| {
        let mut output = Vec::new();
        let result = backend.during(|| {
            hir_eval::run_admitted_in_host(
                ExecutionIr::admit(prepared.hir()).unwrap(),
                HostEnvironment {
                    files: &mut FsInput,
                    stdin: &mut io::empty(),
                    arguments: &[],
                    stdout: &mut output,
                    capabilities,
                },
                RuntimeOptions::default(),
                token,
            )
        });
        assert!(output.is_empty());
        result.map(|result| result.status)
    };
    for capabilities in [
        HostCapabilities::NONE,
        HostCapabilities::NONE.with(HostCapability::ProcessId),
    ] {
        assert_eq!(
            run(Backend::Vm, capabilities, None),
            run(Backend::Hir, capabilities, None)
        );
    }
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let actual = run(Backend::Vm, HostCapabilities::ALL, Some(&cancelled)).unwrap_err();
    assert_eq!(actual.message, "R0001: execution cancelled");

    let parsed = parser::parse("value := 1n\n").unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let mut raw = prepared.hir().clone();
    raw.entry = Some(raw.groups.remove(0).remove(0).body);
    for backend in [Backend::Hir, Backend::Vm] {
        let error = backend
            .during(|| {
                hir_eval::run_admitted_in_host(
                    ExecutionIr::admit(&raw).unwrap(),
                    HostEnvironment {
                        files: &mut FsInput,
                        stdin: &mut io::empty(),
                        arguments: &[],
                        stdout: &mut Vec::new(),
                        capabilities: HostCapabilities::NONE,
                    },
                    RuntimeOptions::default(),
                    None,
                )
            })
            .unwrap_err();
        assert_eq!(error.message, "R0001: expected a suspended action");
    }
    assert_eq!(
        Backend::Vm
            .during(|| flux_lang::run_source("value := 1n\n"))
            .unwrap()
            .status,
        0
    );
}

#[test]
fn invalid_host_options_and_pre_cancelled_tokens_precede_vm_ownership_refusal() {
    let parsed = parser::parse(UNOWNED_STARTUP).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let run = |backend: Backend, options, token| {
        let mut stdout = Vec::new();
        let error = backend
            .during(|| {
                hir_eval::run_admitted_in_host(
                    ExecutionIr::admit(prepared.hir()).unwrap(),
                    HostEnvironment {
                        files: &mut FsInput,
                        stdin: &mut io::empty(),
                        arguments: &[],
                        stdout: &mut stdout,
                        capabilities: HostCapabilities::ALL,
                    },
                    options,
                    token,
                )
            })
            .unwrap_err();
        assert!(stdout.is_empty());
        error
    };

    let mut invalid = RuntimeOptions::default();
    invalid.resources.max_rank = 0;
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    for token in [None, Some(&cancelled)] {
        let error = run(Backend::Vm, invalid, token);
        assert_eq!(error, run(Backend::Hir, invalid, token));
        assert_eq!(
            error.message,
            "R0001: runtime max_rank must be from 1 through 16"
        );
    }

    let options = RuntimeOptions::default();
    let error = run(Backend::Vm, options, Some(&cancelled));
    assert_eq!(error, run(Backend::Hir, options, Some(&cancelled)));
    assert_eq!(error.message, "R0001: execution cancelled");
    assert!(run(Backend::Vm, options, None)
        .message
        .contains("VM backend cannot own an eager initializer"));
}

#[test]
fn nested_host_runs_do_not_change_an_already_running_machine() {
    #[derive(Default)]
    struct Files(Vec<String>);
    impl RuntimeInput for Files {
        fn open(&mut self, name: &str) -> io::Result<OpenedInput> {
            self.0.push(name.to_owned());
            match name {
                "primary" => {
                    let nested = Backend::Hir
                        .during(|| flux_lang::run_source(UNOWNED_STARTUP))
                        .unwrap();
                    assert_eq!(nested.stdout, "before\n2\n");
                    Err(io::ErrorKind::NotFound.into())
                }
                "cleanup" => {
                    let nested = flux_lang::run_source(UNOWNED_STARTUP).unwrap_err();
                    assert!(nested.message.contains("VM backend cannot own"));
                    Ok(OpenedInput {
                        reader: Box::new(io::empty()),
                        byte_len: Some(0),
                    })
                }
                other => panic!("unexpected file read: {other}"),
            }
        }
    }

    let parsed = parser::parse(include_str!(
        "../../tests/fixtures/effects/control/owned-cleanup.flx"
    ))
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let mut files = Files::default();
        let mut output = Vec::new();
        let (result, metrics, _) = Backend::Vm
            .during(|| {
                prepared.run_with_host_execution_metrics(
                    &mut files,
                    &mut io::empty(),
                    &[],
                    &mut output,
                    RuntimeOptions {
                        optimize,
                        ..RuntimeOptions::default()
                    },
                    false,
                )
            })
            .unwrap();
        assert_eq!(result.status, 19);
        assert_eq!(files.0, ["primary", "cleanup"]);
        assert_eq!(output, b"primary failure\n");
        assert!(metrics.scalar_vm_instructions > 0);
        assert_eq!(metrics.hir_dispatches + metrics.hir_root_action_entries, 0);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn strict_audit_observes_selection_without_selecting_the_backend() {
    let dir = TempDir::with_script("electio-audit", "closed.flx", CLOSED);
    std::fs::write(dir.join("unowned.flx"), UNOWNED_STARTUP).unwrap();
    for (backend, file, owner, unsupported) in [
        ("hir", "closed.flx", "hir", 0),
        ("vm", "closed.flx", "vm", 0),
        ("vm", "unowned.flx", "none", 1),
    ] {
        let sidecar = dir.join(format!("{backend}-{file}.jsonl"));
        let output = flux()
            .current_dir(dir.path())
            .args(["--backend", backend, file])
            .env("FLUX_REGISTRUM", "1")
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .output()
            .unwrap();
        assert!(output.stdout.is_empty(), "{output:?}");
        let record: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(record["schema"], 2, "{record}");
        assert_eq!(record["backend"], owner, "{record}");
        assert_eq!(record["unsupported_entries"], unsupported);
        assert_eq!(record["reference_reentries_refused"], 0);
        assert_eq!(
            record["reference_eval_entries"].as_u64().unwrap() > 0,
            owner == "hir"
        );
        assert_eq!(
            record["vm_instructions"].as_u64().unwrap() > 0,
            owner == "vm"
        );
    }
}
