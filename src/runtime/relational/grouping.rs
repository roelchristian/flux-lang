//! Stable grouping with host-admitted key storage and checked column paths.
use crate::hir_eval::resources::SharedValues;
use crate::hir_eval::{
    cancellation, error, key_with_budget, layout, resources, Collection, Eval, Key, Rc, Span,
    Table, TableSchema, R, V,
};
use resources::MemoryReservation;
use std::collections::HashMap;

mod aggregate_cursor;
pub(in crate::hir_eval) use aggregate_cursor::{
    AggregateGroup, AggregateKeys, AggregateStart, AggregateSummaries,
};

mod native;
pub(in crate::hir_eval) use native::apply_native;

struct Tracked<T> {
    items: Vec<T>,
    admitted: usize,
    memory: Vec<MemoryReservation>,
}

impl<T> Tracked<T> {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            admitted: 0,
            memory: Vec::new(),
        }
    }

    fn exact(capacity: usize, span: Span) -> R<Self> {
        let mut this = Self::new();
        this.grow(capacity, span)?;
        Ok(this)
    }

    fn grow(&mut self, capacity: usize, span: Span) -> R<()> {
        let delta = capacity - self.admitted;
        if delta == 0 {
            return Ok(());
        }
        let memory = resources::reserve_for::<T>(delta).map_err(|why| error(span, why))?;
        self.items
            .try_reserve_exact(capacity - self.items.len())
            .map_err(|_| error(span, "grouping allocation exceeded host resources"))?;
        self.memory.push(memory);
        self.admitted = capacity;
        Ok(())
    }

    fn push(&mut self, item: T, span: Span) -> R<()> {
        if self.items.len() == self.admitted {
            let next = self
                .admitted
                .saturating_mul(2)
                .min(resources::limits().max_elements)
                .max(1);
            if next <= self.admitted {
                return Err(error(span, "grouping exceeds the collection element limit"));
            }
            self.grow(next, span)?;
        }
        self.items.push(item);
        Ok(())
    }
}

struct Ordered<T> {
    entries: Tracked<(V, T)>,
    index: HashMap<Key, usize>,
    indexed: usize,
    memory: Vec<MemoryReservation>,
    pending_work: Option<(usize, usize)>,
}

impl<T> Ordered<T> {
    fn new() -> Self {
        Self {
            entries: Tracked::new(),
            index: HashMap::new(),
            indexed: 0,
            memory: Vec::new(),
            pending_work: None,
        }
    }

    fn planned(rows: usize) -> Self {
        let mut ordered = Self::new();
        let limit = resources::active_work_budget()
            .map(|budget| budget.remaining().saturating_sub(rows))
            .unwrap_or(usize::MAX);
        ordered.pending_work = Some((0, limit));
        ordered
    }

    fn grow_index(&mut self, span: Span) -> R<()> {
        if self.index.len() < self.indexed {
            return Ok(());
        }
        let capacity = self
            .indexed
            .saturating_mul(2)
            .min(resources::limits().max_elements)
            .max(1);
        if capacity <= self.indexed {
            return Err(error(span, "grouping exceeds the collection element limit"));
        }
        let memory = resources::reserve_for::<(Key, usize)>(capacity - self.indexed)
            .map_err(|why| error(span, why))?;
        self.index
            .try_reserve(capacity - self.index.len())
            .map_err(|_| error(span, "grouping allocation exceeded host resources"))?;
        self.memory.push(memory);
        self.indexed = capacity;
        Ok(())
    }

    // Retain the first representative and its exact formatting. The hash
    // key separately obeys Flux equality (including decimal scale and ±0).
    fn bucket(&mut self, representative: V, new: impl FnOnce() -> T, span: Span) -> R<usize> {
        let limit = self
            .pending_work
            .map(|(pending, limit)| limit.saturating_sub(pending))
            .or_else(|| resources::active_work_budget().map(|budget| budget.remaining()))
            .unwrap_or(usize::MAX);
        let work = super::key_work(&representative, limit, span)?;
        if let Some((pending, _)) = &mut self.pending_work {
            // A speculative column plan may still decline on allocation.
            // Bound its normalization/hash work before doing it, and debit
            // only after every allocation has succeeded.
            *pending = pending
                .checked_add(work)
                .ok_or_else(|| error(span, resources::WORK_LIMIT))?;
        } else {
            resources::charge_native_work(work).map_err(|why| error(span, why))?;
        }
        // The shared key walker bounds recursive depth, and every unique
        // allocated hash payload is admitted against currently live memory.
        // Do not charge cumulative visits against a fixed row surrogate.
        let available = resources::available_memory();
        let mut key_budget = available.saturating_add(size_of::<Key>());
        let key = key_with_budget(&representative, &mut key_budget, 0).ok_or_else(|| {
            error(
                span,
                "group key exceeds supported hash complexity or tracked memory limit",
            )
        })?;
        let extra = available.saturating_sub(key_budget);
        if let Some(&position) = self.index.get(&key) {
            return Ok(position);
        }
        if extra != 0 {
            self.memory
                .push(resources::reserve(extra).map_err(|why| error(span, why))?);
        }
        self.grow_index(span)?;
        let position = self.entries.items.len();
        self.entries.push((representative, new()), span)?;
        self.index.insert(key, position);
        Ok(position)
    }

    fn into_entries(self) -> Tracked<(V, T)> {
        self.entries
    }
}

type Groups = Tracked<(V, GroupRows)>;

enum GroupRows {
    Values(Tracked<V>),
    View(V),
}

impl GroupRows {
    fn wrap(self, schema: Option<Rc<TableSchema>>) -> V {
        match (self, schema) {
            (Self::Values(values), Some(schema)) => {
                Table::from_rows_tracked(values.items, schema, values.memory)
            }
            (Self::Values(values), None) => {
                V::Sequence(SharedValues::adopt(values.items, values.memory))
            }
            (Self::View(view), _) => view,
        }
    }
}

fn row_groups(eval: &mut Eval<'_>, f: V, rows: &Collection, span: Span) -> R<Groups> {
    let mut groups = Ordered::new();
    for row in rows.iter_tracked(span) {
        let row = row?;
        let key = eval.apply_one(f.clone(), row.clone(), span)?;
        let index = groups.bucket(key, || GroupRows::Values(Tracked::new()), span)?;
        let GroupRows::Values(items) = &mut groups.entries.items[index].1 else {
            unreachable!("ordinary groups retain row values");
        };
        items.push(row, span)?;
    }
    Ok(groups.into_entries())
}

struct Bounds {
    first: usize,
    last: usize,
    len: usize,
}

enum Selection {
    Slice { start: usize, end: usize },
    Gather(Vec<usize>, MemoryReservation),
}

fn column_groups(key: &V, table: &Table, span: Span) -> Option<Groups> {
    let slot = table.projection_slot(key)?;
    // Pure selectors can probe an index or decline before changing work.
    // Ordinary callbacks always remain strict and in source order.
    table_groups(table, span, true, |row| {
        table
            .cell(row, slot)
            .ok_or_else(|| crate::hir_eval::invariant(span, "checked group column cell is absent"))
    })
    .ok()
}

struct TableGrouping {
    groups: Ordered<Bounds>,
    membership: Tracked<usize>,
}

impl TableGrouping {
    fn new(rows: usize, planned: bool, span: Span) -> R<Self> {
        let membership = Tracked::exact(rows, span)?;
        let groups = if planned {
            Ordered::planned(rows)
        } else {
            Ordered::new()
        };
        Ok(Self { groups, membership })
    }

    fn insert(&mut self, key: V, span: Span) -> R<()> {
        let row = self.membership.items.len();
        let index = self.groups.bucket(
            key,
            || Bounds {
                first: row,
                last: row,
                len: 0,
            },
            span,
        )?;
        let bounds = &mut self.groups.entries.items[index].1;
        bounds.last = row;
        bounds.len += 1;
        self.membership.items.push(index);
        Ok(())
    }

    fn finish(self, table: &Table, span: Span) -> R<Groups> {
        let Self { groups, membership } = self;
        let pending_work = groups.pending_work.map(|(work, _)| work).unwrap_or(0);
        let groups = groups.into_entries();
        let mut selections = Tracked::exact(groups.items.len(), span)?;
        for (_, bounds) in &groups.items {
            let end = bounds.last + 1;
            selections.items.push(if end - bounds.first == bounds.len {
                Selection::Slice {
                    start: bounds.first,
                    end,
                }
            } else {
                let memory =
                    resources::reserve_for::<usize>(bounds.len).map_err(|why| error(span, why))?;
                let mut indices = Vec::new();
                indices
                    .try_reserve_exact(bounds.len)
                    .map_err(|_| error(span, "grouping allocation exceeded host resources"))?;
                Selection::Gather(indices, memory)
            });
        }
        for (row, index) in membership.items.into_iter().enumerate() {
            if let Selection::Gather(indices, _) = &mut selections.items[index] {
                indices.push(row);
            }
        }
        drop(membership.memory);
        let mut results = Tracked::exact(groups.items.len(), span)?;
        for ((key, _), selection) in groups.items.into_iter().zip(selections.items) {
            let view = match selection {
                Selection::Slice { start, end } => table.sliced(start, end),
                Selection::Gather(indices, memory) => table.gather(indices, memory, span)?,
            };
            results.items.push((key, GroupRows::View(view)));
        }
        resources::charge_native_work(pending_work).map_err(|why| error(span, why))?;
        Ok(results)
    }
}

fn table_groups(
    table: &Table,
    span: Span,
    planned: bool,
    mut key: impl FnMut(usize) -> R<V>,
) -> R<Groups> {
    let mut grouping = TableGrouping::new(table.len(), planned, span)?;
    for row in 0..table.len() {
        grouping.insert(key(row)?, span)?;
    }
    grouping.finish(table, span)
}

fn planned_table_groups(eval: &Eval<'_>, key: &V, table: &Table, span: Span) -> R<Option<Groups>> {
    let planned =
        if resources::optimized() && table.columnar() && table.len() <= eval.fuel.remaining() {
            column_groups(key, table, span)
        } else {
            None
        };
    // Speculative cancellation remains fatal if allocation prevents fallback
    // from reaching its first callback.
    cancellation::checkpoint(span)?;
    Ok(planned)
}

fn admit_height(n: usize, span: Span) -> R<()> {
    if n > resources::limits().max_elements {
        return Err(error(span, "grouping exceeds the collection element limit"));
    }
    Ok(())
}

pub(in crate::hir_eval) struct DistinctRows {
    source: Collection,
    seen: Ordered<()>,
    output: Tracked<V>,
    next: usize,
    span: Span,
}

impl DistinctRows {
    pub(in crate::hir_eval) fn new(source: Collection, span: Span) -> R<Self> {
        admit_height(source.len(), span)?;
        Ok(Self {
            source,
            seen: Ordered::new(),
            output: Tracked::new(),
            next: 0,
            span,
        })
    }

    pub(in crate::hir_eval) fn next(&mut self) -> R<Option<V>> {
        if self.next == self.source.len() {
            return Ok(None);
        }
        let item = self
            .source
            .get_tracked(self.next, self.span)?
            .ok_or_else(|| {
                crate::hir_eval::invariant(self.span, "missing checked collection item")
            })?;
        self.next += 1;
        Ok(Some(item))
    }

    pub(in crate::hir_eval) fn accept(&mut self, row: V, key: V) -> R<()> {
        let count = self.seen.entries.items.len();
        if self.seen.bucket(key, || (), self.span)? == count {
            self.output.push(row, self.span)?;
        }
        Ok(())
    }

    pub(in crate::hir_eval) fn finish(self) -> V {
        GroupRows::Values(self.output).wrap(self.source.schema().cloned())
    }
}

pub(in crate::hir_eval) fn distinct_by(
    eval: &mut Eval<'_>,
    key: V,
    rows: Collection,
    span: Span,
) -> R<V> {
    let mut rows = DistinctRows::new(rows, span)?;
    while let Some(row) = rows.next()? {
        let representative = eval.apply_one(key.clone(), row.clone(), span)?;
        rows.accept(row, representative)?;
    }
    Ok(rows.finish())
}

pub(in crate::hir_eval) fn apply(
    eval: &mut Eval<'_>,
    key: V,
    summarize: Option<V>,
    rows: Collection,
    schema: Option<&Rc<TableSchema>>,
    span: Span,
    keyed: bool,
) -> R<V> {
    admit_height(rows.len(), span)?;
    let source_layout = rows.schema().cloned();
    let planned = match &rows {
        Collection::Table(table) => planned_table_groups(eval, &key, table, span)?,
        Collection::Sequence(_) => {
            cancellation::checkpoint(span)?;
            None
        }
    };
    let groups = if let Some(groups) = planned {
        eval.charge_work(rows.len(), span)?;
        groups
    } else if let Collection::Table(table) = &rows {
        // Generic evaluation still invokes every callback. Keeping logical
        // indices rather than retaining its materialized records preserves
        // checked rows, layout and order without duplicating table payloads.
        table_groups(table, span, false, |row| {
            let value = table.get_tracked(row, span)?.ok_or_else(|| {
                crate::hir_eval::invariant(span, "checked group table row is absent")
            })?;
            eval.apply_one(key.clone(), value, span)
        })?
    } else {
        row_groups(eval, key, &rows, span)?
    };
    if let Some(f) = summarize {
        // Arbitrary summaries are two strict applications after all
        // keys, in first-group order. Do not infer a summary schema
        // from data, even if this input has no groups.
        let schema = layout(schema, span)?;
        let mut out = Tracked::exact(groups.items.len(), span)?;
        for (key, items) in groups.items {
            let row = if keyed {
                let summary = eval.apply_one(f.clone(), items.wrap(source_layout.clone()), span)?;
                V::named_record(SharedValues::try_collect(
                    2,
                    span,
                    [Ok(("key".into(), key)), Ok(("summary".into(), summary))],
                )?)
            } else {
                let partial = eval.apply_one(f.clone(), key, span)?;
                eval.apply_one(partial, items.wrap(source_layout.clone()), span)?
            };
            out.items.push(row);
        }
        Ok(Table::from_rows_tracked(out.items, schema, out.memory))
    } else {
        Ok(V::Dict(SharedValues::try_collect(
            groups.items.len(),
            span,
            groups
                .items
                .into_iter()
                .map(|(key, items)| Ok((key, items.wrap(source_layout.clone())))),
        )?))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir_eval::{
            exact_i128, function, repr, run_with_options, Domain, ResourcePolicy, RuntimeOptions,
        },
        semantic::{self, Mode},
        types::{Prim, Type},
    };

    fn checked(source: &str) -> crate::hir::HirProgram {
        let parsed = crate::parser::parse(source).unwrap();
        semantic::prepare(&parsed, Mode::Script)
            .unwrap()
            .hir()
            .clone()
    }

    #[test]
    fn checked_group_views_retain_representative_and_gather_in_logical_order() {
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let s = Span::default();
        let some = |real| V::Optional(Some(Rc::new(V::Real(real))));
        let record = V::named_record(SharedValues::from([
            (
                "key".into(),
                V::Sequence(SharedValues::from([
                    some(-0.0),
                    V::Optional(None),
                    some(0.0),
                    some(3.0),
                    V::Optional(None),
                ])),
            ),
            (
                "id".into(),
                V::Sequence((1..=5).map(|n| exact_i128(n, Domain::Integer)).collect()),
            ),
        ]));
        let schema = Rc::new(TableSchema::Named(vec![
            ("key".into(), Type::Optional(Box::new(Type::Prim(Prim::R)))),
            ("id".into(), Type::Prim(Prim::Z)),
        ]));
        let Some(Ok(V::Table(table))) = Table::from_column_record(&record, schema.clone(), s)
        else {
            panic!("column table")
        };
        let Ok(V::Table(gathered)) = table.gather(
            vec![0, 4, 2, 1, 3],
            resources::reserve_for::<usize>(5).unwrap(),
            s,
        ) else {
            panic!("selected column table")
        };
        let key = function(crate::hir_eval::Function::Projection("key".into(), None));
        let before = resources::available_memory();
        let groups = column_groups(&key, &gathered, s).unwrap();
        let representatives: Vec<_> = groups.items.iter().map(|(rep, _)| repr(rep)).collect();
        assert_eq!(representatives, ["?1 -0", "?0", "?1 3"]);
        for ((_, items), ids) in groups.items.iter().zip([&[1, 3][..], &[5, 2], &[4]]) {
            let GroupRows::View(V::Table(view)) = items else {
                panic!("expected a checked view")
            };
            assert!(view.columnar());
            assert_eq!(view.schema(), &schema);
            assert_eq!(view.len(), ids.len());
            for (i, id) in ids.iter().enumerate() {
                assert_eq!(repr(&view.cell(i, 1).unwrap()), id.to_string());
            }
        }
        // The result records own their slots and two groups retain gather indices.
        assert_eq!(
            resources::available_memory(),
            before - 4 * size_of::<usize>() - 3 * size_of::<(V, GroupRows)>()
        );
        drop(groups);
        assert_eq!(resources::available_memory(), before);
        // Admit the first key and bucket exactly. The second distinct key
        // then declines during index growth, after the plan has accumulated
        // key work. A failed plan must release its memory and leave the
        // ordinary evaluator's shared work account untouched.
        let first_bucket = 5 * size_of::<usize>()
            + size_of::<Key>()
            + size_of::<(Key, usize)>()
            + size_of::<(V, Bounds)>();
        let tight = resources::reserve(before - first_bucket).unwrap();
        let work = resources::active_work_budget().unwrap();
        let remaining = work.remaining();
        assert!(column_groups(&key, &gathered, s).is_none());
        assert_eq!(work.remaining(), remaining);
        assert_eq!(resources::available_memory(), first_bucket);
        drop(tight);
        assert_eq!(resources::available_memory(), before);
        let tight = resources::reserve(before - 1).unwrap();
        assert!(column_groups(&key, &gathered, s).is_none());
        drop(tight);
        assert_eq!(resources::available_memory(), before);
    }

    #[test]
    fn grouping_and_curried_aggregation_preserve_provenance_under_work_cutoffs() {
        let p = checked(
            r#"
<< "df"
t := #: .{
    key := [1.20d 2d 1.200d 1.2d 2.00d 0.00d],
    id := [10z 20z 30z 40z 50z 60z]
}
selected := rev (?: [1b 1b 1b 0b 1b 1b] t)
summ(k:d,rs:#.{key:d, id:z}) :=
    .{ key := k, count := # rs, items := .id rs, total := +/ .id rs }
!^ =>
    ! print :# (df.agg &.key &summ selected)
    ! print :# (df.agg &.key &summ ([: 0n selected))
    ! print =: &.1 #[ (1z,"a") (2z,"b") (1z,"c") ]
"#,
        );
        let attempt = |optimize, resources| {
            run_with_options(
                &p,
                RuntimeOptions {
                    resources,
                    optimize,
                },
            )
            .map(|out| out.stdout)
            .map_err(|err| (err.structured().unwrap().primary, err.message))
        };
        let default = ResourcePolicy::default();
        let oracle = attempt(false, default).unwrap();
        assert_eq!(
            oracle,
            concat!(
                "[{key := 0.00; count := 1; items := [60]; total := 60} ",
                "{key := 2.00; count := 2; items := [50 20]; total := 70} ",
                "{key := 1.200; count := 2; items := [30 10]; total := 40}]\n",
                "[]\n#{1 : #[(1, a) (1, c)]; 2 : #[(2, b)]}\n",
            )
        );
        for max_work in 1..200 {
            let limits = ResourcePolicy {
                max_work,
                ..default
            };
            assert_eq!(attempt(true, limits), attempt(false, limits), "{limits:?}");
        }
    }
    fn result(
        p: &crate::hir::HirProgram,
        pool: ResourcePolicy,
        optimize: bool,
    ) -> Result<String, String> {
        run_with_options(
            p,
            RuntimeOptions {
                resources: pool,
                optimize,
            },
        )
        .map(|out| out.stdout)
        .map_err(|e| e.message)
    }

    #[test]
    fn grouped_reducers_preserve_order_exact_domains_and_empty_schema() {
        let p = checked(
            r#"
<< "df"
t := rev (#: .{
    key := ["b" "a" "b" "a" "c"],
    x := [1.20d 2.00d 3.20d 4.00d 5.00d],
    y := [2.40d 4.00d 6.40d 8.00d 10.00d],
    flag := [1b 0b 0b 0b 1b]
})
!^ =>
    ct := df.countby &.key t
    ! print (.key ct)
    ! print (.value ct)
    ! print (.value (df.ndistinctby &.key &.flag t))
    ! print (.value (df.sumby &.key &.x t))
    ! print (.value (df.prodby &.key &.x t))
    ! print (.value (df.meanby &.key &.x t))
    ! print (.value (df.medianby &.key &.x t))
    ! print (.value (df.quantileby 0.25q &.key &.x t))
    ! print (.value (df.varby &.key &.x t))
    ! print (.value (df.sdby &.key &.x t))
    ! print (.value (df.minby &.key &.x t))
    ! print (.value (df.maxby &.key &.x t))
    ! print (.value (df.firstby &.key &.x t))
    ! print (.value (df.lastby &.key &.x t))
    ! print (.value (df.allby &.key &.flag t))
    ! print (.value (df.anyby &.key &.flag t))
    ! print (.value (df.covby &.key &.x &.y t))
    ! print (.value (df.corby &.key &.x &.y t))
    ! print (.value (df.meanby &.key &.x ([: 0n t)))
"#,
        );
        let resources = ResourcePolicy::default();
        let oracle = result(&p, resources, false).unwrap();
        assert_eq!(
            oracle,
            concat!(
                "[c a b]
[1 2 2]
[1 1 2]
[5.00 6.00 4.40]
[5.00 8.0000 3.8400]
",
                "[?1 5 ?1 3 ?1 11/5]
[?1 5 ?1 3 ?1 11/5]
[?1 5 ?1 5/2 ?1 17/10]
",
                "[?1 0 ?1 1 ?1 1]
[?1 0 ?1 1 ?1 1]
[5.00 2.00 1.20]
[5.00 4.00 3.20]
",
                "[5.00 4.00 3.20]
[5.00 2.00 1.20]
[1b 0b 0b]
[1b 0b 1b]
",
                "[?1 0 ?1 2 ?1 2]
[?0 ?1 1 ?1 1]
[]
",
            )
        );
        assert_eq!(result(&p, resources, true).unwrap(), oracle);
    }

    #[test]
    fn grouped_values_are_eager_and_pair_callbacks_remain_in_row_order() {
        let fold = checked(
            r#"
<< "df"
row :: { key:z, id:z, x:r }
t := #: [row { key:=0, id:=1, x:=1.7976931348623157e308r }
        row { key:=0, id:=2, x:=1.7976931348623157e308r }
        row { key:=0, id:=3, x:=1r }]
value(r:row):r := (? =>
    = .id r 3 : / 1r 0r
    _: .x r
)
!^ =>
    ! print (df.sumby &.key &value t)
"#,
        );
        let pair = checked(
            r#"
<< "df"
<< math
row :: { key:z, id:z, x:r }
t := #: [row { key:=0, id:=1, x:=1r } row { key:=0, id:=2, x:=2r }]
a(r:row):r := (? =>
    = .id r 2 : math.sqrt -1r
    _ : .x r
)
b(r:row):r := (? =>
    = .id r 1 : / 1r 0r
    _ : .x r
)
!^ =>
    ! print (df.covby &.key &a &b t)
"#,
        );
        let resources = ResourcePolicy::default();
        for p in [&fold, &pair] {
            let baseline = result(p, resources, false).unwrap_err();
            assert!(baseline.contains("division by zero"), "{baseline:?}");
            assert_eq!(result(p, resources, true).unwrap_err(), baseline);
        }
    }

    #[test]
    fn checked_groups_are_no_longer_limited_to_8192_rows() {
        let p = checked(
            r#"
<< "df"
t := #: .{ k := % (.. 1 10000) 4 }
!^ =>
    ! print (.value (df.countby &.k t))
    ! print (# (=: &.k t))
"#,
        );
        for optimize in [false, true] {
            assert_eq!(
                result(&p, ResourcePolicy::default(), optimize).unwrap(),
                "[2500 2500 2500 2500]\n4\n",
            );
        }
    }
}
