use super::super::{constructio::watch, with_registrum};
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    FsInput, RuntimeOptions,
};

const SOURCE: &str = include_str!("../../../../../tests/fixtures/traversal/owned-linear.flx");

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
            include_str!("../../../../../tests/fixtures/traversal/owned-capture.flx"),
            56,
            1,
            2,
            1,
        ),
        (
            include_str!("../../../../../tests/fixtures/traversal/owned-repeat.flx"),
            22,
            1,
            4,
            1,
        ),
        (
            include_str!("../../../../../tests/fixtures/traversal/owned-nested.flx"),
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

const LOCAL: &str = include_str!("../../../../../benchmarks/fluxus_b08/local-alias.flx");
const LOCAL_NESTED: &str = include_str!("../../../../../benchmarks/fluxus_b08/local-nested.flx");

#[test]
fn strict_local_streams_replay_and_resume_nested_collects_without_reference_entries() {
    use crate::ExecutionBackend;
    for (source, status, publications, callbacks) in [(LOCAL, 7, 2, 3), (LOCAL_NESTED, 5, 3, 4)] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                backend.during(|| {
                    watch::during(|| {
                        prepared
                            .run_with_host_execution_metrics(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut Vec::new(),
                                RuntimeOptions {
                                    optimize,
                                    ..RuntimeOptions::default()
                                },
                                true,
                            )
                            .unwrap()
                    })
                })
            };
            let (reference, _, work) = run(ExecutionBackend::Hir);
            let (machine, metrics, vm_work) = run(ExecutionBackend::Vm);
            assert_eq!(reference.status, status);
            assert_eq!(machine.status, reference.status);
            assert_eq!(work.unwrap().work_units, vm_work.unwrap().work_units);
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_root_action_entries, 0);
            assert_eq!(metrics.hir_fallback_dispatches, 0);
            assert_eq!(metrics.vm_owned_stream_collects, publications);
            assert_eq!(metrics.vm_stream_publications, publications);
            assert_eq!(metrics.vm_stream_callback_entries, callbacks);
            assert_eq!(metrics.vm_stream_callback_returns, callbacks);
            let (preview, preview_metrics, _) = run(ExecutionBackend::Preview);
            assert_eq!(preview.status, reference.status);
            assert_eq!(preview_metrics.vm_owned_stream_collects, 0);
        }
    }
}

#[test]
fn strict_local_streams_refuse_a_second_callback_before_any_effect() {
    use crate::ExecutionBackend;
    let single = LOCAL.replace(
        "! =>\n    score 1n",
        "!^ =>\n    ! print \"before\"\n    ! print (score 1n)\n    ! print \"after\"",
    );
    let two = single.replace(
        "stream.map &add (stream.range start 2n)",
        "stream.map &add (stream.map &other (stream.range start 2n))",
    );
    assert_ne!(single, LOCAL);
    assert_ne!(two, single);
    for (source, expected, admitted) in [
        (single, b"before\n7\nafter\n".as_slice(), true),
        (two, b"before\n37\nafter\n".as_slice(), false),
    ] {
        let syntax = parser::parse(&source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                backend.during(|| {
                    watch::during(|| {
                        let mut output = Vec::new();
                        let result = prepared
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
                            .map(|value| value.status);
                        (result, output)
                    })
                })
            };
            let (reference, output) = run(ExecutionBackend::Hir);
            assert_eq!(reference, Ok(0));
            assert_eq!(output, expected);
            let (result, output) = run(ExecutionBackend::Vm);
            if admitted {
                assert_eq!(result, Ok(0));
                assert_eq!(output, expected);
            } else {
                assert_eq!(
                    result.unwrap_err().message,
                    "R0001: VM backend cannot own this program entry"
                );
                assert!(output.is_empty(), "{output:?}");
            }
        }
    }
}

#[test]
fn strict_local_stream_preserves_work_cancellation_and_first_demanded_failure() {
    use crate::{CancellationToken, ExecutionBackend};
    let source = LOCAL.replace("+ x 1n", "// 12n (- 2n x)");
    let syntax = parser::parse(&source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let run = |backend: ExecutionBackend, work, poll| {
            let mut options = options;
            options.resources.max_work = work;
            backend.during(|| {
                watch::during(|| {
                    let mut stdout = Vec::new();
                    let result = match poll {
                        Some(count) => {
                            let token = CancellationToken::new();
                            during_poll_countdown(count, || {
                                prepared.run_with_host_cancellation(
                                    &mut FsInput,
                                    &mut std::io::empty(),
                                    &[],
                                    &mut stdout,
                                    options,
                                    &token,
                                )
                            })
                        }
                        // A cancellation token disables optimization.
                        // Use the ordinary host path for work-limit parity.
                        None => prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut stdout,
                            options,
                        ),
                    }
                    .map(|output| output.status);
                    (result, stdout)
                })
            })
        };
        let max = options.resources.max_work;
        let reference = run(ExecutionBackend::Hir, max, None);
        assert_eq!(run(ExecutionBackend::Vm, max, None), reference);
        let fault = reference.0.as_ref().unwrap_err();
        assert_eq!(fault.start, source.find("// 12n").unwrap());
        assert!(fault.message.contains("division by zero"));
        for work in 1..=100 {
            assert_eq!(
                run(ExecutionBackend::Vm, work, None),
                run(ExecutionBackend::Hir, work, None),
                "optimize={optimize}, work={work}",
            );
        }
        let mut settled = false;
        for count in 0..256 {
            let expected = run(ExecutionBackend::Hir, max, Some(count));
            assert_eq!(
                run(ExecutionBackend::Vm, max, Some(count)),
                expected,
                "optimize={optimize}, poll={count}",
            );
            if expected == reference {
                settled = true;
                break;
            }
        }
        assert!(settled);
    }
}

const FORMAL: &str = include_str!("../../../../../benchmarks/fluxus_b08/local-formal.flx");

fn formal_second_supplier_fault() -> String {
    // The first range is [1, 2] and succeeds. The next is [2, 3] and
    // fails only after the second supplier has returned its first callback.
    let source = FORMAL.replace("+ x 1n", "// 12n (- 3n x)");
    assert_ne!(source, FORMAL);
    source
}

#[test]
fn strict_stream_formal_owns_all_suppliers_or_refuses_before_the_root() {
    use crate::ExecutionBackend;
    let disagree = FORMAL.replace("later := stream.map &add", "later := stream.map &other");
    assert_ne!(FORMAL, disagree);
    for (source, stdout, owned) in [
        (FORMAL, b"before\n12\nafter\n".as_slice(), true),
        (disagree.as_str(), b"before\n30\nafter\n".as_slice(), false),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                backend.during(|| {
                    watch::during(|| {
                        let mut output = Vec::new();
                        let result = prepared.run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        );
                        (result, output)
                    })
                })
            };
            let (reference, output) = run(ExecutionBackend::Hir);
            let (result, _, reference_work) = reference.unwrap();
            assert_eq!(result.status, 0);
            assert_eq!(output, stdout);
            let (machine, output) = run(ExecutionBackend::Vm);
            if owned {
                let (result, metrics, work) = machine.unwrap();
                assert_eq!(result.status, 0);
                assert_eq!(output, stdout);
                assert_eq!(work.unwrap().work_units, reference_work.unwrap().work_units);
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_fallback_dispatches, 0);
                assert_eq!(metrics.hir_root_action_entries, 0);
                assert_eq!(metrics.vm_owned_stream_collects, 2);
                assert_eq!(metrics.vm_stream_publications, 2);
                assert_eq!(metrics.vm_stream_callback_entries, 4);
                assert_eq!(metrics.vm_stream_callback_returns, 4);
            } else {
                assert_eq!(
                    machine.unwrap_err().message,
                    "R0001: VM backend cannot own this program entry"
                );
                assert!(output.is_empty(), "{output:?}");
            }
        }
    }
}

#[test]
fn strict_stream_formal_matches_token_free_work_and_second_supplier_fault() {
    use crate::ExecutionBackend;
    let source = formal_second_supplier_fault();
    let syntax = parser::parse(&source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let run = |backend: ExecutionBackend, max_work| {
            let mut options = options;
            options.resources.max_work = max_work;
            backend.during(|| {
                watch::during(|| {
                    let mut output = Vec::new();
                    let result = prepared
                        .run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                        )
                        .map(|value| value.status);
                    (result, output)
                })
            })
        };
        let limit = options.resources.max_work;
        let terminal = run(ExecutionBackend::Hir, limit);
        let fault = terminal.0.as_ref().unwrap_err();
        assert_eq!(fault.start, source.find("// 12n").unwrap());
        assert!(fault.message.contains("division by zero"));
        assert_eq!(terminal.1, b"before\n");
        assert_eq!(run(ExecutionBackend::Vm, limit), terminal);

        let mut settled = false;
        for max_work in 1..=256 {
            let expected = run(ExecutionBackend::Hir, max_work);
            assert_eq!(
                run(ExecutionBackend::Vm, max_work),
                expected,
                "optimize={optimize}, work={max_work}",
            );
            if max_work == 1 {
                assert!(expected.0.is_err() && expected.1.is_empty());
            }
            if expected == terminal {
                settled = true;
                break;
            }
        }
        assert!(settled, "never reached the authored fault");
    }
}

#[test]
fn strict_stream_formal_controls_cancellation_before_and_after_root_output() {
    use crate::{CancellationToken, ExecutionBackend};
    let failing = formal_second_supplier_fault();
    for (source, final_output) in [
        (FORMAL, b"before\n12\nafter\n".as_slice()),
        (failing.as_str(), b"before\n".as_slice()),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let run = |backend: ExecutionBackend, poll| {
            backend.during(|| {
                watch::during(|| {
                    let mut output = Vec::new();
                    let token = CancellationToken::new();
                    let mut execute = || {
                        prepared.run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions::default(),
                            &token,
                        )
                    };
                    // Tokens intentionally select the controlled (generic)
                    // route. Optimization is tested separately without one.
                    let result = match poll {
                        Some(count) => during_poll_countdown(count, execute),
                        None => execute(),
                    }
                    .map(|value| value.status);
                    (result, output)
                })
            })
        };
        let terminal = run(ExecutionBackend::Hir, None);
        assert_eq!(terminal.1, final_output);
        assert_eq!(run(ExecutionBackend::Vm, None), terminal);

        let mut settled = false;
        let mut cancelled_after_before = false;
        for count in 0..512 {
            let expected = run(ExecutionBackend::Hir, Some(count));
            assert_eq!(
                run(ExecutionBackend::Vm, Some(count)),
                expected,
                "poll={count}",
            );
            if expected == terminal {
                settled = true;
                break;
            }
            assert!(expected
                .0
                .unwrap_err()
                .message
                .contains("execution cancelled"));
            assert!(final_output.starts_with(&expected.1));
            if count == 0 {
                assert!(expected.1.is_empty());
            }
            cancelled_after_before |= expected.1 == b"before\n";
        }
        assert!(settled && cancelled_after_before);
    }
}

const FROZEN_EAGER: &str = include_str!("../../../../../tests/fixtures/streams/opaque.flx");
const FROZEN_EAGER_MIN: &str = include_str!("../../../../../tests/fixtures/streams/opaque-min.flx");

#[test]
fn strict_stream_eager_startup_publishes_a_deferred_plan_before_the_frozen_collects() {
    use crate::ExecutionBackend;
    for (source, stdout, callbacks) in [
        (FROZEN_EAGER, b"before\n[2 3]\nafter\n".as_slice(), 2),
        (FROZEN_EAGER_MIN, b"before\n[2]\nafter\n".as_slice(), 1),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                backend.during(|| {
                    let mut output = Vec::new();
                    let mut execute = || {
                        prepared.run_with_host_execution_metrics(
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
                    };
                    // Preview deliberately retains the historical HIR bridge.
                    let result = if backend == ExecutionBackend::Vm {
                        watch::during(execute)
                    } else {
                        execute()
                    };
                    (result.unwrap(), output)
                })
            };
            let ((reference, _, reference_work), output) = run(ExecutionBackend::Hir);
            assert_eq!(reference.status, 0);
            assert_eq!(output, stdout);
            let ((machine, metrics, work), output) = run(ExecutionBackend::Vm);
            assert_eq!(machine.status, 0);
            assert_eq!(output, stdout);
            assert_eq!(work.unwrap().work_units, reference_work.unwrap().work_units);
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_fallback_dispatches, 0);
            assert_eq!(metrics.hir_root_action_entries, 0);
            assert_eq!(metrics.vm_startup_initializer_entries, 1);
            assert_eq!(metrics.vm_startup_initializer_publications, 1);
            assert_eq!(metrics.vm_root_action_forced, 1);
            assert_eq!(metrics.vm_owned_stream_collects, 1);
            assert_eq!(metrics.vm_stream_publications, 1);
            assert_eq!(metrics.vm_stream_callback_entries, callbacks);
            assert_eq!(metrics.vm_stream_callback_returns, callbacks);

            let ((preview, metrics, _), output) = run(ExecutionBackend::Preview);
            assert_eq!(preview.status, 0);
            assert_eq!(output, stdout);
            assert!(metrics.hir_dispatches > 0);
            assert_eq!(metrics.vm_startup_initializer_publications, 0);
            assert_eq!(metrics.vm_owned_stream_collects, 0);
        }
    }
}

#[test]
fn strict_stream_eager_startup_is_inert_even_when_the_mapper_will_fail() {
    use crate::ExecutionBackend;
    let source = FROZEN_EAGER.replace("+ x 1z", "// 12z (- 2z x)");
    assert_ne!(source, FROZEN_EAGER);
    let syntax = parser::parse(&source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let run = |backend: ExecutionBackend, max_work| {
            let mut options = options;
            options.resources.max_work = max_work;
            backend.during(|| {
                watch::during(|| {
                    let mut output = Vec::new();
                    let result = prepared
                        .run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                        )
                        .map(|value| value.status);
                    (result, output)
                })
            })
        };
        let terminal = run(ExecutionBackend::Hir, options.resources.max_work);
        assert_eq!(
            run(ExecutionBackend::Vm, options.resources.max_work),
            terminal
        );
        assert_eq!(terminal.1, b"before\n");
        let fault = terminal.0.as_ref().unwrap_err();
        assert_eq!(fault.start, source.find("// 12z").unwrap());
        assert!(fault.message.contains("division by zero"));

        let mut reached_fault = false;
        for work in 1..=256 {
            let expected = run(ExecutionBackend::Hir, work);
            assert_eq!(run(ExecutionBackend::Vm, work), expected, "work {work}");
            if work == 1 {
                assert!(expected.0.is_err() && expected.1.is_empty());
            }
            if expected == terminal {
                reached_fault = true;
                break;
            }
        }
        assert!(reached_fault);
    }
}

#[test]
fn strict_stream_eager_startup_never_pulls_an_unrequested_failing_mapper() {
    use crate::ExecutionBackend;
    // The sealed direct supplier is present in the program but never
    // called by the action. Publication must remain inert even in this case.
    let source = FROZEN_EAGER.replace("+ x 1z", "// 12z (- x x)").replace(
        "!^ =>\n    ! print \"before\"\n    ! print (drain src)\n    ! print \"after\"",
        "read_unused(k:n):[z] := drain src\n!^ =>\n    ! print \"published\"",
    );
    assert!(source.contains("read_unused"));
    let syntax = parser::parse(&source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend| {
            backend.during(|| {
                watch::during(|| {
                    let mut output = Vec::new();
                    let (result, metrics, work) = prepared
                        .run_with_host_execution_metrics(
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
                        .unwrap();
                    assert_eq!(result.status, 0);
                    assert_eq!(output, b"published\n");
                    assert_eq!(metrics.vm_owned_stream_collects, 0);
                    assert_eq!(metrics.vm_stream_callback_entries, 0);
                    assert_eq!(metrics.vm_stream_callback_returns, 0);
                    if backend == ExecutionBackend::Vm {
                        assert_eq!(metrics.vm_startup_initializer_publications, 1);
                        assert_eq!(metrics.hir_dispatches, 0);
                        assert_eq!(metrics.hir_fallback_dispatches, 0);
                        assert_eq!(metrics.hir_root_action_entries, 0);
                    }
                    work.unwrap().work_units
                })
            })
        };
        assert_eq!(run(ExecutionBackend::Vm), run(ExecutionBackend::Hir));
    }
}

#[test]
fn strict_stream_eager_startup_preserves_controlled_cancellation_checkpoints() {
    use crate::{CancellationToken, ExecutionBackend};
    let syntax = parser::parse(FROZEN_EAGER).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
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

    let mut settled = false;
    let mut cancelled_during_demand = false;
    for poll in 0..512 {
        let reference = run(ExecutionBackend::Hir, poll);
        assert_eq!(run(ExecutionBackend::Vm, poll), reference, "poll {poll}");
        if reference.0.is_ok() {
            assert_eq!(reference.1, b"before\n[2 3]\nafter\n");
            settled = true;
            break;
        }
        assert!(reference
            .0
            .unwrap_err()
            .message
            .contains("execution cancelled"));
        if poll == 0 {
            assert!(reference.1.is_empty());
        }
        cancelled_during_demand |= reference.1 == b"before\n";
    }
    assert!(settled && cancelled_during_demand);
}

const SCOPED_CAPTURE: &str =
    include_str!("../../../../../benchmarks/fluxus_b08/scoped-captured.flx");

#[test]
fn strict_scoped_stream_capture_owns_only_the_exact_nonescaping_ingress() {
    use crate::ExecutionBackend;
    let escape =
        SCOPED_CAPTURE.replace("read_stored 0n", "callee := &read_stored\n    @ callee 0n");
    assert_ne!(escape, SCOPED_CAPTURE);
    for (source, admitted) in [(SCOPED_CAPTURE, true), (escape.as_str(), false)] {
        let syntax = parser::parse(source).unwrap();
        let checked = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                backend.during(|| {
                    let mut output = Vec::new();
                    let mut execute = || {
                        checked.run_with_host_execution_metrics(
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
                    };
                    let result = if backend == ExecutionBackend::Vm {
                        watch::during(execute)
                    } else {
                        execute()
                    };
                    (result, output)
                })
            };
            let expected = b"before\n[2 3]\n[4 5]\nafter\n";
            let (hir, stdout) = run(ExecutionBackend::Hir);
            let (hir_result, _, hir_work) = hir.unwrap();
            assert_eq!(hir_result.status, 0);
            assert_eq!(stdout, expected);
            let (vm, stdout) = run(ExecutionBackend::Vm);
            if admitted {
                let (result, metrics, work) = vm.unwrap();
                assert_eq!(result.status, 0);
                assert_eq!(stdout, expected);
                assert_eq!(work.unwrap().work_units, hir_work.unwrap().work_units);
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_fallback_dispatches, 0);
                assert_eq!(metrics.hir_root_action_entries, 0);
                assert_eq!(metrics.vm_owned_stream_collects, 2);
                assert_eq!(metrics.vm_stream_publications, 2);
                assert_eq!(metrics.vm_stream_callback_entries, 4);
                assert_eq!(metrics.vm_stream_callback_returns, 4);
                assert!(metrics.vm_linked_capture_reads >= 2);
                let (preview, stdout) = run(ExecutionBackend::Preview);
                let (result, metrics, _) = preview.unwrap();
                assert_eq!(result.status, 0);
                assert_eq!(stdout, expected);
                assert_eq!(metrics.vm_owned_stream_collects, 0);
            } else {
                assert_eq!(
                    vm.unwrap_err().message,
                    "R0001: VM backend cannot own this program entry"
                );
                assert!(stdout.is_empty());
            }
        }
    }
}

#[test]
fn strict_scoped_stream_capture_preserves_fault_work_and_cancellation_order() {
    use crate::{CancellationToken, ExecutionBackend};
    let source = SCOPED_CAPTURE.replace("+ x 1n", "// 12n (- 4n x)");
    let syntax = parser::parse(&source).unwrap();
    let checked = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let run = |backend: ExecutionBackend, work, poll| {
            let mut options = options;
            options.resources.max_work = work;
            backend.during(|| {
                watch::during(|| {
                    let mut output = Vec::new();
                    let result = match poll {
                        Some(count) => {
                            let token = CancellationToken::new();
                            during_poll_countdown(count, || {
                                checked.run_with_host_cancellation(
                                    &mut FsInput,
                                    &mut std::io::empty(),
                                    &[],
                                    &mut output,
                                    options,
                                    &token,
                                )
                            })
                        }
                        None => checked.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                        ),
                    }
                    .map(|value| value.status);
                    (result, output)
                })
            })
        };
        let max = options.resources.max_work;
        let expected = run(ExecutionBackend::Hir, max, None);
        assert_eq!(run(ExecutionBackend::Vm, max, None), expected);
        assert_eq!(expected.1, b"before\n[4 6]\n");
        let fault = expected.0.as_ref().unwrap_err();
        assert_eq!(fault.start, source.find("// 12n").unwrap());
        assert!(fault.message.contains("division by zero"));
        let mut work_reached = false;
        for work in 1..=256 {
            let reference = run(ExecutionBackend::Hir, work, None);
            assert_eq!(
                run(ExecutionBackend::Vm, work, None),
                reference,
                "work={work}"
            );
            if reference == expected {
                work_reached = true;
                break;
            }
        }
        assert!(work_reached);
        if !optimize {
            let mut poll_reached = false;
            for poll in 0..512 {
                let reference = run(ExecutionBackend::Hir, max, Some(poll));
                assert_eq!(
                    run(ExecutionBackend::Vm, max, Some(poll)),
                    reference,
                    "poll={poll}"
                );
                if reference == expected {
                    poll_reached = true;
                    break;
                }
                assert!(expected.1.starts_with(&reference.1));
            }
            assert!(poll_reached);
        }
    }
}

const RETURNED_FORMAL: &str =
    include_str!("../../../../../benchmarks/fluxus_b08/returned-formal.flx");
const STORED_RETURN_FORMAL: &str =
    include_str!("../../../../../benchmarks/fluxus_b08/stored-return-formal.flx");

#[test]
fn strict_stream_returned_formal_owns_only_the_bounded_factory_chain() {
    use crate::ExecutionBackend;

    let escaped = RETURNED_FORMAL.replace("drain (make 3n)", "drain (@ &make 3n)");
    let competing = RETURNED_FORMAL
        .replace(
            "drain(plan:",
            "standby(k:n):stream[n] := stream.range 2n k\ndrain(plan:",
        )
        .replace(
            "    ! print \"after\"",
            "    ! print (drain (standby 2n))\n    ! print \"after\"",
        );
    let stacked = RETURNED_FORMAL.replace(
        "stream.map &advance (stream.range 1n k)",
        "stream.map &advance (stream.map &advance (stream.range 1n k))",
    );
    let captured = RETURNED_FORMAL.replace("stream.map &advance", r"stream.map (\x -> + x k)");
    let inherited_alias = STORED_RETURN_FORMAL.replace(
        "    ! print (drain saved)",
        "    alias := saved\n    ! print (drain alias)",
    );
    let escaped_plan = STORED_RETURN_FORMAL.replace(
        "    ! print (drain saved)",
        "    exposed := .{plan := saved}\n    ! print (drain saved)",
    );
    let competing_plan = STORED_RETURN_FORMAL.replace(
        "    ! print \"after\"",
        "    other := stream.map &advance (stream.range 1n 2n)\n    ! print (drain other)\n    ! print \"after\"",
    );
    let stacked_stored = STORED_RETURN_FORMAL.replace(
        "stream.map &advance (stream.range 1n k)",
        "stream.map &advance (stream.map &advance (stream.range 1n k))",
    );
    for (source, expected, admitted) in [
        (
            RETURNED_FORMAL,
            b"before\n[2 3 4]\nafter\n".as_slice(),
            true,
        ),
        (
            escaped.as_str(),
            b"before\n[2 3 4]\nafter\n".as_slice(),
            false,
        ),
        (
            competing.as_str(),
            b"before\n[2 3 4]\n[2 3]\nafter\n".as_slice(),
            false,
        ),
        (
            stacked.as_str(),
            b"before\n[3 4 5]\nafter\n".as_slice(),
            false,
        ),
        (
            captured.as_str(),
            b"before\n[4 5 6]\nafter\n".as_slice(),
            false,
        ),
        (
            STORED_RETURN_FORMAL,
            b"before\nstored\n[2 3 4]\nafter\n".as_slice(),
            true,
        ),
        (
            inherited_alias.as_str(),
            b"before\nstored\n[2 3 4]\nafter\n".as_slice(),
            false,
        ),
        (
            escaped_plan.as_str(),
            b"before\nstored\n[2 3 4]\nafter\n".as_slice(),
            false,
        ),
        (
            competing_plan.as_str(),
            b"before\nstored\n[2 3 4]\n[2 3]\nafter\n".as_slice(),
            false,
        ),
        (
            stacked_stored.as_str(),
            b"before\nstored\n[3 4 5]\nafter\n".as_slice(),
            false,
        ),
    ] {
        let syntax = parser::parse(source).unwrap();
        let checked = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                backend.during(|| {
                    let mut output = Vec::new();
                    let mut execute = || {
                        checked.run_with_host_execution_metrics(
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
                    };
                    let result = if backend == ExecutionBackend::Vm {
                        watch::during(execute)
                    } else {
                        execute()
                    };
                    (result, output)
                })
            };
            let (hir, stdout) = run(ExecutionBackend::Hir);
            let (hir_result, _, hir_work) = hir.unwrap();
            assert_eq!(hir_result.status, 0);
            assert_eq!(stdout, expected);
            let (vm, stdout) = run(ExecutionBackend::Vm);
            if admitted {
                let (result, metrics, work) = vm.unwrap();
                assert_eq!(result.status, 0);
                assert_eq!(stdout, expected);
                assert_eq!(work.unwrap().work_units, hir_work.unwrap().work_units);
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_fallback_dispatches, 0);
                assert_eq!(metrics.hir_root_action_entries, 0);
                assert_eq!(metrics.vm_owned_stream_collects, 1);
                assert_eq!(metrics.vm_stream_publications, 1);
                assert_eq!(metrics.vm_stream_callback_entries, 3);
                assert_eq!(metrics.vm_stream_callback_returns, 3);

                let (preview, stdout) = run(ExecutionBackend::Preview);
                let (result, metrics, _) = preview.unwrap();
                assert_eq!(result.status, 0);
                assert_eq!(stdout, expected);
                assert_eq!(metrics.vm_owned_stream_collects, 0);
            } else {
                assert_eq!(
                    vm.unwrap_err().message,
                    "R0001: VM backend cannot own this program entry"
                );
                assert!(stdout.is_empty(), "{stdout:?}");
            }
        }
    }
}

#[test]
fn strict_stream_factory_return_keeps_first_callback_fault_and_work_order() {
    use crate::ExecutionBackend;

    for (fixture, callback, expected_stdout) in [
        (RETURNED_FORMAL, "// 12n (- 3n x)", b"before\n".as_slice()),
        (
            STORED_RETURN_FORMAL,
            "// 12n (- x 1n)",
            b"before\nstored\n".as_slice(),
        ),
    ] {
        let source = fixture.replace("+ x 1n", callback);
        let syntax = parser::parse(&source).unwrap();
        let checked = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run = |backend: ExecutionBackend, max_work| {
                let mut options = options;
                options.resources.max_work = max_work;
                backend.during(|| {
                    watch::during(|| {
                        let mut output = Vec::new();
                        let result = checked
                            .run_with_host_options(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                options,
                            )
                            .map(|value| value.status);
                        (result, output)
                    })
                })
            };
            let limit = options.resources.max_work;
            let expected = run(ExecutionBackend::Hir, limit);
            assert_eq!(expected.1, expected_stdout);
            let fault = expected.0.as_ref().unwrap_err();
            assert_eq!(fault.start, source.find("// 12n").unwrap());
            assert!(fault.message.contains("division by zero"));
            assert_eq!(run(ExecutionBackend::Vm, limit), expected);
            let mut reached = false;
            for max_work in 1..=256 {
                let reference = run(ExecutionBackend::Hir, max_work);
                assert_eq!(
                    run(ExecutionBackend::Vm, max_work),
                    reference,
                    "work={max_work}"
                );
                if reference == expected {
                    reached = true;
                    break;
                }
            }
            assert!(reached);
        }
    }
}

const COMPOSED_LOCAL_RETURN: &str =
    include_str!("../../../../../benchmarks/fluxus_b08/composed-local-return.flx");

#[test]
fn strict_composed_local_return_owns_startup_and_demand_without_widening_preview() {
    use crate::ExecutionBackend;

    let direct = COMPOSED_LOCAL_RETURN.replace(
        "    saved := make 3n\n    ! print (drain saved)",
        "    ! print (drain (make 3n))",
    );
    let opaque = COMPOSED_LOCAL_RETURN.replace("saved := make 3n", "saved := @ &make 3n");
    let other_demand = COMPOSED_LOCAL_RETURN.replace(
        "rows :=",
        "unsealed(items:stream[n]):[n] := stream.collect (stream.take 1n items)\n\nrows :=",
    );
    let second_table =
        COMPOSED_LOCAL_RETURN.replace("!^ =>", "second := #: .{id := [3z 4z]}\n\n!^ =>");
    let non_table = COMPOSED_LOCAL_RETURN
        .replace("#: .{id:=[1z 2z]}", "[1z 2z]")
        .replace("(:# rows)", "rows");
    for (source, expected, admitted) in [
        (
            COMPOSED_LOCAL_RETURN,
            "before\n[2 3 4]\n[{id := 1} {id := 2}]\nafter\n",
            true,
        ),
        (
            direct.as_str(),
            "before\n[2 3 4]\n[{id := 1} {id := 2}]\nafter\n",
            false,
        ),
        (
            opaque.as_str(),
            "before\n[2 3 4]\n[{id := 1} {id := 2}]\nafter\n",
            false,
        ),
        (
            other_demand.as_str(),
            "before\n[2 3 4]\n[{id := 1} {id := 2}]\nafter\n",
            false,
        ),
        (
            second_table.as_str(),
            "before\n[2 3 4]\n[{id := 1} {id := 2}]\nafter\n",
            false,
        ),
        (non_table.as_str(), "before\n[2 3 4]\n[1 2]\nafter\n", false),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend| {
                let mut output = Vec::new();
                let result = ExecutionBackend::during(backend, || {
                    let mut execute = || {
                        prepared.run_with_host_execution_metrics(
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
                    };
                    if backend == ExecutionBackend::Vm {
                        watch::during(execute)
                    } else {
                        execute()
                    }
                });
                (result, output)
            };
            let (reference, stdout) = run(ExecutionBackend::Hir);
            let (execution, _, work) = reference.unwrap();
            assert_eq!(execution.status, 0);
            assert_eq!(stdout, expected.as_bytes(), "{source}");
            let (actual, stdout) = run(ExecutionBackend::Vm);
            if admitted {
                let (execution, metrics, vm_work) = actual.unwrap();
                assert_eq!(execution.status, 0);
                assert_eq!(stdout, expected.as_bytes());
                assert_eq!(vm_work.unwrap().work_units, work.unwrap().work_units);
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_fallback_dispatches, 0);
                assert_eq!(metrics.hir_root_action_entries, 0);
                assert_eq!(metrics.vm_startup_initializer_publications, 1);
                assert_eq!(metrics.vm_root_action_forced, 1);
                assert_eq!(metrics.vm_owned_stream_collects, 1);
                assert_eq!(metrics.vm_stream_publications, 1);
                assert_eq!(metrics.vm_stream_callback_entries, 3);
                assert_eq!(metrics.vm_stream_callback_returns, 3);

                let (preview, stdout) = run(ExecutionBackend::Preview);
                let (_, metrics, _) = preview.unwrap();
                assert_eq!(stdout, expected.as_bytes());
                assert_eq!(metrics.vm_owned_stream_collects, 0);
            } else {
                assert_eq!(
                    actual.unwrap_err().message,
                    "R0001: VM backend cannot own this program entry",
                    "{source}"
                );
                assert!(stdout.is_empty(), "{source}");
            }
        }
    }
}

#[test]
fn stream_tickets_bind_once_per_stage_per_execution_and_never_on_preview() {
    use super::ExecutionBackend;

    for (source, callbacks, work) in [
        (
            include_str!("../../../../../benchmarks/qualification/transitus_c/callback-tickets/8000.local.flx"),
            16_000,
            112_023,
        ),
        (
            include_str!("../../../../../benchmarks/qualification/transitus_c/callback-tickets/64000.local.flx"),
            128_000,
            896_023,
        ),
    ] {
        let syntax = parser::parse(source).unwrap();
        let ready = prepare(&syntax, Mode::Script).unwrap();
        for (backend, optimize) in [
            (ExecutionBackend::Vm, false),
            (ExecutionBackend::Vm, true),
            (ExecutionBackend::Preview, true),
            (ExecutionBackend::Hir, true),
        ] {
            backend.during(|| {
                let mut output = Vec::new();
                let (exit, metrics, stats) = ready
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
                assert!(output.is_empty());
                assert_eq!(stats.unwrap().work_units, work);
                if backend == ExecutionBackend::Vm {
                    assert_eq!(metrics.vm_owned_stream_collects, 1);
                    assert_eq!(metrics.vm_stream_publications, 1);
                    assert_eq!(metrics.vm_stream_callback_entries, callbacks);
                    assert_eq!(metrics.vm_stream_callback_returns, callbacks);
                    assert_eq!(metrics.vm_stream_callback_ticket_binds, 2);
                    assert_eq!(metrics.vm_stream_callback_ticket_entries, callbacks);
                    assert_eq!(metrics.hir_dispatches, 0);
                    assert_eq!(metrics.hir_fallback_dispatches, 0);
                    assert_eq!(metrics.hir_root_action_entries, 0);
                } else {
                    assert_eq!(metrics.vm_stream_callback_ticket_binds, 0);
                    assert_eq!(metrics.vm_stream_callback_ticket_entries, 0);
                }
            });
        }
    }
}
