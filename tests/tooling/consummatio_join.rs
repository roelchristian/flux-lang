//! General keyed joins attest their actual VM callbacks and retain an empty
//! recursive-reference trace on both successful and failing executions.
use crate::support::{configure_execution, flux, TempDir};

#[test]
fn general_equijoin_has_complete_empty_reference_traces_and_exact_effects() {
    for (source, reached) in [
        (
            include_str!("../fixtures/consummatio/join-variants.flx"),
            true,
        ),
        (
            include_str!("../fixtures/consummatio/join-callable-forms.flx"),
            true,
        ),
        (
            include_str!("../fixtures/consummatio/join-record-equivalence.flx"),
            true,
        ),
        (
            include_str!("../fixtures/consummatio/join-record-declarations.flx"),
            true,
        ),
        (
            include_str!("../fixtures/consummatio/join-key-failure.flx"),
            true,
        ),
        (
            include_str!("../fixtures/consummatio/join-factory-failure.flx"),
            false,
        ),
        (
            include_str!("../fixtures/consummatio/join-output-limit.flx"),
            true,
        ),
        (
            include_str!("../fixtures/consummatio/join-shape-failure.flx"),
            true,
        ),
        (include_str!("../fixtures/consummatio/asof-joins.flx"), true),
    ] {
        let directory = TempDir::with_script("consummatio-general-join", "main.flx", source);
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
                "ordinary.jsonl"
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
            assert!(row["vm_instructions"].as_u64().unwrap() > 0);
            if reached {
                assert!(row["paths"]["join_owned"].as_u64().unwrap() > 0);
            }
        }
    }
}
