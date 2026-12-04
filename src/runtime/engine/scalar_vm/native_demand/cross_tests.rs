use super::super::{constructio::watch, with_registrum};
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    ExecutionBackend, FsInput, RuntimeOptions,
};

const SOURCE: &str =
    include_str!("../../../../../tests/fixtures/traversal/query-nested-stream.flx");

#[test]
fn query_callback_parks_under_linear_stream_and_seeded_fold_without_reentry() {
    let syntax = parser::parse(SOURCE).unwrap();
    let ready = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let options = RuntimeOptions {
                        optimize,
                        ..Default::default()
                    };
                    let (exit, stats, work) = ready
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                            true,
                        )
                        .unwrap();
                    assert_eq!(exit.status, 0);
                    assert_eq!(output, b"before\n[{id := 1}]\nafter\n");
                    if vm {
                        assert_eq!(stats.vm_startup_initializer_publications, 1);
                        assert_eq!(stats.vm_image_entries, 2); // startup and one composed body
                        assert_eq!(stats.vm_owned_query_materialize, 1);
                        assert_eq!(stats.vm_query_callback_entries, 1);
                        assert_eq!(stats.vm_query_callback_returns, 1);
                        assert_eq!(stats.vm_query_publications, 1);
                        assert_eq!(stats.vm_owned_stream_collects, 1);
                        assert_eq!(stats.vm_stream_callback_entries, 2);
                        assert_eq!(stats.vm_stream_callback_returns, 2);
                        assert_eq!(stats.vm_stream_publications, 1);
                        assert_eq!(stats.vm_seeded_fold_publications, 1);
                    }
                    work.unwrap().work_units
                })
            })
        };
        assert_eq!(run(true), run(false));
    }
}

#[test]
fn nested_stream_return_preserves_query_barrier_failure_and_all_cancellation_polls() {
    for source in [
        SOURCE.to_owned(),
        SOURCE
            .replace("+ x 1n", "// 9n (- 2n x)")
            .replace("query.limit 1n", "query.limit 0n"),
    ] {
        let syntax = parser::parse(&source).unwrap();
        let ready = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let default = RuntimeOptions {
                optimize,
                ..Default::default()
            };
            let run = |backend: ExecutionBackend, work, poll| {
                let mut options = default;
                options.resources.max_work = work;
                backend.during(|| {
                    watch::during(|| {
                        let mut output = Vec::new();
                        let token = crate::CancellationToken::new();
                        let mut execute = || {
                            ready
                                .run_with_host_cancellation(
                                    &mut FsInput,
                                    &mut std::io::empty(),
                                    &[],
                                    &mut output,
                                    options,
                                    &token,
                                )
                                .map(|result| result.status)
                        };
                        let result = if let Some(n) = poll {
                            during_poll_countdown(n, execute)
                        } else {
                            execute()
                        };
                        (result, output)
                    })
                })
            };
            let max = default.resources.max_work;
            let expected = run(ExecutionBackend::Hir, max, None);
            for backend in [ExecutionBackend::Preview, ExecutionBackend::Vm] {
                assert_eq!(run(backend, max, None), expected, "{backend:?}");
            }
            if let Some(first) = source.find("// 9n") {
                let fault = expected.0.as_ref().unwrap_err();
                assert_eq!(fault.start, first);
                assert!(fault.message.contains("division by zero"), "{fault:?}");
                assert_eq!(expected.1, b"before\n");
            } else {
                assert_eq!(expected.0, Ok(0));
                assert_eq!(expected.1, b"before\n[{id := 1}]\nafter\n");
            }
            for work in 1..190 {
                let reference = run(ExecutionBackend::Hir, work, None);
                for backend in [ExecutionBackend::Preview, ExecutionBackend::Vm] {
                    assert_eq!(
                        run(backend, work, None),
                        reference,
                        "{backend:?} work {work}"
                    );
                }
            }
            let mut reached = false;
            for poll in 0..512 {
                let reference = run(ExecutionBackend::Hir, max, Some(poll));
                for backend in [ExecutionBackend::Preview, ExecutionBackend::Vm] {
                    assert_eq!(
                        run(backend, max, Some(poll)),
                        reference,
                        "{backend:?} poll {poll}"
                    );
                }
                if reference == expected {
                    reached = true;
                    break;
                }
            }
            assert!(reached);
        }
    }
}

#[test]
fn borrowed_native_unary_matches_the_exact_live_descriptor_and_instance() {
    use super::{NativeCallable, NativeRequest};
    use crate::{
        hir::{CallableDescriptor, EvidencePlan, ExprId, Span},
        hir_eval::{engine::LexicalEnv, value::function, Function, V},
        resolve::SymbolId,
        types::{Prim, Type},
    };
    use std::rc::Rc;

    let z = Type::Prim(Prim::Z);
    let sequence = Type::Seq(Box::new(z.clone()));
    let signature = Type::Fun(Box::new(sequence.clone()), Box::new(sequence));
    let other = Type::Fun(Box::new(z.clone()), Box::new(z));
    let callable = |evidence, open_rows, instance| {
        let V::Fun(mut f) = function(Function::User {
            descriptor: Rc::new(CallableDescriptor {
                formals: Box::new([SymbolId(0)]),
                body: ExprId(0),
                declared: signature.clone(),
                evidence,
                open_rows,
                shape_contract: None,
            }),
            env: LexicalEnv::Linked(0),
        }) else {
            unreachable!()
        };
        Rc::get_mut(&mut f).unwrap().instance = instance;
        V::Fun(f)
    };
    let request = |f: &V, expected: &Type, backend| {
        let Ok(request) = NativeRequest::checked(f, expected, V::Unit, Span::default(), backend)
        else {
            panic!("expected an admitted native request");
        };
        request.callable
    };

    for instance in [None, Some(signature.clone())] {
        let exact = callable(EvidencePlan::Closed, false, instance);
        let V::Fun(live) = &exact else { unreachable!() };
        assert_eq!(Rc::strong_count(live), 1);
        let packet = request(&exact, &signature, ExecutionBackend::Vm);
        let NativeCallable::Closed(proof) = packet else {
            panic!("exact unary callback must borrow its closed descriptor");
        };
        assert_eq!(proof.body(), ExprId(0));
        assert_eq!(Rc::strong_count(live), 2);
        drop(proof);
        assert_eq!(Rc::strong_count(live), 1);
        // Preview must still materialize the exact historical type packet
        // even for the same closure that explicit VM can borrow.
        let NativeCallable::Generic {
            callback,
            input,
            output,
        } = request(&exact, &signature, ExecutionBackend::Preview)
        else {
            panic!("Preview must keep its owned type packet");
        };
        assert!(matches!(callback, V::Fun(alias) if Rc::ptr_eq(live, &alias)));
        assert!(matches!(&signature, Type::Fun(from, to)
            if from.as_ref() == &input && to.as_ref() == &output));
        assert!(matches!(
            request(&exact, &other, ExecutionBackend::Vm),
            NativeCallable::Generic { .. }
        ));
    }
    for rejected in [
        callable(EvidencePlan::Closed, false, Some(other)),
        callable(EvidencePlan::Closed, true, None),
        callable(EvidencePlan::Structural, false, None),
        function(Function::Identity),
    ] {
        assert!(matches!(
            request(&rejected, &signature, ExecutionBackend::Vm),
            NativeCallable::Generic { .. }
        ));
    }
}

#[test]
fn borrowed_native_unary_window_enters_the_same_work_and_uses_no_owned_type_bundle() {
    const WINDOW: &str =
        include_str!("../../../../../tests/fixtures/relations/query-window/direct.flx");
    let syntax = parser::parse(WINDOW).unwrap();
    let ready = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend| {
            backend.during(|| {
                watch::during(|| {
                    let mut output = Vec::new();
                    let (exit, stats, work) = ready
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
                    if backend == ExecutionBackend::Vm {
                        assert_eq!(stats.vm_query_callback_entries, 1);
                        assert_eq!(stats.vm_query_callback_returns, 1);
                        assert_eq!(stats.vm_query_publications, 1);
                        assert_eq!(stats.hir_dispatches, 0);
                        assert_eq!(stats.hir_fallback_dispatches, 0);
                        // The ordinary call to run still installs its checked
                        // input bundle; the compound window callback no longer
                        // needs a copy of either structural type.
                        assert_eq!(stats.inline_user_type_bundles, 1);
                    }
                    (output, work.unwrap().work_units)
                })
            })
        };
        assert_eq!(run(ExecutionBackend::Vm), run(ExecutionBackend::Hir));
    }
}

const STORED_RETURN_AND_RESHAPE: &str =
    include_str!("../../../../../tests/fixtures/traversal/stored-return-and-reshape.flx");

#[test]
fn stored_return_and_reshape_share_one_strict_action_with_verified_table_startup() {
    let query_fault = STORED_RETURN_AND_RESHAPE.replace("build 1z input", "build 0z input");
    for (source, expected_stdout, fails) in [
        (
            STORED_RETURN_AND_RESHAPE,
            b"before\n[2 3 4]\n[{id := 1}]\nafter\n".as_slice(),
            false,
        ),
        (query_fault.as_str(), b"before\n[2 3 4]\n".as_slice(), true),
    ] {
        let parsed = parser::parse(source).unwrap();
        let ready = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                backend.during(|| {
                    let mut stdout = Vec::new();
                    let mut execute = || {
                        ready.run_with_host_execution_metrics(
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
                    };
                    let outcome = if backend == ExecutionBackend::Vm {
                        watch::during(execute)
                    } else {
                        execute()
                    };
                    (outcome, stdout)
                })
            };
            let (hir, hir_stdout) = run(ExecutionBackend::Hir);
            let (vm, vm_stdout) = run(ExecutionBackend::Vm);
            assert_eq!(hir_stdout, expected_stdout);
            assert_eq!(vm_stdout, hir_stdout);
            if fails {
                let failure = hir.unwrap_err();
                assert_eq!(failure.start, source.find("// 1z gate").unwrap());
                assert!(failure.message.contains("division by zero"));
                assert_eq!(vm.unwrap_err(), failure);
                continue;
            }
            let (reference, _, hir_work) = hir.unwrap();
            let (actual, counts, vm_work) = vm.unwrap();
            assert_eq!(actual.status, 0);
            assert_eq!(actual.status, reference.status);
            assert_eq!(vm_work.unwrap().work_units, hir_work.unwrap().work_units);
            assert_eq!(counts.hir_dispatches, 0);
            assert_eq!(counts.hir_fallback_dispatches, 0);
            assert_eq!(counts.hir_root_action_entries, 0);
            assert_eq!(counts.vm_startup_initializer_publications, 1);
            assert_eq!(counts.vm_root_action_forced, 1);
            assert_eq!(counts.vm_owned_stream_collects, 1);
            assert_eq!(counts.vm_stream_callback_entries, 3);
            assert_eq!(counts.vm_stream_callback_returns, 3);
            assert_eq!(counts.vm_stream_publications, 1);
            assert_eq!(counts.vm_owned_query_materialize, 1);
            assert_eq!(counts.vm_query_callback_entries, 1);
            assert_eq!(counts.vm_query_callback_returns, 1);
            assert_eq!(counts.vm_query_publications, 1);

            let (preview, stdout) = run(ExecutionBackend::Preview);
            let (_, counts, _) = preview.unwrap();
            assert_eq!(stdout, expected_stdout);
            assert_eq!(counts.vm_owned_stream_collects, 0);
            assert_eq!(counts.vm_owned_query_materialize, 0);
        }
    }
}
