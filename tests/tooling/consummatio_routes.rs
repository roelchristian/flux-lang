//! Check owned runtime routes and their publication, including failures that
//! must preserve the authored prefix and the first diagnostic.
#[cfg(feature = "backend-audit")]
use crate::support::{configure_execution, flux, TempDir};

#[cfg(feature = "backend-audit")]
#[test]
fn dependent_stream_collection_records_owned_graph_callbacks() {
    let source = r#"<< stream
plan := stream[x ; x: stream.range 1n 2n, y: stream.range x 2n]
!^ =>
    ! print "before"
    ! print (stream.collect plan)
    ! print "after"
"#;
    let directory = TempDir::with_script("consummatio-dependent-stream", "main.flx", source);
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
        assert_eq!(output.stdout, b"before\n[1 1 2 2]\nafter\n");
        let raw = std::fs::read_to_string(sidecar).unwrap();
        assert_eq!(raw.lines().count(), 1);
        let row: serde_json::Value = serde_json::from_str(raw.trim()).unwrap();
        assert_eq!(row["backend"], "vm");
        assert!(row["vm_instructions"].as_u64().unwrap() > 0);
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["static_unsupported_entries"], 0);
        assert_eq!(row["runtime_unsupported_entries"], 0);
        assert_eq!(row["paths"]["stream_owned"], 1);
        assert_eq!(row["paths"]["stream_published"], 1);
        assert_eq!(row["paths"]["stream_pull"], 4);
        assert_eq!(row["paths"]["stream_callback_entered"], 6);
        assert_eq!(row["paths"]["stream_callback_returned"], 6);
        for key in [
            "hir_eval_entries",
            "hir_fallback_entries",
            "hir_root_action_entries",
            "reference_eval_entries",
            "reference_reentries_refused",
        ] {
            assert_eq!(row[key], 0, "{key}: {row}");
        }
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn ordinary_semantic_and_resource_faults_do_not_report_unsupported_routes() {
    let source =
        "bad(x:z):z := // 1z x\n!^ =>\n    ! print \"before\"\n    ! print (@: &bad [0z])\n";
    let directory = TempDir::with_script("consummatio-supported-faults", "main.flx", source);
    for optimize in [false, true] {
        for work_limit in [None, Some("1")] {
            let sidecar = directory.join(format!(
                "{optimize}-{}.jsonl",
                work_limit.unwrap_or("domain")
            ));
            let mut command = flux();
            configure_execution(&mut command, !optimize, &[]);
            command
                .current_dir(directory.path())
                .args(["--backend", "vm", "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &sidecar)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict");
            if let Some(limit) = work_limit {
                command.env("FLUX_MAX_WORK", limit);
            }
            let output = command.output().unwrap();
            assert!(!output.status.success());
            let message = std::str::from_utf8(&output.stderr).unwrap();
            assert!(
                message.contains(if work_limit.is_some() {
                    "execution limit exhausted"
                } else {
                    "division by zero"
                }),
                "{output:?}"
            );
            let raw = std::fs::read_to_string(sidecar).unwrap();
            assert_eq!(raw.lines().count(), 1);
            let row: serde_json::Value = serde_json::from_str(raw.trim()).unwrap();
            for key in [
                "unsupported_entries",
                "static_unsupported_entries",
                "runtime_unsupported_entries",
            ] {
                assert_eq!(row[key], 0, "{key}: {row}");
            }
            assert_eq!(row["reference_eval_entries"], 0);
            assert_eq!(row["reference_reentries_refused"], 0);
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn bounded_iterate_owns_only_the_demanded_generator_callbacks() {
    let source = r#"<< stream
next(x:z):z := + x 1z
plan := stream.iterate &next 1z
!^ =>
    ! print (stream.collect ([: 0n plan))
    ! print (stream.collect ([: 4n plan))
"#;
    let directory = TempDir::with_script("consummatio-stream-iterate", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("iterate-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let vm = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(vm.status.success(), "{vm:?}");
        assert_eq!(vm.stdout, b"[]\n[1 2 3 4]\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["stream_published"], 2);
        assert_eq!(row["paths"]["stream_pull"], 4);
        assert_eq!(row["paths"]["stream_callback_entered"], 3);
        assert_eq!(row["paths"]["stream_callback_returned"], 3);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn strict_audit_counts_only_executed_typed_propagations() {
    let directory = TempDir::with_script("consummatio-propagation-witness", "marker", "");
    for generic in [false, true] {
        for (fixture, expected) in [
            ("benchmarks/qualification/transitus/provenance.flx", 2),
            ("tests/fixtures/effects/continuatio/recover_fatal.flx", 0),
        ] {
            let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture);
            let sidecar = directory.join(format!("propagate-{generic}-{expected}.jsonl"));
            let mut command = flux();
            configure_execution(&mut command, generic, &[]);
            let output = command
                .args(["--backend", "vm"])
                .arg(script)
                .env("FLUX_BACKEND_AUDIT", &sidecar)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
                .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert_eq!(output.stdout, b"before\n");
            let row: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
            assert_eq!(row["paths"]["typed_propagation"], expected);
            assert_eq!(row["reference_eval_entries"], 0);
            assert_eq!(row["unsupported_entries"], 0);
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn query_filter_visits_only_demanded_rows_with_owned_callbacks() {
    let source = r#"<< query
rows := #: .{key := [2z 0z 1z], slot := [1z 2z 3z]}
id(value) := value
keep(row:.{slot:z,key:z}):b := @ &id (> (.key row) 0z)
source := query.from rows
!^ =>
    ! print (.slot (query.run (query.filter &keep source)))
    ! print (.slot (query.run (query.filter &keep (query.limit 0n source))))
"#;
    let directory = TempDir::with_script("consummatio-query-filter", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("query-filter-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"[1 3]\n[]\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["query_published"], 2);
        assert_eq!(row["paths"]["query_callback_entered"], 3);
        assert_eq!(row["paths"]["query_callback_returned"], 3);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn query_projection_owns_computed_rows_and_retains_its_empty_schema() {
    let source = r#"<< query
rows := #: .{key := [2z 0z 1z], slot := [1z 2z 3z]}
project(row:.{slot:z,key:z}):.{score:z,code:z} := .{score := + (.key row) 1z, code := .slot row}
source := query.from rows
!^ =>
    ! print (.score (query.run (query.select &project source)))
    ! print (.code (query.run (query.select &project (query.limit 0n source))))
"#;
    let directory = TempDir::with_script("consummatio-query-project", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("query-project-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"[3 1 2]\n[]\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["query_published"], 2);
        assert_eq!(row["paths"]["query_callback_entered"], 3);
        assert_eq!(row["paths"]["query_callback_returned"], 3);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn deferred_query_join_owns_both_key_callbacks_and_publishes() {
    let source = r#"<< query
lhs := query.from (#: .{key := [1z 2z]})
rhs := query.from (#: .{key := [2z 3z]})
key(row:.{key:z}):z := + (.key row) 0z
plan := query.join &key &key lhs rhs
!^ =>
    ! print (# query.run plan)
"#;
    let directory = TempDir::with_script("consummatio-query-join", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("query-join-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"1\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["query_published"], 1);
        assert_eq!(row["paths"]["query_callback_entered"], 4);
        assert_eq!(row["paths"]["query_callback_returned"], 4);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn deferred_query_aggregate_owns_keys_and_both_summary_applications() {
    let source = r#"<< query
rows := #: .{key := [2z 1z 2z], slot := [3z 4z 5z]}
key(row:.{key:z,slot:z}):z := + (.key row) 0z
summary(k:z, group:#.{key:z,slot:z}):.{bucket:z,total:z} :=
    .{bucket := k, total := +/ (.slot group)}
plan := query.aggregate &key &summary (query.from rows)
!^ =>
    ! print (query.run plan)
"#;
    let directory = TempDir::with_script("consummatio-query-aggregate", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("query-aggregate-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            output.stdout,
            b"#[{bucket := 2; total := 8} {bucket := 1; total := 4}]\n"
        );
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["query_published"], 1);
        assert_eq!(row["paths"]["query_callback_entered"], 7);
        assert_eq!(row["paths"]["query_callback_returned"], 7);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn query_profile_reports_owned_materialization_work_and_rows() {
    let source = r#"<< query
rows := #: .{key := [2z 1z 2z]}
key(row:.{key:z}):z := + (.key row) 0z
plan := query.sort &key 0b (query.from rows)
!^ =>
    stat := query.profile plan
    ! print (.rows stat, .work stat, .key (.table stat))
    ! print (.plan stat)
"#;
    let directory = TempDir::with_script("consummatio-query-profile", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("query-profile-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"(3, 26, [1 2 2])\nSort asc <- Source\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["query_published"], 1);
        assert_eq!(row["paths"]["query_callback_entered"], 3);
        assert_eq!(row["paths"]["query_callback_returned"], 3);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn query_explain_renders_deferred_plans_without_demand() {
    let source = r#"<< query
rows := #: .{key := [0z]}
bad(row:.{key:z}):z := // 1z (.key row)
plan := query.sort &bad 0b (query.from rows)
describe(input:query[.{key:~a}]):s := query.explain input
!^ =>
    ! print (describe plan)
    ! print (@ &query.explain plan)
"#;
    let directory = TempDir::with_script("consummatio-query-explain", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("query-explain-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"Sort asc <- Source\nSort asc <- Source\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["query_owned"], 0);
        assert_eq!(row["paths"]["query_callback_entered"], 0);
        assert_eq!(row["paths"]["query_published"], 0);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn bounded_merge_parks_only_the_demanded_branch() {
    let source = r#"<< stream
inc(value:n):n := + value 1n
bad(value:n):n := // value 0n
lhs := stream.map &inc (stream.range 1n 2n)
rhs := stream.map &bad (stream.range 7n 2n)
plan := [: 2n (stream.concat lhs rhs)
!^ =>
    ! print (stream.collect plan)
"#;
    let directory = TempDir::with_script("consummatio-stream-merge", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("stream-merge-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"[2 3]\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["stream_published"], 1);
        assert_eq!(row["paths"]["stream_pull"], 2);
        assert_eq!(row["paths"]["stream_callback_entered"], 2);
        assert_eq!(row["paths"]["stream_callback_returned"], 2);
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn stream_fold_publishes_only_completed_accumulators() {
    let source = r#"<< stream
add(acc:n, item:n):n := + acc item
bad(acc:n):(n -> n) := \item -> // acc (- 2n item)
plan := stream.range 1n 2n
!^ =>
    ! print (stream.fold 0n &add plan)
    ! print (stream.foldwith &bad 4n plan)
    ! print "after"
"#;
    let directory = TempDir::with_script("consummatio-stream-fold", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("stream-fold-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let vm = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(!vm.status.success());
        assert_eq!(vm.stdout, b"3\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["stream_owned"], 0);
        assert_eq!(row["paths"]["stream_fold_owned"], 2);
        assert_eq!(row["paths"]["stream_fold_published"], 1);
        assert_eq!(row["paths"]["stream_pull"], 4);
        // Strict reference auditing is intended for the VM. Use an ordinary
        // HIR run as the diagnostic oracle.
        let mut hir = flux();
        configure_execution(&mut hir, generic, &[]);
        let hir = hir
            .current_dir(directory.path())
            .args(["--backend", "hir", "main.flx"])
            .output()
            .unwrap();
        assert_eq!(
            (vm.status, vm.stdout, vm.stderr),
            (hir.status, hir.stdout, hir.stderr)
        );
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn nested_fold_callbacks_publish_only_completed_consumers() {
    let source = r#"<< stream
bad(acc:n):(n -> n) := \item -> // acc (- 2n item)
fold : (n -> n -> n) -> n -> stream[n] -> n := &stream.foldwith
held := @ (@ fold &bad) 4n
first := stream.range 1n 1n
last := stream.range 2n 1n
empty := stream.take 0n first
!^ =>
    ! print (@: held [first empty])
    ! print (@: held [first last])
    ! print "after"
"#;
    let directory = TempDir::with_script("consummatio-nested-fold", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("nested-fold-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let vm = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(!vm.status.success());
        assert_eq!(vm.stdout, b"[4 4]\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["stream_fold_owned"], 4);
        assert_eq!(row["paths"]["stream_fold_published"], 3);
        assert_eq!(row["paths"]["sequence_map_owned"], 2);
        assert_eq!(row["paths"]["sequence_map_published"], 1);
        let mut hir = flux();
        configure_execution(&mut hir, generic, &[]);
        let hir = hir
            .current_dir(directory.path())
            .args(["--backend", "hir", "main.flx"])
            .output()
            .unwrap();
        assert_eq!(
            (vm.status, vm.stdout, vm.stderr),
            (hir.status, hir.stdout, hir.stderr)
        );
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn dynamic_tuple_application_publishes_only_after_the_fold_returns() {
    let source = r#"<< stream
add(acc:n, item:n):n := + acc item
bad(acc:n):(n -> n) := \item -> // acc (- 2n item)
fold : (n -> n -> n) -> n -> stream[n] -> n := &stream.foldwith
plan := stream.range 1n 2n
run(f:(n -> n -> n) -> n -> stream[n] -> n, reducer:n -> n -> n):n :=
    @@ f (reducer, 4n, plan)
!^ =>
    ! print (run fold &add)
    ! print (run fold &bad)
    ! print "after"
"#;
    let directory = TempDir::with_script("consummatio-dynamic-tuple", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("dynamic-tuple-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let vm = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(!vm.status.success());
        assert_eq!(vm.stdout, b"7\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["tuple_apply_stage_entered"], 6);
        assert_eq!(row["paths"]["tuple_apply_stage_returned"], 5);
        assert_eq!(row["paths"]["tuple_apply_published"], 1);
        assert_eq!(row["paths"]["stream_fold_published"], 1);
        let mut hir = flux();
        configure_execution(&mut hir, generic, &[]);
        let hir = hir
            .current_dir(directory.path())
            .args(["--backend", "hir", "main.flx"])
            .output()
            .unwrap();
        assert_eq!(
            (vm.status, vm.stdout, vm.stderr),
            (hir.status, hir.stdout, hir.stderr)
        );
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn dynamic_tuple_tail_transfers_reuse_the_authored_frame() {
    let source = r#"
scalar(x:n, acc:n):n :=
    ? =>
        = x 0n : acc
        _ : @@ &scalar (- x 1n, + acc 1n)
pair(state:(n,n), step:n):n :=
    ? =>
        = (.1 state) 0n : .2 state
        _ : @@ &pair ((- (.1 state) 1n, + (.2 state) step), step)
!^ =>
    ! print (scalar 2000n 0n)
    ! print (pair (2000n, 0n) 1n)
"#;
    let directory = TempDir::with_script("consummatio-tuple-tail", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("tuple-tail-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let vm = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(vm.status.success(), "{vm:?}");
        assert_eq!(vm.stdout, b"2000\n2000\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert!(row["paths"]["tail_transfer"]
            .as_u64()
            .is_some_and(|count| count >= 4000));
        let mut hir = flux();
        configure_execution(&mut hir, generic, &[]);
        let hir = hir
            .current_dir(directory.path())
            .args(["--backend", "hir", "main.flx"])
            .output()
            .unwrap();
        assert_eq!(
            (vm.status, vm.stdout, vm.stderr),
            (hir.status, hir.stdout, hir.stderr)
        );
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn action_functor_map_constructs_inert_plans_and_replays_owned_forces() {
    let source = include_str!("../fixtures/consummatio/contextual-action-map.flx");
    let directory = TempDir::with_script("consummatio-action-functor", "main.flx", source);
    for generic in [false, true] {
        let sidecar = directory.join(format!("action-functor-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let vm = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(vm.status.success(), "{vm:?}");
        assert_eq!(
            vm.stdout,
            b"constructed\nsource\n7\nsource\n7\nsource\n10\n"
        );
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["context_forced"], 3);
        assert_eq!(row["paths"]["context_returned"], 3);
        assert_eq!(row["paths"]["context_callback_entered"], 4);
        assert_eq!(row["paths"]["context_callback_returned"], 4);
    }
}
