use super::*;
use crate::{
    hir_eval::{value::function, Function, RuntimeOptions},
    types::Prim,
};

fn row() -> Type {
    Type::Tuple(vec![Type::Prim(Prim::Z), Type::Prim(Prim::Z)])
}

fn schema() -> Rc<TableSchema> {
    Rc::new(TableSchema::Positional(vec![
        Type::Prim(Prim::Z),
        Type::Prim(Prim::Z),
    ]))
}

fn node(row: &Type, schema: Rc<TableSchema>, kind: Plan, at: usize) -> Rc<Query> {
    let V::Query(plan) = Query::make(row, schema, kind, Span::new(at, at + 1))
        .ok()
        .unwrap()
    else {
        unreachable!()
    };
    plan
}

fn source() -> Rc<Query> {
    let schema = schema();
    let V::Table(table) = Table::from_rows(SharedValues::from([]), schema.clone()) else {
        unreachable!()
    };
    node(&row(), schema, Plan::Source(table), 0)
}

fn mapper(input: Type, output: Type) -> Mapper {
    Mapper {
        ty: Type::Fun(Box::new(input), Box::new(output)),
        callback: function(Function::Identity),
    }
}

#[test]
fn query_ticket_requires_closed_proofs_in_upstream_first_order() {
    let _scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
    let input = source();
    let t = Type::Table(Box::new(input.row.clone()));
    let left = node(
        &input.row,
        schema(),
        Plan::Reshape(mapper(t.clone(), t.clone()), input.clone()),
        10,
    );
    let cell = Type::Prim(Prim::N);
    let row = Type::Tuple(vec![input.row.clone(), cell.clone()]);
    let right = node(
        &row,
        Rc::new(TableSchema::Positional(vec![
            input.row.clone(),
            cell.clone(),
        ])),
        Plan::Window(mapper(t.clone(), Type::Seq(Box::new(cell))), left.clone()),
        20,
    );
    let mut visited = Vec::new();
    let mut check = |_: &V, _: &Type, at: Span| {
        visited.push(at.start);
        true
    };
    assert!(Ticket::prepare(&right, Some(&mut check)).is_some());
    assert_eq!(visited, [10, 20]);

    visited.clear();
    let mut first_declines = |_: &V, _: &Type, at: Span| {
        visited.push(at.start);
        false
    };
    assert!(Ticket::prepare(&right, Some(&mut first_declines)).is_none());
    assert_eq!(visited, [10]);

    let open = Type::Table(Box::new(Type::Var(0)));
    let open_plan = node(
        &input.row,
        schema(),
        Plan::Reshape(mapper(open, t), left),
        30,
    );
    assert!(Ticket::prepare(&open_plan, Some(&mut |_, _, _| panic!("open proof"))).is_none());
    assert!(Ticket::prepare(&open_plan, None).is_some());
}

#[test]
fn query_ticket_never_uses_limit_to_hide_unsupported_upstream_work() {
    let _scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
    let input = source();
    let predicate = mapper(input.row.clone(), Type::Prim(Prim::B));
    let filter = node(
        &input.row,
        schema(),
        Plan::Filter(predicate, input.clone()),
        10,
    );
    let limit = node(
        &input.row,
        schema(),
        Plan::Limit(exact_i128(0, Domain::Natural), filter),
        20,
    );
    let mut no_callbacks = |_: &V, _: &Type, _: Span| panic!("not a whole-table barrier");
    assert!(Ticket::prepare(&limit, Some(&mut no_callbacks)).is_none());
    assert!(Ticket::prepare(&limit, None).is_some());

    let mut deep = input;
    for at in 0..OWNED_BARRIERS {
        deep = node(
            &deep.row.clone(),
            schema(),
            Plan::Limit(exact_i128(0, Domain::Natural), deep),
            at,
        );
    }
    assert!(Ticket::prepare(&deep, Some(&mut no_callbacks)).is_none());
    assert!(Ticket::prepare(&deep, None).is_some());
}

#[test]
fn query_distinct_ticket_owns_only_callback_free_named_chains() {
    let scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
    let fields = vec![("id".to_owned(), Type::Prim(Prim::Z))];
    let row = Type::Record(crate::types::Row {
        fields: fields.clone(),
        tail: None,
    });
    let schema = Rc::new(TableSchema::Named(fields));
    let V::Table(table) = Table::from_rows(SharedValues::from([]), schema.clone()) else {
        unreachable!()
    };
    let source = node(&row, schema.clone(), Plan::Source(table), 0);
    let distinct = node(&row, schema.clone(), Plan::Distinct(source.clone()), 10);
    let limit = node(
        &row,
        schema.clone(),
        Plan::Limit(exact_i128(0, Domain::Natural), distinct.clone()),
        20,
    );
    let baseline = scope.tracked_live_bytes();
    let ticket = Ticket::prepare_distinct(&limit, &row).unwrap();
    assert_eq!(ticket.owned_extent, NonZeroUsize::new(3));
    let cursor = ticket.open_compact_owned(limit.span).ok().unwrap();
    assert_eq!(
        scope.tracked_live_bytes() - baseline,
        3 * std::mem::size_of::<Visit>() + std::mem::size_of::<V>()
    );
    drop(cursor);
    assert_eq!(scope.tracked_live_bytes(), baseline);
    let mut wrong_extent = node(
        &row,
        schema.clone(),
        Plan::Limit(exact_i128(0, Domain::Natural), distinct.clone()),
        21,
    );
    Rc::get_mut(&mut wrong_extent).unwrap().depth = 2;
    assert!(Ticket::prepare_distinct(&wrong_extent, &row).is_none());
    assert!(Ticket::prepare_distinct(&source, &row).is_none());
    assert!(Ticket::prepare_distinct(&limit, &Type::Prim(Prim::Z)).is_none());
    assert!(Ticket::prepare(&distinct, Some(&mut |_, _, _| true)).is_none());
    let table_ty = Type::Table(Box::new(row.clone()));
    let barrier = node(
        &row,
        schema.clone(),
        Plan::Reshape(mapper(table_ty.clone(), table_ty), distinct),
        30,
    );
    assert!(Ticket::prepare_distinct(&barrier, &row).is_none());
    let changed_schema = node(
        &row,
        Rc::new(TableSchema::Named(vec![(
            "renamed".to_owned(),
            Type::Prim(Prim::Z),
        )])),
        Plan::Distinct(source),
        40,
    );
    assert!(Ticket::prepare_distinct(&changed_schema, &row).is_none());
}

#[test]
fn generic_query_ticket_checks_all_retained_callbacks_schemas_and_unhidden_work() {
    let _scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
    let syntax = crate::parser::parse("! =>\n    0n\n").unwrap();
    let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let program = ready.execution_ir().program();
    let input = source();
    let table = Type::Table(Box::new(row()));
    let reshaped = node(
        &row(),
        input.schema.clone(),
        Plan::Reshape(mapper(table.clone(), table.clone()), input.clone()),
        10,
    );
    let sorted = node(
        &row(),
        reshaped.schema.clone(),
        Plan::Sort(mapper(row(), Type::Prim(Prim::Z)), false, reshaped),
        20,
    );
    let output_row = Type::Tuple(vec![row(), Type::Prim(Prim::Z)]);
    let window = node(
        &output_row,
        Rc::new(TableSchema::Positional(vec![row(), Type::Prim(Prim::Z)])),
        Plan::Window(
            mapper(table, Type::Seq(Box::new(Type::Prim(Prim::Z)))),
            sorted,
        ),
        30,
    );
    let limited = node(
        &output_row,
        window.schema.clone(),
        Plan::Limit(exact_i128(0, Domain::Natural), window),
        40,
    );
    let mut visited = Vec::new();
    assert!(
        Ticket::prepare_generic(&limited, &output_row, program, &mut |_, _, at| {
            visited.push(at.start);
            true
        })
        .is_some()
    );
    assert_eq!(visited, [10, 20, 30]);
    visited.clear();
    assert!(
        Ticket::prepare_generic(&limited, &output_row, program, &mut |_, _, at| {
            visited.push(at.start);
            false
        })
        .is_none()
    );
    assert_eq!(
        visited,
        [10],
        "Limit0 must not hide the first retained callback"
    );
    assert!(
        Ticket::prepare_generic(&limited, &row(), program, &mut |_, _, _| panic!(
            "wrong terminal row"
        ))
        .is_none()
    );

    let make_sort = || {
        node(
            &row(),
            input.schema.clone(),
            Plan::Sort(mapper(row(), Type::Prim(Prim::Z)), false, input.clone()),
            50,
        )
    };
    let mut forged = make_sort();
    Rc::get_mut(&mut forged).unwrap().schema = Rc::new(forged.schema.as_ref().clone());
    assert!(
        Ticket::prepare_generic(&forged, &row(), program, &mut |_, _, _| panic!(
            "foreign schema identity"
        ))
        .is_none()
    );
    let mut forged = make_sort();
    Rc::get_mut(&mut forged).unwrap().depth = 1;
    assert!(
        Ticket::prepare_generic(&forged, &row(), program, &mut |_, _, _| panic!(
            "forged depth"
        ))
        .is_none()
    );
    let wrong_input = node(
        &row(),
        input.schema.clone(),
        Plan::Sort(
            mapper(Type::Prim(Prim::Z), Type::Prim(Prim::Z)),
            false,
            input.clone(),
        ),
        60,
    );
    assert!(
        Ticket::prepare_generic(&wrong_input, &row(), program, &mut |_, _, _| panic!(
            "wrong key input"
        ))
        .is_none()
    );
    let open_key = node(
        &row(),
        input.schema.clone(),
        Plan::Sort(mapper(row(), Type::Var(1)), false, input.clone()),
        60,
    );
    assert!(
        Ticket::prepare_generic(&open_key, &row(), program, &mut |_, _, _| panic!(
            "unresolved key witness"
        ))
        .is_none()
    );

    let wrong_projection = node(
        &row(),
        input.schema.clone(),
        Plan::Project(mapper(row(), Type::Prim(Prim::Z)), input.clone()),
        70,
    );
    assert!(!Ticket::requires_graph(&wrong_projection));
    assert!(
        Ticket::prepare_generic(&wrong_projection, &row(), program, &mut |_, _, _| panic!(
            "projection output must match the checked row"
        ))
        .is_none()
    );

    for (domain, result) in [
        (Type::Prim(Prim::Z), Type::Prim(Prim::B)),
        (row(), Type::Prim(Prim::Z)),
    ] {
        let forged = node(
            &row(),
            input.schema.clone(),
            Plan::Filter(mapper(domain, result), input.clone()),
            90,
        );
        assert!(!Ticket::requires_graph(&forged));
        assert!(
            Ticket::prepare_generic(&forged, &row(), program, &mut |_, _, _| panic!(
                "no callback admission for a forged predicate signature"
            ))
            .is_none()
        );
    }
}

#[test]
fn generic_query_reservation_uses_the_existing_language_depth_bound() {
    let scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
    let syntax = crate::parser::parse("! =>\n    0n\n").unwrap();
    let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let program = ready.execution_ir().program();
    let mut plan = source();
    for at in 0..40 {
        plan = node(
            &row(),
            plan.schema.clone(),
            Plan::Limit(exact_i128(1, Domain::Natural), plan),
            at,
        );
    }
    assert!(Ticket::prepare(&plan, Some(&mut |_, _, _| true)).is_none());
    let baseline = scope.tracked_live_bytes();
    let ticket = Ticket::prepare_generic(&plan, &row(), program, &mut |_, _, _| true).unwrap();
    assert_eq!(ticket.owned_extent, NonZeroUsize::new(41));
    let cursor = ticket.open_compact_owned(plan.span).ok().unwrap();
    assert_eq!(
        scope.tracked_live_bytes() - baseline,
        41 * std::mem::size_of::<Visit>() + std::mem::size_of::<V>()
    );
    drop(cursor);
    assert_eq!(scope.tracked_live_bytes(), baseline);
}

#[test]
fn generic_query_ordering_return_rejects_foreign_owner_schema_and_stack() {
    let _scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
    let syntax = crate::parser::parse("! =>\n    0n\n").unwrap();
    let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let program = ready.execution_ir().program();
    let input = source();
    let owner = node(
        &row(),
        input.schema.clone(),
        Plan::Sort(mapper(row(), Type::Prim(Prim::Z)), false, input.clone()),
        10,
    );
    let parent = node(
        &row(),
        owner.schema.clone(),
        Plan::Limit(exact_i128(1, Domain::Natural), owner.clone()),
        20,
    );
    let output = match &input.kind {
        Plan::Source(table) => V::Table(table.clone()),
        _ => unreachable!(),
    };
    let resume = || {
        let mut cursor = Ticket::prepare_generic(&parent, &row(), program, &mut |_, _, _| true)
            .unwrap()
            .open_compact_owned(parent.span)
            .ok()
            .unwrap();
        cursor.tasks.clear();
        cursor.tasks.push(Visit::Execute(parent.clone(), None));
        RowResume {
            owner: owner.clone(),
            parked_values: 0,
            cursor,
            schema: input.schema.clone(),
        }
    };
    assert!(resume().validate_output(&output).is_ok());
    let mut forged = resume();
    forged.owner = node(
        &row(),
        input.schema.clone(),
        Plan::Sort(mapper(row(), Type::Prim(Prim::Z)), false, input.clone()),
        30,
    );
    assert!(forged.validate_output(&output).is_err());
    let mut forged = resume();
    forged.cursor.values.push(V::Unit);
    assert!(forged.validate_output(&output).is_err());
    let mut forged = resume();
    forged.cursor.protocol = Protocol::Barriers;
    assert!(forged.validate_output(&output).is_err());
    let wrong_schema = Table::from_rows(
        SharedValues::from([]),
        Rc::new(TableSchema::Named(vec![("x".into(), Type::Prim(Prim::Z))])),
    );
    assert!(resume().validate_output(&wrong_schema).is_err());
}

#[test]
fn generic_query_schema_relates_labels_rigidly_without_changing_actual_order() {
    use crate::types::{NominalId, Row};
    let syntax = crate::parser::parse("! =>\n    0n\n").unwrap();
    let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let program = ready.execution_ir().program();
    let z = Type::Prim(Prim::Z);
    let n = Type::Prim(Prim::N);
    let row = Type::Record(Row {
        fields: vec![("first".into(), z.clone()), ("second".into(), n.clone())],
        tail: None,
    });
    let actual = TableSchema::Named(vec![
        ("second".into(), n.clone()),
        ("first".into(), z.clone()),
    ]);
    assert!(schema_matches_row(program, &row, &actual));
    assert_eq!(
        actual,
        TableSchema::Named(vec![
            ("second".into(), n.clone()),
            ("first".into(), z.clone())
        ])
    );
    for wrong in [
        TableSchema::Named(vec![
            ("second".into(), n.clone()),
            ("other".into(), z.clone()),
        ]),
        TableSchema::Named(vec![
            ("second".into(), z.clone()),
            ("first".into(), z.clone()),
        ]),
        TableSchema::Positional(vec![z, n]),
    ] {
        assert!(!schema_matches_row(program, &row, &wrong));
    }
    let first = Type::Nominal(NominalId {
        id: 301,
        name: "same spelling".into(),
    });
    let second = Type::Nominal(NominalId {
        id: 302,
        name: "same spelling".into(),
    });
    let nominal_row = Type::Record(Row {
        fields: vec![("value".into(), first)],
        tail: None,
    });
    assert!(!schema_matches_row(
        program,
        &nominal_row,
        &TableSchema::Named(vec![("value".into(), second)])
    ));
}

#[test]
fn empty_plan_ticket_requires_the_original_empty_callback_free_source() {
    let _scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
    let syntax = crate::parser::parse("! =>\n    0n\n").unwrap();
    let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let program = ready.execution_ir().program();
    let row = |id| Type::Tuple(vec![Type::Var(id), Type::Var(id)]);
    let schema = Rc::new(TableSchema::Positional(vec![Type::Var(1), Type::Var(1)]));
    let V::Table(table) = Table::from_rows(SharedValues::from([]), schema.clone()) else {
        unreachable!()
    };
    let source = node(&row(2), schema.clone(), Plan::Source(table), 10);
    let prepare = |plan: &Rc<Query>, span, depth| {
        let proof = EmptyQueryPlan {
            source: crate::hir::ExprId(0),
            anchor: QueryPlanAnchor::Table(TableValueKind::Empty),
            depth,
            last_callback: None,
            output_class: QueryTableClass::Empty,
            zero_limit_depth: None,
        };
        Ticket::prepare_symbolic_plan(plan, &row(3), &row(4), span, proof, program, |_| None)
    };
    assert!(prepare(&source, Span::new(10, 11), 1).is_some());
    assert!(prepare(&source, Span::new(11, 12), 1).is_none());

    let limit = node(
        &row(2),
        schema.clone(),
        Plan::Limit(exact_i128(1, Domain::Natural), source.clone()),
        20,
    );
    assert!(prepare(&limit, Span::new(10, 11), 2).is_some());
    assert!(prepare(&limit, Span::new(10, 11), 1).is_none());
    assert!(prepare(&limit, Span::new(20, 21), 2).is_none());

    let filter = node(
        &row(2),
        schema.clone(),
        Plan::Filter(mapper(row(2), Type::Prim(Prim::B)), source),
        10,
    );
    assert!(prepare(&filter, Span::new(10, 11), 2).is_none());

    let V::Table(nonempty) = Table::from_rows(SharedValues::from([V::Unit]), schema.clone()) else {
        unreachable!()
    };
    let source = node(&row(2), schema, Plan::Source(nonempty), 10);
    assert!(prepare(&source, Span::new(10, 11), 1).is_none());
}

#[test]
fn symbolic_ticket_requires_the_checked_zero_limit_at_its_exact_depth() {
    let _scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
    let syntax = crate::parser::parse("! =>\n    0n\n").unwrap();
    let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let program = ready.execution_ir().program();
    let field = Type::Optional(Box::new(Type::Var(1)));
    let row = Type::Tuple(vec![field.clone()]);
    let layout = Rc::new(TableSchema::Positional(vec![field]));
    let values = SharedValues::from([V::Tuple(SharedValues::from([V::Optional(None)]))]);
    let V::Table(table) = Table::from_rows(values, layout.clone()) else {
        unreachable!()
    };
    let source = node(&row, layout.clone(), Plan::Source(table), 10);
    let limit = |count| {
        node(
            &row,
            layout.clone(),
            Plan::Limit(exact_i128(count, Domain::Natural), source.clone()),
            20,
        )
    };
    let proof = EmptyQueryPlan {
        source: crate::hir::ExprId(0),
        anchor: QueryPlanAnchor::Table(TableValueKind::AbsentOptionals),
        depth: 2,
        last_callback: None,
        output_class: QueryTableClass::Empty,
        zero_limit_depth: NonZeroUsize::new(2),
    };
    let prepare = |plan: &Rc<Query>, proof| {
        Ticket::prepare_symbolic_plan(plan, &row, &row, source.span, proof, program, |_| None)
    };
    assert!(prepare(&limit(0), proof).is_some());
    assert!(prepare(&limit(1), proof).is_none());
    for zero_limit_depth in [None, NonZeroUsize::new(1), NonZeroUsize::new(3)] {
        assert!(prepare(
            &limit(0),
            EmptyQueryPlan {
                zero_limit_depth,
                ..proof
            },
        )
        .is_none());
    }
}

#[test]
fn absent_filter_source_requires_missing_cells_in_the_authored_symbolic_columns() {
    use crate::types::Row;

    let _scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
    let symbolic = Type::Optional(Box::new(Type::Var(1)));
    let concrete = Type::Optional(Box::new(Type::Prim(Prim::Z)));
    let authored_row = Type::Record(Row {
        fields: vec![
            ("ghost".into(), symbolic.clone()),
            ("known".into(), concrete.clone()),
        ],
        tail: None,
    });
    let live_layout = Rc::new(TableSchema::Named(vec![
        ("known".into(), concrete),
        ("ghost".into(), symbolic),
    ]));
    let present = V::Optional(Some(Rc::new(exact_i128(7, Domain::Integer))));
    let row = |ghost| {
        V::named_record(SharedValues::from([
            ("known".into(), present.clone()),
            ("ghost".into(), ghost),
        ]))
    };
    for (rows, matches) in [
        (vec![row(V::Optional(None))], true),
        (vec![row(V::Optional(None)), row(present.clone())], false),
        (Vec::new(), false),
    ] {
        let V::Table(table) = Table::from_rows(rows.into(), live_layout.clone()) else {
            unreachable!()
        };
        assert_eq!(table.matches_absent_optionals(&authored_row), matches);
    }

    let score = Type::Prim(Prim::Z);
    let nested = Type::Tuple(vec![authored_row.clone(), score.clone()]);
    let nested_layout = Rc::new(TableSchema::Positional(vec![authored_row.clone(), score]));
    for (cell, matches) in [(V::Optional(None), true), (present.clone(), false)] {
        let windowed = V::Tuple(SharedValues::from([
            row(cell),
            exact_i128(1, Domain::Integer),
        ]));
        let V::Table(table) =
            Table::from_rows(SharedValues::from([windowed]), nested_layout.clone())
        else {
            unreachable!()
        };
        assert_eq!(table.matches_absent_optionals(&nested), matches);
    }

    let nullable = Type::Optional(Box::new(authored_row));
    let joined = Type::Tuple(vec![nullable.clone()]);
    let joined_layout = Rc::new(TableSchema::Positional(vec![nullable]));
    for (value, matches) in [
        (V::Optional(None), true),
        (V::Optional(Some(Rc::new(row(V::Optional(None))))), true),
        (V::Optional(Some(Rc::new(row(present.clone())))), false),
    ] {
        let wrapped = V::Tuple(SharedValues::from([value]));
        let V::Table(table) =
            Table::from_rows(SharedValues::from([wrapped]), joined_layout.clone())
        else {
            unreachable!()
        };
        assert_eq!(table.matches_absent_optionals(&joined), matches);
    }
}

#[test]
fn shared_join_preflight_visits_each_identity_once_and_reserves_both_stacks() {
    let _scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
    let syntax = crate::parser::parse("! =>\n    0n\n").unwrap();
    let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let program = ready.execution_ir().program();
    let mut plan = source();
    let joins = 50;
    for at in 0..joins {
        plan = node(
            &row(),
            plan.schema.clone(),
            Plan::Join {
                op: CoreOp::SemiJoin,
                left_key: mapper(row(), Type::Prim(Prim::Z)),
                right_key: mapper(row(), Type::Prim(Prim::Z)),
                left: plan.clone(),
                right: plan,
            },
            at,
        );
    }
    let mut checks = 0;
    let GraphAdmission::Owned(ticket) =
        Ticket::prepare_graph(&plan, &row(), program, &mut |_, _, _| {
            checks += 1;
            true
        })
        .ok()
        .unwrap()
    else {
        panic!("shared query graph must admit");
    };
    assert_eq!(checks, 2 * joins);
    assert_eq!(ticket.owned_extent, NonZeroUsize::new(2 * joins + 1));
    assert_eq!(ticket.owned_values.get(), joins + 1);
}

#[test]
fn aggregate_preflight_rejects_a_foreign_summary_table_before_any_callback() {
    let _scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
    let syntax = crate::parser::parse("! =>\n    0n\n").unwrap();
    let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let input = source();
    let forged = node(
        &row(),
        input.schema.clone(),
        Plan::Aggregate(
            mapper(row(), Type::Prim(Prim::Z)),
            mapper(
                Type::Prim(Prim::Z),
                Type::Fun(
                    Box::new(Type::Table(Box::new(Type::Prim(Prim::Z)))),
                    Box::new(row()),
                ),
            ),
            input,
        ),
        10,
    );
    assert!(matches!(
        Ticket::prepare_graph(
            &forged,
            &row(),
            ready.execution_ir().program(),
            &mut |_, _, _| panic!("malformed aggregate reached callback proof"),
        )
        .ok()
        .unwrap(),
        GraphAdmission::Invalid
    ));
}

#[test]
fn generic_query_schema_preserves_shared_symbolic_cell_types() {
    let syntax = crate::parser::parse("unit := ()").unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let field = |name: &str, ty| (String::from(name), Type::Optional(Box::new(ty)));
    let row = Type::Record(crate::types::Row {
        fields: vec![field("left", Type::Var(0)), field("right", Type::Var(0))],
        tail: None,
    });
    let layout =
        |right| TableSchema::Named(vec![field("right", right), field("left", Type::Var(1))]);
    assert!(checked_plan_schema(
        prepared.hir(),
        &row,
        &layout(Type::Var(1))
    ));
    for incompatible in [Type::Var(2), Type::Prim(Prim::N)] {
        assert!(!checked_plan_schema(
            prepared.hir(),
            &row,
            &layout(incompatible)
        ));
    }
}
