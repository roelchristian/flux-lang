//! Stable, bounded typed equijoins over checked row and key witnesses.
use super::{
    error, invariant, key_with_budget, resources, CoreOp, Eval, HashMap, Key, Rc, Span, Table,
    TableSchema, Type, KEY_WORK_LIMIT, R, V,
};

#[path = "joins/asof.rs"]
mod asof;
#[path = "joins/pairs.rs"]
mod pairs;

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

    fn key(&self, eval: &mut Eval<'_>, index: usize, remaining: &mut usize, span: Span) -> R<Key> {
        let value = self.value(eval, index, span)?;
        key_with_budget(&value, remaining, 0).ok_or_else(|| {
            error(
                span,
                "join key exceeds supported hash complexity or resource limit",
            )
        })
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
    let [left_fn, right_fn, V::Table(left), V::Table(right)] = args.as_slice() else {
        return Err(invariant(
            span,
            "join requires two key functions and two tables",
        ));
    };
    let [Type::Fun(_, left_key), Type::Fun(_, right_key), Type::Table(left_ty), Type::Table(right_ty)] =
        types
    else {
        return Err(invariant(
            span,
            "join is missing checked argument witnesses",
        ));
    };
    if left_key != right_key {
        return Err(invariant(span, "join checked key witnesses differ"));
    }
    input_limit(left, right, span)?;
    let mut fixed_left = KeyPlan::new(left_fn, left, left_ty, left_key);
    let mut fixed_right = KeyPlan::new(right_fn, right, right_ty, right_key);
    if projection_only {
        if op != InnerJoin
            || left.projection_slot(left_fn).is_none()
            || right.projection_slot(right_fn).is_none()
        {
            return Err(invariant(span, "invalid verified eager join projections"));
        }
        fixed_left.projection_only = true;
        fixed_right.projection_only = true;
    }
    if matches!(op, SemiJoin | AntiJoin) {
        pairs::filter(op, &fixed_left, &fixed_right, eval, span)
    } else {
        pairs::equi(
            op,
            &fixed_left,
            &fixed_right,
            output_schema(eval, output, schema, span)?,
            eval,
            span,
        )
    }
}
