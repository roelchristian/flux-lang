//! Strict row-major aligned application over sequences or broadcast arrays.
use super::{broadcast_shape, broadcast_strides, volume, Dense, MAX_RANK};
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
    let sequence = matches!(output, Type::Seq(_));
    let item = match output {
        Type::Seq(item) => item.as_ref(),
        ty => ty
            .array_element()
            .ok_or_else(|| invariant(span, "missing aligned element type"))?,
    };
    let width = sources.len();
    let row = |eval: &mut Eval<'_>, cell: &mut dyn FnMut(usize) -> R<V>| {
        eval.tick(span)?;
        eval.apply_curried_cells((&callback, signature), (0..width).map(cell), item, span)
    };
    if sequence {
        let _source_memory =
            resources::reserve_for::<&[V]>(width).map_err(|why| error(span, why))?;
        let inputs = sources
            .iter()
            .map(|v| as_seq(v).map_err(|why| invariant(span, why)))
            .collect::<R<Vec<_>>>()?;
        let len = inputs[0].len();
        if inputs.iter().any(|source| source.len() != len) {
            return Err(error(
                span,
                "aligned application requires equal sequence lengths",
            ));
        }
        return resources::SharedValues::try_collect(
            len,
            span,
            (0..len).map(|i| row(eval, &mut |j| Ok(inputs[j][i].clone()))),
        )
        .map(V::Sequence);
    }
    let _dense_memory = resources::reserve_for::<(&Dense, [usize; MAX_RANK])>(width)
        .map_err(|why| error(span, why))?;
    let mut inputs = Vec::with_capacity(width);
    let mut shape = [0; MAX_RANK];
    let mut rank = 0;
    for source in sources.iter() {
        let V::Dense(array) = source else {
            return Err(invariant(span, "missing aligned dense source"));
        };
        let mut next = [0; MAX_RANK];
        rank = broadcast_shape(&shape[..rank], array.shape(), &mut next)
            .map_err(|why| error(span, why))?;
        shape = next;
        inputs.push((array.as_ref(), [0; MAX_RANK]));
    }
    let shape = &shape[..rank];
    let len = volume(shape, span)?;
    let reservation = resources::reserve_for::<V>(len).map_err(|why| error(span, why))?;
    let mut output = Vec::with_capacity(len);
    if len != 0 {
        // No strides for empty layouts: unreachable trailing products can
        // overflow even when the checked total volume is zero.
        for (array, steps) in &mut inputs {
            *steps = broadcast_strides(array.shape(), rank);
        }
        for mut index in 0..len {
            let mut coords = [0; MAX_RANK];
            for (axis, &extent) in shape.iter().enumerate().rev() {
                coords[axis] = index % extent;
                index /= extent;
            }
            output.push(row(eval, &mut |j| {
                let (source, steps) = &inputs[j];
                let offset = coords[..rank].iter().zip(steps).map(|(a, b)| a * b).sum();
                Ok(source.value(offset))
            })?);
        }
    }
    Dense::pack_values_reserved(Rc::from(shape), output, reservation, span)
}
