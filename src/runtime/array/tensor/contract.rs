//! Referenced contraction over equally sized pairs of axes.

use super::{
    super::{
        algebra, dense, error, resources, scalar_binary, volume, CoreOp, Dense, Eval, Rc, Span,
        Type, R, V,
    },
    layout::{dims_at, Axes},
    ordered,
};
use std::collections::VecDeque;

/// The common lexical axes, cell shape and ordered output frame. Work,
/// typed callbacks and output allocation are admitted by the caller.
struct Geometry {
    left_axes: Axes,
    right_axes: Axes,
    left_cell: Rc<[usize]>,
    right_frame: Rc<[usize]>,
    shape: Rc<[usize]>,
    len: usize,
}
impl Geometry {
    fn admit(
        left_axes: &V,
        right_axes: &V,
        left: &Dense,
        right: &Dense,
        mismatch: &'static str,
        span: Span,
    ) -> R<Self> {
        let left_axes = Axes::parse(left_axes, left.shape().len(), span)?;
        let right_axes = Axes::parse(right_axes, right.shape().len(), span)?;
        let left_cell = dims_at(left.shape(), left_axes.selected());
        let right_cell = dims_at(right.shape(), right_axes.selected());
        if left_cell != right_cell {
            return Err(error(span, mismatch));
        }

        let left_frame = dims_at(left.shape(), left_axes.remaining());
        let right_frame = dims_at(right.shape(), right_axes.remaining());
        let shape: Rc<[usize]> = left_frame
            .iter()
            .chain(right_frame.iter())
            .copied()
            .collect();
        let len = volume(&shape, span)?;
        Ok(Self {
            left_axes,
            right_axes,
            left_cell,
            right_frame,
            shape,
            len,
        })
    }
}

pub(super) fn contract(
    left_axes: &V,
    right_axes: &V,
    left: &Dense,
    right: &Dense,
    element: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let Geometry {
        left_axes,
        right_axes,
        left_cell,
        right_frame,
        shape,
        len,
    } = Geometry::admit(
        left_axes,
        right_axes,
        left,
        right,
        "arr.contract paired axes must have matching dimensions",
        span,
    )?;
    if len == 0 {
        return Dense::pack(shape, [].into(), span);
    }
    let right_count = volume(&right_frame, span)?;
    let width = volume(&left_cell, span)?;
    // Empty cells still produce an admitted value per lane, even though
    // there is no multiply-accumulate work.
    let work = len
        .checked_mul(width.max(1))
        .ok_or_else(|| error(span, "prototype execution limit exhausted"))?;
    eval.charge_work(work, span)?;

    let left = ordered::view(left, &left_axes, span)?;
    let left = dense(&left, span)?;
    let right = ordered::view(right, &right_axes, span)?;
    let right = dense(&right, span)?;
    let lease = resources::reserve_for::<V>(len).map_err(|e| error(span, e))?;
    let mut output = Vec::with_capacity(len);
    let checkpoint = crate::hir_eval::cancellation::Periodic::new();
    for index in 0..len {
        checkpoint.step().map_err(|e| error(span, e))?;
        let l = index / right_count;
        let r = index % right_count;
        let value = if left_cell.is_empty() {
            // Tensor product, not a one-element sum. An initial +0 would
            // incorrectly erase negative zero in a real scalar product.
            scalar_binary(CoreOp::Mul, left.value(l), right.value(r), element)
        } else {
            algebra::contracted(
                ordered::lane(left, l, width),
                ordered::lane(right, r, width),
                element,
            )
        };
        output.push(value.map_err(|e| error(span, e))?);
    }
    Dense::pack_values_reserved(shape, output, lease, span)
}

/// Ordered generic contraction. A cell finishes mapping its paired
/// elements before reducing, so a later mapping diagnostic in the cell
/// cannot be replaced by an earlier failure in the reducer.
pub(super) fn derived(
    (left_axes, left, left_ty): (&V, &Dense, &Type),
    (right_axes, right, right_ty): (&V, &Dense, &Type),
    (reduce, pair, item): (&V, &V, &Type),
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let mut work = DerivedContraction::new(left_axes, right_axes, left, right, eval, span)?;
    let mut returned = None;
    loop {
        returned = Some(match work.advance(returned, span)? {
            DerivedStep::Pair([a, b]) => {
                eval.apply_dyadic(pair, (a, left_ty), (b, right_ty), item, span)?
            }
            DerivedStep::Fold([a, b]) => {
                eval.apply_dyadic(reduce, (a, item), (b, item), item, span)?
            }
            DerivedStep::Done => return work.finish(span),
        });
    }
}

pub(in crate::hir_eval) enum DerivedStep {
    Pair([V; 2]),
    Fold([V; 2]),
    Done,
}

pub(in crate::hir_eval) struct DerivedContraction {
    shape: Rc<[usize]>,
    cells: Option<DerivedCells>,
}

#[derive(Clone, Copy)]
enum Phase {
    Start,
    Map,
    Reduce,
}

struct DerivedCells {
    left: Rc<Dense>,
    right: Rc<Dense>,
    width: usize,
    right_count: usize,
    len: usize,
    cell: usize,
    pair: usize,
    left_start: usize,
    right_start: usize,
    phase: Phase,
    output: Vec<V>,
    mapped: VecDeque<V>,
    checkpoint: crate::hir_eval::cancellation::Periodic,
    lease: resources::MemoryReservation,
    _scratch: resources::MemoryReservation,
}

impl DerivedContraction {
    pub(in crate::hir_eval) fn new(
        left_axes: &V,
        right_axes: &V,
        left: &Dense,
        right: &Dense,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<Self> {
        let Geometry {
            left_axes,
            right_axes,
            left_cell,
            right_frame,
            shape,
            len,
        } = Geometry::admit(
            left_axes,
            right_axes,
            left,
            right,
            "paired contraction axes must have matching dimensions",
            span,
        )?;
        if len == 0 {
            return Ok(Self { shape, cells: None });
        }
        let width = volume(&left_cell, span)?;
        let work = width
            .checked_mul(2)
            .and_then(|w| len.checked_mul(w.max(1)))
            .ok_or_else(|| error(span, "prototype execution limit exhausted"))?;
        eval.charge_work(work, span)?;
        let right_count = volume(&right_frame, span)?;
        let V::Dense(left) = ordered::view(left, &left_axes, span)? else {
            return Err(super::super::invariant(
                span,
                "contraction lost its left view",
            ));
        };
        let V::Dense(right) = ordered::view(right, &right_axes, span)? else {
            return Err(super::super::invariant(
                span,
                "contraction lost its right view",
            ));
        };
        let lease = resources::reserve_for::<V>(len).map_err(|why| error(span, why))?;
        let scratch = resources::reserve_for::<V>(width).map_err(|why| error(span, why))?;
        Ok(Self {
            shape,
            cells: Some(DerivedCells {
                left,
                right,
                width,
                right_count,
                len,
                cell: 0,
                pair: 0,
                left_start: 0,
                right_start: 0,
                phase: Phase::Start,
                output: Vec::with_capacity(len),
                mapped: VecDeque::with_capacity(width),
                checkpoint: crate::hir_eval::cancellation::Periodic::new(),
                lease,
                _scratch: scratch,
            }),
        })
    }

    pub(in crate::hir_eval) fn advance(
        &mut self,
        returned: Option<V>,
        span: Span,
    ) -> R<DerivedStep> {
        let Some(cells) = &mut self.cells else {
            return Ok(DerivedStep::Done);
        };
        cells.advance(returned, span)
    }

    pub(in crate::hir_eval) fn finish(self, span: Span) -> R<V> {
        if let Some(cells) = self.cells {
            return Dense::pack_values_reserved(self.shape, cells.output, cells.lease, span);
        }
        Dense::pack(self.shape, [].into(), span)
    }
}

impl DerivedCells {
    fn advance(&mut self, mut returned: Option<V>, span: Span) -> R<DerivedStep> {
        loop {
            match self.phase {
                Phase::Start if self.cell == self.len => return Ok(DerivedStep::Done),
                Phase::Start => {
                    self.checkpoint.step().map_err(|why| error(span, why))?;
                    self.pair = 0;
                    self.left_start = self.cell / self.right_count * self.width;
                    self.right_start = self.cell % self.right_count * self.width;
                    self.phase = Phase::Map;
                }
                Phase::Map => {
                    if let Some(value) = returned.take() {
                        self.mapped.push_back(value);
                    }
                    if self.pair < self.width {
                        // As in the reference loop, read both mapped operands
                        // before the periodic checkpoint, then start the callback.
                        let left = self.left.value(self.left_start + self.pair);
                        let right = self.right.value(self.right_start + self.pair);
                        self.checkpoint.step().map_err(|why| error(span, why))?;
                        self.pair += 1;
                        return Ok(DerivedStep::Pair([left, right]));
                    }
                    returned = self.mapped.pop_front();
                    self.phase = Phase::Reduce;
                }
                Phase::Reduce => {
                    if let Some(value) = self.mapped.pop_front() {
                        self.checkpoint.step().map_err(|why| error(span, why))?;
                        let acc = returned.take().ok_or_else(|| {
                            super::super::invariant(
                                span,
                                "contraction lost its checked accumulator",
                            )
                        })?;
                        return Ok(DerivedStep::Fold([acc, value]));
                    }
                    self.output.push(V::Optional(returned.take().map(Rc::new)));
                    self.cell += 1;
                    self.phase = Phase::Start;
                }
            }
        }
    }
}
