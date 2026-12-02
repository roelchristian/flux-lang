//! Dyadic rank dispatch over trailing logical cells and explicit stacking.

use super::{
    super::{
        as_seq, broadcast, broadcast_indices, broadcast_strides, dense, error, exact_index,
        invariant, resources, shape, volume, Dense, Eval, Rc, Span, Type, R, V,
    },
    layout::{decode_coords, Frame},
};

pub(super) fn rank2(
    ranks: &V,
    callback: &V,
    left: (&Dense, &Type),
    right: (&Dense, &Type),
    out: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let ranks = as_seq(ranks).map_err(|e| invariant(span, e))?;
    let [left_rank, right_rank] = ranks else {
        return Err(error(span, "arr.rank2 requires exactly two cell ranks"));
    };
    let (left_rank, right_rank) = (
        exact_index(left_rank).map_err(|e| invariant(span, e))?,
        exact_index(right_rank).map_err(|e| invariant(span, e))?,
    );
    let left_frame = Frame::split(left.0, left_rank, span)?;
    let right_frame = Frame::split(right.0, right_rank, span)?;
    let shape = broadcast(left_frame.shape(), right_frame.shape()).map_err(|e| error(span, e))?;
    let len = volume(&shape, span)?;

    if len == 0 {
        // A broadcast zero-frame may make inaccessible trailing products huge.
        // Do not prepare cell views (or make a sample call) for such a frame.
        return Dense::pack(shape, [].into(), span);
    }
    let left_cells = left_frame.cells(span)?;
    let right_cells = right_frame.cells(span)?;
    eval.charge_work(len, span)?;
    let lease = resources::reserve_for::<V>(len).map_err(|e| error(span, e))?;
    let mut output = Vec::with_capacity(len);
    for (a, b) in broadcast_indices(&shape, left_frame.shape(), right_frame.shape(), len) {
        // Form both cells before applying either stage of the callback.
        let first = left_cells.at(a, span)?;
        let second = right_cells.at(b, span)?;
        output.push(eval.apply_dyadic(callback, (first, left.1), (second, right.1), out, span)?);
    }
    Dense::pack_values_reserved(shape, output, lease, span)
}

/// Visit a single logical broadcast frame; every supplied cell is formed
/// before any callback argument is applied, as in the dyadic kernel.
pub(super) fn rank_many(
    ranks: &V,
    callback: (&V, &Type),
    input: (&[V], &[Type]),
    out: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let ranks = as_seq(ranks).map_err(|e| invariant(span, e))?;
    let (values, types) = input;
    let width = ranks.len();
    if width != values.len()
        || width != types.len()
        || !(3..=crate::core::applicatio::MAX_ALIGNED_WIDTH).contains(&width)
    {
        return Err(invariant(span, "invalid checked rank map width"));
    }
    let _frames = resources::reserve_for::<Frame<'_>>(width).map_err(|e| error(span, e))?;
    let mut frames = Vec::with_capacity(width);
    let mut shape: Rc<[usize]> = Rc::from([]);
    for (value, rank) in values.iter().zip(ranks.iter()) {
        let rank = exact_index(rank).map_err(|e| invariant(span, e))?;
        let frame = Frame::split(dense(value, span)?, rank, span)?;
        shape = broadcast(&shape, frame.shape()).map_err(|e| error(span, e))?;
        frames.push(frame);
    }
    let len = volume(&shape, span)?;
    if len == 0 {
        return Dense::pack(shape, [].into(), span);
    }
    let _strides = resources::reserve_for::<[usize; super::super::MAX_RANK]>(width)
        .map_err(|e| error(span, e))?;
    let strides: Vec<_> = frames
        .iter()
        .map(|frame| broadcast_strides(frame.shape(), shape.len()))
        .collect();
    let _views = resources::reserve_for::<super::layout::CellViews<'_>>(width)
        .map_err(|e| error(span, e))?;
    let views = frames
        .iter()
        .map(|frame| frame.cells(span))
        .collect::<R<Vec<_>>>()?;
    let work = len
        .checked_mul(width)
        .ok_or_else(|| error(span, "rank map work overflow"))?;
    eval.charge_work(work, span)?;
    let _cells = resources::reserve_for::<V>(width).map_err(|e| error(span, e))?;
    let lease = resources::reserve_for::<V>(len).map_err(|e| error(span, e))?;
    let mut cells = Vec::with_capacity(width);
    let mut output = Vec::with_capacity(len);
    let mut coordinate = [0; super::super::MAX_RANK];
    for index in 0..len {
        eval.tick(span)?;
        let coords = &mut coordinate[..shape.len()];
        decode_coords(index, &shape, coords);
        for (view, strides) in views.iter().zip(&strides) {
            let offset = coords.iter().zip(strides).map(|(&c, &s)| c * s).sum();
            cells.push(view.at(offset, span)?);
        }
        output.push(eval.apply_curried_cells(callback, cells.drain(..).map(Ok), out, span)?);
    }
    Dense::pack_values_reserved(shape, output, lease, span)
}

/// The frame is the concatenation of all operand shapes. Its last
/// source varies fastest, and each source's logical view order is retained.
pub(super) fn cartesian_many(
    callback: (&V, &Type),
    (values, checked_width): (&[V], usize),
    out: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let width = values.len();
    if width != checked_width || !(2..=crate::core::applicatio::MAX_ALIGNED_WIDTH).contains(&width)
    {
        return Err(invariant(span, "invalid checked Cartesian map width"));
    }
    let _arrays = resources::reserve_for::<&Dense>(width).map_err(|e| error(span, e))?;
    let arrays = values
        .iter()
        .map(|value| dense(value, span))
        .collect::<R<Vec<_>>>()?;
    let mut dims = [0; super::super::MAX_RANK];
    let mut rank = 0;
    for array in &arrays {
        let end = rank + array.shape().len();
        let part = dims
            .get_mut(rank..end)
            .ok_or_else(|| error(span, "array rank exceeds the supported limit"))?;
        part.copy_from_slice(array.shape());
        rank = end;
    }
    let shape: Rc<[usize]> = Rc::from(&dims[..rank]);
    let len = volume(&shape, span)?;
    if len == 0 {
        return Dense::pack(shape, [].into(), span);
    }
    let work = len
        .checked_mul(width)
        .ok_or_else(|| error(span, "Cartesian map work overflow"))?;
    eval.charge_work(work, span)?;
    let _cells = resources::reserve_for::<V>(width).map_err(|e| error(span, e))?;
    let lease = resources::reserve_for::<V>(len).map_err(|e| error(span, e))?;
    let mut cells = Vec::with_capacity(width);
    let mut result = Vec::with_capacity(len);
    for mut index in 0..len {
        eval.tick(span)?;
        for array in arrays.iter().rev() {
            let offset = index % array.len();
            index /= array.len();
            cells.push(
                array
                    .get(offset)
                    .ok_or_else(|| invariant(span, "invalid Cartesian map offset"))?,
            );
        }
        cells.reverse();
        result.push(eval.apply_curried_cells(callback, cells.drain(..).map(Ok), out, span)?);
    }
    Dense::pack_values_reserved(shape, result, lease, span)
}

pub(super) fn stack(cell_shape: &V, input: &Dense, eval: &mut Eval<'_>, span: Span) -> R<V> {
    let cell_shape = shape(cell_shape, span)?;
    let output_shape: Rc<[usize]> = input
        .shape
        .iter()
        .chain(cell_shape.iter())
        .copied()
        .collect();
    let len = volume(&output_shape, span)?;

    // Validate every present cell before materializing output. In particular,
    // two zero-volume cells of different shapes need not agree.
    for item in input.iter() {
        eval.tick(span)?;
        if dense(&item, span)?.shape() != cell_shape.as_ref() {
            return Err(error(
                span,
                "arr.stack cell shape differs from the requested shape",
            ));
        }
    }
    if len == 0 {
        return Dense::pack(output_shape, [].into(), span);
    }

    eval.charge_work(len, span)?;
    let lease = resources::reserve_for::<V>(len).map_err(|e| error(span, e))?;
    let mut output = Vec::with_capacity(len);
    let checkpoint = crate::hir_eval::cancellation::Periodic::new();
    for item in input.iter() {
        for value in dense(&item, span)?.iter() {
            checkpoint.step().map_err(|e| error(span, e))?;
            output.push(value);
        }
    }
    Dense::pack_values_reserved(output_shape, output, lease, span)
}
