use super::super::{constructio::watch, with_registrum};
use crate::{
    hir_eval::cancellation::during_poll_countdown, parser, semantic, CancellationToken,
    ExecutionBackend, FsInput, ResourcePolicy, RuntimeOptions,
};

const SOURCE: &str = include_str!("../../../../../benchmarks/traversatio_v/query-owned.flx");
const STORED: &str = include_str!("../../../../../benchmarks/query_aliases/stored-repeat.flx");
const EMPTY: &str = include_str!("../../../../../benchmarks/query_aliases/stored-empty.flx");
const NESTED: &str = include_str!("../../../../../benchmarks/query_aliases/stored-nested.flx");
const EARLIER_FAULT: &str =
    include_str!("../../../../../benchmarks/query_aliases/stored-first-fault.flx");
const OPAQUE: &str = include_str!("../../../../../benchmarks/query_aliases/opaque-formal.flx");
const ESCAPED: &str = include_str!("../../../../../benchmarks/query_aliases/opaque-returned.flx");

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
        (ESCAPED.to_owned(), 0, false, "before\n[{id := 1}]\nafter\n"),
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
        ("escaped value", ESCAPED, None),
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
