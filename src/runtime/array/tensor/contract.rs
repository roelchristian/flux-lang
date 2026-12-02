//! Referenced contraction over equally sized pairs of axes.

use super::{
    super::{
        algebra, dense, error, resources, scalar_binary, volume, CoreOp, Dense, Eval, Rc, Span,
        Type, R, V,
    },
    layout::{dims_at, Axes},
    ordered,
};

/// The common lexical axes, cell shape and ordered output frame. Work,
/// typed callbacks and output allocation are admitted by the caller.
struct Geometry {
    left_axes: Axes,
    right_axes: Axes,
    left_cell: Rc<[usize]>,
    right_frame: Rc<[usize]>,
    shape: Rc<[usize]>,
    len: usize,
}
impl Geometry {
    fn admit(
        left_axes: &V,
        right_axes: &V,
        left: &Dense,
        right: &Dense,
        mismatch: &'static str,
        span: Span,
    ) -> R<Self> {
        let left_axes = Axes::parse(left_axes, left.shape().len(), span)?;
        let right_axes = Axes::parse(right_axes, right.shape().len(), span)?;
        let left_cell = dims_at(left.shape(), left_axes.selected());
        let right_cell = dims_at(right.shape(), right_axes.selected());
        if left_cell != right_cell {
            return Err(error(span, mismatch));
        }

        let left_frame = dims_at(left.shape(), left_axes.remaining());
        let right_frame = dims_at(right.shape(), right_axes.remaining());
        let shape: Rc<[usize]> = left_frame
            .iter()
            .chain(right_frame.iter())
            .copied()
            .collect();
        let len = volume(&shape, span)?;
        Ok(Self {
            left_axes,
            right_axes,
            left_cell,
            right_frame,
            shape,
            len,
        })
    }
}

pub(super) fn contract(
    left_axes: &V,
    right_axes: &V,
    left: &Dense,
    right: &Dense,
    element: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let Geometry {
        left_axes,
        right_axes,
        left_cell,
        right_frame,
        shape,
        len,
    } = Geometry::admit(
        left_axes,
        right_axes,
        left,
        right,
        "arr.contract paired axes must have matching dimensions",
        span,
    )?;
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

/// Ordered generic contraction. A cell finishes mapping its paired
/// elements before reducing, so a later mapping diagnostic in the cell
/// cannot be replaced by an earlier failure in the reducer.
pub(super) fn derived(
    (left_axes, left, left_ty): (&V, &Dense, &Type),
    (right_axes, right, right_ty): (&V, &Dense, &Type),
    (reduce, pair, item): (&V, &V, &Type),
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let Geometry {
        left_axes,
        right_axes,
        left_cell,
        right_frame,
        shape,
        len,
    } = Geometry::admit(
        left_axes,
        right_axes,
        left,
        right,
        "paired contraction axes must have matching dimensions",
        span,
    )?;
    if len == 0 {
        return Dense::pack(shape, [].into(), span);
    }
    let width = volume(&left_cell, span)?;
    let work = width
        .checked_mul(2)
        .and_then(|w| len.checked_mul(w.max(1)))
        .ok_or_else(|| error(span, "prototype execution limit exhausted"))?;
    eval.charge_work(work, span)?;
    let right_count = volume(&right_frame, span)?;
    let left = ordered::view(left, &left_axes, span)?;
    let left = dense(&left, span)?;
    let right = ordered::view(right, &right_axes, span)?;
    let right = dense(&right, span)?;
    let lease = resources::reserve_for::<V>(len).map_err(|e| error(span, e))?;
    let _scratch = resources::reserve_for::<V>(width).map_err(|e| error(span, e))?;
    let mut output = Vec::with_capacity(len);
    let mut mapped = Vec::with_capacity(width);
    let checkpoint = crate::hir_eval::cancellation::Periodic::new();
    for index in 0..len {
        checkpoint.step().map_err(|e| error(span, e))?;
        let ls = ordered::lane(left, index / right_count, width);
        let rs = ordered::lane(right, index % right_count, width);
        for (a, b) in ls.zip(rs) {
            checkpoint.step().map_err(|e| error(span, e))?;
            mapped.push(eval.apply_dyadic(pair, (a, left_ty), (b, right_ty), item, span)?);
        }
        let mut mapped = mapped.drain(..);
        let result = mapped
            .next()
            .map(|first| {
                mapped.try_fold(first, |acc, value| {
                    checkpoint.step().map_err(|e| error(span, e))?;
                    eval.apply_dyadic(reduce, (acc, item), (value, item), item, span)
                })
            })
            .transpose()?;
        output.push(V::Optional(result.map(Rc::new)));
    }
    Dense::pack_values_reserved(shape, output, lease, span)
}
