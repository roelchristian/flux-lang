//! Native grouped reducers over checked callbacks and schema witnesses.
use super::{admit_height, MemoryReservation, Ordered, Tracked};
use crate::hir_eval::resources::SharedValues;
use crate::hir_eval::{
    as_bool, error, exact_i128, invariant, math::statistical, numeric_identity, order, resources,
    scalar_binary, wide, CoreOp, Domain, Eval, Rc, Span, Table, TableSchema, Type, R, V,
};

struct Access {
    value: V,
    signature: Type,
    slot: Option<usize>,
}

impl Access {
    fn new(value: &V, ty: &Type, table: &Table, span: Span) -> R<Self> {
        if !matches!(ty, Type::Fun(..)) {
            return Err(invariant(
                span,
                "grouped callback needs a checked unary type",
            ));
        }
        let slot = if resources::optimized() && table.columnar() {
            table.projection_slot(value)
        } else {
            None
        };
        Ok(Self {
            value: value.clone(),
            signature: ty.clone(),
            slot,
        })
    }

    fn output(&self) -> &Type {
        let Type::Fun(_, output) = &self.signature else {
            unreachable!("checked grouped callback")
        };
        output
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

    fn demand(&self, row: V) -> SummaryStep<'_> {
        SummaryStep::Call(&self.value, &self.signature, row)
    }
}

struct Call {
    table: Rc<Table>,
    key: Access,
    values: [Option<Access>; 2],
    probability: Option<(V, Type)>,
}

impl Call {
    fn new(op: CoreOp, args: &[V], types: &[Type], span: Span) -> R<Self> {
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
            table: table.clone(),
            key,
            values: [first, second],
            probability: has_p.then(|| (args[0].clone(), types[0].clone())),
        })
    }

    fn row(&self, row: usize, span: Span) -> R<V> {
        self.table
            .get_tracked(row, span)?
            .ok_or_else(|| invariant(span, "checked grouped table row is absent"))
    }
}

#[derive(Default)]
struct Bounds {
    start: usize,
    count: usize,
    next: usize,
}

struct Keys {
    ordered: Ordered<Bounds>,
    membership: Option<Tracked<usize>>,
    next: usize,
}

struct Groups {
    keys: Tracked<(V, Bounds)>,
    rows: Option<Tracked<usize>>,
}

impl Keys {
    fn new(n: usize, need_rows: bool, span: Span) -> R<Self> {
        admit_height(n, span)?;
        Ok(Self {
            ordered: Ordered::new(),
            membership: need_rows.then(|| Tracked::exact(n, span)).transpose()?,
            next: 0,
        })
    }

    fn accept(&mut self, key: V, span: Span) -> R<()> {
        let group = self.ordered.bucket(key, Bounds::default, span)?;
        self.ordered.entries.items[group].1.count += 1;
        if let Some(membership) = &mut self.membership {
            membership.items.push(group);
        }
        self.next += 1;
        Ok(())
    }

    fn finish(self, eval: &mut Eval<'_>, span: Span) -> R<Groups> {
        let mut keys = self.ordered.into_entries();
        let rows = if let Some(membership) = self.membership {
            let n = self.next;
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
        Ok(Groups { keys, rows })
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
    fn statistics(
        self,
        stat: CoreOp,
        call: &Call,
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
        if let Some((p, ty)) = &call.probability {
            args.push(p.clone());
            types.push(ty.clone());
        }
        args.push(V::Sequence(items.into()));
        let first = call.values[0].as_ref().expect("validated");
        types.push(Type::Seq(Box::new(first.output().clone())));
        let _second_lease = if let Some(Tracked { items, memory, .. }) = second {
            args.push(V::Sequence(items.into()));
            let second = call.values[1].as_ref().expect("validated second sample");
            types.push(Type::Seq(Box::new(second.output().clone())));
            Some(memory)
        } else {
            None
        };
        statistical::apply(stat, &args, &types, output_type, eval, span)
    }
}

struct SampleGroup {
    key: V,
    next: usize,
    end: usize,
    selector: usize,
    materialized: Option<V>,
    samples: Samples,
}

impl SampleGroup {
    fn new(key: V, bounds: Bounds, paired: bool, span: Span) -> R<Self> {
        Ok(Self {
            key,
            next: bounds.start,
            end: bounds.next,
            selector: 0,
            materialized: None,
            samples: Samples {
                first: Tracked::exact(bounds.count, span)?,
                second: paired
                    .then(|| Tracked::exact(bounds.count, span))
                    .transpose()?,
            },
        })
    }

    fn accept(&mut self, value: V) {
        if self.selector == 0 {
            self.samples.first.items.push(value);
            if self.samples.second.is_some() {
                self.selector = 1;
                return;
            }
        } else {
            self.samples
                .second
                .as_mut()
                .expect("paired sample")
                .items
                .push(value);
        }
        self.next += 1;
        self.selector = 0;
        self.materialized = None;
    }

    fn next_callback<'a>(
        &mut self,
        call: &'a Call,
        rows: &[usize],
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<Option<SummaryStep<'a>>> {
        while self.next < self.end {
            let row = rows[self.next];
            let access = call.values[self.selector]
                .as_ref()
                .expect("checked sample selector");
            if access.slot.is_some() {
                eval.tick(span)?;
                self.accept(access.select(&call.table, row, span)?);
            } else {
                // Pair selectors evaluate left to right on the same row.
                let value = if let Some(value) = &self.materialized {
                    value.clone()
                } else {
                    let value = call.row(row, span)?;
                    self.materialized = Some(value.clone());
                    value
                };
                return Ok(Some(access.demand(value)));
            }
        }
        Ok(None)
    }

    fn finish(
        self,
        op: CoreOp,
        call: &Call,
        output: &Type,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<(V, V)> {
        let value = if let Some(stat) = stat_operation(op) {
            self.samples.statistics(stat, call, output, eval, span)?
        } else {
            // Read all callbacks before any checked arithmetic or ordering.
            eval.charge_work(self.samples.first.items.len(), span)?;
            stream(
                op,
                self.samples.first.items.into_iter().map(Ok),
                output,
                span,
            )?
        };
        Ok((self.key, value))
    }
}

struct Summaries {
    keys: std::vec::IntoIter<(V, Bounds)>,
    key_memory: Vec<MemoryReservation>,
    rows: Option<Tracked<usize>>,
    results: Tracked<(V, V)>,
    sample: Option<SampleGroup>,
}

impl Summaries {
    fn next_callback<'a>(
        &mut self,
        op: CoreOp,
        call: &'a Call,
        output: &Type,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<Option<SummaryStep<'a>>> {
        loop {
            let rows = self.rows.as_ref().map(|rows| rows.items.as_slice());
            if let Some(sample) = &mut self.sample {
                if let Some(step) =
                    sample.next_callback(call, rows.expect("sample group rows"), eval, span)?
                {
                    return Ok(Some(step));
                }
                self.results.items.push(
                    self.sample
                        .take()
                        .expect("collected sample")
                        .finish(op, call, output, eval, span)?,
                );
            }
            let Some((key, bounds)) = self.keys.next() else {
                return Ok(None);
            };
            let Some(rows) = rows else {
                self.results.items.push((key, count(bounds.count, span)?));
                continue;
            };
            let first = call.values[0].as_ref().expect("checked grouped selector");
            if stat_operation(op).is_none() && first.slot.is_some() {
                // Total column reads can stream after charging the callback and fold work.
                eval.charge_work(bounds.count, span)?;
                eval.charge_work(bounds.count, span)?;
                let values = rows[bounds.start..bounds.next]
                    .iter()
                    .map(|row| first.select(&call.table, *row, span));
                self.results
                    .items
                    .push((key, stream(op, values, output, span)?));
            } else {
                self.sample = Some(SampleGroup::new(
                    key,
                    bounds,
                    call.values[1].is_some(),
                    span,
                )?);
            }
        }
    }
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
    let rows = SharedValues::try_collect(
        n,
        span,
        results.items.into_iter().map(|(key, value)| {
            crate::hir_eval::value::Record::pack_at(
                2,
                ["key", "value"].into_iter(),
                span,
                [Ok(key), Ok(value)],
            )
            .map(V::Record)
        }),
    )?;
    Table::try_from_rows(rows, schema, span)
}

pub(in crate::hir_eval) enum SummaryStep<'a> {
    Done(V),
    Call(&'a V, &'a Type, V),
}

// The cursor is inline for eager execution and reserved as one block when parked.
#[allow(clippy::large_enum_variant)]
enum Pass {
    Keys(Keys),
    Summaries(Summaries),
    Finished,
}

pub(in crate::hir_eval) struct SummaryCursor {
    op: CoreOp,
    call: Call,
    schema: Rc<TableSchema>,
    pass: Pass,
    span: Span,
}

impl SummaryCursor {
    pub(in crate::hir_eval) fn new(
        op: CoreOp,
        args: &[V],
        inputs: &[Type],
        schema: Rc<TableSchema>,
        span: Span,
    ) -> R<Self> {
        if !matches!(schema.as_ref(), TableSchema::Named(fields)
            if matches!(fields.as_slice(), [(key, _), (value, _)] if key == "key" && value == "value"))
        {
            return Err(invariant(span, "invalid checked grouped reducer schema"));
        }
        let call = Call::new(op, args, inputs, span)?;
        let keys = Keys::new(call.table.len(), op != CoreOp::GroupCount, span)?;
        Ok(Self {
            op,
            call,
            schema,
            pass: Pass::Keys(keys),
            span,
        })
    }

    pub(in crate::hir_eval) fn owned_types(&self) -> impl Iterator<Item = &Type> {
        std::iter::once(&self.call.key.signature)
            .chain(
                self.call
                    .values
                    .iter()
                    .flatten()
                    .map(|value| &value.signature),
            )
            .chain(self.call.probability.iter().map(|(_, ty)| ty))
    }

    pub(in crate::hir_eval) fn accept(&mut self, value: V) -> R<()> {
        match &mut self.pass {
            Pass::Keys(keys) => keys.accept(value, self.span),
            Pass::Summaries(summaries) => {
                let sample = summaries.sample.as_mut().ok_or_else(|| {
                    invariant(self.span, "grouped reduction is not waiting for a sample")
                })?;
                sample.accept(value);
                Ok(())
            }
            Pass::Finished => Err(invariant(self.span, "grouped reduction has finished")),
        }
    }

    pub(in crate::hir_eval) fn step(&mut self, eval: &mut Eval<'_>) -> R<SummaryStep<'_>> {
        let span = self.span;
        let TableSchema::Named(fields) = self.schema.as_ref() else {
            unreachable!("checked grouped reducer")
        };
        let output = &fields[1].1;
        if let Pass::Keys(keys) = &mut self.pass {
            while keys.next < self.call.table.len() {
                if self.call.key.slot.is_none() {
                    return Ok(self.call.key.demand(self.call.row(keys.next, span)?));
                }
                eval.tick(span)?;
                keys.accept(
                    self.call.key.select(&self.call.table, keys.next, span)?,
                    span,
                )?;
            }
            let Pass::Keys(keys) = std::mem::replace(&mut self.pass, Pass::Finished) else {
                unreachable!("checked grouped key pass")
            };
            let Groups { keys, rows } = keys.finish(eval, span)?;
            if keys.items.is_empty() && self.op == CoreOp::GroupQuantile {
                // An empty input still validates the quantile probability.
                Samples {
                    first: Tracked::new(),
                    second: None,
                }
                .statistics(
                    CoreOp::StatQuantile,
                    &self.call,
                    output,
                    eval,
                    span,
                )?;
            }
            eval.charge_work(keys.items.len(), span)?;
            self.pass = Pass::Summaries(Summaries {
                results: Tracked::exact(keys.items.len(), span)?,
                keys: keys.items.into_iter(),
                key_memory: keys.memory,
                rows,
                sample: None,
            });
        }
        let Pass::Summaries(summaries) = &mut self.pass else {
            return Err(invariant(span, "grouped reduction has finished"));
        };
        if let Some(step) = summaries.next_callback(self.op, &self.call, output, eval, span)? {
            return Ok(step);
        }
        let Pass::Summaries(Summaries {
            results,
            key_memory,
            rows,
            ..
        }) = std::mem::replace(&mut self.pass, Pass::Finished)
        else {
            unreachable!("checked grouped summary pass")
        };
        drop(key_memory);
        drop(rows);
        Ok(SummaryStep::Done(finish(
            results,
            self.schema.clone(),
            span,
        )?))
    }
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
    let mut cursor = SummaryCursor::new(op, args, inputs, schema, span)?;
    loop {
        match cursor.step(eval)? {
            SummaryStep::Done(result) => return Ok(result),
            SummaryStep::Call(callback, Type::Fun(input, output), row) => {
                let value = eval.apply_unary(
                    callback.clone(),
                    row,
                    input.as_ref().clone(),
                    output.as_ref().clone(),
                    span,
                )?;
                cursor.accept(value)?;
            }
            SummaryStep::Call(..) => {
                return Err(invariant(span, "invalid checked grouped callback"))
            }
        }
    }
}
