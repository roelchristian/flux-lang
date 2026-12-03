use super::super::{constructio::watch, with_registrum};
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    FsInput, RuntimeOptions,
};

const SOURCE: &str = include_str!("../../../../../benchmarks/traversatio_v/owned-linear.flx");

#[test]
fn owned_linear_stream_shares_one_machine_with_fold_and_never_reenters_hir() {
    for (demand, enters, expected) in [(0, 0, 0), (2, 4, 23), (5, 7, 234)] {
        let source = SOURCE.replace("load 5n", &format!("load {demand}n"));
        let syntax = parser::parse(&source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |vm| {
                with_registrum(vm, || {
                    watch::during(|| {
                        let (output, metrics, costs) = prepared
                            .run_with_host_execution_metrics(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut Vec::new(),
                                RuntimeOptions {
                                    optimize,
                                    ..Default::default()
                                },
                                true,
                            )
                            .unwrap();
                        assert_eq!(output.status, expected);
                        if vm {
                            assert_eq!(metrics.hir_dispatches, 0);
                            assert_eq!(metrics.hir_root_action_entries, 0);
                            assert_eq!(metrics.hir_fallback_dispatches, 0);
                            assert_eq!(metrics.vm_image_entries, 1);
                            assert_eq!(metrics.vm_owned_stream_collects, 1);
                            assert_eq!(metrics.vm_stream_callback_entries, enters);
                            assert_eq!(metrics.vm_stream_callback_returns, enters);
                            assert_eq!(metrics.vm_stream_publications, 1);
                            assert_eq!(metrics.vm_seeded_fold_publications, 1);
                        } else {
                            assert_eq!(metrics.vm_owned_stream_collects, 0);
                        }
                        costs.unwrap().work_units
                    })
                })
            };
            assert_eq!(
                run(true),
                run(false),
                "optimize={optimize}, demand={demand}"
            );
        }
    }
}

#[test]
fn owned_stream_preserves_work_cutoffs_and_cancellation_poll_precedence() {
    for source in [
        SOURCE.to_owned(),
        SOURCE.replace("+ x 1n", "// 24n (- 2n x)"),
    ] {
        let syntax = parser::parse(&source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let base = RuntimeOptions {
                optimize,
                ..Default::default()
            };
            let run = |vm, limit, poll| {
                let mut options = base;
                options.resources.max_work = limit;
                with_registrum(vm, || {
                    watch::during(|| {
                        let token = crate::CancellationToken::new();
                        let mut output = Vec::new();
                        let mut execute = || {
                            prepared
                                .run_with_host_cancellation(
                                    &mut FsInput,
                                    &mut std::io::empty(),
                                    &[],
                                    &mut output,
                                    options,
                                    &token,
                                )
                                .map(|value| value.status)
                        };
                        let result = if let Some(count) = poll {
                            during_poll_countdown(count, execute)
                        } else {
                            execute()
                        };
                        (result, output)
                    })
                })
            };
            let expected = run(false, base.resources.max_work, None);
            assert_eq!(run(true, base.resources.max_work, None), expected);
            if source.contains("// 24n") {
                let error = expected.0.as_ref().unwrap_err();
                assert_eq!(error.start, source.find("// 24n").unwrap());
                assert!(error.message.contains("division by zero"));
            } else {
                assert_eq!(expected.0, Ok(234));
            }
            for work in 1..=105 {
                assert_eq!(run(true, work, None), run(false, work, None), "work {work}");
            }
            let mut reached = false;
            for poll in 0..512 {
                let reference = run(false, base.resources.max_work, Some(poll));
                assert_eq!(
                    run(true, base.resources.max_work, Some(poll)),
                    reference,
                    "poll {poll}"
                );
                reached |= reference == expected;
                if reached {
                    break;
                }
            }
            assert!(reached);
        }
    }
}

#[test]
fn loaded_plan_does_not_get_a_closed_stream_claim() {
    let source = r#"
<< "stream"
add(x:n):n := + x 1n
saved := stream.map &add (stream.range 1n 2n)
!^ =>
    ! print (stream.collect saved)
"#;
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    with_registrum(true, || {
        let mut output = Vec::new();
        let (status, metrics, _) = prepared
            .run_with_host_execution_metrics(
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut output,
                RuntimeOptions::default(),
                false,
            )
            .unwrap();
        assert_eq!(
            (status.status, output.as_slice()),
            (0, b"[2 3]\n".as_slice())
        );
        assert_eq!(metrics.vm_owned_stream_collects, 0);
        assert_eq!(metrics.vm_stream_callback_entries, 0);
        assert_eq!(metrics.vm_stream_publications, 0);
    });
}

#[test]
fn owned_sources_captured_mapper_and_nested_native_returns_retain_lifo_order() {
    for (source, status, publications, callbacks, folds) in [
        (
            include_str!("../../../../../benchmarks/traversatio_v/owned-capture.flx"),
            56,
            1,
            2,
            1,
        ),
        (
            include_str!("../../../../../benchmarks/traversatio_v/owned-repeat.flx"),
            22,
            1,
            4,
            1,
        ),
        (
            include_str!("../../../../../benchmarks/traversatio_v/owned-nested.flx"),
            23,
            3,
            4,
            3,
        ),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [true, false] {
            let options = RuntimeOptions {
                optimize,
                ..Default::default()
            };
            let run = |vm| {
                with_registrum(vm, || {
                    watch::during(|| {
                        let (outcome, stats, costs) = prepared
                            .run_with_host_execution_metrics(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut Vec::new(),
                                options,
                                true,
                            )
                            .unwrap();
                        assert_eq!(outcome.status, status);
                        if vm {
                            assert_eq!(stats.hir_dispatches, 0);
                            assert_eq!(stats.hir_root_action_entries, 0);
                            assert_eq!(stats.vm_image_entries, 1);
                            assert_eq!(stats.vm_owned_stream_collects, publications);
                            assert_eq!(stats.vm_stream_publications, publications);
                            assert_eq!(stats.vm_stream_callback_entries, callbacks);
                            assert_eq!(stats.vm_stream_callback_returns, callbacks);
                            assert_eq!(stats.vm_seeded_fold_publications, folds);
                        }
                        costs.unwrap().work_units
                    })
                })
            };
            assert_eq!(run(true), run(false));
        }
    }
}
