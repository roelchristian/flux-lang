use super::*;
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, FsInput, RuntimeOptions,
};

const MANDATORY: &str = include_str!("../../../../benchmarks/qualification/transitus/evidence.flx");
const COMPOSED: &str = include_str!("../../../../tests/fixtures/consummatio/constructor-map.flx");

const EAGER_REFERENCE: &str =
    include_str!("../../../../tests/fixtures/consummatio/eager-map-reference.flx");
const DENSE_MAP: &str = include_str!("../../../../tests/fixtures/consummatio/dense-map.flx");
const NOMINAL: &str = include_str!("../../../../tests/fixtures/consummatio/nominal-map.flx");

#[test]
fn constructor_map_owns_builtin_and_authored_methods() {
    for (source, expected) in [
        (MANDATORY, b"?1 42\n[2 3 4]\n".as_slice()),
        (DENSE_MAP, b"array [0] []\narray [2] [2 10]\narray [3 2] [2 5 3 6 4 7]\narray [2] [12 24]\narray [2] [14 18]\n".as_slice()),
        (EAGER_REFERENCE, b"[2 5]\n?1 4\n?0\nok 9\nerr err\n[[3] [5 7]]\n#{b : 3; a : 2}\n[2 1]\n".as_slice()),
        (NOMINAL, b"5\n3\n(key, 4, 5)\n10\n(value, 5, 6)\n5\n(key, 4, 5)\n?1 8\n20\n(ref, 5, 6)\n".as_slice()),
        (COMPOSED, b"?0\n?1 42\n[2 3]\n?1 9\nok 5\nerr original\n?1 7\nok 5\nerr original\n?1 11\n9\n9\n5\n[6 7]\n8\n[21 31]\n?1 11\n".as_slice()),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, work| {
                let mut output = Vec::new();
                let result = backend.during(|| prepared.run_with_host_execution_metrics(
                    &mut FsInput, &mut std::io::empty(), &[], &mut output,
                    RuntimeOptions { optimize, resources: crate::ResourcePolicy { max_work: work, ..Default::default() } }, true,
                ));
                (result, output)
            };
            let (reference, output) = run(ExecutionBackend::Hir, usize::MAX);
            let (_, _, logical) = reference.unwrap();
            assert_eq!(output, expected);
            let work = logical.unwrap().work_units;
            assert!(work < 2048);
            for _ in 0..2 {
                let (candidate, output) = run(ExecutionBackend::Vm, usize::MAX);
                let (exit, metrics, logical) = candidate.unwrap_or_else(|error| panic!("{error}: {source}"));
                assert_eq!(exit.status, 0);
                assert_eq!(output, expected);
                assert_eq!(logical.unwrap().work_units, work);
                if source == EAGER_REFERENCE {
                    assert_eq!(metrics.vm_partial_calls, 8);
                    assert_eq!(metrics.vm_map_owned, 10);
                } else if source == DENSE_MAP {
                    assert_eq!(metrics.vm_map_owned, 5);
                    assert_eq!(metrics.vm_map_callback_entries, 12);
                } else {
                    assert!(metrics.vm_contextual_map_selections >= 2);
                }
                if source == NOMINAL {
                    assert_eq!(metrics.vm_startup_callable_installs, 11);
                }
                assert_eq!(metrics.hir_dispatches + metrics.hir_fallback_dispatches + metrics.hir_root_action_entries, 0);
            }
            for cutoff in 1..=work + 1 {
                let view = |backend| { let (result, output) = run(backend, cutoff); (result.map(|result| result.0.status), output) };
                assert_eq!(view(ExecutionBackend::Vm), view(ExecutionBackend::Hir), "work={cutoff}, optimize={optimize}: {source}");
            }
        }
    }
}

#[test]
fn constructor_map_preserves_every_controlled_cancellation_checkpoint() {
    for source in [MANDATORY, COMPOSED, NOMINAL, EAGER_REFERENCE, DENSE_MAP] {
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
                        .map(|exit| exit.status)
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
            for poll in 0..2048 {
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
fn constructor_map_preserves_original_typed_failure_and_callback_fault_provenance() {
    let generic = "map(f:~a -> ~b,x:~m[~a]):~m[~b] | functor ~m := @: f x\n";
    let sources = [
        format!("{generic}inc(x:z):z := + x 1z\n! =>\n    observed := ! print \"before\"\n    ^ =>\n        original:z^s := ^0 \"kept\"\n        unused := ^? map &inc original\n        ()\n"),
        format!("{generic}bad(x:z):z := // x 0z\n!^ =>\n    none:?z := ?0\n    ! print (map &bad none)\n    ! print (map &bad (?1 7z))\n"),
        format!("{}bad(x:z):z := // x 0z\n!^ =>\n    ! print \"before\"\n    ! print (unbox (@: &bad (boxed 7z)))\n", NOMINAL.split_once("!^ =>").unwrap().0),
        format!("{}bad(x:z):z := // x 0z\n!^ =>\n    ! print \"before\"\n    ! print (@: (make_seq &bad) [[7z]])\n", EAGER_REFERENCE.split_once("!^ =>").unwrap().0),
        "bad(x:z):z := // 1z x\n!^ =>\n    ! print \"before\"\n    ! print (@: &bad [|2z 0z 3z])\n".into(),
    ];
    for (index, source) in sources.iter().enumerate() {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, work, poll| {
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
                                    resources: crate::ResourcePolicy {
                                        max_work: work,
                                        ..Default::default()
                                    },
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
            let expected = run(ExecutionBackend::Hir, usize::MAX, None);
            let error = expected.0.as_ref().unwrap_err();
            let origin = if index == 0 {
                source.find("^0").unwrap()
            } else {
                source.find("//").unwrap()
            };
            assert_eq!(error.start, origin);
            assert_eq!(
                expected.1,
                if index == 1 {
                    b"?0\n".as_slice()
                } else {
                    b"before\n".as_slice()
                }
            );
            assert_eq!(run(ExecutionBackend::Vm, usize::MAX, None), expected);
            for work in 1..=512 {
                assert_eq!(
                    run(ExecutionBackend::Vm, work, None),
                    run(ExecutionBackend::Hir, work, None),
                    "work={work}: {source}"
                );
            }
            let mut complete = false;
            for poll in 0..2048 {
                let reference = run(ExecutionBackend::Hir, usize::MAX, Some(poll));
                assert_eq!(
                    run(ExecutionBackend::Vm, usize::MAX, Some(poll)),
                    reference,
                    "poll={poll}: {source}"
                );
                if reference == expected {
                    complete = true;
                    break;
                }
            }
            assert!(complete);
        }
    }
}

#[test]
fn constructor_map_rejects_counterfeit_captured_heads_and_fixed_result_error_types_before_work() {
    use super::super::{call_args::CallArgs, frames::FrameArena};
    use crate::{
        hir_eval::{resources, Domain, Exact},
        types::Prim,
    };
    let source = "keep(seed:~m[z]):z -> ~m[z] | functor ~m := \\unused -> seed\n!^ =>\n    ! print (@ (keep (?1 7z)) 0z)\n";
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
    let boolean = Type::Prim(Prim::B);
    let arrow = |input, output| Type::Fun(Box::new(input), Box::new(output));
    for result in [false, true] {
        let payload = Rc::new(V::Exact(Exact::integer(7, Domain::Integer)));
        let (value, carrier, wrong) = if result {
            (
                V::Outcome(Ok(payload)),
                Type::Result(Box::new(z.clone()), Box::new(string.clone())),
                Type::Result(Box::new(z.clone()), Box::new(boolean.clone())),
            )
        } else {
            (
                V::Optional(Some(payload)),
                Type::Optional(Box::new(z.clone())),
                Type::Seq(Box::new(z.clone())),
            )
        };
        let signature = arrow(z.clone(), carrier.clone());
        let callable = eval
            .user_function(factory.body, LexicalEnv::Linked(0), factory.span)
            .map_err(Control::into_error)
            .unwrap();
        let callable = Eval::specialize_result(callable, arrow(carrier.clone(), signature.clone()));
        let pending = eval
            .prepare_apply(
                callable,
                CallArgs::unary(value),
                Some(CallArgs::unary(carrier.clone())),
                Some(signature.clone()),
                factory.span,
                None,
            )
            .map_err(Control::into_error)
            .unwrap();
        let (body, env) = match pending {
            Evaluation::Next(body, env) | Evaluation::Guarded(body, env) => (body, env),
            _ => panic!("factory body"),
        };
        let mark = eval.frames.len();
        let saved = run(&mut eval, image, image.body(body).unwrap(), env, (mark, 0))
            .map_err(Control::into_error)
            .unwrap();
        for missing in [false, true] {
            let mut forged = saved.clone();
            let V::Fun(fun) = &mut forged else {
                unreachable!()
            };
            let fun = Rc::make_mut(fun);
            let expected = if missing {
                signature.clone()
            } else {
                arrow(z.clone(), wrong.clone())
            };
            fun.instance = Some(expected.clone());
            if missing {
                let Function::User { env, .. } = &mut fun.code else {
                    unreachable!()
                };
                *env = LexicalEnv::Linked(0);
            }
            // Both native heads satisfy Functor, and the authentic residual
            // declaration accepts the caller's requested instance. Only the
            // retained source binder can detect this counterfeit capture.
            let (target, _) = captura::checked_user_callable(
                image,
                eval.p,
                eval.callable_descriptors.as_deref(),
                &forged,
                &expected,
                factory.span,
            )
            .map_err(Control::into_error)
            .unwrap();
            let output = if missing {
                carrier.clone()
            } else {
                wrong.clone()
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
            let env = match pending {
                Evaluation::Next(_, env) | Evaluation::Guarded(_, env) => env,
                _ => panic!("counterfeit body preparation"),
            };
            let before = eval.fuel.remaining();
            let mark = eval.frames.len();
            let Err(error) = run(&mut eval, image, target, env, (mark, 0)) else {
                panic!("counterfeit constructor capture entered body");
            };
            assert!(Control::into_error(error)
                .message
                .contains("constructor evidence"));
            assert_eq!(eval.fuel.remaining(), before);
        }
    }
    assert!(output.is_empty());
}
