//! Whole-table callbacks are barriers, not row expressions. These stages
//! delegate to the checked callable exactly once and never reorder it.
use super::Mapper;
use crate::hir_eval::resources::SharedValues;
use crate::{
    hir::{Span, TableSchema},
    hir_eval::{error, invariant, resources, Eval, Table, R, V},
    types::Type,
};
use std::rc::Rc;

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
    eval.charge_work(values.len(), span)?;
    let rows = SharedValues::try_collect(
        values.len(),
        span,
        table
            .iter_tracked(span)
            .zip(values.iter())
            .map(|(row, value)| {
                SharedValues::try_collect(2, span, [row, Ok(value.clone())]).map(V::Tuple)
            }),
    )?;
    Table::try_from_rows(rows, schema.clone(), span)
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
