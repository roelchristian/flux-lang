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
