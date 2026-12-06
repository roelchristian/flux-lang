//! Recheck the physical values of an exact empty-column extension.
use super::{Type, V};
use crate::{
    hir::{executable::equivalent_type, TableSchema},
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

pub(super) fn matches_operands(inputs: &[&Type], values: &[V]) -> bool {
    let ([Type::Record(columns), source_type], [V::Record(live_columns), V::Table(source)]) =
        (inputs, values)
    else {
        return false;
    };
    // Keep ordinary unequal-height handling in the operation itself.
    live_columns.len() == columns.fields.len()
        && columns.fields.iter().all(|(label, _)| {
            matches!(live_columns.field(label), Some(V::Sequence(cells)) if cells.is_empty())
        })
        && named_table_row(source_type).is_some_and(|row| matches_layout(row, source.schema()))
}

pub(super) fn matches_result(result: &Type, value: &V) -> bool {
    matches!(value, V::Table(table) if table.len() == 0
        && named_table_row(result).is_some_and(|row| matches_layout(row, table.schema())))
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
}
