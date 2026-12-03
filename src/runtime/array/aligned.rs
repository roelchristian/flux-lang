//! Strict row-major aligned application over sequences or broadcast arrays.
use super::{broadcast_shape, broadcast_strides, volume, Dense, MAX_RANK};
use crate::hir_eval::engine::call_args::CallArgs;
use crate::{
    hir::Span,
    hir_eval::{as_seq, error, invariant, resources, Eval, R, V},
    types::Type,
};
use std::rc::Rc;

pub(in crate::hir_eval) fn apply(
    args: Vec<V>,
    inputs: &[Type],
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    eval.tick(span)?;
    let [callback, V::Tuple(sources)]: [V; 2] = args
        .try_into()
        .map_err(|_| invariant(span, "invalid checked aligned application arity"))?
    else {
        return Err(invariant(span, "missing aligned source operands"));
    };
    let [signature, Type::Tuple(source_types)] = inputs else {
        return Err(invariant(span, "missing aligned type information"));
    };
    if sources.len() != source_types.len()
        || !(2..=crate::core::applicatio::MAX_ALIGNED_WIDTH).contains(&sources.len())
    {
        return Err(invariant(span, "invalid aligned source width"));
    }
    schedule(
        (&sources, source_types),
        output,
        false,
        eval,
        span,
        |eval, cell, item| {
            eval.apply_curried_cells(
                (&callback, signature),
                (0..sources.len()).map(cell),
                item,
                span,
            )
        },
    )
}

/// Schedule a statically admitted scalar lift using the aligned geometry.
/// Each non-collection input is reused and every source has already evaluated.
pub(in crate::hir_eval) fn scalar(
    sources: (&[V], &[Type]),
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
    owned_primitive_bundle: bool,
    mut call: impl FnMut(&mut Eval<'_>, CallArgs<V>, &Type) -> R<V>,
) -> R<V> {
    eval.tick(span)?;
    let width = sources.0.len();
    let needs_buffer = owned_primitive_bundle || width > 2;
    let _cells = needs_buffer
        .then(|| resources::reserve_for::<V>(width))
        .transpose()
        .map_err(|why| error(span, why))?;
    schedule(sources, output, true, eval, span, |eval, cell, item| {
        let cells = if owned_primitive_bundle {
            CallArgs::Owned((0..width).map(cell).collect::<R<Vec<_>>>()?)
        } else {
            CallArgs::try_from_exact((0..width).map(cell))?
        };
        call(eval, cells, item)
    })
}

fn schedule(
    (sources, source_types): (&[V], &[Type]),
    output: &Type,
    broadcast_scalars: bool,
    eval: &mut Eval<'_>,
    span: Span,
    mut call: impl FnMut(&mut Eval<'_>, &mut dyn FnMut(usize) -> R<V>, &Type) -> R<V>,
) -> R<V> {
    if sources.len() != source_types.len() {
        return Err(invariant(span, "missing aligned source types"));
    }
    let sequence = matches!(output, Type::Seq(_));
    let item = match output {
        Type::Seq(item) => item.as_ref(),
        ty => ty
            .array_element()
            .ok_or_else(|| invariant(span, "missing aligned element type"))?,
    };
    let width = sources.len();
    let mut row = |eval: &mut Eval<'_>, cell: &mut dyn FnMut(usize) -> R<V>| {
        eval.tick(span)?;
        call(eval, cell, item)
    };
    if sequence {
        let _source_memory =
            resources::reserve_for::<Option<&[V]>>(width).map_err(|why| error(span, why))?;
        let inputs = sources
            .iter()
            .zip(source_types)
            .map(|(value, ty)| {
                if broadcast_scalars && matches!(ty, Type::Prim(_)) {
                    Ok(None)
                } else {
                    as_seq(value).map(Some).map_err(|why| invariant(span, why))
                }
            })
            .collect::<R<Vec<_>>>()?;
        let len = inputs
            .iter()
            .flatten()
            .next()
            .ok_or_else(|| invariant(span, "missing aligned sequence source"))?
            .len();
        if inputs.iter().flatten().any(|source| source.len() != len) {
            return Err(error(
                span,
                "aligned application requires equal sequence lengths",
            ));
        }
        return resources::SharedValues::try_collect(
            len,
            span,
            (0..len).map(|i| {
                row(eval, &mut |j| {
                    Ok(inputs[j].map_or_else(|| sources[j].clone(), |xs| xs[i].clone()))
                })
            }),
        )
        .map(V::Sequence);
    }
    let _dense_memory = resources::reserve_for::<(Option<&Dense>, [usize; MAX_RANK])>(width)
        .map_err(|why| error(span, why))?;
    let mut inputs = Vec::with_capacity(width);
    let mut shape = [0; MAX_RANK];
    let mut rank = 0;
    for (source, ty) in sources.iter().zip(source_types) {
        if broadcast_scalars && matches!(ty, Type::Prim(_)) {
            inputs.push((None, [0; MAX_RANK]));
            continue;
        }
        let V::Dense(array) = source else {
            return Err(invariant(span, "missing aligned dense source"));
        };
        let mut next = [0; MAX_RANK];
        rank = broadcast_shape(&shape[..rank], array.shape(), &mut next)
            .map_err(|why| error(span, why))?;
        shape = next;
        inputs.push((Some(array.as_ref()), [0; MAX_RANK]));
    }
    let shape = &shape[..rank];
    let len = volume(shape, span)?;
    let reservation = resources::reserve_for::<V>(len).map_err(|why| error(span, why))?;
    let mut output = Vec::with_capacity(len);
    if len != 0 {
        // No strides for empty layouts: unreachable trailing products can
        // overflow even when the checked total volume is zero.
        for (array, steps) in &mut inputs {
            if let Some(array) = array {
                *steps = broadcast_strides(array.shape(), rank);
            }
        }
        for mut index in 0..len {
            let mut coords = [0; MAX_RANK];
            for (axis, &extent) in shape.iter().enumerate().rev() {
                coords[axis] = index % extent;
                index /= extent;
            }
            output.push(row(eval, &mut |j| {
                let (source, steps) = &inputs[j];
                let Some(source) = source else {
                    return Ok(sources[j].clone());
                };
                let offset = coords[..rank].iter().zip(steps).map(|(a, b)| a * b).sum();
                Ok(source.value(offset))
            })?);
        }
    }
    Dense::pack_values_reserved(Rc::from(shape), output, reservation, span)
}
