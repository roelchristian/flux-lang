//! Ordered, weighted and count statistics; ties are stable in source order.
use super::*;
use crate::hir_eval::resources::SharedValues;
use crate::hir_eval::{key_with_budget, Key, KEY_WORK_LIMIT};
use std::collections::HashMap;

fn ordered(xs: Series<'_>, ar: Arithmetic, call: &mut Call<'_, '_>) -> R<KeyBuffer<(Q, usize)>> {
    call.sorting(xs.len())?;
    let mut sorted = KeyBuffer::new(call, xs.len())?;
    for (i, x) in xs.iter().enumerate() {
        let x = call.number(ar.read(&x))?;
        sorted.push(call, ratio_bytes(&x), (x, i))?;
    }
    // Explicit source-index ordering keeps ties stable without scratch space.
    sorted.entries.sort_unstable();
    Ok(sorted)
}

fn interpolate(p: &Q, len: usize, at: impl Fn(usize) -> Q, ar: Arithmetic) -> NumericResult<Q> {
    debug_assert!(len != 0);
    let location = ar.mul(p, &q(len - 1))?;
    let lower = location
        .to_integer()
        .to_usize()
        .ok_or("statistical quantile index out of range")?;
    let lo = at(lower);
    if location.is_integer() {
        return Ok(lo);
    }
    let weight = ar.sub(&location, &q(lower))?;
    let interval = ar.sub(&at(lower + 1), &lo)?;
    ar.add(&lo, &ar.mul(&weight, &interval)?)
}

/// Derive all selected quantiles and extrema from one stable workspace.
pub(super) fn five_number(xs: Series<'_>, ar: Arithmetic, call: &mut Call<'_, '_>) -> R<[V; 5]> {
    let sorted = ordered(xs, ar, call)?;
    let point = |a, b| {
        call.number(
            interpolate(&fraction(a, b), sorted.len(), |i| sorted[i].0.clone(), ar)
                .and_then(|n| ar.value(n).map(some)),
        )
    };
    Ok([
        point(0, 1)?,
        point(1, 1)?,
        point(1, 4)?,
        point(1, 2)?,
        point(3, 4)?,
    ])
}

fn fraction(n: usize, d: usize) -> Q {
    Q::new(BigInt::from(n), BigInt::from(d))
}

pub(super) fn quantile(p: &Q, xs: Series<'_>, ar: Arithmetic, call: &mut Call<'_, '_>) -> R<V> {
    if xs.is_empty() {
        return Ok(opt(None));
    }
    let sorted = ordered(xs, ar, call)?;
    call.number(
        interpolate(p, sorted.len(), |i| sorted[i].0.clone(), ar)
            .and_then(|n| ar.value(n).map(some)),
    )
}

fn ranks(
    sorted: &[(Q, usize)],
    output: Arithmetic,
    call: &Call<'_, '_>,
) -> R<(Vec<V>, MemoryReservation)> {
    let (mut result, lease) = call.vec(sorted.len())?;
    result.resize(sorted.len(), V::Unit);
    let mut lo = 0;
    while lo < sorted.len() {
        let mut hi = lo + 1;
        while hi < sorted.len() && sorted[hi].0 == sorted[lo].0 {
            hi += 1;
        }
        // A tied run covers the one-based ranks (lo+1)..=hi.
        let rank = Q::new(BigInt::from(lo + 1) + BigInt::from(hi), BigInt::from(2u8));
        let rank = call.number(output.value(rank))?;
        for (_, i) in &sorted[lo..hi] {
            result[*i] = rank.clone();
        }
        lo = hi;
    }
    Ok((result, lease))
}

pub(super) fn describe(
    op: CoreOp,
    xs: Series<'_>,
    ar: Arithmetic,
    call: &mut Call<'_, '_>,
) -> R<V> {
    use CoreOp::*;
    if xs.is_empty() {
        return Ok(if op == StatRank {
            empty_values()
        } else {
            opt(None)
        });
    }
    let sorted = ordered(xs, ar, call)?;
    let point = |a, b| interpolate(&fraction(a, b), sorted.len(), |i| sorted[i].0.clone(), ar);
    if op == StatRank {
        let (ranks, lease) = ranks(&sorted, Arithmetic::Exact, call)?;
        return Ok(values(ranks, lease));
    }
    let result = match op {
        StatMedian => call.number(point(1, 2))?,
        StatIqr => call.number(ar.sub(&call.number(point(3, 4))?, &call.number(point(1, 4))?))?,
        StatMad => {
            let median = call.number(point(1, 2))?;
            call.sorting(xs.len())?;
            // Reuse the index slots is possible, but transformed ratios may
            // be wider and need their own checked reservations.
            drop(sorted);
            let mut distances = KeyBuffer::new(call, xs.len())?;
            for x in xs.iter() {
                let delta = call
                    .number(ar.read(&x).and_then(|x| ar.sub(&x, &median)))?
                    .abs();
                distances.push(call, ratio_bytes(&delta), delta)?;
            }
            distances.entries.sort_unstable();
            call.number(interpolate(
                &fraction(1, 2),
                distances.len(),
                |i| distances[i].clone(),
                ar,
            ))?
        }
        _ => return Err(call.fail("invalid checked ordered statistic")),
    };
    Ok(some(call.number(ar.value(result))?))
}

pub(super) fn spearman(
    xs: Series<'_>,
    ys: Series<'_>,
    ar: Arithmetic,
    call: &mut Call<'_, '_>,
) -> R<V> {
    if xs.len() < 2 {
        return Ok(opt(None));
    }
    let rank = |call: &mut Call<'_, '_>, xs: Series<'_>| {
        let sorted = ordered(xs, ar, call)?;
        ranks(&sorted, Arithmetic::Real, call)
    };
    let (xr, _xlease) = rank(call, xs)?;
    let (yr, _ylease) = rank(call, ys)?;
    call.work(xs.len(), 4)?;
    call.number(moments::bivariate(
        CoreOp::StatCor,
        Series::Sequence(&xr),
        Series::Sequence(&yr),
        Arithmetic::Real,
    ))
}

pub(super) fn weighted_quantile(
    p: &Q,
    weights: Series<'_>,
    xs: Series<'_>,
    ar: Arithmetic,
    call: &mut Call<'_, '_>,
) -> R<V> {
    call.sorting(xs.len())?;
    let mut sorted = KeyBuffer::new(call, xs.len())?;
    let mut total = Q::zero();
    for (i, (x, w)) in xs.iter().zip(weights.iter()).enumerate() {
        let w = call.number(moments::nonnegative(ar, &w))?;
        if !w.is_zero() {
            total = call.number(ar.add(&total, &w))?;
            let x = call.number(ar.read(&x))?;
            sorted.push(
                call,
                ratio_bytes(&x).saturating_add(ratio_bytes(&w)),
                (x, i, w),
            )?;
        }
    }
    if sorted.is_empty() {
        return Ok(opt(None));
    }
    sorted
        .entries
        .sort_unstable_by(|(a, i, _), (b, j, _)| a.cmp(b).then(i.cmp(j)));
    let target = call.number(ar.mul(p, &total))?;
    let mut cdf = Q::zero();
    for (x, _, w) in sorted.iter() {
        cdf = call.number(ar.add(&cdf, w))?;
        if cdf >= target {
            return Ok(some(call.number(ar.value(x.clone()))?));
        }
    }
    Err(call.fail("invalid statistical cumulative weight"))
}

pub(super) fn frequency(op: CoreOp, xs: Series<'_>, call: &mut Call<'_, '_>) -> R<V> {
    call.work(xs.len(), 2)?;
    // Text keys hash immutable bytes; their allocation leases are not key data.
    #[allow(clippy::mutable_key_type)]
    let mut slots = HashMap::<Key, usize>::new();
    // Reserve the entry payloads and account separately for complex keys.
    let _keys = call.number(resources::reserve_for::<(Key, usize)>(xs.len()))?;
    slots
        .try_reserve(xs.len())
        .map_err(|_| call.fail("statistics allocation exceeded host resources"))?;
    let mut counts = KeyBuffer::<(usize, usize)>::new(call, xs.len())?;
    let mut budget = KEY_WORK_LIMIT;
    for (i, x) in xs.iter().enumerate() {
        let before = budget;
        let key = key_with_budget(&x, &mut budget, 0).ok_or_else(|| {
            call.fail("statistics key exceeds supported hash complexity or resource limit")
        })?;
        if let Some(slot) = slots.get(&key) {
            counts.entries[*slot].1 += 1;
        } else {
            let slot = counts.len();
            counts.push(call, before - budget, (i, 1usize))?;
            slots.insert(key, slot);
        }
    }
    let (mut out, output_lease) = call.vec(counts.len())?;
    match op {
        CoreOp::StatMode => {
            let greatest = counts.iter().map(|&(_, n)| n).max().unwrap_or(0);
            out.extend(
                counts
                    .iter()
                    .filter(|(_, n)| *n == greatest)
                    .map(|&(i, _)| xs.at(i).into_owned()),
            );
        }
        CoreOp::StatFreq => {
            for &(i, n) in counts.iter() {
                out.push(V::Tuple(SharedValues::try_collect(
                    2,
                    call.span,
                    [Ok(xs.at(i).into_owned()), Ok(natural(n))],
                )?));
            }
        }
        _ => return Err(call.fail("invalid checked frequency operation")),
    }
    Ok(values(out, output_lease))
}

pub(super) fn bounds(xs: Series<'_>, ar: Arithmetic) -> NumericResult<(Q, Q)> {
    let mut lo = ar.read(&xs.at(0))?;
    let mut hi = lo.clone();
    for x in xs.iter().skip(1) {
        let x = ar.read(&x)?;
        if x < lo {
            lo = x;
        } else if x > hi {
            hi = x;
        }
    }
    Ok((lo, hi))
}

pub(super) fn histogram(
    bins: usize,
    xs: Series<'_>,
    ar: Arithmetic,
    call: &mut Call<'_, '_>,
) -> R<V> {
    if bins > resources::limits().max_elements {
        return Err(call.fail("statistical histogram exceeds collection element limit"));
    }
    if xs.is_empty() {
        return Ok(empty_values());
    }
    call.work(xs.len(), 3)?;
    call.work(bins, 2)?;
    let (lo, hi) = call.number(bounds(xs, ar))?;
    let range = call.number(ar.sub(&hi, &lo))?;
    let k = q(bins);
    let (mut counts, _counts_lease) = call.vec(bins)?;
    counts.resize(bins, 0usize);
    if range.is_zero() {
        counts[bins - 1] = xs.len();
    } else {
        for x in xs.iter() {
            let index = call.number(
                ar.read(&x)
                    .and_then(|x| ar.sub(&x, &lo))
                    .and_then(|delta| ar.div(&delta, &range))
                    .and_then(|position| ar.mul(&position, &k)),
            )?;
            let index = index.to_integer().to_usize().unwrap_or(bins).min(bins - 1);
            counts[index] += 1;
        }
    }
    let (mut out, output_lease) = call.vec(bins)?;
    let mut left = call.number(ar.value(lo.clone()))?;
    for (i, count) in counts.into_iter().enumerate() {
        let right = if i == bins - 1 {
            hi.clone()
        } else {
            let p = call.number(ar.div(&q(i + 1), &k))?;
            call.number(ar.add(&lo, &ar.mul(&range, &p).map_err(|m| call.fail(m))?))?
        };
        let right = call.number(ar.value(right))?;
        out.push(V::Tuple(SharedValues::try_collect(
            3,
            call.span,
            [Ok(left), Ok(right.clone()), Ok(natural(count))],
        )?));
        left = right;
    }
    Ok(values(out, output_lease))
}
