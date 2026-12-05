//! Explicit indexed sequence operations. Unlike dense-array operations these
//! consume and produce ordinary, potentially nested Flux sequences.
use super::super::{
    error, exact_i128, exact_index, invariant, numeric_reduce, ordering, resources, wide, CoreOp,
    Domain, Eval, Function, Rc, Span, Type, R, V,
};
use crate::{
    hir_eval::resources::{SharedValues, TrackedVec},
    types::Prim,
};

fn seq(value: &V, span: Span) -> R<&[V]> {
    let V::Sequence(values) = value else {
        return Err(invariant(
            span,
            "indexed sequence operation requires a checked sequence",
        ));
    };
    if values.len() > resources::limits().max_elements {
        return Err(error(
            span,
            "indexed sequence input exceeds the collection limit",
        ));
    }
    Ok(values)
}

fn natural(value: &V, span: Span) -> R<usize> {
    // Wide naturals above usize saturate to usize::MAX, which is larger
    // than any supported sequence and so is always out of bounds.
    exact_index(value).map_err(|e| invariant(span, e))
}

fn windows(width: &V, input: &V, span: Span) -> R<V> {
    let width = natural(width, span)?;
    if width == 0 {
        return Err(error(span, "arr.windows width must be positive"));
    }
    let input = seq(input, span)?;
    if width > input.len() {
        return Ok(V::Sequence(SharedValues::from([])));
    }
    let count = input.len() - width + 1;
    if count
        .checked_mul(width)
        .is_none_or(|size| size > resources::limits().max_elements)
    {
        return Err(error(
            span,
            "arr.windows output exceeds the collection limit",
        ));
    }
    SharedValues::try_collect(
        count,
        span,
        input
            .windows(width)
            .map(|window| SharedValues::try_clone_slice(window, span).map(V::Sequence)),
    )
    .map(V::Sequence)
}

fn stage_slices<'a>(count: usize, slices: impl Iterator<Item = &'a [V]>, span: Span) -> R<V> {
    let checkpoint = crate::hir_eval::cancellation::Periodic::new();
    SharedValues::try_collect(
        count,
        span,
        slices.map(|slice| {
            checkpoint.step().map_err(|why| error(span, why))?;
            SharedValues::try_clone_slice(slice, span).map(V::Sequence)
        }),
    )
    .map(V::Sequence)
}

fn triangular_slots(count: usize) -> Option<usize> {
    let next = count.checked_add(1)?;
    if count & 1 == 0 {
        (count / 2).checked_mul(next)
    } else {
        count.checked_mul(next / 2)
    }
}

fn edge_windows(
    input: &V,
    prefixes: bool,
    admit_work: impl FnOnce(usize) -> R<()>,
    span: Span,
) -> R<V> {
    let values = seq(input, span)?;
    let count = values.len();
    let Some(slots) = triangular_slots(count).filter(|&n| n <= resources::limits().max_elements)
    else {
        return Err(error(
            span,
            if prefixes {
                "prefix windows output exceeds the collection limit"
            } else {
                "suffix windows output exceeds the collection limit"
            },
        ));
    };
    admit_work(slots)?;
    stage_slices(
        count,
        (0..count).map(|i| {
            if prefixes {
                &values[..=i]
            } else {
                &values[i..]
            }
        }),
        span,
    )
}

fn blocks(width: &V, input: &V, admit_work: impl FnOnce(usize) -> R<()>, span: Span) -> R<V> {
    let width = natural(width, span)?;
    if width == 0 {
        return Err(error(span, "block width must be positive"));
    }
    let values = seq(input, span)?;
    let slices = values.chunks(width);
    // The children partition the input, whose length already passed the
    // collection limit. Chunks also reports the count without overflow for
    // a saturated width or a short final block.
    admit_work(values.len())?;
    stage_slices(slices.len(), slices, span)
}

/// Compile only a checked, native sequence leaf after every slice has been
/// admitted. In particular, do not run arithmetic or reserve output before
/// the original window, element, work and memory checks have all succeeded.
#[inline(never)]
pub(in crate::hir_eval) fn try_map_staged(
    callback: &V,
    windows: &V,
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> Option<R<V>> {
    let (V::Fun(callback), V::Sequence(windows), Type::Seq(result)) = (callback, windows, output)
    else {
        return None;
    };
    let Function::Core(op @ (CoreOp::Count | CoreOp::Sum), declared, None) = &callback.code else {
        return None;
    };
    let Type::Fun(input, output) = callback.instance.as_ref().unwrap_or(declared) else {
        return None;
    };
    let Type::Seq(item) = input.as_ref() else {
        return None;
    };
    let natural = Type::Prim(Prim::N);
    if callback.bound.is_some()
        || output != result
        || match op {
            CoreOp::Count => **result != natural,
            CoreOp::Sum => item != result || !matches!(**result, Type::Prim(Prim::N | Prim::Z)),
            _ => true,
        }
        || !resources::optimized()
        || wide::max_bits() < 128
        || !eval.native_leaf_headroom()
    {
        return None;
    }

    Some((|| {
        eval.tick(span)?; // ordinary Map dispatch
        SharedValues::try_collect(
            windows.len(),
            span,
            windows.iter().map(|window| {
                let V::Sequence(items) = window else {
                    return Err(invariant(span, "missing admitted window sequence"));
                };
                // Native leaves neither allocate a user frame nor increase
                // expression depth. Retain both existing work/cancellation
                // checkpoints of application and the primitive itself.
                eval.tick(span)?;
                eval.tick(span)?;
                if *op == CoreOp::Count {
                    Ok(exact_i128(items.len() as i128, Domain::Natural))
                } else {
                    // Exactly the ordinary ordered reduction in this slice;
                    // no reassociation, virtual widening or prefix recurrence.
                    numeric_reduce(CoreOp::Sum, items.iter().cloned(), result)
                        .map_err(|why| error(span, why))
                }
            }),
        )
        .map(V::Sequence)
    })())
}

fn select(indices: &V, input: &V, span: Span) -> R<V> {
    let input = seq(input, span)?;
    let indices = seq(indices, span)?;
    let locate = |index| -> R<Option<usize>> {
        Ok(natural(index, span)?
            .checked_sub(1)
            .filter(|&i| i < input.len()))
    };
    // Validate all indices before reserving a result. Out-of-range selection
    // is still an ordinary absence, even if a successful result would not fit.
    for index in indices {
        if locate(index)?.is_none() {
            return Ok(V::Optional(None));
        }
    }
    let out = SharedValues::try_collect(
        indices.len(),
        span,
        indices.iter().map(|index| {
            let i = locate(index)?
                .ok_or_else(|| invariant(span, "validated sequence index is absent"))?;
            Ok(input[i].clone())
        }),
    )?;
    Ok(V::Optional(Some(Rc::new(V::Sequence(out)))))
}

fn permute(indices: &V, input: &V, span: Span) -> R<V> {
    let input = seq(input, span)?;
    let indices = seq(indices, span)?;
    let bad = || {
        error(
            span,
            "arr.permute requires each one-based index exactly once",
        )
    };
    if indices.len() != input.len() {
        return Err(bad());
    }
    let mut seen = vec![false; input.len()];
    let mut checked = Vec::with_capacity(indices.len());
    for index in indices {
        let i = natural(index, span)?
            .checked_sub(1)
            .filter(|&i| i < input.len())
            .ok_or_else(bad)?;
        if std::mem::replace(&mut seen[i], true) {
            return Err(bad());
        }
        checked.push(i);
    }
    SharedValues::try_collect(
        checked.len(),
        span,
        checked.into_iter().map(|i| Ok(input[i].clone())),
    )
    .map(V::Sequence)
}

// Keep the callback expression lexical: an ordinary closure adds a native
// frame to debug builds, where grade can synchronously reenter Flux. Share
// the actual reserve-then-select stage without changing that stack bridge.
macro_rules! stage_grade_keys {
    ($input:expr, $span:expr, $admit:expr, |$value:ident| $select:expr $(,)?) => {{
        let input = $input;
        let span = $span;
        let memory_error = |why| $crate::hir_eval::error(span, why);
        let mut keys = ($admit)(input.len()).map_err(memory_error)?;
        for $value in input {
            let key = $select?;
            keys.try_push(key).map_err(memory_error)?;
        }
        keys
    }};
}

#[cfg(test)]
pub(in crate::hir_eval) use stage_grade_keys;

fn grade(selector: &V, input: &V, types: &[Type], eval: &mut Eval<'_>, span: Span) -> R<V> {
    let [Type::Fun(item, key), Type::Seq(_)] = types else {
        return Err(invariant(
            span,
            "arr.grade is missing its checked selector type",
        ));
    };
    let input = seq(input, span)?;
    let keys = stage_grade_keys!(input, span, TrackedVec::try_with_capacity, |value| {
        eval.apply_unary(
            selector.clone(),
            value.clone(),
            (**item).clone(),
            (**key).clone(),
            span,
        )
    });
    finish_grade(keys, eval, span)
}

pub(in crate::hir_eval) fn finish_grade(
    keys: TrackedVec<V>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let permutation = ordering::permutation(&keys, |key| key, false, eval, span)?;
    // The result needs only the permutation. Release key storage before
    // reserving the one-based index sequence.
    drop(keys);
    SharedValues::try_collect(
        permutation.len(),
        span,
        permutation
            .iter()
            .map(|&index| Ok(exact_i128(index as i128 + 1, Domain::Natural))),
    )
    .map(V::Sequence)
}

pub(in crate::hir_eval) fn handles(op: CoreOp) -> bool {
    matches!(
        op,
        CoreOp::ArrayWindows
            | CoreOp::SequenceWindowMap
            | CoreOp::PrefixWindowMap
            | CoreOp::SuffixWindowMap
            | CoreOp::SequenceBlockMap
            | CoreOp::ArraySelect
            | CoreOp::ArrayGrade
            | CoreOp::ArrayPermute
    )
}

pub(in crate::hir_eval) fn stage_window_map(
    op: CoreOp,
    args: Vec<V>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<(V, V)> {
    use CoreOp::*;
    if op == SequenceWindowMap {
        let [width, callback, input]: [V; 3] = args
            .try_into()
            .map_err(|_| invariant(span, "invalid checked window-map arity"))?;
        // Keep allocation and collection-limit admission ahead of every
        // callback. Producing one window at a time could hide a later
        // allocation failure behind an earlier callback failure.
        let windows = windows(&width, &input, span)?;
        // Like a separate windows call, release the consumed values before
        // admitting the mapped result or entering callbacks.
        drop((width, input));
        return Ok((callback, windows));
    }
    // Admission charges the logical copied slots up front, after their
    // collection-limit check and before any allocation or callback.
    let admit_work = |slots| eval.charge_work(slots, span);
    let (callback, windows) = if op == SequenceBlockMap {
        let [width, callback, input]: [V; 3] = args
            .try_into()
            .map_err(|_| invariant(span, "invalid checked block-map arity"))?;
        (callback, blocks(&width, &input, admit_work, span)?)
    } else {
        let [callback, input]: [V; 2] = args
            .try_into()
            .map_err(|_| invariant(span, "invalid checked edge window-map arity"))?;
        (
            callback,
            edge_windows(&input, op == PrefixWindowMap, admit_work, span)?,
        )
    };
    // All child slices are admitted and the consumed argument owners
    // dropped before Map admits its result or calls any user code.
    Ok((callback, windows))
}

pub(in crate::hir_eval) fn apply(
    op: CoreOp,
    args: Vec<V>,
    types: &[Type],
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    if matches!(
        op,
        SequenceWindowMap | PrefixWindowMap | SuffixWindowMap | SequenceBlockMap
    ) {
        let (callback, windows) = stage_window_map(op, args, eval, span)?;
        if let Some(mapped) = try_map_staged(&callback, &windows, output, eval, span) {
            return mapped;
        }
        return eval.core(Map, vec![callback, windows], output, None, None, span);
    }
    let [a, b] = args.as_slice() else {
        return Err(invariant(span, "invalid checked indexed sequence arity"));
    };
    match op {
        ArrayWindows => windows(a, b, span),
        ArraySelect => select(a, b, span),
        ArrayGrade => grade(a, b, types, eval, span),
        ArrayPermute => permute(a, b, span),
        _ => Err(invariant(
            span,
            "checked array operation has no implementation",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::repr;

    fn n(n: i128) -> V {
        exact_i128(n, Domain::Natural)
    }

    fn ns(items: &[i128]) -> V {
        V::Sequence(items.iter().copied().map(n).collect())
    }

    fn value(result: R<V>) -> V {
        result.unwrap_or_else(|error| panic!("{}", error.into_error()))
    }

    #[test]
    fn windows_are_full_overlapping_and_bounded() {
        let span = Span::at(0);
        let source = ns(&[1, 2, 3, 4]);
        assert_eq!(
            repr(&value(windows(&n(3), &source, span))),
            "[[1 2 3] [2 3 4]]"
        );
        assert_eq!(repr(&value(windows(&n(5), &source, span))), "[]");
        assert_eq!(repr(&value(windows(&n(i128::MAX), &source, span))), "[]");
        assert!(windows(&n(0), &source, span).is_err());
        assert!(windows(&n(400), &ns(&[1; 800]), span).is_err());
    }

    #[test]
    fn edge_windows_and_blocks_stage_nonempty_children_in_source_order() {
        let span = Span::at(0);
        let source = ns(&[1, 2, 3]);
        let empty = ns(&[]);
        let admitted = |slots| {
            assert_eq!(slots, 6);
            Ok(())
        };
        let partitioned = |slots| {
            assert_eq!(slots, 3);
            Ok(())
        };
        let none = |slots| {
            assert_eq!(slots, 0);
            Ok(())
        };
        assert_eq!(
            repr(&value(edge_windows(&source, true, admitted, span))),
            "[[1] [1 2] [1 2 3]]"
        );
        assert_eq!(
            repr(&value(edge_windows(&source, false, admitted, span))),
            "[[1 2 3] [2 3] [3]]"
        );
        assert_eq!(
            repr(&value(blocks(&n(2), &source, partitioned, span))),
            "[[1 2] [3]]"
        );
        assert_eq!(
            repr(&value(blocks(&n(i128::MAX), &source, partitioned, span))),
            "[[1 2 3]]"
        );
        assert_eq!(repr(&value(edge_windows(&empty, true, none, span))), "[]");
        assert_eq!(repr(&value(edge_windows(&empty, false, none, span))), "[]");
        assert_eq!(repr(&value(blocks(&n(2), &empty, none, span))), "[]");
        assert!(blocks(&n(0), &empty, |_| panic!("zero width admitted"), span).is_err());
    }

    #[test]
    fn edge_window_child_counts_are_checked_and_all_staged_slots_are_tracked() {
        assert_eq!(triangular_slots(0), Some(0));
        assert_eq!(triangular_slots(2), Some(3));
        assert_eq!(triangular_slots(3), Some(6));
        assert_eq!(triangular_slots(usize::MAX - 1), None);
        assert_eq!(triangular_slots(usize::MAX), None);

        let source = ns(&[1, 2, 3]);
        let span = Span::at(0);
        for prefixes in [true, false] {
            for (elements, bytes, accepted) in [(5, 9, false), (6, 8, false), (6, 9, true)] {
                let budget = bytes * size_of::<V>();
                let _scope = resources::enter(resources::RuntimeOptions {
                    resources: resources::ResourcePolicy {
                        max_elements: elements,
                        max_memory: budget,
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .unwrap();
                let charged = std::cell::Cell::new(0);
                let result = edge_windows(
                    &source,
                    prefixes,
                    |slots| {
                        charged.set(slots);
                        assert_eq!(resources::available_memory(), budget);
                        Ok(())
                    },
                    span,
                );
                assert_eq!(charged.get(), if elements == 5 { 0 } else { 6 });
                assert_eq!(result.is_ok(), accepted);
                if result.is_ok() {
                    assert_eq!(resources::available_memory(), 0);
                }
                drop(result);
                assert_eq!(resources::available_memory(), budget);
            }
        }
    }

    #[test]
    fn window_copies_admit_and_release_the_same_nested_slot_budget() {
        let source = ns(&[1, 2, 3, 4]);
        let span = Span::at(0);
        for slots in [7, 8] {
            let budget = slots * size_of::<V>();
            let _scope = resources::enter(resources::RuntimeOptions {
                resources: resources::ResourcePolicy {
                    max_memory: budget,
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap();
            let result = windows(&n(3), &source, span);
            if slots == 8 {
                let windows = value(result);
                assert_eq!(resources::available_memory(), 0);
                assert_eq!(repr(&windows), "[[1 2 3] [2 3 4]]");
            } else {
                assert!(result.is_err());
            }
            assert_eq!(resources::available_memory(), budget);
        }
    }

    #[test]
    fn gather_is_all_or_nothing_and_checks_exact_permutations() {
        let span = Span::at(0);
        let source = ns(&[1, 2, 3]);
        assert_eq!(
            repr(&value(select(&ns(&[3, 1, 3]), &source, span))),
            "?1 [3 1 3]"
        );
        assert_eq!(repr(&value(select(&ns(&[3, 0]), &source, span))), "?0");
        assert_eq!(repr(&value(select(&ns(&[i128::MAX]), &source, span))), "?0");
        assert_eq!(repr(&value(select(&ns(&[]), &source, span))), "?1 []");
        assert_eq!(
            repr(&value(permute(&ns(&[3, 1, 2]), &source, span))),
            "[3 1 2]"
        );
        assert_eq!(repr(&value(permute(&ns(&[]), &ns(&[]), span))), "[]");
        for bad in [
            &[1, 2][..],
            &[1, 1, 2],
            &[0, 1, 2],
            &[1, 2, 4],
            &[1, 2, i128::MAX],
        ] {
            assert!(permute(&ns(bad), &source, span).is_err());
        }
    }
}
