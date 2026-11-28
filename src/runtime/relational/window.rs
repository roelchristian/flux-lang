//! Strict row-aligned windows and schema-driven table reshaping.
use crate::hir_eval::resources::SharedValues;
use crate::hir_eval::{
    error, exact_i128, invariant, key_with_budget, layout, math::statistica, numeric_identity,
    resources, scalar_binary, wide, BigRational, CoreOp, Domain, Eval, Exact, Key, Prim, Rc, Span,
    Table, TableSchema, ToPrimitive, Type, KEY_WORK_LIMIT, R, V,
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

fn table<'a>(value: &'a V, ty: &'a Type, span: Span) -> R<(&'a Table, &'a Type)> {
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
    Missing(usize),
    Exact(Exact),
    Wide {
        ratio: Box<BigRational>,
        _memory: Lease,
    },
    Real(f64),
    String(Rc<str>),
    Char(char),
}

impl OrderKey {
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
                    return Ok(Self::Exact(Exact {
                        n,
                        d,
                        domain: Domain::Rational,
                    }));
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
        let exact = |x: &Exact| BigRational::new_raw(x.n.into(), x.d.into());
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
        use CoreOp::*;
        let count = self.count.map(|count| offset(count, span)).transpose()?;
        if op == WindowRollMean && count == Some(0) {
            return Err(error(span, "rolling window must be positive"));
        }
        let len = self.table.len();
        if len == 0 {
            return Ok(sequence(Vec::new()));
        }
        let (mut rows, _row_memory) = buffer::<Indexed>(len, span)?;
        let mut partitions = Partitions::new(len, span)?;
        // All callbacks are evaluated strictly, in original logical row
        // order. Sorting never invokes, substitutes or moves a callback.
        for (original, row) in self.table.iter().enumerate() {
            let partition = self.partition.run(eval, &row, self.row_type, span)?;
            let (partition, _) = partitions.key(&partition, span)?;
            let key = OrderKey::new(
                self.order.run(eval, &row, self.row_type, span)?,
                self.order.result,
                span,
            )?;
            let value = self
                .value
                .map(|op| op.run(eval, &row, self.row_type, span))
                .transpose()?
                .unwrap_or(V::Unit);
            rows.push(Indexed {
                partition,
                key,
                value,
                original,
            });
        }
        drop(partitions);
        let levels = (usize::BITS - len.leading_zeros()) as usize;
        eval.charge_work(len.saturating_mul(1 + levels), span)?;
        rows.sort_unstable_by(|a, b| {
            a.partition
                .cmp(&b.partition)
                .then_with(|| a.key.compare(&b.key))
                .then(a.original.cmp(&b.original))
        });
        let (mut result, _result_memory) = buffer(len, span)?;
        result.resize_with(len, || V::Unit);
        for group in rows.chunk_by(|a, b| a.partition == b.partition) {
            eval.charge_work(group.len(), span)?;
            match op {
                WindowRownum | WindowRank | WindowDenseRank => ranks(op, group, &mut result),
                WindowLag | WindowLead => {
                    let count = count.ok_or_else(|| invariant(span, "missing window offset"))?;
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
                    let ty = self
                        .value
                        .ok_or_else(|| invariant(span, "missing window value type"))?
                        .result;
                    let mut sum = numeric_identity(ty, false).map_err(|m| error(span, m))?;
                    for row in group {
                        sum = scalar_binary(Add, sum, row.value.clone(), ty)
                            .map_err(|m| error(span, m))?;
                        result[row.original] = sum.clone();
                    }
                }
                WindowRollMean => {
                    let count =
                        count.ok_or_else(|| invariant(span, "missing rolling window length"))?;
                    if count > group.len() {
                        for row in group {
                            result[row.original] = optional(None);
                        }
                    } else {
                        let arg = self
                            .count
                            .ok_or_else(|| invariant(span, "missing rolling window operand"))?;
                        let ty = self
                            .value
                            .ok_or_else(|| invariant(span, "missing rolling value type"))?
                            .result;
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
        Ok(sequence(result))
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

fn ranks(op: CoreOp, group: &[Indexed], result: &mut [V]) {
    let (mut rank, mut dense) = (1, 1);
    for (i, row) in group.iter().enumerate() {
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

struct Rows {
    values: Vec<V>,
    memory: Vec<Lease>,
    payload_size: usize,
}

impl Rows {
    fn new(payload_size: usize) -> Self {
        Self {
            values: Vec::new(),
            memory: Vec::new(),
            payload_size,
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
                .checked_mul(self.payload_size + size_of::<V>())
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

    fn finish(self, schema: Rc<TableSchema>) -> V {
        Table::from_rows_tracked(self.values, schema, self.memory)
    }
}

fn materialized_row_bytes(table: &Table, span: Span) -> R<usize> {
    if !table.columnar() {
        return Ok(0);
    }
    match table.schema().as_ref() {
        TableSchema::Positional(fields) => fields.len().checked_mul(size_of::<V>()),
        TableSchema::Named(fields) => fields.iter().try_fold(0usize, |bytes, (name, _)| {
            bytes
                .checked_add(size_of::<(Box<str>, V)>())?
                .checked_add(name.len())
        }),
    }
    .ok_or_else(|| alloc(span))
}

fn expand(
    unpivot: bool,
    callback: Callback<'_>,
    table: (&Table, &Type),
    schema: Rc<TableSchema>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let mut out = Rows::new(size_of::<V>() * if unpivot { 3 } else { 2 });
    let row_bytes = materialized_row_bytes(table.0, span)?;
    for index in 0..table.0.len() {
        // Columnar tables synthesize a row for the callback. If expanded
        // output keeps a copy, it now owns this once-per-input-row lease.
        let reified = if row_bytes == 0 {
            None
        } else {
            let bytes = row_bytes
                .checked_add(size_of::<Lease>())
                .ok_or_else(|| alloc(span))?;
            Some(resources::reserve(bytes).map_err(|message| error(span, message))?)
        };
        let row = table
            .0
            .get(index)
            .ok_or_else(|| invariant(span, "checked reshape row is missing"))?;
        let values = callback.run(eval, &row, table.1, span)?;
        let V::Sequence(values) = values else {
            return Err(invariant(
                span,
                "checked reshape callback must return a sequence",
            ));
        };
        out.grow(values.len(), eval, span)?;
        if !values.is_empty() {
            if let Some(lease) = reified {
                out.memory.try_reserve(1).map_err(|_| alloc(span))?;
                out.memory.push(lease);
            }
        }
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
                SharedValues::from([row.clone(), column.clone(), value.clone()])
            } else {
                SharedValues::from([row.clone(), value.clone()])
            };
            out.values.push(V::Tuple(fields));
        }
    }
    Ok(out.finish(schema))
}

fn pivot(
    callbacks: [Callback<'_>; 3],
    table: (&Table, &Type),
    schema: Rc<TableSchema>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let [row_key, label, value] = callbacks;
    let len = table.0.len();
    let mut partitions = Partitions::new(len, span)?;
    let mut seen = HashSet::new();
    let seen_memory = hash_memory::<(usize, Rc<str>)>(len, span)?;
    seen.try_reserve(len).map_err(|_| alloc(span))?;
    let _cell_builders = reserve::<(V, V)>(len.saturating_mul(4), span)?;
    let (mut groups, _groups) = buffer::<(V, Vec<(V, V)>)>(len, span)?;
    let mut label_budget = KEY_WORK_LIMIT;
    for row in table.0.iter() {
        let key = row_key.run(eval, &row, table.1, span)?;
        let (partition, fresh) = partitions.key(&key, span)?;
        let column = label.run(eval, &row, table.1, span)?;
        let cell = value.run(eval, &row, table.1, span)?;
        let V::String(label) = &column else {
            return Err(invariant(span, "checked pivot needs a string column label"));
        };
        label_budget = label_budget
            .checked_sub(label.len().saturating_add(1))
            .ok_or_else(|| error(span, "pivot labels exceed the hash work limit"))?;
        if !seen.insert((partition, label.clone())) {
            return Err(error(
                span,
                "df.pivot encountered a duplicate row/column key",
            ));
        }
        if fresh {
            groups.push((key, Vec::new()));
        }
        let cells = &mut groups[partition].1;
        cells.try_reserve(1).map_err(|_| alloc(span))?;
        cells.push((column, cell));
    }
    drop(seen);
    drop(seen_memory);
    drop(partitions);
    let mut out = Rows::new(2 * size_of::<(Box<str>, V)>() + "keycells".len());
    out.grow(groups.len(), eval, span)?;
    let dictionaries = reserve::<(V, V)>(len, span)?;
    out.memory.try_reserve(1).map_err(|_| alloc(span))?;
    out.memory.push(dictionaries);
    for (key, cells) in groups {
        out.values.push(V::Record(SharedValues::from([
            ("key".into(), key),
            ("cells".into(), V::Dict(cells.into())),
        ])));
    }
    Ok(out.finish(schema))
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
