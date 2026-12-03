//! The real grade staging loop, isolated from HIR dispatch and output.
use super::*;
use crate::hir_eval::{
    array::sequence::stage_grade_keys, exact_i128, exact_index, order,
    ordering::stable_permutation, resources::charge_native_work, Domain, V,
};
use crate::Error;

const ROWS: usize = 4;
const KEY_BYTES: usize = ROWS * size_of::<V>();
const ORDER_BYTES: usize = 2 * ROWS * size_of::<usize>();
// One byte more than the lower permutation's maximum, so idle storage
// would deny the *earlier* key ask even with all ordinary sort bytes free.
const IDLE_BYTES: usize = ORDER_BYTES + 1;
const LIVE_BYTES: usize = 8;
const CAP: usize = LIVE_BYTES + KEY_BYTES + ORDER_BYTES;

const GRADE: Span = Span::new(11, 19);
const CALLBACK: Span = Span::new(22, 35);

#[derive(Clone, Copy)]
enum Admission {
    Cold,
    Parked,
    Reclaim,
}

#[derive(Clone, Copy, Default)]
struct Interrupt {
    fail_at: Option<usize>,
    cancel_at: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
struct Observed {
    order: Result<Vec<usize>, Error>,
    selectors: Vec<usize>,
    work_left: usize,
    idle_bytes: usize,
}

fn run(admission: Admission, cap: usize, work: usize, interrupt: Interrupt) -> Observed {
    let mut options = options(cap);
    options.resources.max_work = work;
    let scope = enter_profiled(options).unwrap();
    let pool = ScratchPool::<u8>::new(&scope, IDLE_BYTES);
    let mut live = pool.lease(LIVE_BYTES).unwrap();
    live.push(91).unwrap();
    let live_address = live.values().as_ptr();
    if !matches!(admission, Admission::Cold) {
        drop(pool.lease(IDLE_BYTES).unwrap());
    }
    let input: [V; ROWS] = std::array::from_fn(|at| exact_i128(at as i128, Domain::Natural));
    let token = CancellationToken::new();
    let _cancel = cancellation::Scope::enter(Some(&token));
    let mut selectors = Vec::new();
    let order = (|| {
        let keys = stage_grade_keys!(
            &input,
            GRADE,
            |width| match admission {
                Admission::Reclaim => pool.admit_tracked(width),
                _ => TrackedVec::try_with_capacity(width),
            },
            |value| {
                let at = exact_index(value).unwrap();
                selectors.push(at);
                if interrupt.cancel_at == Some(at) {
                    token.cancel();
                }
                cancellation::checkpoint(CALLBACK)?;
                charge_native_work(1).map_err(|why| error(CALLBACK, why))?;
                if interrupt.fail_at == Some(at) {
                    return Err(error(CALLBACK, "fixture selector rejected this row"));
                }
                let key = [3, 1, 1, 2][at];
                Ok(exact_i128(key, Domain::Natural))
            },
        );
        let periodic = cancellation::Periodic::new();
        stable_permutation(
            keys.len(),
            || periodic.step().map_err(|why| error(GRADE, why)),
            |a, b| order(&keys[a], &keys[b]).map_err(|why| error(GRADE, why)),
            GRADE,
        )
        .map(|indices| indices.to_vec())
    })()
    .map_err(|why| why.into_error());

    let idle_bytes = pool.retained_bytes();
    assert_eq!(scope.tracked_live_bytes(), LIVE_BYTES + idle_bytes);
    assert_eq!(live.values(), [91]);
    assert_eq!(live.values().as_ptr(), live_address);
    let work_left = scope.work().remaining();
    drop(live);
    pool.trim();
    assert_eq!(scope.tracked_live_bytes(), 0);
    Observed {
        order,
        selectors,
        work_left,
        idle_bytes,
    }
}

#[test]
fn real_grade_keys_reclaim_at_the_earlier_buffer_then_preserve_stable_order() {
    let cold = run(Admission::Cold, CAP, 8, Interrupt::default());
    assert_eq!(cold.order, Ok(vec![1, 2, 3, 0]));
    assert_eq!(cold.selectors, [0, 1, 2, 3]);
    assert_eq!(cold.work_left, 4);

    let unreclaimed = run(Admission::Parked, CAP, 8, Interrupt::default());
    let denied = Err(error(GRADE, TRACKED_MEMORY_LIMIT).into_error());
    assert_eq!(unreclaimed.order, denied);
    assert!(unreclaimed.selectors.is_empty());
    assert_eq!(unreclaimed.work_left, 8);
    assert_eq!(unreclaimed.idle_bytes, IDLE_BYTES);

    assert_eq!(run(Admission::Reclaim, CAP, 8, Interrupt::default()), cold);
    // Denial is inevitable even after reclaiming the idle buffer. Neither a
    // cancellation inside the selector nor its fatal diagnostic may win.
    for mode in [Admission::Cold, Admission::Reclaim] {
        let impossible = run(
            mode,
            LIVE_BYTES + KEY_BYTES - 1,
            8,
            Interrupt {
                fail_at: Some(0),
                cancel_at: Some(0),
            },
        );
        assert_eq!(impossible.order, denied);
        assert!(impossible.selectors.is_empty());
        assert_eq!(impossible.work_left, 8);
        assert_eq!(
            impossible.idle_bytes,
            if matches!(mode, Admission::Reclaim) {
                IDLE_BYTES
            } else {
                0
            }
        );
    }
}

#[test]
fn real_grade_reclaim_does_not_replay_or_reorder_failed_selectors() {
    for (work, interrupt, message, calls, left) in [
        (
            8,
            Interrupt {
                fail_at: Some(1),
                cancel_at: None,
            },
            "fixture selector rejected this row",
            &[0, 1][..],
            6,
        ),
        (
            8,
            Interrupt {
                fail_at: Some(1),
                cancel_at: Some(1),
            },
            cancellation::CANCELLED,
            &[0, 1][..],
            7,
        ),
        (
            2,
            Interrupt::default(),
            crate::hir_eval::resources::WORK_LIMIT,
            &[0, 1, 2][..],
            0,
        ),
    ] {
        let cold = run(Admission::Cold, CAP, work, interrupt);
        assert_eq!(cold.order, Err(error(CALLBACK, message).into_error()));
        assert_eq!(cold.selectors, calls);
        assert_eq!(cold.work_left, left);
        assert_eq!(run(Admission::Reclaim, CAP, work, interrupt), cold);
    }
}
