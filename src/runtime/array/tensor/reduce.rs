//! Ordered checked reductions over a list of axes.

use super::{
    super::{
        as_seq, dense, error, invariant, numeric_reduce, resources, volume, CoreOp, Dense, Eval,
        Rc, Span, Type, R, V,
    },
    layout::{dims_at, Axes},
    ordered,
};

#[derive(Clone, Copy)]
enum Reduction<'a> {
    Unseeded {
        callback: &'a V,
    },
    Seeded {
        callback: &'a V,
        seed: &'a V,
        accumulator: &'a Type,
    },
    Sum,
}

pub(super) fn reduce(
    axes: &V,
    callback: &V,
    input: &Dense,
    item: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    along(
        axes,
        input,
        item,
        Reduction::Unseeded { callback },
        eval,
        span,
    )
}

pub(super) fn fold(
    axes: &V,
    callback: &V,
    seed: &V,
    input: &Dense,
    (item, accumulator): (&Type, &Type),
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    along(
        axes,
        input,
        item,
        Reduction::Seeded {
            callback,
            seed,
            accumulator,
        },
        eval,
        span,
    )
}

fn along(
    axes: &V,
    input: &Dense,
    item: &Type,
    reduction: Reduction<'_>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let axes = if matches!(reduction, Reduction::Sum)
        && as_seq(axes).map_err(|e| invariant(span, e))?.is_empty()
    {
        // The parser reserves an empty list here for the all-axis wildcard.
        Axes::all(input.shape().len())
    } else {
        Axes::parse(axes, input.shape().len(), span)?
    };
    let shape = dims_at(input.shape(), axes.remaining());
    let lanes = volume(&shape, span)?;
    // A zero frame needs no cell volume, even if the pair of shapes is so
    // large that multiplying the inaccessible trailing dimensions would fail.
    if lanes == 0 {
        return Dense::pack(shape, [].into(), span);
    }
    let width = volume(&dims_at(input.shape(), axes.selected()), span)?;
    // Preflight the planned traversal and result cells before allocating;
    // application charges the callback's own execution separately.
    let work = input
        .len()
        .checked_add(lanes)
        .ok_or_else(|| error(span, "prototype execution limit exhausted"))?;
    eval.charge_work(work, span)?;
    let view = ordered::view(input, &axes, span)?;
    let view = dense(&view, span)?;
    let lease = resources::reserve_for::<V>(lanes).map_err(|e| error(span, e))?;
    let mut result = Vec::with_capacity(lanes);
    let checkpoint = crate::hir_eval::cancellation::Periodic::new();
    for index in 0..lanes {
        checkpoint.step().map_err(|e| error(span, e))?;
        let mut items = ordered::lane(view, index, width);
        let value = match reduction {
            Reduction::Unseeded { callback } => {
                let first = items.next();
                let acc = first
                    .map(|first| {
                        items.try_fold(first, |acc, value| {
                            eval.apply_dyadic(callback, (acc, item), (value, item), item, span)
                        })
                    })
                    .transpose()?;
                V::Optional(acc.map(Rc::new))
            }
            Reduction::Sum => {
                numeric_reduce(CoreOp::Sum, items, item).map_err(|e| error(span, e))?
            }
            Reduction::Seeded {
                callback,
                seed,
                accumulator,
            } => items.try_fold(seed.clone(), |acc, value| {
                eval.apply_dyadic(
                    callback,
                    (acc, accumulator),
                    (value, item),
                    accumulator,
                    span,
                )
            })?,
        };
        result.push(value);
    }
    Dense::pack_values_reserved(shape, result, lease, span)
}

// Empty descriptor is reserved for the authored wildcard. Single-axis
// authored sums keep the old specialized kernel; these lanes are reduced
// once, from the additive identity, in the written axis order.
pub(super) fn sum(
    selected: &V,
    input: &Dense,
    item: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    along(selected, input, item, Reduction::Sum, eval, span)
}
