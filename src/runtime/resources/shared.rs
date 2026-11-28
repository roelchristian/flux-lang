//! Immutable sequence-like backing storage. Admitted constructions reserve
//! before allocating; aliases retain the same backing and lease. Migration of
//! infallible native producers is incremental: From/FromIterator construct
//! as-yet uninstrumented buffers, never silently ignoring a failed admission.
use super::{reserve_for, MemoryReservation};
use crate::hir::Span;
use crate::hir_eval::{error, NumericResult, R};
use std::{cell::OnceCell, ops::Deref, rc::Rc};

pub(in crate::hir_eval) struct SharedValues<T>(Rc<Payload<T>>);
struct Payload<T> {
    cells: Vec<T>,
    memory: OnceCell<Leases>,
}
enum Leases {
    One { _lease: MemoryReservation },
    Adopted { _leases: Vec<MemoryReservation> },
}
impl<T> Clone for SharedValues<T> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}
impl<T> SharedValues<T> {
    fn with_lease(cells: Vec<T>, memory: MemoryReservation) -> Self {
        Self(Rc::new(Payload {
            cells,
            memory: Leases::One { _lease: memory }.into(),
        }))
    }

    /// Transfer pre-admitted relational buffer/payload reservations with their
    /// storage. Extracting the row sequence must not orphan its memory charge.
    pub(in crate::hir_eval) fn adopt(cells: Vec<T>, leases: Vec<MemoryReservation>) -> Self {
        Self(Rc::new(Payload {
            cells,
            memory: Leases::Adopted { _leases: leases }.into(),
        }))
    }
    /// Attach a lease to a previously uninstrumented source at its first
    /// instrumented consumer. Instrumented aliases never reserve again.
    pub(in crate::hir_eval) fn track(&self) -> NumericResult<()> {
        if self.0.memory.get().is_none() {
            let lease = reserve_for::<T>(self.0.cells.capacity())?;
            self.0
                .memory
                .set(Leases::One { _lease: lease })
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
    /// Record extraction copies names as well as slots: reserve their known
    /// UTF-8 payload before constructing the row, for the same lifetime.
    pub(in crate::hir_eval) fn try_named(
        n: usize,
        mut names: impl Iterator<Item = usize>,
        span: Span,
        inputs: impl IntoIterator<Item = R<T>>,
    ) -> R<Self> {
        let bytes = n
            .checked_mul(size_of::<T>())
            .and_then(|slots| names.try_fold(slots, |acc, len| acc.checked_add(len)))
            .ok_or_else(|| error(span, "record allocation exceeds addressable size"))?;
        let lease = super::reserve(bytes).map_err(|why| error(span, why))?;
        Self::collect_reserved(n, inputs, lease, |why| error(span, why))
    }
    pub(in crate::hir_eval) fn try_build<E>(
        n: usize,
        inputs: impl IntoIterator<Item = Result<T, E>>,
        error: impl Fn(&'static str) -> E,
    ) -> Result<Self, E> {
        let lease = reserve_for::<T>(n).map_err(&error)?;
        Self::collect_reserved(n, inputs, lease, error)
    }
    fn collect_reserved<E>(
        n: usize,
        inputs: impl IntoIterator<Item = Result<T, E>>,
        lease: MemoryReservation,
        error: impl Fn(&'static str) -> E,
    ) -> Result<Self, E> {
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(n)
            .map_err(|_| error("runtime value allocation failed"))?;
        for value in inputs {
            if cells.len() == n {
                return Err(error("checked value count exceeded allocation"));
            }
            cells.push(value?);
        }
        if cells.len() != n {
            return Err(error("checked value count differs from allocation"));
        }
        Ok(Self::with_lease(cells, lease))
    }
    #[cfg(test)]
    pub(in crate::hir_eval) fn ptr_eq(a: &Self, b: &Self) -> bool {
        Rc::ptr_eq(&a.0, &b.0)
    }
}
impl<T> From<Vec<T>> for SharedValues<T> {
    fn from(cells: Vec<T>) -> Self {
        Self(Rc::new(Payload {
            cells,
            memory: OnceCell::new(),
        }))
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
        &self.0.cells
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
    fn source_literals_keep_their_lease_and_aliasing_does_not_copy() {
        let literal = ["1n"; 48].join(" ");
        let memory = 48 * size_of::<crate::hir_eval::V>();
        for optimize in [false, true] {
            let options = RuntimeOptions {
                resources: ResourcePolicy {
                    max_memory: memory,
                    ..Default::default()
                },
                optimize,
            };
            let alias = format!("xs := [{literal}]; ys := xs;");
            crate::run_source_with_options(&alias, options).unwrap();
            let two = format!("xs := [{literal}]; ys := [{literal}];");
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
