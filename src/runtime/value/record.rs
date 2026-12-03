//! Ordered record layouts and packed record values. Cache slots hold only
//! weak identity; leases belong to the live storage, never to the cache.
use super::V;
use crate::hir::Span;
use crate::hir_eval::{error, resources, R};
use resources::{MemoryReservation, SharedValues, ValueBuilder};
use std::{
    cell::RefCell,
    hash::{DefaultHasher, Hash, Hasher},
    rc::{Rc, Weak},
};

const CACHE_SLOTS: usize = 32;

struct Labels {
    fields: Vec<Box<str>>,
    _memory: MemoryReservation,
}

struct CacheSlot {
    hash: u64,
    fields: Weak<Labels>,
}

struct LayoutCache {
    active: bool,
    slots: [Option<CacheSlot>; CACHE_SLOTS],
}
impl LayoutCache {
    const fn new(active: bool) -> Self {
        Self {
            active,
            slots: [const { None }; CACHE_SLOTS],
        }
    }
}

thread_local! {
    static CACHE: RefCell<LayoutCache> = const { RefCell::new(LayoutCache::new(false)) };
}

/// Nested host evaluations cannot share leases from an outer execution.
pub(in crate::hir_eval) struct RecordLayoutScope(LayoutCache);

impl RecordLayoutScope {
    pub(in crate::hir_eval) fn enter() -> Self {
        Self(CACHE.replace(LayoutCache::new(true)))
    }
}

impl Drop for RecordLayoutScope {
    fn drop(&mut self) {
        CACHE.replace(std::mem::replace(&mut self.0, LayoutCache::new(false)));
    }
}

/// Native producers retaining custom leases can still use named backing.
/// Both representations expose exactly the same ordered field view.
#[derive(Clone)]
pub(in crate::hir_eval) struct Record(Storage);

#[derive(Clone)]
enum Storage {
    Packed {
        labels: Rc<Labels>,
        cells: SharedValues<V>,
    },
    Named(SharedValues<(Box<str>, V)>),
}

/// A record under ordered construction. Both backing leases are live before
/// the first field runs; only a complete record can transfer them to a value.
pub(in crate::hir_eval) struct RecordBuilder {
    cells: ValueBuilder<V>,
    layout: Rc<Labels>,
}

impl RecordBuilder {
    pub(in crate::hir_eval) fn begin<'a, E>(
        n: usize,
        labels: impl Iterator<Item = &'a str> + Clone,
        failure: impl Fn(&'static str) -> E,
    ) -> Result<Self, E> {
        let layout = intern(n, labels, &failure)?;
        let cells = ValueBuilder::try_slots(n).map_err(failure)?;
        Ok(Self { cells, layout })
    }

    pub(in crate::hir_eval) fn push<E>(
        &mut self,
        input: Result<V, E>,
        failure: impl FnOnce(&'static str) -> E,
    ) -> Result<(), E> {
        self.cells.push(input, failure)
    }

    pub(in crate::hir_eval) fn finish<E>(
        self,
        failure: impl FnOnce(&'static str) -> E,
    ) -> Result<Record, E> {
        let cells = self.cells.finish().map_err(failure)?;
        Ok(Record(Storage::Packed {
            labels: self.layout,
            cells,
        }))
    }
}

impl Record {
    /// Both layouts and slots are admitted before any field initializer.
    pub(in crate::hir_eval) fn pack<'a, E>(
        n: usize,
        labels: impl Iterator<Item = &'a str> + Clone,
        inputs: impl IntoIterator<Item = Result<V, E>>,
        failure: impl Fn(&'static str) -> E,
    ) -> Result<Self, E> {
        let mut builder = RecordBuilder::begin(n, labels, &failure)?;
        for input in inputs {
            builder.push(input, &failure)?;
        }
        builder.finish(failure)
    }

    pub(in crate::hir_eval) fn pack_at<'a>(
        n: usize,
        labels: impl Iterator<Item = &'a str> + Clone,
        span: Span,
        inputs: impl IntoIterator<Item = R<V>>,
    ) -> R<Self> {
        Self::pack(n, labels, inputs, |why| error(span, why))
    }

    pub(in crate::hir_eval) fn len(&self) -> usize {
        match &self.0 {
            Storage::Packed { cells, .. } => cells.len(),
            Storage::Named(fields) => fields.len(),
        }
    }

    pub(in crate::hir_eval) fn get(&self, i: usize) -> Option<(&str, &V)> {
        match &self.0 {
            Storage::Packed { labels, cells } => {
                labels.fields.get(i).map(Box::as_ref).zip(cells.get(i))
            }
            Storage::Named(fields) => fields.get(i).map(|(k, v)| (k.as_ref(), v)),
        }
    }

    pub(in crate::hir_eval) fn field(&self, label: &str) -> Option<&V> {
        match &self.0 {
            Storage::Packed { labels, cells } => labels
                .fields
                .iter()
                .position(|k| k.as_ref() == label)
                .and_then(|i| cells.get(i)),
            Storage::Named(fields) => fields
                .iter()
                .find_map(|(k, v)| (k.as_ref() == label).then_some(v)),
        }
    }

    pub(in crate::hir_eval) fn iter(
        &self,
    ) -> impl ExactSizeIterator<Item = (&str, &V)> + DoubleEndedIterator + Clone + '_ {
        (0..self.len()).map(|i| self.get(i).expect("validated record slot"))
    }
}

impl From<SharedValues<(Box<str>, V)>> for Record {
    fn from(fields: SharedValues<(Box<str>, V)>) -> Self {
        Self(Storage::Named(fields))
    }
}
impl From<Vec<(Box<str>, V)>> for Record {
    fn from(fields: Vec<(Box<str>, V)>) -> Self {
        SharedValues::from(fields).into()
    }
}
impl<const N: usize> From<[(Box<str>, V); N]> for Record {
    fn from(fields: [(Box<str>, V); N]) -> Self {
        SharedValues::from(fields).into()
    }
}
impl FromIterator<(Box<str>, V)> for Record {
    fn from_iter<I: IntoIterator<Item = (Box<str>, V)>>(fields: I) -> Self {
        fields.into_iter().collect::<SharedValues<_>>().into()
    }
}

fn intern<'a, E>(
    n: usize,
    labels: impl Iterator<Item = &'a str> + Clone,
    failure: impl Fn(&'static str) -> E,
) -> Result<Rc<Labels>, E> {
    let mut hasher = DefaultHasher::new();
    n.hash(&mut hasher);
    for label in labels.clone() {
        label.hash(&mut hasher);
    }
    let hash = hasher.finish();
    let slot = (hash % CACHE_SLOTS as u64) as usize;
    let existing = CACHE.with_borrow(|cache| {
        cache.slots[slot]
            .as_ref()
            .filter(|entry| entry.hash == hash)?
            .fields
            .upgrade()
            .filter(|layout| {
                layout.fields.len() == n && labels.clone().eq(layout.fields.iter().map(Box::as_ref))
            })
    });
    if let Some(layout) = existing {
        return Ok(layout);
    }
    let bytes = n
        .checked_mul(size_of::<Box<str>>())
        .and_then(|slots| {
            labels
                .clone()
                .try_fold(slots, |n, label| n.checked_add(label.len()))
        })
        .ok_or_else(|| failure("record allocation exceeds addressable size"))?;
    let memory = resources::reserve(bytes).map_err(&failure)?;
    let mut fields = Vec::new();
    fields
        .try_reserve_exact(n)
        .map_err(|_| failure("runtime value allocation failed"))?;
    for label in labels {
        if fields.len() == n {
            return Err(failure("checked record label count exceeded allocation"));
        }
        fields.push(Box::from(label));
    }
    if fields.len() != n {
        return Err(failure(
            "checked record label count differs from allocation",
        ));
    }
    let layout = Rc::new(Labels {
        fields,
        _memory: memory,
    });
    CACHE.with_borrow_mut(|cache| {
        if cache.active {
            cache.slots[slot] = Some(CacheSlot {
                hash,
                fields: Rc::downgrade(&layout),
            });
        }
    });
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::resources::{
        available_memory, enter_measured, ResourcePolicy, RuntimeOptions,
    };

    fn pack<const N: usize>(labels: [&str; N]) -> Record {
        Record::pack(
            N,
            labels.into_iter(),
            (0..N).map(|_| Ok::<_, &str>(V::Unit)),
            |why| why,
        )
        .unwrap()
    }

    fn labels(record: &Record) -> &Rc<Labels> {
        let Storage::Packed { labels, .. } = &record.0 else {
            panic!("expected packed record")
        };
        labels
    }

    #[test]
    fn retained_rows_share_layout_but_never_the_value_cells() {
        let _ledger = enter_measured(RuntimeOptions::default(), true).unwrap();
        let _scope = RecordLayoutScope::enter();
        let start = available_memory();
        let base = pack(["first", "second"]);
        let labels_bytes = 2 * size_of::<Box<str>>() + "firstsecond".len();
        let row_bytes = 2 * size_of::<V>();
        assert_eq!(available_memory(), start - labels_bytes - row_bytes);
        let second = pack(["first", "second"]);
        assert!(Rc::ptr_eq(labels(&base), labels(&second)));
        assert_eq!(available_memory(), start - labels_bytes - 2 * row_bytes);
        let reordered = pack(["second", "first"]);
        assert!(!Rc::ptr_eq(labels(&base), labels(&reordered)));
        drop(reordered);
        let alias = second.clone();
        drop((second, base));
        assert_eq!(available_memory(), start - labels_bytes - row_bytes);
        drop(alias);
        assert_eq!(available_memory(), start);
        assert!(
            size_of::<V>() <= 48,
            "packed records enlarged all value slots"
        );
    }

    #[test]
    fn nested_execution_never_borrows_the_outer_layout_lease() {
        let _ledger = enter_measured(RuntimeOptions::default(), true).unwrap();
        let _scope = RecordLayoutScope::enter();
        let outer = pack(["field"]);
        {
            let _inner_ledger = enter_measured(RuntimeOptions::default(), true).unwrap();
            let _inner_scope = RecordLayoutScope::enter();
            let inner = pack(["field"]);
            assert!(!Rc::ptr_eq(labels(&outer), labels(&inner)));
        }
        let after = pack(["field"]);
        assert!(Rc::ptr_eq(labels(&outer), labels(&after)));
    }

    #[test]
    fn staged_record_never_publishes_a_partial_layout() {
        let _ledger = enter_measured(RuntimeOptions::default(), true).unwrap();
        let _scope = RecordLayoutScope::enter();
        let start = available_memory();
        let mut builder = RecordBuilder::begin(2, ["second", "first"].into_iter(), |why| why)
            .unwrap_or_else(|why| panic!("{why}"));
        builder.push(Ok(V::Bool(false)), |why| why).unwrap();
        assert_eq!(
            builder.finish(|why| why).err(),
            Some("checked value count differs from allocation")
        );
        assert_eq!(available_memory(), start);

        let mut builder = RecordBuilder::begin(2, ["second", "first"].into_iter(), |why| why)
            .unwrap_or_else(|why| panic!("{why}"));
        builder.push(Ok(V::Bool(false)), |why| why).unwrap();
        builder.push(Ok(V::Bool(true)), |why| why).unwrap();
        let row = builder
            .finish(|why| why)
            .unwrap_or_else(|why| panic!("{why}"));
        assert!(matches!(row.get(0), Some(("second", V::Bool(false)))));
        assert!(matches!(row.get(1), Some(("first", V::Bool(true)))));
        drop(row);
        assert_eq!(available_memory(), start);
    }

    #[test]
    fn reserve_both_backings_before_visiting_fields_and_release_on_failure() {
        let bytes = size_of::<Box<str>>() + "field".len() + size_of::<V>();
        let _ledger = enter_measured(
            RuntimeOptions {
                resources: ResourcePolicy {
                    max_memory: bytes - 1,
                    ..ResourcePolicy::default()
                },
                ..RuntimeOptions::default()
            },
            true,
        )
        .unwrap();
        let _scope = RecordLayoutScope::enter();
        let result = Record::pack(
            1,
            ["field"].into_iter(),
            std::iter::once_with(|| panic!("field initializer ran before allocation admission")),
            |why| why,
        );
        assert!(matches!(result, Err(resources::TRACKED_MEMORY_LIMIT)));
        assert_eq!(available_memory(), bytes - 1);
    }
}
