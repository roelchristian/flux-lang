//! Test-only single literal Finish collapse. A count is an omitted dispatcher
//! loop trip, not a throughput prediction or a virtual instruction removed.
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Steps {
    attempted: usize,
    completed: usize,
}
thread_local! {
    static ACTIVE: Cell<Option<Steps>> = const { Cell::new(None) };
}

pub(super) fn enabled() -> bool {
    ACTIVE.get().is_some()
}

pub(super) fn attempt() {
    update(|steps| steps.attempted += 1);
}

pub(super) fn complete() {
    update(|steps| steps.completed += 1);
}

fn update(change: impl FnOnce(&mut Steps)) {
    let mut steps = ACTIVE.get().expect("scoped literal Finish experiment");
    change(&mut steps);
    ACTIVE.set(Some(steps));
}

fn trial<T>(run: impl FnOnce() -> T) -> (T, Steps) {
    struct Restore(Option<Steps>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.set(self.0);
        }
    }
    let _restore = Restore(ACTIVE.replace(Some(Steps::default())));
    let result = run();
    (
        result,
        ACTIVE.take().expect("scoped literal Finish experiment"),
    )
}

use super::{opcode_pairs, with_registrum};
use crate::{
    hir_eval::{cancellation::during_poll_countdown, resources::WORK_LIMIT, wide},
    semantic::{prepare, Mode, Prepared},
    CancellationToken, Error, RuntimeOptions,
};

const SCRIPT: &str =
    "poly(x:z):z := + (* x x) (* 3z x)\n!^ =>\n    ! print \"before\"\n    ! print poly 7z\n";
const BRANCH: &str =
    "pick(x:z):z := ? =>\n    = x 0z : 7\n    _ : 256\n!^ =>\n    ! print pick 0z\n";

fn program_with<T>(source: &str, run: impl FnOnce(Prepared<'_>) -> T) -> T {
    let parsed = crate::parser::parse(source).unwrap();
    run(prepare(&parsed, Mode::Script).unwrap())
}

type RunReport = Result<(u8, usize, usize), Error>;

fn measured(checked: &Prepared<'_>, vm: bool, options: RuntimeOptions) -> (Vec<u8>, RunReport) {
    with_registrum(vm, || {
        let mut stdout = Vec::new();
        let outcome = checked
            .run_with_host_execution_metrics(
                &mut crate::FsInput,
                &mut std::io::empty(),
                &[],
                &mut stdout,
                options,
                true,
            )
            .map(|(exit, metrics, numerical)| {
                (
                    exit.status,
                    numerical.unwrap().work_units,
                    metrics.scalar_vm_instructions,
                )
            });
        (stdout, outcome)
    })
}

fn check_semantics(vm: &(Vec<u8>, RunReport), hir: (Vec<u8>, RunReport)) {
    assert_eq!(vm.0, hir.0);
    assert_eq!(
        vm.1.as_ref().map(|&(status, work, _)| (status, work)),
        hir.1.as_ref().map(|&(status, work, _)| (status, work))
    );
}

#[test]
fn leaf_trial_preserves_logical_work_control_flow_and_dispatch_telemetry() {
    for optimize in [false, true] {
        let base = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        program_with(SCRIPT, |checked| {
            let (baseline, unfused_pairs) = opcode_pairs::survey(|| measured(&checked, true, base));
            let ((merged, merged_pairs), steps) =
                trial(|| opcode_pairs::survey(|| measured(&checked, true, base)));
            assert_eq!(merged_pairs, unfused_pairs);
            assert_eq!(merged, baseline);
            assert_eq!(merged.0, b"before\n70\n");
            let &(status, work, logical_dispatches) = merged.1.as_ref().unwrap();
            assert_eq!(status, 0);
            assert!(logical_dispatches > 1);
            assert_eq!(
                steps,
                Steps {
                    attempted: 1,
                    completed: 1
                }
            );
            check_semantics(&merged, measured(&checked, false, base));
            println!(
                "leaf-trial-v1\t{optimize}\t{work}\t{logical_dispatches}\t{}\t{}",
                steps.attempted, steps.completed
            );

            for cap in 1..=work {
                let mut options = base;
                options.resources.max_work = cap;
                let (merged, _) = trial(|| measured(&checked, true, options));
                assert_eq!(merged, measured(&checked, true, options), "work cap {cap}");
                check_semantics(&merged, measured(&checked, false, options));
                if cap < work {
                    assert!(merged.1.unwrap_err().message.ends_with(WORK_LIMIT));
                }
            }
        });
        program_with(BRANCH, |checked| {
            let mut options = base;
            options.resources.max_exact_bits = 8;
            let (merged, evidence) = trial(|| measured(&checked, true, options));
            assert_eq!(merged, measured(&checked, true, options));
            check_semantics(&merged, measured(&checked, false, options));
            assert_eq!(merged.0, b"7\n");
            assert_eq!(merged.1.unwrap().0, 0);
            // Predicate literal 0z and selected 7, but not the untaken 256.
            assert_eq!(
                evidence,
                Steps {
                    attempted: 2,
                    completed: 2
                }
            );
        });
    }
}

#[test]
fn leaf_trial_distinguishes_literal_failure_from_the_original_finish_guard() {
    for optimize in [false, true] {
        for (literal, finish_attempt) in [("256z", 0), ("256", 1)] {
            let source = format!(
                "reject(x:z):z := {literal}\n!^ =>\n    ! print \"before\"\n    ! print reject 0z\n"
            );
            program_with(&source, |checked| {
                let mut options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                options.resources.max_exact_bits = 8;
                let (merged, steps) = trial(|| measured(&checked, true, options));
                assert_eq!(merged, measured(&checked, true, options));
                check_semantics(&merged, measured(&checked, false, options));
                let failure = merged.1.unwrap_err();
                assert_eq!(merged.0, b"before\n");
                assert!(failure.message.ends_with(wide::RESOURCE));
                let span = failure.structured().unwrap().primary;
                assert_eq!(&source[span.start..span.end], literal);
                assert_eq!(
                    steps,
                    Steps {
                        attempted: finish_attempt,
                        completed: 0
                    }
                );
            });
        }
    }
}

#[test]
fn leaf_trial_matches_every_controlled_poll_until_success() {
    program_with(SCRIPT, |checked| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run = |vm, cutoff| {
                with_registrum(vm, || {
                    let token = CancellationToken::new();
                    let mut output = Vec::new();
                    let result = during_poll_countdown(cutoff, || {
                        checked.run_with_host_cancellation(
                            &mut crate::FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                            &token,
                        )
                    });
                    (output, result.map(|exit| exit.status))
                })
            };
            let mut finished = false;
            for cutoff in 0..256 {
                let (merged, evidence) = trial(|| run(true, cutoff));
                assert_eq!(merged, run(true, cutoff), "VM poll {cutoff}");
                assert_eq!(merged, run(false, cutoff), "HIR poll {cutoff}");
                if let Ok(status) = merged.1 {
                    assert_eq!(status, 0);
                    assert_eq!(merged.0, b"before\n70\n");
                    assert_eq!(
                        evidence,
                        Steps {
                            attempted: 1,
                            completed: 1
                        }
                    );
                    println!("leaf-trial-polls-v1\t{optimize}\t{cutoff}");
                    finished = true;
                    break;
                }
                assert_eq!(merged.1.unwrap_err().message, "R0001: execution cancelled");
                if cutoff == 0 {
                    assert_eq!(evidence, Steps::default());
                }
            }
            assert!(
                finished,
                "must exhaust the fixture's complete poll sequence"
            );
        }
    });
}
