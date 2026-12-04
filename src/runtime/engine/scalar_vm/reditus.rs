use super::with_registrum;
use crate::{
    hir_eval::cancellation::during_poll_countdown, parser::parse, semantic, FsInput,
    ResourcePolicy, RuntimeOptions,
};

const MIXED: &str = include_str!("../../../../benchmarks/qualification/transitus/reditus.flx");

#[test]
fn forced_block_waits_for_ordinary_direct_and_indirect_returns() {
    let syntax = parse(MIXED).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |enabled, max_work| {
            with_registrum(enabled, || {
                let mut output = Vec::new();
                let result = prepared.run_with_host_execution_metrics(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut output,
                    RuntimeOptions {
                        optimize,
                        resources: ResourcePolicy {
                            max_work,
                            ..ResourcePolicy::default()
                        },
                    },
                    true,
                );
                assert!(output.is_empty());
                result
            })
        };
        let (reference, _, ref_resources) = run(false, ResourcePolicy::default().max_work).unwrap();
        let (actual, vm, vm_resources) = run(true, ResourcePolicy::default().max_work).unwrap();
        assert_eq!(reference.status, 25);
        assert_eq!(actual.status, reference.status);
        assert_eq!(vm.vm_image_entries, 1);
        assert_eq!(vm.hir_dispatches, 0);
        assert_eq!(vm.hir_root_action_entries, 0);
        assert_eq!(vm.hir_fallback_dispatches, 0);
        assert_eq!(vm.vm_root_action_forced, 1);
        assert_eq!(vm.vm_nested_action_constructed, 1);
        assert_eq!(vm.vm_nested_action_entered, 2);
        assert_eq!(vm.vm_nested_action_returned, 2);
        assert_eq!(vm.vm_direct_calls, 3);
        assert_eq!(vm.vm_indirect_calls, 3);
        let work = ref_resources.unwrap().work_units;
        assert_eq!(vm_resources.unwrap().work_units, work);
        for limit in 1..work {
            assert_eq!(
                run(true, limit).unwrap_err(),
                run(false, limit).unwrap_err(),
                "first exhausted authored expression at {limit}",
            );
        }
    }
}

#[test]
fn fatal_callee_and_controlled_polls_do_not_resume_the_force() {
    let source = MIXED
        .replace("inc(x:n):n := + x 1n", "inc(x:n):n := % x (- x 4n)")
        .replace("early := plus3 2n", "early := 3n");
    let syntax = parse(&source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |enabled, poll| {
            with_registrum(enabled, || {
                let mut output = Vec::new();
                let mut evaluate = || {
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
                };
                let result = match poll {
                    Some(count) => during_poll_countdown(count, evaluate),
                    None => evaluate(),
                };
                assert!(output.is_empty());
                result.unwrap_err()
            })
        };
        let fatal = run(false, None);
        assert_eq!(fatal.start, source.find("% x").unwrap());
        assert_eq!(run(true, None), fatal);
        for poll in 0..40 {
            assert_eq!(run(true, Some(poll)), run(false, Some(poll)), "poll {poll}");
        }
    }
}

#[test]
fn forced_body_keeps_ordinary_tail_and_nontail_calls_off_the_native_stack() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let source = r#"
count(n:n):n := ? =>
    = n 0n : 0n
    _ : + 1n (count (- n 1n))
loop(n:n):n := ? =>
    = n 0n : 7n
    _ : loop (- n 1n)
! =>
    a := ! =>
        + (count 103n) (loop 12000n)
    ! a
"#;
            let syntax = parse(source).unwrap();
            let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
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
                assert_eq!(exit.status, 110);
                assert_eq!(vm.hir_dispatches, 0);
                assert_eq!(vm.hir_root_action_entries, 0);
                assert_eq!(vm.vm_nested_action_returned, 1);
                assert_eq!(vm.vm_tail_transfers, 12000);
            });
        })
        .unwrap()
        .join()
        .unwrap();
}
