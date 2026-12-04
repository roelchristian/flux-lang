use crate::support::{configure_execution, flux, TempDir};
use std::process::{Command, Output};

const SOURCE: &str = include_str!("../../tests/fixtures/embedding/action-form.flx");
const PREFIX: &[u8] = b"staged input\n";
const COMPLETE: &[u8] = b"staged input\narray [3 2] [-0 0 1 3 -2 -4]\n";

fn configured(dir: &TempDir, generic: bool, limits: &[(&str, &str)]) -> Command {
    let mut command = flux();
    configure_execution(&mut command, generic, limits);
    command
        .current_dir(dir.path())
        .env_remove("FLUX_BACKEND")
        .env_remove("FLUX_REGISTRUM")
        .env_remove("FLUX_BACKEND_AUDIT")
        .env_remove("FLUX_BACKEND_AUDIT_REFERENCE")
        .env_remove("FLUX_BACKEND_AUDIT_TRACE_LIMIT")
        .env_remove("FLUX_EXECUTION_METRICS")
        .env_remove("FLUX_MACHINA_METRICS")
        .env("NO_COLOR", "1");
    command
}

fn command(dir: &TempDir, backend: &str, generic: bool, limits: &[(&str, &str)]) -> Command {
    let mut command = configured(dir, generic, limits);
    command.args(["--backend", backend]);
    command
}

fn measured(dir: &TempDir, backend: Option<&str>, generic: bool) -> Output {
    let mut run = configured(dir, generic, &[]);
    if let Some(backend) = backend {
        run.args(["--backend", backend]);
    } else {
        run.env("FLUX_REGISTRUM", "1");
    }
    run.env("FLUX_MACHINA_METRICS", "1")
        .env("FLUX_EXECUTION_METRICS", "1")
        .args(["phases", "root.flx"])
        .output()
        .unwrap()
}

fn check(dir: &TempDir, generic: bool, limits: &[(&str, &str)]) -> Output {
    let run = |backend| {
        command(dir, backend, generic, limits)
            .args(["run-hir", "root.flx"])
            .output()
            .unwrap()
    };
    let candidate = run("vm");
    let reference = run("hir");
    assert_eq!(candidate.status, reference.status, "{candidate:?}");
    assert_eq!(candidate.stdout, reference.stdout, "{candidate:?}");
    assert_eq!(candidate.stderr, reference.stderr, "{candidate:?}");
    candidate
}

fn metric(output: &Output, name: &str) -> usize {
    std::str::from_utf8(&output.stderr)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find(|(key, _)| *key == name)
        .unwrap_or_else(|| panic!("missing {name}: {output:?}"))
        .1
        .parse()
        .unwrap()
}

#[test]
fn in_action_form_enters_once_and_keeps_its_view_and_work() {
    let dir = TempDir::with_script("nucleus-iii-action-form", "root.flx", SOURCE);
    for generic in [true, false] {
        let hir = measured(&dir, Some("hir"), generic);
        let vm = measured(&dir, Some("vm"), generic);
        assert!(hir.status.success() && vm.status.success(), "{vm:?}");
        assert_eq!(hir.stdout, COMPLETE);
        assert_eq!(vm.stdout, COMPLETE);
        assert_eq!(metric(&hir, "work_units"), 35);
        for (name, count) in [
            ("hir_dispatches", 0),
            ("hir_fallback_dispatches", 0),
            ("hir_root_action_entries", 0),
            ("nucleus_array_calls", 2),
            ("vm_nested_action_entered", 1),
            ("vm_nested_action_returned", 1),
            ("vm_host_leaf_returned", 2),
            ("vm_startup_initializer_publications", 1),
            ("vm_ready_packed_commits", 0),
            ("vm_ready_packed_replays", 0),
            ("work_units", 35),
        ] {
            assert_eq!(metric(&vm, name), count, "{name}: {vm:?}");
        }

        #[cfg(feature = "backend-audit")]
        assert_no_reference(&dir, generic, COMPLETE);
    }
}

#[test]
fn new_form_leaf_does_not_widen_no_startup_preview_roots() {
    const SOURCE: &str = include_str!("../../tests/fixtures/embedding/action-form-preview.flx");
    let dir = TempDir::with_script("nucleus-iii-preview", "root.flx", SOURCE);
    let legacy = SOURCE.replace("(form [2n 1n] [2n 3n])", "[2n 3n]");
    let control = TempDir::with_script("nucleus-iii-preview-control", "root.flx", &legacy);
    for generic in [true, false] {
        let hir = measured(&dir, Some("hir"), generic);
        let vm = measured(&dir, Some("vm"), generic);
        let preview = measured(&dir, None, generic);
        for result in [&hir, &vm, &preview] {
            assert!(result.status.success(), "{result:?}");
            assert_eq!(result.stdout, b"7\narray [2 1] [2 3]\n");
            assert_eq!(metric(result, "work_units"), 41);
            assert_eq!(metric(result, "vm_startup_initializer_publications"), 0);
        }
        assert_eq!(metric(&vm, "hir_dispatches"), 0);
        assert_eq!(metric(&vm, "hir_fallback_dispatches"), 0);
        assert_eq!(metric(&vm, "hir_root_action_entries"), 0);
        assert_eq!(metric(&vm, "vm_root_action_forced"), 1);
        assert_eq!(metric(&vm, "nucleus_array_calls"), 1);

        // The preceding act.map would otherwise make the Context loop
        // accept early, before visiting this form in the site array.
        assert_eq!(metric(&hir, "hir_dispatches"), 25);
        assert_eq!(metric(&preview, "hir_dispatches"), 22);
        assert_eq!(metric(&preview, "hir_fallback_dispatches"), 22);
        assert_eq!(metric(&preview, "hir_root_action_entries"), 1);
        assert_eq!(metric(&preview, "vm_root_action_forced"), 0);
        assert_eq!(metric(&preview, "nucleus_array_calls"), 0);
        // Preview still delegates the ordinary callback to its existing island.
        assert!(metric(&preview, "scalar_vm_instructions") > 0);

        let control = measured(&control, None, generic);
        assert!(control.status.success(), "{control:?}");
        assert_eq!(control.stdout, b"7\n[2 3]\n");
        assert_eq!(metric(&control, "work_units"), 35);
        assert_eq!(metric(&control, "hir_dispatches"), 0);
        assert_eq!(metric(&control, "vm_root_action_forced"), 1);
    }
}

#[test]
fn form_guard_runs_after_both_operands_and_suspension_stays_inert() {
    for (name, replace, span, message) in [
        (
            "bad-volume",
            "form [2n 3n] [-0.0r 1r -2r 0.0r 3r]",
            "root.flx:3:5",
            "array shape does not match the number of elements",
        ),
        (
            "shape-operand-first",
            "form [// 1n 0n] [// 2n 0n]",
            "root.flx:3:11",
            "division by zero",
        ),
        (
            "items-operand-before-form",
            "form [2n 3n] [// 2n 0n]",
            "root.flx:3:19",
            "division by zero",
        ),
    ] {
        let source = SOURCE.replace("form [2n 3n] [-0.0r 1r -2r 0.0r 3r -4r]", replace);
        let dir = TempDir::with_script(name, "root.flx", &source);
        for generic in [true, false] {
            let result = check(&dir, generic, &[]);
            assert!(!result.status.success(), "{result:?}");
            assert_eq!(result.stdout, PREFIX);
            let error = String::from_utf8(result.stderr).unwrap();
            assert!(error.contains(span) && error.contains(message), "{error}");
        }
    }

    let deferred = SOURCE
        .replace(" 3r -4r]", " 3r]")
        .replace("! print (|: (^? ! leaf))", "! print \"unforced\"");
    let dir = TempDir::with_script("nucleus-iii-unforced", "root.flx", &deferred);
    for generic in [true, false] {
        let outcome = check(&dir, generic, &[]);
        assert!(outcome.status.success(), "{outcome:?}");
        assert_eq!(outcome.stdout, b"unforced\n");
    }
}

#[test]
fn action_form_budget_boundaries_dont_replay_the_producer_effect() {
    let dir = TempDir::with_script("nucleus-iii-form-bounds", "root.flx", SOURCE);
    for generic in [true, false] {
        for cap in 1..=35 {
            let outcome = check(&dir, generic, &[("FLUX_MAX_WORK", &cap.to_string())]);
            if cap == 35 {
                assert!(outcome.status.success(), "{outcome:?}");
                assert_eq!(outcome.stdout, COMPLETE);
            } else {
                assert!(!outcome.status.success(), "{outcome:?}");
                assert!(outcome.stdout.is_empty() || outcome.stdout == PREFIX);
            }
        }
        for (limit, cap) in [("FLUX_MAX_OUTPUT_BYTES", "13"), ("FLUX_MAX_ELEMENTS", "5")] {
            let outcome = check(&dir, generic, &[(limit, cap)]);
            assert!(!outcome.status.success(), "{outcome:?}");
            assert_eq!(outcome.stdout, PREFIX);
        }
    }
}

#[test]
fn action_form_preserves_host_denial_and_cancellation_after_the_first_effect() {
    use flux_lang::{
        hir_eval::run_admitted_in_host,
        parser::parse,
        semantic::{prepare, Mode},
        CancellationToken, ExecutionBackend, FsInput, HostCapabilities, HostEnvironment,
        RuntimeOptions,
    };
    use std::io::{self, Write};

    struct Console<'a> {
        token: Option<&'a CancellationToken>,
        bytes: Vec<u8>,
    }
    impl Write for Console<'_> {
        fn write(&mut self, input: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(input);
            if self.bytes.ends_with(PREFIX) {
                if let Some(token) = self.token {
                    token.cancel();
                }
            }
            Ok(input.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let syntax = parse(SOURCE).unwrap();
    let ready = prepare(&syntax, Mode::Script).unwrap();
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
                    run_admitted_in_host(
                        ready.execution_ir(),
                        host,
                        RuntimeOptions::default(),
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
            assert_eq!(output, PREFIX);
        } else {
            assert!(
                error.message.contains("uncaught operational failure"),
                "{error:?}"
            );
            assert!(output.is_empty());
        }
    }
}

#[cfg(feature = "backend-audit")]
fn assert_no_reference(dir: &TempDir, generic: bool, expected: &[u8]) {
    let audit = dir.join("strict.jsonl");
    if audit.exists() {
        std::fs::remove_file(&audit).unwrap();
    }
    let runs = command(dir, "vm", generic, &[])
        .env("FLUX_BACKEND_AUDIT", &audit)
        .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
        .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "64")
        .args(["run-hir", "root.flx"])
        .output()
        .unwrap();
    assert!(runs.status.success(), "{runs:?}");
    assert_eq!(runs.stdout, expected);
    let row: serde_json::Value = serde_json::from_slice(&std::fs::read(audit).unwrap()).unwrap();
    for field in [
        "hir_eval_entries",
        "hir_fallback_entries",
        "hir_root_action_entries",
        "reference_eval_entries",
        "reference_reentries_refused",
        "unsupported_entries",
    ] {
        assert_eq!(row[field], 0, "{field}: {row}");
    }
    let trace = &row["reference_trace"];
    assert_eq!(trace["complete"], true, "{trace}");
    assert_eq!(trace["recorded"], 0, "{trace}");
    assert_eq!(trace["dropped"], 0, "{trace}");
    assert!(trace["entries"].as_array().unwrap().is_empty());
}

const STAGED: &str = include_str!("../../benchmarks/nucleus_ii/staged-once.flx");
const STAGED_OUTPUT: &[u8] = b"staged input\narray [3 2] [0 -0 -1 -3 2 4]\n";

#[test]
fn original_staged_operands_and_each_negation_keep_strict_vm_ownership() {
    let dir = TempDir::with_script("nucleus-iii-staged", "root.flx", STAGED);
    for generic in [true, false] {
        let hir = measured(&dir, Some("hir"), generic);
        let vm = measured(&dir, Some("vm"), generic);
        for result in [&hir, &vm] {
            assert!(result.status.success(), "{result:?}");
            assert_eq!(result.stdout, STAGED_OUTPUT);
            assert_eq!(metric(result, "work_units"), 59);
        }
        for (name, expected) in [
            ("hir_dispatches", 0),
            ("hir_fallback_dispatches", 0),
            ("hir_root_action_entries", 0),
            ("vm_root_action_forced", 1),
            ("vm_startup_initializer_publications", 1),
            ("vm_nested_action_entered", 1),
            ("vm_nested_action_returned", 1),
            ("vm_host_leaf_returned", 2),
            // Form, view, and the first checked negation always run.
            // Optimized execution cancels only the two later involutions.
            ("nucleus_array_calls", if generic { 5 } else { 3 }),
            ("vm_staged_packed_commits", usize::from(!generic)),
            ("vm_ready_packed_commits", 0),
            ("vm_ready_packed_replays", 0),
        ] {
            assert_eq!(metric(&vm, name), expected, "{name}: {vm:?}");
        }
        #[cfg(feature = "backend-audit")]
        assert_no_reference(&dir, generic, STAGED_OUTPUT);
    }
}

#[test]
fn producer_view_and_negation_keep_competing_faults_in_authored_order() {
    let bad_view = format!(
        "<< arr\n\n{}",
        STAGED.replace("|: (^? ! leaf)", "arr.axes [3n 1n] (^? ! leaf)")
    );
    let competing = bad_view.replace(" 3r -4r]", " 3r]");
    for (source, at, cause) in [
        (
            &competing,
            "root.flx:5:5",
            "array shape does not match the number of elements",
        ),
        (
            &bad_view,
            "root.flx:7:23",
            "arr.axes requires a complete one-based axis permutation",
        ),
    ] {
        let dir = TempDir::with_script("nucleus-iii-staged-fault", "root.flx", source);
        for generic in [true, false] {
            let out = check(&dir, generic, &[]);
            assert!(!out.status.success(), "{out:?}");
            assert_eq!(out.stdout, PREFIX);
            let diagnostic = String::from_utf8(out.stderr).unwrap();
            assert!(
                diagnostic.contains(at) && diagnostic.contains(cause),
                "{diagnostic}"
            );
        }
    }

    let dir = TempDir::with_script("nucleus-iii-staged-work", "root.flx", STAGED);
    for generic in [true, false] {
        for cap in 1..=59 {
            let outcome = check(&dir, generic, &[("FLUX_MAX_WORK", &cap.to_string())]);
            let expected: &[u8] = match cap {
                1..=20 => b"",
                21..=58 => PREFIX,
                59 => STAGED_OUTPUT,
                _ => unreachable!(),
            };
            assert_eq!(outcome.stdout, expected, "cap {cap}: {outcome:?}");
            assert_eq!(
                outcome.status.success(),
                cap == 59,
                "cap {cap}: {outcome:?}"
            );
            // Check the three transitions on either side of the successive
            // whole-array charges as well as exact parity with reference.
            let at = match cap {
                36..=42 => "root.flx:5:20",
                43..=49 => "root.flx:5:17",
                50..=56 => "root.flx:5:13",
                _ => continue,
            };
            assert!(
                String::from_utf8(outcome.stderr).unwrap().contains(at),
                "cap {cap}: {at}"
            );
        }
    }
}

#[test]
fn ordinary_negation_does_not_admit_an_extra_preview_action_root() {
    const PREVIEW: &str = include_str!("../../tests/fixtures/embedding/negate-preview.flx");
    let dir = TempDir::with_script("nucleus-iii-negate-preview", "root.flx", PREVIEW);
    for generic in [true, false] {
        let hir = measured(&dir, Some("hir"), generic);
        let vm = measured(&dir, Some("vm"), generic);
        let preview = measured(&dir, None, generic);
        for result in [&hir, &vm, &preview] {
            assert!(result.status.success(), "{result:?}");
            assert_eq!(result.stdout, b"7\n[2 3]\n");
            assert_eq!(metric(result, "work_units"), 35);
        }
        assert_eq!(metric(&hir, "hir_dispatches"), 21);
        assert_eq!(metric(&vm, "hir_dispatches"), 0);
        assert_eq!(metric(&vm, "vm_root_action_forced"), 1);
        assert_eq!(metric(&preview, "hir_dispatches"), 18);
        assert_eq!(metric(&preview, "hir_fallback_dispatches"), 18);
        assert_eq!(metric(&preview, "vm_root_action_forced"), 0);
        assert_eq!(metric(&preview, "hir_root_action_entries"), 1);
    }
}

const DENSE_READS: &str = include_str!("../../tests/fixtures/embedding/action-dense-read.flx");
const DENSE_READ_PREFIX: &[u8] = b"produced\n";
const DENSE_READ_OUTPUT: &[u8] = b"produced\n[3 2]\n[-0 0 1 3 -2 -4]\n";
const DENSE_PRODUCER: &str = "form [2n 3n] [-0.0r 1r -2r 0.0r 3r -4r]";

#[test]
fn late_dense_reads_preserve_shape_signed_values_and_strided_order() {
    let dir = TempDir::with_script("nucleus-iii-dense-reads", "root.flx", DENSE_READS);
    for generic in [true, false] {
        let hir = measured(&dir, Some("hir"), generic);
        let vm = measured(&dir, Some("vm"), generic);
        let preview = measured(&dir, None, generic);
        for outcome in [&hir, &vm, &preview] {
            assert!(outcome.status.success(), "{outcome:?}");
            assert_eq!(outcome.stdout, DENSE_READ_OUTPUT);
            assert_eq!(metric(outcome, "work_units"), 48);
        }
        for (key, count) in [
            ("hir_dispatches", 0),
            ("hir_fallback_dispatches", 0),
            ("hir_root_action_entries", 0),
            ("nucleus_array_calls", 4),
            ("vm_nested_action_entered", 1),
            ("vm_nested_action_returned", 1),
            ("vm_host_leaf_returned", 3),
            ("vm_startup_initializer_publications", 0),
            ("vm_ready_packed_commits", 0),
            ("vm_ready_packed_replays", 0),
        ] {
            assert_eq!(metric(&vm, key), count, "{key}: {vm:?}");
        }
        assert!(metric(&preview, "hir_dispatches") > 0);
        assert_eq!(metric(&preview, "vm_root_action_forced"), 0);
        #[cfg(feature = "backend-audit")]
        assert_no_reference(&dir, generic, DENSE_READ_OUTPUT);
    }
}

#[test]
fn late_dense_reads_preserve_rank_zero_and_empty_axes() {
    for (label, expression, stdout) in [
        (
            "rank-zero",
            "form [] [-0.0r]",
            b"produced\n[]\n[-0]\n".as_slice(),
        ),
        (
            "empty-axis",
            "empty : array[r] := form [2n 0n] []\n        empty",
            b"produced\n[0 2]\n[]\n".as_slice(),
        ),
    ] {
        let source = DENSE_READS.replace(DENSE_PRODUCER, expression);
        let dir = TempDir::with_script(label, "root.flx", &source);
        for generic in [true, false] {
            let outcome = check(&dir, generic, &[]);
            assert!(outcome.status.success(), "{outcome:?}");
            assert_eq!(outcome.stdout, stdout);
        }
    }
}

#[test]
fn late_dense_reads_preserve_producer_failure_and_logical_budget_boundaries() {
    let bad = DENSE_READS.replace(DENSE_PRODUCER, "form [2n 3n] [-0.0r 1r -2r 0.0r 3r]");
    let invalid = TempDir::with_script("nucleus-iii-dense-failure", "root.flx", &bad);
    let valid = TempDir::with_script("nucleus-iii-dense-budget", "root.flx", DENSE_READS);
    for generic in [true, false] {
        let failed = check(&invalid, generic, &[]);
        assert!(!failed.status.success(), "{failed:?}");
        assert_eq!(failed.stdout, DENSE_READ_PREFIX);
        let diagnostic = String::from_utf8(failed.stderr).unwrap();
        assert!(
            diagnostic.contains("root.flx:4:9:") && diagnostic.contains("shape does not match")
        );
        for cap in 1..48 {
            let result = check(&valid, generic, &[("FLUX_MAX_WORK", &cap.to_string())]);
            assert!(!result.status.success(), "work {cap}: {result:?}");
            assert!(DENSE_READ_OUTPUT.starts_with(&result.stdout));
        }
        let limited = check(&valid, generic, &[("FLUX_MAX_ELEMENTS", "5")]);
        assert!(!limited.status.success());
        assert_eq!(limited.stdout, DENSE_READ_PREFIX);
        let limited = check(&valid, generic, &[("FLUX_MAX_OUTPUT_BYTES", "15")]);
        assert!(!limited.status.success());
        assert_eq!(limited.stdout, b"produced\n[3 2]\n");
    }
}

#[test]
fn unchanged_structure_cli_is_strictly_owned_after_eager_matmul_and_late_dense_reads() {
    const SOURCE: &str = include_str!("../../benchmarks/qualification/transitus/structure.flx");
    const OUTPUT: &[u8] = b"[2 2]\n[19 22 43 50]\n";
    let original = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("benchmarks/qualification/transitus/structure.flx");
    let dir = TempDir::with_script("nucleus-iii-and-initium-structure", "root.flx", SOURCE);
    for generic in [true, false] {
        for backend in ["hir", "vm"] {
            // Exercise the ordinary loader on the existing benchmark file as
            // well as the independently checked CLI route used by the audit.
            let actual = command(&dir, backend, generic, &[])
                .arg(&original)
                .output()
                .unwrap();
            assert!(actual.status.success(), "{actual:?}");
            assert_eq!(actual.stdout, OUTPUT);
            assert!(actual.stderr.is_empty(), "{actual:?}");
        }
        let checked = check(&dir, generic, &[]);
        assert!(checked.status.success(), "{checked:?}");
        assert_eq!(checked.stdout, OUTPUT);
        #[cfg(feature = "backend-audit")]
        assert_no_reference(&dir, generic, OUTPUT);
    }
}

const EXACT_ROOT_READ: &str =
    include_str!("../../tests/fixtures/embedding/action-exact-root-read.flx");
const EXACT_ROOT_OUTPUT: &[u8] =
    b"[3 2]\n[3]\n?1 -0\n?1 -4\n?1 0b\n?0\n?0\n?0\n?0\n-0\n1b\n0b\n0b\n";

#[test]
fn closed_root_observations_preserve_coordinate_and_sequence_semantics() {
    let dir = TempDir::with_script("strict-action-root-read", "root.flx", EXACT_ROOT_READ);
    for generic in [true, false] {
        let hir = measured(&dir, Some("hir"), generic);
        let vm = measured(&dir, Some("vm"), generic);
        let preview = measured(&dir, None, generic);
        for result in [&hir, &vm, &preview] {
            assert!(result.status.success(), "{result:?}");
            assert_eq!(result.stdout, EXACT_ROOT_OUTPUT);
            assert_eq!(metric(result, "work_units"), metric(&hir, "work_units"));
        }
        for (name, count) in [
            ("hir_dispatches", 0),
            ("hir_fallback_dispatches", 0),
            ("hir_root_action_entries", 0),
            ("vm_startup_initializer_publications", 0),
            ("vm_root_action_forced", 1),
            ("vm_exact_root_reads", 11),
            ("vm_ready_packed_commits", 0),
            ("vm_ready_packed_replays", 0),
        ] {
            assert_eq!(metric(&vm, name), count, "{name}: {vm:?}");
        }
        assert!(metric(&preview, "hir_dispatches") > 0);
        assert_eq!(metric(&preview, "vm_root_action_forced"), 0);
        assert_eq!(metric(&preview, "vm_exact_root_reads"), 0);
        #[cfg(feature = "backend-audit")]
        assert_no_reference(&dir, generic, EXACT_ROOT_OUTPUT);
    }
}

#[test]
fn closed_root_reads_preserve_unwrap_failure_and_work_boundaries() {
    const SOURCE: &str = concat!(
        "!^ =>\n",
        "    ! print \"before\"\n",
        "    values := form [1n] [-0.0r]\n",
        "    ! print (?! .: [2n] values)\n",
        "    ! print \"after\"\n",
    );
    let failure = TempDir::with_script("root-read-absence", "root.flx", SOURCE);
    let success = TempDir::with_script(
        "root-read-work",
        "root.flx",
        &SOURCE.replace("[2n] values", "[1n] values"),
    );
    for generic in [true, false] {
        let result = check(&failure, generic, &[]);
        assert!(!result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"before\n");
        let diagnostic = String::from_utf8(result.stderr).unwrap();
        assert!(diagnostic.contains("root.flx:4:13:") && diagnostic.contains("cannot unwrap ?0"));

        let hir = measured(&success, Some("hir"), generic);
        let limit = metric(&hir, "work_units");
        assert!(hir.status.success(), "{hir:?}");
        let output = b"before\n-0\nafter\n";
        assert_eq!(hir.stdout, output);
        for cap in 1..limit {
            let result = check(&success, generic, &[("FLUX_MAX_WORK", &cap.to_string())]);
            assert!(!result.status.success(), "work {cap}: {result:?}");
            assert!(output.starts_with(&result.stdout));
        }
        assert!(
            check(&success, generic, &[("FLUX_MAX_WORK", &limit.to_string())])
                .status
                .success()
        );
    }
}

// Byte-for-byte program emitted by benchmarks/qualification/numerical.py::workloads() for
// fused-comparison. The legacy timing harness still selects Preview.
const FUSED_COMPARE: &str = include_str!("../../benchmarks/initium_ii/eager-fused-comparison.flx");

#[test]
fn unchanged_fused_comparison_runs_ordinary_strict_vm_without_reference() {
    let dir = TempDir::with_script(
        "initium-unchanged-fused-comparison",
        "root.flx",
        FUSED_COMPARE,
    );
    for generic in [true, false] {
        for backend in ["hir", "vm"] {
            let output = command(&dir, backend, generic, &[])
                .arg("root.flx")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(
                output.stdout.is_empty() && output.stderr.is_empty(),
                "{output:?}"
            );
        }
        let outcome = check(&dir, generic, &[]);
        assert!(
            outcome.status.success() && outcome.stdout.is_empty(),
            "{outcome:?}"
        );
        let hir = measured(&dir, Some("hir"), generic);
        let vm = measured(&dir, Some("vm"), generic);
        assert!(
            hir.status.success() && vm.status.success(),
            "{hir:?}\n{vm:?}"
        );
        assert!(hir.stdout.is_empty() && vm.stdout.is_empty());
        assert_eq!(metric(&vm, "work_units"), metric(&hir, "work_units"));
        for (key, count) in [
            ("hir_dispatches", 0),
            ("hir_fallback_dispatches", 0),
            ("hir_root_action_entries", 0),
            ("vm_startup_initializer_publications", 2),
            ("vm_startup_numeric_calls", 5),
            ("vm_exact_root_reads", 4),
            ("nucleus_array_calls", 1),
            ("vm_root_action_forced", 1),
            ("vm_ready_packed_commits", 0),
            ("vm_ready_packed_replays", 0),
            ("vm_staged_packed_commits", 0),
            ("vm_startup_ready_compare_attempts", usize::from(!generic)),
            ("vm_startup_ready_compare_commits", usize::from(!generic)),
            ("vm_startup_ready_compare_replays", 0),
            ("fused_output_cells", if generic { 0 } else { 8000 }),
        ] {
            assert_eq!(metric(&vm, key), count, "{key}: {vm:?}");
        }
        #[cfg(feature = "backend-audit")]
        assert_no_reference(&dir, generic, b"");
    }
}

const PACKED_EXPRESSION: &str =
    include_str!("../../benchmarks/initium_ii/eager-packed-expression.flx");
const REAL_ARITHMETIC: &str = include_str!("../../benchmarks/initium_ii/eager-real-arithmetic.flx");

#[test]
fn unchanged_packed_expression_runs_ordinary_strict_vm_without_reference() {
    let dir = TempDir::with_script(
        "initium-unchanged-packed-expression",
        "root.flx",
        PACKED_EXPRESSION,
    );
    for generic in [true, false] {
        for backend in ["hir", "vm"] {
            let output = command(&dir, backend, generic, &[])
                .arg("root.flx")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(
                output.stdout.is_empty() && output.stderr.is_empty(),
                "{output:?}"
            );
        }
        let checked = check(&dir, generic, &[]);
        assert!(
            checked.status.success() && checked.stdout.is_empty(),
            "{checked:?}"
        );
        let hir = measured(&dir, Some("hir"), generic);
        let vm = measured(&dir, Some("vm"), generic);
        assert!(
            hir.status.success() && vm.status.success(),
            "{hir:?}\n{vm:?}"
        );
        assert!(hir.stdout.is_empty() && vm.stdout.is_empty());
        assert_eq!(metric(&vm, "work_units"), metric(&hir, "work_units"));
        for (key, count) in [
            ("hir_dispatches", 0),
            ("hir_fallback_dispatches", 0),
            ("hir_root_action_entries", 0),
            ("vm_startup_initializer_publications", 2),
            ("vm_startup_numeric_calls", 5),
            ("vm_exact_root_reads", 2),
            ("nucleus_array_calls", 2),
            ("vm_ready_packed_commits", 0),
            ("vm_ready_packed_replays", 0),
            ("vm_staged_packed_commits", 0),
            ("fused_output_cells", 0),
        ] {
            assert_eq!(metric(&vm, key), count, "{key}: {vm:?}");
        }
        #[cfg(feature = "backend-audit")]
        assert_no_reference(&dir, generic, b"");
    }
}

#[test]
fn closed_startup_arithmetic_and_dense_sum_preserve_work_and_preview() {
    let fixture = TempDir::with_script("initium-real-arithmetic", "root.flx", REAL_ARITHMETIC);
    let expected = b"[3]\n[-1 2 5]\n6\n";
    for generic in [true, false] {
        let hir = measured(&fixture, Some("hir"), generic);
        let vm = measured(&fixture, Some("vm"), generic);
        let preview = measured(&fixture, None, generic);
        let work = metric(&hir, "work_units");
        for output in [&hir, &vm, &preview] {
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, expected);
            assert_eq!(metric(output, "work_units"), work);
        }
        assert_eq!(metric(&vm, "vm_startup_numeric_calls"), 5);
        assert_eq!(metric(&vm, "vm_startup_initializer_publications"), 2);
        assert_eq!(metric(&preview, "vm_startup_numeric_calls"), 0);
        assert_eq!(metric(&preview, "vm_root_action_forced"), 0);
        for cap in 1..work {
            let output = check(&fixture, generic, &[("FLUX_MAX_WORK", &cap.to_string())]);
            assert!(!output.status.success(), "work limit {cap}: {output:?}");
            assert!(expected.starts_with(&output.stdout));
        }
        assert!(
            check(&fixture, generic, &[("FLUX_MAX_WORK", &work.to_string())])
                .status
                .success()
        );
    }
}

#[test]
fn dense_sum_keeps_authored_rounding_and_rank_zero_failure() {
    const SOURCE: &str = concat!(
        "!^ =>\n",
        "    ! print \"before\"\n",
        "    values := form [4n] [1e16r 1r -1e16r 1r]\n",
        "    ! print (?! .: [] (+/ values))\n",
    );
    let good = TempDir::with_script("dense-sum-order", "root.flx", SOURCE);
    let invalid = SOURCE.replace("form [4n] [1e16r 1r -1e16r 1r]", "form [] [0r]");
    let bad = TempDir::with_script("dense-sum-rank-zero", "root.flx", &invalid);
    for generic in [true, false] {
        let outcome = check(&good, generic, &[]);
        assert!(outcome.status.success(), "{outcome:?}");
        assert_eq!(outcome.stdout, b"before\n1\n");
        let outcome = check(&bad, generic, &[]);
        assert!(!outcome.status.success(), "{outcome:?}");
        assert_eq!(outcome.stdout, b"before\n");
        let diagnostic = String::from_utf8(outcome.stderr).unwrap();
        assert!(diagnostic.contains("root.flx:4:23:") && diagnostic.contains("rank zero has none"));
        #[cfg(feature = "backend-audit")]
        assert_no_reference(&good, generic, b"before\n1\n");
    }
}

const PACKED_CONTRACTION: &str =
    include_str!("../../benchmarks/initium_ii/eager-packed-contraction.flx");

#[test]
fn unchanged_packed_contraction_owns_startup_and_uses_shared_matrix_kernel() {
    let dir = TempDir::with_script(
        "initium-unchanged-packed-contraction",
        "root.flx",
        PACKED_CONTRACTION,
    );
    for generic in [true, false] {
        for backend in ["hir", "vm"] {
            let output = command(&dir, backend, generic, &[])
                .arg("root.flx")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(
                output.stdout.is_empty() && output.stderr.is_empty(),
                "{output:?}"
            );
        }
        let checked = check(&dir, generic, &[]);
        assert!(
            checked.status.success() && checked.stdout.is_empty(),
            "{checked:?}"
        );
        let hir = measured(&dir, Some("hir"), generic);
        let vm = measured(&dir, Some("vm"), generic);
        assert!(
            hir.status.success() && vm.status.success(),
            "{hir:?}\n{vm:?}"
        );
        assert!(hir.stdout.is_empty() && vm.stdout.is_empty());
        assert_eq!(metric(&vm, "work_units"), metric(&hir, "work_units"));
        for (key, count) in [
            ("hir_dispatches", 0),
            ("hir_fallback_dispatches", 0),
            ("hir_root_action_entries", 0),
            ("vm_startup_initializer_publications", 2),
            ("vm_startup_numeric_calls", 4),
            ("vm_exact_root_reads", 3),
            ("nucleus_array_calls", 2),
            ("packed_matrix_products", usize::from(!generic)),
            ("vm_ready_packed_commits", 0),
            ("vm_ready_packed_replays", 0),
            ("vm_staged_packed_commits", 0),
        ] {
            assert_eq!(metric(&vm, key), count, "{key}: {vm:?}");
        }
        #[cfg(feature = "backend-audit")]
        assert_no_reference(&dir, generic, b"");
    }
}
