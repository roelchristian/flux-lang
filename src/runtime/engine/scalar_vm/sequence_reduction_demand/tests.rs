use super::*;
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, FsInput, RuntimeOptions,
};

const SCANS: &str = r#"delta(a:z,b:z):z := - a b
broken(a:z,b:z):z := :z (/ a b)
rows(a:.{value:z},b:.{value:z}):.{value:z} := .{value := - (.value a) (.value b)}
empty : [z] := []
scan := &delta\
!^ =>
    ! print (broken\ empty, broken\ [9z], @ scan [10z 3z 2z], *\ [2z 3z 5z])
    ! print (rows\ [.{value := 9z} .{value := 4z} .{value := 1z}])
"#;

const FAULT: &str = r#"divide(a:z,b:z):z := :z (/ a b)
!^ =>
    ! print "before"
    ! print (divide\ [8z 2z 0z 2z])
"#;

const REDUCE_FAULT: &str = r#"divide(a:z,b:z):z := :z (/ a b)
!^ =>
    ! print "before"
    ! print (@/ &divide [8z 2z 0z 2z])
"#;

#[test]
fn inclusive_scan_preserves_prefix_order_and_skips_empty_and_singleton_callbacks() {
    let parsed = parser::parse(SCANS).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let measure = |backend: ExecutionBackend| {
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
                .unwrap();
            assert_eq!(result.status, 0);
            assert_eq!(
                output,
                b"([], [9], [10 7 5], [2 6 30])\n[{value := 9} {value := 5} {value := 4}]\n"
            );
            (logical.unwrap().work_units, metrics)
        };
        let (reference, _) = measure(ExecutionBackend::Hir);
        let (actual, vm) = measure(ExecutionBackend::Vm);
        assert_eq!(actual, reference);
        assert_eq!(vm.vm_inclusive_scan_publications, 5);
        assert_eq!(vm.vm_inclusive_scan_callback_entries, 10);
        assert_eq!(vm.vm_inclusive_scan_callback_returns, 10);
        assert_eq!(vm.hir_dispatches, 0);
        assert_eq!(vm.hir_fallback_dispatches, 0);
    }
}

#[test]
fn sequence_reductions_match_first_failure_and_each_work_and_cancellation_cutoff() {
    for source in [SCANS, FAULT, REDUCE_FAULT] {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let base = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run = |backend: ExecutionBackend, max_work, poll| {
                let mut output = Vec::new();
                let mut options = base;
                options.resources.max_work = max_work;
                let token = CancellationToken::new();
                let mut execute = || {
                    backend.during(|| {
                        prepared
                            .run_with_host_cancellation(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                options,
                                &token,
                            )
                            .map(|result| result.status)
                    })
                };
                let result = match poll {
                    Some(n) => during_poll_countdown(n, execute),
                    None => execute(),
                };
                (output, result)
            };
            let full_work = base.resources.max_work;
            let expected = run(ExecutionBackend::Hir, full_work, None);
            assert_eq!(run(ExecutionBackend::Vm, full_work, None), expected);
            if source != SCANS {
                assert_eq!(expected.0, b"before\n");
                assert!(expected
                    .1
                    .as_ref()
                    .unwrap_err()
                    .message
                    .contains("division by zero"));
            }
            assert!((1..=512).any(|work| {
                let reference = run(ExecutionBackend::Hir, work, None);
                assert_eq!(
                    run(ExecutionBackend::Vm, work, None),
                    reference,
                    "work={work}"
                );
                reference == expected
            }));
            assert!((0..512).any(|poll| {
                let reference = run(ExecutionBackend::Hir, full_work, Some(poll));
                assert_eq!(
                    run(ExecutionBackend::Vm, full_work, Some(poll)),
                    reference,
                    "poll={poll}"
                );
                reference == expected
            }));
        }
    }
}

#[test]
fn abandoned_inclusive_scan_releases_the_reserved_prefix_and_signature() {
    use super::super::map_demand::signature_storage_tests::{with_eval, SPAN};
    use crate::{hir_eval::function, types::Prim};

    with_eval(RuntimeOptions::default(), |eval, scope| {
        let item = Box::new(Type::Prim(Prim::Z));
        let signature = Type::Fun(item.clone(), Box::new(Type::Fun(item.clone(), item)));
        let first = V::Exact(crate::hir_eval::Exact::integer(
            1,
            crate::hir_eval::Domain::Integer,
        ));
        let source: SharedValues<V> = vec![first.clone(), first.clone()].into();
        let total = source.len() * size_of::<V>() + type_heap_bytes(&signature).unwrap();
        let scan = Reduction {
            output: ReductionOutput::Prefix(ValueBuilder::try_slots(source.len()).unwrap()),
            source,
            reducer: function(Function::Core(CoreOp::Add, signature.clone(), None)),
            signature,
            signature_storage: None,
            next: 1,
            span: SPAN,
        };
        let step = scan
            .append(eval, first)
            .map_err(Control::into_error)
            .unwrap();
        assert!(matches!(
            step,
            NativeStep::Call(_, NativePending::SequenceReduction(_))
        ));
        assert_eq!(scope.tracked_live_bytes(), total);
        drop(step);
        assert_eq!(scope.tracked_live_bytes(), 0);
    });
}
