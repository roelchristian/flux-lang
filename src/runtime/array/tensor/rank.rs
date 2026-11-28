//! Dyadic rank dispatch over trailing logical cells and explicit stacking.

use super::{
    super::{
        as_seq, broadcast, broadcast_indices, dense, error, exact_index, invariant, resources,
        shape, volume, Dense, Eval, Rc, Span, Type, R, V,
    },
    layout::Frame,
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
