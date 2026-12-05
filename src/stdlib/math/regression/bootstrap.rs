//! Deterministic, percentile bootstrap confidence intervals.
use super::{
    allocate, error, finish, inference, invalid, real, resources, Eval, Result, Span, R, V,
};
use crate::hir_eval::{
    exact_index, invariant,
    math::{
        random::{Limits, RandomError, Sampler},
        statistica::{make_state, state},
    },
    resources::SharedValues,
};
use crate::types::{Prim, Type};

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let position = p * (sorted.len() - 1) as f64;
    let i = position.floor() as usize;
    let fraction = position - i as f64;
    if fraction == 0.0 || i + 1 == sorted.len() {
        return sorted[i];
    }
    let a = sorted[i];
    let b = sorted[i + 1];
    // Convex interpolation stays finite even when b-a would overflow.
    if a.is_sign_negative() == b.is_sign_negative() {
        (b - a).mul_add(fraction, a)
    } else {
        a * (1.0 - fraction) + b * fraction
    }
}

pub(in crate::hir_eval) struct Bootstrap {
    data: SharedValues<V>,
    estimates: Vec<f64>,
    _estimates: resources::MemoryReservation,
    next: usize,
    sampler: Sampler,
    population: u64,
    confidence: f64,
}

impl Bootstrap {
    fn start(args: &[V], eval: &mut Eval<'_>, span: Span) -> Result<Self> {
        let [seed, replicates, confidence, _, data] = args else {
            return Err(invariant(span, "invalid checked bootstrap operands").into());
        };
        let state0 = state(seed, span)?;
        let repetitions = exact_index(replicates)
            .map_err(|_| invalid("bootstrap replicate count is outside the host range"))?;
        let confidence = inference::level(confidence, span)?;
        let V::Sequence(data) = data else {
            return Err(invariant(span, "expected a sequence").into());
        };
        if repetitions == 0 || data.is_empty() {
            return Err(invalid(
                "bootstrap requires a nonempty sample and at least one replicate",
            ));
        }
        let host = resources::limits();
        if repetitions > host.max_elements || data.len() > host.max_elements {
            return Err(error(span, "bootstrap exceeds the collection limit").into());
        }
        resources::check_iterations(repetitions).map_err(|why| error(span, why))?;
        let volume = repetitions
            .checked_mul(data.len())
            .ok_or_else(|| error(span, "bootstrap work count exceeds host limits"))?;
        let sort_levels = (usize::BITS - repetitions.leading_zeros()) as usize;
        let units = repetitions
            .checked_mul(sort_levels)
            .and_then(|work| work.checked_add(volume))
            .ok_or_else(|| error(span, "bootstrap work count exceeds host limits"))?;
        eval.charge_work(units, span)?;
        let (estimates, _estimates) = allocate(repetitions, 0.0, span)?;
        let population = u64::try_from(data.len())
            .map_err(|_| error(span, "bootstrap population exceeds host limits"))?;
        let sampler = Sampler::new(
            state0,
            Limits {
                max_words: eval.fuel.remaining(),
                max_elements: host.max_elements,
                max_bytes: resources::available_memory(),
            },
        );
        Ok(Self {
            data: data.clone(),
            estimates,
            _estimates,
            next: 0,
            sampler,
            population,
            confidence,
        })
    }

    fn sample(&mut self, eval: &mut Eval<'_>, span: Span) -> Result<V> {
        let previous_words = self.sampler.words_used();
        // Admit only this sample's live slots. Index draws need no scratch.
        let sample = SharedValues::try_build(
            self.data.len(),
            (0..self.data.len()).map(|_| {
                let index = self
                    .sampler
                    .index(self.population)
                    .map_err(|fault| match fault {
                        RandomError::Budget | RandomError::Allocation => {
                            error(span, "bootstrap random word budget exceeded")
                        }
                        _ => invariant(span, "bootstrap sampler rejected a checked population"),
                    })?;
                Ok(self.data[(index - 1) as usize].clone())
            }),
            |why| error(span, why),
        )?;
        eval.charge_work(self.sampler.words_used() - previous_words, span)?;
        Ok(V::Sequence(sample))
    }

    fn accept(&mut self, value: &V, span: Span) -> Result<()> {
        self.estimates[self.next] = real(value, span)?;
        self.next += 1;
        Ok(())
    }

    fn complete(mut self, span: Span) -> Result<V> {
        let estimates = &mut self.estimates;
        estimates.sort_unstable_by(f64::total_cmp);
        let tail = (1.0 - self.confidence) * 0.5;
        let lo = V::Real(percentile(estimates, tail));
        let hi = V::Real(percentile(estimates, 1.0 - tail));
        let interval = V::Tuple(SharedValues::try_collect(2, span, [Ok(lo), Ok(hi)])?);
        let next = make_state(self.sampler.state(), span)?;
        Ok(V::Tuple(SharedValues::try_collect(
            2,
            span,
            [Ok(interval), Ok(next)],
        )?))
    }
}

pub(super) fn interval(args: &[V], eval: &mut Eval<'_>, span: Span) -> Result<V> {
    let mut bootstrap = Bootstrap::start(args, eval, span)?;
    let callback = &args[3];
    let output = Type::Prim(Prim::R);
    let input = Type::Seq(Box::new(output.clone()));
    while bootstrap.next < bootstrap.estimates.len() {
        let sample = bootstrap.sample(eval, span)?;
        let value = eval.apply_unary(
            callback.clone(),
            sample,
            input.clone(),
            output.clone(),
            span,
        )?;
        bootstrap.accept(&value, span)?;
    }
    bootstrap.complete(span)
}

pub(in crate::hir_eval) enum BootstrapStep {
    Done(V),
    Call(V, Bootstrap),
}

impl BootstrapStep {
    pub(in crate::hir_eval) fn open(args: &[V], eval: &mut Eval<'_>, span: Span) -> R<Self> {
        match Bootstrap::start(args, eval, span) {
            Ok(state) => Self::advance(state, eval, span),
            Err(error) => finish(Err(error), eval, span).map(Self::Done),
        }
    }

    pub(in crate::hir_eval) fn resume(
        mut state: Bootstrap,
        value: V,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<Self> {
        match state.accept(&value, span) {
            Ok(()) => Self::advance(state, eval, span),
            Err(error) => finish(Err(error), eval, span).map(Self::Done),
        }
    }

    fn advance(mut state: Bootstrap, eval: &mut Eval<'_>, span: Span) -> R<Self> {
        if state.next == state.estimates.len() {
            return finish(state.complete(span), eval, span).map(Self::Done);
        }
        match state.sample(eval, span) {
            Ok(sample) => Ok(Self::Call(sample, state)),
            Err(error) => finish(Err(error), eval, span).map(Self::Done),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_interpolates_without_large_difference_overflow() {
        assert_eq!(percentile(&[-f64::MAX, f64::MAX], 0.5), 0.0);
        assert_eq!(percentile(&[0., 10., 20., 30.], 0.25), 7.5);
        assert_eq!(percentile(&[-3.5], 0.74), -3.5);
        assert_eq!(percentile(&[2., 9.], 1.), 9.);
    }
}
