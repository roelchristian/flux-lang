//! Seeded intrinsic reductions and optional extrema.
use super::{
    array, compact_exact, error, real_binary, resources, CoreOp, Dense, Fast, NumericResult,
    Packed, Prim, Rc, Span, Type, V,
};

/// Read a logical axis lane using its physical stride. A transposed or
/// sectioned view only decodes its remaining coordinates once per lane.
pub(super) struct AxisLanes<'a, T> {
    cells: &'a [T],
    shape: &'a [usize],
    physical: Option<&'a [usize]>,
    origin: usize,
    axis: usize,
    width: usize,
    stride: usize,
}

impl<'a, T: Packed> AxisLanes<'a, T> {
    pub(super) fn new(input: &'a Dense, axis: usize) -> Option<Self> {
        let shape = input.shape();
        let width = shape[axis];
        if let Some(cells) = T::slice(input) {
            let stride = if input.len() == 0 {
                1
            } else {
                shape[axis + 1..].iter().product()
            };
            return Some(Self {
                cells,
                shape,
                physical: None,
                origin: 0,
                axis,
                width,
                stride,
            });
        }
        let (cells, physical, origin) = T::view(input)?;
        Some(Self {
            cells,
            shape,
            physical: Some(physical),
            origin,
            axis,
            width,
            stride: physical[axis],
        })
    }

    pub(super) fn lane(&self, mut index: usize) -> AxisValues<'a, T> {
        if self.width == 0 {
            return AxisValues::Contiguous([].iter());
        }
        let base = if let Some(physical) = self.physical {
            let mut base = self.origin;
            for dimension in (0..self.shape.len()).rev() {
                if dimension != self.axis {
                    let width = self.shape[dimension];
                    base += (index % width) * physical[dimension];
                    index /= width;
                }
            }
            base
        } else {
            (index / self.stride) * self.width * self.stride + index % self.stride
        };
        if self.stride == 1 {
            AxisValues::Contiguous(self.cells[base..base + self.width].iter())
        } else {
            AxisValues::Strided {
                buffer: self.cells,
                index: base,
                stride: self.stride,
                left: self.width,
            }
        }
    }
}

pub(super) enum AxisValues<'a, T> {
    Contiguous(std::slice::Iter<'a, T>),
    Strided {
        buffer: &'a [T],
        index: usize,
        stride: usize,
        left: usize,
    },
}

impl<T: Copy> Iterator for AxisValues<'_, T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        match self {
            Self::Contiguous(cells) => cells.next().copied(),
            Self::Strided {
                buffer,
                index,
                stride,
                left,
            } => {
                if *left == 0 {
                    return None;
                }
                let cell = buffer[*index];
                *left -= 1;
                // No one-past physical offset needs to be representable.
                if *left != 0 {
                    *index += *stride;
                }
                Some(cell)
            }
        }
    }
}

fn lanes<T: Packed, U>(
    input: &Dense,
    axis: usize,
    len: usize,
    mut lane: impl FnMut(AxisValues<'_, T>) -> NumericResult<Option<U>>,
) -> Option<NumericResult<Vec<U>>> {
    let reader = AxisLanes::new(input, axis)?;
    let mut result = Vec::with_capacity(len);
    for i in 0..len {
        match lane(reader.lane(i)) {
            Ok(Some(value)) => result.push(value),
            Ok(None) => return None,
            Err(message) => return Some(Err(message)),
        }
    }
    Some(Ok(result))
}

fn reduce<T: Packed>(
    input: &Dense,
    axis: usize,
    output: Rc<[usize]>,
    start: T,
    span: Span,
    mut fold: impl FnMut(T, T) -> NumericResult<Option<T>>,
) -> Fast<V> {
    T::view(input)?;
    let len = match array::checked_volume(&output) {
        Ok(n) => n,
        Err(message) => return Some(Err(error(span, message))),
    };
    let lease = match resources::reserve_for::<T>(len) {
        Ok(lease) => lease,
        Err(message) => return Some(Err(error(span, message))),
    };
    let values = lanes(input, axis, len, |cells| {
        let mut acc = start;
        for x in cells {
            match fold(acc, x)? {
                Some(next) => acc = next,
                None => return Ok(None),
            }
        }
        Ok(Some(acc))
    })?
    .map_err(|message| error(span, message));
    Some(values.and_then(|values| T::pack(output, values, lease, span)))
}

fn extremum<T: Packed + PartialOrd>(
    input: &Dense,
    axis: usize,
    output: Rc<[usize]>,
    min: bool,
    span: Span,
) -> Fast<V> {
    T::view(input)?;
    let len = match array::checked_volume(&output) {
        Ok(n) => n,
        Err(message) => return Some(Err(error(span, message))),
    };
    let lease = match resources::reserve_for::<V>(len) {
        Ok(lease) => lease,
        Err(message) => return Some(Err(error(span, message))),
    };
    let values = lanes::<T, V>(input, axis, len, |mut cells| {
        let Some(mut best) = cells.next() else {
            return Ok(Some(V::Optional(None)));
        };
        for x in cells {
            if (min && x < best) || (!min && x > best) {
                best = x;
            }
        }
        Ok(Some(V::Optional(Some(Rc::new(best.value())))))
    })?
    .map_err(|message| error(span, message));
    Some(values.and_then(|values| Dense::pack_values_reserved(output, values, lease, span)))
}

pub(in crate::hir_eval) fn intrinsic(
    input: &Dense,
    axis: usize,
    output: Rc<[usize]>,
    op: CoreOp,
    ty: &Type,
    span: Span,
) -> Fast<V> {
    use CoreOp::*;
    if !resources::optimized() {
        return None;
    }
    match (op, ty) {
        (Sum | Product, Type::Prim(Prim::R)) => {
            let f = if op == Sum { Add } else { Mul };
            reduce(
                input,
                axis,
                output,
                f64::from(u8::from(op == Product)),
                span,
                |a, b| real_binary(f, a, b),
            )
        }
        (Sum | Product, Type::Prim(Prim::Z)) if compact_exact() => reduce(
            input,
            axis,
            output,
            i64::from(op == Product),
            span,
            |a, b| {
                Ok(if op == Sum {
                    a.checked_add(b)
                } else {
                    a.checked_mul(b)
                })
            },
        ),
        (Sum | Product, Type::Prim(Prim::N)) if compact_exact() => reduce(
            input,
            axis,
            output,
            u64::from(op == Product),
            span,
            |a, b| {
                Ok(if op == Sum {
                    a.checked_add(b)
                } else {
                    a.checked_mul(b)
                })
            },
        ),
        (All | Any, Type::Prim(Prim::B)) => reduce(input, axis, output, op == All, span, |a, b| {
            Ok(Some(if op == All { a & b } else { a | b }))
        }),
        (Min | Max, Type::Optional(element)) => match element.as_ref() {
            Type::Prim(Prim::R) => extremum::<f64>(input, axis, output, op == Min, span),
            Type::Prim(Prim::Z) => extremum::<i64>(input, axis, output, op == Min, span),
            Type::Prim(Prim::N) => extremum::<u64>(input, axis, output, op == Min, span),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_lanes_visit_logical_cells_in_order_for_every_axis() {
        let span = Span::default();
        let _scope = resources::enter(crate::RuntimeOptions::default()).unwrap();
        let Ok(V::Dense(array)) = Dense::pack(
            Rc::from([2, 3, 4]),
            (0..24).map(|i| V::Real(f64::from(i))).collect(),
            span,
        ) else {
            panic!("packed source");
        };
        let Ok(V::Dense(view)) = array.view(Rc::from([3, 2, 2]), Rc::from([1, 12, 4]), 1, span)
        else {
            panic!("strided cropped permutation");
        };
        for a in [&array, &view] {
            for axis in 0..a.shape().len() {
                let reader = AxisLanes::<f64>::new(a, axis).unwrap();
                let (width, stride) = (
                    a.shape()[axis],
                    a.shape()[axis + 1..].iter().product::<usize>(),
                );
                for lane in 0..a.len() / width {
                    let base = (lane / stride) * width * stride + lane % stride;
                    let expected: Vec<_> = (0..width)
                        .map(|i| {
                            let V::Real(cell) = a.value(base + i * stride) else {
                                unreachable!("typed f64 view");
                            };
                            cell
                        })
                        .collect();
                    assert_eq!(reader.lane(lane).collect::<Vec<_>>(), expected);
                }
            }
        }
    }
}
