//! Strict source-level bind witnesses include successful and failing callbacks.
//! Ownership is attested at the recursive boundary, not inferred from output.
use crate::support::{configure_execution, flux, TempDir};

#[test]
fn sequence_bind_has_complete_empty_reference_traces_on_success_and_failure() {
    for (source, reached) in [
        (
            include_str!("../fixtures/consummatio/sequence-bind-values.flx"),
            true,
        ),
        (
            include_str!("../fixtures/consummatio/sequence-bind-nested.flx"),
            true,
        ),
        (
            include_str!("../fixtures/consummatio/sequence-bind-actions.flx"),
            true,
        ),
        (
            include_str!("../fixtures/consummatio/sequence-bind-empty-factory-fault.flx"),
            false,
        ),
        (
            include_str!("../fixtures/consummatio/sequence-bind-first-fault.flx"),
            true,
        ),
        (
            include_str!("../fixtures/consummatio/sequence-bind-shape-fault.flx"),
            true,
        ),
    ] {
        let directory = TempDir::with_script("consummatio-sequence-bind", "main.flx", source);
        for optimize in [false, true] {
            let mut reference = flux();
            configure_execution(&mut reference, !optimize, &[]);
            let expected = reference
                .current_dir(directory.path())
                .args(["--backend", "hir", "main.flx"])
                .output()
                .unwrap();
            let sidecar = directory.join(if optimize {
                "optimized.jsonl"
            } else {
                "generic.jsonl"
            });
            let mut candidate = flux();
            configure_execution(&mut candidate, !optimize, &[]);
            let output = candidate
                .current_dir(directory.path())
                .args(["--backend", "vm", "main.flx"])
                .env("FLUX_BACKEND_AUDIT", &sidecar)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
                .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
                .output()
                .unwrap();
            assert_eq!(output.status.code(), expected.status.code(), "{source}");
            assert_eq!(output.stdout, expected.stdout, "{source}");
            assert_eq!(output.stderr, expected.stderr, "{source}");
            let raw = std::fs::read_to_string(sidecar).unwrap();
            assert_eq!(raw.lines().count(), 1);
            let row: serde_json::Value = serde_json::from_str(raw.trim()).unwrap();
            assert_eq!(row["backend"], "vm");
            assert!(row["vm_instructions"].as_u64().unwrap() > 0);
            for key in [
                "hir_eval_entries",
                "hir_fallback_entries",
                "hir_root_action_entries",
                "unsupported_entries",
                "reference_eval_entries",
                "reference_reentries_refused",
            ] {
                assert_eq!(row[key], 0, "{key}: {row}");
            }
            assert_eq!(row["reference_trace"]["complete"], true);
            assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
            if reached {
                assert!(row["paths"]["sequence_bind_owned"].as_u64().unwrap() > 0);
            }
        }
    }
}
