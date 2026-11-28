//! Stable resource-admitted key indexes, join plans and materialization.
use super::{
    error, invariant,
    resources::{self, MemoryReservation},
    CoreOp, Eval, HashMap, Key, KeyPlan, Rc, Span, Table, TableSchema, KEY_WORK_LIMIT, R, V,
};
use std::{collections::hash_map::Entry, mem::size_of};

const NONE: usize = usize::MAX;

#[derive(Clone, Copy)]
pub(super) struct Pair {
    left: usize,
    right: usize,
}

impl Pair {
    pub(super) fn matched(left: usize, right: usize) -> Self {
        Self { left, right }
    }

    pub(super) fn no_right(left: usize) -> Self {
        Self { left, right: NONE }
    }

    fn no_left(right: usize) -> Self {
        Self { left: NONE, right }
    }
}

fn overflow(span: Span) -> crate::hir_eval::Control {
    error(span, "join materialization exceeds addressable size")
}

pub(super) fn reserved<T>(count: usize, span: Span) -> R<(Vec<T>, MemoryReservation)> {
    let lease = resources::reserve_for::<T>(count).map_err(|why| error(span, why))?;
    let mut vec = Vec::new();
    vec.try_reserve_exact(count)
        .map_err(|_| error(span, "join allocation exceeds host resources"))?;
    Ok((vec, lease))
}

pub(super) struct Tracked<T> {
    rows: Vec<T>,
    lease: Option<MemoryReservation>,
}

pub(super) type Plan = Tracked<Pair>;

impl<T> Default for Tracked<T> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            lease: None,
        }
    }
}

impl<T> Tracked<T> {
    pub(super) fn push(&mut self, value: T, span: Span) -> R<()> {
        self.room(1, span)?;
        self.rows.push(value);
        Ok(())
    }

    fn room(&mut self, count: usize, span: Span) -> R<()> {
        let max = resources::limits().max_elements;
        let wanted = self
            .rows
            .len()
            .checked_add(count)
            .filter(|&n| n <= max)
            .ok_or_else(|| error(span, "join output row limit exceeded"))?;
        if wanted > self.rows.capacity() {
            let next = wanted
                .max(self.rows.capacity().saturating_mul(2))
                .max(4)
                .min(max);
            // The previous buffer may be live until the reallocation has
            // succeeded. Keep its reservation until the replacement is made.
            let lease = resources::reserve_for::<T>(next).map_err(|why| error(span, why))?;
            self.rows
                .try_reserve_exact(next - self.rows.len())
                .map_err(|_| error(span, "join output allocation exceeds host resources"))?;
            self.lease = Some(lease);
        }
        Ok(())
    }
}

impl Plan {
    pub(super) fn pairs(&self) -> impl ExactSizeIterator<Item = Pair> + '_ {
        self.rows.iter().copied()
    }
}

struct TrackedKey {
    key: Key,
    _memory: MemoryReservation,
}

fn read_key(
    plan: &KeyPlan<'_>,
    index: usize,
    budget: &mut usize,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<TrackedKey> {
    // The canonical key builder also accounts for nested optionals, tuples,
    // arbitrary-width numbers and borrowed string contents. Overcharge
    // shared characters rather than allowing a key to evade resource policy.
    let allowance = (*budget).min(resources::available_memory());
    let mut available = allowance;
    let key = plan.key(eval, index, &mut available, span)?;
    let used = allowance - available;
    let memory = resources::reserve(used).map_err(|why| error(span, why))?;
    *budget -= used;
    Ok(TrackedKey {
        key,
        _memory: memory,
    })
}

#[derive(Clone, Copy)]
struct Bucket {
    first: usize,
    last: usize,
    len: usize,
}

/// Paired joins use one link per indexed row rather than a Vec per key;
/// membership joins need no links. Duplicate pairs follow authored order.
struct Index {
    buckets: HashMap<Key, Bucket>,
    next: Vec<usize>,
    keys_memory: Vec<MemoryReservation>,
    _memory: MemoryReservation,
    _links: MemoryReservation,
    _key_ledgers: MemoryReservation,
}

impl Index {
    fn new(len: usize, paired: bool, span: Span) -> R<Self> {
        // Hash tables allocate control bytes and generally round bucket
        // counts to a power of two. Reserve a conservative payload bound.
        let slots = len
            .checked_mul(3)
            .and_then(|val| val.checked_add(16))
            .ok_or_else(|| overflow(span))?;
        let bytes = slots
            .checked_mul(size_of::<(Key, Bucket)>() + 2)
            .ok_or_else(|| overflow(span))?;
        let memory =
            resources::reserve(if len == 0 { 0 } else { bytes }).map_err(|why| error(span, why))?;
        let link_count = if paired { len } else { 0 };
        let (mut next, links) = reserved(link_count, span)?;
        let (keys_memory, key_ledgers) = reserved(len, span)?;
        next.resize(link_count, NONE);
        let mut buckets = HashMap::new();
        buckets
            .try_reserve(len)
            .map_err(|_| error(span, "join index allocation exceeds host resources"))?;
        Ok(Self {
            buckets,
            next,
            keys_memory,
            _memory: memory,
            _links: links,
            _key_ledgers: key_ledgers,
        })
    }

    fn insert(&mut self, key: TrackedKey, row: usize) {
        match self.buckets.entry(key.key) {
            Entry::Vacant(entry) => {
                entry.insert(Bucket {
                    first: row,
                    last: row,
                    len: 1,
                });
                self.keys_memory.push(key._memory);
            }
            Entry::Occupied(mut entry) if !self.next.is_empty() => {
                let bucket = entry.get_mut();
                self.next[bucket.last] = row;
                bucket.last = row;
                bucket.len += 1;
            }
            Entry::Occupied(_) => {}
        }
    }

    fn build(
        keys: &KeyPlan<'_>,
        paired: bool,
        budget: &mut usize,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<Self> {
        let mut index = Self::new(keys.table.len(), paired, span)?;
        for j in 0..keys.table.len() {
            index.insert(read_key(keys, j, budget, eval, span)?, j);
        }
        Ok(index)
    }

    fn matches(&self, key: &Key) -> Option<(usize, impl Iterator<Item = usize> + '_)> {
        let bucket = self.buckets.get(key)?;
        let indices = std::iter::successors(Some(bucket.first), |&row| {
            let next = self.next[row];
            (next != NONE).then_some(next)
        });
        Some((bucket.len, indices))
    }
}

fn full(left: &KeyPlan<'_>, right: &KeyPlan<'_>, eval: &mut Eval<'_>, span: Span) -> R<Plan> {
    let mut budget = KEY_WORK_LIMIT;
    let index = Index::build(right, true, &mut budget, eval, span)?;
    let (mut matched, _matched) = reserved(right.table.len(), span)?;
    matched.resize(right.table.len(), false);
    let mut output = Plan::default();
    for i in 0..left.table.len() {
        let key = read_key(left, i, &mut budget, eval, span)?;
        if let Some((count, indices)) = index.matches(&key.key) {
            output.room(count, span)?;
            for j in indices {
                eval.tick(span)?;
                matched[j] = true;
                output.rows.push(Pair::matched(i, j));
            }
        } else {
            output.push(Pair::no_right(i), span)?;
            eval.tick(span)?;
        }
    }
    for (j, was_matched) in matched.into_iter().enumerate() {
        if !was_matched {
            output.push(Pair::no_left(j), span)?;
            eval.tick(span)?;
        }
    }
    Ok(output)
}

fn right(left: &KeyPlan<'_>, right: &KeyPlan<'_>, eval: &mut Eval<'_>, span: Span) -> R<Plan> {
    // The callback order is RHS then LHS, like the other equijoins. Output
    // order is independent: scan right rows, then their matches on the left.
    let (mut keys, _keys) = reserved(right.table.len(), span)?;
    let mut budget = KEY_WORK_LIMIT;
    for j in 0..right.table.len() {
        keys.push(read_key(right, j, &mut budget, eval, span)?);
    }
    let index = Index::build(left, true, &mut budget, eval, span)?;
    let mut output = Plan::default();
    for (j, key) in keys.into_iter().enumerate() {
        if let Some((count, indices)) = index.matches(&key.key) {
            output.room(count, span)?;
            for i in indices {
                eval.tick(span)?;
                output.rows.push(Pair::matched(i, j));
            }
        } else {
            output.push(Pair::no_left(j), span)?;
            eval.tick(span)?;
        }
    }
    Ok(output)
}

fn inner_or_left(
    left: &KeyPlan<'_>,
    right: &KeyPlan<'_>,
    keep_unmatched: bool,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<Plan> {
    let mut budget = KEY_WORK_LIMIT;
    let index = Index::build(right, true, &mut budget, eval, span)?;
    let mut output = Plan::default();
    for i in 0..left.table.len() {
        let key = read_key(left, i, &mut budget, eval, span)?;
        if let Some((count, indices)) = index.matches(&key.key) {
            // Preserve the established per-left-row output admission and the
            // tick for each matched pair before evaluating the next key.
            output.room(count, span)?;
            for j in indices {
                eval.tick(span)?;
                output.rows.push(Pair::matched(i, j));
            }
        } else if keep_unmatched {
            // Legacy left join does not tick for an unmatched row.
            output.push(Pair::no_right(i), span)?;
        }
    }
    Ok(output)
}

pub(super) fn equi(
    op: CoreOp,
    left: &KeyPlan<'_>,
    right_keys: &KeyPlan<'_>,
    schema: Rc<TableSchema>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    let (plan, optional) = match op {
        InnerJoin => (
            inner_or_left(left, right_keys, false, eval, span)?,
            (false, false),
        ),
        LeftJoin => (
            inner_or_left(left, right_keys, true, eval, span)?,
            (false, true),
        ),
        FullJoin => (full(left, right_keys, eval, span)?, (true, true)),
        RightJoin => (right(left, right_keys, eval, span)?, (true, false)),
        _ => unreachable!("checked equijoin"),
    };
    materialize(
        left.table,
        right_keys.table,
        plan.pairs(),
        optional,
        schema,
        span,
    )
}

pub(super) fn filter(
    op: CoreOp,
    left: &KeyPlan<'_>,
    right: &KeyPlan<'_>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let mut budget = KEY_WORK_LIMIT;
    let index = Index::build(right, false, &mut budget, eval, span)?;
    let mut selected = Tracked::default();
    for i in 0..left.table.len() {
        let key = read_key(left, i, &mut budget, eval, span)?;
        if index.buckets.contains_key(&key.key) == (op == CoreOp::SemiJoin) {
            selected.push(i, span)?;
        }
    }
    if let Some(memory) = selected.lease {
        left.table.gather(selected.rows, memory, span)
    } else {
        Ok(left.table.sliced(0, 0))
    }
}

pub(super) fn cross(
    left: &Table,
    right: &Table,
    schema: Rc<TableSchema>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let n = right.len();
    let count = left
        .len()
        .checked_mul(n)
        .filter(|&len| len <= resources::limits().max_elements)
        .ok_or_else(|| error(span, "cross join output row limit exceeded"))?;
    eval.charge_work(count, span)?;
    let pairs = (0..count).map(|index| Pair::matched(index / n, index % n));
    materialize(left, right, pairs, (false, false), schema, span)
}

fn row_size(table: &Table) -> Option<usize> {
    let header = 2 * size_of::<usize>();
    match table.schema().as_ref() {
        TableSchema::Named(fields) => fields.iter().try_fold(header, |n, (key, _)| {
            n.checked_add(key.len())?
                .checked_add(size_of::<(Box<str>, V)>())
        }),
        TableSchema::Positional(fields) => {
            header.checked_add(fields.len().checked_mul(size_of::<V>())?)
        }
    }
}

struct Side<'a> {
    table: &'a Table,
    optional: bool,
    values: Vec<Option<V>>,
    _scratch: MemoryReservation,
}

impl<'a> Side<'a> {
    fn new(table: &'a Table, optional: bool, span: Span) -> R<Self> {
        let (mut values, scratch) = reserved(table.len(), span)?;
        values.resize(table.len(), None);
        Ok(Self {
            table,
            optional,
            values,
            _scratch: scratch,
        })
    }

    fn at(&mut self, index: usize, span: Span) -> R<V> {
        if index == NONE && self.optional {
            return Ok(V::Optional(None));
        }
        let cached = self
            .values
            .get_mut(index)
            .ok_or_else(|| invariant(span, "planned join row index out of bounds"))?;
        if let Some(row) = cached {
            return Ok(row.clone());
        }
        let row = self
            .table
            .get(index)
            .ok_or_else(|| invariant(span, "checked join row index out of bounds"))?;
        let value = if self.optional {
            V::Optional(Some(Rc::new(row)))
        } else {
            row
        };
        *cached = Some(value.clone());
        Ok(value)
    }
}

pub(super) fn materialize(
    left: &Table,
    right: &Table,
    pairs: impl ExactSizeIterator<Item = Pair>,
    optional: (bool, bool),
    schema: Rc<TableSchema>,
    span: Span,
) -> R<V> {
    let count = pairs.len();
    if count == 0 {
        return Ok(Table::from_rows(Rc::from([]), schema));
    }
    let row_bytes = |table: &Table, optional: bool| {
        let wrap = if optional {
            size_of::<V>() + 2 * size_of::<usize>()
        } else {
            0
        };
        row_size(table)?
            .checked_add(wrap)?
            .checked_mul(count.min(table.len()))
    };
    let tuple_bytes = (size_of::<V>() * 2 + size_of::<usize>() * 2)
        .checked_mul(count)
        .and_then(|n| n.checked_add(row_bytes(left, optional.0)?))
        .and_then(|n| n.checked_add(row_bytes(right, optional.1)?))
        .ok_or_else(|| overflow(span))?;
    let values_lease = resources::reserve(tuple_bytes).map_err(|why| error(span, why))?;
    let (mut rows, building_lease) = reserved(count, span)?;
    let mut left = Side::new(left, optional.0, span)?;
    let mut right = Side::new(right, optional.1, span)?;
    for Pair { left: a, right: b } in pairs {
        rows.push(V::Tuple([left.at(a, span)?, right.at(b, span)?].into()));
    }
    // Side caches no longer need to retain the extra references. Reserve
    // separately for the immutable Rc row header array during conversion.
    drop(left);
    drop(right);
    let row_lease = resources::reserve_for::<V>(count).map_err(|why| error(span, why))?;
    let output = Table::from_rows_tracked(rows, schema, vec![row_lease, values_lease]);
    drop(building_lease);
    Ok(output)
}
