//! Immutable sequence-like backing storage. Admitted constructions reserve
//! before allocating; aliases retain the same backing and lease. Migration of
//! infallible native producers is incremental: From/FromIterator construct
//! as-yet uninstrumented buffers, never silently ignoring a failed admission.
use super::{reserve_for, MemoryReservation, TrackedVec};
use crate::hir::Span;
use crate::hir_eval::{error, NumericResult, R};
use std::{cell::OnceCell, ops::Deref, rc::Rc};

pub(in crate::hir_eval) struct SharedValues<T> {
    backing: Rc<Payload<T>>,
    start: usize,
}
struct Payload<T> {
    cells: Vec<T>,
    memory: OnceCell<Leases>,
}
enum Leases {
    Slots { _lease: MemoryReservation },
    NamesAndSlots { _lease: MemoryReservation },
    Adopted { _leases: Vec<MemoryReservation> },
}
/// An in-progress immutable value buffer, with the complete payload
/// reserved before any child is evaluated. Finishing transfers that lease;
/// dropping an incomplete builder releases it with its initialized prefix.
pub(in crate::hir_eval) struct ValueBuilder<T> {
    cells: Vec<T>,
    leases: Leases,
    width: usize,
}

impl<T> ValueBuilder<T> {
    pub(in crate::hir_eval) fn try_slots(width: usize) -> NumericResult<Self> {
        let lease = reserve_for::<T>(width)?;
        Self::reserved(width, Leases::Slots { _lease: lease })
    }

    fn reserved(width: usize, leases: Leases) -> NumericResult<Self> {
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(width)
            .map_err(|_| "runtime value allocation failed")?;
        Ok(Self {
            cells,
            leases,
            width,
        })
    }

    pub(in crate::hir_eval) fn push<E>(
        &mut self,
        input: Result<T, E>,
        error: impl FnOnce(&'static str) -> E,
    ) -> Result<(), E> {
        if self.cells.len() == self.width {
            return Err(error("checked value count exceeded allocation"));
        }
        self.cells.push(input?);
        Ok(())
    }

    pub(in crate::hir_eval) fn finish(self) -> NumericResult<SharedValues<T>> {
        if self.cells.len() != self.width {
            return Err("checked value count differs from allocation");
        }
        Ok(SharedValues::owned(self.cells, self.leases.into()))
    }
}

impl<T> Clone for SharedValues<T> {
    fn clone(&self) -> Self {
        Self {
            backing: self.share_backing(),
            start: self.start,
        }
    }
}
impl<T> SharedValues<T> {
    fn share_backing(&self) -> Rc<Payload<T>> {
        if super::PROFILE_ALLOCATIONS.get() {
            self.record_shared_alias();
        }
        Rc::clone(&self.backing)
    }

    #[cold]
    fn record_shared_alias(&self) {
        match self.backing.memory.get() {
            Some(Leases::Slots { _lease } | Leases::NamesAndSlots { _lease }) => {
                _lease.record_shared_alias();
            }
            // A grouped backing can contain multiple leases; count at most
            // one increment and attribute it to its first positive lease.
            Some(Leases::Adopted { _leases }) => {
                if let Some(lease) = _leases
                    .iter()
                    .find(|lease| lease.reservation.as_ref().is_some_and(|(_, n)| *n > 0))
                {
                    lease.record_shared_alias();
                }
            }
            None => {}
        }
    }

    /// Freeze a growable buffer without moving its elements or reserving its
    /// slots again. The reservation follows the last alias of this backing.
    pub(in crate::hir_eval) fn from_tracked(values: TrackedVec<T>) -> Self {
        let (items, memory) = values.into_parts();
        Self::adopt_slots(items, memory)
    }

    /// Finish a builder which already reserved its entire slot capacity.
    /// Unlike arbitrary grouped leases, this is eligible for bounded views.
    pub(in crate::hir_eval) fn adopt_slots(items: Vec<T>, memory: MemoryReservation) -> Self {
        debug_assert!(memory
            .reservation
            .as_ref()
            .is_none_or(|(_, bytes)| size_of::<T>().saturating_mul(items.capacity()) <= *bytes));
        Self::owned(items, Leases::Slots { _lease: memory }.into())
    }

    /// Transfer pre-admitted relational buffer/payload reservations with their
    /// storage. Extracting the row sequence must not orphan its memory charge.
    pub(in crate::hir_eval) fn adopt(cells: Vec<T>, leases: Vec<MemoryReservation>) -> Self {
        Self::owned(cells, Leases::Adopted { _leases: leases }.into())
    }
    fn owned(cells: Vec<T>, memory: OnceCell<Leases>) -> Self {
        Self {
            backing: Rc::new(Payload { cells, memory }),
            start: 0,
        }
    }

    /// Share a slot-only, admitted backing while the suffix occupies at least
    /// half its capacity. Successive views refer to the same backing directly.
    /// The caller must identify prefix values safe to keep as hidden slots
    /// (no owned heap payloads that would outlive their logical removal).
    pub(in crate::hir_eval) fn suffix_view(
        &self,
        skip: usize,
        retainable: impl FnMut(&T) -> bool,
    ) -> Option<Self> {
        let remaining = self.len().checked_sub(skip)?;
        if remaining == 0
            || remaining < self.backing.cells.capacity().div_ceil(2)
            || !matches!(self.backing.memory.get(), Some(Leases::Slots { .. }))
            || !self[..skip].iter().all(retainable)
        {
            return None;
        }
        Some(Self {
            backing: self.share_backing(),
            start: self.start + skip,
        })
    }

    pub(in crate::hir_eval) fn has_hidden_prefix(&self) -> bool {
        self.start != 0
    }

    /// Attach a lease to a previously uninstrumented source at its first
    /// instrumented consumer. Instrumented aliases never reserve again.
    pub(in crate::hir_eval) fn track(&self) -> NumericResult<()> {
        if self.backing.memory.get().is_none() {
            let lease = reserve_for::<T>(self.backing.cells.capacity())?;
            self.backing
                .memory
                .set(Leases::Slots { _lease: lease })
                .unwrap_or_else(|_| unreachable!("single-threaded admission"));
        }
        Ok(())
    }
    pub(in crate::hir_eval) fn try_collect(
        n: usize,
        span: Span,
        inputs: impl IntoIterator<Item = R<T>>,
    ) -> R<Self> {
        Self::try_build(n, inputs, |why| error(span, why))
    }
    /// Copy an existing slice with the same preflight as a checked build,
    /// without adapting already available values into a fallible iterator.
    pub(in crate::hir_eval) fn try_clone_slice(cells: &[T], span: Span) -> R<Self>
    where
        T: Clone,
    {
        let lease = reserve_for::<T>(cells.len()).map_err(|why| error(span, why))?;
        let mut copy = Vec::new();
        copy.try_reserve_exact(cells.len())
            .map_err(|_| error(span, "runtime value allocation failed"))?;
        copy.extend_from_slice(cells);
        Ok(Self::owned(copy, Leases::Slots { _lease: lease }.into()))
    }

    /// Record extraction copies names as well as slots: reserve their known
    /// UTF-8 payload before constructing the row, for the same lifetime.
    pub(in crate::hir_eval) fn try_named(
        n: usize,
        names: impl Iterator<Item = usize>,
        span: Span,
        inputs: impl IntoIterator<Item = R<T>>,
    ) -> R<Self> {
        Self::try_build_named(n, names, inputs, |why| error(span, why))
    }
    pub(in crate::hir_eval) fn try_build_named<E>(
        n: usize,
        mut names: impl Iterator<Item = usize>,
        inputs: impl IntoIterator<Item = Result<T, E>>,
        error: impl Fn(&'static str) -> E,
    ) -> Result<Self, E> {
        let bytes = n
            .checked_mul(size_of::<T>())
            .and_then(|slots| names.try_fold(slots, |acc, len| acc.checked_add(len)))
            .ok_or_else(|| error("record allocation exceeds addressable size"))?;
        let lease = super::reserve(bytes).map_err(&error)?;
        Self::collect_reserved(n, inputs, Leases::NamesAndSlots { _lease: lease }, error)
    }
    pub(in crate::hir_eval) fn try_build<E>(
        n: usize,
        inputs: impl IntoIterator<Item = Result<T, E>>,
        error: impl Fn(&'static str) -> E,
    ) -> Result<Self, E> {
        let builder = ValueBuilder::try_slots(n).map_err(&error)?;
        Self::collect_started(builder, inputs, error)
    }
    pub(in crate::hir_eval) fn try_build_with_slots<E>(
        n: usize,
        inputs: impl IntoIterator<Item = Result<T, E>>,
        lease: MemoryReservation,
        error: impl Fn(&'static str) -> E,
    ) -> Result<Self, E> {
        debug_assert!(lease
            .reservation
            .as_ref()
            .is_none_or(|(_, bytes)| size_of::<T>().saturating_mul(n) <= *bytes));
        Self::collect_reserved(n, inputs, Leases::Slots { _lease: lease }, error)
    }
    fn collect_reserved<E>(
        n: usize,
        inputs: impl IntoIterator<Item = Result<T, E>>,
        leases: Leases,
        error: impl Fn(&'static str) -> E,
    ) -> Result<Self, E> {
        let builder = ValueBuilder::reserved(n, leases).map_err(&error)?;
        Self::collect_started(builder, inputs, error)
    }

    fn collect_started<E>(
        mut builder: ValueBuilder<T>,
        inputs: impl IntoIterator<Item = Result<T, E>>,
        error: impl Fn(&'static str) -> E,
    ) -> Result<Self, E> {
        for value in inputs {
            builder.push(value, &error)?;
        }
        builder.finish().map_err(error)
    }
    #[cfg(test)]
    pub(in crate::hir_eval) fn ptr_eq(a: &Self, b: &Self) -> bool {
        Rc::ptr_eq(&a.backing, &b.backing)
    }
}
impl<T> From<Vec<T>> for SharedValues<T> {
    fn from(cells: Vec<T>) -> Self {
        Self::owned(cells, OnceCell::new())
    }
}
impl<T, const N: usize> From<[T; N]> for SharedValues<T> {
    fn from(cells: [T; N]) -> Self {
        Vec::from(cells).into()
    }
}
impl<T: Clone> From<&[T]> for SharedValues<T> {
    fn from(cells: &[T]) -> Self {
        cells.to_vec().into()
    }
}
impl<T> FromIterator<T> for SharedValues<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        Vec::from_iter(items).into()
    }
}
impl<T> Deref for SharedValues<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.backing.cells[self.start..]
    }
}
impl<T> AsRef<[T]> for SharedValues<T> {
    fn as_ref(&self) -> &[T] {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::resources::{
        available_memory, enter_measured, ResourcePolicy, RuntimeOptions,
    };

    fn scoped(bytes: usize) -> super::super::Scope {
        enter_measured(
            RuntimeOptions {
                resources: ResourcePolicy {
                    max_memory: bytes,
                    ..Default::default()
                },
                ..Default::default()
            },
            true,
        )
        .unwrap()
    }

    #[test]
    fn alias_admission_is_once_per_owned_backing_not_once_per_view() {
        let scope = scoped(24);
        let values = SharedValues::try_build(3, [Ok(1u64), Ok(2), Ok(3)], |why| why).unwrap();
        let other = values.clone();
        values.track().unwrap();
        other.track().unwrap();
        assert!(SharedValues::ptr_eq(&other, &values));
        assert_eq!(scope.tracked_memory(), (24, 24));
        drop(values);
        assert_eq!(available_memory(), 0);
        drop(other);
        assert_eq!(available_memory(), 24);
    }

    #[test]
    fn profiling_counts_actual_tracked_backing_aliases_once_each() {
        let scope = super::super::enter_profiled(RuntimeOptions::default()).unwrap();
        let values: SharedValues<u64> = vec![1, 2, 3].into();
        let untracked = values.clone();
        assert_eq!(scope.allocation_events().tracked_shared_aliases, 0);
        values.track().unwrap();
        let clone = values.clone();
        let view = values.suffix_view(1, |_| true).unwrap();
        assert_eq!(scope.allocation_events().tracked_shared_aliases, 2);
        assert_eq!(scope.allocation_events().reservation_acquires, 1);
        drop((values, clone, view));
        assert_eq!(scope.tracked_live_bytes(), 24);
        assert_eq!(scope.allocation_events().reservation_releases, 0);
        drop(untracked);
        assert_eq!(scope.tracked_live_bytes(), 0);
        assert_eq!(scope.allocation_events().reservation_releases, 1);
        assert_eq!(scope.allocation_events().released_bytes, 24);
    }

    #[test]
    fn suffix_views_share_one_lease_and_cannot_keep_an_oversized_backing() {
        let _scope = scoped(64);
        let values = SharedValues::try_build(8, (0u64..8).map(Ok), |why| why).unwrap();
        let first = values.suffix_view(1, |_| true).unwrap();
        let half = first.suffix_view(3, |_| true).unwrap();
        assert_eq!(&*first, &[1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(&*half, &[4, 5, 6, 7]);
        assert!(SharedValues::ptr_eq(&half, &values));
        assert!(half.suffix_view(1, |_| true).is_none());
        assert!(first.suffix_view(first.len(), |_| true).is_none());
        assert!(first.suffix_view(1, |&v| v != 1).is_none());
        half.track().unwrap();
        drop(values);
        drop(first);
        assert_eq!(available_memory(), 0);
        drop(half);
        assert_eq!(available_memory(), 64);
        assert!(SharedValues::from([0u64, 1])
            .suffix_view(1, |_| true)
            .is_none());
        let adopted =
            SharedValues::adopt(vec![0u64, 1], vec![super::reserve_for::<u64>(8).unwrap()]);
        assert!(adopted.suffix_view(1, |_| true).is_none());
    }

    #[test]
    fn freezing_a_growing_buffer_transfers_the_reservation() {
        let _scope = scoped(32);
        let mut builder = TrackedVec::new();
        for value in 0u64..3 {
            builder.try_push(value).unwrap();
        }
        assert_eq!(available_memory(), 0);
        let values = SharedValues::from_tracked(builder);
        let alias = values.clone();
        values.track().unwrap();
        drop(values);
        assert_eq!(available_memory(), 0);
        assert_eq!(&*alias, &[0, 1, 2]);
        drop(alias);
        assert_eq!(available_memory(), 32);
    }

    #[test]
    fn rejection_precedes_traversal_and_element_failure_releases_the_lease() {
        use std::cell::Cell;
        let _scope = scoped(8);
        let visited = Cell::new(0);
        let iter = (0..2).map(|_| {
            visited.set(visited.get() + 1);
            Ok(0u64)
        });
        assert!(SharedValues::try_build(2, iter, |why| why).is_err());
        assert_eq!(visited.get(), 0);
        assert_eq!(available_memory(), 8);
        let result = SharedValues::try_build(1, [Err::<u64, _>("element failure")], |why| why);
        assert_eq!(result.err(), Some("element failure"));
        assert_eq!(available_memory(), 8);
        assert!(SharedValues::<u64>::try_build(usize::MAX, [], |why| why).is_err());
    }

    #[test]
    fn resumable_nested_slots_share_and_release_the_same_preflight_lease() {
        let _scope = scoped(24);
        let mut outer = ValueBuilder::<u64>::try_slots(2).unwrap();
        assert_eq!(available_memory(), 8);
        assert!(ValueBuilder::<u64>::try_slots(2).is_err());
        assert_eq!(available_memory(), 8);
        {
            let mut partial = ValueBuilder::<u64>::try_slots(1).unwrap();
            assert_eq!(available_memory(), 0);
            assert_eq!(
                partial.push(Err("child failed"), |why| why),
                Err("child failed")
            );
        }
        assert_eq!(available_memory(), 8);
        outer.push(Ok(10), |why| why).unwrap();
        outer.push(Ok(20), |why| why).unwrap();
        assert_eq!(available_memory(), 8);
        let result = outer.finish().unwrap();
        let alias = result.clone();
        drop(result);
        assert_eq!(available_memory(), 8);
        assert_eq!(&*alias, &[10, 20]);
        drop(alias);
        assert_eq!(available_memory(), 24);
    }

    #[test]
    fn source_literals_keep_their_lease_and_aliasing_does_not_copy() {
        let literal = ["1n"; 48].join(" ");
        // The two lexical bindings also own accounted root map slots.
        let memory = 48 * size_of::<crate::hir_eval::V>() + 512;
        for optimize in [false, true] {
            let options = RuntimeOptions {
                resources: ResourcePolicy {
                    max_memory: memory,
                    ..Default::default()
                },
                optimize,
            };
            let alias = format!("xs := [{literal}]\nys := xs\n");
            crate::run_source_with_options(&alias, options).unwrap();
            let two = format!("xs := [{literal}]\nys := [{literal}]\n");
            let err = crate::run_source_with_options(&two, options).unwrap_err();
            assert!(err.message.contains("tracked runtime memory"), "{err}");
        }
    }

    #[test]
    fn legacy_aliases_attach_only_one_lease_even_if_borrowed_twice() {
        let _scope = scoped(16);
        let values: SharedValues<u64> = vec![1, 2].into();
        let other = values.clone();
        other.track().unwrap();
        values.track().unwrap();
        drop(other);
        assert_eq!(available_memory(), 0);
        drop(values);
        assert_eq!(available_memory(), 16);
    }
}
