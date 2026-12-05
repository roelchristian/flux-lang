//! Stable, bounded joins over checked row and key witnesses.
use super::{
    error, invariant, resources, CoreOp, Eval, HashMap, Key, Rc, Span, Table, TableSchema, Type, R,
    V,
};

#[path = "joins/asof.rs"]
mod asof;
#[path = "joins/pairs.rs"]
mod pairs;
pub(in crate::hir_eval) use asof::AsofCursor;
pub(in crate::hir_eval) use pairs::cursor::{JoinCursor, JoinStep};

pub(super) fn handles(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        InnerJoin | LeftJoin | SemiJoin | AntiJoin | RightJoin | FullJoin | CrossJoin | AsofJoin
    )
}

struct KeySelector {
    callback: V,
    table: Rc<Table>,
    input: Type,
    output: Type,
    column: Option<usize>,
    projection_only: bool,
}

enum KeyRead {
    Value(V),
    Call(KeyRequest),
}

pub(in crate::hir_eval) struct KeyRequest {
    pub(in crate::hir_eval) callback: V,
    pub(in crate::hir_eval) argument: V,
    pub(in crate::hir_eval) input: Type,
    pub(in crate::hir_eval) output: Type,
    pub(in crate::hir_eval) span: Span,
    pub(in crate::hir_eval) projection_only: bool,
}

impl KeyRequest {
    fn evaluate(self, eval: &mut Eval<'_>) -> R<V> {
        if self.projection_only {
            eval.apply_join_projection(
                self.callback,
                self.argument,
                self.input,
                self.output,
                self.span,
            )
        } else {
            eval.apply_unary(
                self.callback,
                self.argument,
                self.input,
                self.output,
                self.span,
            )
        }
    }
}

impl KeySelector {
    fn new(
        callback: V,
        table: Rc<Table>,
        input: Type,
        output: Type,
        projection_only: bool,
    ) -> Self {
        let column = (resources::optimized() && table.columnar())
            .then(|| table.projection_slot(&callback))
            .flatten();
        Self {
            callback,
            table,
            input,
            output,
            column,
            projection_only,
        }
    }

    fn read(&self, index: usize, eval: &mut Eval<'_>, span: Span) -> R<KeyRead> {
        if let Some(slot) = self.column {
            // A checked bare selector is total on a valid typed table, and
            // its ordinary application charges one tick at the call span.
            eval.tick(span)?;
            let value = self
                .table
                .cell(index, slot)
                .ok_or_else(|| invariant(span, "checked join column index out of bounds"))?;
            return Ok(KeyRead::Value(value));
        }
        let argument = self
            .table
            .get_tracked(index, span)?
            .ok_or_else(|| invariant(span, "checked join row index out of bounds"))?;
        Ok(KeyRead::Call(KeyRequest {
            callback: self.callback.clone(),
            argument,
            input: self.input.clone(),
            output: self.output.clone(),
            span,
            projection_only: self.projection_only,
        }))
    }
}

fn retained_key_bytes(
    header: usize,
    left: &KeySelector,
    right: &KeySelector,
) -> super::NumericResult<usize> {
    [&left.input, &left.output, &right.input, &right.output]
        .into_iter()
        .try_fold(header, |bytes, ty| {
            bytes
                .checked_add(super::engine::type_heap_bytes(ty)?)
                .ok_or(resources::TRACKED_MEMORY_LIMIT)
        })
}

pub(in crate::hir_eval) fn output_schema(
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
            args,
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
                let value = request.evaluate(eval)?;
                cursor.accept(eval, value)?;
            }
        }
    }
}
