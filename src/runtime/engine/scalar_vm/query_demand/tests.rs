use super::super::{constructio::watch, with_registrum};
use crate::{
    hir_eval::cancellation::during_poll_countdown, parser, semantic, CancellationToken,
    ExecutionBackend, FsInput, ResourcePolicy, RuntimeOptions,
};

const SOURCE: &str = include_str!("../../../../../tests/fixtures/traversal/query-owned.flx");
const STORED: &str =
    include_str!("../../../../../tests/fixtures/relations/query-aliases/stored-repeat.flx");
const EMPTY: &str =
    include_str!("../../../../../tests/fixtures/relations/query-aliases/stored-empty.flx");
const NESTED: &str =
    include_str!("../../../../../tests/fixtures/relations/query-aliases/stored-nested.flx");
const EARLIER_FAULT: &str =
    include_str!("../../../../../tests/fixtures/relations/query-aliases/stored-first-fault.flx");
const OPAQUE: &str =
    include_str!("../../../../../tests/fixtures/relations/query-aliases/opaque-formal.flx");
const RETURNED: &str =
    include_str!("../../../../../tests/fixtures/relations/query-aliases/opaque-returned.flx");
const RELAY: &str =
    include_str!("../../../../../tests/fixtures/relations/query-aliases/opaque-relay.flx");
const ISOLATION: &str = include_str!(
    "../../../../../tests/fixtures/relations/query-aliases/returned-capture-isolation.flx"
);

#[test]
fn query_materialization_owns_the_actual_table_callback_and_publication() {
    for (source, demanded, fault, rendered) in [
        (SOURCE.to_owned(), 1, false, "before\n[{id := 1}]\nafter\n"),
        (
            SOURCE.replace("run 1z rows", "run 0z rows"),
            1,
            true,
            "before\n",
        ),
        (
            STORED.to_owned(),
            2,
            false,
            "before\n[{id := 2} {id := 1} {id := 2}]\nafter\n",
        ),
        (EMPTY.to_owned(), 1, false, "before\n([], [])\nafter\n"),
        (NESTED.to_owned(), 2, false, "before\n[{id := 1}]\nafter\n"),
        (EARLIER_FAULT.to_owned(), 1, true, "before\n"),
        (OPAQUE.to_owned(), 0, false, "before\n[{id := 1}]\nafter\n"),
        (
            RETURNED.to_owned(),
            0,
            false,
            "before\n[{id := 1}]\nafter\n",
        ),
        (RELAY.to_owned(), 0, false, "before\n[{id := 1}]\nafter\n"),
    ] {
        let owning = demanded != 0;
        let syntax = parser::parse(&source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |vm, resources| {
                with_registrum(vm, || {
                    let execute = || {
                        let mut stdout = Vec::new();
                        let result = prepared.run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut stdout,
                            RuntimeOptions {
                                optimize,
                                resources,
                            },
                            true,
                        );
                        (result, stdout)
                    };
                    if owning {
                        watch::during(execute)
                    } else {
                        execute()
                    }
                })
            };
            let resources = ResourcePolicy::default();
            let (expected_status, expected) = run(false, resources);
            let (actual_status, actual) = run(true, resources);
            assert_eq!(actual, expected);
            assert_eq!(actual, rendered.as_bytes());
            if fault {
                let expected = expected_status.unwrap_err();
                assert!(expected.message.contains("division by zero"));
                if source == EARLIER_FAULT {
                    assert_eq!(expected.start, source.find("// 1z gate").unwrap());
                }
                assert_eq!(actual_status.unwrap_err(), expected);
                continue;
            }

            let (_, metrics, work) = actual_status.unwrap();
            let (_, _, expected_work) = expected_status.unwrap();
            let work = work.unwrap().work_units;
            assert_eq!(work, expected_work.unwrap().work_units);
            assert_eq!(metrics.vm_owned_query_materialize, demanded);
            assert_eq!(metrics.vm_query_callback_entries, demanded);
            assert_eq!(metrics.vm_query_callback_returns, demanded);
            assert_eq!(metrics.vm_query_publications, demanded);
            if owning {
                for max_work in 1..work {
                    let limits = ResourcePolicy {
                        max_work,
                        ..resources
                    };
                    let (expected, prefix) = run(false, limits);
                    let (actual, output) = run(true, limits);
                    assert_eq!(output, prefix);
                    assert_eq!(
                        actual.unwrap_err(),
                        expected.unwrap_err(),
                        "work {max_work}"
                    );
                }
            }
        }
    }
}

#[test]
fn query_explicit_backends_own_stored_regions_and_refuse_opaque_plans_before_effects() {
    // Empty materialization is owned, but column projection from a Table
    // is outside the current closed structural VM projection contract.
    let empty_rows_only = EMPTY.replace("(:# result, .id result)", "(:# result)");
    assert_ne!(empty_rows_only, EMPTY);
    for (name, source, callbacks) in [
        ("repeat", STORED, Some(2)),
        ("empty row view", empty_rows_only.as_str(), Some(1)),
        ("empty column projection", EMPTY, None),
        ("nested", NESTED, Some(2)),
        ("first fault", EARLIER_FAULT, None),
        ("opaque formal", OPAQUE, None),
        ("exact returned Reshape", RETURNED, Some(1)),
        ("opaque same-schema relay", RELAY, None),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                backend.during(|| {
                    let mut stdout = Vec::new();
                    let result = watch::during(|| {
                        prepared.run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut stdout,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                    });
                    (result, stdout)
                })
            };
            let (reference, expected_stdout) = run(ExecutionBackend::Hir);
            let (machine, actual_stdout) = run(ExecutionBackend::Vm);
            if let Some(callbacks) = callbacks {
                let (expected, reference_counts, expected_work) = reference.unwrap();
                let (actual, counts, work) = machine.unwrap_or_else(|why| {
                    panic!("{name}, optimize={optimize}: {why:?}");
                });
                assert_eq!(actual.status, expected.status, "{name}");
                assert_eq!(actual_stdout, expected_stdout, "{name}");
                assert_eq!(work.unwrap().work_units, expected_work.unwrap().work_units);
                assert!(reference_counts.hir_dispatches > 0, "{name}");
                assert_eq!(reference_counts.scalar_vm_instructions, 0, "{name}");
                // Explicit VM also refuses actual Eval::eval entry before it
                // could issue a dispatch; the counters alone are not proof.
                assert_eq!(counts.hir_dispatches, 0, "{name}");
                assert_eq!(counts.hir_fallback_dispatches, 0, "{name}");
                assert_eq!(counts.hir_root_action_entries, 0, "{name}");
                assert_eq!(counts.vm_startup_initializer_publications, 1, "{name}");
                assert_eq!(counts.vm_root_action_forced, 1, "{name}");
                assert_eq!(counts.vm_owned_query_materialize, callbacks, "{name}");
                assert_eq!(counts.vm_query_callback_entries, callbacks, "{name}");
                assert_eq!(counts.vm_query_callback_returns, callbacks, "{name}");
                assert_eq!(counts.vm_query_publications, callbacks, "{name}");
            } else if source == EARLIER_FAULT {
                let fault = reference.unwrap_err();
                assert_eq!(fault.start, source.find("// 1z gate").unwrap());
                assert_eq!(machine.unwrap_err(), fault, "optimize={optimize}");
                assert_eq!(actual_stdout, expected_stdout);
                assert_eq!(
                    actual_stdout,
                    b"before
"
                );
            } else {
                assert!(reference.is_ok(), "{name}: {reference:?}");
                let expected = if source == EMPTY {
                    b"before\n([], [])\nafter\n".as_slice()
                } else {
                    b"before\n[{id := 1}]\nafter\n".as_slice()
                };
                assert_eq!(expected_stdout, expected, "{name}");
                assert_eq!(
                    machine.unwrap_err().message,
                    "R0001: VM backend cannot own this program entry",
                    "{name}"
                );
                assert!(actual_stdout.is_empty(), "{name}");
            }
        }
    }
}

#[test]
fn query_distinct_preserves_first_rows_limit_order_and_repeated_demand() {
    let source =
        include_str!("../../../../../tests/fixtures/relations/query-aliases/owned-distinct.flx");
    let syntax = parser::parse(source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    let full = "[{id := 3; amount := 3.0} {id := 1; amount := 1.0} {id := 2; amount := 2.0}]";
    let limited = "[{id := 3; amount := 3.0} {id := 1; amount := 1.0}]";
    let expected = format!("before\n{full}\n{full}\n{full}\n{limited}\n[]\nafter\n");
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend, resources| {
            backend.during(|| {
                let execute = || {
                    let mut stdout = Vec::new();
                    let result = prepared.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut stdout,
                        RuntimeOptions {
                            optimize,
                            resources,
                        },
                        true,
                    );
                    (result, stdout)
                };
                if backend == ExecutionBackend::Vm {
                    watch::during(execute)
                } else {
                    execute()
                }
            })
        };
        let resources = ResourcePolicy::default();
        let (reference, reference_stdout) = run(ExecutionBackend::Hir, resources);
        let (actual, actual_stdout) = run(ExecutionBackend::Vm, resources);
        let (preview, preview_stdout) = run(ExecutionBackend::Preview, resources);
        assert_eq!(reference_stdout, expected.as_bytes());
        assert_eq!(actual_stdout, reference_stdout);
        assert_eq!(preview_stdout, reference_stdout);
        let (_, counts, work) = actual.unwrap();
        assert_eq!(counts.hir_dispatches, 0);
        assert_eq!(counts.hir_fallback_dispatches, 0);
        assert_eq!(counts.hir_root_action_entries, 0);
        assert_eq!(counts.vm_owned_query_materialize, 5);
        assert_eq!(counts.vm_query_publications, 5);
        assert_eq!(counts.vm_query_callback_entries, 0);
        assert_eq!(counts.vm_query_callback_returns, 0);
        assert_eq!(preview.unwrap().1.vm_owned_query_materialize, 0);
        let work = work.unwrap().work_units;
        assert_eq!(work, reference.unwrap().2.unwrap().work_units);
        for max_work in 1..work {
            let limits = ResourcePolicy {
                max_work,
                ..resources
            };
            let (reference, reference_stdout) = run(ExecutionBackend::Hir, limits);
            let (actual, actual_stdout) = run(ExecutionBackend::Vm, limits);
            assert_eq!(actual_stdout, reference_stdout, "work={max_work}");
            assert_eq!(
                actual.unwrap_err(),
                reference.unwrap_err(),
                "work={max_work}"
            );
        }
    }
}

#[test]
fn query_returned_captures_stay_distinct_through_the_second_demand() {
    let syntax = parser::parse(ISOLATION).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend| {
            backend.during(|| {
                watch::during(|| {
                    let mut stdout = Vec::new();
                    let result = prepared.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut stdout,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                        true,
                    );
                    (result, stdout)
                })
            })
        };
        let (expected, expected_prefix) = run(ExecutionBackend::Hir);
        let (actual, actual_prefix) = run(ExecutionBackend::Vm);
        assert_eq!(expected_prefix, b"before\n[{id := 1}]\nbetween\n");
        assert_eq!(actual_prefix, expected_prefix, "optimize={optimize}");
        let fault = expected.unwrap_err();
        assert_eq!(fault.start, ISOLATION.find("// 1z gate").unwrap());
        assert!(fault.message.contains("division by zero"));
        assert_eq!(actual.unwrap_err(), fault, "optimize={optimize}");
    }
}

#[test]
fn query_preview_keeps_returned_reshape_terminal_unowned() {
    for source in [RETURNED, RELAY] {
        let syntax = parser::parse(source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            ExecutionBackend::Preview.during(|| {
                let mut stdout = Vec::new();
                let (_, metrics, _) = prepared
                    .run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut stdout,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                        true,
                    )
                    .unwrap();
                assert_eq!(stdout, b"before\n[{id := 1}]\nafter\n");
                assert!(metrics.hir_dispatches > 0);
                assert_eq!(metrics.vm_owned_query_materialize, 0);
                assert_eq!(metrics.vm_query_callback_entries, 0);
            });
        }
    }
}

#[test]
fn query_barrier_matches_every_controlled_cancellation_checkpoint() {
    let syntax = parser::parse(SOURCE).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm, cutoff| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut stdout = Vec::new();
                    let cancel = CancellationToken::new();
                    let result = during_poll_countdown(cutoff, || {
                        prepared.run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut stdout,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            &cancel,
                        )
                    })
                    .map(|output| output.status);
                    (result, stdout)
                })
            })
        };
        let mut finished = false;
        for cutoff in 0..512 {
            let expected = run(false, cutoff);
            assert_eq!(run(true, cutoff), expected, "poll {cutoff}");
            if expected.0.is_ok() {
                finished = true;
                break;
            }
            assert!(expected
                .0
                .unwrap_err()
                .message
                .contains("execution cancelled"));
        }
        assert!(finished);
    }
}

mod window {
    use super::*;

    const DIRECT: &str =
        include_str!("../../../../../tests/fixtures/relations/query-window/direct.flx");
    const EMPTY: &str =
        include_str!("../../../../../tests/fixtures/relations/query-window/empty.flx");
    const EMPTY_FAULT: &str = include_str!(
        "../../../../../tests/fixtures/relations/query-window/empty-callback-fault.flx"
    );
    const LENGTH_FAULT: &str =
        include_str!("../../../../../tests/fixtures/relations/query-window/length-fault.flx");
    const EARLIER_FAULT: &str =
        include_str!("../../../../../tests/fixtures/relations/query-window/earlier-fault.flx");
    const OPAQUE: &str =
        include_str!("../../../../../tests/fixtures/relations/query-window/opaque-formal.flx");
    const RETURNED: &str =
        include_str!("../../../../../tests/fixtures/relations/query-window/opaque-returned.flx");
    const RELAY: &str =
        include_str!("../../../../../tests/fixtures/relations/query-window/opaque-relay.flx");
    const ROWS: &str = "before\n#[({id := 3}, 30) ({id := 1}, 10) ({id := 2}, 20)]\nafter\n";

    #[test]
    fn strict_window_matches_reference_and_publishes_once() {
        // The Window callback runs after the donor's query has returned.
        // Force an actual donor-frame lookup, in addition to the literal
        // callback in the checked returned-plan fixture.
        let captured = RETURNED.replace(
            "scores(t:#.{ id: z }): [z] := [30z 10z 20z]",
            "scores(t:#.{ id: z }): [z] :=\n        snapshot := input\n        [30z 10z 20z]",
        );
        let returned_fault = RETURNED.replace(
            "scores(t:#.{ id: z }): [z] := [30z 10z 20z]",
            "scores(t:#.{ id: z }): [z] :=\n        gate := 0z\n        score := // 1z gate\n        [score 10z 20z]",
        );
        for (source, rendered, fault) in [
            (DIRECT, ROWS, None),
            (RETURNED, ROWS, None),
            (&captured, ROWS, None),
            (
                &returned_fault,
                "before\n",
                Some(("// 1z gate", "division by zero")),
            ),
            (EMPTY, "before\n#[]\nafter\n", None),
            (
                EMPTY_FAULT,
                "before\n",
                Some(("// 1z gate", "division by zero")),
            ),
            (
                LENGTH_FAULT,
                "before\n",
                Some((
                    "(query.window",
                    "query window length differs from input row count",
                )),
            ),
            (
                EARLIER_FAULT,
                "before\n",
                Some(("// 1z gate", "division by zero")),
            ),
        ] {
            let syntax = parser::parse(source).unwrap();
            let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
            for optimize in [false, true] {
                let run = |backend: ExecutionBackend, resources| {
                    backend.during(|| {
                        watch::during(|| {
                            let mut stdout = Vec::new();
                            let result = prepared.run_with_host_execution_metrics(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut stdout,
                                RuntimeOptions {
                                    optimize,
                                    resources,
                                },
                                true,
                            );
                            (result, stdout)
                        })
                    })
                };
                let resources = ResourcePolicy::default();
                let (hir, expected) = run(ExecutionBackend::Hir, resources);
                let (vm, actual) = run(ExecutionBackend::Vm, resources);
                assert_eq!(actual, expected);
                assert_eq!(actual, rendered.as_bytes());
                if let Some((at, message)) = fault {
                    let reference = hir.unwrap_err();
                    assert_eq!(reference.start, source.find(at).unwrap());
                    assert!(reference.message.contains(message), "{reference:?}");
                    assert_eq!(vm.unwrap_err(), reference);
                    continue;
                }
                let (hir, hir_counts, hir_work) = hir.unwrap();
                let (vm, counts, work) = vm.unwrap();
                assert_eq!(vm.status, hir.status);
                assert!(hir_counts.hir_dispatches > 0);
                assert_eq!(counts.hir_dispatches, 0);
                assert_eq!(counts.hir_fallback_dispatches, 0);
                assert_eq!(counts.hir_root_action_entries, 0);
                assert_eq!(counts.vm_startup_initializer_publications, 1);
                assert_eq!(counts.vm_root_action_forced, 1);
                assert_eq!(counts.vm_owned_query_materialize, 1);
                assert_eq!(counts.vm_query_callback_entries, 1);
                assert_eq!(counts.vm_query_callback_returns, 1);
                assert_eq!(counts.vm_query_publications, 1);
                let work = work.unwrap().work_units;
                assert_eq!(work, hir_work.unwrap().work_units);
                for max_work in 1..work {
                    let limits = ResourcePolicy {
                        max_work,
                        ..resources
                    };
                    let (hir, expected) = run(ExecutionBackend::Hir, limits);
                    let (vm, actual) = run(ExecutionBackend::Vm, limits);
                    assert_eq!(actual, expected, "work {max_work}");
                    assert_eq!(vm.unwrap_err(), hir.unwrap_err(), "work {max_work}");
                }
            }
        }
    }

    #[test]
    fn preview_does_not_adopt_window_and_strict_refuses_opaque_producers_before_effects() {
        let captured_scalar = RETURNED.replace(
            "    scores(t:#.{ id: z }): [z] := [30z 10z 20z]",
            "    score := 30z\n    scores(t:#.{ id: z }): [z] := [score 10z 20z]",
        );
        for (source, owns) in [
            (DIRECT, true),
            (RETURNED, true),
            (OPAQUE, false),
            (RELAY, false),
            (&captured_scalar, false),
        ] {
            let syntax = parser::parse(source).unwrap();
            let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
            for optimize in [false, true] {
                let run = |backend: ExecutionBackend| {
                    backend.during(|| {
                        let mut stdout = Vec::new();
                        let result = prepared.run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut stdout,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        );
                        (result, stdout)
                    })
                };
                let (preview, stdout) = run(ExecutionBackend::Preview);
                let (_, counts, _) = preview.unwrap();
                assert_eq!(stdout, ROWS.as_bytes());
                assert!(counts.hir_dispatches > 0);
                assert_eq!(counts.vm_owned_query_materialize, 0);
                assert_eq!(counts.vm_query_callback_entries, 0);
                if !owns {
                    let (refusal, stdout) = run(ExecutionBackend::Vm);
                    assert_eq!(
                        refusal.unwrap_err().message,
                        "R0001: VM backend cannot own this program entry",
                    );
                    assert!(stdout.is_empty());
                }
            }
        }
    }

    #[test]
    fn strict_window_matches_controlled_cancellation_checkpoints() {
        let syntax = parser::parse(DIRECT).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, cutoff| {
                backend.during(|| {
                    watch::during(|| {
                        let mut stdout = Vec::new();
                        let result = during_poll_countdown(cutoff, || {
                            prepared.run_with_host_cancellation(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut stdout,
                                RuntimeOptions {
                                    optimize,
                                    ..RuntimeOptions::default()
                                },
                                &CancellationToken::new(),
                            )
                        })
                        .map(|output| output.status);
                        (result, stdout)
                    })
                })
            };
            let mut completed = false;
            for cutoff in 0..512 {
                let expected = run(ExecutionBackend::Hir, cutoff);
                assert_eq!(run(ExecutionBackend::Vm, cutoff), expected, "poll {cutoff}");
                if expected.0.is_ok() {
                    completed = true;
                    break;
                }
                assert!(expected
                    .0
                    .unwrap_err()
                    .message
                    .contains("execution cancelled"));
            }
            assert!(completed);
        }
    }
}
