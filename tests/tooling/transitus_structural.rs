use super::support::{flux, TempDir};
use std::process::Output;

fn script(source: &str) -> TempDir {
    TempDir::with_script("transitus-structural", "test.flx", source)
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

const STRUCTURAL: &str = include_str!("../fixtures/transitus/structural.flx");

fn count(out: &Output, key: &str) -> usize {
    text(&out.stderr)
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find_map(|(name, value)| (name == key).then(|| value.parse().unwrap()))
        .unwrap_or_else(|| panic!("missing {key}: {}", text(&out.stderr)))
}

#[test]
fn closed_nested_records_and_tuples_run_as_verified_vm_projections() {
    let script = script(STRUCTURAL);
    let path = script.join("test.flx");
    for optimize in ["0", "1"] {
        let measure = |vm| {
            flux()
                .env("FLUX_REGISTRUM", vm)
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_EXECUTION_METRICS", "1")
                .env("FLUX_MACHINA_METRICS", "1")
                .arg("phases")
                .arg(&path)
                .output()
                .unwrap()
        };
        let hir = measure("0");
        let vm = measure("1");
        for result in [&hir, &vm] {
            assert!(result.status.success(), "{}", text(&result.stderr));
            assert_eq!(result.stdout, b"(19, 22, 24)\n24/5\n");
        }
        assert_eq!(count(&hir, "vm_structural_projections"), 0);
        assert_eq!(count(&vm, "vm_structural_projections"), 13);
        assert_eq!(count(&hir, "work_units"), count(&vm, "work_units"));
    }
}

#[test]
fn vm_structural_projections_preserve_first_fault_and_work_checkpoints() {
    let source = STRUCTURAL.replace("rank := 3z", "rank := 0z");
    let script = script(&source);
    let path = script.join("test.flx");
    for frontend in [&[][..], &["run-hir"][..]] {
        for optimize in ["0", "1"] {
            for work in [20, 32, 45, 60, 74, 91, 110, 100_000] {
                let run = |vm| {
                    flux()
                        .env("FLUX_REGISTRUM", vm)
                        .env("FLUX_OPTIMIZE", optimize)
                        .env("FLUX_MAX_WORK", work.to_string())
                        .args(frontend)
                        .arg(&path)
                        .output()
                        .unwrap()
                };
                let hir = run("0");
                let vm = run("1");
                assert_eq!(
                    (hir.status, &hir.stdout, &hir.stderr),
                    (vm.status, &vm.stdout, &vm.stderr)
                );
                assert!(!vm.status.success());
                if work == 100_000 {
                    assert!(text(&vm.stderr).contains("division by zero"));
                    assert_eq!(vm.stdout, b"(19, 22, 24)\n");
                }
            }
        }
    }
}
