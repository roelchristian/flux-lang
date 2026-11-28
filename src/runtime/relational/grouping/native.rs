//! Native grouped reducers over checked callbacks and schema witnesses.
use super::{admit_height, key_slot, Ordered, Tracked};
use crate::hir_eval::resources::SharedValues;
use crate::hir_eval::{
    as_bool, error, exact_i128, invariant, math::statistical, numeric_identity, order, resources,
    scalar_binary, wide, CoreOp, Domain, Eval, Rc, Span, Table, TableSchema, Type, R, V,
};

struct Access<'a> {
    value: &'a V,
    input: &'a Type,
    output: &'a Type,
    slot: Option<usize>,
}

impl<'a> Access<'a> {
    fn new(value: &'a V, ty: &'a Type, table: &Table, span: Span) -> R<Self> {
        let Type::Fun(input, output) = ty else {
            return Err(invariant(
                span,
                "grouped callback needs a checked unary type",
            ));
        };
        let slot = if resources::optimized() && table.columnar() {
            key_slot(value, table)
        } else {
            None
        };
        Ok(Self {
            value,
            input,
            output,
            slot,
        })
    }

    fn select(&self, table: &Table, row: usize, span: Span) -> R<V> {
        table
            .cell(
                row,
                self.slot
                    .ok_or_else(|| invariant(span, "missing grouped column witness"))?,
            )
            .ok_or_else(|| invariant(span, "checked grouped column cell is absent"))
    }

    fn evaluate(&self, table: &Table, row: usize, eval: &mut Eval<'_>, span: Span) -> R<V> {
        if self.slot.is_some() {
            // Match the strict ordinary projection application tick.
            eval.tick(span)?;
            return self.select(table, row, span);
        }
        let value = table
            .get(row)
            .ok_or_else(|| invariant(span, "checked grouped table row is absent"))?;
        self.apply(value, eval, span)
    }

    fn apply(&self, row: V, eval: &mut Eval<'_>, span: Span) -> R<V> {
        eval.apply_unary(
            self.value.clone(),
            row,
            self.input.clone(),
            self.output.clone(),
            span,
        )
    }
}

struct Call<'a> {
    table: &'a Table,
    key: Access<'a>,
    values: [Option<Access<'a>>; 2],
    probability: Option<(&'a V, &'a Type)>,
}

impl<'a> Call<'a> {
    fn new(op: CoreOp, args: &'a [V], types: &'a [Type], span: Span) -> R<Self> {
        use CoreOp::*;
        let Some(V::Table(table)) = args.last() else {
            return Err(invariant(span, "grouped reducer requires a checked table"));
        };
        if types.len() != args.len()
            || !matches!(types.last(), Some(Type::Table(_)))
            || args.len()
                != match op {
                    GroupCount => 2,
                    GroupQuantile | GroupCov | GroupCor => 4,
                    _ => 3,
                }
        {
            return Err(invariant(span, "invalid checked grouped reducer arity"));
        }
        let access = |i| Access::new(&args[i], &types[i], table, span);
        let has_p = op == GroupQuantile;
        let key = access(usize::from(has_p))?;
        let first = if op == GroupCount {
            None
        } else {
            Some(access(1 + usize::from(has_p))?)
        };
        let second = if matches!(op, GroupCov | GroupCor) {
            Some(access(2)?)
        } else {
            None
        };
        Ok(Self {
            table,
            key,
            values: [first, second],
            probability: has_p.then(|| (&args[0], &types[0])),
        })
    }
}

#[derive(Default)]
struct Bounds {
    start: usize,
    count: usize,
    next: usize,
}

struct Groups {
    keys: Tracked<(V, Bounds)>,
    rows: Option<Tracked<usize>>,
}

impl Groups {
    fn build(call: &Call<'_>, need_rows: bool, eval: &mut Eval<'_>, span: Span) -> R<Self> {
        let n = call.table.len();
        admit_height(n, span)?;
        let mut ordered = Ordered::new();
        let mut membership = if need_rows {
            Some(Tracked::exact(n, span)?)
        } else {
            None
        };
        for row in 0..n {
            let key = call.key.evaluate(call.table, row, eval, span)?;
            let group = ordered.bucket(key, Bounds::default, span)?;
            ordered.entries.items[group].1.count += 1;
            if let Some(membership) = &mut membership {
                membership.items.push(group);
            }
        }
        let mut keys = ordered.into_entries();
        let rows = if let Some(membership) = membership {
            eval.charge_work(n, span)?;
            let mut start = 0;
            for (_, bounds) in &mut keys.items {
                bounds.start = start;
                bounds.next = start;
                start += bounds.count;
            }
            debug_assert_eq!(start, n);
            let mut rows = Tracked::exact(n, span)?;
            rows.items.resize(n, 0);
            // This is a stable counting-sort of membership slots. Different
            // groups are in first-occurrence order, and a group's logical
            // source row order is retained even for a reversed/gather view.
            for (row, i) in membership.items.into_iter().enumerate() {
                let bounds = &mut keys.items[i].1;
                rows.items[bounds.next] = row;
                bounds.next += 1;
            }
            Some(rows)
        } else {
            None
        };
        Ok(Self { keys, rows })
    }
}

fn stat_operation(op: CoreOp) -> Option<CoreOp> {
    use CoreOp::*;
    Some(match op {
        GroupMean => StatMean,
        GroupMedian => StatMedian,
        GroupQuantile => StatQuantile,
        GroupVariance => StatVar,
        GroupSd => StatSd,
        GroupCov => StatCov,
        GroupCor => StatCor,
        _ => return None,
    })
}

fn count(n: usize, span: Span) -> R<V> {
    wide::guard_value(exact_i128(n as i128, Domain::Natural)).map_err(|why| error(span, why))
}

fn stream(op: CoreOp, items: impl IntoIterator<Item = R<V>>, ty: &Type, span: Span) -> R<V> {
    use CoreOp::*;
    let why = |msg| error(span, msg);
    let mut items = items.into_iter();
    Ok(match op {
        GroupSum | GroupProduct => {
            let product = op == GroupProduct;
            let mut acc = numeric_identity(ty, product).map_err(why)?;
            let op = if product { Mul } else { Add };
            for item in items {
                acc = scalar_binary(op, acc, item?, ty).map_err(why)?;
            }
            acc
        }
        GroupAll | GroupAny => {
            let all = op == GroupAll;
            let mut acc = all;
            for item in items {
                let item = as_bool(&item?).map_err(why)?;
                acc = if all { acc & item } else { acc | item };
            }
            V::Bool(acc)
        }
        GroupMin | GroupMax => {
            let mut best = items
                .next()
                .ok_or_else(|| invariant(span, "grouped extrema require a populated group"))??;
            for item in items {
                let item = item?;
                let compare = order(&item, &best).map_err(why)?;
                if (op == GroupMin && compare.is_lt()) || (op == GroupMax && compare.is_gt()) {
                    best = item;
                }
            }
            best
        }
        GroupFirst | GroupLast => {
            let mut value = items
                .next()
                .ok_or_else(|| invariant(span, "grouped endpoint requires a populated group"))??;
            for item in items {
                let item = item?;
                if op == GroupLast {
                    value = item;
                }
            }
            value
        }
        GroupDistinctCount => {
            let mut distinct = Ordered::new();
            for item in items {
                distinct.bucket(item?, || (), span)?;
            }
            count(distinct.entries.items.len(), span)?
        }
        _ => return Err(invariant(span, "missing native grouped reduction")),
    })
}

struct Samples {
    first: Tracked<V>,
    second: Option<Tracked<V>>,
}

impl Samples {
    fn collect(call: &Call<'_>, rows: &[usize], eval: &mut Eval<'_>, span: Span) -> R<Self> {
        let [Some(first), second] = &call.values else {
            return Err(invariant(span, "missing checked grouped callback"));
        };
        let mut result = Self {
            first: Tracked::exact(rows.len(), span)?,
            second: second
                .as_ref()
                .map(|_| Tracked::exact(rows.len(), span))
                .transpose()?,
        };
        for &row in rows {
            // Both callbacks, if present, consume the same logical row.
            // Materialize once if an arbitrary callback needs it; a
            // checked projection never forces a row record.
            let mut materialized = None;
            for (access, output) in std::iter::once((first, &mut result.first))
                .chain(second.as_ref().zip(result.second.as_mut()))
            {
                let value = if access.slot.is_some() {
                    access.evaluate(call.table, row, eval, span)?
                } else {
                    if materialized.is_none() {
                        materialized = Some(call.table.get(row).ok_or_else(|| {
                            invariant(span, "checked grouped table row is absent")
                        })?);
                    }
                    access.apply(
                        materialized.as_ref().expect("row cached").clone(),
                        eval,
                        span,
                    )?
                };
                output.items.push(value);
            }
        }
        Ok(result)
    }

    fn statistics(
        self,
        stat: CoreOp,
        call: &Call<'_>,
        output_type: &Type,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<V> {
        let Self { first, second } = self;
        let Tracked {
            items,
            memory: _first_lease,
            ..
        } = first;
        let mut args = Vec::new();
        let mut types = Vec::new();
        if let Some((p, ty)) = call.probability {
            args.push(p.clone());
            types.push(ty.clone());
        }
        args.push(V::Sequence(items.into()));
        let first = call.values[0].as_ref().expect("validated");
        types.push(Type::Seq(Box::new(first.output.clone())));
        let _second_lease = if let Some(Tracked { items, memory, .. }) = second {
            args.push(V::Sequence(items.into()));
            let second = call.values[1].as_ref().expect("validated second sample");
            types.push(Type::Seq(Box::new(second.output.clone())));
            Some(memory)
        } else {
            None
        };
        statistical::apply(stat, &args, &types, output_type, eval, span)
    }
}

fn reduce(
    op: CoreOp,
    call: &Call<'_>,
    rows: &[usize],
    output_type: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    if let Some(stat) = stat_operation(op) {
        return Samples::collect(call, rows, eval, span)?.statistics(
            stat,
            call,
            output_type,
            eval,
            span,
        );
    }
    let accessor = call.values[0].as_ref().expect("checked unary reducer");
    if accessor.slot.is_some() {
        // Column selection on a checked table is total. Preserve the
        // ordinary callback work before starting any checked arithmetic.
        eval.charge_work(rows.len(), span)?;
        eval.charge_work(rows.len(), span)?;
        return stream(
            op,
            rows.iter()
                .map(|row| accessor.select(call.table, *row, span)),
            output_type,
            span,
        );
    }
    // A later user callback, including its admission failure, precedes
    // earlier-sample arithmetic or ordering errors in this group's fold.
    let sample = Samples::collect(call, rows, eval, span)?;
    eval.charge_work(rows.len(), span)?;
    stream(
        op,
        sample.first.items.into_iter().map(Ok),
        output_type,
        span,
    )
}

fn finish(results: Tracked<(V, V)>, schema: Rc<TableSchema>, span: Span) -> R<V> {
    let n = results.items.len();
    if let Some(result) = Table::from_checked_cells(schema.clone(), n, |row, slot| {
        let (key, value) = &results.items[row];
        Ok::<_, std::convert::Infallible>(if slot == 0 {
            key.clone()
        } else {
            value.clone()
        })
    }) {
        return Ok(result.expect("precomputed cells are total"));
    }
    let mut rows = Tracked::exact(n, span)?;
    let slots = n
        .checked_mul(2)
        .ok_or_else(|| error(span, "grouping allocation size overflow"))?;
    rows.memory
        .push(resources::reserve_for::<(Box<str>, V)>(slots).map_err(|why| error(span, why))?);
    for (key, value) in results.items {
        rows.items.push(V::Record(SharedValues::from([
            ("key".into(), key),
            ("value".into(), value),
        ])));
    }
    Ok(Table::from_rows_tracked(rows.items, schema, rows.memory))
}

pub(in crate::hir_eval) fn apply_native(
    op: CoreOp,
    args: &[V],
    inputs: &[Type],
    output: &Type,
    schema: Option<&Rc<TableSchema>>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let schema = schema
        .cloned()
        .or_else(|| eval.p.instance_schema(output))
        .ok_or_else(|| invariant(span, "missing checked grouped reducer schema"))?;
    let TableSchema::Named(fields) = schema.as_ref() else {
        return Err(invariant(span, "native grouped reducers return named rows"));
    };
    let [(key_name, _), (value_name, value_type)] = fields.as_slice() else {
        return Err(invariant(
            span,
            "native grouped reducer needs two named columns",
        ));
    };
    if key_name != "key" || value_name != "value" {
        return Err(invariant(span, "invalid checked grouped reducer labels"));
    }
    let call = Call::new(op, args, inputs, span)?;
    let by_count = op == CoreOp::GroupCount;
    let Groups { keys, rows } = Groups::build(&call, !by_count, eval, span)?;
    if keys.items.is_empty() && op == CoreOp::GroupQuantile {
        // Preserve the quantile probability contract on an empty table
        // without fabricating a key or a representative group.
        Samples {
            first: Tracked::new(),
            second: None,
        }
        .statistics(CoreOp::StatQuantile, &call, value_type, eval, span)?;
    }
    eval.charge_work(keys.items.len(), span)?;
    let mut results = Tracked::exact(keys.items.len(), span)?;
    for (key, bounds) in keys.items {
        let value = if let Some(rows) = &rows {
            reduce(
                op,
                &call,
                &rows.items[bounds.start..bounds.next],
                value_type,
                eval,
                span,
            )?
        } else {
            count(bounds.count, span)?
        };
        results.items.push((key, value));
    }
    drop(keys.memory);
    drop(rows);
    finish(results, schema, span)
}
