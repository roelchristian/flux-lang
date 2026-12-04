use super::{constructio::watch, with_registrum};
use crate::{parser::parse, semantic, FsInput, ResourcePolicy, RuntimeOptions};
use std::cell::Cell;

thread_local! {
    static REPLAYS: Cell<Option<usize>> = const { Cell::new(None) };
}

pub(super) fn record_replay() {
    REPLAYS.set(REPLAYS.get().map(|n| n + 1));
}

fn count_replays<T>(run: impl FnOnce() -> T) -> (T, usize) {
    struct Reset(Option<usize>);
    impl Drop for Reset {
        fn drop(&mut self) {
            REPLAYS.set(self.0);
        }
    }
    let _reset = Reset(REPLAYS.replace(Some(0)));
    let result = run();
    (result, REPLAYS.get().unwrap())
}

#[test]
fn vm_ready_packed_commits_an_actual_verified_body_and_preserves_fuel() {
    let source = r#"compare(a:array[r], b:array[r]):array[b] := <= (-: a) b
left := form [2n] [1r -5r]
right := form [2n] [0r 4r]
!^ =>
    ! print compare left right
"#;
    let syntax = parse(source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm, resources| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let result = prepared.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            resources,
                        },
                        true,
                    );
                    (result, output)
                })
            })
        };
        let resource = ResourcePolicy::default();
        let (reference, expected) = run(false, resource);
        let (_, _, reference_metrics) = reference.unwrap();
        let work = reference_metrics.unwrap().work_units;
        let (candidate, output) = run(true, resource);
        let (_, counts, numerical) = candidate.unwrap();
        let numerical = numerical.unwrap();
        assert_eq!(output, expected);
        assert_eq!(output, b"array [2] [1b 0b]\n");
        assert_eq!(numerical.work_units, work);
        assert_eq!(counts.vm_startup_initializer_publications, 2);
        assert_eq!(counts.vm_image_entries, 3); // two dense producers and one packed body
        assert_eq!(counts.vm_ready_packed_commits, usize::from(optimize));
        assert_eq!(counts.vm_ready_packed_replays, 0);
        // Both policies now dispatch the two eager dense constructors.
        assert_eq!(counts.nucleus_array_calls, if optimize { 2 } else { 4 });
        assert_eq!(numerical.fused_output_cells, if optimize { 2 } else { 0 });
        for max_work in 1..work {
            let limited = ResourcePolicy {
                max_work,
                ..resource
            };
            let (reference, expected) = run(false, limited);
            let (candidate, output) = run(true, limited);
            assert_eq!(candidate.err(), reference.err(), "work = {max_work}");
            assert_eq!(output, expected, "work = {max_work}");
        }
    }
}

#[test]
fn vm_ready_packed_replays_the_verified_body_without_hir_on_first_fault() {
    let source = r#"fault(a:array[r], b:array[r], c:array[r]):array[r] := + (+ a b) (/ b c)
left := form [2n] [1r 1.7976931348623157e308r]
right := form [2n] [1.7976931348623157e308r 1.7976931348623157e308r]
divisor := form [2n] [0r 1r]
!^ =>
    ! print "before"
    ! print fault left right divisor
    ! print "unreachable"
"#;
    let syntax = parse(source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            count_replays(|| {
                with_registrum(vm, || {
                    watch::during(|| {
                        let mut output = Vec::new();
                        let error = prepared
                            .run_with_host_options(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                RuntimeOptions {
                                    optimize,
                                    ..RuntimeOptions::default()
                                },
                            )
                            .unwrap_err();
                        assert_eq!(output, b"before\n");
                        error
                    })
                })
            })
        };
        let (reference, ref_count) = run(false);
        let (candidate, count) = run(true);
        assert_eq!(ref_count, 0);
        assert_eq!(count, usize::from(optimize));
        assert_eq!(candidate, reference);
        let span = candidate.structured().unwrap().primary;
        assert_eq!(&source[span.start..span.end], "(+ a b)");
        assert!(candidate.message.contains("nonfinite real result"));
    }
}

#[test]
fn vm_ready_packed_preserves_checked_cancellation_checkpoints() {
    use crate::hir_eval::cancellation::during_poll_countdown;
    let source = r#"compare(a:array[r], b:array[r]):array[b] := <= (-: a) b
left := form [2n] [1r -5r]
right := form [2n] [0r 4r]
!^ =>
    ! print "before"
    ! print compare left right
"#;
    let syntax = parse(source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm, cutoff| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let result = during_poll_countdown(cutoff, || {
                        prepared.run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            &crate::CancellationToken::new(),
                        )
                    })
                    .map(|status| status.status);
                    (result, output)
                })
            })
        };
        let mut reached_success = false;
        for cutoff in 0..256 {
            let reference = run(false, cutoff);
            assert_eq!(
                run(true, cutoff),
                reference,
                "poll {cutoff}; optimize = {optimize}"
            );
            if reference.0.is_ok() {
                reached_success = true;
                break;
            }
        }
        assert!(reached_success);
    }
}

#[test]
fn ready_packed_finishes_inside_the_same_query_stream_and_fold_machine() {
    let syntax = parse(include_str!(
        "../../../../benchmarks/nucleus_ii/ready-in-query.flx"
    ))
    .unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let (exit, counts, work) = prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..Default::default()
                            },
                            true,
                        )
                        .unwrap();
                    assert_eq!(exit.status, 0);
                    assert_eq!(output, b"before\n[{id := 1}]\nafter\n");
                    assert_eq!(
                        counts.vm_startup_initializer_publications,
                        if vm { 3 } else { 0 }
                    );
                    assert_eq!(counts.vm_image_entries, if vm { 4 } else { 0 });
                    if vm {
                        assert_eq!(counts.vm_owned_query_materialize, 1);
                        assert_eq!(counts.vm_query_callback_entries, 1);
                        assert_eq!(counts.vm_query_callback_returns, 1);
                        assert_eq!(counts.vm_query_publications, 1);
                        assert_eq!(counts.vm_owned_stream_collects, 1);
                        assert_eq!(counts.vm_stream_callback_entries, 2);
                        assert_eq!(counts.vm_stream_callback_returns, 2);
                        assert_eq!(counts.vm_stream_publications, 1);
                        assert_eq!(counts.vm_seeded_fold_publications, 1);
                        assert_eq!(counts.vm_ready_packed_commits, usize::from(optimize));
                        assert_eq!(counts.vm_ready_packed_replays, 0);
                        assert_eq!(counts.nucleus_array_calls, if optimize { 5 } else { 7 });
                    }
                    work.unwrap().work_units
                })
            })
        };
        assert_eq!(run(true), run(false));
    }
}

#[test]
fn staged_opaque_input_stays_on_reference_and_executes_once() {
    let source = include_str!("../../../../benchmarks/nucleus_ii/staged-once.flx");
    let syntax = parse(source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let (exit, counts, work) = prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..Default::default()
                            },
                            true,
                        )
                        .unwrap();
                    assert_eq!(exit.status, 0);
                    assert_eq!(output, b"staged input\narray [3 2] [0 -0 -1 -3 2 4]\n");
                    // Construction is inert; the producer's force and
                    // numerical suffix still remain on the reference root.
                    assert_eq!(counts.vm_startup_initializer_publications, usize::from(vm));
                    assert_eq!(counts.vm_image_entries, usize::from(vm));
                    assert_eq!(counts.hir_root_action_entries, 1);
                    assert_eq!(counts.vm_ready_packed_commits, 0);
                    assert_eq!(counts.vm_ready_packed_replays, 0);
                    work.unwrap().work_units
                })
            })
        };
        assert_eq!(run(true), run(false));
    }
}

#[test]
fn staged_negate_leaves_controlled_checkpoints_and_prefix_order_unchanged() {
    use crate::hir_eval::cancellation::during_poll_countdown;
    use crate::{CancellationToken, ExecutionBackend};
    let source = include_str!("../../../../benchmarks/nucleus_ii/staged-once.flx");
    let syntax = parse(source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    let run = |backend: ExecutionBackend, poll| {
        backend.during(|| {
            watch::during(|| {
                let mut output = Vec::new();
                let token = CancellationToken::new();
                let result = during_poll_countdown(poll, || {
                    prepared.run_with_host_cancellation(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions::default(),
                        &token,
                    )
                })
                .map(|value| value.status);
                (result, output)
            })
        })
    };
    let mut cancelled_after_producer = false;
    for poll in 0..256 {
        let reference = run(ExecutionBackend::Hir, poll);
        assert_eq!(run(ExecutionBackend::Vm, poll), reference, "poll {poll}");
        if reference.0.is_ok() {
            assert_eq!(reference.1, b"staged input\narray [3 2] [0 -0 -1 -3 2 4]\n");
            assert!(cancelled_after_producer);
            return;
        }
        assert!(reference
            .0
            .unwrap_err()
            .message
            .contains("execution cancelled"));
        cancelled_after_producer |= reference.1 == b"staged input\n";
    }
    panic!("the fixture did not complete within the control bound");
}
