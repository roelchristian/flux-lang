//! Explicit stacking of uniformly shaped dense cells.

use super::super::{dense, error, resources, shape, volume, Dense, Eval, Rc, Span, R, V};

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
