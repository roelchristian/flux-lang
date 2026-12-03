//! Strict distribution grids and version-1 sample draws. Buffers and the
//! successor state stay private until the whole ordered batch succeeds.
use super::{pair, probability, probability_failure, random, real, success};
use crate::hir_eval::{
    array::{checked_volume, Dense},
    as_seq, error, exact_index, invariant,
    resources::{self, SharedValues, TrackedVec},
    CoreOp, Eval, Span, R, V,
};
use probability::{Distribution, ProbabilityError, Work};

enum Cells {
    Boxed(TrackedVec<V>),
    Packed(TrackedVec<f64>),
}

impl Cells {
    fn new(len: usize, dense: bool, span: Span) -> R<Self> {
        let fault = |reason| error(span, reason);
        if dense && resources::optimized() {
            Ok(Self::Packed(
                TrackedVec::try_with_capacity(len).map_err(fault)?,
            ))
        } else {
            Ok(Self::Boxed(
                TrackedVec::try_with_capacity(len).map_err(fault)?,
            ))
        }
    }

    fn push(&mut self, cell: f64, span: Span) -> R<()> {
        match self {
            Self::Boxed(cells) => cells.try_push(V::Real(cell)),
            Self::Packed(cells) => cells.try_push(cell),
        }
        .map_err(|reason| error(span, reason))
    }

    fn complete(self, shape: Option<&[usize]>, span: Span) -> R<V> {
        match (self, shape) {
            (Self::Boxed(cells), None) => Ok(V::Sequence(SharedValues::from_tracked(cells))),
            (Self::Boxed(cells), Some(shape)) => {
                let (cells, lease) = cells.into_parts();
                Dense::pack_values_reserved(shape.into(), cells, lease, span)
            }
            (Self::Packed(cells), Some(shape)) => {
                let (cells, lease) = cells.into_parts();
                Dense::pack_real_reserved(shape.into(), cells, lease, span)
            }
            (Self::Packed(_), None) => Err(invariant(span, "packed statistical result lost shape")),
        }
    }
}

enum Observations<'a> {
    Sequence(&'a [V]),
    Packed(&'a [f64]),
    Logical(&'a Dense),
}

impl Observations<'_> {
    fn at(&self, index: usize, span: Span) -> R<f64> {
        match self {
            Self::Sequence(cells) => real(&cells[index], span),
            Self::Packed(cells) => Ok(cells[index]),
            Self::Logical(cells) => real(&cells.value(index), span),
        }
    }
}

pub(super) fn evaluate(
    op: CoreOp,
    distribution: Distribution,
    points: &V,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let (storage, len, shape) = match points {
        V::Sequence(points) => (Observations::Sequence(points), points.len(), None),
        V::Dense(points) => (
            points
                .real_slice()
                .map_or(Observations::Logical(points), Observations::Packed),
            checked_volume(points.shape()).map_err(|why| error(span, why))?,
            Some(points.shape()),
        ),
        _ => {
            return Err(invariant(
                span,
                "checked distribution grid needs a collection",
            ))
        }
    };
    if len > resources::limits().max_elements {
        return Err(error(
            span,
            "distribution grid exceeds the collection limit",
        ));
    }
    let mut output = Cells::new(len, shape.is_some(), span)?;
    for i in 0..len {
        eval.tick(span)?;
        let point = storage.at(i, span)?;
        // Every observation has the scalar operation's independent host
        // iteration ceiling. Only the execution-wide budget is shared.
        let mut work = Work::polled(&eval.fuel, resources::limits().max_numeric_iterations);
        let result = match op {
            CoreOp::DistPdf => distribution.pdf(point),
            CoreOp::DistCdf => distribution.cdf(point, &mut work),
            CoreOp::DistSf => distribution.survival(point, &mut work),
            CoreOp::DistQuantile => distribution.quantile(point, &mut work),
            _ => return Err(invariant(span, "unregistered distribution grid operation")),
        };
        match result {
            Ok(cell) if cell.is_finite() => output.push(cell, span)?,
            result => {
                drop(output);
                return probability_failure(
                    result.err().unwrap_or(ProbabilityError::NonFinite),
                    eval,
                    span,
                );
            }
        }
    }
    output.complete(shape, span).map(success)
}

pub(super) fn sample(
    start: random::State,
    distribution: Distribution,
    dimensions: &V,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let dimensions = as_seq(dimensions).map_err(|why| invariant(span, why))?;
    let mut scratch = [0; crate::core::shape::MAX_RANK];
    let shape = scratch
        .get_mut(..dimensions.len())
        .ok_or_else(|| error(span, "array rank exceeds 16"))?;
    for (width, dimension) in shape.iter_mut().zip(dimensions) {
        *width = exact_index(dimension).map_err(|why| error(span, why))?;
    }
    let volume = checked_volume(shape).map_err(|why| error(span, why))?;
    let mut output = Cells::new(volume, true, span)?;
    let mut state = start;
    for _ in 0..volume {
        eval.tick(span)?;
        let (next, probability) = state.open_real();
        let mut work = Work::polled(&eval.fuel, resources::limits().max_numeric_iterations);
        match distribution.quantile(probability, &mut work) {
            Ok(cell) if cell.is_finite() => {
                output.push(cell, span)?;
                state = next;
            }
            result => {
                drop(output);
                return probability_failure(
                    result.err().unwrap_or(ProbabilityError::NonFinite),
                    eval,
                    span,
                );
            }
        }
    }
    pair(output.complete(Some(shape), span)?, state, span).map(success)
}
