//! Referenced contraction over equally sized pairs of axes.

use super::{
    super::{
        algebra, dense, error, resources, scalar_binary, volume, CoreOp, Dense, Eval, Rc, Span,
        Type, R, V,
    },
    layout::{dims_at, Axes},
    ordered,
};

pub(super) fn contract(
    left_axes: &V,
    right_axes: &V,
    left: &Dense,
    right: &Dense,
    element: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let left_axes = Axes::parse(left_axes, left.shape().len(), span)?;
    let right_axes = Axes::parse(right_axes, right.shape().len(), span)?;
    let left_cell = dims_at(left.shape(), left_axes.selected());
    let right_cell = dims_at(right.shape(), right_axes.selected());
    if left_cell != right_cell {
        return Err(error(
            span,
            "arr.contract paired axes must have matching dimensions",
        ));
    }

    let left_frame = dims_at(left.shape(), left_axes.remaining());
    let right_frame = dims_at(right.shape(), right_axes.remaining());
    let shape: Rc<[usize]> = left_frame
        .iter()
        .chain(right_frame.iter())
        .copied()
        .collect();
    let len = volume(&shape, span)?;
    if len == 0 {
        return Dense::pack(shape, [].into(), span);
    }
    let right_count = volume(&right_frame, span)?;
    let width = volume(&left_cell, span)?;
    // Empty cells still produce an admitted value per lane, even though
    // there is no multiply-accumulate work.
    let work = len
        .checked_mul(width.max(1))
        .ok_or_else(|| error(span, "prototype execution limit exhausted"))?;
    eval.charge_work(work, span)?;

    let left = ordered::view(left, &left_axes, span)?;
    let left = dense(&left, span)?;
    let right = ordered::view(right, &right_axes, span)?;
    let right = dense(&right, span)?;
    let lease = resources::reserve_for::<V>(len).map_err(|e| error(span, e))?;
    let mut output = Vec::with_capacity(len);
    let checkpoint = crate::hir_eval::cancellation::Periodic::new();
    for index in 0..len {
        checkpoint.step().map_err(|e| error(span, e))?;
        let l = index / right_count;
        let r = index % right_count;
        let value = if left_cell.is_empty() {
            // Tensor product, not a one-element sum. An initial +0 would
            // incorrectly erase negative zero in a real scalar product.
            scalar_binary(CoreOp::Mul, left.value(l), right.value(r), element)
        } else {
            algebra::contracted(
                ordered::lane(left, l, width),
                ordered::lane(right, r, width),
                element,
            )
        };
        output.push(value.map_err(|e| error(span, e))?);
    }
    Dense::pack_values_reserved(shape, output, lease, span)
}
