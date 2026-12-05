//! General Filter semantic and custody regressions.
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend, FsInput, RuntimeOptions,
};
const FORMS: &str =
    include_str!("../../../../../tests/fixtures/consummatio/filter-callable-forms.flx");
const RECORDS: &str =
    include_str!("../../../../../tests/fixtures/consummatio/filter-record-table.flx");
const EMPTY_FAULT: &str =
    include_str!("../../../../../tests/fixtures/consummatio/filter-empty-factory-fault.flx");
const FIRST_FAULT: &str =
    include_str!("../../../../../tests/fixtures/consummatio/filter-first-fault.flx");
const SHAPE_FAULT: &str =
    include_str!("../../../../../tests/fixtures/consummatio/filter-shape-fault.flx");
const MASK_FAULT: &str =
    include_str!("../../../../../tests/fixtures/consummatio/filter-mask-fault.flx");

#[test]
fn general_filter_owns_captured_bound_native_generic_table_and_mask_domains() {
    for (source, golden) in [
        (
            FORMS,
            include_str!("../../../../../tests/fixtures/consummatio/filter-callable-forms.stdout"),
        ),
        (
            RECORDS,
            include_str!("../../../../../tests/fixtures/consummatio/filter-record-table.stdout"),
        ),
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
                assert_eq!(output, golden.as_bytes());
                (metrics, logical.unwrap().work_units)
            };
            let (_, work) = run(ExecutionBackend::Hir);
            let (vm, actual) = run(ExecutionBackend::Vm);
            assert_eq!(actual, work);
            assert_eq!(vm.vm_filter_owned, 4);
            assert_eq!(vm.vm_filter_publications, 4);
            assert_eq!(
                vm.vm_filter_callback_entries,
                if source == FORMS { 17 } else { 6 }
            );
            assert_eq!(vm.vm_filter_callback_entries, vm.vm_filter_callback_returns);
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);
        }
    }
}

#[test]
fn general_filter_preserves_every_work_and_cancellation_boundary_and_first_failure() {
    for source in [
        FORMS,
        RECORDS,
        EMPTY_FAULT,
        FIRST_FAULT,
        SHAPE_FAULT,
        MASK_FAULT,
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let work_run = |backend: ExecutionBackend, cutoff| {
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
            let expected = work_run(ExecutionBackend::Hir, 1_000_000);
            assert_eq!(
                work_run(ExecutionBackend::Vm, 1_000_000),
                expected,
                "{source}"
            );
            if [EMPTY_FAULT, FIRST_FAULT, SHAPE_FAULT, MASK_FAULT].contains(&source) {
                assert_eq!(expected.1, b"before\n");
                assert!(expected
                    .0
                    .as_ref()
                    .unwrap_err()
                    .message
                    .contains(match source {
                        s if s == SHAPE_FAULT => "array result frame",
                        s if s == MASK_FAULT => "mask length differs",
                        _ => "division by zero",
                    }));
            }
            let mut reached = false;
            for cutoff in 1..=2048 {
                let reference = work_run(ExecutionBackend::Hir, cutoff);
                assert_eq!(
                    work_run(ExecutionBackend::Vm, cutoff),
                    reference,
                    "optimize={optimize}, work={cutoff}; {source}"
                );
                if reference == expected {
                    reached = true;
                    break;
                }
            }
            assert!(reached);
            let poll_run = |backend: ExecutionBackend, cutoff| {
                let mut output = Vec::new();
                let token = CancellationToken::new();
                let mut run = || {
                    backend
                        .during(|| {
                            prepared.run_with_host_cancellation(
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
                        })
                        .map(|result| result.status)
                };
                let result = match cutoff {
                    Some(n) => during_poll_countdown(n, run),
                    None => run(),
                };
                (result, output)
            };
            let expected = poll_run(ExecutionBackend::Hir, None);
            assert_eq!(poll_run(ExecutionBackend::Vm, None), expected);
            let mut reached = false;
            for cutoff in 0..2048 {
                let reference = poll_run(ExecutionBackend::Hir, Some(cutoff));
                assert_eq!(
                    poll_run(ExecutionBackend::Vm, Some(cutoff)),
                    reference,
                    "optimize={optimize}, poll={cutoff}; {source}"
                );
                if reference == expected {
                    reached = true;
                    break;
                }
                assert_eq!(
                    reference.0.as_ref().unwrap_err().message,
                    "R0001: execution cancelled"
                );
            }
            assert!(reached);
        }
    }
}

#[test]
fn general_filter_empty_sources_do_not_apply_predicates_or_change_table_schema() {
    let source = "never(value:z):b := = (// 1z 0z) value\nempty:[z] := []\nrows:#.{id:z} := #[]\n!^ =>\n    ! print (?: &never empty)\n    ! print (?: [] rows)\n";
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
                .unwrap();
            assert_eq!(result.status, 0);
            (output, metrics, logical.unwrap().work_units)
        };
        let (expected, _, work) = run(ExecutionBackend::Hir);
        let (actual, vm, actual_work) = run(ExecutionBackend::Vm);
        assert_eq!(actual, expected);
        assert_eq!(actual_work, work);
        assert_eq!(vm.vm_filter_callback_entries, 0);
        assert_eq!(vm.vm_filter_publications, 2);
        assert_eq!(vm.hir_dispatches, 0);
    }
}

mod storage {
    use super::super::super::map_demand::signature_storage_tests::{large_tuple, with_eval, SPAN};
    use super::super::*;
    use crate::{hir_eval::function, types::Prim, RuntimeOptions};

    fn pending(signature: Type, source: SharedValues<V>) -> FilterPending {
        FilterPending {
            mode: FilterMode::Predicate,
            source: Collection::Sequence(source),
            output: TrackedVec::new(),
            predicate: function(Function::Identity),
            signature,
            signature_storage: None,
            next: 0,
            awaiting: None,
            span: SPAN,
        }
    }
    fn call(step: FilterStep) -> FilterPending {
        let FilterStep::Call(request, pending) = step else {
            panic!("filter request")
        };
        drop(request);
        pending
    }
    #[test]
    fn general_filter_signature_backing_is_reserved_once_and_released_on_finish_or_abandonment() {
        let (ty, value) = large_tuple();
        let signature = Type::Fun(Box::new(ty), Box::new(Type::Prim(Prim::B)));
        let bytes = super::super::super::super::type_heap_bytes(&signature).unwrap();
        let source: SharedValues<V> = vec![value.clone(), value].into();
        for abandon in [false, true] {
            with_eval(RuntimeOptions::default(), |eval, scope| {
                let pending = call(
                    pending(signature.clone(), source.clone())
                        .step(eval)
                        .map_err(Control::into_error)
                        .unwrap(),
                );
                assert_eq!(scope.tracked_live_bytes(), bytes);
                assert_eq!(scope.allocation_events().reservation_acquires, 1);
                if abandon {
                    let nested = resources::enter_profiled(RuntimeOptions::default()).unwrap();
                    drop(pending);
                    assert_eq!(nested.tracked_live_bytes(), 0);
                    assert_eq!(scope.tracked_live_bytes(), 0);
                } else {
                    let pending = call(
                        pending
                            .accept(eval, V::Bool(false))
                            .map_err(Control::into_error)
                            .unwrap(),
                    );
                    assert_eq!(scope.tracked_live_bytes(), bytes);
                    assert_eq!(scope.allocation_events().reservation_acquires, 1);
                    let FilterStep::Done(value) = pending
                        .accept(eval, V::Bool(false))
                        .map_err(Control::into_error)
                        .unwrap()
                    else {
                        panic!("filter completion")
                    };
                    assert_eq!(scope.tracked_live_bytes(), 0);
                    drop(value);
                    assert_eq!(scope.tracked_live_bytes(), 0);
                }
            });
        }
    }
    #[test]
    fn general_filter_signature_backing_is_lazy_and_does_not_add_an_item_tick() {
        let (ty, value) = large_tuple();
        let signature = Type::Fun(Box::new(ty), Box::new(Type::Prim(Prim::B)));
        let mut options = RuntimeOptions::default();
        options.resources.max_memory = 1;
        with_eval(options, |eval, scope| {
            let work = eval.fuel.remaining();
            let error = pending(signature.clone(), vec![value].into())
                .step(eval)
                .err()
                .unwrap()
                .into_error();
            assert!(error.message.contains("tracked runtime memory limit"));
            assert_eq!(error.structured().unwrap().primary, SPAN);
            assert_eq!(eval.fuel.remaining(), work, "no extra per-row tick");
            assert_eq!(scope.tracked_live_bytes(), 0);
            let FilterStep::Done(value) = pending(signature, SharedValues::from(Vec::new()))
                .step(eval)
                .map_err(Control::into_error)
                .unwrap()
            else {
                panic!("empty filter")
            };
            drop(value);
            assert_eq!(scope.allocation_events().reservation_acquires, 0);
        });
    }

    #[test]
    fn general_filter_output_storage_is_admitted_after_predicate_before_next_request() {
        let (ty, value) = large_tuple();
        let signature = Type::Fun(Box::new(ty), Box::new(Type::Prim(Prim::B)));
        let bytes = super::super::super::super::type_heap_bytes(&signature).unwrap();
        let mut options = RuntimeOptions::default();
        options.resources.max_memory = bytes;
        with_eval(options, |eval, scope| {
            let pending = call(
                pending(signature, vec![value.clone(), value].into())
                    .step(eval)
                    .map_err(Control::into_error)
                    .unwrap(),
            );
            assert_eq!(scope.tracked_live_bytes(), bytes);
            let work = eval.fuel.remaining();
            // The first true result must admit its output before requesting
            // the next predicate; it cannot defer this denial to that call.
            let error = pending
                .accept(eval, V::Bool(true))
                .err()
                .unwrap()
                .into_error();
            assert!(error.message.contains("tracked runtime memory limit"));
            assert_eq!(error.structured().unwrap().primary, SPAN);
            assert_eq!(eval.fuel.remaining(), work);
            assert_eq!(scope.tracked_live_bytes(), 0);
        });
    }
}
