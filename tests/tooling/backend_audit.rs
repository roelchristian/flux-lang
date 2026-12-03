use crate::support::{flux, TempDir};

const SCALAR: &str = "poly(x:z):z := + (* x x) 6z\n!^ =>\n    ! print (poly 6z)\n";

#[test]
fn route_audit_does_not_select_a_backend() {
    let dir = TempDir::with_script("backend-audit-default", "script.flx", SCALAR);
    let sidecar = dir.join("audit.jsonl");
    let mut command = flux();
    command.current_dir(dir.path()).arg("script.flx");
    let ordinary = command.output().unwrap();
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(ordinary.stdout, b"42\n");
    assert!(ordinary.stderr.is_empty(), "{ordinary:?}");
    assert!(!sidecar.exists());
    let observed = command
        .env("FLUX_BACKEND_AUDIT", &sidecar)
        .output()
        .unwrap();
    assert_eq!(ordinary.status, observed.status);
    assert_eq!(ordinary.stdout, observed.stdout);
    assert_eq!(ordinary.stderr, observed.stderr);
    #[cfg(not(feature = "backend-audit"))]
    assert!(!sidecar.exists());
    #[cfg(feature = "backend-audit")]
    {
        let rows = read(&sidecar);
        assert_eq!(rows.len(), 1);
        let record = &rows[0];
        assert_eq!(record["route"], "cli");
        assert_eq!(record["backend"], "hir");
        assert_eq!(record["vm_instructions"], 0);
        assert_eq!(record["hir_fallback_entries"], 0);
    }
}

#[cfg(feature = "backend-audit")]
use std::{fs, path::Path, process::Command};

#[cfg(feature = "backend-audit")]
fn read(path: &Path) -> Vec<serde_json::Value> {
    fs::read_to_string(path)
        .unwrap_or_else(|why| panic!("read {}: {why}", path.display()))
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[cfg(feature = "backend-audit")]
fn positive_mixed(row: &serde_json::Value, route: &str) {
    assert_eq!(row["schema"], 2);
    assert_eq!(row["route"], route);
    assert_eq!(row["backend"], "mixed");
    assert!(row["image_entries"].as_u64().unwrap() > 0);
    assert!(row["vm_instructions"].as_u64().unwrap() > 0);
    assert!(row["hir_eval_entries"].as_u64().unwrap() > 0);
    assert_eq!(row["hir_eval_entries"], row["hir_fallback_entries"]);
    assert!(row["paths"].get("native_kernel").is_none());
}

#[cfg(feature = "backend-audit")]
#[test]
fn cli_routes_witness_actual_execution_and_preserve_output() {
    let dir = TempDir::with_script("backend-audit-cli", "script.flx", SCALAR);
    for (mode, expected_route) in [
        (None, "cli"),
        (Some("run-hir"), "cli"),
        (Some("profile"), "profile"),
        (Some("phases"), "phases"),
    ] {
        let sidecar = dir.join(format!("{}.jsonl", mode.unwrap_or("script")));
        let mut command = flux();
        command
            .current_dir(dir.path())
            .env("FLUX_REGISTRUM", "1")
            .env("FLUX_EXECUTION_METRICS", "1")
            .args(mode)
            .arg("script.flx");
        let plain = command.output().unwrap();
        let audited = command
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .output()
            .unwrap();
        assert!(plain.status.success(), "{plain:?}");
        assert_eq!(plain.status, audited.status);
        assert_eq!(plain.stdout, b"42\n");
        assert_eq!(plain.stdout, audited.stdout);
        let rows = read(&sidecar);
        assert_eq!(rows.len(), 1, "{mode:?}");
        positive_mixed(&rows[0], expected_route);
        assert_eq!(rows[0]["hir_root_action_entries"], 1);
        if mode == Some("phases") {
            let phases = String::from_utf8(audited.stderr).unwrap();
            for (audit_field, phase_field) in [
                ("hir_eval_entries", "hir_dispatches"),
                ("hir_fallback_entries", "hir_fallback_dispatches"),
                ("hir_root_action_entries", "hir_root_action_entries"),
                ("image_entries", "vm_image_entries"),
                ("vm_instructions", "scalar_vm_instructions"),
            ] {
                let from_phases = phases
                    .lines()
                    .filter_map(|line| line.split_once('\t'))
                    .find_map(|(key, raw)| {
                        (key == phase_field).then(|| raw.parse::<u64>().unwrap())
                    });
                assert!(from_phases.is_some(), "missing {phase_field}: {phases:?}");
                assert_eq!(rows[0][audit_field].as_u64(), from_phases);
            }
        } else {
            assert_eq!(plain.stderr, audited.stderr);
        }
    }

    let sidecar = dir.join("check.jsonl");
    let valid = flux()
        .current_dir(dir.path())
        .args(["check", "script.flx"])
        .env("FLUX_BACKEND_AUDIT", &sidecar)
        .output()
        .unwrap();
    assert!(valid.status.success(), "{valid:?}");
    assert!(!sidecar.exists());
    let rejected = dir.join("rejected.flx");
    fs::write(rejected, "!^ =>\n    ! print (+ 1z)\n").unwrap();
    let invalid = flux()
        .current_dir(dir.path())
        .arg("rejected.flx")
        .env("FLUX_BACKEND_AUDIT", &sidecar)
        .output()
        .unwrap();
    assert!(!invalid.status.success(), "{invalid:?}");
    assert!(!sidecar.exists());
}

#[cfg(feature = "backend-audit")]
#[test]
fn repl_tags_only_evaluated_inputs() {
    use crate::support::piped_output;
    let dir = TempDir::new("backend-audit-repl");
    let file = dir.join("repl.jsonl");
    let input = b"poly(x:z):z := + (* x x) 6z\n:type poly 6z\npoly 6z\n+ 1\npoly 3z\n:quit\n";
    let mut command = flux();
    command.args(["repl"]).env("FLUX_REGISTRUM", "1");
    let plain = piped_output(&mut command, input);
    let audited = piped_output(command.env("FLUX_BACKEND_AUDIT", &file), input);
    assert_eq!(plain.status, audited.status);
    assert_eq!(plain.stdout, b"z\n42 : z\n15 : z\n");
    assert_eq!(plain.stdout, audited.stdout);
    assert_eq!(plain.stderr, audited.stderr);
    let rows = read(&file);
    assert_eq!(rows.len(), 2, "{rows:?}");
    for row in rows {
        positive_mixed(&row, "repl");
        assert_eq!(row["hir_root_action_entries"], 1);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn embedding_parent() {
    let dir = TempDir::new("backend-audit-embedding");
    let file = dir.join("embedding.jsonl");
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "backend_audit::embedding_child"])
        .env("FLUX_BACKEND_AUDIT_TEST_CHILD", "1")
        .env("FLUX_BACKEND_AUDIT", &file)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let rows = read(&file);
    assert_eq!(rows.len(), 5, "{rows:?}");
    positive_mixed(&rows[0], "embedding");
    positive_mixed(&rows[1], "embedding");
    assert_eq!(rows[2]["route"], "embedding");
    assert_eq!(rows[2]["backend"], "none");
    assert_eq!(rows[2]["image_entries"], 0);
    assert_eq!(rows[2]["vm_instructions"], 0);
    assert_eq!(rows[2]["hir_eval_entries"], 0);
    assert_eq!(rows[2]["hir_root_action_entries"], 0);

    // An initializer-only public embedding is a genuine all-VM request.
    assert_eq!(rows[3]["route"], "embedding");
    assert_eq!(rows[3]["backend"], "vm");
    assert_eq!(rows[3]["image_entries"], 1);
    assert_eq!(rows[3]["vm_instructions"], 4);
    assert_eq!(rows[3]["hir_eval_entries"], 0);
    assert_eq!(rows[3]["hir_root_action_entries"], 0);
    assert_eq!(rows[3]["hir_fallback_entries"], 0);

    // The same pure image can feed a raw entry into the old action driver.
    // Its independent counter disqualifies the request even with no HIR nodes.
    assert_eq!(rows[4]["route"], "embedding");
    assert_eq!(rows[4]["backend"], "mixed");
    assert_eq!(rows[4]["image_entries"], 1);
    assert_eq!(rows[4]["vm_instructions"], 4);
    assert_eq!(rows[4]["hir_eval_entries"], 0);
    assert_eq!(rows[4]["hir_root_action_entries"], 1);
    assert_eq!(rows[4]["hir_fallback_entries"], 0);
}

#[cfg(feature = "backend-audit")]
#[test]
fn embedding_child() {
    if std::env::var_os("FLUX_BACKEND_AUDIT_TEST_CHILD").is_none() {
        return;
    }
    flux_lang::hir_eval::with_registrum(true, || {
        let ok = flux_lang::run_source(SCALAR).unwrap();
        assert_eq!(ok.stdout, "42\n");
        let fault = flux_lang::run_source("bad(x:z):z := // x 0z\n!^ =>\n    ! print (bad 1z)\n")
            .unwrap_err();
        assert!(fault.message.contains("division by zero"), "{fault:?}");

        let parsed = flux_lang::parser::parse(SCALAR).unwrap();
        let prepared =
            flux_lang::semantic::prepare(&parsed, flux_lang::semantic::Mode::Script).unwrap();
        let signal = flux_lang::CancellationToken::new();
        signal.cancel();
        let mut output = Vec::new();
        let cancelled = prepared
            .run_with_host_cancellation(
                &mut flux_lang::FsInput,
                &mut std::io::empty(),
                &[],
                &mut output,
                flux_lang::RuntimeOptions::default(),
                &signal,
            )
            .unwrap_err();
        assert_eq!(cancelled.message, "R0001: execution cancelled");
        assert!(output.is_empty());

        let source = "value := 1n\n";
        let output = flux_lang::run_source(source).unwrap();
        assert_eq!(output.status, 0);
        assert!(output.stdout.is_empty());

        let scalar = flux_lang::parser::parse(source).unwrap();
        let prepared =
            flux_lang::semantic::prepare(&scalar, flux_lang::semantic::Mode::Script).unwrap();
        let mut raw = prepared.hir().clone();
        raw.entry = Some(raw.groups.remove(0).remove(0).body);
        let checked = flux_lang::hir::ExecutionIr::admit(&raw).unwrap();
        let result = flux_lang::hir_eval::run_admitted_in_host(
            checked,
            flux_lang::HostEnvironment {
                files: &mut flux_lang::FsInput,
                stdin: &mut std::io::empty(),
                arguments: &[],
                stdout: &mut Vec::new(),
                capabilities: flux_lang::HostCapabilities::NONE,
            },
            flux_lang::RuntimeOptions::default(),
            None,
        );
        assert_eq!(
            result.unwrap_err().message,
            "R0001: expected a suspended action"
        );
    });
}

#[cfg(feature = "backend-audit")]
#[test]
fn continuatio_witnesses_only_the_executed_scalar_fragments() {
    let dir = TempDir::new("backend-audit-continuatio");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("benchmarks/continuatio");
    for (name, paths) in [
        ("match_scalar", &[("selected_match_arm_body", 3u64)][..]),
        ("boundaries", &[("selected_recovery_arm_body", 1)][..]),
        (
            "fold",
            &[
                ("strict_fold_stage_resumes", 12),
                ("strict_fold_vm_returns", 6),
            ],
        ),
    ] {
        for optimized in ["0", "1"] {
            let file = dir.join(format!("{name}-{optimized}.jsonl"));
            let result = flux()
                .arg(root.join(format!("{name}.flx")))
                .env("FLUX_OPTIMIZE", optimized)
                .env("FLUX_REGISTRUM", "1")
                .env("FLUX_BACKEND_AUDIT", &file)
                .output()
                .unwrap();
            assert!(result.status.success(), "{name}: {result:?}");
            let rows = read(&file);
            assert_eq!(rows.len(), 1);
            positive_mixed(&rows[0], "cli");
            for (path, expected) in paths {
                assert_eq!(rows[0]["paths"][path].as_u64(), Some(*expected), "{name}");
            }
            for unproved in [
                "pattern_match",
                "typed_propagation",
                "host_force",
                "native_callback",
            ] {
                assert!(rows[0]["paths"].get(unproved).is_none(), "{name}");
            }
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn packed_native_success_alone_does_not_prove_vm_dispatch() {
    let dir = TempDir::with_script(
        "backend-audit-packed",
        "matrix.flx",
        r#"<< arr
multiply(a:array[r], b:array[r]):array[r] := arr.mul a b
a := :r (form [64n 64n] (.. 1z 4096z))
gram := multiply a (|: a)
!^ =>
    ! print (dim gram)
"#,
    );
    for (registrum, route, vm_calls) in [("0", "hir", 0), ("1", "mixed", 1)] {
        let file = dir.join(format!("matrix-{registrum}.jsonl"));
        let result = flux()
            .arg(dir.join("matrix.flx"))
            .env("FLUX_OPTIMIZE", "1")
            .env("FLUX_REGISTRUM", registrum)
            .env("FLUX_BACKEND_AUDIT", &file)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"[64 64]\n");
        let rows = read(&file);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["backend"], route);
        assert_eq!(row["paths"]["dense_vm_native_dispatch"], vm_calls);
        assert_eq!(row["paths"]["packed_matrix_completed"], 1);
        assert!(row["paths"].get("fused_kernel").is_none());
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn shape_only_consumer_remains_a_witnessed_hir_fallback() {
    let dir = TempDir::with_script(
        "backend-audit-shape",
        "shape.flx",
        r#"shape(a:array[r]):[n] := dim a
values := :r (form [4n] (.. 1z 4z))
!^ =>
    ! print (shape values)
"#,
    );
    let file = dir.join("shape-only.jsonl");
    let result = flux()
        .arg(dir.join("shape.flx"))
        .env("FLUX_OPTIMIZE", "1")
        .env("FLUX_REGISTRUM", "1")
        .env("FLUX_BACKEND_AUDIT", &file)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"[4]\n");
    let rows = read(&file);
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["backend"], "hir");
    assert!(row["hir_fallback_entries"].as_u64().unwrap() > 0);
    assert_eq!(row["paths"]["dense_vm_native_dispatch"], 0);
    assert!(row["paths"].get("packed_kernel").is_none());
    assert!(row["paths"].get("fused_kernel").is_none());
}

#[cfg(feature = "backend-audit")]
#[test]
fn closed_root_cli_runs_only_the_verified_vm_and_preserves_status() {
    let dir = TempDir::with_script("closed-root-audit", "root.flx", "! =>\n    + 20n 22n\n");
    for optimize in ["0", "1"] {
        let audited = dir.join(format!("root-{optimize}.jsonl"));
        let run = |vm| {
            let mut command = flux();
            command
                .current_dir(dir.path())
                .arg("root.flx")
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_REGISTRUM", vm);
            if vm == "1" {
                command.env("FLUX_BACKEND_AUDIT", &audited);
            }
            command.output().unwrap()
        };
        let reference = run("0");
        let candidate = run("1");
        assert_eq!(reference.status.code(), Some(42));
        assert_eq!(reference.status, candidate.status);
        assert_eq!(reference.stdout, candidate.stdout);
        assert_eq!(reference.stderr, candidate.stderr);
        assert!(candidate.stdout.is_empty() && candidate.stderr.is_empty());
        let rows = read(&audited);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["backend"], "vm");
        assert_eq!(row["route"], "cli");
        assert_eq!(row["image_entries"], 1);
        assert!(row["vm_instructions"].as_u64().unwrap() > 0);
        assert_eq!(row["hir_eval_entries"], 0);
        assert_eq!(row["hir_fallback_entries"], 0);
        assert_eq!(row["hir_root_action_entries"], 0);
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["paths"]["root_action_constructed"], 1);
        assert_eq!(row["paths"]["root_action_forced"], 1);
    }
}

#[test]
fn closed_root_boundaries_are_exact_in_both_optimizers() {
    type Case<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)], u8, &'a str);
    let cases: &[Case<'_>] = &[
        (
            "depth-one",
            "! =>\n    7n\n",
            &[("FLUX_MAX_DEPTH", "1")],
            7,
            "",
        ),
        (
            "depth-nested",
            "! =>\n    + 1n 2n\n",
            &[("FLUX_MAX_DEPTH", "1")],
            1,
            ":2:7:",
        ),
        ("unit", "! =>\n    ()\n", &[("FLUX_MAX_DEPTH", "1")], 0, ""),
        ("status-max", "! =>\n    255n\n", &[], 255, ""),
        ("status-invalid", "! =>\n    256n\n", &[], 1, ":1:1:"),
        (
            "wide-status",
            "! =>\n    18446744073709551616n\n",
            &[],
            1,
            "exit status",
        ),
        (
            "lazy-arm",
            "! =>\n    ? =>\n        1b : 7n\n        _ : // 1n 0n\n",
            &[],
            7,
            "",
        ),
        (
            "fuel",
            "! =>\n    7n\n",
            &[("FLUX_MAX_WORK", "1")],
            1,
            ":2:5:",
        ),
        (
            "frame",
            "! =>\n    7n\n",
            &[("FLUX_MAX_FRAMES", "1"), ("FLUX_MAX_WORK", "1")],
            1,
            ":1:1:",
        ),
        ("division", "! =>\n    // 1n 0n\n", &[], 1, ":2:5:"),
        (
            "exact",
            "! =>\n    * (* 8n 8n) 0n\n",
            &[("FLUX_MAX_EXACT_BITS", "6")],
            1,
            ":2:7:",
        ),
        (
            "step-decline",
            "! =>\n    value := 7n\n    value\n",
            &[],
            7,
            "",
        ),
        (
            "initializer-decline",
            "value := // 1n 0n\n! =>\n    7n\n",
            &[],
            1,
            ":1:10:",
        ),
    ];
    for (name, source, limits, status, message) in cases {
        let dir = TempDir::with_script(name, "root.flx", source);
        for optimize in ["0", "1"] {
            let run = |vm| {
                flux()
                    .current_dir(dir.path())
                    .arg("root.flx")
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_REGISTRUM", vm)
                    .envs(limits.iter().copied())
                    .output()
                    .unwrap()
            };
            let reference = run("0");
            let candidate = run("1");
            assert_eq!(
                reference.status.code(),
                Some(i32::from(*status)),
                "{name}: {reference:?}"
            );
            assert_eq!(reference.status, candidate.status, "{name}");
            assert_eq!(reference.stdout, candidate.stdout, "{name}");
            assert_eq!(reference.stderr, candidate.stderr, "{name}");
            let stderr = std::str::from_utf8(&reference.stderr).unwrap();
            if message.is_empty() {
                assert!(stderr.is_empty(), "{name}: {reference:?}");
            } else {
                assert!(stderr.contains(message), "{name}: {reference:?}");
            }
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn closed_root_force_does_not_hide_frame_admission_or_replay_declined_effects() {
    let dir = TempDir::new("closed-root-stages");
    for (name, source) in [
        ("frame", "! =>\n    0n\n"),
        ("effect", "!^ =>\n    ! print \"once\"\n"),
        ("initializer", "value := // 1n 0n\n! =>\n    7n\n"),
    ] {
        let script = dir.join(format!("{name}.flx"));
        let audit = dir.join(format!("{name}.jsonl"));
        fs::write(&script, source).unwrap();
        let mut command = flux();
        command
            .arg(&script)
            .env("FLUX_REGISTRUM", "1")
            .env("FLUX_BACKEND_AUDIT", &audit);
        if name == "frame" {
            command.env("FLUX_MAX_FRAMES", "1");
        }
        let output = command.output().unwrap();
        let rows = read(&audit);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        match name {
            "frame" => {
                assert_eq!(output.status.code(), Some(1));
                assert_eq!(row["backend"], "none");
                assert_eq!(row["paths"]["root_action_constructed"], 1);
                assert_eq!(row["paths"]["root_action_forced"], 1);
                assert_eq!(row["hir_root_action_entries"], 0);
                assert_eq!(row["vm_instructions"], 0);
            }
            "effect" => {
                assert!(output.status.success());
                assert_eq!(output.stdout, b"once\n");
                assert_eq!(row["backend"], "hir");
                assert_eq!(row["paths"]["root_action_constructed"], 0);
                assert_eq!(row["paths"]["root_action_forced"], 0);
                assert_eq!(row["hir_root_action_entries"], 1);
            }
            "initializer" => {
                assert_eq!(output.status.code(), Some(1));
                assert!(output.stdout.is_empty());
                assert_eq!(row["paths"]["root_action_constructed"], 0);
                assert_eq!(row["paths"]["root_action_forced"], 0);
                assert_eq!(row["hir_root_action_entries"], 0);
            }
            _ => unreachable!(),
        }
    }
}
