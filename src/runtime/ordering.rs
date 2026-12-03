//! Checked, stable permutation shared by sequence, table and deferred sorts.
use super::{
    cancellation, error, invariant, order, order_metered, resources, sort_work, Eval, Span, R, V,
};
use resources::TrackedVec;
use std::cmp::Ordering;

pub(super) fn permutation<T>(
    entries: &[T],
    key: impl Fn(&T) -> &V,
    descending: bool,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<TrackedVec<usize>> {
    let periodic = cancellation::Periodic::new();
    let poll = || periodic.step().map_err(|why| error(span, why));
    let admission_error = |why| {
        if why == resources::WORK_LIMIT {
            error(span, why)
        } else {
            invariant(span, why)
        }
    };
    // Keys have already been evaluated in source order. Preserve the
    // metered first-key admission pass and the existing logical sort cost.
    if let Some(first) = entries.first().map(&key) {
        for entry in entries {
            poll()?;
            order_metered(first, key(entry), &eval.fuel).map_err(admission_error)?;
        }
    }
    let work =
        sort_work(entries.len(), entries.iter().map(&key)).map_err(|why| error(span, why))?;
    eval.charge_work(work, span)?;
    let result = stable_permutation(
        entries.len(),
        poll,
        |a, b| {
            let cmp = order(key(&entries[a]), key(&entries[b])).map_err(admission_error)?;
            Ok(if descending { cmp.reverse() } else { cmp })
        },
        span,
    )?;
    cancellation::checkpoint(span)?;
    Ok(result)
}

/// Bottom-up merge on indices. No host sort scratch or fabricated equality
/// on failure. Choosing the left run on ties keeps both directions stable.
pub(super) fn stable_permutation(
    len: usize,
    poll: impl Fn() -> R<()>,
    compare: impl Fn(usize, usize) -> R<Ordering>,
    span: Span,
) -> R<TrackedVec<usize>> {
    let memory = |why| error(span, why);
    cancellation::checkpoint(span)?;
    let mut indices = TrackedVec::try_with_capacity(len).map_err(memory)?;
    for i in 0..len {
        poll()?;
        indices.try_push(i).map_err(memory)?;
    }
    // Preserve the linear, scratch-free case for sorted and all-equal input.
    // An inversion ends this probe immediately; it does not adjust sort_work.
    let mut sorted = true;
    for i in 1..len {
        poll()?;
        if compare(i - 1, i)? == Ordering::Greater {
            sorted = false;
            break;
        }
    }
    if sorted {
        return Ok(indices);
    }
    cancellation::checkpoint(span)?;
    let mut scratch = TrackedVec::try_with_capacity(len).map_err(memory)?;
    let mut width = 1;
    while width < len {
        scratch.truncate(0);
        let mut start = 0;
        while start < len {
            let middle = start.saturating_add(width).min(len);
            let end = middle.saturating_add(width).min(len);
            let (mut left, mut right) = (start, middle);
            while left < middle || right < end {
                // Even a long run of uncontested copies remains cancellable.
                poll()?;
                if right == end
                    || (left < middle
                        && compare(indices[left], indices[right])? != Ordering::Greater)
                {
                    scratch.try_push(indices[left]).map_err(memory)?;
                    left += 1;
                } else {
                    scratch.try_push(indices[right]).map_err(memory)?;
                    right += 1;
                }
            }
            start = end;
        }
        std::mem::swap(&mut indices, &mut scratch);
        width = width.saturating_mul(2);
    }
    Ok(indices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::{CancellationToken, RuntimeOptions};
    use std::{cell::Cell, mem::size_of};

    #[test]
    fn fallible_permutation_exits_on_first_failed_comparison() {
        let comparisons = Cell::new(0);
        let result = stable_permutation(
            9,
            || Ok(()),
            |_, _| {
                comparisons.set(comparisons.get() + 1);
                Err(invariant(Span::default(), "test malformed ordering keys"))
            },
            Span::default(),
        );
        assert_eq!(comparisons.get(), 1);
        assert!(result
            .err()
            .unwrap()
            .into_error()
            .message
            .contains("test malformed ordering keys"));
    }

    #[test]
    fn native_sort_polls_during_a_long_comparison_phase() {
        let token = CancellationToken::new();
        let _control = cancellation::Scope::enter(Some(&token));
        let periodic = cancellation::Periodic::new();
        let span = Span::default();
        let comparisons = Cell::new(0);
        let result = stable_permutation(
            4096,
            || periodic.step().map_err(|why| error(span, why)),
            |a, b| {
                comparisons.set(comparisons.get() + 1);
                if comparisons.get() == 2 {
                    token.cancel();
                }
                Ok(b.cmp(&a))
            },
            span,
        );
        assert!((2..=257).contains(&comparisons.get()));
        assert_eq!(
            result.err().unwrap().into_error().message,
            "R0001: execution cancelled"
        );
    }

    #[test]
    fn already_sorted_input_needs_only_identity_storage() {
        let len = 1024;
        let bytes = len * size_of::<usize>();
        let mut options = RuntimeOptions::default();
        options.resources.max_memory = bytes;
        let ledger = resources::enter(options).unwrap();
        let comparisons = Cell::new(0);
        let indices = stable_permutation(
            len,
            || Ok(()),
            |_, _| {
                comparisons.set(comparisons.get() + 1);
                Ok(Ordering::Equal)
            },
            Span::default(),
        )
        .ok()
        .unwrap();
        assert!(indices.iter().copied().eq(0..len));
        assert_eq!(comparisons.get(), len - 1);
        assert_eq!(ledger.tracked_live_bytes(), bytes);
    }

    #[test]
    fn tracked_sort_reserves_and_releases_scratch_on_failure_and_success() {
        let len = 9;
        let bytes = len * size_of::<usize>();
        for max_memory in [bytes, bytes * 2] {
            let mut options = RuntimeOptions::default();
            options.resources.max_memory = max_memory;
            let ledger = resources::enter(options).unwrap();
            let result = stable_permutation(
                len,
                || Ok(()),
                |a, b| Ok((b % 3).cmp(&(a % 3))),
                Span::default(),
            );
            if max_memory == bytes {
                let diagnostic = result.err().unwrap().into_error();
                assert!(diagnostic.message.contains(resources::TRACKED_MEMORY_LIMIT));
            } else {
                let indices = result.ok().unwrap();
                assert_eq!(&*indices, &[2, 5, 8, 1, 4, 7, 0, 3, 6]);
                assert_eq!(ledger.tracked_live_bytes(), bytes);
                drop(indices);
            }
            assert_eq!(ledger.tracked_live_bytes(), 0);
        }
    }
}
