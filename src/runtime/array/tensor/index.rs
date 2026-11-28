//! Explicit gather and immutable replacement of one checked dense axis.

use super::super::{
    algebra::axis, as_seq, error, exact_index, invariant, resources, volume, Dense, Eval, Rc, Span,
    R, V,
};

fn position(value: &V, width: usize, span: Span) -> R<Option<usize>> {
    Ok(exact_index(value)
        .map_err(|e| invariant(span, e))?
        .checked_sub(1)
        .filter(|&index| index < width))
}

fn valid_indices(items: &[V], width: usize, eval: &mut Eval<'_>, span: Span) -> R<bool> {
    for value in items {
        eval.tick(span)?;
        if position(value, width, span)?.is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn present(value: V) -> V {
    V::Optional(Some(Rc::new(value)))
}

pub(super) fn gather(
    axis_index: &V,
    indices: &V,
    input: &Dense,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let axis = axis(axis_index, input, span)?;
    let indices = as_seq(indices).map_err(|e| invariant(span, e))?;
    let width = input.shape[axis];
    // An invalid index returns absence even if a hypothetical output
    // shape would exceed the array limit. No such array is constructed.
    if !valid_indices(indices, width, eval, span)? {
        return Ok(V::Optional(None));
    }
    let mut output_shape = input.shape.to_vec();
    output_shape[axis] = indices.len();
    let len = volume(&output_shape, span)?;
    let output_shape = Rc::from(output_shape);

    if len == 0 {
        return Dense::pack(output_shape, [].into(), span).map(present);
    }

    eval.charge_work(len, span)?;
    let _index_lease =
        resources::reserve_for::<usize>(indices.len()).map_err(|e| error(span, e))?;
    let lease = resources::reserve_for::<V>(len).map_err(|e| error(span, e))?;
    let mut selected = Vec::with_capacity(indices.len());
    for value in indices.iter() {
        let selected_index = position(value, width, span)?
            .ok_or_else(|| invariant(span, "validated gather index changed"))?;
        selected.push(selected_index);
    }

    // Nonempty input/output products and both axis widths were checked.
    // Access logical offsets, not backing storage: transposed views work too.
    let stride: usize = input.shape[axis + 1..].iter().product();
    let groups = len / (indices.len() * stride);
    let mut output = Vec::with_capacity(len);
    let checkpoint = crate::hir_eval::cancellation::Periodic::new();
    for group in 0..groups {
        let base = group * width * stride;
        for &index in &selected {
            let start = base + index * stride;
            for flat in start..start + stride {
                checkpoint.step().map_err(|e| error(span, e))?;
                output.push(input.value(flat));
            }
        }
    }
    Dense::pack_values_reserved(output_shape, output, lease, span).map(present)
}

pub(super) fn scatter(
    axis_index: &V,
    indices: &V,
    replacements: &Dense,
    input: &Dense,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let axis = axis(axis_index, input, span)?;
    let indices = as_seq(indices).map_err(|e| invariant(span, e))?;
    let width = input.shape[axis];
    let mut expected = input.shape.to_vec();
    expected[axis] = indices.len();
    volume(&expected, span)?;
    if replacements.shape() != expected {
        return Err(error(
            span,
            "arr.scatter replacement shape does not match the selected axis",
        ));
    }
    if !valid_indices(indices, width, eval, span)? {
        return Ok(V::Optional(None));
    }
    if replacements.len() == 0 {
        // Valid empty updates may keep the original backing reservation.
        return Ok(present(V::Dense(Rc::new(input.clone()))));
    }

    let work = input
        .len()
        .checked_add(replacements.len())
        .ok_or_else(|| error(span, "prototype execution limit exhausted"))?;
    eval.charge_work(work, span)?;
    let lease = resources::reserve_for::<V>(input.len()).map_err(|e| error(span, e))?;
    let checkpoint = crate::hir_eval::cancellation::Periodic::new();
    let mut output = Vec::with_capacity(input.len());
    for value in input.iter() {
        checkpoint.step().map_err(|e| error(span, e))?;
        output.push(value);
    }

    let stride: usize = input.shape[axis + 1..].iter().product();
    let groups = input.len() / (width * stride);
    // Visit indices in list order, so later occurrences overwrite earlier ones
    // in each prefix group. No extra scatter buffer or sorting is needed.
    for (selected, index) in indices.iter().enumerate() {
        let index = position(index, width, span)?
            .ok_or_else(|| invariant(span, "validated scatter index changed"))?;
        for group in 0..groups {
            let target = (group * width + index) * stride;
            let source = (group * indices.len() + selected) * stride;
            for (flat, result) in output[target..target + stride].iter_mut().enumerate() {
                checkpoint.step().map_err(|e| error(span, e))?;
                *result = replacements.value(source + flat);
            }
        }
    }
    Dense::pack_values_reserved(input.shape.clone(), output, lease, span).map(present)
}
