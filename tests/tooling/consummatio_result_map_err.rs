use crate::support::{configure_execution, flux, TempDir};

#[test]
fn result_error_map_runs_only_the_failure_callback() {
    let directory = TempDir::with_script(
        "consummatio-result-map-err",
        "main.flx",
        "<< res\nconvert(x:z):z := + x 1z\nok : z ^ z := ^1 5z\nfailed : z ^ z := ^0 7z\n!^ =>\n    ! print (res.maperr &convert ok)\n    ! print (res.maperr &convert failed)\n",
    );
    let golden = b"ok 5\nerr 8\n";

    for generic in [false, true] {
        let sidecar = directory.join(format!("map-err-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "profile", "main.flx"])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, golden);
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["hir_fallback_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert_eq!(row["paths"]["sequence_map_published"], 2);
        assert_eq!(row["paths"]["native_callback"], 1);

        #[cfg(not(feature = "vm-only-qualification"))]
        {
            let mut command = flux();
            configure_execution(&mut command, generic, &[]);
            let hir = command
                .current_dir(directory.path())
                .args(["--backend", "hir", "profile", "main.flx"])
                .output()
                .unwrap();
            assert!(hir.status.success(), "{hir:?}");
            assert_eq!(hir.stdout, output.stdout);
            let work = |stderr: Vec<u8>| {
                String::from_utf8(stderr)
                    .unwrap()
                    .lines()
                    .find_map(|line| line.strip_prefix("work_units\t"))
                    .unwrap()
                    .to_owned()
            };
            assert_eq!(work(hir.stderr), work(output.stderr));
        }
    }
}

#[test]
fn result_error_map_accepts_a_checked_nominal_constructor_callback() {
    let directory = TempDir::with_script(
        "consummatio-constructor-callback",
        "main.flx",
        "<< res\nfailure[~e] ::\n    | converted ~e\n\noriginal : z ^ s := ^0 \"problem\"\n!^ =>\n    ! print (res.maperr &converted original)\n",
    );

    for generic in [false, true] {
        let sidecar = directory.join(format!("constructor-{generic}.jsonl"));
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
        assert_eq!(output.stdout, b"err converted problem\n");
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["hir_fallback_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
    }
}

#[test]
fn canonical_finalization_uses_only_verified_vm_execution() {
    let directory = TempDir::with_script("consummatio-finalization", "marker", "");
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/benchmarks/qualification/transitus/finalization.flx",
    );
    let golden = concat!(
        "suspended\nwork\ncleanup\nok 19\nwork\ncleanup\n",
        "err primary_failed primary\nwork\ncleanup\nerr cleanup_failed 11\n",
        "work\ncleanup\nerr both_failed primary err 11\n",
        "work\ncleanup\nerr both_failed primary err 11\n",
    );

    for generic in [false, true] {
        let sidecar = directory.join(format!("finalization-{generic}.jsonl"));
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .args(["--backend", "vm", "profile", script])
            .env("FLUX_BACKEND_AUDIT", &sidecar)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
            .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, golden.as_bytes());
        let row: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
        assert_eq!(row["unsupported_entries"], 0);
        assert_eq!(row["hir_fallback_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 0);
        assert_eq!(row["reference_trace"]["complete"], true);
        assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
        assert!(row["paths"]["sequence_map_published"].as_u64().unwrap() > 0);
        assert!(row["paths"]["suspend"].as_u64().unwrap() > 0);

        #[cfg(not(feature = "vm-only-qualification"))]
        {
            let mut command = flux();
            configure_execution(&mut command, generic, &[]);
            let hir = command
                .args(["--backend", "hir", "profile", script])
                .output()
                .unwrap();
            assert!(hir.status.success(), "{hir:?}");
            assert_eq!(hir.stdout, output.stdout);
            let work = |stderr: Vec<u8>| {
                String::from_utf8(stderr)
                    .unwrap()
                    .lines()
                    .find_map(|line| line.strip_prefix("work_units\t"))
                    .unwrap()
                    .to_owned()
            };
            assert_eq!(work(hir.stderr), work(output.stderr));
        }
    }
}
