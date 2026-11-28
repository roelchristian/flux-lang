//! Bounded table metadata over checked logical columns.
use crate::hir_eval::{
    error, exact_i128, invariant, math, repr, resources, Domain, Eval, Rc, Span, TableSchema, R, V,
};
use crate::{
    hir::CoreOp,
    types::{Prim, Type},
};

pub(in crate::hir_eval) fn apply(
    op: CoreOp,
    args: &[V],
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let [V::Table(table)] = args else {
        return Err(invariant(span, "table inspection expects a checked table"));
    };
    let nat = |n: usize| exact_i128(n as i128, Domain::Natural);
    let text = |s: &str| V::String(Rc::from(s));
    let names = match table.schema().as_ref() {
        TableSchema::Named(fields) => fields
            .iter()
            .map(|(name, ty)| (name.clone(), ty))
            .collect::<Vec<_>>(),
        TableSchema::Positional(fields) => fields
            .iter()
            .enumerate()
            .map(|(i, ty)| ((i + 1).to_string(), ty))
            .collect::<Vec<_>>(),
    };
    eval.charge_work(names.len(), span)?;
    let memory = resources::reserve_for::<V>(names.len()).map_err(|reason| error(span, reason))?;
    let mut rows = Vec::new();
    rows.try_reserve_exact(names.len())
        .map_err(|_| error(span, "table inspection allocation exceeds resource limits"))?;
    if op == CoreOp::TableSchemaInfo {
        for (name, ty) in names {
            rows.push(V::Tuple(vec![text(&name), text(&ty.to_string())].into()));
        }
        return Ok(V::Sequence(rows.into()));
    }
    let Some(schema) = eval.p.instance_schema(output) else {
        return Err(invariant(
            span,
            "table description is missing its checked schema",
        ));
    };
    for (slot, (name, ty)) in names.into_iter().enumerate() {
        eval.charge_work(table.len(), span)?;
        let (element, nullable) = match ty {
            Type::Optional(item) => (item.as_ref(), true),
            t => (t, false),
        };
        let numeric = matches!(
            element,
            Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R)
        );
        let mut values = Vec::new();
        let _work = if numeric {
            let lease = resources::reserve_for::<[V; 2]>(table.len())
                .map_err(|reason| error(span, reason))?;
            values
                .try_reserve_exact(table.len())
                .map_err(|_| error(span, "table description allocation exceeds resource limits"))?;
            Some(lease)
        } else {
            None
        };
        let mut missing = 0;
        for row in 0..table.len() {
            let value = table
                .cell(row, slot)
                .ok_or_else(|| invariant(span, "missing logical table cell"))?;
            match value {
                V::Optional(None) if nullable => missing += 1,
                V::Optional(Some(item)) if nullable && numeric => {
                    values.push(item.as_ref().clone())
                }
                value if numeric => values.push(value),
                _ => {}
            }
        }
        let mean = if numeric && !values.is_empty() {
            let elem = Type::Seq(Box::new(element.clone()));
            let result = if *element == Type::Prim(Prim::R) {
                Prim::R
            } else {
                Prim::Q
            };
            let value = math::statistical::apply(
                CoreOp::StatMean,
                &[V::Sequence(values.into())],
                &[elem],
                &Type::Optional(Box::new(Type::Prim(result))),
                eval,
                span,
            )?;
            match value {
                V::Optional(Some(value)) => V::Optional(Some(Rc::new(text(&repr(&value))))),
                _ => V::Optional(None),
            }
        } else {
            V::Optional(None)
        };
        rows.push(V::Record(
            [
                ("column".into(), text(&name)),
                ("type".into(), text(&ty.to_string())),
                ("rows".into(), nat(table.len())),
                ("missing".into(), nat(missing)),
                ("mean".into(), mean),
            ]
            .into(),
        ));
    }
    Ok(crate::hir_eval::Table::from_rows_tracked(
        rows,
        schema,
        vec![memory],
    ))
}
