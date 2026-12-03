//! Alveus ownership prototype. Idle capacity carries its original reservation.
//! Production pooling is deliberately disabled until its retained-memory
//! policy can be tested independently of a kernel's logical admission.

use super::{reserve, MemoryReservation, Scope, LEDGER, TRACKED_MEMORY_LIMIT};
use crate::hir_eval::NumericResult;
use std::{cell::RefCell, rc::Rc};

const MAX_RETAINED_BYTES: usize = 64 * 1024;
const NO_SCOPE: &str = "scratch lease requires an active resource scope";

/// One parked, exact-width allocation. An execution owns its pool explicitly;
/// the pool is not accessible from ambient runtime state.
struct ScratchPool<'scope, T> {
    owner: &'scope Scope,
    retention: usize,
    parked: RefCell<Option<ScratchBuffer<T>>>,
}

struct ScratchBuffer<T> {
    values: Vec<T>,
    _reservation: MemoryReservation,
    width: usize,
    bytes: usize,
}

impl<T> ScratchBuffer<T> {
    fn allocate(width: usize) -> NumericResult<Self> {
        let bytes_for = |n: usize| {
            n.checked_mul(std::mem::size_of::<T>())
                .ok_or(TRACKED_MEMORY_LIMIT)
        };
        let requested = bytes_for(width)?;
        let mut reservation = reserve(requested)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(width)
            .map_err(|_| TRACKED_MEMORY_LIMIT)?;
        // try_reserve_exact minimizes spare capacity but does not promise it.
        // Reject and drop the vector before lending it if extra capacity cannot
        // be admitted. ZSTs report usize::MAX capacity and cost no bytes.
        let bytes = bytes_for(values.capacity())?;
        if bytes > requested {
            let extra = reservation.additional(bytes - requested)?;
            reservation.absorb(extra);
        }
        Ok(Self {
            values,
            _reservation: reservation,
            width,
            bytes,
        })
    }
}

/// The operation owns all initialized values and the allocation's charge.
/// It cannot move the backing out or grow beyond the checked requested width.
struct ScratchLease<'pool, 'scope, T> {
    return_to: Option<&'pool ScratchPool<'scope, T>>,
    buffer: Option<ScratchBuffer<T>>,
}

impl<'scope, T> ScratchPool<'scope, T> {
    fn new(owner: &'scope Scope, retention: usize) -> Self {
        Self {
            owner,
            retention: retention.min(MAX_RETAINED_BYTES),
            parked: RefCell::new(None),
        }
    }

    fn owns_active_ledger(&self) -> NumericResult<bool> {
        LEDGER.with_borrow(|active| {
            let active = active.as_ref().ok_or(NO_SCOPE)?;
            Ok(Rc::ptr_eq(active, &self.owner.ledger))
        })
    }

    fn lease(&self, width: usize) -> NumericResult<ScratchLease<'_, 'scope, T>> {
        let return_to = self.owns_active_ledger()?.then_some(self);
        let cached = return_to.and_then(|pool| pool.parked.borrow_mut().take());
        let buffer = match cached {
            Some(buffer) if buffer.width == width => buffer,
            other => {
                // A mismatched idle lease must not spuriously deny new work.
                // Its destructor also runs outside the pool's dynamic borrow.
                drop(other);
                ScratchBuffer::allocate(width)?
            }
        };
        Ok(ScratchLease {
            return_to,
            buffer: Some(buffer),
        })
    }

    fn retained_bytes(&self) -> usize {
        self.parked
            .borrow()
            .as_ref()
            .map_or(0, |buffer| buffer.bytes)
    }

    fn trim(&self) {
        let idle = self.parked.borrow_mut().take();
        drop(idle);
    }
}

impl<T> ScratchLease<'_, '_, T> {
    fn push(&mut self, value: T) -> NumericResult<()> {
        let buffer = self.buffer.as_mut().expect("active scratch lease");
        if buffer.values.len() == buffer.width {
            return Err(TRACKED_MEMORY_LIMIT);
        }
        buffer.values.push(value);
        Ok(())
    }

    fn values(&self) -> &[T] {
        &self.buffer.as_ref().expect("active scratch lease").values
    }

    fn values_mut(&mut self) -> &mut [T] {
        &mut self.buffer.as_mut().expect("active scratch lease").values
    }
}

impl<T> Drop for ScratchLease<'_, '_, T> {
    fn drop(&mut self) {
        let Some(mut buffer) = self.buffer.take() else {
            return;
        };
        let Some(pool) = self.return_to else {
            return;
        };
        if buffer.bytes == 0
            || buffer.bytes > pool.retention
            || !pool.owns_active_ledger().unwrap_or(false)
            || std::thread::panicking()
        {
            return;
        }
        // Destructors can reenter execution. Don't hold a borrow while
        // clearing elements or dropping an unused backing.
        buffer.values.clear();
        let displaced = pool.parked.replace(Some(buffer));
        drop(displaced);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::resources::{
        available_memory, enter_profiled, ResourcePolicy, RuntimeOptions,
    };
    use std::{
        cell::Cell,
        panic::{catch_unwind, AssertUnwindSafe},
    };

    fn policy(max_memory: usize) -> RuntimeOptions {
        RuntimeOptions {
            resources: ResourcePolicy {
                max_memory,
                ..ResourcePolicy::default()
            },
            ..RuntimeOptions::default()
        }
    }

    fn sorted_indices(pool: &ScratchPool<'_, usize>, keys: &[u8]) -> NumericResult<Vec<usize>> {
        let mut scratch = pool.lease(keys.len())?;
        for index in 0..keys.len() {
            scratch.push(index)?;
        }
        // Representative index-sort consumer, not a production ordering path.
        scratch
            .values_mut()
            .sort_unstable_by_key(|&index| (keys[index], index));
        Ok(scratch.values().to_vec())
    }

    #[test]
    fn reused_index_scratch_keeps_one_reservation_and_preserves_stable_key_order() {
        let width = 5;
        let bytes = width * size_of::<usize>();
        let scope = enter_profiled(policy(bytes * 4)).unwrap();
        let pool = ScratchPool::new(&scope, bytes * 2);
        assert_eq!(
            sorted_indices(&pool, &[9, 2, 9, 1, 2]).unwrap(),
            [3, 1, 4, 0, 2]
        );
        let ret = pool.retained_bytes();
        assert!(ret >= bytes);
        assert_eq!(scope.tracked_live_bytes(), ret);
        assert_eq!(
            sorted_indices(&pool, &[7, 7, 1, 0, 1]).unwrap(),
            [3, 2, 4, 0, 1]
        );
        assert_eq!(scope.tracked_memory(), (ret, ret));
        pool.trim();
        assert_eq!(scope.tracked_live_bytes(), 0);
        assert_eq!(scope.allocation_events().released_bytes, ret);
    }

    #[test]
    fn same_run_nested_leases_never_alias_or_hold_a_pool_borrow() {
        let scope = enter_profiled(policy(64)).unwrap();
        let pool = ScratchPool::<u8>::new(&scope, 32);
        let mut outer = pool.lease(8).unwrap();
        outer.push(9).unwrap();
        let mut child = pool.lease(8).unwrap();
        child.push(7).unwrap();
        assert_ne!(outer.values().as_ptr(), child.values().as_ptr());
        assert_eq!(outer.values(), [9]);
        assert_eq!(child.values(), [7]);
        assert!(scope.tracked_live_bytes() >= 16);
        drop(child);
        assert!(pool.retained_bytes() >= 8);
        drop(outer);
        assert_eq!(scope.tracked_live_bytes(), pool.retained_bytes());
        let clear = pool.lease(8).unwrap();
        assert!(clear.values().is_empty());
    }

    #[test]
    fn reentrant_run_cannot_consume_or_park_in_the_callers_ledger() {
        let outer = enter_profiled(policy(64)).unwrap();
        let pool = ScratchPool::<u8>::new(&outer, 32);
        let mut returned = pool.lease(8).unwrap();
        returned.push(4).unwrap();
        let caller_storage = returned.values().as_ptr();
        drop(returned);
        let retained = pool.retained_bytes();
        assert_eq!(outer.tracked_live_bytes(), retained);
        {
            let denied = enter_profiled(policy(7)).unwrap();
            assert!(matches!(pool.lease(8), Err(TRACKED_MEMORY_LIMIT)));
            assert_eq!(denied.tracked_live_bytes(), 0);
        }
        {
            let inner = enter_profiled(policy(64)).unwrap();
            let mut loan = pool.lease(4).unwrap();
            loan.push(5).unwrap();
            assert_ne!(loan.values().as_ptr(), caller_storage);
            assert!(inner.tracked_live_bytes() >= 4);
            drop(loan);
            assert_eq!(inner.tracked_live_bytes(), 0);
            assert_eq!(outer.tracked_live_bytes(), retained);
        }
        let mut outer_loan = pool.lease(8).unwrap();
        outer_loan.push(1).unwrap();
        assert_eq!(outer_loan.values().as_ptr(), caller_storage);
    }

    #[test]
    fn drop_from_a_reentrant_scope_releases_the_owning_ledger_without_parking() {
        let outer = enter_profiled(policy(64)).unwrap();
        let pool = ScratchPool::<u8>::new(&outer, 64);
        let loan = pool.lease(8).unwrap();
        assert!(outer.tracked_live_bytes() > 0);
        {
            let inner = enter_profiled(policy(64)).unwrap();
            drop(loan);
            assert_eq!(inner.tracked_live_bytes(), 0);
            assert_eq!(outer.tracked_live_bytes(), 0);
            assert_eq!(pool.retained_bytes(), 0);
        }
        assert_eq!(available_memory(), 64);
    }

    #[test]
    fn an_element_destructor_can_reenter_the_same_pool() {
        use std::rc::Weak;
        struct Reenters<'scope> {
            pool: Weak<ScratchPool<'scope, Reenters<'scope>>>,
            ran: Rc<Cell<bool>>,
        }
        impl Drop for Reenters<'_> {
            fn drop(&mut self) {
                let pool = self.pool.upgrade().expect("pool still owns its loan");
                let nested = pool.lease(1).expect("independent nested scratch");
                assert!(nested.values().is_empty());
                self.ran.set(true);
                drop(nested);
            }
        }
        let scope = enter_profiled(policy(256)).unwrap();
        let pool = Rc::new(ScratchPool::new(&scope, 128));
        let ran = Rc::new(Cell::new(false));
        let mut outer = pool.lease(2).unwrap();
        outer
            .push(Reenters {
                pool: Rc::downgrade(&pool),
                ran: Rc::clone(&ran),
            })
            .unwrap();
        drop(outer);
        assert!(ran.get());
        assert_eq!(scope.tracked_live_bytes(), pool.retained_bytes());
        pool.trim();
        assert_eq!(scope.tracked_live_bytes(), 0);
    }

    #[test]
    fn failed_growth_overflow_and_oversized_buffers_do_not_become_idle_storage() {
        let scope = enter_profiled(policy(2 * MAX_RETAINED_BYTES)).unwrap();
        let pool = ScratchPool::<u8>::new(&scope, usize::MAX);
        drop(pool.lease(8).unwrap());
        assert!(matches!(pool.lease(usize::MAX), Err(TRACKED_MEMORY_LIMIT)));
        assert_eq!(pool.retained_bytes(), 0);
        assert_eq!(scope.tracked_live_bytes(), 0);

        let mut stem = pool.lease(1).unwrap();
        stem.push(1).unwrap();
        assert!(matches!(stem.push(2), Err(TRACKED_MEMORY_LIMIT)));
        assert_eq!(stem.values(), [1]);
        drop(stem);

        drop(pool.lease(MAX_RETAINED_BYTES + 1).unwrap());
        assert_eq!(pool.retained_bytes(), 0);
        assert_eq!(scope.tracked_live_bytes(), 0);
        let wide = ScratchPool::<u64>::new(&scope, 0);
        assert!(matches!(wide.lease(usize::MAX), Err(TRACKED_MEMORY_LIMIT)));
        assert_eq!(available_memory(), 2 * MAX_RETAINED_BYTES);
    }

    #[test]
    fn early_errors_and_unwind_drop_initialized_values_and_release_charges() {
        struct Token<'a>(&'a Cell<usize>);
        impl Drop for Token<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }

        let count = Cell::new(0);
        let scope = enter_profiled(policy(128)).unwrap();
        let pool = ScratchPool::new(&scope, 64);
        let fail = || -> NumericResult<()> {
            let mut loan = pool.lease(2)?;
            loan.push(Token(&count))?;
            Err("operation failed after first child")
        };
        assert_eq!(fail(), Err("operation failed after first child"));
        assert_eq!(count.get(), 1);
        let before = pool.retained_bytes();
        assert!(before > 0);

        let unwind = catch_unwind(AssertUnwindSafe(|| {
            let mut loan = pool.lease(2).unwrap();
            loan.push(Token(&count)).unwrap();
            panic!("interrupt with a live scratch value");
        }));
        assert!(unwind.is_err());
        assert_eq!(count.get(), 2);
        assert_eq!(pool.retained_bytes(), 0);
        assert_eq!(scope.tracked_live_bytes(), 0);
        assert_eq!(scope.allocation_events().released_bytes, before);

        drop(pool.lease(2).unwrap());
        assert!(scope.tracked_live_bytes() > 0);
        drop(pool);
        assert_eq!(scope.tracked_live_bytes(), 0);
    }
}

#[cfg(test)]
mod ordering_gate;

#[cfg(test)]
mod admission_gate;
