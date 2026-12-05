use super::*;
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser::parse,
    semantic::{prepare, Mode},
    CancellationToken, FsInput, HostCapabilities, HostCapability, HostEnvironment, RuntimeOptions,
};

const MAPPED_BIND: &str =
    include_str!("../../../../../benchmarks/qualification/transitus/actio-iii/mapped-bind.flx");

#[test]
fn native_context_map_and_bind_return_through_the_same_machine_and_force_time_grants() {
    let parsed = parse(MAPPED_BIND).unwrap();
    let checked = prepare(&parsed, Mode::Script).unwrap();
    let allow = HostCapabilities::NONE.with(HostCapability::ProcessId);
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..Default::default()
        };
        let run_metrics = |vm| {
            constructio::watch::during(|| {
                with_registrum(vm, || {
                    checked.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut Vec::new(),
                        options,
                        true,
                    )
                })
            })
            .unwrap()
        };
        let (old, _, old_work) = run_metrics(false);
        let (new, metrics, vm_work) = run_metrics(true);
        assert_eq!((old.status, new.status), (41, 41));
        assert_eq!(old_work.unwrap().work_units, vm_work.unwrap().work_units);
        assert_eq!(metrics.vm_image_entries, 1);
        assert_eq!(metrics.hir_dispatches + metrics.hir_root_action_entries, 0);
        assert_eq!(metrics.vm_context_action_constructed, 4);
        assert_eq!(metrics.vm_context_action_forced, 1);
        assert_eq!(metrics.vm_context_callback_entered, 2);
        assert_eq!(metrics.vm_context_callback_returned, 2);
        assert_eq!(metrics.vm_context_child_entered, 2);
        assert_eq!(metrics.vm_context_child_returned, 2);
        assert_eq!(metrics.vm_context_action_returned, 1);
        assert_eq!(metrics.vm_host_leaf_entered, 1);
        assert_eq!(metrics.vm_host_leaf_returned, 1);

        let run = |vm, grants, poll, work| {
            let mut output = Vec::new();
            let token = CancellationToken::new();
            let host = HostEnvironment {
                files: &mut FsInput,
                stdin: &mut std::io::empty(),
                arguments: &[],
                stdout: &mut output,
                capabilities: grants,
            };
            let mut options = options;
            options.resources.max_work = work;
            let result = constructio::watch::during(|| {
                with_registrum(vm, || match poll {
                    Some(count) => during_poll_countdown(count, || {
                        checked.run_in_host_cancellation(host, options, &token)
                    }),
                    None => checked.run_in_host(host, options),
                })
            });
            assert!(output.is_empty());
            result.map(|outcome| outcome.status)
        };
        for grants in [HostCapabilities::NONE, allow, HostCapabilities::NONE] {
            let vm = run(true, grants, None, options.resources.max_work);
            assert_eq!(vm, run(false, grants, None, options.resources.max_work));
            if grants == allow {
                assert_eq!(vm, Ok(41));
            } else {
                let error = vm.unwrap_err();
                assert_eq!(error.start, MAPPED_BIND.find("! sys.pid").unwrap());
                assert!(error.message.contains("host capability denied: process ID"));
            }
        }
        let mut completes = false;
        for poll in 0..125 {
            let got = run(true, allow, Some(poll), options.resources.max_work);
            assert_eq!(
                got,
                run(false, allow, Some(poll), options.resources.max_work),
                "force/callback cancellation poll {poll}"
            );
            completes |= got.is_ok();
        }
        assert!(completes);
        for work in 1..100 {
            assert_eq!(
                run(true, allow, None, work),
                run(false, allow, None, work),
                "force/callback logical work cutoff {work}"
            );
        }
    }
}

#[test]
fn valid_unproven_action_input_declines_before_effects() {
    // Despite its concrete type, an action formal is not a producer proof.
    let source = r#"
<< act
<< sys
f(x:n):n := + x 1n
wrap(child:!n):!n := act.map &f child
! =>
    source := ! =>
        pid := ! sys.pid
        + 18n (- pid pid)
    ! (wrap source)
"#;
    let parsed = parse(source).unwrap();
    let checked = prepare(&parsed, Mode::Script).unwrap();
    assert!(ExecutableModule::admit_actions(checked.execution_ir())
        .unwrap()
        .is_none());
    let run = |vm| {
        with_registrum(vm, || {
            checked.run_with_host_execution_metrics(
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut Vec::new(),
                RuntimeOptions::default(),
                true,
            )
        })
        .unwrap()
    };
    let (ref_result, _, ref_work) = run(false);
    let (actual, metrics, work) = run(true);
    assert_eq!((ref_result.status, actual.status), (19, 19));
    assert_eq!(ref_work.unwrap().work_units, work.unwrap().work_units);
    assert_eq!(metrics.hir_root_action_entries, 1);
    assert_eq!(metrics.vm_context_action_forced, 0);
}

#[test]
fn ordinary_bind_runs_typed_settlement_twice_without_memoizing_a_host_child() {
    let source = include_str!(
        "../../../../../benchmarks/qualification/transitus/actio-iii/typed-replay.flx"
    );
    let parsed = parse(source).unwrap();
    let checked = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            constructio::watch::during(|| {
                with_registrum(vm, || {
                    checked.run_with_host_execution_metrics(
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
                })
            })
            .unwrap()
        };
        let (reference, _, work) = run(false);
        let (actual, metrics, vm_work) = run(true);
        assert_eq!((reference.status, actual.status), (38, 38));
        assert_eq!(work.unwrap().work_units, vm_work.unwrap().work_units);
        assert_eq!(metrics.hir_dispatches + metrics.hir_root_action_entries, 0);
        assert_eq!(metrics.vm_context_action_forced, 2);
        assert_eq!(metrics.vm_context_action_returned, 2);
        assert_eq!(metrics.vm_context_callback_entered, 4);
        assert_eq!(metrics.vm_context_callback_returned, 4);
        assert_eq!(metrics.vm_context_child_returned, 2);
        assert_eq!(metrics.vm_boundary_caught, 2);
        assert_eq!(metrics.vm_recover_dispatched, 2);
        assert_eq!(metrics.vm_host_leaf_returned, 2);
    }
}

#[test]
fn bind_cannot_claim_an_opaque_callback_return_even_for_the_right_type() {
    let source = r#"
<< act
keep(value:!n):!n := value
! =>
    leaf := ! =>
        24n
    plan := act.bind &keep (act.pure leaf)
    ! plan
"#;
    let parsed = parse(source).unwrap();
    let checked = prepare(&parsed, Mode::Script).unwrap();
    assert!(ExecutableModule::admit_actions(checked.execution_ir())
        .unwrap()
        .is_none());
    let (result, metrics, _) = with_registrum(true, || {
        checked.run_with_host_execution_metrics(
            &mut FsInput,
            &mut std::io::empty(),
            &[],
            &mut Vec::new(),
            RuntimeOptions::default(),
            true,
        )
    })
    .unwrap();
    assert_eq!(result.status, 24);
    assert_eq!(metrics.hir_root_action_entries, 1);
    assert_eq!(metrics.vm_context_action_forced, 0);
}

#[test]
fn guarded_cleanup_success_and_cancel_cannot_enter_the_recursive_evaluator() {
    use crate::{OpenedInput, RuntimeInput};
    use std::{cell::Cell, io};

    struct Files<'a> {
        token: &'a CancellationToken,
        cancel: bool,
        calls: Vec<String>,
        drops: Rc<Cell<usize>>,
    }

    impl RuntimeInput for Files<'_> {
        fn open(&mut self, name: &str) -> io::Result<OpenedInput> {
            self.calls.push(name.to_owned());
            if name == "primary" {
                return Err(io::ErrorKind::NotFound.into());
            }
            assert_eq!(name, "cleanup");
            Ok(OpenedInput {
                reader: Box::new(Reader {
                    token: self.token.clone(),
                    cancel: self.cancel,
                    drops: self.drops.clone(),
                }),
                byte_len: Some(0),
            })
        }
    }

    struct Reader {
        token: CancellationToken,
        cancel: bool,
        drops: Rc<Cell<usize>>,
    }

    impl io::Read for Reader {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            if self.cancel {
                self.token.cancel();
            }
            Ok(0)
        }
    }

    impl Drop for Reader {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
        }
    }

    let source = include_str!("../../../../../tests/fixtures/effects/control/owned-cleanup.flx");
    let parsed = parse(source).unwrap();
    let checked = prepare(&parsed, Mode::Script).unwrap();
    assert!(ExecutableModule::admit_actions(checked.execution_ir())
        .unwrap()
        .is_some());
    for optimize in [false, true] {
        let run = |vm, cancel| {
            let token = CancellationToken::new();
            let drops = Rc::new(Cell::new(0));
            let mut files = Files {
                token: &token,
                cancel,
                calls: Vec::new(),
                drops: drops.clone(),
            };
            let mut output = Vec::new();
            let host = HostEnvironment {
                files: &mut files,
                stdin: &mut io::empty(),
                arguments: &[],
                stdout: &mut output,
                capabilities: HostCapabilities::NONE
                    .with(HostCapability::FileRead)
                    .with(HostCapability::ConsoleOutput),
            };
            let result = constructio::watch::during(|| {
                with_registrum(vm, || {
                    checked.run_in_host_cancellation(
                        host,
                        RuntimeOptions {
                            optimize,
                            ..Default::default()
                        },
                        &token,
                    )
                })
            });
            assert_eq!(files.calls, ["primary", "cleanup"]);
            assert_eq!(drops.get(), 1);
            if cancel {
                assert!(output.is_empty());
                assert!(token.is_cancelled());
            } else {
                assert_eq!(output, b"primary failure\n");
            }
            result.map(|run| run.status)
        };
        assert_eq!(run(true, false), run(false, false));
        assert_eq!(run(true, true), run(false, true));
    }
}

const ACTION_FUNCTOR: &str =
    include_str!("../../../../../tests/fixtures/consummatio/contextual-action-map.flx");

const ACTION_FUNCTOR_FAILURE: &str = r#"
map(f:~a -> ~b, x:~m[~a]):~m[~b] | functor ~m := @: f x
fail(x:z):z := // x 0z
!^ =>
    child := ! =>
        printed := ! print "source"
        3z
    doomed := map &fail child
    ! print "constructed"
    ! print (! doomed)
    ! print "after"
"#;

const DYNAMIC_ACTIONS: &str =
    include_str!("../../../../../tests/fixtures/consummatio/dynamic-action-map-bind.flx");

#[test]
fn action_functor_matches_reference_work_polls_and_effects() {
    let map_reference =
        include_str!("../../../../../tests/fixtures/consummatio/lexical-action-map-reference.flx");
    let native_map_reference =
        include_str!("../../../../../tests/fixtures/consummatio/native-action-map.flx");
    let deferred_callback =
        include_str!("../../../../../tests/fixtures/consummatio/deferred-action-map-callback.flx");
    let stream_fold =
        include_str!("../../../../../tests/fixtures/consummatio/action-stream-fold-callback.flx");
    let stream_fold_failure = stream_fold.replace("+ a x", "// a (- x 2n)");
    let sequence_map =
        include_str!("../../../../../tests/fixtures/consummatio/action-sequence-map-callback.flx");
    let sequence_map_failure = sequence_map.replace("+ x 1z", "// x 0z");
    let deferred_callback_failure = deferred_callback.replace("+ x 1z", "// x 0z");
    let native_map_failure = native_map_reference.replace("+ x 1z", "// x 0z");
    let map_reference_failure = map_reference.replace("+ x 1z", "// x 0z");
    let pure_reference = r#"
inc(x:n):n := + x 1n
lift(f:~a -> ~b): ~m[~a] -> ~m[~b] | functor ~m := @ &@: f
! =>
    child := ! =>
        6n
    mapped := @ (lift &inc) child
    ! mapped
"#;
    let bind_failure = DYNAMIC_ACTIONS.replace("+ x 10z", "// x 0z");
    for (source, expected) in [
        (stream_fold, b"source\n6\n".as_slice()),
        (&stream_fold_failure, b"source\n".as_slice()),
        (sequence_map, b"source\n[2 5]\nsource\n[]\n".as_slice()),
        (&sequence_map_failure, b"source\n".as_slice()),
        (
            ACTION_FUNCTOR,
            b"constructed\nsource\n7\nsource\n7\nsource\n10\n".as_slice(),
        ),
        (
            map_reference,
            b"constructed\nsource\n7\nsource\n7\nsource\n8\nsource\n9\n?1 4\n[5 7]\n".as_slice(),
        ),
        (&map_reference_failure, b"constructed\nsource\n".as_slice()),
        (pure_reference, b"".as_slice()),
        (
            native_map_reference,
            b"constructed\nsource\n7\nsource\n7\nsource\n9\nsource\n11\n".as_slice(),
        ),
        (
            deferred_callback,
            b"constructed\nouter\nsource\n7\nouter\nsource\n7\n".as_slice(),
        ),
        (
            &deferred_callback_failure,
            b"constructed\nouter\nsource\n".as_slice(),
        ),
        (&native_map_failure, b"constructed\nsource\n".as_slice()),
        (ACTION_FUNCTOR_FAILURE, b"constructed\nsource\n".as_slice()),
        (
            DYNAMIC_ACTIONS,
            b"constructed\nsource\nnext\n14\nsource\nnext\n14\n".as_slice(),
        ),
        (&bind_failure, b"constructed\nsource\nnext\n".as_slice()),
    ] {
        let syntax = parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, work, poll| {
                let mut output = Vec::new();
                let token = CancellationToken::new();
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
                                    resources: crate::ResourcePolicy {
                                        max_work: work,
                                        ..Default::default()
                                    },
                                },
                                &token,
                            )
                            .map(|result| result.status)
                    })
                };
                let outcome = match poll {
                    Some(poll) => during_poll_countdown(poll, &mut execute),
                    None => execute(),
                };
                (outcome, output)
            };
            let full = run(ExecutionBackend::Hir, usize::MAX, None);
            assert_eq!(full.1, expected);
            assert_eq!(run(ExecutionBackend::Vm, usize::MAX, None), full);
            for measure_poll in [false, true] {
                let mut completed = false;
                for cutoff in usize::from(!measure_poll)..=512 {
                    let (work, poll) = if measure_poll {
                        (usize::MAX, Some(cutoff))
                    } else {
                        (cutoff, None)
                    };
                    let reference = run(ExecutionBackend::Hir, work, poll);
                    assert_eq!(
                        run(ExecutionBackend::Vm, work, poll),
                        reference,
                        "optimize={optimize} work={work} poll={poll:?}"
                    );
                    if reference == full {
                        completed = true;
                        break;
                    }
                }
                assert!(completed);
            }
        }
    }
}
