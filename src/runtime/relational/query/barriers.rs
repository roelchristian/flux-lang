//! Whole-table callbacks are barriers, not row expressions. These stages
//! delegate to the checked callable exactly once and never reorder it.
use super::Mapper;
use crate::hir_eval::resources::SharedValues;
use crate::{
    hir::{Span, TableSchema},
    hir_eval::{error, invariant, resources, Eval, Table, R, V},
    types::Type,
};
use std::{mem::size_of, rc::Rc};

pub(super) fn reshape(
    mapper: &Mapper,
    input: V,
    input_type: Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    eval.tick(span)?;
    let output = apply(mapper, input, input_type, eval, span)?;
    if !matches!(output, V::Table(_)) {
        return Err(invariant(span, "query reshape callback returned no table"));
    }
    // Preserve the returned table's actual ordered layout just as the
    // equivalent eager transform does; structural rows can unify in
    // different orders without granting licence to permute their fields.
    Ok(output)
}

pub(super) fn window(
    mapper: &Mapper,
    input: V,
    input_type: Type,
    schema: &Rc<TableSchema>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    eval.tick(span)?;
    let V::Table(table) = &input else {
        return Err(invariant(span, "query window input is not a checked table"));
    };
    let table = table.clone();
    let V::Sequence(values) = apply(mapper, input, input_type, eval, span)? else {
        return Err(invariant(
            span,
            "query window callback returned no sequence",
        ));
    };
    if values.len() != table.len() {
        return Err(error(
            span,
            "query window length differs from input row count",
        ));
    }
    if values.len() > resources::limits().max_elements {
        return Err(error(span, "query window result exceeds the row limit"));
    }
    let bytes = size_of::<[V; 3]>()
        .checked_add(2 * size_of::<usize>())
        .and_then(|pair| pair.checked_add(row_materialization(&table)?))
        .and_then(|row| row.checked_mul(values.len()))
        .ok_or_else(|| error(span, "query window result exceeds addressable size"))?;
    eval.charge_work(values.len(), span)?;
    let memory = resources::reserve(bytes).map_err(|why| error(span, why))?;
    let mut rows = Vec::new();
    rows.try_reserve_exact(values.len())
        .map_err(|_| error(span, "cannot allocate query window result"))?;
    for (row, value) in table.iter().zip(values.iter()) {
        rows.push(V::Tuple(SharedValues::from([row, value.clone()])));
    }
    Ok(Table::from_rows_tracked(rows, schema.clone(), vec![memory]))
}

fn row_materialization(table: &Table) -> Option<usize> {
    if !table.columnar() {
        return Some(0);
    }
    let overhead = 2 * size_of::<usize>();
    // Materialized logical rows become the first fields of the output
    // pairs. Count their owned tuple/record payload, not shared cell data.
    match table.schema().as_ref() {
        TableSchema::Named(fields) => fields.iter().try_fold(overhead, |size, (name, _)| {
            size.checked_add(size_of::<(Box<str>, V)>())?
                .checked_add(name.len())
        }),
        TableSchema::Positional(fields) => fields
            .len()
            .checked_mul(size_of::<V>())?
            .checked_add(overhead),
    }
}

fn apply(mapper: &Mapper, input: V, input_type: Type, eval: &mut Eval<'_>, span: Span) -> R<V> {
    let Type::Fun(_, result) = &mapper.ty else {
        return Err(invariant(span, "checked query callback witness missing"));
    };
    eval.apply_unary(
        mapper.callback.clone(),
        input,
        input_type,
        result.as_ref().clone(),
        span,
    )
}
