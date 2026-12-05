//! Strict row-aligned windows and schema-driven table reshaping.
use crate::hir_eval::resources::SharedValues;
use crate::hir_eval::{
    cancellation, error, exact_i128, invariant, key_with_budget, layout, math::statistica,
    numeric_identity, resources, scalar_binary, sort_work, wide, BigRational, CoreOp, Domain, Eval,
    Exact, Key, Prim, Rc, Span, Table, TableSchema, ToPrimitive, Type, KEY_WORK_LIMIT, R, V,
};
use std::{
    cmp::Ordering,
    collections::{hash_map::Entry, HashMap, HashSet},
    mem::size_of,
};

type Lease = resources::MemoryReservation;

fn reserve<T>(len: usize, span: Span) -> R<Lease> {
    resources::reserve_for::<T>(len).map_err(|message| error(span, message))
}

fn alloc(span: Span) -> crate::hir_eval::Control {
    error(span, "relational allocation exceeded host resources")
}

fn buffer<T>(len: usize, span: Span) -> R<(Vec<T>, Lease)> {
    let memory = reserve::<T>(len, span)?;
    let mut values = Vec::new();
    values.try_reserve_exact(len).map_err(|_| alloc(span))?;
    Ok((values, memory))
}

fn hash_memory<Entry>(len: usize, span: Span) -> R<Lease> {
    // Account conservatively for buckets, control bytes and expansion slack.
    let bytes = len
        .checked_mul(4 * (size_of::<Entry>() + 1))
        .ok_or_else(|| alloc(span))?;
    resources::reserve(bytes).map_err(|message| error(span, message))
}

pub(in crate::hir_eval) fn table<'a>(
    value: &'a V,
    ty: &'a Type,
    span: Span,
) -> R<(&'a Table, &'a Type)> {
    match (value, ty) {
        (V::Table(table), Type::Table(row)) => {
            if table.len() > resources::limits().max_elements {
                return Err(error(span, "input table exceeds the row limit"));
            }
            Ok((table, row))
        }
        _ => Err(invariant(span, "expected a checked relational table")),
    }
}

#[derive(Clone, Copy)]
struct Callback<'a> {
    fun: &'a V,
    result: &'a Type,
}

impl<'a> Callback<'a> {
    fn new(fun: &'a V, ty: &'a Type, span: Span) -> R<Self> {
        let Type::Fun(_, result) = ty else {
            return Err(invariant(span, "missing checked relational callback type"));
        };
        Ok(Self { fun, result })
    }

    fn run(self, eval: &mut Eval<'_>, row: &V, ty: &Type, span: Span) -> R<V> {
        eval.apply_unary(
            self.fun.clone(),
            row.clone(),
            ty.clone(),
            self.result.clone(),
            span,
        )
    }
}

/// A partition number depends only on the first occurrence, not on hashing
/// or on sorted order. Store no duplicate keys.
struct Partitions {
    map: HashMap<Key, usize>,
    budget: usize,
    leases: Vec<Lease>,
    _map: Lease,
    _leases: Lease,
}

impl Partitions {
    fn new(rows: usize, span: Span) -> R<Self> {
        let memory = hash_memory::<(Key, usize)>(rows, span)?;
        let (leases, lease_memory) = buffer(rows, span)?;
        // Text keys hash immutable bytes; their allocation leases are not key data.
        #[allow(clippy::mutable_key_type)]
        let mut map = HashMap::new();
        map.try_reserve(rows).map_err(|_| alloc(span))?;
        Ok(Self {
            map,
            budget: KEY_WORK_LIMIT,
            leases,
            _map: memory,
            _leases: lease_memory,
        })
    }

    fn key(&mut self, value: &V, span: Span) -> R<(usize, bool)> {
        let limit = resources::active_work_budget()
            .map(|budget| budget.remaining())
            .unwrap_or(usize::MAX);
        let work = super::key_work(value, limit, span)?;
        resources::charge_native_work(work).map_err(|why| error(span, why))?;
        let before = self.budget;
        let next = self.map.len();
        let key = key_with_budget(value, &mut self.budget, 0).ok_or_else(|| {
            error(
                span,
                "relational key exceeds supported hash complexity or resource limit",
            )
        })?;
        match self.map.entry(key) {
            Entry::Occupied(found) => Ok((*found.get(), false)),
            Entry::Vacant(entry) => {
                let reserved = resources::reserve(before - self.budget)
                    .map_err(|message| error(span, message))?;
                self.leases.push(reserved);
                entry.insert(next);
                Ok((next, true))
            }
        }
    }
}

// Normalize decimal and wide rationals once, not O(n log n) times during
// comparisons. No callback, resource-dependent conversion, or hash runs
// from the sort comparator.
enum OrderKey {
    Raw(V),
    Missing(usize),
    Exact(Exact),
    Wide {
        ratio: Box<BigRational>,
        _memory: Lease,
    },
    Real(f64),
    String(crate::hir_eval::value::Text),
    Char(char),
}

impl OrderKey {
    fn comparison_work(mut value: &V, span: Span) -> R<usize> {
        while let V::Optional(Some(inner)) = value {
            value = inner;
        }
        // A two-element sort has one logical comparison per element. Reuse
        // its width estimate for the window's sort and adjacent rank checks.
        sort_work(2, std::iter::once(value))
            .map(|work| work / 2)
            .map_err(|why| error(span, why))
    }

    fn new(mut value: V, mut ty: &Type, span: Span) -> R<Self> {
        let mut depth = 0;
        while let Type::Optional(element) = ty {
            match value {
                V::Optional(None) => return Ok(Self::Missing(depth)),
                V::Optional(Some(cell)) => value = Rc::unwrap_or_clone(cell),
                _ => {
                    return Err(invariant(
                        span,
                        "checked optional order key has the wrong shape",
                    ))
                }
            }
            depth += 1;
            ty = element;
        }
        Ok(match (value, ty) {
            (V::Exact(x), Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D)) => Self::Exact(x),
            (v @ V::Wide(_), Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D)) => {
                let rational = wide::ratio(&v).map_err(|message| error(span, message))?;
                if let (Some(n), Some(d)) = (rational.numer().to_i128(), rational.denom().to_i128())
                {
                    return Ok(Self::Exact(Exact::from_reduced(n, d, Domain::Rational)));
                }
                let bytes = rational
                    .numer()
                    .bits()
                    .saturating_add(rational.denom().bits())
                    .div_ceil(8);
                let bytes = usize::try_from(bytes)
                    .map_err(|_| alloc(span))?
                    .checked_add(size_of::<BigRational>())
                    .ok_or_else(|| alloc(span))?;
                let lease = resources::reserve(bytes).map_err(|message| error(span, message))?;
                Self::Wide {
                    ratio: Box::new(rational),
                    _memory: lease,
                }
            }
            (V::Real(x), Type::Prim(Prim::R)) if x.is_finite() => Self::Real(x),
            (V::String(x), Type::Prim(Prim::S)) => Self::String(x),
            (V::Char(x), Type::Prim(Prim::C)) => Self::Char(x),
            _ => {
                return Err(invariant(
                    span,
                    "checked window order key is not comparable",
                ))
            }
        })
    }

    fn compare(&self, other: &Self) -> Ordering {
        let exact = |x: &Exact| BigRational::new_raw(x.numerator().into(), x.denominator().into());
        match (self, other) {
            (Self::Missing(a), Self::Missing(b)) => a.cmp(b),
            (Self::Missing(_), _) => Ordering::Less,
            (_, Self::Missing(_)) => Ordering::Greater,
            (Self::Exact(a), Self::Exact(b)) => a.order(*b),
            (Self::Wide { ratio: a, .. }, Self::Wide { ratio: b, .. }) => a.cmp(b),
            (Self::Exact(a), Self::Wide { ratio: b, .. }) => exact(a).cmp(b),
            (Self::Wide { ratio: a, .. }, Self::Exact(b)) => exact(b).cmp(a).reverse(),
            (Self::Real(a), Self::Real(b)) => a.partial_cmp(b).expect("finite order keys"),
            (Self::String(a), Self::String(b)) => a.cmp(b),
            (Self::Char(a), Self::Char(b)) => a.cmp(b),
            _ => unreachable!("matching checked scalar order types"),
        }
    }
}

struct Indexed {
    partition: usize,
    key: OrderKey,
    value: V,
    original: usize,
}

struct Window<'a> {
    table: &'a Table,
    row_type: &'a Type,
    partition: Callback<'a>,
    order: Callback<'a>,
    value: Option<Callback<'a>>,
    count: Option<&'a V>,
}

impl Window<'_> {
    fn apply(self, op: CoreOp, output: &Type, eval: &mut Eval<'_>, span: Span) -> R<V> {
        let count = window_count(op, self.count, span)?;
        let len = self.table.len();
        if len == 0 {
            return Ok(sequence(Vec::new()));
        }
        let mut rows = WindowRows::new(len, span)?;
        // All callbacks are evaluated strictly, in original logical row
        // order. Sorting never invokes, substitutes or moves a callback.
        for row in self.table.iter_tracked(span) {
            let row = row?;
            let partition = self.partition.run(eval, &row, self.row_type, span)?;
            let partition = rows.partition(&partition)?;
            let key = self.order.run(eval, &row, self.row_type, span)?;
            rows.admit_order(&key)?;
            let value = self
                .value
                .map(|op| op.run(eval, &row, self.row_type, span))
                .transpose()?
                .unwrap_or(V::Unit);
            rows.push(partition, key, value);
        }
        rows.finish(
            op,
            count,
            self.order.result,
            self.value.map(|value| value.result),
            output,
            eval,
        )
    }
}

pub(in crate::hir_eval) fn window_count(
    op: CoreOp,
    count: Option<&V>,
    span: Span,
) -> R<Option<(&V, usize)>> {
    let result = count
        .map(|value| offset(value, span).map(|count| (value, count)))
        .transpose()?;
    if op == CoreOp::WindowRollMean && result.is_some_and(|(_, count)| count == 0) {
        return Err(error(span, "rolling window must be positive"));
    }
    Ok(result)
}

pub(in crate::hir_eval) struct WindowRows {
    rows: Vec<Indexed>,
    _row_memory: Lease,
    partitions: Partitions,
    comparison_work: usize,
    span: Span,
}

impl WindowRows {
    pub(in crate::hir_eval) fn new(len: usize, span: Span) -> R<Self> {
        let (rows, row_memory) = buffer(len, span)?;
        Ok(Self {
            rows,
            _row_memory: row_memory,
            partitions: Partitions::new(len, span)?,
            comparison_work: 1,
            span,
        })
    }

    pub(in crate::hir_eval) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(in crate::hir_eval) fn partition(&mut self, value: &V) -> R<usize> {
        self.partitions
            .key(value, self.span)
            .map(|(index, _)| index)
    }

    pub(in crate::hir_eval) fn admit_order(&mut self, key: &V) -> R<()> {
        self.comparison_work = self
            .comparison_work
            .max(OrderKey::comparison_work(key, self.span)?);
        Ok(())
    }

    pub(in crate::hir_eval) fn push(&mut self, partition: usize, key: V, value: V) {
        self.rows.push(Indexed {
            partition,
            key: OrderKey::Raw(key),
            value,
            original: self.rows.len(),
        });
    }

    pub(in crate::hir_eval) fn finish(
        self,
        op: CoreOp,
        count: Option<(&V, usize)>,
        order: &Type,
        item: Option<&Type>,
        output: &Type,
        eval: &mut Eval<'_>,
    ) -> R<V> {
        use CoreOp::*;
        let Self {
            mut rows,
            _row_memory,
            partitions,
            comparison_work,
            span,
        } = self;
        drop(partitions);
        let len = rows.len();
        let levels = (usize::BITS - len.leading_zeros()) as usize;
        let work = len
            .checked_mul(1 + levels)
            .and_then(|work| work.checked_mul(comparison_work))
            .ok_or_else(|| error(span, resources::WORK_LIMIT))?;
        eval.charge_work(work, span)?;
        // Keep normalization behind the same admission as comparisons. A
        // decimal can have a large written scale even when its normalized
        // ratio is zero. Retain its shared source value while all strict
        // callbacks run, then normalize only after the width allowance fits.
        for row in &mut rows {
            cancellation::checkpoint(span)?;
            let OrderKey::Raw(key) = std::mem::replace(&mut row.key, OrderKey::Missing(0)) else {
                unreachable!("window keys are normalized once")
            };
            row.key = OrderKey::new(key, order, span)?;
        }
        let cancellation = cancellation::Periodic::new();
        let mut failure = None;
        rows.sort_unstable_by(|a, b| {
            if failure.is_some() {
                return Ordering::Equal;
            }
            if let Err(why) = cancellation.step() {
                failure = Some(why);
                return Ordering::Equal;
            }
            a.partition
                .cmp(&b.partition)
                .then_with(|| a.key.compare(&b.key))
                .then(a.original.cmp(&b.original))
        });
        if let Some(why) = failure {
            return Err(error(span, why));
        }
        let (mut result, result_memory) = buffer(len, span)?;
        result.resize_with(len, || V::Unit);
        for group in rows.chunk_by(|a, b| a.partition == b.partition) {
            eval.charge_work(group.len(), span)?;
            match op {
                WindowRownum | WindowRank | WindowDenseRank => ranks(op, group, &mut result, span)?,
                WindowLag | WindowLead => {
                    let (_, count) =
                        count.ok_or_else(|| invariant(span, "missing window offset"))?;
                    for (i, row) in group.iter().enumerate() {
                        let index = if op == WindowLag {
                            i.checked_sub(count)
                        } else {
                            i.checked_add(count)
                        };
                        result[row.original] =
                            optional(index.and_then(|at| group.get(at)).map(|x| x.value.clone()));
                    }
                }
                WindowCumsum => {
                    let ty = item.ok_or_else(|| invariant(span, "missing window value type"))?;
                    let mut sum = numeric_identity(ty, false).map_err(|m| error(span, m))?;
                    for row in group {
                        sum = scalar_binary(Add, sum, row.value.clone(), ty)
                            .map_err(|m| error(span, m))?;
                        result[row.original] = sum.clone();
                    }
                }
                WindowRollMean => {
                    let (arg, count) =
                        count.ok_or_else(|| invariant(span, "missing rolling window length"))?;
                    if count > group.len() {
                        for row in group {
                            result[row.original] = optional(None);
                        }
                    } else {
                        let ty =
                            item.ok_or_else(|| invariant(span, "missing rolling value type"))?;
                        Rolling {
                            operand: arg,
                            length: count,
                            item: ty,
                            output,
                        }
                        .apply(group, &mut result, eval, span)?;
                    }
                }
                _ => return Err(invariant(span, "unknown registered window operation")),
            }
        }
        Ok(V::Sequence(SharedValues::adopt(
            result,
            vec![result_memory],
        )))
    }
}

fn sequence(values: Vec<V>) -> V {
    V::Sequence(values.into())
}

fn optional(value: Option<V>) -> V {
    V::Optional(value.map(Rc::new))
}

fn offset(value: &V, span: Span) -> R<usize> {
    let index = wide::integral(value).map_err(|message| error(span, message))?;
    if index.sign() == num_bigint::Sign::Minus {
        Err(invariant(span, "expected a checked natural window offset"))
    } else {
        Ok(index.to_usize().unwrap_or(usize::MAX))
    }
}

fn ranks(op: CoreOp, group: &[Indexed], result: &mut [V], span: Span) -> R<()> {
    let (mut rank, mut dense) = (1, 1);
    let cancellation = cancellation::Periodic::new();
    for (i, row) in group.iter().enumerate() {
        cancellation.step().map_err(|why| error(span, why))?;
        if i > 0 && !group[i - 1].key.compare(&row.key).is_eq() {
            rank = i + 1;
            dense += 1;
        }
        let value = match op {
            CoreOp::WindowRank => rank,
            CoreOp::WindowDenseRank => dense,
            _ => i + 1,
        };
        result[row.original] = exact_i128(value as i128, Domain::Natural);
    }
    Ok(())
}

struct Rolling<'a> {
    operand: &'a V,
    length: usize,
    item: &'a Type,
    output: &'a Type,
}

impl Rolling<'_> {
    fn apply(self, group: &[Indexed], result: &mut [V], eval: &mut Eval<'_>, span: Span) -> R<()> {
        let (mut xs, _input) = buffer(group.len(), span)?;
        xs.extend(group.iter().map(|row| row.value.clone()));
        let prefix = self.length - 1;
        let _output = reserve::<V>(group.len() - prefix, span)?;
        let Type::Seq(wrapped) = self.output else {
            return Err(invariant(span, "missing checked rolling output sequence"));
        };
        let Type::Optional(element) = wrapped.as_ref() else {
            return Err(invariant(span, "missing checked rolling output option"));
        };
        let produced = statistica::apply(
            CoreOp::StatRollmean,
            &[self.operand.clone(), sequence(xs)],
            &[Type::Prim(Prim::N), Type::Seq(Box::new(self.item.clone()))],
            &Type::Seq(element.clone()),
            eval,
            span,
        )?;
        let V::Sequence(means) = produced else {
            return Err(invariant(
                span,
                "checked rolling kernel did not return a sequence",
            ));
        };
        if means.len() != group.len() - prefix {
            return Err(invariant(
                span,
                "checked rolling kernel returned the wrong length",
            ));
        }
        for (i, row) in group.iter().enumerate() {
            result[row.original] = optional(i.checked_sub(prefix).map(|i| means[i].clone()));
        }
        Ok(())
    }
}

pub(in crate::hir_eval) struct Rows {
    values: Vec<V>,
    memory: Vec<Lease>,
}

impl Rows {
    pub(in crate::hir_eval) fn new() -> Self {
        Self {
            values: Vec::new(),
            memory: Vec::new(),
        }
    }

    fn grow(&mut self, count: usize, eval: &mut Eval<'_>, span: Span) -> R<()> {
        let cap = resources::limits().max_elements;
        let need = self
            .values
            .len()
            .checked_add(count)
            .filter(|&n| n <= cap)
            .ok_or_else(|| error(span, "reshaped table exceeds the row limit"))?;
        eval.charge_work(count, span)?;
        let old = self.values.capacity();
        if need > old {
            let next = need.max(old.saturating_mul(2)).min(cap);
            let bytes = (next - old)
                .checked_mul(size_of::<V>())
                .ok_or_else(|| alloc(span))?;
            let extra = resources::reserve(bytes).map_err(|message| error(span, message))?;
            self.values
                .try_reserve_exact(next - self.values.len())
                .map_err(|_| alloc(span))?;
            self.memory.try_reserve(1).map_err(|_| alloc(span))?;
            self.memory.push(extra);
        }
        Ok(())
    }

    pub(in crate::hir_eval) fn append_expansion(
        &mut self,
        unpivot: bool,
        row: &V,
        values: V,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<()> {
        let V::Sequence(values) = values else {
            return Err(invariant(
                span,
                "checked reshape callback must return a sequence",
            ));
        };
        self.grow(values.len(), eval, span)?;
        for value in values.iter() {
            let fields: SharedValues<V> = if unpivot {
                let V::Tuple(fields) = value else {
                    return Err(invariant(
                        span,
                        "checked unpivot expects (column, value) pairs",
                    ));
                };
                let [column @ V::String(_), value] = fields.as_ref() else {
                    return Err(invariant(
                        span,
                        "checked unpivot expects a string column label",
                    ));
                };
                SharedValues::try_collect(
                    3,
                    span,
                    [Ok(row.clone()), Ok(column.clone()), Ok(value.clone())],
                )?
            } else {
                SharedValues::try_collect(2, span, [Ok(row.clone()), Ok(value.clone())])?
            };
            self.values.push(V::Tuple(fields));
        }
        Ok(())
    }

    pub(in crate::hir_eval) fn finish(self, schema: Rc<TableSchema>) -> V {
        Table::from_rows_tracked(self.values, schema, self.memory)
    }
}

fn expand(
    unpivot: bool,
    callback: Callback<'_>,
    table: (&Table, &Type),
    schema: Rc<TableSchema>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let mut out = Rows::new();
    for row in table.0.iter_tracked(span) {
        let row = row?;
        let values = callback.run(eval, &row, table.1, span)?;
        out.append_expansion(unpivot, &row, values, eval, span)?;
    }
    Ok(out.finish(schema))
}

pub(in crate::hir_eval) struct PivotRows {
    partitions: Partitions,
    seen: HashSet<(usize, crate::hir_eval::value::Text)>,
    seen_memory: Lease,
    _cell_builders: Lease,
    groups: Vec<(V, Vec<(V, V)>)>,
    _groups: Lease,
    label_budget: usize,
}

impl PivotRows {
    pub(in crate::hir_eval) fn new(len: usize, span: Span) -> R<Self> {
        let partitions = Partitions::new(len, span)?;
        // Text keys hash immutable bytes; leases are not key data.
        #[allow(clippy::mutable_key_type)]
        let mut seen = HashSet::new();
        let seen_memory = hash_memory::<(usize, crate::hir_eval::value::Text)>(len, span)?;
        seen.try_reserve(len).map_err(|_| alloc(span))?;
        let cell_builders = reserve::<(V, V)>(len.saturating_mul(4), span)?;
        let (groups, groups_memory) = buffer::<(V, Vec<(V, V)>)>(len, span)?;
        Ok(Self {
            partitions,
            seen,
            seen_memory,
            _cell_builders: cell_builders,
            groups,
            _groups: groups_memory,
            label_budget: KEY_WORK_LIMIT,
        })
    }

    pub(in crate::hir_eval) fn key(&mut self, key: &V, span: Span) -> R<(usize, bool)> {
        self.partitions.key(key, span)
    }

    pub(in crate::hir_eval) fn append(
        &mut self,
        group: (usize, bool),
        key: V,
        column: V,
        cell: V,
        span: Span,
    ) -> R<()> {
        let (partition, fresh) = group;
        let V::String(label) = &column else {
            return Err(invariant(span, "checked pivot needs a string column label"));
        };
        self.label_budget = self
            .label_budget
            .checked_sub(label.len().saturating_add(1))
            .ok_or_else(|| error(span, "pivot labels exceed the hash work limit"))?;
        if !self.seen.insert((partition, label.clone())) {
            return Err(error(
                span,
                "df.pivot encountered a duplicate row/column key",
            ));
        }
        if fresh {
            self.groups.push((key, Vec::new()));
        }
        let cells = &mut self.groups[partition].1;
        cells.try_reserve(1).map_err(|_| alloc(span))?;
        cells.push((column, cell));
        Ok(())
    }

    pub(in crate::hir_eval) fn finish(
        self,
        schema: Rc<TableSchema>,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<V> {
        drop(self.seen);
        drop(self.seen_memory);
        drop(self.partitions);
        let mut out = Rows::new();
        out.grow(self.groups.len(), eval, span)?;
        for (key, cells) in self.groups {
            let cells = SharedValues::try_collect(cells.len(), span, cells.into_iter().map(Ok))?;
            out.values.push(V::named_record(SharedValues::try_named(
                2,
                ["key".len(), "cells".len()].into_iter(),
                span,
                [
                    Ok(("key".into(), key)),
                    Ok(("cells".into(), V::Dict(cells))),
                ],
            )?));
        }
        Ok(out.finish(schema))
    }
}

fn pivot(
    callbacks: [Callback<'_>; 3],
    table: (&Table, &Type),
    schema: Rc<TableSchema>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let [row_key, label, value] = callbacks;
    let mut groups = PivotRows::new(table.0.len(), span)?;
    for row in table.0.iter_tracked(span) {
        let row = row?;
        let key = row_key.run(eval, &row, table.1, span)?;
        let partition = groups.key(&key, span)?;
        let column = label.run(eval, &row, table.1, span)?;
        let cell = value.run(eval, &row, table.1, span)?;
        groups.append(partition, key, column, cell, span)?;
    }
    groups.finish(schema, eval, span)
}

pub(in crate::hir_eval) fn apply(
    op: CoreOp,
    args: &[V],
    inputs: &[Type],
    output: &Type,
    schema: Option<&Rc<TableSchema>>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    let cb = |index| Callback::new(&args[index], &inputs[index], span);
    if args.len() != inputs.len() {
        return Err(invariant(span, "missing checked relational operands"));
    }
    match (op, args) {
        (TableExplode | TableUnpivot, [_, data]) => expand(
            op == TableUnpivot,
            cb(0)?,
            table(data, &inputs[1], span)?,
            layout(schema, span)?,
            eval,
            span,
        ),
        (TablePivot, [_, _, _, data]) => pivot(
            [cb(0)?, cb(1)?, cb(2)?],
            table(data, &inputs[3], span)?,
            layout(schema, span)?,
            eval,
            span,
        ),
        (WindowRownum | WindowRank | WindowDenseRank, [_, _, data]) => {
            let (table, row_type) = table(data, &inputs[2], span)?;
            Window {
                table,
                row_type,
                partition: cb(0)?,
                order: cb(1)?,
                value: None,
                count: None,
            }
            .apply(op, output, eval, span)
        }
        (WindowCumsum, [_, _, _, data]) => {
            let (table, row_type) = table(data, &inputs[3], span)?;
            Window {
                table,
                row_type,
                partition: cb(0)?,
                order: cb(1)?,
                value: Some(cb(2)?),
                count: None,
            }
            .apply(op, output, eval, span)
        }
        (WindowLag | WindowLead | WindowRollMean, [count, _, _, _, data]) => {
            let (table, row_type) = table(data, &inputs[4], span)?;
            Window {
                table,
                row_type,
                partition: cb(1)?,
                order: cb(2)?,
                value: Some(cb(3)?),
                count: Some(count),
            }
            .apply(op, output, eval, span)
        }
        _ => Err(invariant(span, "invalid checked relational operation")),
    }
}
