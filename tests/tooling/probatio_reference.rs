//! Verify the actual audit sidecar and fail-closed reference entry, not
//! merely the output or the presence of a compiled island.
use crate::support::{flux, piped_output, TempDir};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

const MODE: &str = "FLUX_BACKEND_AUDIT_REFERENCE";
const SIDECAR: &str = "FLUX_BACKEND_AUDIT";
const TRACE: &str = "FLUX_BACKEND_AUDIT_TRACE_LIMIT";
const REFUSAL: &str = "strict backend audit refused reference evaluator re-entry";
const PURE: &str = "! =>\n    0n\n";
const REPL_UNOWNED_EAGER: &[u8] = concat!(
    include_str!("../fixtures/consummatio/unowned-table-distinct-initializer.flx"),
    "collection\n:quit\n",
)
.as_bytes();
const STREAM: &str = r#"<< stream
drain(xs: stream[z]): [z] := stream.collect xs
addone(x:z):z := + x 1z
src := stream.map &addone (stream.from [1z 2z])
!^ =>
    ! print "before"
    ! print (drain src)
    ! print "after"
"#;

fn rows(path: &Path) -> Vec<Value> {
    let contents = fs::read_to_string(path).unwrap();
    assert!(contents.ends_with('\n'));
    contents
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn row(path: &Path) -> Value {
    let [record]: [Value; 1] = rows(path).try_into().unwrap();
    record
}

fn witnessed(row: &Value, route: &str, mode: &str) {
    assert_eq!(row["schema"], 2);
    assert_eq!(row["route"], route);
    assert_eq!(row["reference_audit"], mode);
    assert!(row["reference_eval_entries"].as_u64().is_some());
    assert!(row["reference_reentries_refused"].as_u64().is_some());
}

#[test]
fn cli_strict_reference_audit_preserves_legacy_rows_and_closed_vm_execution() {
    let dir = TempDir::with_script("probatio-strict-cli", "root.flx", PURE);
    let legacy = dir.join("legacy.jsonl");
    let strict = dir.join("strict.jsonl");
    let mut command = flux();
    let command = command
        .current_dir(dir.path())
        .arg("root.flx")
        .env("FLUX_REGISTRUM", "1")
        .env_remove(MODE)
        .env_remove(TRACE);
    let original = command.env(SIDECAR, &legacy).output().unwrap();
    let audited = command
        .env(SIDECAR, &strict)
        .env(MODE, "strict")
        .output()
        .unwrap();
    assert!(original.status.success(), "{original:?}");
    assert_eq!(original.status, audited.status);
    assert_eq!(original.stdout, audited.stdout);
    assert_eq!(original.stderr, audited.stderr);
    let baseline = row(&legacy);
    let strict = row(&strict);
    witnessed(&strict, "cli", "strict");
    assert_eq!(strict["backend"], "vm");
    assert_eq!(strict["reference_eval_entries"], 0);
    assert_eq!(strict["reference_reentries_refused"], 0);
    assert!(strict["vm_instructions"].as_u64().unwrap() > 0);
    assert!(baseline.get("reference_eval_entries").is_none());
    assert!(baseline.get("reference_reentries_refused").is_none());
    assert!(baseline.get("reference_audit").is_none());
    assert!(strict.get("reference_trace").is_none());
    for (key, value) in baseline.as_object().unwrap() {
        if key == "paths" {
            for (path, metric) in value.as_object().unwrap() {
                assert_eq!(strict[key][path], *metric);
            }
            assert!(value.get("ready_packed_committed").is_none());
            assert_eq!(strict[key]["ready_packed_committed"], 0);
        } else {
            assert_eq!(strict[key], *value);
        }
    }

    // Strict auditing does not enroll code or choose a backend.
    let outside = dir.join("reference.jsonl");
    let outside_result = command
        .env("FLUX_REGISTRUM", "0")
        .env(SIDECAR, &outside)
        .output()
        .unwrap();
    let outside = row(&outside);
    assert!(outside_result.status.success());
    witnessed(&outside, "cli", "strict");
    assert_eq!(outside["backend"], "hir");
    assert_eq!(outside["vm_instructions"], 0);
    assert!(outside["reference_eval_entries"].as_u64().unwrap() > 0);
    assert_eq!(outside["reference_reentries_refused"], 0);
}

#[test]
fn cli_integral_value_root_matches_checked_status_and_work_failures() {
    let dir = TempDir::with_script(
        "probatio-value-root",
        "root.flx",
        "base := + 20n 21n\n! =>\n    + base 1n\n",
    );
    for route in [None, Some("run-hir")] {
        let mut command = flux();
        command.current_dir(dir.path()).args(route).arg("root.flx");
        for limit in (1..=8).chain([100]) {
            let sidecar = dir.join(format!("{}-{limit}.jsonl", route.unwrap_or("run")));
            let reference = command
                .env("FLUX_MAX_WORK", limit.to_string())
                .env("FLUX_REGISTRUM", "0")
                .env_remove(MODE)
                .env_remove(SIDECAR)
                .output()
                .unwrap();
            let vm = command
                .env("FLUX_REGISTRUM", "1")
                .env(MODE, "strict")
                .env(SIDECAR, &sidecar)
                .output()
                .unwrap();
            assert_eq!(vm.status, reference.status, "{route:?}, limit {limit}");
            assert_eq!(vm.stdout, reference.stdout, "{route:?}, limit {limit}");
            assert_eq!(vm.stderr, reference.stderr, "{route:?}, limit {limit}");
            let record = row(&sidecar);
            witnessed(&record, "cli", "strict");
            assert_eq!(record["reference_eval_entries"], 0);
            assert_eq!(record["reference_reentries_refused"], 0);
            if limit == 100 {
                assert_eq!(vm.status.code(), Some(42));
                assert_eq!(record["backend"], "vm");
                assert_eq!(record["startup"]["initializers_published"], 1);
                assert_eq!(record["paths"]["root_action_forced"], 1);
            }
        }
    }
}

#[test]
fn cli_strict_refuses_recursive_bridge_without_replaying_effects() {
    let dir = TempDir::with_script("probatio-strict-reentry", "stream.flx", STREAM);
    let observe = dir.join("observe.jsonl");
    let strict = dir.join("strict.jsonl");
    let mut command = flux();
    let command = command
        .current_dir(dir.path())
        .arg("stream.flx")
        .env("FLUX_REGISTRUM", "1");
    let no_sidecar = command.env(MODE, "strict").output().unwrap();
    let observation = command
        .env(SIDECAR, &observe)
        .env(MODE, "observe")
        .output()
        .unwrap();
    let rejected = command
        .env(SIDECAR, &strict)
        .env(MODE, "strict")
        .output()
        .unwrap();
    assert!(observation.status.success(), "{observation:?}");
    assert_eq!(observation.stdout, b"before\n[2 3]\nafter\n");
    assert_eq!(no_sidecar.status, observation.status);
    assert_eq!(no_sidecar.stdout, observation.stdout);
    assert_eq!(no_sidecar.stderr, observation.stderr);
    assert!(!rejected.status.success(), "{rejected:?}");
    assert_eq!(rejected.stdout, b"before\n");
    assert!(String::from_utf8_lossy(&rejected.stderr).contains(REFUSAL));
    let observed = row(&observe);
    let denied = row(&strict);
    for (record, mode) in [(&observed, "observe"), (&denied, "strict")] {
        witnessed(record, "cli", mode);
        assert_eq!(record["backend"], "mixed");
        assert_eq!(record["paths"]["stream_vm_native_dispatch"], 1);
        assert!(record["vm_instructions"].as_u64().unwrap() > 0);
        assert!(record["reference_eval_entries"].as_u64().unwrap() > 0);
    }
    assert_eq!(observed["reference_reentries_refused"], 0);
    assert_eq!(denied["reference_reentries_refused"], 1);
}

#[test]
fn guarded_context_cleanup_qualifies_but_composed_native_region_is_not_full_ingress() {
    let cases = [
        (
            "cleanup.flx",
            include_str!("../../tests/fixtures/effects/control/owned-cleanup.flx"),
            19,
            b"primary failure\n".as_slice(),
        ),
        (
            "native.flx",
            include_str!("../../benchmarks/nucleus_ii/ready-in-query.flx"),
            0,
            b"before\n[{id := 1}]\nafter\n".as_slice(),
        ),
        (
            "traversal.flx",
            include_str!("../../tests/fixtures/traversal/owned-contextual.flx"),
            0,
            b"?1 []\n?1 [2 4]\n?0\nok []\nok [2 4]\nerr 44\n".as_slice(),
        ),
    ];
    for (file, source, status, expected) in cases {
        let dir = TempDir::with_script("probatio-composed", file, source);
        fs::write(dir.join("cleanup"), "cleanup contents\n").unwrap();
        for optimize in [0, 1] {
            let path = dir.join(format!("strict-{optimize}.jsonl"));
            let mut command = flux();
            command
                .current_dir(dir.path())
                .arg(file)
                .env("FLUX_OPTIMIZE", optimize.to_string());
            let reference = command
                .env("FLUX_REGISTRUM", "0")
                .env_remove(SIDECAR)
                .env_remove(MODE)
                .output()
                .unwrap();
            let mut selected = flux();
            if file == "traversal.flx" {
                selected.args(["--backend", "vm"]);
            }
            let strict = selected
                .current_dir(dir.path())
                .arg(file)
                .env("FLUX_OPTIMIZE", optimize.to_string())
                .env("FLUX_REGISTRUM", "1")
                .env(SIDECAR, &path)
                .env(MODE, "strict")
                .output()
                .unwrap();
            assert_eq!(strict.status.code(), Some(status));
            assert_eq!(strict.stdout, expected);
            assert_eq!(strict.status, reference.status);
            assert_eq!(strict.stdout, reference.stdout);
            assert_eq!(strict.stderr, reference.stderr);
            let hit = row(&path);
            witnessed(&hit, "cli", "strict");
            assert_eq!(hit["reference_reentries_refused"], 0);
            let paths = &hit["paths"];
            if file == "traversal.flx" {
                assert_eq!(hit["image_entries"], 1);
                assert_eq!(hit["backend"], "vm");
                assert_eq!(hit["reference_eval_entries"], 0);
                assert_eq!(hit["hir_root_action_entries"], 0);
                assert_eq!(paths["sequence_traversal_owned"], 6);
                assert_eq!(paths["traversal_callback_entered"], 8);
                assert_eq!(paths["traversal_callback_returned"], 8);
                assert_eq!(paths["traversal_published"], 6);
            } else if file == "cleanup.flx" {
                assert_eq!(hit["image_entries"], 1);
                assert_eq!(hit["backend"], "vm");
                assert_eq!(hit["reference_eval_entries"], 0);
                assert_eq!(paths["context_forced"], 1);
                assert_eq!(paths["context_returned"], 1);
                assert_eq!(paths["context_callback_returned"], 1);
                assert_eq!(paths["host_leaf_returned"], 3);
            } else {
                assert_eq!(hit["image_entries"], 4);
                assert_eq!(hit["backend"], "mixed");
                // Initium II owns the three eager aggregate values, not
                // the outer effectful query root or its remaining calls.
                assert_eq!(hit["reference_eval_entries"], 16);
                assert_eq!(hit["hir_root_action_entries"], 1);
                for stage in [
                    "initializers_entered",
                    "initializers_returned",
                    "initializers_published",
                ] {
                    assert_eq!(hit["startup"][stage], 3, "{stage}");
                }
                assert_eq!(paths["query_callback_returned"], 1);
                assert_eq!(paths["query_published"], 1);
                assert_eq!(paths["stream_callback_returned"], 2);
                assert_eq!(paths["seeded_fold_published"], 1);
                assert_eq!(paths["ready_packed_committed"], optimize);
                assert_eq!(paths["ready_packed_replayed"], 0);
            }
        }
    }
}

#[test]
fn repl_value_root_owns_all_scalar_startup_and_skips_type_only_requests() {
    let dir = TempDir::new("probatio-strict-repl");
    let path = dir.join("audit.jsonl");
    let mut command = flux();
    command
        .arg("repl")
        .env("FLUX_REGISTRUM", "1")
        .env(SIDECAR, &path)
        .env(MODE, "strict");
    let output = piped_output(
        &mut command,
        b"base := 6z\npoly(x:z):z := + (* x x) base\n:type poly 6z\npoly 6z\npoly 3z\n:quit\n",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"z\n42 : z\n15 : z\n");
    assert!(output.stderr.is_empty(), "{output:?}");
    let result = rows(&path);
    assert_eq!(result.len(), 2);
    for record in result {
        witnessed(&record, "repl", "strict");
        assert_eq!(record["backend"], "vm");
        assert_eq!(record["reference_eval_entries"], 0);
        assert_eq!(record["reference_reentries_refused"], 0);
        assert_eq!(record["startup"]["callables_installed"], 1);
        assert_eq!(record["startup"]["initializers_entered"], 1);
        assert_eq!(record["startup"]["initializers_returned"], 1);
        assert_eq!(record["startup"]["initializers_published"], 1);
        assert_eq!(record["paths"]["root_action_forced"], 1);
        assert!(record["paths"]["direct_call"].as_u64().unwrap() > 0);
    }
}

#[test]
fn repl_distinguishes_owned_startup_from_unsupported_eager_work() {
    let dir = TempDir::new("probatio-eager-repl-start");
    for (source, owned) in [
        (
            b"base := 20z\ncollection := [base 22z]\n# collection\n:quit\n".as_slice(),
            true,
        ),
        (REPL_UNOWNED_EAGER, false),
    ] {
        let path = dir.join(format!("audit-{owned}.jsonl"));
        let mut command = flux();
        command
            .arg("repl")
            .env("FLUX_REGISTRUM", "1")
            .env(SIDECAR, &path)
            .env(MODE, "strict");
        let output = piped_output(&mut command, source);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"2 : n\n");
        assert!(output.stderr.is_empty(), "{output:?}");
        let record = row(&path);
        witnessed(&record, "repl", "strict");
        assert_eq!(record["reference_reentries_refused"], 0);
        assert_eq!(record["hir_root_action_entries"], 1);
        if owned {
            assert_eq!(record["backend"], "mixed");
            assert_eq!(record["reference_eval_entries"], 3);
        } else {
            // The first-class table distinct operation has no executable body in Preview.
            assert_eq!(record["backend"], "hir");
            assert!(record["reference_eval_entries"].as_u64().unwrap() > 3);
        }
        for stage in [
            "initializers_entered",
            "initializers_returned",
            "initializers_published",
        ] {
            assert_eq!(
                record["startup"][stage],
                if owned { 2 } else { 0 },
                "{stage}"
            );
        }
    }
}

#[test]
fn repl_explicit_vm_refuses_unowned_eager_work_before_evaluation() {
    let dir = TempDir::new("probatio-repl-decline");
    let path = dir.join("audit.jsonl");
    let mut command = flux();
    command
        .args(["--backend", "vm", "repl"])
        .env(SIDECAR, &path)
        .env(MODE, "strict");
    let output = piped_output(&mut command, REPL_UNOWNED_EAGER);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("VM backend cannot own an eager initializer in this program"));
    let record = row(&path);
    witnessed(&record, "repl", "strict");
    assert_eq!(record["backend"], "none");
    assert_eq!(record["unsupported_entries"], 1);
    for counter in [
        "reference_eval_entries",
        "hir_eval_entries",
        "vm_instructions",
    ] {
        assert_eq!(record[counter], 0, "{counter}");
    }
    for stage in [
        "initializers_entered",
        "initializers_returned",
        "initializers_published",
    ] {
        assert_eq!(record["startup"][stage], 0, "{stage}");
    }
}

#[test]
fn embedding_records_separate_strict_scopes_and_positive_closed_leaf() {
    let dir = TempDir::new("probatio-strict-embedding");
    let path = dir.join("audit.jsonl");
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "probatio_reference::embedding_child"])
        .env("FLUX_PROBATIO_REFERENCE_CHILD", "1")
        .env(SIDECAR, &path)
        .env(MODE, "strict")
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let [denied, closed, view]: [Value; 3] = rows(&path).try_into().unwrap();
    witnessed(&denied, "embedding", "strict");
    assert_eq!(denied["reference_reentries_refused"], 1);
    witnessed(&closed, "embedding", "strict");
    assert_eq!(closed["backend"], "vm");
    assert_eq!(closed["reference_eval_entries"], 0);
    assert_eq!(closed["reference_reentries_refused"], 0);
    witnessed(&view, "embedding", "strict");
    assert_eq!(view["backend"], "vm");
    assert_eq!(view["reference_eval_entries"], 0);
    assert_eq!(view["reference_reentries_refused"], 0);
    assert_eq!(view["startup"]["initializers_published"], 1);
    assert_eq!(view["paths"]["root_action_forced"], 1);
}

#[test]
fn embedding_child() {
    if std::env::var_os("FLUX_PROBATIO_REFERENCE_CHILD").is_none() {
        return;
    }
    // Module resolution is needed for the stream import. Use the same
    // public source preparation as CLI without changing the route label.
    let dir = TempDir::with_script("probatio-embed-input", "stream.flx", STREAM);
    flux_lang::hir_eval::with_registrum(true, || {
        let parsed = flux_lang::modules::load(dir.join("stream.flx")).unwrap();
        let prepared = parsed.prepare(flux_lang::semantic::Mode::Script).unwrap();
        let mut output = Vec::new();
        let error = prepared.run_with_output(&mut output).unwrap_err();
        assert!(error.message.contains(REFUSAL), "{error:?}");
        assert_eq!(output, b"before\n");
        let parsed = flux_lang::parser::parse(PURE).unwrap();
        let prepared =
            flux_lang::semantic::prepare(&parsed, flux_lang::semantic::Mode::Script).unwrap();
        output.clear();
        assert_eq!(prepared.run_with_output(&mut output).unwrap().status, 0);
        assert!(output.is_empty());

        let parsed = flux_lang::parser::parse("base := 20z\n! =>\n    + base 22z\n").unwrap();
        let prepared =
            flux_lang::semantic::prepare(&parsed, flux_lang::semantic::Mode::Inspection).unwrap();
        let view = prepared.view_with_output(&mut output).unwrap();
        assert_eq!(view.value, "42");
        assert!(output.is_empty());
    });
}

#[test]
fn invalid_explicit_reference_mode_refuses_before_execution() {
    let dir = TempDir::with_script("probatio-strict-invalid", "root.flx", PURE);
    let path = dir.join("audit.jsonl");
    let result = flux()
        .current_dir(dir.path())
        .arg("root.flx")
        .env(SIDECAR, &path)
        .env(MODE, "1")
        .output()
        .unwrap();
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("must be observe or strict"));
    assert!(!path.exists());
}

#[test]
fn strict_stored_solver_preserves_callback_fault_and_output_prefix() {
    let source = r#"<< num
fault(x:r):r := / x 0r
check := &num.diff
!^ =>
    ! print "before"
    ! print (@@ check (&fault, 1r, 0.25r))
    ! print "after"
"#;
    let file = "solver.flx";
    let dir = TempDir::with_script("probatio-stored-solver", file, source);
    for optimize in [0, 1] {
        let run = |backend: &str, mode: &str| {
            let audit = dir.join(format!("{backend}-{optimize}.jsonl"));
            let output = flux()
                .args(["--backend", backend, file])
                .current_dir(dir.path())
                .env("FLUX_OPTIMIZE", optimize.to_string())
                .env(SIDECAR, &audit)
                .env(MODE, mode)
                .env(TRACE, "64")
                .output()
                .unwrap();
            (output, row(&audit))
        };
        let (hir, reference) = run("hir", "observe");
        let (vm, strict) = run("vm", "strict");
        assert_eq!(hir.status.code(), Some(1));
        assert_eq!(hir.stdout, b"before\n");
        assert!(String::from_utf8_lossy(&hir.stderr).contains("division by zero"));
        assert_eq!(vm.status, hir.status);
        assert_eq!(vm.stdout, hir.stdout);
        assert_eq!(vm.stderr, hir.stderr);
        assert_eq!(strict["logical_charges"], reference["logical_charges"]);
        assert_eq!(strict["backend"], "vm");
        assert_eq!(strict["unsupported_entries"], 0);
        assert!(traced(&strict, 0).is_empty());
    }
}

fn traced(record: &Value, total: u64) -> &[Value] {
    let trace = &record["reference_trace"];
    let entries = trace["entries"].as_array().unwrap();
    assert_eq!(trace["version"], 1);
    assert_eq!(trace["complete"], true);
    assert_eq!(trace["allocation_failed"], false);
    assert_eq!(trace["dropped"], 0);
    assert_eq!(trace["recorded"], total);
    assert_eq!(record["reference_eval_entries"], total);
    assert_eq!(entries.len() as u64, total);
    let mut dispatches = 0;
    let mut refused = 0;
    for (i, entry) in entries.iter().enumerate() {
        assert_eq!(entry["number"], i + 1);
        assert!(entry["parent"].is_null() || entry["parent"].as_u64().unwrap() <= i as u64);
        assert!(entry["start"].as_u64().unwrap() <= entry["end"].as_u64().unwrap());
        assert!(entry["expr_id"].as_u64().is_some());
        assert!(entry["syntax_id"].as_u64().is_some());
        for label in ["family", "stage", "phase", "origin", "continuation"] {
            assert!(entry[label].as_str().is_some_and(|value| !value.is_empty()));
        }
        dispatches += entry["hir_dispatches"].as_u64().unwrap();
        refused += u64::from(entry["refused"].as_bool().unwrap());
    }
    assert_eq!(record["hir_eval_entries"], dispatches);
    assert_eq!(record["reference_reentries_refused"], refused);
    entries
}

#[test]
fn reference_trace_separates_verified_startup_mixed_roots_and_staged_numeric_misses() {
    let cases = [
        (
            "query.flx",
            include_str!("../../benchmarks/nucleus_ii/ready-in-query.flx"),
            [16, 16],
            b"before
[{id := 1}]
after
"
            .as_slice(),
            1,
            3,
        ),
        (
            "traversal.flx",
            include_str!("../../tests/fixtures/traversal/owned-contextual.flx"),
            [42, 42],
            b"?1 []
?1 [2 4]
?0
ok []
ok [2 4]
err 44
"
            .as_slice(),
            6,
            0,
        ),
        (
            "staged.flx",
            include_str!("../../benchmarks/nucleus_ii/staged-once.flx"),
            [28, 26],
            b"staged input
array [3 2] [0 -0 -1 -3 2 4]
"
            .as_slice(),
            0,
            1,
        ),
    ];
    for (name, source, counts, stdout, delegates, publications) in cases {
        let dir = TempDir::with_script("probatio-trace-mixed", name, source);
        for optimize in [0, 1] {
            let path = dir.join(format!("trace-{optimize}.jsonl"));
            let output = flux()
                .current_dir(dir.path())
                .arg(name)
                .env("FLUX_OPTIMIZE", optimize.to_string())
                .env("FLUX_REGISTRUM", "1")
                .env(SIDECAR, &path)
                .env(MODE, "strict")
                .env(TRACE, "64")
                .output()
                .unwrap();
            assert!(output.status.success(), "{name}: {output:?}");
            assert_eq!(output.stdout, stdout);
            assert!(output.stderr.is_empty());
            let record = row(&path);
            let entries = traced(&record, counts[optimize]);
            assert_eq!(record["reference_reentries_refused"], 0);
            assert_eq!(record["backend"], "mixed");
            assert_eq!(record["hir_root_action_entries"], 1);
            assert!(entries.iter().all(|e| e["owner"] == "hir"));
            assert!(entries.iter().all(|e| e["stage"] != "eager_initialization"));
            for stage in [
                "initializers_entered",
                "initializers_returned",
                "initializers_published",
            ] {
                assert_eq!(record["startup"][stage], publications, "{name}: {stage}");
            }
            assert!(entries.iter().any(|e| e["stage"] == "root_construction"));
            assert!(entries.iter().any(|e| e["stage"] == "root_force"));
            assert!(entries.iter().any(|e| e["phase"] == "operand_preparation"));
            assert_eq!(
                entries.iter().filter(|e| !e["delegate"].is_null()).count(),
                delegates
            );
            if name == "query.flx" {
                assert_eq!(record["image_entries"], 4);
                assert_eq!(record["paths"]["ready_packed_committed"], optimize);
                assert_eq!(record["paths"]["stream_callback_returned"], 2);
            }
            if name == "staged.flx" {
                assert_eq!(record["image_entries"], 1);
                assert_eq!(record["unsupported_entries"], 0);
                assert_eq!(record["paths"]["ready_packed_committed"], 0);
                assert_eq!(record["paths"]["ready_packed_replayed"], 0);
                assert!(entries
                    .iter()
                    .all(|e| e["first_reference_reason"] == "no_eligible_edge"));
            }
        }
    }
}

#[test]
fn reference_trace_names_actual_callback_and_preserves_bounded_prefix() {
    let dir = TempDir::with_script("probatio-trace-stream", "opaque.flx", STREAM);
    for (mode, limit) in [("strict", "64"), ("observe", "64"), ("strict", "3")] {
        let path = dir.join(format!("trace-{mode}-{limit}.jsonl"));
        let output = flux()
            .current_dir(dir.path())
            .arg("opaque.flx")
            .env("FLUX_REGISTRUM", "1")
            .env(SIDECAR, &path)
            .env(MODE, mode)
            .env(TRACE, limit)
            .output()
            .unwrap();
        if mode == "strict" {
            assert!(!output.status.success());
            assert_eq!(
                output.stdout,
                b"before
"
            );
            assert!(String::from_utf8_lossy(&output.stderr).contains(REFUSAL));
        } else {
            assert!(output.status.success());
            assert_eq!(
                output.stdout,
                b"before
[2 3]
after
"
            );
        }
        let record = row(&path);
        if limit == "3" {
            assert_eq!(record["reference_eval_entries"], 12);
            assert_eq!(record["reference_reentries_refused"], 1);
            assert_eq!(record["reference_trace"]["complete"], false);
            assert_eq!(record["reference_trace"]["recorded"], 3);
            assert_eq!(record["reference_trace"]["dropped"], 9);
            assert_eq!(record["reference_trace"]["allocation_failed"], false);
            let entries = record["reference_trace"]["entries"].as_array().unwrap();
            assert_eq!(entries.len(), 3);
            assert_eq!(entries[2]["number"], 3);
        } else {
            let total = record["reference_eval_entries"].as_u64().unwrap();
            let entries = traced(&record, total);
            let callbacks: Vec<_> = entries.iter().filter(|e| e["owner"] == "vm").collect();
            assert!(!callbacks.is_empty());
            if mode == "strict" {
                assert_eq!(total, 12);
                assert_eq!(callbacks.len(), 1);
            }
            for callback in callbacks {
                assert_eq!(callback["stage"], "root_force");
                assert_eq!(callback["phase"], "callback_execution");
                assert_eq!(callback["origin"], "stream.unary");
                assert_eq!(callback["continuation"], "stream_cursor");
                assert_eq!(callback["machine"]["instruction"], "stream.collect");
                assert_eq!(callback["refused"], mode == "strict");
                if mode == "strict" {
                    assert_eq!(callback["hir_dispatches"], 0);
                    assert!(callback["delegate"].is_null());
                }
            }
        }
    }
}

#[test]
fn invalid_reference_trace_requests_fail_before_execution() {
    let dir = TempDir::with_script("probatio-trace-invalid", "root.flx", PURE);
    let path = dir.join("trace.jsonl");
    for limit in ["0", "257", "nonnumeric"] {
        let output = flux()
            .current_dir(dir.path())
            .arg("root.flx")
            .env(SIDECAR, &path)
            .env(MODE, "strict")
            .env(TRACE, limit)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("must be an integer from 1 to 256")
        );
        assert!(!path.exists());
    }
    let output = flux()
        .current_dir(dir.path())
        .arg("root.flx")
        .env(SIDECAR, &path)
        .env_remove(MODE)
        .env(TRACE, "8")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("reference tracing requires"));
    assert!(!path.exists());
}
