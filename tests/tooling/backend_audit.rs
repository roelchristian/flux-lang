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
fn positive_vm(row: &serde_json::Value, route: &str) {
    assert_eq!(row["schema"], 2);
    assert_eq!(row["route"], route);
    assert_eq!(row["backend"], "vm");
    assert_eq!(row["image_entries"], 1);
    assert!(row["vm_instructions"].as_u64().unwrap() > 0);
    for field in [
        "hir_eval_entries",
        "hir_root_action_entries",
        "hir_fallback_entries",
        "unsupported_entries",
    ] {
        assert_eq!(row[field], 0, "{field}: {row}");
    }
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
        positive_vm(&row, "repl");
        assert_eq!(row["paths"]["root_action_forced"], 1);
        assert_eq!(row["paths"]["direct_call"], 1);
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
fn strict_audit_witnesses_completed_authored_finalizations() {
    let dir = TempDir::new("strict-finalization-audit");
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("benchmarks/qualification/transitus/finalization.flx");
    for optimize in ["0", "1"] {
        let proof = dir.join(format!("finalization-{optimize}.jsonl"));
        let result = flux()
            .args(["--backend", "vm"])
            .arg(&source)
            .env("FLUX_OPTIMIZE", optimize)
            .env("FLUX_BACKEND_AUDIT", &proof)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
        assert_eq!(
            result.stdout,
            b"suspended\nwork\ncleanup\nok 19\nwork\ncleanup\nerr primary_failed primary\nwork\ncleanup\nerr cleanup_failed 11\nwork\ncleanup\nerr both_failed primary err 11\nwork\ncleanup\nerr both_failed primary err 11\n",
        );
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(proof).unwrap()).unwrap();
        assert_eq!(row["paths"]["finalize"], 5);
        assert_eq!(row["hir_eval_entries"], 0);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn strict_audit_witnesses_a_vm_input_shape_guard_that_rejects() {
    let dir = TempDir::new("strict-shape-fault-audit");
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("benchmarks/qualification/transitus/shape-fault.flx");
    for optimize in ["0", "1"] {
        let proof = dir.join(format!("shape-{optimize}.jsonl"));
        let result = flux()
            .args(["--backend", "vm"])
            .arg(&source)
            .env("FLUX_OPTIMIZE", optimize)
            .env("FLUX_BACKEND_AUDIT", &proof)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert_eq!(result.stdout, b"entered\n");
        assert!(String::from_utf8_lossy(&result.stderr)
            .contains("array argument 1 axis 1 dimension mismatch"));
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(proof).unwrap()).unwrap();
        assert_eq!(row["paths"]["shape_guard"], 1);
        assert_eq!(row["hir_eval_entries"], 0);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn strict_audit_counts_only_executed_fold_callback_bodies() {
    let dir = TempDir::new("strict-seeded-fold-audit");
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("benchmarks/qualification/transitus/fold.flx");
    for optimize in ["0", "1"] {
        let proof = dir.join(format!("fold-{optimize}.jsonl"));
        let result = flux()
            .args(["--backend", "vm"])
            .arg(&source)
            .env("FLUX_OPTIMIZE", optimize)
            .env("FLUX_BACKEND_AUDIT", &proof)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
        assert_eq!(result.stdout, b"(123456, 77)\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(proof).unwrap()).unwrap();
        assert_eq!(row["paths"]["indirect_call"], 12);
        assert_eq!(row["paths"]["strict_fold_vm_returns"], 12);
        assert_eq!(row["hir_eval_entries"], 0);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn continuatio_witnesses_only_the_executed_scalar_fragments() {
    let dir = TempDir::new("backend-audit-continuatio");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/effects/continuatio");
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
                .arg(if name == "fold" {
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("benchmarks/qualification/transitus/fold.flx")
                } else {
                    root.join(format!("{name}.flx"))
                })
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

const ROOT_LOCALS: &str = "! =>\n    base := 20n\n    next := + base 2n\n    + base next\n";

#[cfg(feature = "backend-audit")]
#[test]
fn closed_root_locals_publish_two_vm_slots_in_source_order() {
    let dir = TempDir::with_script("root-locals-audit", "root.flx", ROOT_LOCALS);
    for optimize in ["0", "1"] {
        let audit = dir.join(format!("root-{optimize}.jsonl"));
        let run = |vm| {
            let mut command = flux();
            command
                .arg(dir.join("root.flx"))
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_REGISTRUM", vm);
            if vm == "1" {
                command.env("FLUX_BACKEND_AUDIT", &audit);
            }
            command.output().unwrap()
        };
        let reference = run("0");
        let candidate = run("1");
        assert_eq!(reference.status.code(), Some(42), "{reference:?}");
        assert_eq!(reference.status, candidate.status, "{candidate:?}");
        assert_eq!(reference.stdout, candidate.stdout);
        assert_eq!(reference.stderr, candidate.stderr);
        let rows = read(&audit);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["backend"], "vm");
        assert!(rows[0]["vm_instructions"].as_u64().unwrap() > 0);
        for counter in [
            "hir_eval_entries",
            "hir_fallback_entries",
            "hir_root_action_entries",
        ] {
            assert_eq!(rows[0][counter], 0, "{counter}");
        }
        assert_eq!(rows[0]["paths"]["root_action_constructed"], 1);
        assert_eq!(rows[0]["paths"]["root_action_forced"], 1);
        assert_eq!(rows[0]["paths"]["root_local_binds"], 2);
    }
}

#[test]
fn closed_root_locals_preserve_work_and_first_initializer_failure() {
    fn run(
        root: &std::path::Path,
        opt: &str,
        vm: &str,
        limits: &[(&str, &str)],
    ) -> std::process::Output {
        flux()
            .arg(root)
            .env("FLUX_REGISTRUM", vm)
            .env("FLUX_OPTIMIZE", opt)
            .envs(limits.iter().copied())
            .output()
            .unwrap()
    }
    let before = "! =>\n    a := // 1n 0n\n    b := * (* 8n 8n) 0n\n    + a b\n";
    let after = "! =>\n    a := 1n\n    b := * (* 8n 8n) 0n\n    c := // 1n 0n\n    + a b\n";
    let dir = TempDir::new("closed-root-local-parity");
    let root = dir.join("root.flx");
    for optimize in ["0", "1"] {
        let compare = |limits: &[(&str, &str)]| {
            let reference = run(&root, optimize, "0", limits);
            let candidate = run(&root, optimize, "1", limits);
            assert_eq!(reference.status, candidate.status, "{candidate:?}");
            assert_eq!(reference.stdout, candidate.stdout, "{candidate:?}");
            assert_eq!(reference.stderr, candidate.stderr, "{candidate:?}");
            reference
        };
        std::fs::write(&root, ROOT_LOCALS).unwrap();
        for max in 1..=11 {
            let budget = max.to_string();
            let result = compare(&[("FLUX_MAX_WORK", &budget)]);
            if max < 10 {
                assert_eq!(result.status.code(), Some(1), "{result:?}");
                assert!(
                    String::from_utf8_lossy(&result.stderr).contains("execution limit exhausted")
                );
            } else {
                assert_eq!(result.status.code(), Some(42), "{result:?}");
            }
        }
        compare(&[("FLUX_MAX_FRAMES", "1"), ("FLUX_MAX_WORK", "1")]);
        compare(&[("FLUX_MAX_DEPTH", "1")]);
        for (source, diagnostic, span) in [
            (before, "division by zero", ":2:10:"),
            (after, "exact numeric resource bit limit", ":3:12:"),
        ] {
            std::fs::write(&root, source).unwrap();
            let failure = compare(&[("FLUX_MAX_EXACT_BITS", "6")]);
            let stderr = String::from_utf8_lossy(&failure.stderr);
            assert!(
                stderr.contains(span) && stderr.contains(diagnostic),
                "{stderr}"
            );
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn closed_root_locals_do_not_lease_unreached_suffix_registers() {
    let dir = TempDir::new("closed-root-local-scratch-prefix");
    let path = dir.join("root.flx");
    let mut large = "0n".to_owned();
    for _ in 0..14 {
        large = format!("+ 1n ({large})");
    }
    let program = |later| format!("! =>\n    a := // 1n 0n\n    b := {later}\n    + a b\n");
    let small_program = program("0n");
    let big_program = program(&large);
    for optimized in ["0", "1"] {
        let mut saw_first_fault = false;
        for maximum in [
            128, 192, 256, 384, 512, 768, 1_024, 1_536, 2_048, 4_096, 8_192, 16_384,
        ] {
            let budget = maximum.to_string();
            let run = |source: &str, vm, trace: Option<&Path>| {
                fs::write(&path, source).unwrap();
                let mut command = flux();
                command
                    .arg(&path)
                    .env("FLUX_OPTIMIZE", optimized)
                    .env("FLUX_REGISTRUM", vm)
                    .env("FLUX_MAX_MEMORY", &budget);
                if let Some(trace) = trace {
                    command.env("FLUX_BACKEND_AUDIT", trace);
                }
                command.output().unwrap()
            };
            let sidecar = dir.join(format!("root-{optimized}-{maximum}.jsonl"));
            let reference = run(&small_program, "0", None);
            let short = run(&small_program, "1", None);
            let long = run(&big_program, "1", Some(&sidecar));
            assert_eq!(
                (short.status, &short.stdout, &short.stderr),
                (reference.status, &reference.stdout, &reference.stderr),
                "optimize={optimized}, memory={maximum}"
            );
            assert_eq!(
                short.status, long.status,
                "optimize={optimized}, memory={maximum}"
            );
            assert_eq!(
                short.stdout, long.stdout,
                "optimize={optimized}, memory={maximum}"
            );
            assert_eq!(
                short.stderr, long.stderr,
                "optimize={optimized}, memory={maximum}"
            );
            assert_eq!(long.status.code(), Some(1));
            if String::from_utf8_lossy(&long.stderr).contains("division by zero") {
                let rows = read(&sidecar);
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0]["backend"], "vm");
                assert_eq!(rows[0]["paths"]["root_local_binds"], 0);
                assert_eq!(rows[0]["hir_root_action_entries"], 0);
                saw_first_fault = true;
            }
        }
        assert!(
            saw_first_fault,
            "the root never reached the first initializer"
        );
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn roots_claim_admitted_authored_depth_and_decline_over_the_image_bound() {
    // Distinguish the old inline bound, the widened image bound, and the
    // frontend's native-stack limit. Both sources parse in the normal CLI.
    for (depth, admitted) in [(16, true), (49, false)] {
        let mut tail = "0n".to_owned();
        for _ in 0..depth {
            tail = format!("+ 1n ({tail})");
        }
        let source = format!("! =>\n    value := {tail}\n    value\n");
        let dir = TempDir::with_script("root-action-image-depth", "root.flx", &source);
        for optimize in ["0", "1"] {
            let trace = dir.join(format!("depth-{depth}-{optimize}.jsonl"));
            let run = |vm| {
                let mut command = flux();
                command
                    .arg(dir.join("root.flx"))
                    .env("FLUX_REGISTRUM", vm)
                    .env("FLUX_OPTIMIZE", optimize);
                if vm == "1" {
                    command.env("FLUX_BACKEND_AUDIT", &trace);
                }
                command.output().unwrap()
            };
            let reference = run("0");
            let result = run("1");
            assert_eq!(result.status.code(), Some(depth), "{result:?}");
            assert_eq!(
                (result.status, result.stdout, result.stderr),
                (reference.status, reference.stdout, reference.stderr)
            );
            let rows = read(&trace);
            assert_eq!(rows.len(), 1);
            let row = &rows[0];
            if admitted {
                positive_vm(row, "cli");
                assert_eq!(row["paths"]["root_action_forced"], 1);
            } else {
                assert_eq!(row["backend"], "hir");
                assert_eq!(row["image_entries"], 0);
                assert_eq!(row["hir_root_action_entries"], 1);
                assert_eq!(row["unsupported_entries"], 1);
            }
            assert_eq!(row["paths"]["root_local_binds"], 0);
        }
    }
}

const ROOT_BRANCH: &str = include_str!("../../benchmarks/qualification/transitus/root-branch.flx");
const ROOT_BRANCH_FALSE: &str = "! =>\n    base := 42n\n    ? (= base 41n) (// 1n 0n) base\n";

const ROOT_BRANCH_NESTED: &str =
    "! =>\n    base := 42n\n    ? (= base 42n) (? 0b (// 1n 0n) base) 0n\n";

#[cfg(feature = "backend-audit")]
#[test]
fn closed_root_local_tail_runs_only_the_selected_arm_inside_vm() {
    let dir = TempDir::new("root-branch-audit");
    let root = dir.join("root.flx");
    for (case, source) in [ROOT_BRANCH, ROOT_BRANCH_FALSE].into_iter().enumerate() {
        fs::write(&root, source).unwrap();
        for optimize in ["0", "1"] {
            let trace = dir.join(format!("route-{case}-{optimize}.jsonl"));
            let output = flux()
                .arg(&root)
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_REGISTRUM", "1")
                .env("FLUX_BACKEND_AUDIT", &trace)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(42), "{output:?}");
            assert!(output.stdout.is_empty() && output.stderr.is_empty());
            let rows = read(&trace);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["backend"], "vm");
            assert_eq!(rows[0]["image_entries"], 1);
            assert!(rows[0]["vm_instructions"].as_u64().unwrap() > 0);
            for field in [
                "hir_eval_entries",
                "hir_fallback_entries",
                "hir_root_action_entries",
                "unsupported_entries",
            ] {
                assert_eq!(rows[0][field], 0, "{field}");
            }
            for path in [
                "root_action_constructed",
                "root_action_forced",
                "root_local_binds",
            ] {
                assert_eq!(rows[0]["paths"][path], 1, "{path}");
            }
        }
    }
    // This nested control is outside the old inline cohort. The wider
    // image must directly take only the selected branch, without fallback.
    fs::write(&root, ROOT_BRANCH_NESTED).unwrap();
    let trace = dir.join("nested.jsonl");
    let output = flux()
        .arg(&root)
        .env("FLUX_REGISTRUM", "1")
        .env("FLUX_BACKEND_AUDIT", &trace)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(42), "{output:?}");
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    let rows = read(&trace);
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    positive_vm(row, "cli");
    assert_eq!(row["paths"]["root_action_constructed"], 1);
    assert_eq!(row["paths"]["root_action_forced"], 1);
    assert_eq!(row["paths"]["root_local_binds"], 0);
}

#[test]
fn closed_root_local_tail_preserves_chosen_failure_and_budget_order() {
    let dir = TempDir::new("root-branch-parity");
    let root = dir.join("root.flx");
    let mut dead = "// 1n 0n".to_owned();
    for _ in 0..12 {
        dead = format!("+ 1n ({dead})");
    }
    let large_skipped_true = format!("! =>\n    base := 42n\n    ? (= base 41n) ({dead}) base\n");
    let div = "! =>\n    base := 42n\n    ? (= base 42n) (// 1n 0n) (* (* 8n 8n) 0n)\n";
    let exact = "! =>\n    base := 42n\n    ? (= base 41n) (// 1n 0n) (* (* 8n 8n) 0n)\n";
    for optimize in ["0", "1"] {
        let compare = |source: &str, limit: &str, amount: usize| {
            std::fs::write(&root, source).unwrap();
            let run = |vm| {
                flux()
                    .arg(&root)
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_REGISTRUM", vm)
                    .env(limit, amount.to_string())
                    .output()
                    .unwrap()
            };
            let reference = run("0");
            let candidate = run("1");
            assert_eq!(
                (reference.status, &reference.stdout, &reference.stderr),
                (candidate.status, &candidate.stdout, &candidate.stderr),
                "{source}\noptimize={optimize}, {limit}={amount}"
            );
            reference
        };
        for source in [
            ROOT_BRANCH,
            ROOT_BRANCH_FALSE,
            &large_skipped_true,
            ROOT_BRANCH_NESTED,
        ] {
            for amount in 1..=12 {
                compare(source, "FLUX_MAX_WORK", amount);
            }
            for amount in 1..=5 {
                compare(source, "FLUX_MAX_DEPTH", amount);
            }
            for amount in [1, 2, 3] {
                compare(source, "FLUX_MAX_FRAMES", amount);
            }
            assert_eq!(
                compare(source, "FLUX_MAX_EXACT_BITS", 6).status.code(),
                Some(42)
            );
        }
        for amount in [1, 127, 128, 129, 255, 256, 512, 1024] {
            let simple = compare(ROOT_BRANCH_FALSE, "FLUX_MAX_MEMORY", amount);
            let skipped = compare(&large_skipped_true, "FLUX_MAX_MEMORY", amount);
            assert_eq!(
                (simple.status, simple.stdout, simple.stderr),
                (skipped.status, skipped.stdout, skipped.stderr),
                "unchosen true-arm scratch must not affect memory at {amount} bytes"
            );
        }
        for (source, message, at) in [
            (div, "division by zero", ":3:20:"),
            (exact, "exact numeric resource bit limit", ":3:34:"),
        ] {
            let output = compare(source, "FLUX_MAX_EXACT_BITS", 6);
            assert_eq!(output.status.code(), Some(1));
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(message) && stderr.contains(at), "{stderr}");
        }
    }
}

const ORDINARY_SUSPENSION: &str =
    include_str!("../../benchmarks/qualification/transitus/ordinary-suspension.flx");
const UNUSED_SUSPENSION: &str = "! =>\n    step := ! =>\n        // 1n 0n\n    42n\n";
const FAILING_SUSPENSION: &str = "! =>\n    step := ! =>\n        // 1n 0n\n    ! step\n";

#[cfg(feature = "backend-audit")]
#[test]
fn ordinary_suspension_is_inert_then_returns_through_fresh_vm_forces() {
    let dir = TempDir::new("ordinary-suspension-audit");
    let path = dir.join("root.flx");
    for (case, (source, status, frames, entries, returns)) in [
        (ORDINARY_SUSPENSION, 42, "3", 2, 2),
        (UNUSED_SUSPENSION, 42, "2", 0, 0),
        (FAILING_SUSPENSION, 1, "2", 0, 0),
        (FAILING_SUSPENSION, 1, "3", 1, 0),
    ]
    .into_iter()
    .enumerate()
    {
        fs::write(&path, source).unwrap();
        for opt in ["0", "1"] {
            let trace = dir.join(format!("force-{case}-{opt}.jsonl"));
            let output = flux()
                .arg(&path)
                .env("FLUX_REGISTRUM", "1")
                .env("FLUX_OPTIMIZE", opt)
                .env("FLUX_MAX_FRAMES", frames)
                .env("FLUX_BACKEND_AUDIT", &trace)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(status), "{source}\n{output:?}");
            assert!(output.stdout.is_empty());
            let rows = read(&trace);
            assert_eq!(rows.len(), 1);
            let row = &rows[0];
            assert_eq!(row["backend"], "vm");
            assert_eq!(row["image_entries"], 1);
            for field in [
                "hir_eval_entries",
                "hir_fallback_entries",
                "hir_root_action_entries",
                "unsupported_entries",
            ] {
                assert_eq!(row[field], 0, "{field}");
            }
            assert_eq!(row["paths"]["nested_action_constructed"], 1);
            assert_eq!(row["paths"]["nested_action_entered"], entries);
            assert_eq!(row["paths"]["nested_action_returned"], returns);
        }
    }

    for (case, (source, status, stdout, forces)) in [
        (
            "! =>\n    base := 20n\n    step := ! =>\n        + base 1n\n    ! step\n",
            21,
            &b""[..],
            Some(1),
        ),
        (
            "! =>\n    step := ! =>\n        shown := ! print 7n\n        21n\n    ! step\n",
            21,
            &b"7\n"[..],
            None,
        ),
        (
            "! =>\n    one := ! =>\n        21n\n    two := ! =>\n        21n\n    + (! one) (! two)\n",
            42,
            &b""[..],
            Some(2),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        fs::write(&path, source).unwrap();
        let trace = dir.join(format!("extended-{case}.jsonl"));
        let output = flux()
            .arg(&path)
            .env("FLUX_REGISTRUM", "1")
            .env("FLUX_BACKEND_AUDIT", &trace)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(status), "{source}\n{output:?}");
        assert_eq!(output.stdout, stdout);
        assert!(output.stderr.is_empty());
        let rows = read(&trace);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        if let Some(forces) = forces {
            positive_vm(row, "cli");
            assert_eq!(row["paths"]["nested_action_constructed"], forces);
            assert_eq!(row["paths"]["nested_action_entered"], forces);
            assert_eq!(row["paths"]["nested_action_returned"], forces);
        } else {
            assert_eq!(row["backend"], "hir");
            assert_eq!(row["hir_root_action_entries"], 1);
            assert_eq!(row["image_entries"], 0);
            assert_eq!(row["unsupported_entries"], 1);
            assert_eq!(row["paths"]["nested_action_constructed"], 0);
            assert_eq!(row["paths"]["nested_action_returned"], 0);
        }
    }
}

#[test]
fn ordinary_suspension_preserves_work_frame_and_authored_failure_order() {
    let dir = TempDir::new("ordinary-suspension-parity");
    let path = dir.join("root.flx");
    for optimize in ["0", "1"] {
        let compare = |source: &str, key: &str, limit: usize| {
            std::fs::write(&path, source).unwrap();
            let run = |vm| {
                flux()
                    .arg(&path)
                    .env("FLUX_REGISTRUM", vm)
                    .env("FLUX_OPTIMIZE", optimize)
                    .env(key, limit.to_string())
                    .output()
                    .unwrap()
            };
            let old = run("0");
            let new = run("1");
            assert_eq!(
                (old.status, &old.stdout, &old.stderr),
                (new.status, &new.stdout, &new.stderr),
                "{source}\n{optimize} {key}={limit}"
            );
            old
        };
        for work in 1..=21 {
            let output = compare(ORDINARY_SUSPENSION, "FLUX_MAX_WORK", work);
            assert_eq!(output.status.code(), Some(if work < 20 { 1 } else { 42 }));
        }
        for depth in 1..=5 {
            compare(ORDINARY_SUSPENSION, "FLUX_MAX_DEPTH", depth);
        }
        for memory in [1, 127, 128, 255, 256, 384, 512, 1024] {
            compare(ORDINARY_SUSPENSION, "FLUX_MAX_MEMORY", memory);
            compare(UNUSED_SUSPENSION, "FLUX_MAX_MEMORY", memory);
        }
        assert_eq!(
            compare(UNUSED_SUSPENSION, "FLUX_MAX_FRAMES", 2)
                .status
                .code(),
            Some(42)
        );
        for (frames, text, span) in [
            (2, "frame limit", ":2:13:"),
            (3, "division by zero", ":3:9:"),
        ] {
            let error = compare(FAILING_SUSPENSION, "FLUX_MAX_FRAMES", frames);
            assert_eq!(error.status.code(), Some(1));
            let stderr = String::from_utf8_lossy(&error.stderr);
            assert!(stderr.contains(text) && stderr.contains(span), "{stderr}");
        }
    }
}

const ROOT_RECOVERY_TYPED: &str =
    include_str!("../../benchmarks/qualification/transitus/root-recovery.flx");
const ROOT_RECOVERY_SUCCESS: &str =
    "! =>\n    wrapped:n^n := ^1 42n\n    ^= wrapped =>\n        _ : // 1n 0n\n";
const ROOT_RECOVERY_FATAL: &str =
    "! =>\n    wrapped:n^n := ^0 (// 1n 0n)\n    ^= wrapped =>\n        _ : 42n\n";

#[cfg(feature = "backend-audit")]
#[test]
fn closed_root_recovery_selects_only_typed_failures_in_the_vm() {
    let dir = TempDir::new("root-recovery-vm");
    let file = dir.join("recovery.flx");
    for (case, source, status, entered) in [
        ("typed", ROOT_RECOVERY_TYPED, 42, 1),
        ("success", ROOT_RECOVERY_SUCCESS, 42, 0),
        ("fatal", ROOT_RECOVERY_FATAL, 1, 0),
    ] {
        fs::write(&file, source).unwrap();
        for optimize in ["0", "1"] {
            for mode in [None, Some("run-hir")] {
                let trace = dir.join(format!("{case}-{optimize}-{mode:?}.jsonl"));
                let output = flux()
                    .args(mode)
                    .arg(&file)
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_REGISTRUM", "1")
                    .env("FLUX_BACKEND_AUDIT", &trace)
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(status), "{output:?}");
                assert!(output.stdout.is_empty());
                if status == 1 {
                    assert!(String::from_utf8_lossy(&output.stderr)
                        .contains(":2:23: R0001: division by zero"));
                } else {
                    assert!(output.stderr.is_empty());
                }
                let rows = read(&trace);
                assert_eq!(rows.len(), 1);
                let row = &rows[0];
                assert_eq!(row["backend"], "vm");
                assert_eq!(row["hir_eval_entries"], 0);
                assert_eq!(row["hir_root_action_entries"], 0);
                assert_eq!(row["paths"]["selected_recovery_arm_body"], entered);
            }
        }
    }
}

#[test]
fn closed_root_recovery_preserves_resource_and_fatal_failure_order() {
    let dir = TempDir::new("root-recovery-parity");
    let file = dir.join("recovery.flx");
    for (source, expected) in [
        (ROOT_RECOVERY_TYPED, 42),
        (ROOT_RECOVERY_SUCCESS, 42),
        (ROOT_RECOVERY_FATAL, 1),
    ] {
        std::fs::write(&file, source).unwrap();
        for optimize in ["0", "1"] {
            let compare = |limit: &str, amount: usize| {
                let run = |vm| {
                    flux()
                        .arg(&file)
                        .env("FLUX_OPTIMIZE", optimize)
                        .env("FLUX_REGISTRUM", vm)
                        .env(limit, amount.to_string())
                        .output()
                        .unwrap()
                };
                let (a, b) = (run("0"), run("1"));
                assert_eq!(
                    (a.status, &a.stdout, &a.stderr),
                    (b.status, &b.stdout, &b.stderr),
                    "{limit} {amount}: {source}",
                );
                a
            };
            let normal = compare("FLUX_MAX_WORK", 100);
            assert_eq!(normal.status.code(), Some(expected), "{normal:?}");
            if expected == 1 {
                assert!(String::from_utf8_lossy(&normal.stderr)
                    .contains(":2:23: R0001: division by zero"));
            }
            for (limit, max) in [
                ("FLUX_MAX_WORK", 12),
                ("FLUX_MAX_DEPTH", 5),
                ("FLUX_MAX_FRAMES", 4),
                ("FLUX_MAX_EXACT_BITS", 7),
            ] {
                for amount in 1..=max {
                    compare(limit, amount);
                }
            }
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn suspensions_resume_before_typed_wrapping_and_never_recover_fatal_force() {
    let dir = TempDir::new("suspension-recovery");
    let file = dir.join("recovery.flx");
    for (case, operand, status, returns) in [("typed", "5n", 42, 1), ("fatal", "// 1n 0n", 1, 0)] {
        let source = format!(
            "! =>\n    held := ! =>\n        {operand}\n    wrapped:n^n := ^0 (! held)\n    ^= wrapped =>\n        _ : + 40n 2n\n"
        );
        fs::write(&file, source).unwrap();
        for optimize in ["0", "1"] {
            let trace = dir.join(format!("{case}-{optimize}.jsonl"));
            let output = flux()
                .arg(&file)
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_REGISTRUM", "1")
                .env("FLUX_BACKEND_AUDIT", &trace)
                .output()
                .unwrap();
            let reference = flux()
                .arg(&file)
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_REGISTRUM", "0")
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(status), "{output:?}");
            assert_eq!(
                (reference.status, &reference.stdout, &reference.stderr),
                (output.status, &output.stdout, &output.stderr),
            );
            if returns == 0 {
                assert!(String::from_utf8_lossy(&output.stderr)
                    .contains(":3:9: R0001: division by zero"));
            }
            let rows = read(&trace);
            assert_eq!(rows.len(), 1);
            let row = &rows[0];
            assert_eq!(row["backend"], "vm");
            assert_eq!(row["hir_eval_entries"], 0);
            assert_eq!(row["paths"]["nested_action_constructed"], 1);
            assert_eq!(row["paths"]["nested_action_entered"], 1);
            assert_eq!(row["paths"]["nested_action_returned"], returns);
            assert_eq!(row["paths"]["selected_recovery_arm_body"], returns);
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn reditus_witnesses_vm_calls_while_the_block_lease_is_pending() {
    let source = include_str!("../../benchmarks/qualification/transitus/reditus.flx");
    let fatal = source
        .replace("inc(x:n):n := + x 1n", "inc(x:n):n := // x (- x 4n)")
        .replace("early := plus3 2n", "early := 3n");
    let dir = TempDir::new("reditus-call-force-audit");
    let file = dir.join("mixed.flx");
    for (failed, source, status, returns, calls) in
        [(false, source, 25, 2, 3), (true, fatal.as_str(), 1, 0, 1)]
    {
        fs::write(&file, source).unwrap();
        for optimize in ["0", "1"] {
            let sidecar = dir.join(format!("reditus-{failed}-{optimize}.jsonl"));
            let run = |vm| {
                let mut command = flux();
                command
                    .arg(&file)
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_REGISTRUM", vm);
                if vm == "1" {
                    command.env("FLUX_BACKEND_AUDIT", &sidecar);
                }
                command.output().unwrap()
            };
            let reference = run("0");
            let vm = run("1");
            assert_eq!(vm.status.code(), Some(status), "{vm:?}");
            assert_eq!(vm.status, reference.status);
            assert_eq!(vm.stdout, reference.stdout);
            assert_eq!(vm.stderr, reference.stderr);
            assert_eq!(vm.stderr.is_empty(), !failed);
            let rows = read(&sidecar);
            assert_eq!(rows.len(), 1);
            let row = &rows[0];
            assert_eq!(row["schema"], 2);
            assert_eq!(row["backend"], "vm");
            assert_eq!(row["image_entries"], 1);
            for key in [
                "hir_eval_entries",
                "hir_root_action_entries",
                "hir_fallback_entries",
                "unsupported_entries",
            ] {
                assert_eq!(row[key], 0, "{key}: {row}");
            }
            assert_eq!(
                row["paths"]["nested_action_entered"],
                if failed { 1 } else { 2 }
            );
            assert_eq!(row["paths"]["nested_action_returned"], returns);
            assert_eq!(row["paths"]["direct_call"], calls);
            assert_eq!(row["paths"]["indirect_call"], calls);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn audit_preserves_logical_charges_on_eager_and_root_faults() {
    let dir = TempDir::new("fault-charge-audit");
    dir.write("wire.txt", "abc");
    dir.write("eager.flx", "broken := // 1z 0z\n! =>\n    ()\n");
    dir.write(
        "root.flx",
        "<< io\n!^ =>\n    value := ^? ! io.read \"wire.txt\"\n    ! print value\n    ! print (// 1z 0z)\n",
    );

    for (source, expected_stdout, input_bytes) in [
        ("eager.flx", b"".as_slice(), 0),
        ("root.flx", b"abc\n".as_slice(), 3),
    ] {
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{source}-{optimize}-{backend}.jsonl"));
                let invoke = || {
                    let mut cmd = flux();
                    cmd.current_dir(dir.path())
                        .args(["--backend", backend, "profile", source])
                        .env("FLUX_OPTIMIZE", optimize);
                    cmd
                };
                let ordinary = invoke().output().unwrap();
                let audited = invoke()
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                assert_eq!(audited.status.code(), Some(1));
                assert_eq!(audited.status, ordinary.status);
                assert_eq!(audited.stdout, expected_stdout);
                assert_eq!(audited.stdout, ordinary.stdout);
                assert_eq!(audited.stderr, ordinary.stderr);
                assert!(String::from_utf8_lossy(&audited.stderr).contains("division by zero"));
                let rows = read(&proof);
                let [row] = rows.as_slice() else {
                    panic!("expected one audit observation: {rows:?}");
                };
                assert_eq!(row["backend"], backend);
                let charges = &row["logical_charges"];
                assert!(charges["work_units"].as_u64().unwrap() > 0);
                assert_eq!(charges["input_bytes"], input_bytes);
                assert_eq!(charges["output_bytes"], expected_stdout.len());
                (audited.stderr, charges.clone())
            };
            assert_eq!(run("hir", "observe"), run("vm", "strict"));
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn strict_record_update_does_not_publish_after_a_callback_fault_or_force_an_absent_row() {
    for (source, status, stdout, owned, entered, published) in [
        (
            "<< rec\nfault(x:z):z := // x 0z\n!^ =>\n    ! print \"before\"\n    ! print (rec.over (rec.path &.value) &fault .{value := 7z})\n",
            1,
            b"before\n".as_slice(),
            1,
            1,
            0,
        ),
        (
            "<< rec\nfault(x:z):z := // x 0z\nmissing:?.{value:z} := ?0\n!^ =>\n    ! print (rec.over_some (rec.path &.value) &fault missing)\n",
            0,
            b"?0\n".as_slice(),
            1,
            0,
            1,
        ),
        (
            "<< rec\nmissing:?.{value:z} := ?0\nfactory(divisor:z):z -> z :=\n    checked := // 1z divisor\n    \\x -> + checked x\n!^ =>\n    ! print \"before\"\n    ! print (rec.over_some (rec.path &.value) (factory 0z) missing)\n",
            1,
            b"before\n".as_slice(),
            0,
            0,
            0,
        ),
    ] {
        let dir = TempDir::with_script("record-update-audit", "main.flx", source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                let rows = read(&proof);
                assert_eq!(rows.len(), 1);
                assert_eq!(result.status.code(), Some(status));
                assert_eq!(result.stdout, stdout);
                (result, rows.into_iter().next().unwrap())
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir.stderr, vm.stderr);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["backend"], "vm");
            assert_eq!(v["reference_eval_entries"], 0);
            assert_eq!(v["paths"]["record_update_owned"], owned);
            assert_eq!(v["paths"]["record_update_callback_entered"], entered);
            assert_eq!(v["paths"]["record_update_callback_returned"], 0);
            assert_eq!(v["paths"]["record_update_published"], published);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn strict_table_select_publishes_the_empty_schema_and_suppresses_partial_output_on_fault() {
    let source = r#"
<< df
divide(row:.{x:z}):.{result:z} := .{result := // 8z (.x row)}
empty:#.{x:z} := #[]
!^ =>
    ! print (df.schema (df.select &divide empty))
    ! print (df.select &divide #[.{x := 2z} .{x := 0z} .{x := 1z}])
"#;
    let dir = TempDir::with_script("table-select-audit", "main.flx", source);
    for optimize in ["0", "1"] {
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            let rows = read(&proof);
            assert_eq!(rows.len(), 1);
            assert_eq!(result.status.code(), Some(1));
            assert_eq!(result.stdout, b"[(result, z)]\n");
            (result, rows.into_iter().next().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir.stderr, vm.stderr);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["backend"], "vm");
        assert_eq!(v["reference_eval_entries"], 0);
        assert_eq!(v["paths"]["table_select_owned"], 2);
        assert_eq!(v["paths"]["table_select_callback_entered"], 2);
        assert_eq!(v["paths"]["table_select_callback_returned"], 1);
        assert_eq!(v["paths"]["table_select_published"], 1);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn indexed_sequences_faults_preserve_diagnostics_and_discard_grade() {
    for (expression, entered, returned) in [
        ("arr.windows 0n [1z]", 0, 0),
        ("arr.permute [1n 1n] [1z 2z]", 0, 0),
        ("arr.grade &key [2z 0z 1z]", 2, 1),
    ] {
        let source = format!("<< arr\nkey(x:z):z := // 8z x\n!^ =>\n    ! print ({expression})\n");
        let dir = TempDir::with_script("indexed-sequence-audit", "main.flx", &source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                let rows = read(&proof);
                assert_eq!(rows.len(), 1);
                assert_eq!(result.status.code(), Some(1));
                assert!(result.stdout.is_empty());
                (result, rows.into_iter().next().unwrap())
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir.stderr, vm.stderr);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["reference_eval_entries"], 0);
            assert_eq!(v["paths"]["grade_callback_entered"], entered);
            assert_eq!(v["paths"]["grade_callback_returned"], returned);
            assert_eq!(v["paths"]["grade_published"], 0);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn dense_derived_contraction_maps_before_folding_and_stops_on_fault() {
    for (right, entered, returned) in [
        ("form [2n 1n] [2z 3z]", 0, 0),
        ("form [3n 1n] [2z 3z 0z]", 3, 2),
        ("form [3n 1n] [2z 3z 1z]", 4, 3),
    ] {
        let source = format!(
            "bad_fold(a:z,b:z):z := // a 0z\npair(a:z,b:z):z := // a b\nleft := form [1n 3n] [8z 9z 8z]\nright := {right}\n!^ =>\n    ! print (bad_fold/pair[2 1] left right)\n"
        );
        let dir = TempDir::with_script("derived-contraction-audit", "main.flx", &source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                let rows = read(&proof);
                assert_eq!(rows.len(), 1);
                assert_eq!(result.status.code(), Some(1));
                assert!(result.stdout.is_empty());
                (result, rows.into_iter().next().unwrap())
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir.stderr, vm.stderr);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["reference_eval_entries"], 0);
            assert_eq!(v["paths"]["derived_contraction_callback_entered"], entered);
            assert_eq!(
                v["paths"]["derived_contraction_callback_returned"],
                returned
            );
            assert_eq!(v["paths"]["derived_contraction_published"], 0);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn dense_single_axis_checks_axis_and_discards_failed_scan() {
    for (axis, entered, returned) in [("3n", 0, 0), ("1n", 3, 2)] {
        let source = format!(
            "<< arr\ndivide(acc:z,item:z):z := // acc item\na := form [2n 2n] [2z 0z 5z 1z]\n!^ =>\n    ! print (arr.scana {axis} &divide 20z a)\n"
        );
        let dir = TempDir::with_script("dense-single-axis-audit", "main.flx", &source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                let rows = read(&proof);
                assert_eq!(rows.len(), 1);
                assert_eq!(result.status.code(), Some(1));
                assert!(result.stdout.is_empty());
                (result, rows.into_iter().next().unwrap())
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir.stderr, vm.stderr);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["reference_eval_entries"], 0);
            assert_eq!(v["paths"]["axis_reduction_callback_entered"], entered);
            assert_eq!(v["paths"]["axis_reduction_callback_returned"], returned);
            assert_eq!(v["paths"]["axis_reduction_published"], 0);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn dense_geometry_preserves_shape_faults_without_reference_dispatch() {
    for expression in [
        "arr.reshape [3n] [1z]",
        "arr.diag (form [3n] [1z 2z 3z])",
        "arr.stack [1n] (arr.rankmap 1n &keep (form [1n 2n] [1z 2z]))",
    ] {
        let source = format!(
            "<< arr\nkeep(cell:array[z]):array[z] := cell\n!^ =>\n    ! print ({expression})\n"
        );
        let dir = TempDir::with_script("dense-geometry-audit", "main.flx", &source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                let rows = read(&proof);
                assert_eq!(rows.len(), 1);
                assert_eq!(result.status.code(), Some(1));
                assert!(result.stdout.is_empty());
                (result, rows.into_iter().next().unwrap())
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir.stderr, vm.stderr);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["reference_eval_entries"], 0);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn dense_axis_reductions_preserve_first_fault_and_discard_partial_lanes() {
    for (axes, entered, returned) in [("[1n 1n]", 0, 0), ("[2n]", 2, 1)] {
        let source = format!(
            "<< arr\ndivide(acc:z,item:z):z := // acc item\nempty:[z] := []\n!^ =>\n    ! print (arr.folds [2n] &divide 20z (form [2n 0n] empty))\n    ! print (arr.folds {axes} &divide 20z (form [2n 2n] [2z 0z 5z 1z]))\n"
        );
        let dir = TempDir::with_script("axis-reduction-audit", "main.flx", &source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                let rows = read(&proof);
                assert_eq!(rows.len(), 1);
                assert_eq!(result.status.code(), Some(1));
                assert_eq!(result.stdout, b"array [2] [20 20]\n");
                (result, rows.into_iter().next().unwrap())
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir.stderr, vm.stderr);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["reference_eval_entries"], 0);
            assert_eq!(v["paths"]["axis_reduction_callback_entered"], entered);
            assert_eq!(v["paths"]["axis_reduction_callback_returned"], returned);
            assert_eq!(v["paths"]["axis_reduction_published"], 1);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn dense_native_kernels_match_geometry_faults_without_reference_dispatch() {
    for expression in [
        "arr.window [1n] [0n] a",
        "arr.scatter 1n [1n 2n] a a",
        "arr.contract [1n] [1n] a (#* [2n] [4z 5z])",
    ] {
        let source =
            format!("<< arr\na := #* [3n] [1z 2z 3z]\n!^ =>\n    ! print ({expression})\n");
        let dir = TempDir::with_script("dense-native-audit", "main.flx", &source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                let rows = read(&proof);
                assert_eq!(rows.len(), 1);
                assert_eq!(result.status.code(), Some(1));
                assert!(result.stdout.is_empty());
                (result, rows.into_iter().next().unwrap())
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir.stderr, vm.stderr);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["reference_eval_entries"], 0);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn aligned_multi_input_validates_carriers_and_drops_failed_rows() {
    for (expression, entered, returned) in [
        ("@:2 divide [1z 2z] [0z]", 0, 0),
        ("+/divide [1z 2z] [0z]", 0, 0),
        ("@:2 divide (#* [2n] [1z 2z]) (#* [3n] [0z 1z 2z])", 0, 0),
        ("@:2 divide [8z 9z 10z] [2z 0z 1z]", 2, 1),
    ] {
        let source = format!("divide(x:z,y:z):z := // x y\n!^ =>\n    ! print ({expression})\n");
        let dir = TempDir::with_script("aligned-input-audit", "main.flx", &source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                let rows = read(&proof);
                assert_eq!(rows.len(), 1);
                assert_eq!(result.status.code(), Some(1));
                assert!(result.stdout.is_empty());
                (result, rows.into_iter().next().unwrap())
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir.stderr, vm.stderr);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["reference_eval_entries"], 0);
            assert_eq!(v["paths"]["multi_input_callback_entered"], entered);
            assert_eq!(v["paths"]["multi_input_callback_returned"], returned);
            assert_eq!(v["paths"]["multi_input_published"], 0);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn dense_multi_input_checks_frames_before_callbacks_and_discards_incomplete_output() {
    for (expression, entered, returned) in [
        (
            "arr.rank2 [1n 1n] &fail (#* [2n 1n] [1z 2z]) (#* [3n 1n] [3z 4z 5z])",
            0,
            0,
        ),
        (
            "@*:3 divide (#* [2n] [1z 2z]) (#* [1n] [3z]) (#* [3n] [2z 0z 1z])",
            6,
            5,
        ),
    ] {
        let source = format!(
            "<< arr\nfail(a:array[z],b:array[z]):n := // (# a) 0n\ndivide(a:z,b:z,c:z):z := // (+ a b) c\n!^ =>\n    ! print (arr.rank2 [1n 1n] &fail (#* [0n 1n] []) (#* [1n] [9z]))\n    ! print ({expression})\n"
        );
        let dir = TempDir::with_script("multi-input-audit", "main.flx", &source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                let rows = read(&proof);
                assert_eq!(rows.len(), 1);
                assert_eq!(result.status.code(), Some(1));
                assert_eq!(result.stdout, b"array [0] []\n");
                (result, rows.into_iter().next().unwrap())
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir.stderr, vm.stderr);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["reference_eval_entries"], 0);
            assert_eq!(v["paths"]["multi_input_callback_entered"], entered);
            assert_eq!(v["paths"]["multi_input_callback_returned"], returned);
            assert_eq!(v["paths"]["multi_input_published"], 1);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn dense_cell_maps_fail_before_publication_and_skip_callbacks_for_invalid_axes() {
    for (axes, callback_entries) in [("[1n]", 3), ("[2n]", 2)] {
        let source = format!(
            "<< arr\nsize(cell:array[z]):n := # cell\nfail(cell:array[z]):n := // (# cell) 0n\n!^ =>\n    ! print (arr.rankmap 1n &size (#* [2n 0n] []))\n    ! print (arr.@[] {axes} [1n] &fail (#* [2n] [4z 5z]))\n"
        );
        let dir = TempDir::with_script("cell-map-audit", "main.flx", &source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                let rows = read(&proof);
                assert_eq!(rows.len(), 1);
                assert_eq!(result.status.code(), Some(1));
                assert_eq!(result.stdout, b"array [2] [0 0]\n");
                (result, rows.into_iter().next().unwrap())
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir.stderr, vm.stderr);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["reference_eval_entries"], 0);
            assert_eq!(v["paths"]["cell_map_callback_entered"], callback_entries);
            assert_eq!(v["paths"]["cell_map_callback_returned"], 2);
            assert_eq!(v["paths"]["cell_map_published"], 1);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn dense_pairwise_keeps_first_callback_fault_and_suppresses_partial_output() {
    let source = r#"
<< arr
divide(x:z,y:z):z := // x y
!^ =>
    ! print (arr.zip &divide (#* [0n] []) (#* [1n] [0z]))
    ! print (arr.outer &divide (#* [2n] [8z 9z]) (#* [3n] [2z 0z 1z]))
"#;
    let dir = TempDir::with_script("pairwise-audit", "main.flx", source);
    for optimize in ["0", "1"] {
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            let rows = read(&proof);
            assert_eq!(rows.len(), 1);
            assert_eq!(result.status.code(), Some(1));
            assert_eq!(result.stdout, b"array [0] []\n");
            (result, rows.into_iter().next().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir.stderr, vm.stderr);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["reference_eval_entries"], 0);
        assert_eq!(v["paths"]["pairwise_callback_entered"], 2);
        assert_eq!(v["paths"]["pairwise_callback_returned"], 1);
        assert_eq!(v["paths"]["pairwise_published"], 1);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn strict_table_reshape_retains_empty_schema_and_stops_on_callback_fault() {
    let source = r#"
<< df
divide(row:.{x:z}):[(s,z)] := [("result", // 8z (.x row))]
values(row:.{x:z}):[z] := [.x row]
empty:#.{x:z} := #[]
expanded := df.explode &values empty
!^ =>
    ! print expanded
    ! print (df.unpivot &divide #[.{x := 2z} .{x := 0z} .{x := 1z}])
"#;
    let dir = TempDir::with_script("table-reshape-audit", "main.flx", source);
    for optimize in ["0", "1"] {
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            let rows = read(&proof);
            assert_eq!(rows.len(), 1);
            assert_eq!(result.status.code(), Some(1));
            assert_eq!(result.stdout, b"#[]\n");
            (result, rows.into_iter().next().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir.stderr, vm.stderr);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["backend"], "vm");
        assert_eq!(v["reference_eval_entries"], 0);
        assert_eq!(v["paths"]["table_reshape_owned"], 2);
        assert_eq!(v["paths"]["table_reshape_callback_entered"], 2);
        assert_eq!(v["paths"]["table_reshape_callback_returned"], 1);
        assert_eq!(v["paths"]["table_reshape_published"], 1);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn strict_table_dropna_keeps_empty_schema_and_never_publishes_after_callback_fault() {
    let source = r#"
<< df
divide(row:.{x:z}):?z := ?1 (// 8z (.x row))
empty:#.{x:z} := #[]
!^ =>
    ! print (df.schema (df.dropna &divide empty))
    ! print (df.dropna &divide #[.{x := 2z} .{x := 0z} .{x := 1z}])
"#;
    let dir = TempDir::with_script("table-dropna-audit", "main.flx", source);
    for optimize in ["0", "1"] {
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            let rows = read(&proof);
            assert_eq!(rows.len(), 1);
            assert_eq!(result.status.code(), Some(1));
            assert_eq!(result.stdout, b"[(x, z)]\n");
            (result, rows.into_iter().next().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir.stderr, vm.stderr);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["backend"], "vm");
        assert_eq!(v["reference_eval_entries"], 0);
        assert_eq!(v["paths"]["dropna_owned"], 2);
        assert_eq!(v["paths"]["dropna_callback_entered"], 2);
        assert_eq!(v["paths"]["dropna_callback_returned"], 1);
        assert_eq!(v["paths"]["dropna_published"], 1);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn symbolic_table_reader_application_keeps_the_authored_stage_before_a_late_argument_fault() {
    for (source, partial_calls) in [
        (
            include_str!("../fixtures/consummatio/symbolic-table-reader-tuple-argument-fault.flx"),
            0,
        ),
        (
            include_str!("../fixtures/consummatio/symbolic-table-reader-prefix-argument-fault.flx"),
            1,
        ),
    ] {
        let dir = TempDir::with_script(
            "symbolic-table-reader-application-audit",
            "main.flx",
            source,
        );
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                assert_eq!(result.status.code(), Some(1));
                assert_eq!(result.stdout, b"before\nleft\nright\n");
                assert!(String::from_utf8_lossy(&result.stderr).contains("division by zero"));
                let mut rows = read(&proof);
                assert_eq!(rows.len(), 1);
                (result.stderr, rows.pop().unwrap())
            };
            let (hir, reference) = run("hir", "observe");
            let (vm, verified) = run("vm", "strict");
            assert_eq!(hir, vm);
            assert_eq!(reference["logical_charges"], verified["logical_charges"]);
            assert_eq!(verified["paths"]["partial_call"], partial_calls);
            positive_vm(&verified, "cli");
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn strict_optional_sequence_leaves_preserve_authored_operand_fault_order() {
    let source = r#"
<< df
replacement(d:z):z := // 8z d
items(d:z):[?z] := [?1 (// 7z d)]
!^ =>
    ! print (df.fill (replacement 0z) (items 0z))
"#;
    let dir = TempDir::with_script("optional-sequence-audit", "main.flx", source);
    for optimize in ["0", "1"] {
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            let rows = read(&proof);
            assert_eq!(rows.len(), 1);
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            (result, rows.into_iter().next().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir.stderr, vm.stderr);
        let diagnostic = String::from_utf8_lossy(&vm.stderr);
        assert!(diagnostic.contains("main.flx:3:"), "{diagnostic}");
        assert!(diagnostic.contains("division by zero"), "{diagnostic}");
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["backend"], "vm");
        assert_eq!(v["reference_eval_entries"], 0);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn strict_distinct_by_audits_only_live_key_requests() {
    let source = r#"
<< df
empty:#.{id:z,label:s} := #[]
!^ =>
    ! print (df.schema (=.[.id] empty))
    ! print (=.[.id .label] [.{id := 1z, label := "a"} .{id := 1z, label := "a"} .{id := 2z, label := "b"}])
"#;
    let dir = TempDir::with_script("distinct-by-audit", "main.flx", source);
    for optimize in ["0", "1"] {
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            let rows = read(&proof);
            assert_eq!(rows.len(), 1);
            assert_eq!(result.status.code(), Some(0), "{:?}", result);
            (result, rows.into_iter().next().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir.stdout, vm.stdout);
        assert_eq!(hir.stderr, vm.stderr);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["backend"], "vm");
        assert_eq!(v["reference_eval_entries"], 0);
        assert_eq!(v["paths"]["distinct_by_owned"], 2);
        assert_eq!(v["paths"]["distinct_by_callback_entered"], 3);
        assert_eq!(v["paths"]["distinct_by_callback_returned"], 3);
        assert_eq!(v["paths"]["distinct_by_published"], 2);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn strict_collection_transport_preserves_kernel_faults() {
    for (source, diagnostic) in [
        (
            "<< df\nrows:#.{id:z} := #[.{id := 1z}]\n!^ =>\n    ! print (df.extend .{flag := [1b 0b]} rows)\n",
            "extension column length does not match table height",
        ),
        (
            "<< df\nleft:#.{id:z,label:s} := #[.{id := 1z, label := \"a\"}]\nright:#.{label:s,id:z} := #[.{label := \"b\", id := 2z}]\n!^ =>\n    ! print (df.concat left right)\n",
            "concatenation requires matching collection kinds and table schemas",
        ),
        (
            "!^ =>\n    ! print (|: [[1z 2z] [3z]])\n",
            "transpose requires a rectangular sequence",
        ),
        (
            "<< df\nkey(row:(z,s,z)):z := .1 row\nlabel(row:(z,s,z)):s := .2 row\nvalue(row:(z,s,z)):z := .3 row\n!^ =>\n    ! print (df.pivot &key &label &value #[(1z, \"a\", 2z) (1z, \"a\", 3z)])\n",
            "df.pivot encountered a duplicate row/column key",
        ),
        (
            "<< df\nkey(row:(z,s,z)):z := .1 row\nlabel(row:(z,s,z)):s := .2 row\nvalue(row:(z,s,z)):z := // 8z (.3 row)\n!^ =>\n    ! print (df.pivot &key &label &value #[(1z, \"a\", 2z) (1z, \"a\", 0z)])\n",
            "division by zero",
        ),
    ] {
        let dir = TempDir::with_script("collection-transport-audit", "main.flx", source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, mode: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let result = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                    .output()
                    .unwrap();
                let rows = read(&proof);
                assert_eq!(rows.len(), 1);
                assert_eq!(result.status.code(), Some(1));
                assert!(result.stdout.is_empty());
                assert!(String::from_utf8_lossy(&result.stderr).contains(diagnostic), "{result:?}");
                (result, rows.into_iter().next().unwrap())
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir.stderr, vm.stderr);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["backend"], "vm");
            assert_eq!(v["reference_eval_entries"], 0);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn sequence_products_preserve_length_and_cardinality_faults() {
    for (expression, message) in [
        (
            "*.3 [1z] [2z] [3z 4z]",
            "counted zip requires equal lengths",
        ),
        (
            "*:3 (.. 1z 100z) (.. 1z 100z) (.. 1z 100z)",
            "counted sequence product exceeds element limit",
        ),
    ] {
        let source = format!("!^ =>\n    ! print ({expression})\n");
        let dir = TempDir::with_script("sequence-product-audit", "main.flx", &source);
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            assert!(String::from_utf8_lossy(&result.stderr).contains(message));
            let mut rows = read(&proof);
            assert_eq!(rows.len(), 1);
            (result.stderr, rows.pop().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir, vm);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["reference_eval_entries"], 0);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn partial_contexts_skip_unselected_failure_and_stop_on_selected_fault() {
    for (operand, status, entered, published) in [("(?1 7z)", 0, 0, 1), ("none", 1, 1, 0)] {
        let source = format!(
            "<< opt\nnone : ?z := ?0\nfallback(u:()):?z := ?1 (// 1z 0z)\n!^ =>\n    ! print (opt.or_else &fallback {operand})\n"
        );
        let dir = TempDir::with_script("partial-context-audit", "main.flx", &source);
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(status));
            let mut rows = read(&proof);
            assert_eq!(rows.len(), 1);
            (result, rows.pop().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir.stderr, vm.stderr);
        assert_eq!(hir.stdout, vm.stdout);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["reference_eval_entries"], 0);
        assert_eq!(v["paths"]["partial_context_callback_entered"], entered);
        assert_eq!(v["paths"]["partial_context_callback_returned"], 0);
        assert_eq!(v["paths"]["partial_context_published"], published);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn partial_applicative_runs_the_first_stage_before_opening_the_right_context() {
    for (left, status, entered, published) in [("none", 0, 0, 1), ("(?1 7z)", 1, 1, 0)] {
        let source = format!(
            "<< opt\nnone : ?z := ?0\nmake(x:z):z -> z := \\y -> + x y\nfirst(x:z):z -> z := make (// x 0z)\n!^ =>\n    ! print (opt.lift2 &first {left} none)\n"
        );
        let dir = TempDir::with_script("partial-applicative-audit", "main.flx", &source);
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(status));
            let mut rows = read(&proof);
            assert_eq!(rows.len(), 1);
            (result, rows.pop().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir.stderr, vm.stderr);
        assert_eq!(hir.stdout, vm.stdout);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["reference_eval_entries"], 0);
        assert_eq!(v["paths"]["partial_context_callback_entered"], entered);
        assert_eq!(v["paths"]["partial_context_callback_returned"], 0);
        assert_eq!(v["paths"]["partial_context_published"], published);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn sequence_applicative_finishes_left_stages_before_right_callbacks() {
    for (left, right, entered, returned) in [
        ("[2z 0z]", "[0z]", 2, 1),
        ("[2z 0z]", "empty", 2, 1),
        ("[2z 1z]", "[0z]", 3, 2),
    ] {
        let source = format!(
            "<< seq\nempty : [z] := []\nmake(x:z):z -> z := \\y -> // x y\nfirst(x:z):z -> z := make (// 10z x)\n!^ =>\n    ! print (seq.lift2 &first {left} {right})\n"
        );
        let dir = TempDir::with_script("sequence-applicative-audit", "main.flx", &source);
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            let mut rows = read(&proof);
            assert_eq!(rows.len(), 1);
            (result.stderr, rows.pop().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir, vm);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["reference_eval_entries"], 0);
        assert_eq!(v["paths"]["sequence_applicative_callback_entered"], entered);
        assert_eq!(
            v["paths"]["sequence_applicative_callback_returned"],
            returned
        );
        assert_eq!(v["paths"]["sequence_applicative_published"], 0);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn stored_applicatives_preserve_left_stage_faults_with_empty_right_inputs() {
    for (module, args, family, entered, returned) in [
        ("opt", "(?1 0z), none", "partial_context", 1, 0),
        ("seq", "[2z 0z], empty", "sequence_applicative", 2, 1),
    ] {
        let source = format!(
            "<< {module}\nnone : ?z := ?0\nempty : [z] := []\nmake(x:z):z -> z := \\y -> + x y\nfirst(x:z):z -> z := make (// 10z x)\n!^ =>\n    ! print \"before\"\n    ! print (@@ &{module}.lift2 (&first, {args}))\n"
        );
        let dir = TempDir::with_script("stored-applicative-fault", "main.flx", &source);
        for optimize in ["0", "1"] {
            let run = |backend: &str, audit: &str| {
                let proof = dir.join(format!("{backend}-{optimize}.jsonl"));
                let output = flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "main.flx"])
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_BACKEND_AUDIT", &proof)
                    .env("FLUX_BACKEND_AUDIT_REFERENCE", audit)
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(1), "{output:?}");
                assert_eq!(output.stdout, b"before\n");
                assert!(String::from_utf8_lossy(&output.stderr).contains("division by zero"));
                let [row] = read(&proof).try_into().unwrap();
                (output.stderr, row)
            };
            let (hir, h) = run("hir", "observe");
            let (vm, v) = run("vm", "strict");
            assert_eq!(hir, vm);
            assert_eq!(h["logical_charges"], v["logical_charges"]);
            assert_eq!(v["reference_eval_entries"], 0);
            assert_eq!(v["paths"][format!("{family}_callback_entered")], entered);
            assert_eq!(v["paths"][format!("{family}_callback_returned")], returned);
            assert_eq!(v["paths"][format!("{family}_published")], 0);
        }
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn sequence_traversal_stops_at_the_first_failed_or_empty_choice() {
    for (module, body, expected) in [
        ("opt", "? (= x 9z) ?0 (?1 (// 32z x))", "?0\n"),
        (
            "res",
            "? (= x 9z) (^0 \"stop\") (^1 (// 32z x))",
            "err stop\n",
        ),
        ("seq", "? (= x 9z) empty [(// 32z x)]", "[]\n"),
    ] {
        let result_type = match module {
            "opt" => "?z",
            "res" => "z^s",
            _ => "[z]",
        };
        let source = format!(
            "<< {module}\nempty : [z] := []\nchoose(x:z):{result_type} := {body}\n!^ =>\n    ! print ({module}.traverse &choose [2z 9z 0z])\n"
        );
        let dir = TempDir::with_script("sequence-traversal-audit", "main.flx", &source);
        let proof = dir.join("vm.jsonl");
        let result = flux()
            .current_dir(dir.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &proof)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(result.stdout, expected.as_bytes());
        let rows = read(&proof);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["paths"]["traversal_callback_entered"], 2);
        assert_eq!(row["paths"]["traversal_callback_returned"], 2);
        assert_eq!(row["paths"]["traversal_published"], 1);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn scalar_math_preserves_fatal_domain_faults() {
    for (expression, expected) in [
        ("math.ln 0r", "positive"),
        ("math.modpow 7n 9n 0n", "modulus"),
    ] {
        let source = format!("<< math\n!^ =>\n    ! print ({expression})\n");
        let dir = TempDir::with_script("scalar-math-audit", "main.flx", &source);
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
            let mut rows = read(&proof);
            assert_eq!(rows.len(), 1);
            (result.stderr, rows.pop().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir, vm);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["reference_eval_entries"], 0);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn lifted_math_preserves_sequence_length_and_element_faults() {
    for (expression, expected) in [
        ("math.hypot [3r] [4r 0r]", "sequence lengths differ"),
        ("math.ln [1r 0r]", "positive"),
    ] {
        let source = format!("<< math\n!^ =>\n    ! print ({expression})\n");
        let dir = TempDir::with_script("lifted-math-audit", "main.flx", &source);
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
            let mut rows = read(&proof);
            assert_eq!(rows.len(), 1);
            (result.stderr, rows.pop().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir, vm);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["reference_eval_entries"], 0);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn statistics_preserve_rank_and_negative_weight_diagnostics() {
    for (expression, expected) in [
        ("stat.mean (form [1n 2n] [1z 2z])", "rank-one dense array"),
        ("stat.wmean [1z -1z] [4z 6z]", "weights must be nonnegative"),
    ] {
        let source = format!("<< stat\n!^ =>\n    ! print ({expression})\n");
        let dir = TempDir::with_script("statistics-audit", "main.flx", &source);
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
            let mut rows = read(&proof);
            assert_eq!(rows.len(), 1);
            (result.stderr, rows.pop().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir, vm);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["reference_eval_entries"], 0);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn probability_preserves_bulk_admission_failures() {
    for (expression, expected) in [
        ("rng.samples seed bell [8n 8n]", "collection limit"),
        ("dist.cdf bell [0.499r 0.5r]", "iteration limit"),
    ] {
        let source = format!(
            "<< dist\n<< rng\n!^ =>\n    ! print (^ =>\n        bell := ^? dist.beta 10000r 10001r\n        seed := ^? rng.seed 0n\n        {expression}\n    )\n"
        );
        let dir = TempDir::with_script("probability-audit", "main.flx", &source);
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .env("FLUX_MAX_ELEMENTS", "16")
                .env("FLUX_MAX_NUMERIC_ITERATIONS", "4")
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
            let mut rows = read(&proof);
            assert_eq!(rows.len(), 1);
            (result.stderr, rows.pop().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir, vm);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["reference_eval_entries"], 0);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn dictionary_comprehension_preserves_key_and_value_failure_order() {
    for (items, expected) in [
        ("1z 0z", "duplicate dictionary key"),
        ("0z 1z", "division by zero"),
    ] {
        let source =
            format!("!^ =>\n    ! print \"before\"\n    ! print #{{0z : / 1z . ; [{items}]}}\n");
        let dir = TempDir::with_script("dictionary-comprehension-audit", "main.flx", &source);
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert_eq!(result.stdout, b"before\n");
            assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
            let mut rows = read(&proof);
            assert_eq!(rows.len(), 1);
            (result.stderr, rows.pop().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir, vm);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["reference_eval_entries"], 0);
    }
}

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
#[test]
fn action_lift2_does_not_force_right_after_a_left_callback_fault() {
    let source = r#"<< act

fail_first(x:z):z -> z :=
    doomed := // x 0z
    \y -> + doomed y
left:!z := ! =>
    notice := ! print "left"
    9z
right:!z := ! =>
    notice := ! print "right"
    4z
plan := act.lift2 &fail_first left right

!^ =>
    ! print "constructed"
    ! print (! plan)
"#;
    let reference = source.replace(
        "plan := act.lift2 &fail_first left right",
        "lift:(z->z->z) -> !z -> !z -> !z := &act.lift2\nplan := @@ lift (&fail_first, left, right)",
    );
    for source in [source, &reference] {
        let dir = TempDir::with_script("action-lift2-audit", "main.flx", source);
        let run = |backend: &str, mode: &str| {
            let proof = dir.join(format!("{backend}.jsonl"));
            let result = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &proof)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", mode)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert_eq!(result.stdout, b"constructed\nleft\n");
            assert!(String::from_utf8_lossy(&result.stderr).contains("division by zero"));
            let mut rows = read(&proof);
            assert_eq!(rows.len(), 1);
            (result.stderr, rows.pop().unwrap())
        };
        let (hir, h) = run("hir", "observe");
        let (vm, v) = run("vm", "strict");
        assert_eq!(hir, vm);
        assert_eq!(h["logical_charges"], v["logical_charges"]);
        assert_eq!(v["reference_eval_entries"], 0);
    }
}
