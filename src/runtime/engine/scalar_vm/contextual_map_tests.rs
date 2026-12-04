//! Adversarial partial-context callbacks: the carrier never hides operand
//! faults, a deferred return guard, or an authored native action.
use super::*;
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode, Prepared},
    CancellationToken, FsInput, RuntimeOptions,
};

const CALLABLES: &str =
    include_str!("../../../../tests/fixtures/consummatio/contextual-map-callables.flx");
const ACTIONS: &str =
    include_str!("../../../../tests/fixtures/consummatio/contextual-map-actions.flx");
const FACTORY_FAULT: &str =
    include_str!("../../../../tests/fixtures/consummatio/contextual-map-factory-fault.flx");
const SHAPE_FAULT: &str =
    include_str!("../../../../tests/fixtures/consummatio/contextual-map-shape-result-fault.flx");

type Observation = (Result<u8, crate::Error>, Vec<u8>);

fn ordinary(
    prepared: &Prepared<'_>,
    backend: ExecutionBackend,
    optimize: bool,
    max_work: usize,
) -> Observation {
    let mut output = Vec::new();
    let result = backend.during(|| {
        prepared.run_with_host_options(
            &mut FsInput,
            &mut std::io::empty(),
            &[],
            &mut output,
            RuntimeOptions {
                optimize,
                resources: crate::ResourcePolicy {
                    max_work,
                    ..Default::default()
                },
            },
        )
    });
    (result.map(|exit| exit.status), output)
}

fn every_work_cutoff(prepared: &Prepared<'_>, source: &str, optimize: bool) {
    let expected = ordinary(prepared, ExecutionBackend::Hir, optimize, usize::MAX);
    assert_eq!(
        ordinary(prepared, ExecutionBackend::Vm, optimize, usize::MAX),
        expected,
        "optimize={optimize}: {source}"
    );
    let mut complete = false;
    for cutoff in 1..1024 {
        let reference = ordinary(prepared, ExecutionBackend::Hir, optimize, cutoff);
        assert_eq!(
            ordinary(prepared, ExecutionBackend::Vm, optimize, cutoff),
            reference,
            "optimize={optimize}, work={cutoff}: {source}"
        );
        if reference == expected {
            complete = true;
            break;
        }
    }
    assert!(complete, "keep the exhaustive work sweep bounded: {source}");
}

fn adversarial_sources() -> Vec<String> {
    let failed_factory = FACTORY_FAULT.replace("empty:?z := ?0", "empty:z^s := ^0 \"origin\"");
    vec![
        FACTORY_FAULT.to_owned(),
        failed_factory.clone(),
        FACTORY_FAULT.replace("map (factory 0z) empty", "@: (factory 0z) empty"),
        failed_factory.replace("map (factory 0z) empty", "@: (factory 0z) empty"),
        SHAPE_FAULT.to_owned(),
        SHAPE_FAULT.replace(
            "good:?array[z] := ?1 matrix",
            "good:array[z]^s := ^1 matrix",
        ),
    ]
}

#[test]
fn contextual_map_owns_bound_native_captured_callbacks_and_inert_actions() {
    for (source, expected) in [
        (
            CALLABLES,
            b"?1 9\nok 10\n?1 12\nok 13\n?1 22\nok 23\n?1 -4\nok -3\n?0\nerr origin\n".as_slice(),
        ),
        (
            ACTIONS,
            b"begin\nconstructed\n7\n7\n8\n?0\n?0\nend\n".as_slice(),
        ),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let result = backend.during(|| {
                    prepared.run_with_host_execution_metrics(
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
                });
                (result, output)
            };
            let (reference, output) = run(ExecutionBackend::Hir);
            let (_, _, reference_logical) = reference.unwrap();
            assert_eq!(output, expected);
            for _ in 0..2 {
                let (candidate, output) = run(ExecutionBackend::Vm);
                let (exit, metrics, logical) =
                    candidate.unwrap_or_else(|error| panic!("{error}: {source}"));
                assert_eq!(exit.status, 0);
                assert_eq!(output, expected);
                assert_eq!(
                    logical.unwrap().work_units,
                    reference_logical.as_ref().unwrap().work_units
                );
                assert!(metrics.scalar_vm_instructions > 0);
                assert!(metrics.vm_map_owned >= 4);
                assert!(metrics.vm_contextual_map_selections >= 4);
                assert_eq!(
                    metrics.vm_map_callback_entries,
                    metrics.vm_map_callback_returns
                );
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_fallback_dispatches, 0);
                assert_eq!(metrics.hir_root_action_entries, 0);
                assert_eq!(metrics.vm_unsupported_routes, 0);
            }
            every_work_cutoff(&prepared, source, optimize);
        }
    }
}

#[test]
fn contextual_map_preserves_factory_fault_precedence_and_deferred_result_guards() {
    for (index, source) in adversarial_sources().iter().enumerate() {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let expected = ordinary(&prepared, ExecutionBackend::Hir, optimize, usize::MAX);
            let error = expected.0.as_ref().unwrap_err();
            assert_eq!(expected.1, b"begin\n");
            if index < 4 {
                assert_eq!(error.message, "R0001: division by zero");
                assert_eq!(error.start, source.find("//").unwrap());
            } else {
                assert!(error
                    .message
                    .contains("array result frame axis 1 dimension mismatch"));
                assert_eq!(error.start, source.find("@: f x").unwrap());
            }
            every_work_cutoff(&prepared, source, optimize);
        }
    }
}

#[test]
fn contextual_map_preserves_every_controlled_cancellation_checkpoint() {
    let mut sources = adversarial_sources();
    sources.extend([CALLABLES.to_owned(), ACTIONS.to_owned()]);
    for source in sources {
        let syntax = parser::parse(&source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let observe = |backend: ExecutionBackend, poll| {
                let token = CancellationToken::new();
                let mut output = Vec::new();
                let mut execute = || {
                    backend
                        .during(|| {
                            prepared.run_with_host_cancellation(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                RuntimeOptions {
                                    optimize,
                                    ..Default::default()
                                },
                                &token,
                            )
                        })
                        .map(|exit| exit.status)
                };
                let result = match poll {
                    Some(poll) => during_poll_countdown(poll, execute),
                    None => execute(),
                };
                (result, output)
            };
            // Passing a token suppresses optimization in both engines. Both
            // requested policies still exercise ingress and admission.
            let expected = observe(ExecutionBackend::Hir, None);
            assert_eq!(observe(ExecutionBackend::Vm, None), expected);
            let mut complete = false;
            for poll in 0..1024 {
                let reference = observe(ExecutionBackend::Hir, Some(poll));
                assert_eq!(
                    observe(ExecutionBackend::Vm, Some(poll)),
                    reference,
                    "optimize={optimize}, poll={poll}: {source}"
                );
                if reference == expected {
                    complete = true;
                    break;
                }
                assert_eq!(
                    reference.0.as_ref().unwrap_err().message,
                    "R0001: execution cancelled"
                );
                assert!(expected.1.starts_with(&reference.1));
            }
            assert!(complete, "keep the exhaustive poll sweep bounded: {source}");
        }
    }
}

#[test]
fn contextual_map_returns_the_original_failure_rc_without_callback_or_provenance_changes() {
    use super::super::{
        call_args::CallArgs, control::Failure, frames::FrameArena, measure::Counters,
    };
    use crate::{hir_eval::resources, types::Prim};

    // Invoke the actual verified Map body with an externally retained typed
    // failure. Textual equality cannot establish preservation of this Rc.
    let source =
        "map(f:z -> z,x:z^b):z^b := @: f x\nexplode(x:z):z := // x 0z\n!^ =>\n    ! print 0z\n";
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let program = prepared.hir();
    let images = admit(program, ExecutionBackend::Vm)
        .map_err(Control::into_error)
        .unwrap()
        .unwrap();
    let mapper = program
        .groups
        .iter()
        .flatten()
        .find(|definition| definition.formals.len() == 2)
        .unwrap();
    let callback = program
        .groups
        .iter()
        .flatten()
        .find(|definition| definition.formals.len() == 1)
        .unwrap();
    let image = images
        .scalar
        .iter()
        .flatten()
        .find(|image| image.code.general_actions() && image.body(mapper.body).is_some())
        .unwrap();
    let options = RuntimeOptions::default();
    let scope = resources::enter(options).unwrap();
    let native_stack_anchor = 0u8;
    let mut input = FsInput;
    let mut stdin = std::io::empty();
    let mut output = Vec::new();
    let counters = Counters::default();
    let mut eval = Eval {
        native_stack_anchor: &native_stack_anchor,
        p: program,
        frames: FrameArena::new(),
        lexical_slots: program.lexical_slots().unwrap(),
        callable_descriptors: program.callable_descriptors(),
        input: &mut input,
        capabilities: crate::HostCapabilities::ALL,
        stdin: &mut stdin,
        args: &[],
        output: &mut output,
        fuel: scope.work(),
        depth: 0,
        max_depth: options.resources.max_depth,
        effects: 0,
        suppress_dag: false,
        execution_metrics: Some(&counters),
        #[cfg(feature = "backend-audit")]
        reference_audit: None,
        executable: Some(&images),
        backend: ExecutionBackend::Vm,
        vm_startup_active: false,
        controlled: false,
        numerical_metrics: None,
        resource_watermarks: None,
    };
    let z = Type::Prim(Prim::Z);
    let carrier = Type::Result(Box::new(z.clone()), Box::new(Type::Prim(Prim::B)));
    let arrow = |input, output| Type::Fun(Box::new(input), Box::new(output));
    let callback_type = arrow(z.clone(), z);
    let payload = Rc::new(V::Bool(true));
    let origin = Span::new(5, 11);
    let propagation = Span::new(17, 23);
    let mut failure = Failure::new(
        Rc::clone(&payload),
        origin,
        Some("original diagnostic".into()),
    );
    Rc::make_mut(&mut failure).propagations.push(propagation);
    for _ in 0..2 {
        let callback = eval
            .user_function(callback.body, LexicalEnv::Linked(0), callback.span)
            .map_err(Control::into_error)
            .unwrap();
        let callback = Eval::specialize_result(callback, callback_type.clone());
        let callable = eval
            .user_function(mapper.body, LexicalEnv::Linked(0), mapper.span)
            .map_err(Control::into_error)
            .unwrap();
        let callable = Eval::specialize_result(
            callable,
            arrow(
                callback_type.clone(),
                arrow(carrier.clone(), carrier.clone()),
            ),
        );
        let pending = eval
            .prepare_apply(
                callable,
                CallArgs::Binary([callback, V::Outcome(Err(Rc::clone(&failure)))]),
                Some(CallArgs::Binary([callback_type.clone(), carrier.clone()])),
                Some(carrier.clone()),
                mapper.span,
                None,
            )
            .map_err(Control::into_error)
            .unwrap();
        let (body, env) = match pending {
            Evaluation::Next(body, env) | Evaluation::Guarded(body, env) => (body, env),
            _ => panic!("Map must enter its independently verified body"),
        };
        let mark = eval.frames.len();
        let value = constructio::watch::during(|| {
            run(&mut eval, image, image.body(body).unwrap(), env, (mark, 0))
        })
        .map_err(Control::into_error)
        .unwrap();
        let V::Outcome(Err(returned)) = value else {
            panic!("failed Result must skip the dividing callback");
        };
        assert!(Rc::ptr_eq(&returned, &failure));
        assert!(Rc::ptr_eq(&returned.payload, &payload));
        assert_eq!(returned.origin, origin);
        assert_eq!(returned.propagations, [propagation]);
        assert_eq!(returned.diagnostic.as_deref(), Some("original diagnostic"));
    }
    let metrics = counters.snapshot();
    assert!(metrics.scalar_vm_instructions > 0);
    assert_eq!(metrics.vm_map_owned, 2);
    assert_eq!(metrics.vm_map_callback_entries, 0);
    assert_eq!(metrics.vm_map_callback_returns, 0);
    assert_eq!(metrics.hir_dispatches, 0);
    assert_eq!(metrics.hir_fallback_dispatches, 0);
    assert_eq!(metrics.hir_root_action_entries, 0);
    assert_eq!(metrics.vm_unsupported_routes, 0);
    drop(eval);
    assert!(output.is_empty());
}
