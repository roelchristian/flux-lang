//! Shared-storage valid windows and reference convolution.

use super::{
    super::{
        algebra, as_seq, error, exact_index, invariant, resources, scalar_binary, volume, CoreOp,
        Dense, Eval, Rc, Span, Type, MAX_RANK, R, V,
    },
    layout::{decode_coords, row_index, Axes},
};

fn valid_shape(input: &Dense, axes: &Axes, widths: &[usize]) -> Vec<usize> {
    let mut shape = input.shape().to_vec();
    for (&axis, &width) in axes.selected().iter().zip(widths) {
        debug_assert_ne!(width, 0);
        shape[axis] = shape[axis].checked_sub(width).map_or(0, |n| n + 1);
    }
    shape
}

pub(super) fn window(axes: &V, widths: &V, input: &Dense, span: Span) -> R<V> {
    let axes = Axes::parse(axes, input.shape().len(), span)?;
    let widths = as_seq(widths).map_err(|e| invariant(span, e))?;
    if widths.len() != axes.selected().len() {
        return Err(error(
            span,
            "arr.window requires one width for each selected axis",
        ));
    }
    let widths = widths
        .iter()
        .map(|width| {
            exact_index(width)
                .map_err(|e| invariant(span, e))
                .and_then(|width| {
                    if width == 0 {
                        Err(error(span, "arr.window widths must be positive"))
                    } else {
                        Ok(width)
                    }
                })
        })
        .collect::<R<Vec<_>>>()?;
    let mut shape = valid_shape(input, &axes, &widths);
    shape.extend(widths);
    let strides = input
        .strides
        .iter()
        .copied()
        .chain(axes.selected().iter().map(|&axis| input.strides[axis]))
        .collect();
    input.view(shape.into(), strides, input.offset, span)
}

pub(super) fn convolve(
    axes: &V,
    kernel: &Dense,
    input: &Dense,
    element: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let rank = input.shape().len();
    let axes = Axes::parse(axes, rank, span)?;
    if kernel.shape().len() != axes.selected().len() {
        return Err(error(
            span,
            "arr.conv kernel rank must match the selected axes",
        ));
    }
    if kernel.shape().contains(&0) {
        return Err(error(span, "arr.conv kernel widths must be positive"));
    }
    let shape: Rc<[usize]> = valid_shape(input, &axes, kernel.shape()).into();
    let len = volume(&shape, span)?;
    if len == 0 {
        return Dense::pack(shape, [].into(), span);
    }
    let work = len
        .checked_mul(kernel.len())
        .ok_or_else(|| error(span, "prototype execution limit exhausted"))?;
    eval.charge_work(work, span)?;
    let lease = resources::reserve_for::<V>(len).map_err(|e| error(span, e))?;
    let mut output = Vec::with_capacity(len);
    let checkpoint = crate::hir_eval::cancellation::Periodic::new();

    if axes.selected().is_empty() {
        let weight = kernel.value(0);
        for value in input.iter() {
            checkpoint.step().map_err(|e| error(span, e))?;
            let result = scalar_binary(CoreOp::Mul, weight.clone(), value, element)
                .map_err(|e| error(span, e))?;
            output.push(result);
        }
    } else {
        let mut at = [0; MAX_RANK];
        let mut within = [0; MAX_RANK];
        for index in 0..len {
            checkpoint.step().map_err(|e| error(span, e))?;
            decode_coords(index, &shape, &mut at[..rank]);
            let base = at;
            let items = (0..kernel.len()).map(|flat| {
                decode_coords(flat, kernel.shape(), &mut within[..kernel.shape().len()]);
                for (&axis, &coord) in axes.selected().iter().zip(within.iter()) {
                    at[axis] = base[axis] + coord;
                }
                input.value(row_index(input.shape(), &at[..rank]))
            });
            // Reversing the logical flat kernel index flips every selected
            // axis. The input window is still visited in forward row-major
            // order and each pair uses the ordinary ordered scalar kernel.
            let kernel = (0..kernel.len()).rev().map(|flat| kernel.value(flat));
            let value = algebra::contracted(kernel, items, element).map_err(|e| error(span, e))?;
            output.push(value);
        }
    }
    Dense::pack_values_reserved(shape, output, lease, span)
}
