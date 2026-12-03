//! One optional cache's eviction at an existing exact-width admission site.
//! Test-only: no allocator hook, sort change, or cross-kernel policy.
use super::super::{available_memory, enter_profiled, RuntimeOptions, TrackedVec};
use super::{ScratchPool, TRACKED_MEMORY_LIMIT};
use crate::{
    hir::Span,
    hir_eval::{cancellation, error, CancellationToken, NumericResult, R},
};
use std::mem::size_of;

impl<T> ScratchPool<'_, T> {
    /// Called only once the kernel reaches its existing allocation site.
    /// Retiring the idle object releases its real reservation; the incoming
    /// vector must still obtain the original full reservation thereafter.
    fn admit_tracked<U>(&self, width: usize) -> NumericResult<TrackedVec<U>> {
        let requested = width
            .checked_mul(size_of::<U>())
            .ok_or(TRACKED_MEMORY_LIMIT)?;
        let shortage = requested.saturating_sub(available_memory());
        if shortage != 0 && self.owns_active_ledger().unwrap_or(false) {
            let reclaimed = {
                let mut parked = self.parked.borrow_mut();
                if parked.as_ref().is_some_and(|idle| idle.bytes >= shortage) {
                    parked.take()
                } else {
                    None
                }
            };
            // A parked buffer is empty. Dropping outside the dynamic borrow
            // releases only that payload, never an outstanding loan.
            drop(reclaimed);
        }
        TrackedVec::try_with_capacity(width)
    }
}

fn options(max_memory: usize) -> RuntimeOptions {
    let mut options = RuntimeOptions::default();
    options.resources.max_memory = max_memory;
    options
}

#[test]
fn conditional_reclamation_preserves_live_storage_and_charges_the_new_owner() {
    let scope = enter_profiled(options(64)).unwrap();
    let pool = ScratchPool::<u8>::new(&scope, 64);
    let mut live = pool.lease(16).unwrap();
    live.push(19).unwrap();
    let old_contents = live.values().as_ptr();
    drop(pool.lease(8).unwrap());
    assert_eq!(scope.tracked_live_bytes(), 24);

    // If enough already fits, there is no reason to displace the cache.
    let fits = pool.admit_tracked::<u8>(1).unwrap();
    assert_eq!(pool.retained_bytes(), 8);
    drop(fits);
    assert_eq!(scope.allocation_events().released_bytes, 1);

    // An impossible request must not evict uselessly or gain credit.
    assert!(matches!(
        pool.admit_tracked::<u8>(49),
        Err(TRACKED_MEMORY_LIMIT)
    ));
    assert!(matches!(
        pool.admit_tracked::<u64>(usize::MAX),
        Err(TRACKED_MEMORY_LIMIT)
    ));
    assert_eq!(pool.retained_bytes(), 8);
    assert_eq!(scope.allocation_events().released_bytes, 1);
    assert_eq!(scope.tracked_live_bytes(), 24);

    assert!(matches!(
        TrackedVec::<u8>::try_with_capacity(48),
        Err(TRACKED_MEMORY_LIMIT)
    ));
    let mut admitted = pool.admit_tracked::<u8>(48).unwrap();
    admitted.try_push(23).unwrap();
    assert_eq!(&*admitted, [23]);
    assert_eq!(pool.retained_bytes(), 0);
    assert_eq!(live.values(), [19]);
    assert_eq!(live.values().as_ptr(), old_contents);
    assert_eq!(scope.tracked_live_bytes(), 64);
    assert_eq!(scope.tracked_memory(), (64, 73));
    assert_eq!(scope.allocation_events().released_bytes, 9);
    drop(admitted);
    assert_eq!(scope.tracked_live_bytes(), 16);
    drop(live);
    pool.trim();
    assert_eq!(scope.allocation_events().released_bytes, 73);
    assert_eq!(scope.tracked_live_bytes(), 0);
}

#[test]
fn nested_request_cannot_reclaim_an_enclosing_execution_cache() {
    let outer = enter_profiled(options(32)).unwrap();
    let pool = ScratchPool::<u8>::new(&outer, 32);
    drop(pool.lease(8).unwrap());
    {
        let inner = enter_profiled(options(8)).unwrap();
        let live = pool.admit_tracked::<u8>(4).unwrap();
        assert!(matches!(
            pool.admit_tracked::<u8>(5),
            Err(TRACKED_MEMORY_LIMIT)
        ));
        assert_eq!(inner.tracked_live_bytes(), 4);
        assert_eq!(inner.allocation_events().released_bytes, 0);
        assert_eq!(outer.tracked_live_bytes(), 8);
        assert_eq!(outer.allocation_events().released_bytes, 0);
        assert_eq!(pool.retained_bytes(), 8);
        drop(live);
        assert_eq!(inner.tracked_live_bytes(), 0);
    }
    let current = pool.admit_tracked::<u8>(32).unwrap();
    assert_eq!(outer.tracked_live_bytes(), 32);
    assert_eq!(outer.allocation_events().released_bytes, 8);
    drop(current);
    assert_eq!(outer.tracked_live_bytes(), 0);
}

#[test]
fn existing_cancellation_checkpoint_precedes_reclamation_and_original_admission() {
    const SPAN: Span = Span::new(23, 29);
    fn allocate(pool: &ScratchPool<'_, u8>) -> R<TrackedVec<u8>> {
        // This is the caller's checkpoint, not part of the allocation helper.
        cancellation::checkpoint(SPAN)?;
        pool.admit_tracked(16).map_err(|why| error(SPAN, why))
    }

    let scope = enter_profiled(options(16)).unwrap();
    let pool = ScratchPool::<u8>::new(&scope, 16);
    drop(pool.lease(16).unwrap());
    {
        let token = CancellationToken::new();
        token.cancel();
        let _cancel = cancellation::Scope::enter(Some(&token));
        let failure = allocate(&pool).err().unwrap().into_error();
        assert_eq!(failure, error(SPAN, cancellation::CANCELLED).into_error());
        assert_eq!(scope.tracked_live_bytes(), 16);
        assert_eq!(pool.retained_bytes(), 16);
        assert_eq!(scope.allocation_events().released_bytes, 0);
    }

    let result = allocate(&pool).ok().unwrap();
    assert_eq!(pool.retained_bytes(), 0);
    assert_eq!(scope.tracked_live_bytes(), 16);
    assert_eq!(scope.tracked_memory(), (16, 32));
    assert_eq!(scope.allocation_events().released_bytes, 16);
    drop(result);
    assert_eq!(scope.tracked_live_bytes(), 0);
}

mod earlier_grade;
