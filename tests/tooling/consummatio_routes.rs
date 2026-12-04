//! A real runtime protocol decline is observable after a VM-owned prefix;
//! resource/domain failures do not manufacture unsupported-route witnesses.
#[cfg(feature = "backend-audit")]
use crate::support::{configure_execution, flux, TempDir};

#[cfg(feature = "backend-audit")]
#[test]
fn runtime_route_decline_records_its_typed_native_preflight_boundary() {
    let source = r#"<< stream
inc(x:z):z := + x 1z
plan := [: 3n (stream.iterate &inc 1z)
!^ =>
    ! print "before"
    ! print (stream.collect plan)
    ! print "after"
"#;
    let directory = TempDir::with_script("consummatio-runtime-route", "main.flx", source);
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
        assert!(!output.status.success());
        assert_eq!(output.stdout, b"before\n");
        let raw = std::fs::read_to_string(sidecar).unwrap();
        assert_eq!(raw.lines().count(), 1);
        let row: serde_json::Value = serde_json::from_str(raw.trim()).unwrap();
        assert_eq!(row["backend"], "vm");
        assert!(row["vm_instructions"].as_u64().unwrap() > 0);
        assert_eq!(row["unsupported_entries"], 1);
        assert_eq!(row["static_unsupported_entries"], 0);
        assert_eq!(row["runtime_unsupported_entries"], 1);
        assert_eq!(row["paths"]["stream_owned"], 0);
        assert_eq!(row["paths"]["stream_published"], 0);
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
