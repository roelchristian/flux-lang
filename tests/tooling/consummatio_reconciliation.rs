use crate::support::{configure_execution, flux, TempDir};

#[test]
fn reconciliation_has_strict_vm_ownership_through_cli_profile_and_phases() {
    let source = include_str!("../../benchmarks/workloads/composite/reconciliation.flx");
    let golden =
        include_bytes!("../../benchmarks/workloads/composite/expected/reconciliation.stdout");
    let directory =
        TempDir::with_script("consummatio-reconciliation", "reconciliation.flx", source);

    for optimize in [false, true] {
        for route in ["cli", "profile", "phases"] {
            let sidecar = directory.join(format!("{route}-{optimize}.jsonl"));
            let run = |backend| {
                let mut command = flux();
                configure_execution(&mut command, !optimize, &[]);
                command
                    .current_dir(directory.path())
                    .args(["--backend", backend]);
                if route != "cli" {
                    command.arg(route);
                }
                if backend == "vm" {
                    command
                        .env("FLUX_BACKEND_AUDIT", &sidecar)
                        .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
                        .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256");
                }
                let output = command.arg("reconciliation.flx").output().unwrap();
                assert_eq!(
                    output.status.code(),
                    Some(0),
                    "{backend} {route}: {output:?}"
                );
                assert_eq!(output.stdout, golden, "{backend} {route}");
                output
            };
            let hir = run("hir");
            let vm = run("vm");
            if route == "profile" {
                let work = |output: std::process::Output| {
                    String::from_utf8(output.stderr)
                        .unwrap()
                        .lines()
                        .find_map(|line| line.strip_prefix("work_units\t"))
                        .unwrap()
                        .parse::<usize>()
                        .unwrap()
                };
                assert_eq!(work(hir), work(vm));
            }

            let raw = std::fs::read_to_string(sidecar).unwrap();
            assert_eq!(raw.lines().count(), 1);
            let row: serde_json::Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(row["route"], route);
            assert_eq!(row["backend"], "vm");
            assert!(row["vm_instructions"].as_u64().unwrap() > 0);
            for key in [
                "hir_eval_entries",
                "hir_fallback_entries",
                "hir_root_action_entries",
                "reference_eval_entries",
                "reference_reentries_refused",
                "unsupported_entries",
                "static_unsupported_entries",
                "runtime_unsupported_entries",
            ] {
                assert_eq!(row[key], 0, "{route} optimize={optimize}: {key}");
            }
            assert_eq!(row["reference_trace"]["complete"], true);
            assert_eq!(row["reference_trace"]["entries"], serde_json::json!([]));
            for (key, expected) in [
                ("join_published", 1),
                ("relational_kernel", 1),
                ("inclusive_scan_owned", 1),
                ("inclusive_scan_published", 1),
                ("inclusive_scan_callback_entered", 6),
                ("inclusive_scan_callback_returned", 6),
            ] {
                assert_eq!(
                    row["paths"][key], expected,
                    "{route} optimize={optimize}: {key}"
                );
            }
        }
    }
}
