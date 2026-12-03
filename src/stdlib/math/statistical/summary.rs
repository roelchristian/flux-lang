//! A fixed descriptive record with one unweighted moment pass (binary64)
//! or the existing guarded centered exact passes, then one stable ordering.
use super::*;
use crate::builtins::MOMENTA_FIELDS;

pub(super) fn describe(xs: Series<'_>, ar: Arithmetic, call: &mut Call<'_, '_>) -> R<V> {
    let count = call.number(wide::guard_value(natural(xs.len())))?;
    let ([mean, variance, sd], [min, max, q1, median, q3]) = if xs.is_empty() {
        (
            std::array::from_fn(|_| opt(None)),
            std::array::from_fn(|_| opt(None)),
        )
    } else {
        // Preserve independently checked exact centered operations: merging
        // raw exact-domain sums could introduce a new intermediate bit limit.
        call.work(xs.len(), 2)?;
        let summary = {
            // Keep dyadic scratch leased through final conversion, but
            // release it before opening the independently owned sorter.
            let (_scratch, mean, variance) = if ar.is_real() {
                let (mean, variance, scratch) = dyadic::collect(xs, call)?;
                (Some(scratch), mean, variance)
            } else {
                let mean = call.number(moments::mean(xs, ar))?;
                let sum = call.number(moments::deviations(xs, &mean, ar))?;
                let variance = call.number(ar.div(&sum, &q(xs.len())))?;
                (None, mean, variance)
            };
            [
                some(call.number(ar.value(mean))?),
                some(call.number(ar.value(variance.clone()))?),
                some(call.number(signed_sqrt(&variance, false))?),
            ]
        };
        (summary, order::five_number(xs, ar, call)?)
    };
    let entries = [count, mean, variance, sd, min, max, q1, median, q3];
    Ok(V::named_record(resources::SharedValues::try_named(
        entries.len(),
        MOMENTA_FIELDS.into_iter().map(str::len),
        call.span,
        MOMENTA_FIELDS
            .into_iter()
            .zip(entries)
            .map(|(key, value)| Ok((key.into(), value))),
    )?))
}
