//! Stable, bounded typed equijoins over checked row and key witnesses.
use super::{
    error, invariant, resources, CoreOp, Eval, HashMap, Key, Rc, Span, Table, TableSchema, Type, R,
    V,
};

#[path = "joins/asof.rs"]
mod asof;
#[path = "joins/pairs.rs"]
mod pairs;
pub(in crate::hir_eval) use pairs::cursor::{JoinCursor, JoinStep, KeyRequest};

pub(super) fn handles(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        InnerJoin | LeftJoin | SemiJoin | AntiJoin | RightJoin | FullJoin | CrossJoin | AsofJoin
    )
}

struct KeyPlan<'a> {
    callback: &'a V,
    table: &'a Table,
    row_type: &'a Type,
    key_type: &'a Type,
    column: Option<usize>,
    projection_only: bool,
}

impl<'a> KeyPlan<'a> {
    fn new(callback: &'a V, table: &'a Table, row_type: &'a Type, key_type: &'a Type) -> Self {
        let column = (resources::optimized() && table.columnar())
            .then(|| table.projection_slot(callback))
            .flatten();
        Self {
            callback,
            table,
            row_type,
            key_type,
            column,
            projection_only: false,
        }
    }

    fn row(&self, index: usize, span: Span) -> R<V> {
        self.table
            .get_tracked(index, span)?
            .ok_or_else(|| invariant(span, "checked join row index out of bounds"))
    }

    fn value(&self, eval: &mut Eval<'_>, index: usize, span: Span) -> R<V> {
        if let Some(slot) = self.column {
            // A checked bare selector is total on a valid typed table, and
            // its ordinary application charges one tick at the call span.
            eval.tick(span)?;
            self.table
                .cell(index, slot)
                .ok_or_else(|| invariant(span, "checked join column index out of bounds"))
        } else {
            let row = self.row(index, span)?;
            if self.projection_only {
                eval.apply_join_projection(
                    self.callback.clone(),
                    row,
                    self.row_type.clone(),
                    self.key_type.clone(),
                    span,
                )
            } else {
                eval.apply_unary(
                    self.callback.clone(),
                    row,
                    self.row_type.clone(),
                    self.key_type.clone(),
                    span,
                )
            }
        }
    }
}

fn output_schema(
    eval: &Eval<'_>,
    output: &Type,
    schema: Option<&Rc<TableSchema>>,
    span: Span,
) -> R<Rc<TableSchema>> {
    eval.p
        .instance_schema(output)
        .or_else(|| schema.cloned())
        .ok_or_else(|| invariant(span, "paired join has no checked output schema"))
}

fn input_limit(left: &Table, right: &Table, span: Span) -> R<()> {
    let max = resources::limits().max_elements;
    if left.len() > max || right.len() > max {
        Err(error(span, "join input row limit exceeded"))
    } else {
        Ok(())
    }
}

pub(super) fn apply(
    op: CoreOp,
    args: Vec<V>,
    types: &[Type],
    output: &Type,
    schema: Option<&Rc<TableSchema>>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    apply_with_key_policy(op, args, types, output, schema, eval, span, false)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_with_key_policy(
    op: CoreOp,
    args: Vec<V>,
    types: &[Type],
    output: &Type,
    schema: Option<&Rc<TableSchema>>,
    eval: &mut Eval<'_>,
    span: Span,
    projection_only: bool,
) -> R<V> {
    use CoreOp::*;
    eval.tick(span)?;
    if op == CrossJoin {
        let [V::Table(left), V::Table(right)] = args.as_slice() else {
            return Err(invariant(span, "cross join requires two checked tables"));
        };
        input_limit(left, right, span)?;
        return pairs::cross(
            left,
            right,
            output_schema(eval, output, schema, span)?,
            eval,
            span,
        );
    }
    if op == AsofJoin {
        return asof::apply(
            &args,
            types,
            output_schema(eval, output, schema, span)?,
            eval,
            span,
        );
    }
    let mut cursor = JoinCursor::open_after_tick(
        op,
        args,
        types,
        (output, schema),
        eval,
        span,
        projection_only,
    )?;
    loop {
        match cursor.step(eval)? {
            JoinStep::Done(value) => return Ok(value),
            JoinStep::Call(request) => {
                let value = if request.projection_only {
                    eval.apply_join_projection(
                        request.callback,
                        request.argument,
                        request.input,
                        request.output,
                        request.span,
                    )?
                } else {
                    eval.apply_unary(
                        request.callback,
                        request.argument,
                        request.input,
                        request.output,
                        request.span,
                    )?
                };
                cursor.accept(eval, value)?;
            }
        }
    }
}
