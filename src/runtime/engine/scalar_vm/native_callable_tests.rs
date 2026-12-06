//! Immediate native values and eager collection carriers share the checked
//! VM callback scheduler. Host action construction must remain inert.
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend, FsInput, HostCapabilities, HostEnvironment, OpenedInput,
    RuntimeInput, RuntimeOptions,
};

const NATIVE: &str =
    include_str!("../../../../tests/fixtures/consummatio/native-callable-forms.flx");
const COLLECTIONS: &str =
    include_str!("../../../../tests/fixtures/consummatio/map-collections.flx");
const FOLD_PREFIX: &str = r#"<< stream
add(acc:n,item:n):n := + acc item
by_seed : n -> (n -> n -> n) -> stream[n] -> n := &stream.fold
by_reducer : (n -> n -> n) -> n -> stream[n] -> n := &stream.foldwith
seeded := @ by_seed 4n
with_reducer := @ by_reducer &add
!^ =>
    first := @ seeded &add
    second := @ with_reducer 4n
    ! print "prepared"
"#;
const NATIVE_OUTPUT: &[u8] =
    b"begin\n-3\n9\n-4\n(6, 8)\nconstructed\n1\n1\n2\nprepared\ndynamic\nend\n";
const COLLECTION_OUTPUT: &[u8] = b"[?1 2 ?1 1 ?1 2]\n#{b : ?1 3; a : ?1 2; c : ?1 4}\n[10 20 30]\n";

#[test]
fn native_callable_rejects_forged_retained_prefix_and_residual_instances() {
    use super::{captura::checked_native_core_callable, *};
    use crate::{
        hir_eval::{
            resources,
            value::{BoundArgs, CallableOrigin, Fun},
            Domain, Exact,
        },
        types::Prim,
    };
    let z = Type::Prim(Prim::Z);
    let b = Type::Prim(Prim::B);
    let arrow = |input: Type, output: Type| Type::Fun(Box::new(input), Box::new(output));
    let residual = arrow(z.clone(), z.clone());
    let declared = arrow(z.clone(), residual.clone());
    let callable = |types, count, instance| {
        V::Fun(Rc::new(Fun {
            code: Function::Core(CoreOp::Add, declared.clone(), None),
            origin: CallableOrigin::None,
            bound: Some(Rc::new(BoundArgs {
                values: (0..count)
                    .map(|_| V::Exact(Exact::integer(7, Domain::Integer)))
                    .collect(),
                types,
                _memory: resources::reserve(0).unwrap(),
            })),
            instance: Some(instance),
        }))
    };
    assert!(!checked_native_core_callable(
        None,
        &callable(vec![z.clone()], 1, residual.clone()),
        &residual,
        Span::default()
    )
    .map_err(crate::hir_eval::engine::control::Control::into_error)
    .unwrap());
    for value in [
        callable(vec![b.clone()], 1, residual.clone()),
        callable(vec![], 1, residual.clone()),
        callable(vec![z.clone(), z.clone()], 2, residual.clone()),
        callable(vec![z.clone()], 1, arrow(b.clone(), z.clone())),
    ] {
        assert!(checked_native_core_callable(None, &value, &residual, Span::default()).is_err());
    }
    assert!(checked_native_core_callable(
        None,
        &callable(vec![z.clone()], 1, residual),
        &arrow(b, z),
        Span::default()
    )
    .is_err());
}

#[test]
fn passive_result_reference_cannot_change_its_checked_error_instance() {
    use super::{captura::checked_native_core_callable, *};
    use crate::types::Prim;
    let input = Type::Result(Box::new(Type::Prim(Prim::Z)), Box::new(Type::Prim(Prim::S)));
    let output = Type::Optional(Box::new(Type::Prim(Prim::Z)));
    let declared = Type::Fun(Box::new(input), Box::new(output.clone()));
    let callable =
        crate::hir_eval::function(Function::Core(CoreOp::ResOptional, declared.clone(), None));
    assert!(checked_native_core_callable(None, &callable, &declared, Span::default()).is_ok());
    let wrong = Type::Fun(
        Box::new(Type::Result(
            Box::new(Type::Prim(Prim::Z)),
            Box::new(Type::Prim(Prim::B)),
        )),
        Box::new(output),
    );
    assert!(checked_native_core_callable(None, &callable, &wrong, Span::default()).is_err());
}

#[test]
fn native_numeric_aliases_accept_renaming_and_reject_incompatible_instances() {
    use super::{captura::instantiate_native_reference, *};
    use crate::{
        hir_eval::value::{CallableOrigin, Fun},
        types::Prim,
    };

    let parsed = parser::parse("! =>\n    0n\n").unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let arrow = |input, output| Type::Fun(Box::new(input), Box::new(output));
    let r = Type::Prim(Prim::R);
    let z = Type::Prim(Prim::Z);
    let declared = arrow(Type::Var(8), r.clone());
    let demand = arrow(z, r.clone());
    let instantiate = |alias| {
        instantiate_native_reference(
            prepared.hir(),
            V::Fun(Rc::new(Fun {
                code: Function::Core(CoreOp::Sqrt, declared.clone(), None),
                origin: CallableOrigin::None,
                bound: None,
                instance: Some(alias),
            })),
            || Some(demand.clone()),
            Span::default(),
        )
    };
    assert!(matches!(
        instantiate(arrow(Type::Var(42), r.clone())),
        Ok(V::Fun(f)) if matches!(&f.code, Function::Core(CoreOp::Sqrt, ty, None) if ty == &demand)
    ));
    assert!(instantiate(arrow(Type::Prim(Prim::Q), r)).is_err());
    assert!(instantiate(arrow(Type::Var(42), Type::Var(42))).is_err());
}

#[test]
fn residual_native_template_requires_its_verified_origin_and_one_consistent_row() {
    use super::{
        captura::{checked_native_core_callable, instantiate_native_reference},
        *,
    };
    use crate::{
        hir::TableSchema,
        hir_eval::value::{function, native_template, CallableOrigin},
        types::Row,
    };

    let syntax = parser::parse(
        "materialize:[.{id:z, | ~r}] -> #.{id:z, | ~r} := & #:\n\
         other:[.{tag:s, | ~r}] -> #.{tag:s, | ~r} := & #:\n\
         !^ =>\n    ! print 0n\n",
    )
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let program = prepared.hir();
    let mut origins = program
        .arena
        .iter()
        .enumerate()
        .filter_map(|(index, node)| {
            matches!(
                node.kind,
                ExprKind::Reference(Target::Builtin(CoreOp::TableFrom))
            )
            .then_some(ExprId(index))
        });
    let origin = origins.next().unwrap();
    let foreign = origins.next().unwrap();
    let node = program.node(origin);
    let z = Type::Prim(Prim::Z);
    let s = Type::Prim(Prim::S);
    let row = |fields: &[(&str, &Type)], tail| {
        Type::Record(Row {
            fields: fields
                .iter()
                .map(|(name, ty)| ((*name).into(), (*ty).clone()))
                .collect(),
            tail,
        })
    };
    let signature = |input, output| {
        Type::Fun(
            Box::new(Type::Seq(Box::new(input))),
            Box::new(Type::Table(Box::new(output))),
        )
    };
    let retained_row = row(&[("id", &z), ("note", &s)], Some(u32::MAX - 1));
    let retained = signature(retained_row.clone(), retained_row);
    let concrete = signature(
        row(&[("id", &z), ("note", &s)], None),
        row(&[("note", &s), ("id", &z)], None),
    );
    let instantiate = |value, ty: &Type| {
        instantiate_native_reference(program, value, || Some(ty.clone()), Span::default())
    };
    let template = |op, source, schema| native_template(op, node.ty.clone(), schema, source);
    let value = template(CoreOp::TableFrom, origin, None);
    let symbolic = instantiate(value.clone(), &retained)
        .map_err(Control::into_error)
        .unwrap();
    assert!(matches!(&symbolic, V::Fun(fun) if matches!(fun.origin,
        CallableOrigin::NativeTemplate(source) if source == origin)));
    let alias = Eval::specialize_result(symbolic, retained);
    let closed = instantiate(alias.clone(), &concrete)
        .map_err(Control::into_error)
        .unwrap();
    let expected = TableSchema::Named(vec![("note".into(), s.clone()), ("id".into(), z.clone())]);
    assert!(
        matches!(&closed, V::Fun(fun) if matches!((&fun.origin, &fun.code),
        (CallableOrigin::None, Function::Core(CoreOp::TableFrom, ty, Some(layout)))
        if *ty == concrete && layout.as_ref() == &expected))
    );
    assert!(
        checked_native_core_callable(Some(program), &closed, &concrete, Span::default()).is_ok()
    );

    for forged in [
        template(CoreOp::TableFrom, foreign, None),
        template(CoreOp::TableFrom, ExprId(usize::MAX), None),
        template(CoreOp::Rows, origin, None),
        template(CoreOp::TableFrom, origin, Some(Rc::new(expected))),
    ] {
        assert!(instantiate(forged, &concrete).is_err());
    }
    let repeated_mismatch = signature(
        row(&[("id", &z), ("note", &s)], None),
        row(&[("id", &z), ("other", &s)], None),
    );
    assert!(instantiate(value, &repeated_mismatch).is_err());
    let missing_alias_field = row(&[("id", &z)], None);
    assert!(instantiate(
        alias,
        &signature(missing_alias_field.clone(), missing_alias_field)
    )
    .is_err());

    let unverified = function(Function::Core(CoreOp::TableFrom, node.ty.clone(), None));
    let unverified = instantiate(unverified, &concrete)
        .map_err(Control::into_error)
        .unwrap();
    assert!(
        checked_native_core_callable(Some(program), &unverified, &concrete, Span::default())
            .is_err()
    );
}

#[test]
fn pending_cross_prefix_checks_the_retained_row_when_its_remaining_arrow_closes() {
    use super::{
        captura::{checked_native_core_callable, instantiate_native_reference},
        *,
    };
    use crate::{
        hir::TableSchema,
        hir_eval::{
            resources,
            value::{native_template, BoundArgs, CallableOrigin},
            Table,
        },
        types::Row,
    };

    let syntax = parser::parse(
        "<< df\njoin:#.{id:z, | ~a} -> #.{tag:s, | ~b} -> #(.{id:z, | ~a}, .{tag:s, | ~b}) := &df.cross\n",
    )
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let program = prepared.hir();
    let origin = ExprId(
        program
            .arena
            .iter()
            .position(|node| {
                matches!(
                    node.kind,
                    ExprKind::Reference(Target::Builtin(CoreOp::CrossJoin))
                )
            })
            .unwrap(),
    );
    let source = program.node(origin);
    let row = |fields: &[(&str, Prim)], tail| {
        Type::Record(Row {
            fields: fields
                .iter()
                .map(|(name, ty)| ((*name).into(), Type::Prim(*ty)))
                .collect(),
            tail,
        })
    };
    let table = |row| Type::Table(Box::new(row));
    let arrow = |input, output| Type::Fun(Box::new(input), Box::new(output));
    let residual = |left: &Type, right: &Type| {
        arrow(
            table(right.clone()),
            table(Type::Tuple(vec![left.clone(), right.clone()])),
        )
    };
    let left = row(&[("note", Prim::S), ("id", Prim::Z)], None);
    let retained_type = table(left.clone());
    let retained_value =
        Table::from_rows([].into(), program.instance_schema(&retained_type).unwrap());
    let earlier = residual(&left, &row(&[("tag", Prim::S)], Some(u32::MAX - 1)));
    let width = row(&[("flag", Prim::B), ("tag", Prim::S)], None);
    let remaining = residual(&left, &width);
    let bound = |values, types| {
        Rc::new(BoundArgs {
            values,
            types,
            _memory: resources::reserve(0).unwrap(),
        })
    };
    let prefix = bound(vec![retained_value.clone()], vec![retained_type.clone()]);
    let pending = |origin, prefix, instance| {
        let V::Fun(mut fun) = native_template(
            CoreOp::CrossJoin,
            source.ty.clone(),
            source.table_schema.clone(),
            origin,
        ) else {
            unreachable!("native template is a callable value");
        };
        let value = Rc::get_mut(&mut fun).unwrap();
        value.bound = Some(prefix);
        value.instance = Some(instance);
        V::Fun(fun)
    };
    let instantiate = |value, ty: &Type| {
        instantiate_native_reference(program, value, || Some(ty.clone()), Span::default())
    };
    let value = pending(origin, Rc::clone(&prefix), earlier.clone());
    let still_pending = instantiate(value.clone(), &earlier)
        .map_err(Control::into_error)
        .unwrap();
    assert!(
        checked_native_core_callable(Some(program), &still_pending, &earlier, Span::default())
            .is_err()
    );

    let closed = instantiate(value, &remaining)
        .map_err(Control::into_error)
        .unwrap();
    let V::Fun(fun) = &closed else {
        panic!("concrete prefix lost the callable");
    };
    assert!(matches!(fun.origin, CallableOrigin::None));
    assert!(Rc::ptr_eq(fun.bound.as_ref().unwrap(), &prefix));
    assert_eq!(fun.instance.as_ref(), Some(&remaining));
    let whole = arrow(retained_type.clone(), remaining.clone());
    let layout = TableSchema::Positional(vec![left.clone(), width.clone()]);
    assert!(
        matches!(&fun.code, Function::Core(CoreOp::CrossJoin, ty, Some(schema))
        if ty == &whole && schema.as_ref() == &layout)
    );
    assert!(
        !checked_native_core_callable(Some(program), &closed, &remaining, Span::default())
            .map_err(Control::into_error)
            .unwrap()
    );

    let wrong_left = row(&[("other", Prim::N), ("id", Prim::Z)], None);
    for forged in [
        pending(ExprId(usize::MAX), Rc::clone(&prefix), earlier.clone()),
        pending(
            origin,
            bound(vec![retained_value.clone()], vec![]),
            earlier.clone(),
        ),
        pending(
            origin,
            bound(vec![], vec![retained_type.clone()]),
            earlier.clone(),
        ),
        pending(
            origin,
            bound(vec![retained_value], vec![table(wrong_left.clone())]),
            earlier.clone(),
        ),
        pending(origin, Rc::clone(&prefix), residual(&wrong_left, &width)),
    ] {
        assert!(instantiate(forged, &remaining).is_err());
    }
    assert!(instantiate(
        pending(origin, prefix, earlier),
        &residual(&wrong_left, &width)
    )
    .is_err());
}

#[test]
fn pending_query_filter_keeps_its_predicate_backing_across_row_instances() {
    use super::{
        captura::{checked_native_core_callable, instantiate_native_reference},
        *,
    };
    use crate::{
        hir::executable::NativePrefixSite,
        hir_eval::{
            relational::query::retained_filter_predicate,
            resources,
            value::{function, native_template, BoundArgs},
        },
        types::Row,
    };

    let syntax = parser::parse(
        r#"<< query
filter:(.{id:z, | ~r} -> b) -> query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := &query.filter
keep(row:.{id:z, | ~r}):b := > (.id row) 0z
"#,
    )
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let program = prepared.hir();
    let mut declarations = program.groups.iter().flatten();
    let origin = declarations.next().unwrap().body;
    let user = declarations.next().unwrap().body;
    let source = program.node(origin);
    let Type::Fun(predicate, residual) = &source.ty else {
        unreachable!("a query filter has a predicate and a remaining arrow");
    };
    let bound = Rc::new(BoundArgs {
        values: vec![function(Function::User {
            descriptor: program.callable_descriptor(user).unwrap(),
            env: LexicalEnv::Linked(0),
        })],
        types: vec![predicate.as_ref().clone()],
        _memory: resources::reserve(0).unwrap(),
    });
    let V::Fun(mut template) = native_template(
        CoreOp::QueryFilter,
        source.ty.clone(),
        source.table_schema.clone(),
        origin,
    ) else {
        unreachable!("a stamped query filter is callable");
    };
    let fun = Rc::get_mut(&mut template).unwrap();
    fun.bound = Some(bound.clone());
    fun.instance = Some(residual.as_ref().clone());
    let instance = |name: &str, prim| {
        let row = Type::Record(Row {
            fields: vec![
                (name.into(), Type::Prim(prim)),
                ("id".into(), Type::Prim(Prim::Z)),
            ],
            tail: None,
        });
        let query = Type::query(row);
        Type::Fun(Box::new(query.clone()), Box::new(query))
    };
    let first = instance("label", Prim::S);
    let second = instance("active", Prim::B);
    let close = |ty: &Type| {
        instantiate_native_reference(
            program,
            V::Fun(template.clone()),
            || Some(ty.clone()),
            Span::default(),
        )
        .map_err(Control::into_error)
        .unwrap()
    };
    for signature in [&first, &second] {
        let alias = Eval::specialize_result(close(signature), signature.clone());
        assert!(
            !checked_native_core_callable(Some(program), &alias, signature, Span::default())
                .map_err(Control::into_error)
                .unwrap()
        );
        let V::Fun(alias) = alias else {
            unreachable!("retyping preserves the filter callable");
        };
        assert!(Rc::ptr_eq(alias.bound.as_ref().unwrap(), &bound));
        assert_eq!(
            retained_filter_predicate(program, &alias, signature),
            NativePrefixSite::query_filter_predicate(signature)
        );
    }
    let reified = Eval::specialize_result(close(&first), first);
    assert!(
        checked_native_core_callable(Some(program), &reified, &second, Span::default()).is_err()
    );
    assert!(bound.types[0].find_map(Type::variable_id).is_some());
}

#[test]
fn native_math_reference_failures_keep_the_authored_scope_and_output() {
    for (source, expected, at) in [
        (
            include_str!("../../../../tests/fixtures/consummatio/math-reference-failure.flx"),
            b"before\n3\n".as_slice(),
            "math.sqrt\n",
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/eager-math-reference-failure.flx"),
            b"".as_slice(),
            "@ stored -1z",
        ),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let error = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                        )
                    })
                    .unwrap_err();
                (output, error)
            };
            let hir = run(ExecutionBackend::Hir);
            assert_eq!(hir.0, expected);
            assert_eq!(hir.1.start, source.find(at).unwrap());
            assert!(hir.1.message.contains("square root of a negative number"));
            assert_eq!(run(ExecutionBackend::Vm), hir);
        }
    }
}

#[test]
fn native_values_and_collection_map_preserve_output_work_and_vm_ownership() {
    for (source, expected) in [
        (NATIVE, NATIVE_OUTPUT),
        (COLLECTIONS, COLLECTION_OUTPUT),
        (FOLD_PREFIX, b"prepared\n"),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, max_work| {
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
                                max_work,
                                ..crate::ResourcePolicy::default()
                            },
                        },
                        true,
                    )
                });
                (result, output)
            };
            let (hir, output) = run(ExecutionBackend::Hir, usize::MAX);
            let (reference, _, logical) = hir.unwrap();
            assert_eq!(reference.status, 0);
            assert_eq!(output, expected, "{source}");
            let work = logical.unwrap().work_units;
            let (vm, actual) = run(ExecutionBackend::Vm, usize::MAX);
            let (candidate, metrics, logical) =
                vm.unwrap_or_else(|error| panic!("{error}: {source}"));
            assert_eq!(candidate.status, 0);
            assert_eq!(actual, expected);
            assert_eq!(logical.unwrap().work_units, work);
            assert!(metrics.scalar_vm_instructions > 0);
            if source == FOLD_PREFIX {
                assert_eq!(metrics.vm_partial_calls, 4);
                assert_eq!(metrics.vm_owned_stream_folds, 0);
            } else {
                assert!(metrics.vm_map_owned > 0);
            }
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_fallback_dispatches, 0);
            assert_eq!(metrics.hir_root_action_entries, 0);
            for cutoff in 1..=work + 1 {
                let view = |backend| {
                    let (result, output) = run(backend, cutoff);
                    (result.map(|value| value.0.status), output)
                };
                assert_eq!(
                    view(ExecutionBackend::Vm),
                    view(ExecutionBackend::Hir),
                    "optimize={optimize}, work={cutoff}: {source}"
                );
            }
        }
    }
}

#[test]
fn native_values_and_collection_map_preserve_every_cancellation_poll() {
    for source in [NATIVE, COLLECTIONS, FOLD_PREFIX] {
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
            let full = run(ExecutionBackend::Hir, None);
            assert!(full.0.is_ok());
            assert_eq!(run(ExecutionBackend::Vm, None), full);
            let mut finished = false;
            for cutoff in 0..1024 {
                let reference = run(ExecutionBackend::Hir, Some(cutoff));
                assert_eq!(
                    run(ExecutionBackend::Vm, Some(cutoff)),
                    reference,
                    "optimize={optimize}, poll={cutoff}: {source}"
                );
                if reference == full {
                    finished = true;
                    break;
                }
                assert_eq!(
                    reference.0.unwrap_err().message,
                    "R0001: execution cancelled"
                );
            }
            assert!(finished);
        }
    }
}

#[test]
fn inert_native_host_construction_does_not_require_force_time_grants() {
    let source = "<< io\n!^ =>\n    prints := @: &print [1z 2z]\n    reads := @: &io.read [\"never-opened.flx\"]\n";
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        for (backend, capabilities) in [
            (ExecutionBackend::Hir, HostCapabilities::NONE),
            (ExecutionBackend::Vm, HostCapabilities::NONE),
            (ExecutionBackend::Hir, HostCapabilities::ALL),
            (ExecutionBackend::Vm, HostCapabilities::ALL),
        ] {
            let mut output = Vec::new();
            let result = backend.during(|| {
                prepared.run_in_host(
                    HostEnvironment {
                        files: &mut UnopenedInput,
                        stdin: &mut std::io::empty(),
                        arguments: &[],
                        stdout: &mut output,
                        capabilities,
                    },
                    RuntimeOptions {
                        optimize,
                        ..RuntimeOptions::default()
                    },
                )
            });
            assert_eq!(result.unwrap().status, 0);
            assert!(output.is_empty());
        }
    }
}

struct UnopenedInput;

impl RuntimeInput for UnopenedInput {
    fn open(&mut self, _path: &str) -> std::io::Result<OpenedInput> {
        panic!("constructing an inert action must not open its input")
    }
}

#[test]
fn native_value_transport_keeps_absence_and_first_callback_fault_attribution() {
    let sources = [
        "!^ =>\n    pending := @: &print [1z]\n    ! print \"begin\"\n    missing := ?! (.: 2n pending)\n    done := ^? ! missing\n",
        "fail(row:.{value:z}):z := // 1z (.value row)\nrows := #[.{value := 0z} .{value := 1z}]\n!^ =>\n    ! print \"begin\"\n    ! print (@: &fail rows)\n",
        "fail(value:z):z := // 1z value\nentries := #{\"first\" : 0z,\"later\" : 1z}\n!^ =>\n    ! print \"begin\"\n    ! print (@: &fail entries)\n",
    ];
    for source in sources {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, max_work, poll| {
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
                                        max_work,
                                        ..crate::ResourcePolicy::default()
                                    },
                                },
                                &token,
                            )
                        })
                        .map(|result| result.status)
                };
                let result = match poll {
                    Some(cutoff) => during_poll_countdown(cutoff, execute),
                    None => execute(),
                };
                (result, output)
            };
            let full = run(ExecutionBackend::Hir, usize::MAX, None);
            assert!(full.0.is_err());
            assert_eq!(full.1, b"begin\n");
            assert_eq!(run(ExecutionBackend::Vm, usize::MAX, None), full);
            let mut completed = false;
            for work in 1..256 {
                let reference = run(ExecutionBackend::Hir, work, None);
                assert_eq!(
                    run(ExecutionBackend::Vm, work, None),
                    reference,
                    "work={work}: {source}"
                );
                if reference == full {
                    completed = true;
                    break;
                }
            }
            assert!(completed);
            completed = false;
            for cutoff in 0..1024 {
                let reference = run(ExecutionBackend::Hir, usize::MAX, Some(cutoff));
                assert_eq!(
                    run(ExecutionBackend::Vm, usize::MAX, Some(cutoff)),
                    reference,
                    "poll={cutoff}: {source}"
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

#[test]
fn transported_native_actions_recheck_current_grants_at_each_force() {
    let source = "!^ =>\n    pending := @: &print [1z]\n    done := ^? ! (?! (.: 1n pending))\n";
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        for capabilities in [
            HostCapabilities::NONE,
            HostCapabilities::ALL,
            HostCapabilities::NONE,
        ] {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let result = backend
                    .during(|| {
                        prepared.run_in_host(
                            HostEnvironment {
                                files: &mut UnopenedInput,
                                stdin: &mut std::io::empty(),
                                arguments: &[],
                                stdout: &mut output,
                                capabilities,
                            },
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                        )
                    })
                    .map(|result| result.status);
                (result, output)
            };
            let reference = run(ExecutionBackend::Hir);
            if capabilities == HostCapabilities::ALL {
                assert_eq!(reference, (Ok(0), b"1\n".to_vec()));
            } else {
                assert!(reference
                    .0
                    .as_ref()
                    .unwrap_err()
                    .message
                    .contains("denied stdout"));
                assert!(reference.1.is_empty());
            }
            assert_eq!(run(ExecutionBackend::Vm), reference);
        }
    }
}

#[test]
fn action_references_require_the_checked_source_origin() {
    use super::{captura::checked_native_core_callable, *};
    use crate::hir_eval::value::function_with_context;

    let syntax = parser::parse(
        "<< act\n<< actopt\nplain:z->!z := &act.pure\noptional:z->actopt[z] := &actopt.pure\n",
    )
    .unwrap();
    let checked = prepare(&syntax, Mode::Script).unwrap();
    let source = checked.hir();
    let origin = |operation| {
        source.arena.iter().position(|node| {
            matches!(node.kind, ExprKind::Reference(Target::Builtin(op)) if op == operation)
        }).map(ExprId).unwrap()
    };
    let plain = origin(CoreOp::ActionPure);
    let foreign = origin(CoreOp::ActOptPure);
    let signature = &source.node(plain).ty;
    let native = |origin| {
        function_with_context(
            Function::Core(CoreOp::ActionPure, signature.clone(), None),
            origin,
        )
    };
    for (origin, admitted) in [(Some(plain), true), (None, false), (Some(foreign), false)] {
        assert_eq!(
            checked_native_core_callable(Some(source), &native(origin), signature, Span::default())
                .is_ok(),
            admitted,
        );
    }
}
