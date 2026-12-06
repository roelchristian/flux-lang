//! Interleaved instances retain their actual lexical witness owner even
//! when a closed callable signature omits that witness entirely.
use super::*;
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, FsInput, RuntimeOptions,
};

const ACTIONS: &str =
    include_str!("../../../../tests/fixtures/consummatio/inherited-evidence-actions.flx");
const CLOSURES: &str =
    include_str!("../../../../tests/fixtures/consummatio/inherited-evidence-closures.flx");

#[test]
fn inherited_evidence_preserves_interleaved_actions_closed_callbacks_and_partial_returns() {
    for (source, expected) in [
        (
            ACTIONS,
            b"7\nlate\n{second := 2; first := 1}\n7\n12\n{second := 4; first := 3}\n".as_slice(),
        ),
        (
            CLOSURES,
            b"5\n6\n[1 2]\n[3 4]\n[5 6]\n8\n7\nretained\n[7 7]\n7\n".as_slice(),
        ),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, limit| {
                let mut output = Vec::new();
                let result = backend.during(|| {
                    prepared.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            resources: crate::ResourcePolicy {
                                max_work: limit,
                                ..Default::default()
                            },
                        },
                        true,
                    )
                });
                (result, output)
            };
            let (reference, output) = run(ExecutionBackend::Hir, usize::MAX);
            let (_, _, logical) = reference.unwrap();
            assert_eq!(output, expected, "{source}");
            let work = logical.unwrap().work_units;
            assert!(work < 1024);
            for backend in [ExecutionBackend::Vm, ExecutionBackend::Vm] {
                let (candidate, output) = run(backend, usize::MAX);
                let (exit, metrics, logical) =
                    candidate.unwrap_or_else(|error| panic!("{error}: {source}"));
                assert_eq!(exit.status, 0);
                assert_eq!(output, expected);
                assert_eq!(logical.unwrap().work_units, work);
                assert_eq!(
                    metrics.hir_dispatches
                        + metrics.hir_fallback_dispatches
                        + metrics.hir_root_action_entries,
                    0
                );
            }
            for limit in 1..=work + 1 {
                let view = |backend| {
                    let (result, output) = run(backend, limit);
                    (result.map(|result| result.0.status), output)
                };
                assert_eq!(
                    view(ExecutionBackend::Vm),
                    view(ExecutionBackend::Hir),
                    "work={limit}, optimize={optimize}: {source}"
                );
            }
        }
    }
}

#[test]
fn inherited_evidence_preserves_every_controlled_cancellation_checkpoint() {
    for source in [ACTIONS, CLOSURES] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, poll| {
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
                        .map(|out| out.status)
                };
                let result = match poll {
                    Some(poll) => during_poll_countdown(poll, execute),
                    None => execute(),
                };
                (result, output)
            };
            let expected = run(ExecutionBackend::Hir, None);
            assert_eq!(run(ExecutionBackend::Vm, None), expected, "{source}");
            let mut complete = false;
            for poll in 0..1024 {
                let reference = run(ExecutionBackend::Hir, Some(poll));
                assert_eq!(
                    run(ExecutionBackend::Vm, Some(poll)),
                    reference,
                    "poll={poll}, optimize={optimize}: {source}"
                );
                if reference == expected {
                    complete = true;
                    break;
                }
                assert_eq!(
                    reference.0.unwrap_err().message,
                    "R0001: execution cancelled"
                );
            }
            assert!(complete);
        }
    }
}

#[test]
fn inherited_evidence_rejects_forged_instance_and_missing_or_malformed_parent_before_body_work() {
    use super::super::{call_args::CallArgs, frames::FrameArena};
    use crate::{
        hir_eval::{resources, Domain, Exact},
        types::Prim,
    };

    let source = "value(x:~a):z -> ~a := \\unused -> x\n!^ =>\n    ! print (@ (value 7z) 0z)\n";
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let program = prepared.hir();
    let images = admit(program, ExecutionBackend::Vm)
        .map_err(Control::into_error)
        .unwrap()
        .unwrap();
    let factory = &program.groups[0][0];
    let image = images
        .scalar
        .iter()
        .flatten()
        .find(|image| image.code.general_actions() && image.body(factory.body).is_some())
        .unwrap();
    let options = RuntimeOptions::default();
    let scope = resources::enter(options).unwrap();
    let native_stack_anchor = 0u8;
    let mut input = FsInput;
    let mut stdin = std::io::empty();
    let mut output = Vec::new();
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
        execution_metrics: None,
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
    let string = Type::Prim(Prim::S);
    let arrow = |input: Type, output: Type| Type::Fun(Box::new(input), Box::new(output));
    let signature = arrow(z.clone(), z.clone());
    let callable = eval
        .user_function(factory.body, LexicalEnv::Linked(0), factory.span)
        .map_err(Control::into_error)
        .unwrap();
    let callable = Eval::specialize_result(callable, arrow(z.clone(), signature.clone()));
    let pending = eval
        .prepare_apply(
            callable,
            CallArgs::unary(V::Exact(Exact::integer(7, Domain::Integer))),
            Some(CallArgs::unary(z.clone())),
            Some(signature.clone()),
            factory.span,
            None,
        )
        .map_err(Control::into_error)
        .unwrap();
    let (body, env) = match pending {
        Evaluation::Next(body, env) | Evaluation::Guarded(body, env) => (body, env),
        _ => panic!("factory must enter its checked body"),
    };
    let mark = eval.frames.len();
    let saved = run(&mut eval, image, image.body(body).unwrap(), env, (mark, 0))
        .map_err(Control::into_error)
        .unwrap();
    let V::Fun(saved_fun) = &saved else {
        panic!("factory must retain a callable");
    };
    let Function::User {
        descriptor,
        env: LexicalEnv::Linked(_),
    } = &saved_fun.code
    else {
        panic!("type evidence must retain its linked lexical environment");
    };
    let target = image.body(descriptor.body).unwrap();
    assert!(!image.code.functions[target.0 as usize].inherited.is_empty());

    // Stream and query cursors preflight their callbacks even when they
    // demand no elements. A genuine descriptor alone must not authorize a
    // missing captured witness, and preflight must not prepare a frame or
    // spend authored work before detecting that malformed lexical link.
    let machine = Machine {
        image,
        regs: Scratch::Tracked(TrackedVec::new()),
        scopes: Scratch::Tracked(TrackedVec::new()),
        returns: ReturnStack::new(None),
        tuples: TrackedVec::new(),
        construction: None,
        shapes: TrackedVec::new(),
        active: image.start(target, env, 0, 0),
        entering_mark: None,
        return_instance: None,
    };
    assert_eq!(
        machine
            .checked_native_callable(&eval, &saved, &signature, factory.span)
            .map_err(Control::into_error)
            .unwrap(),
        Some(target)
    );
    for parent in [0, usize::MAX] {
        let mut forged = saved.clone();
        let V::Fun(fun) = &mut forged else {
            unreachable!()
        };
        let Function::User { env, .. } = &mut Rc::make_mut(fun).code else {
            unreachable!()
        };
        *env = LexicalEnv::Linked(parent);
        let before = (eval.fuel.remaining(), eval.frames.len());
        let Err(error) = machine.checked_native_callable(&eval, &forged, &signature, factory.span)
        else {
            panic!("an undemanded callback must retain its actual lexical witness");
        };
        assert!(Control::into_error(error)
            .message
            .contains("inherited type evidence"));
        assert_eq!((eval.fuel.remaining(), eval.frames.len()), before);
    }

    for alteration in 0..3 {
        let mut forged = saved.clone();
        let V::Fun(fun) = &mut forged else {
            unreachable!()
        };
        let fun = Rc::make_mut(fun);
        let expected = if alteration == 0 {
            arrow(z.clone(), string.clone())
        } else {
            signature.clone()
        };
        fun.instance = Some(expected.clone());
        if alteration == 1 {
            let Function::User { env, .. } = &mut fun.code else {
                unreachable!()
            };
            *env = LexicalEnv::Linked(0);
        }
        // The epoch and declared residual template are authentic. The
        // expected instance agrees with the caller, so that guard alone
        // cannot detect the false captured type or missing lexical owner.
        captura::checked_user_callable(
            image,
            eval.p,
            eval.callable_descriptors.as_deref(),
            &forged,
            &expected,
            factory.span,
        )
        .map_err(Control::into_error)
        .unwrap();
        let (body, env) = if alteration == 2 {
            (descriptor.body, usize::MAX)
        } else {
            let output = if alteration == 0 {
                string.clone()
            } else {
                z.clone()
            };
            let pending = eval
                .prepare_apply(
                    forged,
                    CallArgs::unary(V::Exact(Exact::integer(0, Domain::Integer))),
                    Some(CallArgs::unary(z.clone())),
                    Some(output),
                    factory.span,
                    None,
                )
                .map_err(Control::into_error)
                .unwrap();
            match pending {
                Evaluation::Next(body, env) | Evaluation::Guarded(body, env) => (body, env),
                _ => panic!("preparation must expose the forged body entry"),
            }
        };
        let before = eval.fuel.remaining();
        let mark = eval.frames.len();
        let Err(error) = run(&mut eval, image, image.body(body).unwrap(), env, (mark, 0)) else {
            panic!("forged lexical evidence must not enter its body");
        };
        assert!(Control::into_error(error)
            .message
            .contains("inherited type evidence"));
        assert_eq!(
            eval.fuel.remaining(),
            before,
            "forged body must not charge work"
        );
    }
    assert!(output.is_empty());
}

#[test]
fn inherited_rows_require_concrete_evidence_from_the_retained_owner() {
    use super::super::{
        evidence::{fit_instance, FrameEvidence},
        frames::FrameArena,
    };
    use crate::{hir_eval::resources, types::Row};

    let source = r#"<< query
build(rows:#.{x:z, | ~r}):z -> #.{x:z, | ~r} :=
    \unused -> query.run (query.from rows)
!^ =>
    ! print (@ (build #[.{x := 1z, extra := "a"}]) 0z)
"#;
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let program = prepared.hir();
    let factory = &program.groups[0][0];
    let ExprKind::Closure { body, .. } = program.node(factory.body).kind else {
        panic!("expected the retained callable");
    };
    let images = admit(program, ExecutionBackend::Vm)
        .map_err(Control::into_error)
        .unwrap()
        .unwrap();
    let image = images
        .scalar
        .iter()
        .flatten()
        .find(|image| image.code.general_actions() && image.body(body).is_some())
        .unwrap();
    let target = image.body(body).unwrap();
    let [capture] = image.code.functions[target.0 as usize].inherited.as_ref() else {
        panic!("expected the surrounding row witness");
    };
    assert_eq!(capture.kind, TypeEvidenceKind::Row);
    assert_eq!(capture.owner, factory.body);

    let options = RuntimeOptions::default();
    let scope = resources::enter(options).unwrap();
    let native_stack_anchor = 0u8;
    let mut input = FsInput;
    let mut stdin = std::io::empty();
    let mut output = Vec::new();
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
        execution_metrics: None,
        #[cfg(feature = "backend-audit")]
        reference_audit: None,
        executable: Some(&images),
        backend: ExecutionBackend::Vm,
        vm_startup_active: false,
        controlled: false,
        numerical_metrics: None,
        resource_watermarks: None,
    };
    let Type::Fun(pattern, _) = &factory.scheme.ty else {
        panic!("expected a table formal");
    };
    let witness = |extra, tail, reverse| {
        let mut fields = vec![
            ("x".into(), Type::Prim(Prim::Z)),
            ("extra".into(), extra),
            ("other".into(), Type::Prim(Prim::B)),
        ];
        if reverse {
            fields.reverse();
        }
        let actual = Type::Table(Box::new(Type::Record(Row { fields, tail })));
        let mut instances = None;
        fit_instance(pattern, &actual, &mut instances, &|_| None).unwrap();
        FrameEvidence::Structural(instances.unwrap().into_frame().unwrap())
    };
    let owner_layout = eval.lexical_slots.entry(factory.body).unwrap();
    let closure_layout = eval.lexical_slots.entry(body).unwrap();
    let mut frame = |parent, layout| {
        eval.frame(parent, layout, factory.span)
            .map_err(Control::into_error)
            .unwrap()
    };
    let owner = frame(0, owner_layout);
    let child = frame(owner, closure_layout);
    let foreign = frame(0, closure_layout);
    let machine = Machine {
        image,
        regs: Scratch::Tracked(TrackedVec::new()),
        scopes: Scratch::Tracked(TrackedVec::new()),
        returns: ReturnStack::new(None),
        tuples: TrackedVec::new(),
        construction: None,
        shapes: TrackedVec::new(),
        active: image.start(target, child, 0, 0),
        entering_mark: None,
        return_instance: None,
    };

    let string = || Type::Prim(Prim::S);
    eval.frames[owner].evidence = witness(string(), None, false);
    eval.frames[child].evidence = witness(string(), None, true);
    eval.frames[foreign].evidence = witness(string(), None, false);
    let before = (eval.fuel.remaining(), eval.frames.len());
    assert!(machine
        .check_inherited_evidence(&eval, target, child, factory.span)
        .is_ok());
    assert!(machine
        .check_inherited_evidence(&eval, target, foreign, factory.span)
        .is_err());
    eval.frames[child].evidence = witness(Type::Prim(Prim::B), None, true);
    assert!(machine
        .check_inherited_evidence(&eval, target, child, factory.span)
        .is_err());
    eval.frames[owner].evidence = witness(string(), Some(u32::MAX), false);
    assert!(machine
        .check_inherited_evidence(&eval, target, owner, factory.span)
        .is_err());
    eval.frames[owner].evidence = FrameEvidence::None;
    assert!(machine
        .check_inherited_evidence(&eval, target, child, factory.span)
        .is_err());
    assert_eq!((eval.fuel.remaining(), eval.frames.len()), before);
}
