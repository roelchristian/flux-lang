//! Strict VM parity on the symbolic table/query coverage cases from d717d0a.
use crate::support::{configure_execution, flux, TempDir};

struct Case {
    name: &'static str,
    stdout: &'static str,
    unwrap_at: Option<(u32, u32)>,
}

impl Case {
    const fn success(name: &'static str, stdout: &'static str) -> Self {
        Self {
            name,
            stdout,
            unwrap_at: None,
        }
    }

    const fn unwrap_fault(name: &'static str, stdout: &'static str, at: (u32, u32)) -> Self {
        Self {
            name,
            stdout,
            unwrap_at: Some(at),
        }
    }
}

const CASES: &[Case] = &[
    Case::success(
        "absent-table-operand",
        "before\n[(tag, s) (cell, ?~t2)]\nafter\n",
    ),
    Case::success(
        "first-class-query-bundle-escape",
        "before\n([3 2 1], [3 2 1])\n(<function>, 1b, <query>)\nafter\n",
    ),
    Case::success(
        "first-class-query-tuple-escape",
        "before\n(<function>, <function>, <query>)\n#[{count := 1; group := 3}]\n",
    ),
    Case::success(
        "first-class-symbolic-table-escape",
        "before\n([(id, z) (ghost, ??~t0) (tag, s)], 1)\nafter\n",
    ),
    Case::unwrap_fault(
        "live-symbolic-select-payload",
        "before\n",
        (5, 25),
    ),
    Case::success(
        "nested-result-column-entry",
        "before\n[(id, z) (x, ?~t1)]\n",
    ),
    Case::success(
        "nested-result-column-initializer",
        "before\n2\n",
    ),
    Case::success(
        "opaque-live-symbolic-reshape",
        "before\n#[{id := 3; ghost := ?0}]\nafter\n",
    ),
    Case::success(
        "opaque-query-materialization",
        "before\n[(id, z) (ghost, ?~t0) (tag, s)]\n([(id, z) (ghost, ?~t0) (tag, s)], 1)\nafter\n",
    ),
    Case::success(
        "opaque-symbolic-reshape",
        "before\n[(item, ?~t1) (label, s)]\nafter\n",
    ),
    Case::unwrap_fault(
        "projected-symbolic-cell",
        "before\n[(tag, s) (cell, ~t0)]\n",
        (8, 13),
    ),
    Case::success(
        "retained-symbolic-table-reader-prefix",
        "before\n(0, 1)\nafter\n",
    ),
    Case::success(
        "returned-extension-projection",
        "before\n([(memo, s) (id, z) (column, ~t3)], 0)\n#[]\nselected\n[]\nafter\n",
    ),
    Case::unwrap_fault(
        "symbolic-formal-cell",
        "before\n",
        (5, 14),
    ),
    Case::success(
        "symbolic-query-curried-summary",
        "before\n#[{id := 3; count := 2}]\nafter\n",
    ),
    Case::success(
        "symbolic-query-filter-projection-provider",
        "before\n[2]\n",
    ),
    Case::unwrap_fault(
        "symbolic-query-join-key-payload",
        "before\n",
        (4, 46),
    ),
    Case::success(
        "symbolic-query-local-run-provider",
        "before\n[(tag, s) (hole, ?~t0) (id, z)]\n",
    ),
    Case::success(
        "symbolic-query-named-re-source-cycle",
        "before\n[(id, z) (hole, ?~t0)]\nafter\n",
    ),
    Case::unwrap_fault(
        "symbolic-query-nominal-payload-reader",
        "before\n",
        (32, 20),
    ),
    Case::success(
        "symbolic-query-returned-sort-block-escape",
        "before\n([3 2 1], [1 2 3])\n<function>\nafter\n",
    ),
    Case::success(
        "symbolic-query-returned-sort-mixed-escape",
        "before\n([(id, z) (hole, ?n)], [1 2 3])\n([3 2 1], [1 2 3])\n([(id, z) (hole, ?s)], [1 2], [?0 ?1 two])\n<function>\nafter\n",
    ),
    Case::success(
        "symbolic-query-returned-sort-prefix",
        "before\n([3 2 1], [1 2 3])\n<function>\nafter\n",
    ),
    Case::success(
        "symbolic-query-run-formal-provider",
        "before\n[(tag, s) (hole, ?~t0) (id, z)]\nafter\n",
    ),
    Case::success(
        "symbolic-query-run-plan-suppliers",
        "before\n([(tag, s) (hole, ?~t0) (id, z)], [(tag, s) (hole, ?~t0) (id, z)])\nafter\n",
    ),
    Case::success(
        "symbolic-query-run-table-escape",
        "before\n[(tag, s) (hole, ?~t0) (id, z)]\nafter\n",
    ),
    Case::success(
        "symbolic-query-window-column",
        "before\n#[({ghost := ?0; id := 3}, 1)]\nafter\n",
    ),
    Case::success(
        "symbolic-table-reader-argument",
        "before\n(0, 1)\nafter\n",
    ),
    Case::success(
        "symbolic-table-reader-bundle",
        "before\n(0, 1)\nafter\n",
    ),
    Case::success(
        "symbolic-table-reader-closure-result",
        "before\n7\nafter\n",
    ),
];

#[test]
fn vm_only_qualification_symbolic_tables_and_queries_match_hir() {
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/consummatio");
    for case in CASES {
        let original = fixtures.join(format!("unowned-{}.flx", case.name));
        let mut source = std::fs::read_to_string(original).unwrap();
        if case.name == "nested-result-column-initializer" {
            source.push_str("!^ =>\n    ! print \"before\"\n    ! print collection\n");
        }
        let directory = TempDir::with_script(case.name, "case.flx", &source);
        let check = flux()
            .current_dir(directory.path())
            .args(["check", "case.flx"])
            .output()
            .unwrap();
        assert!(check.status.success(), "{}: {check:?}", case.name);

        for optimize in [false, true] {
            let mut vm = flux();
            configure_execution(&mut vm, !optimize, &[]);
            let label = format!("{}, optimize={optimize}", case.name);
            #[cfg(feature = "backend-audit")]
            let sidecar = directory.join(format!("audit-{optimize}.jsonl"));
            #[cfg(feature = "backend-audit")]
            vm.env("FLUX_BACKEND_AUDIT", &sidecar)
                .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict")
                .env("FLUX_BACKEND_AUDIT_TRACE_LIMIT", "256");

            let vm = vm
                .current_dir(directory.path())
                .args(["--backend", "vm", "case.flx"])
                .output()
                .unwrap();
            assert_eq!(vm.stdout, case.stdout.as_bytes(), "{label}: {vm:?}");
            if let Some((line, column)) = case.unwrap_at {
                let stderr = String::from_utf8_lossy(&vm.stderr);
                assert_eq!(vm.status.code(), Some(1), "{label}: {stderr}");
                assert!(
                    stderr
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .ends_with(&format!(
                            "case.flx:{line}:{column}: R0001: cannot unwrap ?0"
                        )),
                    "{label}: {stderr}"
                );
            } else {
                assert_eq!(vm.status.code(), Some(0), "{label}: {vm:?}");
                assert!(vm.stderr.is_empty(), "{label}: {vm:?}");
            }

            #[cfg(not(feature = "vm-only-qualification"))]
            {
                let mut hir = flux();
                configure_execution(&mut hir, !optimize, &[]);
                let hir = hir
                    .current_dir(directory.path())
                    .args(["--backend", "hir", "case.flx"])
                    .output()
                    .unwrap();
                assert_eq!(
                    (vm.status, vm.stdout, vm.stderr),
                    (hir.status, hir.stdout, hir.stderr),
                    "{label}"
                );
            }
            #[cfg(feature = "backend-audit")]
            {
                let row: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(sidecar).unwrap()).unwrap();
                assert_eq!(row["backend"], "vm", "{label}: {row}");
                assert!(
                    row["vm_instructions"].as_u64().unwrap() > 0,
                    "{label}: {row}"
                );
                for counter in [
                    "hir_eval_entries",
                    "hir_fallback_entries",
                    "hir_root_action_entries",
                    "reference_eval_entries",
                    "reference_reentries_refused",
                    "unsupported_entries",
                ] {
                    assert_eq!(row[counter], 0, "{label}: {counter}: {row}");
                }
                assert_eq!(row["reference_trace"]["complete"], true, "{label}: {row}");
                assert_eq!(
                    row["reference_trace"]["entries"],
                    serde_json::json!([]),
                    "{label}: {row}"
                );
                if let Some(count) = match case.name {
                    "nested-result-column-initializer" => Some(3),
                    "retained-symbolic-table-reader-prefix" => Some(1),
                    _ => None,
                } {
                    for stage in [
                        "initializers_entered",
                        "initializers_returned",
                        "initializers_published",
                    ] {
                        assert_eq!(row["startup"][stage], count, "{label}: {stage}: {row}");
                    }
                }
            }
        }
    }
}
