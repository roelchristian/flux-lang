use crate::support::{configure_execution, flux, TempDir};
use std::fmt::Write;

#[test]
fn distinct_global_record_types_fit_the_verified_whole_type_pool() {
    let mut source = String::new();
    // Each distinct field label yields a distinct record type.
    for index in 0..=1024 {
        writeln!(source, "v{index} := .{{f{index} := {index}z}}").unwrap();
    }
    source.push_str("!^ =>\n    ! print (.f1024 v1024)\n");
    let directory = TempDir::with_script("consummatio-whole-types", "main.flx", &source);

    for generic in [false, true] {
        let sidecar = directory.join(format!("types-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"1024\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["hir_fallback_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
    }
}
