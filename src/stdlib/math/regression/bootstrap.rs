//! Deterministic, percentile bootstrap confidence intervals.
use super::{allocate, error, inference, invalid, real, resources, Eval, Result, Span, V};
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

pub(super) fn interval(args: &[V], eval: &mut Eval<'_>, span: Span) -> Result<V> {
    let [seed, replicates, confidence, callback, data] = args else {
        return Err(invariant(span, "invalid checked bootstrap operands").into());
    };
    let state0 = state(seed, span)?;
    let repetitions = exact_index(replicates)
        .map_err(|_| invalid("bootstrap replicate count is outside the host range"))?;
    let confidence = inference::level(confidence, span)?;
    let data = inference::sample(data, span)?;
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
    // The interpreter may retain each callback's original argument frame
    // until evaluation ends. Pre-admit all generated sample payloads, not
    // just the one temporary contiguous Vec now being turned into an Rc.
    let all_cells = volume
        .checked_add(data.len())
        .ok_or_else(|| error(span, "bootstrap sample storage exceeds host limits"))?;
    let mut samples = resources::reserve_for::<V>(all_cells).map_err(|why| error(span, why))?;
    let (mut estimates, _estimates) = allocate(repetitions, 0.0, span)?;
    let population = u64::try_from(data.len())
        .map_err(|_| error(span, "bootstrap population exceeds host limits"))?;
    let mut sampler = Sampler::new(
        state0,
        Limits {
            max_words: eval.fuel.remaining(),
            max_elements: host.max_elements,
            max_bytes: resources::available_memory(),
        },
    );
    let real_type = Type::Prim(Prim::R);
    let input_type = Type::Seq(Box::new(real_type.clone()));
    for estimate in &mut estimates {
        let previous_words = sampler.words_used();
        let lease = samples
            .split_for::<V>(data.len())
            .map_err(|why| error(span, why))?;
        let sample = SharedValues::try_build_with_slots(
            data.len(),
            (0..data.len()).map(|_| {
                let index = sampler.index(population).map_err(|fault| match fault {
                    RandomError::Budget | RandomError::Allocation => {
                        error(span, "bootstrap random word budget exceeded")
                    }
                    _ => invariant(span, "bootstrap sampler rejected a checked population"),
                })?;
                Ok(data[(index - 1) as usize].clone())
            }),
            lease,
            |why| error(span, why),
        )?;
        eval.charge_work(sampler.words_used() - previous_words, span)?;
        let value = eval.apply_unary(
            callback.clone(),
            V::Sequence(sample),
            input_type.clone(),
            real_type.clone(),
            span,
        )?;
        *estimate = real(&value, span)?;
    }
    estimates.sort_unstable_by(f64::total_cmp);
    let tail = (1.0 - confidence) * 0.5;
    let lo = V::Real(percentile(&estimates, tail));
    let hi = V::Real(percentile(&estimates, 1.0 - tail));
    drop(samples);
    let interval = V::Tuple(SharedValues::try_collect(2, span, [Ok(lo), Ok(hi)])?);
    let next = make_state(sampler.state(), span)?;
    Ok(V::Tuple(SharedValues::try_collect(
        2,
        span,
        [Ok(interval), Ok(next)],
    )?))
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
