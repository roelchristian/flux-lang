//! Shape-changing operations and deterministic axis kernels for dense arrays.
use super::{
    as_bool, error, exact_index, invariant, numeric_identity, numeric_reduce, order, packed,
    resources, scalar_binary, volume, CoreOp, Dense, Eval, NumericResult, Rc, Span, Type, MAX_RANK,
    R, V,
};

pub(super) fn reorder(input: &Dense, permutation: &[usize], span: Span) -> R<V> {
    let shape = permutation.iter().map(|&i| input.shape[i]).collect();
    let strides = permutation.iter().map(|&i| input.strides[i]).collect();
    input.view(shape, strides, input.offset, span)
}

pub(super) fn axes(permutation: &[usize], input: &Dense, span: Span) -> R<V> {
    let rank = input.shape.len();
    let bad = || {
        error(
            span,
            "arr.axes requires a complete one-based axis permutation",
        )
    };
    if permutation.len() != rank {
        return Err(bad());
    }
    let mut seen = [false; MAX_RANK];
    let mut checked = Vec::with_capacity(rank);
    for &one_based in permutation {
        let axis = one_based
            .checked_sub(1)
            .filter(|&i| i < rank)
            .ok_or_else(bad)?;
        if std::mem::replace(&mut seen[axis], true) {
            return Err(bad());
        }
        checked.push(axis);
    }
    reorder(input, &checked, span)
}

pub(super) fn section(starts: &[usize], counts: &[usize], input: &Dense, span: Span) -> R<V> {
    let rank = input.shape.len();
    if starts.len() != rank || counts.len() != rank {
        return Err(error(
            span,
            "arr.sect starts and counts must match the array rank",
        ));
    }
    let starts = starts
        .iter()
        .zip(input.shape.iter())
        .map(|(&i, &width)| {
            i.checked_sub(1)
                .map(|i| i.min(width))
                .ok_or_else(|| error(span, "arr.sect starts must be one-based"))
        })
        .collect::<R<Vec<_>>>()?;
    let shape: Rc<[usize]> = input
        .shape
        .iter()
        .zip(&starts)
        .zip(counts)
        .map(|((&width, &start), &count)| count.min(width - start))
        .collect();
    let mut offset = input.offset;
    if !shape.contains(&0) {
        for (&pos, &stride) in starts.iter().zip(input.strides.iter()) {
            offset = pos
                .checked_mul(stride)
                .and_then(|delta| offset.checked_add(delta))
                .ok_or_else(|| invariant(span, "dense section offset exceeds addressable size"))?;
        }
    }
    input.view(shape, input.strides.clone(), offset, span)
}

pub(in crate::hir_eval) fn last_axis(input: &Dense, span: Span) -> R<usize> {
    input.shape.len().checked_sub(1).ok_or_else(|| {
        error(
            span,
            "array reduction or scan needs a last axis (rank zero has none)",
        )
    })
}

pub(in crate::hir_eval) fn axis(index: &V, input: &Dense, span: Span) -> R<usize> {
    exact_index(index)
        .map_err(|e| error(span, e))?
        .checked_sub(1)
        .filter(|&i| i < input.shape.len())
        .ok_or_else(|| error(span, "array axis must be within the one-based rank"))
}

#[derive(Clone, Copy)]
pub(in crate::hir_eval) enum LaneOp<'a> {
    Intrinsic(CoreOp, &'a Type),
    Reduce {
        callback: &'a V,
        item: &'a Type,
    },
    Inclusive {
        callback: &'a V,
        item: &'a Type,
    },
    Seeded {
        callback: &'a V,
        seed: &'a V,
        item: &'a Type,
        accumulator: &'a Type,
        scan: bool,
    },
}

pub(in crate::hir_eval) enum AxisPreparation {
    Complete(V),
    Lanes(SingleAxisLanes),
}

pub(in crate::hir_eval) struct SingleAxisLanes {
    shape: Rc<[usize]>,
    pub(in crate::hir_eval) width: usize,
    lanes: usize,
    stride: usize,
    output_width: usize,
    scatter: bool,
    output: Vec<V>,
    lease: resources::MemoryReservation,
    next: usize,
    checkpoint: crate::hir_eval::cancellation::Periodic,
}

impl SingleAxisLanes {
    pub(in crate::hir_eval) fn begin(&mut self, span: Span) -> R<Option<usize>> {
        if self.next == self.lanes {
            return Ok(None);
        }
        self.checkpoint.step().map_err(|why| error(span, why))?;
        let lane = self.next;
        self.next += 1;
        Ok(Some(lane))
    }

    fn base(&self, lane: usize, width: usize) -> usize {
        (lane / self.stride) * width * self.stride + lane % self.stride
    }

    pub(in crate::hir_eval) fn value(&self, input: &Dense, lane: usize, item: usize) -> V {
        input.value(self.base(lane, self.width) + item * self.stride)
    }

    pub(in crate::hir_eval) fn emit(&mut self, lane: usize, item: usize, value: V) {
        if self.scatter {
            let index = self.base(lane, self.output_width) + item * self.stride;
            self.output[index] = value;
        } else {
            self.output.push(value);
        }
    }

    pub(in crate::hir_eval) fn finish(self, span: Span) -> R<V> {
        Dense::pack_values_reserved(self.shape, self.output, self.lease, span)
    }
}

// Both backends use the original packed eligibility before falling back to
// the ordered callback schedule. A packed kernel never enters authored code.
pub(in crate::hir_eval) fn prepare_single_axis(
    input: &Dense,
    axis: usize,
    op: LaneOp<'_>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<AxisPreparation> {
    let width = input.shape[axis];
    let seeded_scan = matches!(op, LaneOp::Seeded { scan: true, .. });
    let inclusive = matches!(op, LaneOp::Inclusive { .. });
    let scan = seeded_scan || inclusive;
    let mut shape = input.shape.to_vec();
    if seeded_scan {
        shape[axis] += 1;
    } else if !scan {
        shape.remove(axis);
    }
    // Check total output volume and widened axes before allocating or
    // calling anything. Empty shapes need no strides (their other axes can
    // be large), but a zero-width axis may still have nonempty output lanes.
    let n = volume(&shape, span)?;
    if n == 0 {
        return Dense::pack(shape.into(), [].into(), span).map(AxisPreparation::Complete);
    }
    let shape: Rc<[usize]> = shape.into();
    if let LaneOp::Intrinsic(op, ty) = op {
        eval.charge_work(input.len().saturating_add(n), span)?;
        if let Some(result) = packed::intrinsic(input, axis, shape.clone(), op, ty, span) {
            return result.map(AxisPreparation::Complete);
        }
    }
    if let LaneOp::Seeded {
        callback,
        seed,
        item,
        accumulator,
        scan,
    } = op
    {
        let plan = packed::ScanPlan::new(input, axis, shape.clone(), scan, span);
        if let Some(result) = packed::seeded(plan, (item, accumulator), (callback, seed), eval) {
            return result.map(AxisPreparation::Complete);
        }
    }
    if let LaneOp::Reduce { callback, item } = op {
        let plan = packed::ScanPlan::new(input, axis, shape.clone(), false, span);
        if let Some(result) = packed::unseeded(plan, item, callback, eval) {
            return result.map(AxisPreparation::Complete);
        }
    }
    let lease = resources::reserve_for::<V>(n).map_err(|message| error(span, message))?;
    let output_width = width + usize::from(seeded_scan);
    let lanes = if scan { n / output_width } else { n };
    let stride = input.shape[axis + 1..].iter().product::<usize>();
    let scatter = scan && stride != 1;
    let result = if scatter {
        vec![V::Unit; n]
    } else {
        Vec::with_capacity(n)
    };
    Ok(AxisPreparation::Lanes(SingleAxisLanes {
        shape,
        width,
        lanes,
        stride,
        output_width,
        scatter,
        output: result,
        lease,
        next: 0,
        checkpoint: crate::hir_eval::cancellation::Periodic::new(),
    }))
}

pub(super) fn along_axis(
    input: &Dense,
    axis: usize,
    op: LaneOp<'_>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let mut lanes = match prepare_single_axis(input, axis, op, eval, span)? {
        AxisPreparation::Complete(value) => return Ok(value),
        AxisPreparation::Lanes(lanes) => lanes,
    };
    let scan = matches!(
        op,
        LaneOp::Inclusive { .. } | LaneOp::Seeded { scan: true, .. }
    );
    while let Some(lane) = lanes.begin(span)? {
        let start = lanes.base(lane, lanes.width);
        let stride = lanes.stride;
        let mut items = (0..lanes.width).map(|i| input.value(start + i * stride));
        let value = match op {
            LaneOp::Intrinsic(op, ty) => match op {
                CoreOp::Sum | CoreOp::Product => {
                    numeric_reduce(op, items, ty).map_err(|e| error(span, e))?
                }
                CoreOp::Min | CoreOp::Max => {
                    let Some(mut best) = items.next() else {
                        lanes.emit(lane, 0, V::Optional(None));
                        continue;
                    };
                    for item in items {
                        lanes.checkpoint.step().map_err(|e| error(span, e))?;
                        let cmp = order(&best, &item).map_err(|e| error(span, e))?;
                        if if op == CoreOp::Min {
                            cmp.is_gt()
                        } else {
                            cmp.is_lt()
                        } {
                            best = item;
                        }
                    }
                    V::Optional(Some(Rc::new(best)))
                }
                CoreOp::All | CoreOp::Any => {
                    let all = op == CoreOp::All;
                    V::Bool(items.try_fold(all, |acc, item| {
                        lanes.checkpoint.step().map_err(|e| error(span, e))?;
                        let item = as_bool(&item).map_err(|e| error(span, e))?;
                        Ok(if all { acc & item } else { acc | item })
                    })?)
                }
                _ => return Err(invariant(span, "invalid intrinsic axis reduction")),
            },
            LaneOp::Reduce { callback, item } => {
                let first = items.next();
                let acc = first
                    .map(|first| {
                        items.try_fold(first, |acc, value| {
                            eval.apply_dyadic(callback, (acc, item), (value, item), item, span)
                        })
                    })
                    .transpose()?;
                V::Optional(acc.map(Rc::new))
            }
            LaneOp::Inclusive { callback, item } => {
                let mut acc = items
                    .next()
                    .ok_or_else(|| invariant(span, "empty checked inclusive scan lane"))?;
                eval.charge_work(1, span)?;
                lanes.emit(lane, 0, acc.clone());
                for (i, value) in items.enumerate() {
                    eval.charge_work(1, span)?;
                    acc = eval.apply_dyadic(callback, (acc, item), (value, item), item, span)?;
                    lanes.emit(lane, i + 1, acc.clone());
                }
                acc
            }
            LaneOp::Seeded {
                callback,
                seed,
                item,
                accumulator,
                scan,
            } => {
                let mut acc = seed.clone();
                if scan {
                    lanes.emit(lane, 0, acc.clone());
                }
                for (i, value) in items.enumerate() {
                    acc = eval.apply_dyadic(
                        callback,
                        (acc, accumulator),
                        (value, item),
                        accumulator,
                        span,
                    )?;
                    if scan {
                        lanes.emit(lane, i + 1, acc.clone());
                    }
                }
                acc
            }
        };
        if !scan {
            lanes.emit(lane, 0, value);
        }
    }
    lanes.finish(span)
}

/// Accumulate each checked product before advancing either operand.  The
/// arithmetic and admission callbacks deliberately stay at the call site:
/// a mathematical product does not make typed failures or fuel equivalent.
fn ordered_products<C, L, R, T, E>(
    cell: (C, T),
    pairs: impl Iterator<Item = (L, R)>,
    multiply: &mut impl FnMut(&C, L, R) -> Result<T, E>,
    add: &mut impl FnMut(T, T) -> Result<T, E>,
) -> Result<T, E> {
    let (state, mut sum) = cell;
    for (left, right) in pairs {
        sum = add(sum, multiply(&state, left, right)?)?;
    }
    Ok(sum)
}

/// Append a checked matrix product to a caller-admitted workspace.  Each
/// output cell visits its inner dimension in ascending order and publishes
/// only after all its products and additions succeed.  The caller provides
/// allocation, word/element evidence and the original metering boundary.
pub(in crate::hir_eval) fn ordered_matrix_product<C, L, R, T, E>(
    [rows, inner, cols]: [usize; 3],
    output: &mut Vec<T>,
    mut cell: impl FnMut() -> Result<(C, T), E>,
    operands: impl Fn(usize, usize) -> (L, R),
    mut multiply: impl FnMut(&C, L, R) -> Result<T, E>,
    mut add: impl FnMut(T, T) -> Result<T, E>,
) -> Result<(), E> {
    debug_assert!(output.is_empty() && rows * cols <= output.capacity());
    for i in 0..rows {
        for j in 0..cols {
            output.push(ordered_products(
                cell()?,
                (0..inner).map(|k| operands(i * inner + k, k * cols + j)),
                &mut multiply,
                &mut add,
            )?);
        }
    }
    Ok(())
}

type ContractionCheckpoint = crate::hir_eval::cancellation::Periodic;

fn numeric_multiply(checkpoint: &ContractionCheckpoint, x: V, y: V, ty: &Type) -> NumericResult<V> {
    checkpoint.step()?;
    scalar_binary(CoreOp::Mul, x, y, ty)
}

pub(super) fn contracted(
    a: impl Iterator<Item = V>,
    b: impl Iterator<Item = V>,
    ty: &Type,
) -> NumericResult<V> {
    ordered_products(
        (ContractionCheckpoint::new(), numeric_identity(ty, false)?),
        a.zip(b),
        &mut |checkpoint, x, y| numeric_multiply(checkpoint, x, y, ty),
        &mut |sum, product| scalar_binary(CoreOp::Add, sum, product, ty),
    )
}

fn charge_contraction(eval: &mut Eval<'_>, work: Option<usize>, span: Span) -> R<()> {
    eval.charge_work(
        work.ok_or_else(|| error(span, "prototype execution limit exhausted"))?,
        span,
    )
}

pub(super) fn dot(left: &Dense, right: &Dense, ty: &Type, eval: &mut Eval<'_>, span: Span) -> R<V> {
    let ([a], [b]) = (left.shape.as_ref(), right.shape.as_ref()) else {
        return Err(error(span, "arr.dot requires rank-one arrays"));
    };
    if a != b {
        return Err(error(span, "arr.dot requires equal vector lengths"));
    }
    charge_contraction(eval, Some(*a), span)?;
    if let Some(result) = packed::dot(left, right, ty, span) {
        return result;
    }
    contracted(left.iter(), right.iter(), ty).map_err(|e| error(span, e))
}

pub(super) fn matmul(
    left: &Dense,
    right: &Dense,
    ty: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let ([m, k], [other_k, n]) = (left.shape.as_ref(), right.shape.as_ref()) else {
        return Err(error(span, "arr.mul requires rank-two arrays"));
    };
    if k != other_k {
        return Err(error(span, "arr.mul inner dimensions differ"));
    }
    let shape: Rc<[usize]> = Rc::from([*m, *n]);
    let len = volume(&shape, span)?;
    charge_contraction(eval, len.checked_mul(*k), span)?;
    if len == 0 {
        return Dense::pack(shape, [].into(), span);
    }
    if let Some(result) = packed::matmul(left, right, shape.clone(), ty, span) {
        if result.is_ok() {
            eval.record_packed_matrix_product();
        }
        return result;
    }
    let lease = resources::reserve_for::<V>(len).map_err(|message| error(span, message))?;
    let mut cells = Vec::with_capacity(len);
    ordered_matrix_product(
        [*m, *k, *n],
        &mut cells,
        || Ok((ContractionCheckpoint::new(), numeric_identity(ty, false)?)),
        |i, j| (left.value(i), right.value(j)),
        |checkpoint, x, y| numeric_multiply(checkpoint, x, y, ty),
        |sum, product| scalar_binary(CoreOp::Add, sum, product, ty),
    )
    .map_err(|message| error(span, message))?;
    Dense::pack_values_reserved(shape, cells, lease, span)
}
