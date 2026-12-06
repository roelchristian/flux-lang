//! Recheck empty sequences and absent Optional cells against their checked table producers.
use super::{ExprId, HirProgram, Type, V};
use crate::{
    hir::{
        executable::{equivalent_type, signature_instance_in, TableValueKind},
        TableSchema,
    },
    hir_eval::value::Record,
    types::Row,
};

fn named_table_row(ty: &Type) -> Option<&Row> {
    let Type::Table(row) = ty else {
        return None;
    };
    match row.as_ref() {
        Type::Record(row) if row.tail.is_none() => Some(row),
        _ => None,
    }
}

fn matches_layout(row: &Row, layout: &TableSchema) -> bool {
    let TableSchema::Named(fields) = layout else {
        return false;
    };
    row.fields.len() == fields.len()
        && row.fields.iter().all(|(label, checked)| {
            fields
                .iter()
                .any(|(name, actual)| label == name && equivalent_type(checked, actual))
        })
}

fn column_types(row: &Row) -> bool {
    row.tail.is_none() && row.fields.iter().all(|(_, ty)| matches!(ty, Type::Seq(_)))
}

fn matches_columns(row: &Row, live_columns: &Record) -> bool {
    column_types(row)
        && live_columns.len() == row.fields.len()
        && row.fields.iter().all(|(label, _)| {
            matches!(live_columns.field(label), Some(V::Sequence(cells)) if cells.is_empty())
        })
}

pub(super) fn matches_producer(ty: &Type, value: &V) -> bool {
    match (ty, value) {
        (Type::Seq(_), V::Sequence(cells)) => cells.is_empty(),
        (Type::Record(row), V::Record(columns)) => matches_columns(row, columns),
        _ => false,
    }
}

fn matches_optional_cell(ty: &Type, value: &V) -> bool {
    ty.find_map(Type::variable_id).is_none()
        || matches!((ty, value), (Type::Optional(_), V::Optional(None)))
}

fn matches_absent_row(ty: &Type, value: &V) -> bool {
    match (ty, value) {
        (Type::Record(row), V::Record(values)) if row.tail.is_none() => {
            row.fields.len() == values.len()
                && row.fields.iter().all(|(name, ty)| {
                    values
                        .field(name)
                        .is_some_and(|cell| matches_optional_cell(ty, cell))
                })
        }
        (Type::Tuple(types), V::Tuple(values)) => {
            types.len() == values.len()
                && types
                    .iter()
                    .zip(values.iter())
                    .all(|(ty, cell)| matches_optional_cell(ty, cell))
        }
        (Type::Optional(_), cell) => matches_optional_cell(ty, cell),
        _ => false,
    }
}

fn matches_absent_columns(row: &Row, values: &Record) -> bool {
    if row.tail.is_some() || row.fields.len() != values.len() {
        return false;
    }
    let mut has_rows = false;
    for (name, ty) in &row.fields {
        let (Type::Seq(item), Some(V::Sequence(cells))) = (ty, values.field(name)) else {
            return false;
        };
        has_rows |= !cells.is_empty();
        if item.find_map(Type::variable_id).is_some()
            && (!matches!(item.as_ref(), Type::Optional(_))
                || !cells.iter().all(|cell| matches!(cell, V::Optional(None))))
        {
            return false;
        }
    }
    // The ordinary column kernel still checks equal heights and reports
    // the authored length diagnostic before attempting materialization.
    has_rows
}

pub(super) fn matches_absent_producer(ty: &Type, value: &V) -> bool {
    // Use the original source type: a later concrete instantiation does
    // not change which Optional payloads were checked to be absent.
    ty.find_map(Type::variable_id).is_some()
        && match (ty, value) {
            (Type::Seq(item), V::Sequence(values)) => {
                !values.is_empty() && values.iter().all(|value| matches_absent_row(item, value))
            }
            (Type::Record(row), V::Record(values)) => matches_absent_columns(row, values),
            _ => false,
        }
}

pub(super) fn matches_operand_return(kind: TableValueKind, ty: &Type, value: &V) -> bool {
    let (ty, value) = match (ty, value) {
        (Type::Result(success, _), V::Outcome(Ok(payload))) => (success.as_ref(), payload.as_ref()),
        (Type::Result(_, _), V::Outcome(Err(_))) => return true,
        _ => (ty, value),
    };
    match kind {
        TableValueKind::Empty => matches_producer(ty, value),
        TableValueKind::AbsentOptionals => matches_absent_producer(ty, value),
    }
}

pub(super) fn result_instance(program: &HirProgram, origin: ExprId, result: &Type) -> bool {
    let Some(producer) = program.arena.get(origin.0) else {
        return false;
    };
    let (template, actual) = match (&producer.ty, result) {
        (Type::Result(template, _), Type::Result(actual, _)) => {
            (template.as_ref(), actual.as_ref())
        }
        (template, actual) => (template, actual),
    };
    let same_carrier = match (template, actual) {
        (Type::Seq(_), Type::Seq(_)) => true,
        (Type::Record(template), Type::Record(actual)) => {
            column_types(template) && column_types(actual)
        }
        _ => false,
    };
    same_carrier && signature_instance_in(Some(program), &producer.ty, result)
}

pub(super) fn matches_operands(inputs: &[&Type], values: &[V]) -> bool {
    let ([Type::Record(columns), source_type], [V::Record(live_columns), V::Table(source)]) =
        (inputs, values)
    else {
        return false;
    };
    // Keep ordinary unequal-height handling in the operation itself.
    matches_columns(columns, live_columns)
        && named_table_row(source_type).is_some_and(|row| matches_layout(row, source.schema()))
}

pub(super) fn matches_result(result: &Type, value: &V) -> bool {
    matches!(value, V::Table(table) if table.len() == 0
        && named_table_row(result).is_some_and(|row| matches_layout(row, table.schema())))
}

pub(super) fn matches_materialized(kind: TableValueKind, result: &Type, value: &V) -> bool {
    let (Type::Table(row), V::Table(table)) = (result, value) else {
        return false;
    };
    // A materializer has no live input table that can reorder its layout.
    (table.len() == 0) == (kind == TableValueKind::Empty)
        && match (row.as_ref(), table.schema().as_ref()) {
            (Type::Record(row), TableSchema::Named(fields)) => {
                row.tail.is_none() && &row.fields == fields
            }
            (Type::Tuple(items), TableSchema::Positional(fields)) => items == fields,
            _ => false,
        }
}

pub(super) fn matches_observed(
    program: &HirProgram,
    kind: TableValueKind,
    input: &Type,
    value: &V,
) -> bool {
    let (Type::Table(row), V::Table(table)) = (input, value) else {
        return false;
    };
    match kind {
        TableValueKind::Empty => table.matches_empty_schema(program, row),
        // An admitted filter may remove every row while retaining the layout.
        TableValueKind::AbsentOptionals => table.matches_schema_instance(program, row),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hir_eval::Table, types::Prim};
    use std::rc::Rc;

    fn fields(entries: &[(&str, Type)]) -> Vec<(String, Type)> {
        entries
            .iter()
            .map(|(name, ty)| ((*name).into(), ty.clone()))
            .collect()
    }

    fn record(entries: &[(&str, Type)]) -> Type {
        Type::Record(Row {
            fields: fields(entries),
            tail: None,
        })
    }

    fn table(entries: &[(&str, Type)], rows: Vec<V>) -> V {
        Table::from_rows(rows.into(), Rc::new(TableSchema::Named(fields(entries))))
    }

    #[test]
    fn computed_empty_results_require_their_exact_carrier() {
        let sequence = Type::Seq(Box::new(Type::Var(1)));
        let empty = V::Sequence(Vec::new().into());
        let nonempty = V::Sequence(vec![V::Bool(true)].into());
        assert!(matches_producer(&sequence, &empty));
        assert!(!matches_producer(&sequence, &nonempty));

        let packed = record(&[("x", sequence.clone()), ("y", sequence)]);
        let columns = |other: &str| {
            V::named_record(vec![(other.into(), empty.clone()), ("x".into(), empty.clone())].into())
        };
        assert!(matches_producer(&packed, &columns("y")));
        assert!(!matches_producer(&packed, &columns("wrong")));
        assert!(!matches_producer(&packed, &empty));
    }

    #[test]
    fn computed_absent_results_follow_only_the_checked_symbolic_slots() {
        let unknown = Type::Optional(Box::new(Type::Var(1)));
        let known = Type::Optional(Box::new(Type::Prim(Prim::B)));
        let present = V::Optional(Some(Rc::new(V::Bool(true))));
        let absent = V::Optional(None);
        let rows = Type::Seq(Box::new(record(&[
            ("a", unknown.clone()),
            ("mark", known.clone()),
        ])));
        let named_rows = |cell: V| {
            V::Sequence(
                vec![V::named_record(
                    vec![("mark".into(), present.clone()), ("a".into(), cell)].into(),
                )]
                .into(),
            )
        };
        assert!(matches_absent_producer(&rows, &named_rows(absent.clone())));
        assert!(!matches_absent_producer(
            &rows,
            &named_rows(present.clone())
        ));

        let columns = record(&[
            ("a", Type::Seq(Box::new(unknown))),
            ("mark", Type::Seq(Box::new(known))),
        ]);
        let packed = |cell: V| {
            V::named_record(
                vec![
                    ("a".into(), V::Sequence(vec![cell.clone(), cell].into())),
                    ("mark".into(), V::Sequence(vec![present.clone()].into())),
                ]
                .into(),
            )
        };
        assert!(matches_absent_producer(&columns, &packed(absent)));
        assert!(!matches_absent_producer(&columns, &packed(present.clone())));
    }

    #[test]
    fn checks_literal_columns_and_keeps_ordinary_height_diagnostics() {
        let columns = record(&[("x", Type::Seq(Box::new(Type::Var(1))))]);
        let source = Type::Table(Box::new(record(&[
            ("key", Type::Prim(Prim::B)),
            ("flag", Type::Prim(Prim::B)),
        ])));
        let inputs = [&columns, &source];
        let row = V::named_record(
            vec![
                ("flag".into(), V::Bool(false)),
                ("key".into(), V::Bool(true)),
            ]
            .into(),
        );
        let source = table(
            &[("flag", Type::Prim(Prim::B)), ("key", Type::Prim(Prim::B))],
            vec![row],
        );
        let actual = |label: &str, cells: Vec<V>| {
            V::named_record(vec![(label.into(), V::Sequence(cells.into()))].into())
        };
        assert!(matches_operands(
            &inputs,
            &[actual("x", vec![]), source.clone()]
        ));
        assert!(!matches_operands(
            &inputs,
            &[actual("x", vec![V::Bool(true)]), source.clone()]
        ));
        assert!(!matches_operands(
            &inputs,
            &[actual("unexpected", vec![]), source]
        ));
    }

    #[test]
    fn symbolic_column_retains_the_producers_type_id_and_no_rows() {
        let result = Type::Table(Box::new(record(&[
            ("key", Type::Prim(Prim::B)),
            ("x", Type::Var(1)),
        ])));
        let fields = [("x", Type::Var(1)), ("key", Type::Prim(Prim::B))];
        assert!(matches_result(&result, &table(&fields, vec![])));
        assert!(!matches_result(
            &result,
            &table(&[("x", Type::Var(2)), ("key", Type::Prim(Prim::B))], vec![])
        ));
        let forged = V::named_record(vec![("x".into(), V::Bool(true))].into());
        assert!(!matches_result(&result, &table(&fields, vec![forged])));
    }

    #[test]
    fn empty_materializers_preserve_ordered_named_and_positional_metadata() {
        let named = [("key", Type::Prim(Prim::Z)), ("vacant", Type::Var(1))];
        let result = Type::Table(Box::new(record(&named)));
        assert!(matches_materialized(
            TableValueKind::Empty,
            &result,
            &table(&named, vec![])
        ));
        assert!(!matches_materialized(
            TableValueKind::Empty,
            &result,
            &table(&[named[1].clone(), named[0].clone()], vec![])
        ));

        let types = vec![Type::Prim(Prim::Z), Type::Var(1), Type::Var(1)];
        let result = Type::Table(Box::new(Type::Tuple(types.clone())));
        let positional = |fields, rows: Vec<V>| {
            Table::from_rows(rows.into(), Rc::new(TableSchema::Positional(fields)))
        };
        assert!(matches_materialized(
            TableValueKind::Empty,
            &result,
            &positional(types.clone(), vec![])
        ));
        assert!(!matches_materialized(
            TableValueKind::Empty,
            &result,
            &positional(
                vec![Type::Prim(Prim::Z), Type::Var(1), Type::Var(2)],
                vec![]
            )
        ));
        assert!(!matches_materialized(
            TableValueKind::Empty,
            &result,
            &positional(types, vec![V::Unit])
        ));
    }

    #[test]
    fn observer_layouts_require_the_same_repeated_types() {
        let syntax = crate::parser::parse("value := 0n").unwrap();
        let program = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let checked = Type::Table(Box::new(record(&[
            ("x", Type::Var(1)),
            ("y", Type::Var(1)),
        ])));
        let renamed = [("y", Type::Var(2)), ("x", Type::Var(2))];
        assert!(matches_observed(
            program.hir(),
            TableValueKind::Empty,
            &checked,
            &table(&renamed, vec![])
        ));
        assert!(!matches_observed(
            program.hir(),
            TableValueKind::Empty,
            &checked,
            &table(&[("x", Type::Var(2)), ("y", Type::Var(3))], vec![])
        ));
        assert!(!matches_observed(
            program.hir(),
            TableValueKind::Empty,
            &checked,
            &table(&renamed, vec![V::Unit])
        ));
    }
}
