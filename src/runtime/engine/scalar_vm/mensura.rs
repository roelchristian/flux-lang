//! A test-only tripwire at the actual recursive evaluator boundary, not at
//! the later HIR dispatch counter. The surrounding host still uses HIR.
use super::{constructio::watch, with_registrum};
use crate::{
    hir::Span, hir_eval::cancellation::during_poll_countdown, parser, semantic, CancellationToken,
    Error, FsInput, RuntimeOptions,
};
use std::cell::Cell;

thread_local! {
    static LAST_RETURN: Cell<Option<usize>> = const { Cell::new(None) };
    static LAST_INPUT: Cell<Option<usize>> = const { Cell::new(None) };
}

pub(super) fn return_attempt(span: Span) {
    if watch::forbidden() {
        LAST_RETURN.set(Some(span.start));
    }
}

pub(super) fn input_attempt(span: Span) {
    if watch::forbidden() {
        LAST_INPUT.set(Some(span.start));
    }
}

pub(super) fn observing_shape_attempts<T>(run: impl FnOnce() -> T) -> (T, [Option<usize>; 2]) {
    LAST_INPUT.set(None);
    LAST_RETURN.set(None);
    let result = run();
    (result, [LAST_INPUT.take(), LAST_RETURN.take()])
}

const SOURCE: &str = include_str!("../../../../tests/fixtures/transitus/mensura.flx");

#[test]
fn mensura_v_vm_owns_tail_and_non_tail_shape_returns_inside_enrolled_bodies() {
    let syntax = parser::parse(SOURCE).unwrap();
    let plan = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm, max_work| {
            let mut output = Vec::new();
            let result = with_registrum(vm, || {
                watch::during(|| {
                    let mut options = RuntimeOptions {
                        optimize,
                        ..RuntimeOptions::default()
                    };
                    options.resources.max_work = max_work;
                    plan.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        options,
                        true,
                    )
                })
            });
            (result, output)
        };
        let (reference, expected) = run(false, 10_000);
        let (reference, ref_counters, ref_work) = reference.unwrap();
        let (actual, output) = run(true, 10_000);
        let (actual, vm_counters, vm_work) = actual.unwrap();
        assert_eq!(reference.status, 0);
        assert_eq!(actual.status, 0);
        assert_eq!(output, expected);
        assert_eq!(output, b"[1 2 3 4 5 6]\n[1 2 3 4 5 6]\n");
        assert_eq!(ref_counters.vm_shape_calls, 0);
        assert_eq!(ref_counters.vm_shape_returns, 0);
        assert_eq!(vm_counters.vm_shape_calls, 3);
        assert_eq!(vm_counters.vm_shape_returns, 3);
        assert_eq!(vm_counters.vm_tail_transfers, 2);
        assert_eq!(vm_counters.vm_startup_initializer_publications, 1);
        assert_eq!(vm_counters.vm_image_entries, 3); // initializer plus the two body entries
        let work = ref_work.unwrap().work_units;
        assert_eq!(vm_work.unwrap().work_units, work);
        for budget in 1..work {
            let (reference, expected) = run(false, budget);
            let (actual, output) = run(true, budget);
            assert_eq!(
                reference.unwrap_err(),
                actual.unwrap_err(),
                "budget {budget}"
            );
            assert_eq!(output, expected, "budget {budget}");
        }
    }
}

#[test]
fn mensura_v_vm_rejects_frame_mismatch_at_inner_authored_shape_return() {
    let source = SOURCE.replace("outer matrix [1n 2n]", "outer matrix [2n 1n]");
    let syntax = parser::parse(&source).unwrap();
    let plan = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| -> (Error, Vec<u8>, Option<usize>) {
            LAST_RETURN.set(None);
            let mut output = Vec::new();
            let error = with_registrum(vm, || {
                watch::during(|| {
                    plan.run_with_host_options(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                })
            })
            .unwrap_err();
            (error, output, LAST_RETURN.get())
        };
        let (reference, expected, no_attempt) = run(false);
        let (actual, output, attempted) = run(true);
        assert_eq!(no_attempt, None);
        assert_eq!(actual, reference);
        assert_eq!(output, expected);
        assert_eq!(attempted, Some(reference.start));
        assert_eq!(
            reference.message,
            "R0001: array result frame axis 1 dimension mismatch: expected 2, got 3"
        );
        assert_eq!(reference.start, source.find("leaf a p").unwrap());
        assert!(output.is_empty());
    }
}

#[test]
fn mensura_v_vm_polls_at_the_same_nested_shape_return_sites() {
    let syntax = parser::parse(SOURCE).unwrap();
    let plan = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    let inner = SOURCE.find("leaf a p").unwrap();
    let outer = SOURCE.find("middle a p").unwrap();
    for optimize in [false, true] {
        let run = |vm, index| {
            LAST_RETURN.set(None);
            let mut output = Vec::new();
            let result = with_registrum(vm, || {
                watch::during(|| {
                    during_poll_countdown(index, || {
                        plan.run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            &CancellationToken::new(),
                        )
                    })
                })
            });
            (result.map(|exit| exit.status), output, LAST_RETURN.get())
        };
        let mut guards = [false; 2];
        let mut completed = false;
        for index in 0..512 {
            let (reference, expected, _) = run(false, index);
            let (actual, output, attempted) = run(true, index);
            assert_eq!(actual, reference, "poll {index}");
            assert_eq!(output, expected, "poll {index}");
            let Err(error) = actual else {
                completed = true;
                break;
            };
            assert_eq!(error.message, "R0001: execution cancelled");
            if attempted == Some(error.start) {
                if error.start == inner {
                    guards[0] = true;
                }
                if error.start == outer {
                    guards[1] = true;
                }
            }
        }
        assert!(completed);
        assert_eq!(
            guards,
            [true, true],
            "missed cancellation on a VM return guard"
        );
    }
}

#[test]
fn mensura_v_vm_checks_input_only_shape_at_saturation() {
    const INPUT: &str = r#"required(a: array[z | 2]): z := 9z
route(a: array[z]): z := required a
!^ =>
    ! print (route (form [2n] [1z 2z]))
    ! print (route (form [3n] [1z 2z 3z]))
"#;
    let syntax = parser::parse(INPUT).unwrap();
    let plan = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            LAST_INPUT.set(None);
            let mut output = Vec::new();
            let error = with_registrum(vm, || {
                watch::during(|| {
                    plan.run_with_host_options(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                })
            })
            .unwrap_err();
            (error, output, LAST_INPUT.get())
        };
        let (reference, expected, reference_attempt) = run(false);
        let (actual, output, attempt) = run(true);
        assert_eq!(actual, reference);
        assert_eq!(output, expected);
        assert_eq!(output, b"9\n");
        assert_eq!(reference_attempt, None);
        assert_eq!(attempt, Some(actual.start));
        assert_eq!(actual.start, INPUT.find("required a").unwrap());
        assert_eq!(
            actual.message,
            "R0001: array argument 1 axis 1 dimension mismatch: expected 2, got 3"
        );
    }
}

#[test]
fn mensura_v_shaped_block_return_keeps_escaping_capture_and_original_caller_scope() {
    const JOIN: &str = r#"<< arr
leaf(a: array[z | ~f...], p:[n]): array[z | ~f...] := arr.axes p a
mixed(a: array[z], p:[n], x:z): (z -> z, [z]) := =>
    f := \y -> + x y
    guarded := =>
        token := x
        leaf a p
    (f, arr.ravel guarded)
matrix := form [2n 3n] [1z 2z 3z 4z 5z 6z]
!^ =>
    pair := mixed matrix [1n 2n] 10z
    ! print (@ (.1 pair) 2z, .2 pair)
"#;
    let syntax = parser::parse(JOIN).unwrap();
    let plan = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    // Unlike the inner named call, this outer callable would have a shape
    // contract and an escaping function result. Keep that edge on HIR.
    let unsupported = JOIN.replace("mixed(a: array[z]", "mixed(a: array[z | ~f...]");
    let unsupported = parser::parse(&unsupported).unwrap();
    let unsupported = semantic::prepare(&unsupported, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |plan: &semantic::Prepared<'_>, vm| {
            let mut output = Vec::new();
            let (_, metrics, numerical) = with_registrum(vm, || {
                watch::during(|| {
                    plan.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                        true,
                    )
                })
            })
            .unwrap();
            (output, metrics, numerical.unwrap().work_units)
        };
        let (expected, _, expected_work) = run(&plan, false);
        let (output, actual, work) = run(&plan, true);
        assert_eq!(output, b"(12, [1 2 3 4 5 6])\n");
        assert_eq!(output, expected);
        assert_eq!(work, expected_work);
        assert_eq!(actual.vm_shape_calls, 1);
        assert_eq!(actual.vm_shape_returns, 1);
        assert_eq!(actual.vm_closure_constructions, 1);
        assert_eq!(actual.vm_ordinary_blocks, 2);

        let (reference, _, work) = run(&unsupported, false);
        let (output, declined, vm_work) = run(&unsupported, true);
        assert_eq!(output, reference);
        assert_eq!(vm_work, work);
        assert!(declined.hir_fallback_dispatches > 0);
        assert_eq!(declined.vm_shape_calls, 0);
        assert_eq!(declined.vm_shape_returns, 0);
    }
}
