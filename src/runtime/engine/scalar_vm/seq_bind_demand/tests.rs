//! The sequence cursor shares the native-demand ABI and canonical flatten
//! buffer. Compare all logical work and cancellation boundaries independently.
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend, FsInput, RuntimeOptions,
};

const VALUES: &str =
    include_str!("../../../../../tests/fixtures/consummatio/sequence-bind-values.flx");
const NESTED: &str =
    include_str!("../../../../../tests/fixtures/consummatio/sequence-bind-nested.flx");
const ACTIONS: &str =
    include_str!("../../../../../tests/fixtures/consummatio/sequence-bind-actions.flx");
const EMPTY_FAULT: &str =
    include_str!("../../../../../tests/fixtures/consummatio/sequence-bind-empty-factory-fault.flx");
const FIRST_FAULT: &str =
    include_str!("../../../../../tests/fixtures/consummatio/sequence-bind-first-fault.flx");
const SHAPE_FAULT: &str =
    include_str!("../../../../../tests/fixtures/consummatio/sequence-bind-shape-fault.flx");
const SHAPED: &str = "<< arr\nchecked(a:array[z | ~f...]):array[z | ~f...] := arr.axes [2n 1n] a\nexpand(a:array[z]):[array[z]] := [(checked a)]\nsamples := [(form [2n 2n] [1z 2z 3z 4z])]\n!^ =>\n    ! print (@>> &expand samples)\n";

#[test]
fn sequence_bind_owns_generic_captured_partial_nested_and_suspended_values() {
    for (source, expected) in [
        (
            VALUES,
            "[{value := ?1 1} {value := ?1 1} {value := ?0} {value := ?0}]\n[11 -9 12 -8]\n[8 9]\n",
        ),
        (NESTED, "[1 11 -1 9 2 12 -2 8]\n[]\n"),
        (ACTIONS, "begin\n1\n1\n2\n(2, 2, 3)\nend\n"),
        (SHAPED, "[array [2 2] [1 3 2 4]]\n"),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let (result, metrics, logical) = backend
                    .during(|| {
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
                    })
                    .unwrap_or_else(|error| panic!("{backend:?}: {error}; {source}"));
                assert_eq!(result.status, 0);
                assert_eq!(output, expected.as_bytes());
                (metrics, logical.unwrap().work_units)
            };
            let (reference, work) = run(ExecutionBackend::Hir);
            let (vm, actual) = run(ExecutionBackend::Vm);
            assert!(reference.hir_dispatches > 0);
            assert_eq!(actual, work);
            assert!(vm.vm_sequence_bind_owned > 0);
            assert_eq!(vm.vm_sequence_bind_owned, vm.vm_sequence_bind_publications);
            assert_eq!(
                vm.vm_sequence_bind_callback_entries,
                vm.vm_sequence_bind_callback_returns
            );
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);
            if source == SHAPED {
                assert!(vm.vm_shape_returns > 0);
            }
        }
    }
}

#[test]
fn sequence_bind_preserves_every_work_cutoff_and_first_failure() {
    for source in [
        VALUES,
        NESTED,
        ACTIONS,
        SHAPED,
        EMPTY_FAULT,
        FIRST_FAULT,
        SHAPE_FAULT,
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, cutoff| {
                let mut output = Vec::new();
                let mut options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                options.resources.max_work = cutoff;
                let result = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                        )
                    })
                    .map(|result| result.status);
                (result, output)
            };
            let expected = run(ExecutionBackend::Hir, 1_000_000);
            if [EMPTY_FAULT, FIRST_FAULT, SHAPE_FAULT].contains(&source) {
                assert_eq!(expected.1, b"before\n");
                let error = expected.0.as_ref().unwrap_err();
                assert!(error.message.contains(if source == SHAPE_FAULT {
                    "array result frame"
                } else {
                    "division by zero"
                }));
            }
            assert_eq!(run(ExecutionBackend::Vm, 1_000_000), expected, "{source}");
            let mut reached = false;
            for cutoff in 1..=2048 {
                let reference = run(ExecutionBackend::Hir, cutoff);
                assert_eq!(
                    run(ExecutionBackend::Vm, cutoff),
                    reference,
                    "optimize={optimize}, work={cutoff}; {source}"
                );
                if reference == expected {
                    reached = true;
                    break;
                }
            }
            assert!(reached, "keep complete work sweeps bounded; {source}");
        }
    }
}

#[test]
fn sequence_bind_preserves_every_controlled_cancellation_checkpoint() {
    for source in [
        VALUES,
        NESTED,
        ACTIONS,
        SHAPED,
        EMPTY_FAULT,
        FIRST_FAULT,
        SHAPE_FAULT,
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, cutoff| {
                let token = CancellationToken::new();
                let mut output = Vec::new();
                let mut execute = || {
                    backend.during(|| {
                        prepared
                            .run_with_host_cancellation(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                RuntimeOptions {
                                    optimize,
                                    ..RuntimeOptions::default()
                                },
                                &token,
                            )
                            .map(|result| result.status)
                    })
                };
                let result = match cutoff {
                    Some(cutoff) => during_poll_countdown(cutoff, execute),
                    None => execute(),
                };
                (result, output)
            };
            let expected = run(ExecutionBackend::Hir, None);
            assert_eq!(run(ExecutionBackend::Vm, None), expected, "{source}");
            let mut reached = false;
            for cutoff in 0..2048 {
                let reference = run(ExecutionBackend::Hir, Some(cutoff));
                assert_eq!(
                    run(ExecutionBackend::Vm, Some(cutoff)),
                    reference,
                    "optimize={optimize}, cancellation poll={cutoff}; {source}"
                );
                if reference == expected {
                    reached = true;
                    break;
                }
                assert_eq!(
                    reference.0.as_ref().unwrap_err().message,
                    "R0001: execution cancelled"
                );
                assert!(expected.1.starts_with(&reference.1));
            }
            assert!(
                reached,
                "keep complete cancellation sweeps bounded; {source}"
            );
        }
    }
}

#[test]
fn sequence_bind_reserves_each_returned_prefix_before_charging_or_advancing() {
    let source = "expand(x:z):[z] := [x x x]\n!^ =>\n    ! print \"before\"\n    ! print (@>> &expand [1z 2z])\n    ! print \"after\"\n";
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        for max_elements in 2..=8 {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let mut options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                options.resources.max_elements = max_elements;
                let result = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                        )
                    })
                    .map(|result| result.status);
                (result, output)
            };
            let expected = run(ExecutionBackend::Hir);
            assert_eq!(
                run(ExecutionBackend::Vm),
                expected,
                "optimize={optimize}, collection limit={max_elements}"
            );
            if max_elements < 6 {
                assert_eq!(expected.1, b"before\n");
                assert!(expected.0.unwrap_err().message.contains("collection limit"));
            } else {
                assert_eq!(
                    expected,
                    (Ok(0), b"before\n[1 1 1 2 2 2]\nafter\n".to_vec())
                );
            }
        }
    }
}
