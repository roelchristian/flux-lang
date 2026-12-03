//! Verify the actual audit sidecar and fail-closed reference entry, not
//! merely the output or the presence of a compiled island.
use crate::support::{flux, piped_output, TempDir};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

const MODE: &str = "FLUX_BACKEND_AUDIT_REFERENCE";
const SIDECAR: &str = "FLUX_BACKEND_AUDIT";
const REFUSAL: &str = "strict backend audit refused reference evaluator re-entry";
const PURE: &str = "! =>\n    0n\n";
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
        .env_remove(MODE);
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
            include_str!("../../benchmarks/actio_iii/owned-cleanup.flx"),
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
            include_str!("../../benchmarks/traversatio_v/owned-contextual.flx"),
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
                assert_eq!(hit["image_entries"], 1);
                assert_eq!(hit["backend"], "mixed");
                assert!(hit["reference_eval_entries"].as_u64().unwrap() > 0);
                assert_eq!(hit["hir_root_action_entries"], 1);
                assert_eq!(hit["startup"]["initializers_published"], 0);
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
fn repl_unowned_eager_structure_retains_reference_startup() {
    let dir = TempDir::new("probatio-unowned-repl-start");
    let path = dir.join("audit.jsonl");
    let mut command = flux();
    command
        .arg("repl")
        .env("FLUX_REGISTRUM", "1")
        .env(SIDECAR, &path)
        .env(MODE, "strict");
    let output = piped_output(
        &mut command,
        b"base := 20z\ncollection := [base 22z]\n# collection\n:quit\n",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"2 : n\n");
    assert!(output.stderr.is_empty(), "{output:?}");
    let record = row(&path);
    witnessed(&record, "repl", "strict");
    assert_ne!(record["backend"], "vm");
    assert!(record["reference_eval_entries"].as_u64().unwrap() > 0);
    assert_eq!(record["reference_reentries_refused"], 0);
    assert_eq!(record["startup"]["initializers_entered"], 0);
    assert_eq!(record["startup"]["initializers_published"], 0);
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
