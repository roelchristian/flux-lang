// This gate holds a real retained lease in the sort's own ledger, but calls
// the unchanged production kernel. It deliberately does not lend pooled
// storage to that kernel before physical/semantic admission is resolved.
use super::super::{enter_profiled, RuntimeOptions};
use super::{ScratchPool, TRACKED_MEMORY_LIMIT};
use crate::{
    hir::Span,
    hir_eval::{cancellation, error, invariant, ordering::stable_permutation, CancellationToken},
    Error,
};
use std::{
    cell::{Cell, RefCell},
    mem::size_of,
};

const SORT_SPAN: Span = Span::new(17, 29);
const CMP_SPAN: Span = Span::new(43, 47);
const MALFORMED: &str = "Alveus test comparator failure";
const WORK: usize = 100;
const WIDTH: usize = 257;
const BYTES: usize = WIDTH * size_of::<usize>();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Poll,
    Compare(usize, usize),
}

#[derive(Clone, Copy)]
enum PoolState {
    Cold,
    Parked,
    Trimmed,
}

#[derive(Clone, Copy, Default)]
struct Interrupt {
    // Some(0) cancels before the first kernel checkpoint.
    cancel_at_compare: Option<usize>,
    fail_at_compare: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
struct Observation {
    result: Result<Vec<usize>, Error>,
    trace: Vec<Event>,
}

fn run(
    state: PoolState,
    cap_buffers: usize,
    keys: &[usize; WIDTH],
    interrupt: Interrupt,
) -> Observation {
    let mut options = RuntimeOptions::default();
    options.resources.max_memory = cap_buffers * BYTES;
    options.resources.max_work = WORK;
    let scope = enter_profiled(options).unwrap();
    let pool = ScratchPool::<usize>::new(&scope, BYTES);
    if !matches!(state, PoolState::Cold) {
        drop(pool.lease(WIDTH).unwrap());
        assert_eq!(pool.retained_bytes(), BYTES);
    }
    if matches!(state, PoolState::Trimmed) {
        pool.trim();
        assert_eq!(scope.tracked_live_bytes(), 0);
    }
    let token = CancellationToken::new();
    let _cancel = cancellation::Scope::enter(Some(&token));
    if interrupt.cancel_at_compare == Some(0) {
        token.cancel();
    }
    let periodic = cancellation::Periodic::new();
    let trace = RefCell::new(Vec::new());
    let comparisons = Cell::new(0);
    let result = stable_permutation(
        WIDTH,
        || {
            trace.borrow_mut().push(Event::Poll);
            periodic.step().map_err(|why| error(SORT_SPAN, why))
        },
        |a, b| {
            trace.borrow_mut().push(Event::Compare(a, b));
            let at = comparisons.get() + 1;
            comparisons.set(at);
            if interrupt.cancel_at_compare == Some(at) {
                token.cancel();
            }
            if interrupt.fail_at_compare == Some(at) {
                return Err(invariant(CMP_SPAN, MALFORMED));
            }
            Ok(keys[a].cmp(&keys[b]))
        },
        SORT_SPAN,
    )
    .map(|indices| indices.to_vec())
    .map_err(|failure| failure.into_error());
    // This lower kernel does not charge work; its production caller
    // makes the logical charge before delegating.
    assert_eq!(scope.work().remaining(), WORK);
    // No live index/scratch allocation survived any return path.
    assert_eq!(scope.tracked_live_bytes(), pool.retained_bytes());
    pool.trim();
    assert_eq!(scope.tracked_live_bytes(), 0);
    Observation {
        result,
        trace: trace.into_inner(),
    }
}

fn mixed_keys() -> [usize; WIDTH] {
    std::array::from_fn(|i| (WIDTH - i) % 5)
}

#[test]
fn real_sort_parked_capacity_changes_tight_admission_and_trim_restores_it() {
    for (cap, keys) in [(1, [0; WIDTH]), (2, mixed_keys())] {
        let cold = run(PoolState::Cold, cap, &keys, Interrupt::default());
        let mut expected: Vec<_> = (0..WIDTH).collect();
        expected.sort_by_key(|&index| keys[index]);
        assert_eq!(cold.result, Ok(expected));
        assert_eq!(
            run(PoolState::Trimmed, cap, &keys, Interrupt::default()),
            cold
        );

        let parked = run(PoolState::Parked, cap, &keys, Interrupt::default());
        assert_eq!(
            parked.result,
            Err(error(SORT_SPAN, TRACKED_MEMORY_LIMIT).into_error())
        );
        assert!(cold.trace.starts_with(&parked.trace));
        if cap == 1 {
            assert!(
                parked.trace.is_empty(),
                "identity buffer denied before polls"
            );
        } else {
            assert_eq!(parked.trace.len(), WIDTH + 2);
            assert_eq!(parked.trace.last(), Some(&Event::Compare(0, 1)));
        }
    }
}

#[test]
fn real_sort_cancellation_and_comparator_failures_keep_first_checkpoint_and_span() {
    let keys = mixed_keys();
    // (Buffers available, comparator to cancel at, comparator to fail at).
    for (cap, cancel_at_compare, fail_at_compare) in [
        (1, Some(0), None),
        (2, Some(1), None),
        (2, Some(1), Some(1)),
        (3, Some(2), None),
        (3, None, Some(2)),
    ] {
        let interrupt = Interrupt {
            cancel_at_compare,
            fail_at_compare,
        };
        let expected = if fail_at_compare.is_some() {
            invariant(CMP_SPAN, MALFORMED)
        } else {
            error(SORT_SPAN, cancellation::CANCELLED)
        };
        let repeat = |state| run(state, cap, &keys, interrupt);
        let cold = repeat(PoolState::Cold);
        assert_eq!(cold.result, Err(expected.into_error()));
        assert_eq!(repeat(PoolState::Trimmed), cold);
        assert_eq!(repeat(PoolState::Parked), cold);
        match interrupt.cancel_at_compare {
            Some(0) => assert!(cold.trace.is_empty()),
            Some(2) => {
                assert!(
                    cold.trace
                        .iter()
                        .filter(|entry| matches!(entry, Event::Compare(..)))
                        .count()
                        > 2
                );
                assert_eq!(cold.trace.last(), Some(&Event::Poll));
            }
            _ => assert_eq!(
                cold.trace
                    .iter()
                    .filter(|entry| matches!(entry, Event::Compare(..)))
                    .count(),
                interrupt
                    .fail_at_compare
                    .or(interrupt.cancel_at_compare)
                    .unwrap()
            ),
        }
    }
}
