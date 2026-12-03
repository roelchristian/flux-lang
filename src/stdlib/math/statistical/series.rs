//! Series transforms, causal filters, and linear-time sliding statistics.
use super::*;
use crate::hir_eval::order as compare;
use std::collections::VecDeque;

struct Shifted {
    origin: Q,
    sum: Q,
    squares: Q,
}

impl Shifted {
    fn new(origin: Q) -> Self {
        Self {
            origin,
            sum: Q::zero(),
            squares: Q::zero(),
        }
    }

    fn push(&mut self, dx: &Q, variance: bool, ar: Arithmetic) -> NumericResult<()> {
        self.sum = ar.add(&self.sum, dx)?;
        if variance {
            self.squares = ar.add(&self.squares, &ar.square(dx)?)?;
        }
        Ok(())
    }

    fn pop(&mut self, dx: &Q, variance: bool, ar: Arithmetic) -> NumericResult<()> {
        self.sum = ar.sub(&self.sum, dx)?;
        if variance {
            self.squares = ar.sub(&self.squares, &ar.square(dx)?)?;
        }
        Ok(())
    }

    fn result(&self, op: CoreOp, n: &Q, ar: Arithmetic) -> NumericResult<V> {
        use CoreOp::*;
        let result = match op {
            StatCumsum | StatRollsum => ar.check(&self.origin * n + &self.sum)?,
            StatCummean | StatRollmean => ar.add(&self.origin, &ar.div(&self.sum, n)?)?,
            StatCumvar | StatRollvar => ar.div(
                &moments::center_product(&self.squares, &self.sum, &self.sum, n, ar)?,
                n,
            )?,
            _ => return Err("invalid checked time-series accumulator"),
        };
        ar.value(result)
    }
}

pub(super) fn cumulative(
    op: CoreOp,
    xs: Series<'_>,
    ar: Arithmetic,
    call: &mut Call<'_, '_>,
) -> R<V> {
    use CoreOp::*;
    let Some(first) = xs.first() else {
        return Ok(empty_values());
    };
    call.work(xs.len(), 3)?;
    let (mut out, output_lease) = call.vec(xs.len())?;
    if matches!(op, StatCummin | StatCummax) {
        let mut best = first;
        for item in xs.iter() {
            let order = call.number(compare(&item, &best))?;
            if (op == StatCummin && order.is_lt()) || (op == StatCummax && order.is_gt()) {
                best = item;
            }
            out.push(best.as_ref().clone());
        }
    } else {
        let mut m = Shifted::new(call.number(ar.read(&first))?);
        let variance = op == StatCumvar;
        for (i, item) in xs.iter().enumerate() {
            let delta = call.number(ar.read(&item).and_then(|x| ar.sub(&x, &m.origin)))?;
            call.number(m.push(&delta, variance, ar))?;
            out.push(call.number(m.result(op, &q(i + 1), ar))?);
        }
    }
    Ok(values(out, output_lease))
}

pub(super) fn transform(
    op: CoreOp,
    xs: Series<'_>,
    ar: Arithmetic,
    call: &mut Call<'_, '_>,
) -> R<V> {
    use CoreOp::*;
    if xs.is_empty() {
        return Ok(if op == StatCenter {
            empty_values()
        } else {
            opt(None)
        });
    }
    call.work(xs.len(), 4)?;
    let (center, divisor) = if op == StatNormalize {
        let (lo, hi) = call.number(order::bounds(xs, ar))?;
        let range = call.number(ar.sub(&hi, &lo))?;
        (lo, range)
    } else {
        let center = call.number(moments::mean(xs, ar))?;
        let divisor = if op == StatCenter {
            Q::one()
        } else {
            call.number(
                moments::deviations(xs, &center, ar).and_then(|n| ar.div(&n, &q(xs.len()))),
            )?
        };
        (if op == StatScale { Q::zero() } else { center }, divisor)
    };
    if divisor.is_zero() {
        return Ok(opt(None));
    }
    let (mut out, output_lease) = call.vec(xs.len())?;
    for x in xs.iter() {
        let x = call.number(ar.read(&x).and_then(|x| ar.sub(&x, &center)))?;
        out.push(
            call.number(match op {
                StatCenter => ar.value(x),
                StatNormalize => ar.div(&x, &divisor).and_then(|value| ar.value(value)),
                // Calculate the scale-free quotient before its square root, so
                // a tiny/huge data magnitude cannot spuriously divide by zero or
                // overflow when the normalized value itself is representable.
                StatScale | StatStandardize => ar
                    .square(&x)
                    .and_then(|x| ar.div(&x, &divisor))
                    .and_then(|ratio| signed_sqrt(&ratio, x.is_negative())),
                _ => return Err(call.fail("invalid checked statistical transformation")),
            })?,
        );
    }
    let out = values(out, output_lease);
    Ok(if op == StatCenter { out } else { some(out) })
}

fn rolling_extrema(
    op: CoreOp,
    window: usize,
    xs: Series<'_>,
    out: &mut Vec<V>,
    call: &Call<'_, '_>,
) -> R<()> {
    let _deque = call.number(resources::reserve_for::<usize>(window))?;
    let mut deque = VecDeque::<usize>::new();
    deque
        .try_reserve_exact(window)
        .map_err(|_| call.fail("statistics allocation exceeded host resources"))?;
    for (i, x) in xs.iter().enumerate() {
        if i >= window && deque.front().is_some_and(|slot| *slot == i - window) {
            deque.pop_front();
        }
        while let Some(&slot) = deque.back() {
            let order = call.number(compare(&x, &xs.at(slot)))?;
            if (op == CoreOp::StatRollmin && order.is_lt())
                || (op == CoreOp::StatRollmax && order.is_gt())
            {
                deque.pop_back();
            } else {
                break;
            }
        }
        deque.push_back(i);
        if i + 1 >= window {
            out.push(xs.at(deque[0]).into_owned());
        }
    }
    Ok(())
}

pub(super) fn rolling(
    op: CoreOp,
    window: usize,
    xs: Series<'_>,
    ar: Arithmetic,
    call: &mut Call<'_, '_>,
) -> R<V> {
    use CoreOp::*;
    if window > xs.len() {
        return Ok(empty_values());
    }
    call.work(xs.len(), 4)?;
    let (mut out, output_lease) = call.vec(xs.len() - window + 1)?;
    if matches!(op, StatRollmin | StatRollmax) {
        rolling_extrema(op, window, xs, &mut out, call)?;
    } else if window == 1 && op == StatRollvar {
        // A singleton has exactly zero spread regardless of magnitude, so
        // avoid squaring differences from the original accumulator origin.
        out.resize(xs.len(), call.number(ar.value(Q::zero()))?);
    } else {
        let variance = op == StatRollvar;
        let n = q(window);
        let mut m = Shifted::new(call.number(ar.read(&xs.at(0)))?);
        for (i, x) in xs.iter().enumerate() {
            if i >= window {
                let dx = call.number(
                    ar.read(&xs.at(i - window))
                        .and_then(|x| ar.sub(&x, &m.origin)),
                )?;
                call.number(m.pop(&dx, variance, ar))?;
            }
            let dx = call.number(ar.read(&x).and_then(|x| ar.sub(&x, &m.origin)))?;
            call.number(m.push(&dx, variance, ar))?;
            if i + 1 >= window {
                out.push(call.number(m.result(op, &n, ar))?);
            }
        }
    }
    Ok(values(out, output_lease))
}

pub(super) fn rolling_correlation(
    window: usize,
    xs: Series<'_>,
    ys: Series<'_>,
    ar: Arithmetic,
    call: &mut Call<'_, '_>,
) -> R<V> {
    if window > xs.len() {
        return Ok(empty_values());
    }
    call.work(xs.len(), 8)?;
    let (mut out, output_lease) = call.vec(xs.len() - window + 1)?;
    if window == 1 {
        out.resize(xs.len(), opt(None));
        return Ok(values(out, output_lease));
    }
    let mut mx = Shifted::new(call.number(ar.read(&xs.at(0)))?);
    let mut my = Shifted::new(call.number(ar.read(&ys.at(0)))?);
    let mut cross = Q::zero();
    let n = q(window);
    for i in 0..xs.len() {
        let delta = |values: Series<'_>, origin: &Q, j| {
            call.number(ar.read(&values.at(j)).and_then(|x| ar.sub(&x, origin)))
        };
        if i >= window {
            let x = delta(xs, &mx.origin, i - window)?;
            let y = delta(ys, &my.origin, i - window)?;
            call.number(mx.pop(&x, true, ar))?;
            call.number(my.pop(&y, true, ar))?;
            cross = call.number(ar.mul(&x, &y).and_then(|product| ar.sub(&cross, &product)))?;
        }
        let x = delta(xs, &mx.origin, i)?;
        let y = delta(ys, &my.origin, i)?;
        call.number(mx.push(&x, true, ar))?;
        call.number(my.push(&y, true, ar))?;
        cross = call.number(ar.mul(&x, &y).and_then(|product| ar.add(&cross, &product)))?;
        if i + 1 >= window {
            let center =
                |product, sx, sy| call.number(moments::center_product(product, sx, sy, &n, ar));
            let cross = center(&cross, &mx.sum, &my.sum)?;
            let xx = center(&mx.squares, &mx.sum, &mx.sum)?;
            let yy = center(&my.squares, &my.sum, &my.sum)?;
            out.push(call.number(moments::correlate(&cross, &xx, &yy, ar))?);
        }
    }
    Ok(values(out, output_lease))
}

pub(super) fn lagged(
    op: CoreOp,
    offset: usize,
    xs: Series<'_>,
    ar: Arithmetic,
    call: &mut Call<'_, '_>,
) -> R<V> {
    use CoreOp::*;
    let (mut output, output_lease) = call.vec(if op == StatDiff {
        xs.len().saturating_sub(offset)
    } else {
        xs.len()
    })?;
    call.work(xs.len(), 2)?;
    match op {
        StatLag | StatLead => {
            for i in 0..xs.len() {
                let paired = if op == StatLag {
                    i.checked_sub(offset)
                } else {
                    i.checked_add(offset)
                };
                let value = paired.and_then(|i| xs.get(i)).map(Cow::into_owned);
                output.push(opt(value));
            }
        }
        StatDiff => {
            for (current, lagged) in xs.iter().skip(offset).zip(xs.iter()) {
                let delta = call.number(
                    ar.read(&current)
                        .and_then(|x| ar.sub(&x, &ar.read(&lagged)?)),
                )?;
                output.push(call.number(ar.value(delta))?);
            }
        }
        _ => return Err(call.fail("invalid checked lag operation")),
    }
    Ok(values(output, output_lease))
}

pub(super) fn autocorrelation(
    op: CoreOp,
    lag: usize,
    xs: Series<'_>,
    ar: Arithmetic,
) -> NumericResult<V> {
    if lag >= xs.len() {
        return Ok(opt(None));
    }
    let mean = moments::mean(xs, ar)?;
    let mut cross = Q::zero();
    for (a, b) in xs.iter().skip(lag).zip(xs.iter()) {
        let a = ar.sub(&ar.read(&a)?, &mean)?;
        let b = ar.sub(&ar.read(&b)?, &mean)?;
        cross = ar.add(&cross, &ar.mul(&a, &b)?)?;
    }
    if op == CoreOp::StatAutocov {
        Ok(some(ar.value(ar.div(&cross, &q(xs.len()))?)?))
    } else {
        let sumsquares = moments::deviations(xs, &mean, ar)?;
        if sumsquares.is_zero() {
            Ok(opt(None))
        } else {
            Ok(some(real(&ar.div(&cross, &sumsquares)?)?))
        }
    }
}

pub(super) fn ewma(alpha: &Q, xs: Series<'_>, ar: Arithmetic, call: &mut Call<'_, '_>) -> R<V> {
    let Some(first) = xs.first() else {
        return Ok(empty_values());
    };
    call.work(xs.len(), 4)?;
    let (mut output, output_lease) = call.vec(xs.len())?;
    let mut state = call.number(ar.read(&first))?;
    let rest = call.number(ar.sub(&Q::one(), alpha))?;
    output.push(call.number(ar.value(state.clone()))?);
    for next in xs.iter().skip(1) {
        let x = call.number(ar.read(&next))?;
        // Convex evaluation, rather than the overflow-prone prev + a*(x-prev).
        state = call.number(
            ar.mul(&x, alpha)
                .and_then(|x| ar.add(&x, &ar.mul(&state, &rest)?)),
        )?;
        let value = call.number(ar.value(state.clone()))?;
        if ar.is_real() {
            // The finite-state recurrence uses the emitted binary64 state.
            // Exact binary64 input weights can have denominators through
            // 2^1074; never grow them in unbounded precision over samples.
            state = call.number(ar.read(&value))?;
        }
        output.push(value);
    }
    Ok(values(output, output_lease))
}
