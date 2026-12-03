use super::super::{constructio::watch, with_registrum};
use crate::{
    hir_eval::cancellation::during_poll_countdown, parser, semantic, CancellationToken, FsInput,
    ResourcePolicy, RuntimeOptions,
};

const SOURCE: &str = include_str!("../../../../../benchmarks/traversatio_v/query-owned.flx");

#[test]
fn query_materialization_owns_the_actual_table_callback_and_publication() {
    for (source, owning, fault) in [
        (SOURCE.to_owned(), true, false),
        (SOURCE.replace("run 1z rows", "run 0z rows"), true, true),
        (
            SOURCE.replace(
                "query.run (query.limit 1n (query.reshape &checked (query.from input)))",
                "saved := query.limit 1n (query.reshape &checked (query.from input))\n    query.run saved",
            ),
            false,
            false,
        ),
    ] {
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
                            RuntimeOptions { optimize, resources },
                            true,
                        );
                        (result, stdout)
                    };
                    if owning { watch::during(execute) } else { execute() }
                })
            };
            let resources = ResourcePolicy::default();
            let (expected_status, expected) = run(false, resources);
            let (actual_status, actual) = run(true, resources);
            assert_eq!(actual, expected);
            if fault {
                assert_eq!(actual, b"before\n");
                let expected = expected_status.unwrap_err();
                assert!(expected.message.contains("division by zero"));
                assert_eq!(actual_status.unwrap_err(), expected);
                continue;
            }

            assert_eq!(actual, b"before\n[{id := 1}]\nafter\n");
            let (_, metrics, work) = actual_status.unwrap();
            let (_, _, expected_work) = expected_status.unwrap();
            let work = work.unwrap().work_units;
            assert_eq!(work, expected_work.unwrap().work_units);
            assert_eq!(metrics.vm_owned_query_materialize, usize::from(owning));
            assert_eq!(metrics.vm_query_callback_entries, usize::from(owning));
            assert_eq!(metrics.vm_query_callback_returns, usize::from(owning));
            assert_eq!(metrics.vm_query_publications, usize::from(owning));
            if owning {
                for max_work in 1..work {
                    let limits = ResourcePolicy { max_work, ..resources };
                    let (expected, prefix) = run(false, limits);
                    let (actual, output) = run(true, limits);
                    assert_eq!(output, prefix);
                    assert_eq!(actual.unwrap_err(), expected.unwrap_err(), "work {max_work}");
                }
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
