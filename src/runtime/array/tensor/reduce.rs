//! Ordered checked reductions over a list of axes.

use super::{
    super::{
        as_seq, error, invariant, numeric_reduce, resources, volume, CoreOp, Dense, Eval, Rc, Span,
        Type, R, V,
    },
    layout::{dims_at, Axes},
    ordered,
};

#[derive(Clone, Copy)]
enum Reduction<'a> {
    Unseeded {
        callback: &'a V,
    },
    Seeded {
        callback: &'a V,
        seed: &'a V,
        accumulator: &'a Type,
    },
    Sum,
}

pub(super) fn reduce(
    axes: &V,
    callback: &V,
    input: &Dense,
    item: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    along(
        axes,
        input,
        item,
        Reduction::Unseeded { callback },
        eval,
        span,
    )
}

pub(super) fn fold(
    axes: &V,
    callback: &V,
    seed: &V,
    input: &Dense,
    (item, accumulator): (&Type, &Type),
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    along(
        axes,
        input,
        item,
        Reduction::Seeded {
            callback,
            seed,
            accumulator,
        },
        eval,
        span,
    )
}

fn along(
    axes: &V,
    input: &Dense,
    item: &Type,
    reduction: Reduction<'_>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let mut lanes =
        ReductionLanes::new(axes, input, matches!(reduction, Reduction::Sum), eval, span)?;
    while let Some(lane) = lanes.begin(span)? {
        let value = {
            let mut items = lanes.items(lane);
            match reduction {
                Reduction::Unseeded { callback } => {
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
                Reduction::Sum => {
                    numeric_reduce(CoreOp::Sum, items, item).map_err(|e| error(span, e))?
                }
                Reduction::Seeded {
                    callback,
                    seed,
                    accumulator,
                } => items.try_fold(seed.clone(), |acc, value| {
                    eval.apply_dyadic(
                        callback,
                        (acc, accumulator),
                        (value, item),
                        accumulator,
                        span,
                    )
                })?,
            }
        };
        lanes.push(value);
    }
    lanes.finish(span)
}

pub(in crate::hir_eval) struct AxisLane(std::ops::Range<usize>);

pub(in crate::hir_eval) struct ReductionLanes {
    shape: Rc<[usize]>,
    view: Option<Rc<Dense>>,
    lanes: usize,
    width: usize,
    next: usize,
    output: Vec<V>,
    lease: Option<resources::MemoryReservation>,
    checkpoint: crate::hir_eval::cancellation::Periodic,
}

impl ReductionLanes {
    pub(in crate::hir_eval) fn new(
        axes: &V,
        input: &Dense,
        wildcard_sum: bool,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<Self> {
        let axes = if wildcard_sum && as_seq(axes).map_err(|why| invariant(span, why))?.is_empty() {
            Axes::all(input.shape().len())
        } else {
            Axes::parse(axes, input.shape().len(), span)?
        };
        let shape = dims_at(input.shape(), axes.remaining());
        let lanes = volume(&shape, span)?;
        // A zero frame needs no cell volume, even when multiplying the
        // inaccessible trailing dimensions would exceed the limit.
        let (view, width, lease) = if lanes == 0 {
            (None, 0, None)
        } else {
            let width = volume(&dims_at(input.shape(), axes.selected()), span)?;
            let work = input
                .len()
                .checked_add(lanes)
                .ok_or_else(|| error(span, "prototype execution limit exhausted"))?;
            eval.charge_work(work, span)?;
            let V::Dense(view) = ordered::view(input, &axes, span)? else {
                return Err(invariant(span, "axis reduction lost its ordered view"));
            };
            let lease = resources::reserve_for::<V>(lanes).map_err(|why| error(span, why))?;
            (Some(view), width, Some(lease))
        };
        Ok(Self {
            shape,
            view,
            lanes,
            width,
            next: 0,
            lease,
            output: Vec::with_capacity(lanes),
            checkpoint: crate::hir_eval::cancellation::Periodic::new(),
        })
    }

    pub(in crate::hir_eval) fn begin(&mut self, span: Span) -> R<Option<AxisLane>> {
        if self.next == self.lanes {
            return Ok(None);
        }
        self.checkpoint.step().map_err(|why| error(span, why))?;
        let start = self.next * self.width;
        self.next += 1;
        Ok(Some(AxisLane(start..start + self.width)))
    }

    pub(in crate::hir_eval) fn take(&self, lane: &mut AxisLane) -> Option<V> {
        lane.0.next().map(|index| self.value(index))
    }

    fn items(&self, lane: AxisLane) -> impl Iterator<Item = V> + '_ {
        lane.0.map(|index| self.value(index))
    }

    fn value(&self, index: usize) -> V {
        self.view
            .as_ref()
            .expect("nonempty reduction lanes have a view")
            .value(index)
    }

    pub(in crate::hir_eval) fn push(&mut self, value: V) {
        self.output.push(value);
    }

    pub(in crate::hir_eval) fn finish(self, span: Span) -> R<V> {
        if let Some(lease) = self.lease {
            Dense::pack_values_reserved(self.shape, self.output, lease, span)
        } else {
            Dense::pack(self.shape, [].into(), span)
        }
    }
}

// Empty descriptor is reserved for the authored wildcard. Single-axis
// authored sums keep the old specialized kernel; these lanes are reduced
// once, from the additive identity, in the written axis order.
pub(super) fn sum(
    selected: &V,
    input: &Dense,
    item: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    along(selected, input, item, Reduction::Sum, eval, span)
}
