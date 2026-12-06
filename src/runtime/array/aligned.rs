//! Strict row-major aligned application over sequences or broadcast arrays.
use super::{broadcast_shape, broadcast_strides, volume, Dense, MAX_RANK};
use crate::hir_eval::engine::call_args::CallArgs;
use crate::{
    hir::Span,
    hir_eval::{
        as_seq, error, invariant,
        resources::{self, SharedValues, ValueBuilder},
        Eval, R, V,
    },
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
    let item = match output {
        Type::Seq(item) => item.as_ref(),
        ty => ty
            .array_element()
            .ok_or_else(|| invariant(span, "missing aligned element type"))?,
    };
    let geometry = Geometry::new(
        sources,
        source_types,
        matches!(output, Type::Seq(_)),
        broadcast_scalars,
        span,
    )?;
    let mut output = geometry.output(span)?;
    for index in 0..geometry.len {
        eval.tick(span)?;
        let row = geometry.row(index);
        let value = call(
            eval,
            &mut |column| geometry.cell(sources, &row, column, span),
            item,
        )?;
        output.push(value, span)?;
    }
    output.finish(&geometry, span)
}

enum Inputs {
    Sequence(Vec<Option<usize>>),
    Dense(Vec<(bool, [usize; MAX_RANK])>),
    Pair,
}

struct Geometry {
    inputs: Inputs,
    len: usize,
    shape: [usize; MAX_RANK],
    rank: usize,
    _storage: Option<resources::MemoryReservation>,
}

enum Row {
    Sequence(usize),
    Dense([usize; MAX_RANK]),
}

enum Output {
    Sequence(ValueBuilder<V>),
    Dense(Vec<V>, resources::MemoryReservation),
}

impl Output {
    fn push(&mut self, value: V, span: Span) -> R<()> {
        match self {
            Self::Sequence(builder) => builder.push(Ok(value), |why| error(span, why)),
            Self::Dense(cells, _) => {
                cells.push(value);
                Ok(())
            }
        }
    }

    fn finish(self, geometry: &Geometry, span: Span) -> R<V> {
        match self {
            Self::Sequence(builder) => builder
                .finish()
                .map(V::Sequence)
                .map_err(|why| error(span, why)),
            Self::Dense(cells, lease) => Dense::pack_values_reserved(
                Rc::from(&geometry.shape[..geometry.rank]),
                cells,
                lease,
                span,
            ),
        }
    }
}

impl Geometry {
    fn new(
        sources: &[V],
        types: &[Type],
        sequence: bool,
        broadcast_scalars: bool,
        span: Span,
    ) -> R<Self> {
        if sources.len() != types.len() {
            return Err(invariant(span, "missing aligned source types"));
        }
        let is_scalar = |ty: &Type| broadcast_scalars && matches!(ty, Type::Prim(_));
        let width = sources.len();
        let mut shape = [0; MAX_RANK];
        let mut rank = 0;
        let (inputs, len, storage) = if sequence {
            let storage =
                resources::reserve_for::<Option<&[V]>>(width).map_err(|why| error(span, why))?;
            let lengths = sources
                .iter()
                .zip(types)
                .map(|(value, ty)| {
                    if is_scalar(ty) {
                        Ok(None)
                    } else {
                        as_seq(value)
                            .map(|items| Some(items.len()))
                            .map_err(|why| invariant(span, why))
                    }
                })
                .collect::<R<Vec<_>>>()?;
            let len = lengths
                .iter()
                .flatten()
                .copied()
                .next()
                .ok_or_else(|| invariant(span, "missing aligned sequence source"))?;
            if lengths.iter().flatten().any(|&length| length != len) {
                return Err(error(
                    span,
                    "aligned application requires equal sequence lengths",
                ));
            }
            (Inputs::Sequence(lengths), len, storage)
        } else {
            let storage = resources::reserve_for::<(Option<&Dense>, [usize; MAX_RANK])>(width)
                .map_err(|why| error(span, why))?;
            let mut inputs = Vec::with_capacity(width);
            for (source, ty) in sources.iter().zip(types) {
                if is_scalar(ty) {
                    inputs.push((false, [0; MAX_RANK]));
                    continue;
                }
                let V::Dense(array) = source else {
                    return Err(invariant(span, "missing aligned dense source"));
                };
                let mut next = [0; MAX_RANK];
                rank = broadcast_shape(&shape[..rank], array.shape(), &mut next)
                    .map_err(|why| error(span, why))?;
                shape = next;
                inputs.push((true, [0; MAX_RANK]));
            }
            let len = volume(&shape[..rank], span)?;
            // Unreachable trailing products in an empty frame can overflow.
            if len != 0 {
                for ((dense, steps), source) in inputs.iter_mut().zip(sources) {
                    if *dense {
                        let V::Dense(array) = source else {
                            unreachable!("validated dense source")
                        };
                        *steps = broadcast_strides(array.shape(), rank);
                    }
                }
            }
            (Inputs::Dense(inputs), len, storage)
        };
        Ok(Self {
            inputs,
            len,
            shape,
            rank,
            _storage: Some(storage),
        })
    }

    fn pair(sources: &[V; 2], span: Span) -> R<Self> {
        let (left, _) = paired_sequences(sources, span)?;
        let len = left.len();
        Ok(Self {
            inputs: Inputs::Pair,
            len,
            shape: [0; MAX_RANK],
            rank: 0,
            _storage: None,
        })
    }

    fn output(&self, span: Span) -> R<Output> {
        match self.inputs {
            Inputs::Sequence(_) | Inputs::Pair => ValueBuilder::try_slots(self.len)
                .map(Output::Sequence)
                .map_err(|why| error(span, why)),
            Inputs::Dense(_) => {
                let lease =
                    resources::reserve_for::<V>(self.len).map_err(|why| error(span, why))?;
                Ok(Output::Dense(Vec::with_capacity(self.len), lease))
            }
        }
    }

    fn row(&self, mut index: usize) -> Row {
        if !matches!(self.inputs, Inputs::Dense(_)) {
            return Row::Sequence(index);
        }
        let mut coords = [0; MAX_RANK];
        for (axis, &extent) in self.shape[..self.rank].iter().enumerate().rev() {
            coords[axis] = index % extent;
            index /= extent;
        }
        Row::Dense(coords)
    }

    fn cell(&self, sources: &[V], row: &Row, column: usize, span: Span) -> R<V> {
        let source = &sources[column];
        let sequence = |index: usize| -> R<V> {
            let values = as_seq(source).map_err(|why| invariant(span, why))?;
            Ok(values[index].clone())
        };
        match (&self.inputs, row) {
            (Inputs::Pair, Row::Sequence(index)) => sequence(*index),
            (Inputs::Sequence(lengths), Row::Sequence(index)) => {
                if lengths[column].is_some() {
                    sequence(*index)
                } else {
                    Ok(source.clone())
                }
            }
            (Inputs::Dense(inputs), Row::Dense(coords)) => {
                let (dense, steps) = &inputs[column];
                if !dense {
                    return Ok(source.clone());
                }
                let V::Dense(source) = source else {
                    unreachable!("validated dense source")
                };
                let offset = coords[..self.rank]
                    .iter()
                    .zip(steps)
                    .map(|(a, b)| a * b)
                    .sum();
                Ok(source.value(offset))
            }
            _ => Err(invariant(
                span,
                "aligned row differs from its checked layout",
            )),
        }
    }
}

pub(in crate::hir_eval) fn paired_sequences([left, right]: &[V; 2], span: Span) -> R<(&[V], &[V])> {
    let left = as_seq(left).map_err(|why| invariant(span, why))?;
    let right = as_seq(right).map_err(|why| invariant(span, why))?;
    if left.len() != right.len() {
        return Err(error(span, "zip requires equal lengths"));
    }
    Ok((left, right))
}

enum Sources {
    Tuple(SharedValues<V>),
    Pair([V; 2]),
    Lift(Vec<V>),
}

pub(in crate::hir_eval) struct AlignedRows {
    geometry: Geometry,
    output: Output,
    sources: Sources,
    next: usize,
    row: Row,
}

impl AlignedRows {
    fn new(geometry: Geometry, sources: Sources, span: Span) -> R<Self> {
        let output = geometry.output(span)?;
        Ok(Self {
            geometry,
            output,
            sources,
            next: 0,
            row: Row::Sequence(0),
        })
    }

    pub(in crate::hir_eval) fn aligned(
        sources: SharedValues<V>,
        types: &[Type],
        sequence: bool,
        span: Span,
    ) -> R<Self> {
        let geometry = Geometry::new(&sources, types, sequence, false, span)?;
        Self::new(geometry, Sources::Tuple(sources), span)
    }

    pub(in crate::hir_eval) fn pair(sources: [V; 2], span: Span) -> R<Self> {
        let geometry = Geometry::pair(&sources, span)?;
        Self::new(geometry, Sources::Pair(sources), span)
    }

    pub(in crate::hir_eval) fn scalar(
        sources: Vec<V>,
        types: &[Type],
        sequence: bool,
        span: Span,
    ) -> R<Self> {
        let geometry = Geometry::new(&sources, types, sequence, true, span)?;
        Self::new(geometry, Sources::Lift(sources), span)
    }

    pub(in crate::hir_eval) fn next(&mut self, eval: &mut Eval<'_>, span: Span) -> R<bool> {
        if self.next == self.geometry.len {
            return Ok(false);
        }
        eval.tick(span)?;
        self.row = self.geometry.row(self.next);
        self.next += 1;
        Ok(true)
    }

    pub(in crate::hir_eval) fn argument(&self, stage: usize, span: Span) -> R<V> {
        let sources: &[V] = match &self.sources {
            Sources::Tuple(values) => values,
            Sources::Pair(values) => values,
            Sources::Lift(values) => values,
        };
        self.geometry.cell(sources, &self.row, stage, span)
    }

    pub(in crate::hir_eval) fn push(&mut self, value: V, span: Span) -> R<()> {
        self.output.push(value, span)
    }

    pub(in crate::hir_eval) fn finish(self, span: Span) -> R<V> {
        self.output.finish(&self.geometry, span)
    }
}
