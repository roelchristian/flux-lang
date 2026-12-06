use super::{constructio::watch, with_registrum};
use crate::{
    hir_eval::cancellation::during_poll_countdown, parser::parse, semantic, CancellationToken,
    FsInput, HostCapabilities, HostCapability, HostEnvironment, RuntimeOptions,
};

const MIXED: &str =
    include_str!("../../../../benchmarks/qualification/transitus/actio-ii/mixed.flx");
const RETURNED: &str =
    include_str!("../../../../benchmarks/qualification/transitus/actio-ii/returned-action.flx");
const DEPTH: &str =
    include_str!("../../../../benchmarks/qualification/transitus/actio-ii/depth-work.flx");
const GUARDED: &str =
    include_str!("../../../../benchmarks/qualification/transitus/actio-ii/guarded-pid.flx");

#[test]
fn plain_action_cohort_owns_nested_forces_and_action_valued_returns() {
    for (source, exit, forces, direct_calls) in
        [(MIXED, 17, 2, 3), (RETURNED, 21, 2, 2), (DEPTH, 7, 13, 13)]
    {
        let parsed = parse(source).unwrap();
        let checked = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |vm| {
                let mut output = Vec::new();
                let result = watch::during(|| {
                    with_registrum(vm, || {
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
                    })
                })
                .unwrap();
                assert!(output.is_empty());
                result
            };
            let (old, _, old_work) = run(false);
            let (new, vm, new_work) = run(true);
            assert_eq!((old.status, new.status), (exit, exit));
            assert_eq!(old_work.unwrap().work_units, new_work.unwrap().work_units);
            assert_eq!(vm.vm_image_entries, 1);
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.vm_root_action_constructed, 1);
            assert_eq!(vm.vm_root_action_forced, 1);
            assert_eq!(vm.vm_nested_action_constructed, forces);
            assert_eq!(vm.vm_nested_action_entered, forces);
            assert_eq!(vm.vm_nested_action_returned, forces);
            assert_eq!(vm.vm_direct_calls, direct_calls);
        }
    }
}

#[test]
fn the_nested_vm_force_uses_current_host_grants_and_preserves_fault_checkpoints() {
    let parsed = parse(GUARDED).unwrap();
    let checked = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
    let allow = HostCapabilities::NONE.with(HostCapability::ProcessId);
    let span = GUARDED.find("! sys.pid").unwrap();
    for optimize in [false, true] {
        let run = |vm, grants, poll| {
            let token = CancellationToken::new();
            let mut output = Vec::new();
            let host = HostEnvironment {
                files: &mut FsInput,
                stdin: &mut std::io::empty(),
                arguments: &[],
                stdout: &mut output,
                capabilities: grants,
            };
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let result = watch::during(|| {
                with_registrum(vm, || match poll {
                    None => checked.run_in_host(host, options),
                    Some(count) => during_poll_countdown(count, || {
                        checked.run_in_host_cancellation(host, options, &token)
                    }),
                })
            });
            assert!(output.is_empty());
            result.map(|value| value.status)
        };
        for grants in [HostCapabilities::NONE, allow, HostCapabilities::NONE] {
            let actual = run(true, grants, None);
            assert_eq!(actual, run(false, grants, None));
            if grants == allow {
                assert_eq!(actual, Ok(19));
            } else {
                let error = actual.unwrap_err();
                assert_eq!(error.start, span);
                assert!(error.message.contains("host capability denied: process ID"));
            }
        }
        let mut completed = false;
        for count in 0..70 {
            let actual = run(true, allow, Some(count));
            assert_eq!(
                actual,
                run(false, allow, Some(count)),
                "cancellation poll {count}"
            );
            completed |= actual.is_ok();
        }
        assert!(completed);
    }
    with_registrum(true, || {
        let (exit, vm, _) = checked
            .run_with_host_execution_metrics(
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut Vec::new(),
                RuntimeOptions::default(),
                true,
            )
            .unwrap();
        assert_eq!(exit.status, 19);
        assert_eq!(vm.vm_host_leaf_entered, 1);
        assert_eq!(vm.vm_host_leaf_returned, 1);
        assert_eq!(vm.vm_nested_action_returned, 1);
        assert_eq!(vm.hir_dispatches + vm.hir_root_action_entries, 0);
    });
}

#[cfg(not(feature = "vm-only-qualification"))]
#[test]
fn checked_effect_bounds_preserve_current_grants_and_force_checkpoints() {
    use crate::ExecutionBackend;

    const SOURCE: &str = r#"<< "sys"
pass(plan: !{~e} n): !{~e} n := plan
process(tag:n): !{process_id} n := sys.pid
pending : !{process_id} n := pass (process 1n)
!^ =>
    first := ! pending
    second := ! pending
    19n
"#;
    let parsed = parse(SOURCE).unwrap();
    let checked = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
    let allow = HostCapabilities::NONE.with(HostCapability::ProcessId);
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let run = |backend: ExecutionBackend, capabilities, poll| {
            let token = CancellationToken::new();
            let mut output = Vec::new();
            let host = HostEnvironment {
                files: &mut FsInput,
                stdin: &mut std::io::empty(),
                arguments: &[],
                stdout: &mut output,
                capabilities,
            };
            let result = backend.during(|| match poll {
                None => checked.run_in_host(host, options),
                Some(count) => during_poll_countdown(count, || {
                    checked.run_in_host_cancellation(host, options, &token)
                }),
            });
            assert!(output.is_empty());
            result.map(|exit| exit.status)
        };
        for grants in [HostCapabilities::NONE, allow, HostCapabilities::NONE] {
            let actual = run(ExecutionBackend::Vm, grants, None);
            assert_eq!(actual, run(ExecutionBackend::Hir, grants, None));
            if grants == allow {
                assert_eq!(actual, Ok(19));
            } else {
                let denied = actual.unwrap_err();
                assert!(denied
                    .message
                    .contains("host capability denied: process ID"));
            }
        }
        let mut completed = false;
        for count in 0..64 {
            let actual = run(ExecutionBackend::Vm, allow, Some(count));
            assert_eq!(
                actual,
                run(ExecutionBackend::Hir, allow, Some(count)),
                "cancellation poll {count}"
            );
            completed |= actual.is_ok();
        }
        assert!(completed);
    }
}

#[test]
fn exceptio_failure_is_settled_before_the_action_result_reaches_its_caller() {
    let source =
        include_str!("../../../../benchmarks/qualification/transitus/actio-ii/typed-return.flx");
    let parsed = parse(source).unwrap();
    let checked = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            watch::during(|| {
                with_registrum(vm, || {
                    checked.run_with_host_execution_metrics(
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
                })
            })
            .unwrap()
        };
        let (reference, _, reference_work) = run(false);
        let (candidate, vm, work) = run(true);
        assert_eq!((reference.status, candidate.status), (21, 21));
        assert_eq!(reference_work.unwrap().work_units, work.unwrap().work_units);
        assert_eq!(vm.hir_dispatches + vm.hir_root_action_entries, 0);
        assert_eq!(vm.vm_image_entries, 1);
        assert_eq!(vm.vm_nested_action_returned, 4);
        assert_eq!(vm.vm_raise, 1);
        assert_eq!(vm.vm_boundary_caught, 1);
        assert_eq!(vm.vm_recover_dispatched, 1);
        assert_eq!(vm.vm_recover_success, 1);
    }
}

#[test]
fn nested_action_and_seeded_returns_share_control_scope_ownership() {
    let source = include_str!(
        "../../../../benchmarks/qualification/transitus/ordered-return-join/actio-seeded-control.flx"
    );
    let parsed = parse(source).unwrap();
    let checked = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            let mut output = Vec::new();
            let result = watch::during(|| {
                with_registrum(vm, || {
                    checked.run_with_host_execution_metrics(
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
                })
            })
            .unwrap();
            assert!(output.is_empty());
            result
        };
        let (old, _, old_work) = run(false);
        let (new, metrics, new_work) = run(true);
        assert_eq!((old.status, new.status), (42, 42));
        assert_eq!(old_work.unwrap().work_units, new_work.unwrap().work_units);
        assert_eq!(metrics.hir_dispatches, 0);
        assert_eq!(metrics.hir_root_action_entries, 0);
        assert_eq!(metrics.vm_nested_action_returned, 2);
        assert_eq!(metrics.vm_seeded_sites, 1);
        assert_eq!(metrics.vm_boundary_caught, 1);
        assert_eq!(metrics.vm_recover_dispatched, 1);
    }
}

#[test]
fn return_depth_counts_only_published_force_and_ordinary_entries() {
    use super::{
        actio::ForceSlots, Activation, BlockLease, BlockReturn, Continuation, Return, ReturnStack,
    };
    use crate::{
        hir::{
            executable::{ActionBlock, FunctionId, Pc, Reg},
            ExprId, Span,
        },
        hir_eval::{resources::TrackedVec, Action},
    };
    use std::rc::Rc;

    fn activation(id: u32) -> Activation {
        Activation {
            function: FunctionId(id),
            pc: Pc(0),
            env: 0,
            base: 0,
            scopes_base: 0,
            fresh: false,
            retained: 0,
            embedded_guard: None,
        }
    }
    fn force(id: u32) -> BlockReturn {
        BlockReturn {
            caller: activation(id),
            dest: Reg(0),
            target: ActionBlock {
                scope: ExprId(0),
                function: FunctionId(id),
            },
            lease: BlockLease {
                mark: 0,
                force_span: Span::default(),
                frame_free: true,
            },
            _action: Rc::new(Action::Library(crate::hir::CoreOp::SysPid, Vec::new())),
        }
    }
    let mut forces = TrackedVec::new();
    let mut returns = ReturnStack {
        ordinary: TrackedVec::new(),
        force: ForceSlots::Tracked(&mut forces),
    };
    assert_eq!(returns.depth(), 0);
    returns
        .prepare_force(Span::default())
        .map_err(crate::hir_eval::engine::control::Control::into_error)
        .unwrap();
    assert_eq!(returns.depth(), 0);
    returns.push_force(force(1));
    assert_eq!(returns.depth(), 1);
    returns
        .prepare_force(Span::default())
        .map_err(crate::hir_eval::engine::control::Control::into_error)
        .unwrap();
    assert_eq!(returns.depth(), 1);
    returns.push_force(force(2));
    assert_eq!(returns.depth(), 2);
    returns
        .push_call(
            Continuation {
                caller: activation(3),
                dest: Reg(0),
                mark: 0,
                frame_free: true,
            },
            Span::default(),
        )
        .map_err(crate::hir_eval::engine::control::Control::into_error)
        .unwrap();
    assert_eq!(returns.depth(), 3);
    assert!(
        matches!(returns.pop(), Return::Ordinary(owner) if owner.caller.function == FunctionId(3))
    );
    assert_eq!(returns.depth(), 2);
    assert!(
        matches!(returns.pop(), Return::Force(owner) if owner.target.function == FunctionId(2))
    );
    assert_eq!(returns.depth(), 1);
    assert!(
        matches!(returns.pop(), Return::Force(owner) if owner.target.function == FunctionId(1))
    );
    assert_eq!(returns.depth(), 0);
}
