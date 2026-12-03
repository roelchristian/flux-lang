//! Location, dispersion, and covariance, with no binary64 cancellation before
//! the final conversion. Shifted moments also support streaming windows.
use super::*;

pub(super) fn mean(xs: Series<'_>, ar: Arithmetic) -> NumericResult<Q> {
    // Divide the centered sum before adding the origin. This handles means
    // whose ordinary intermediate sum would overflow its exact budget.
    let origin = ar.read(&xs.at(0))?;
    let mut sum = Q::zero();
    for value in xs.iter().skip(1) {
        let dx = ar.sub(&ar.read(&value)?, &origin)?;
        sum = ar.add(&sum, &dx)?;
    }
    ar.add(&origin, &ar.div(&sum, &q(xs.len()))?)
}

pub(super) fn deviations(xs: Series<'_>, center: &Q, ar: Arithmetic) -> NumericResult<Q> {
    let mut squares = Q::zero();
    for value in xs.iter() {
        let dx = ar.sub(&ar.read(&value)?, center)?;
        squares = ar.add(&squares, &ar.square(&dx)?)?;
    }
    Ok(squares)
}

pub(super) fn describe(op: CoreOp, xs: Series<'_>, ar: Arithmetic) -> NumericResult<V> {
    use CoreOp::*;
    let correction = usize::from(matches!(op, StatVars | StatSds));
    if xs.len() <= correction {
        return Ok(opt(None));
    }
    let center = mean(xs, ar)?;
    if op == StatMean {
        return Ok(some(ar.value(center)?));
    }
    let mut squares = Q::zero();
    let mut higher = Q::zero();
    for x in xs.iter() {
        let dx = ar.sub(&ar.read(&x)?, &center)?;
        let square = ar.square(&dx)?;
        squares = ar.add(&squares, &square)?;
        match op {
            StatSkew => higher = ar.add(&higher, &ar.mul(&square, &dx)?)?,
            StatKurt => higher = ar.add(&higher, &ar.square(&square)?)?,
            _ => {}
        }
    }
    let variance = ar.div(&squares, &q(xs.len() - correction))?;
    Ok(match op {
        StatVar | StatVars => some(ar.value(variance)?),
        StatSd | StatSds => some(signed_sqrt(&variance, false)?),
        StatSkew | StatKurt if variance.is_zero() => opt(None),
        StatSkew => {
            let third = ar.div(&higher, &q(xs.len()))?;
            let cube = ar.mul(&variance, &ar.square(&variance)?)?;
            let ratio = ar.div(&ar.square(&third)?, &cube)?;
            some(signed_sqrt(&ratio, third.is_negative())?)
        }
        StatKurt => {
            let fourth = ar.div(&higher, &q(xs.len()))?;
            let raw = ar.div(&fourth, &ar.square(&variance)?)?;
            some(real(&ar.sub(&raw, &q(3))?)?)
        }
        _ => return Err("invalid checked descriptive statistic"),
    })
}

pub(super) fn correlate(
    cross: &Q,
    squares_x: &Q,
    squares_y: &Q,
    ar: Arithmetic,
) -> NumericResult<V> {
    if squares_x.is_zero() || squares_y.is_zero() {
        return Ok(opt(None));
    }
    if cross.is_zero() {
        return Ok(some(V::Real(0.0)));
    }
    // No conversion at the scales of the source samples. Pearson's ratio
    // may be representable even when both variances overflow binary64.
    let ratio = ar.div(&ar.square(cross)?, &ar.mul(squares_x, squares_y)?)?;
    Ok(some(signed_sqrt(&ratio, cross.is_negative())?))
}

pub(super) fn bivariate(
    op: CoreOp,
    xs: Series<'_>,
    ys: Series<'_>,
    ar: Arithmetic,
) -> NumericResult<V> {
    use CoreOp::*;
    let correction = usize::from(op == StatCovs);
    if xs.len() <= correction || (op == StatCor && xs.len() < 2) {
        return Ok(opt(None));
    }
    let center_x = mean(xs, ar)?;
    let center_y = mean(ys, ar)?;
    let mut cross = Q::zero();
    let mut square_x = Q::zero();
    let mut square_y = Q::zero();
    for (x, y) in xs.iter().zip(ys.iter()) {
        let x = ar.sub(&ar.read(&x)?, &center_x)?;
        let y = ar.sub(&ar.read(&y)?, &center_y)?;
        cross = ar.add(&cross, &ar.mul(&x, &y)?)?;
        if op == StatCor {
            square_x = ar.add(&square_x, &ar.square(&x)?)?;
            square_y = ar.add(&square_y, &ar.square(&y)?)?;
        }
    }
    if op == StatCor {
        correlate(&cross, &square_x, &square_y, ar)
    } else {
        Ok(some(ar.value(ar.div(&cross, &q(xs.len() - correction))?)?))
    }
}

pub(super) fn nonnegative(ar: Arithmetic, weight: &V) -> NumericResult<Q> {
    let weight = ar.read(weight)?;
    if weight.is_negative() {
        Err("statistical weights must be nonnegative")
    } else {
        Ok(weight)
    }
}

pub(super) fn weighted(
    op: CoreOp,
    weights: Series<'_>,
    xs: Series<'_>,
    ar: Arithmetic,
) -> NumericResult<V> {
    let mut total = Q::zero();
    let mut sum = Q::zero();
    let mut origin = None;
    for (x, w) in xs.iter().zip(weights.iter()) {
        let w = nonnegative(ar, &w)?;
        if w.is_zero() {
            continue;
        }
        let x = ar.read(&x)?;
        let base = origin.get_or_insert_with(|| x.clone());
        total = ar.add(&total, &w)?;
        sum = ar.add(&sum, &ar.mul(&w, &ar.sub(&x, base)?)?)?;
    }
    let Some(origin) = origin else {
        return Ok(opt(None));
    };
    let center = ar.add(&origin, &ar.div(&sum, &total)?)?;
    if op == CoreOp::StatWmean {
        return Ok(some(ar.value(center)?));
    }
    let mut squares = Q::zero();
    for (x, w) in xs.iter().zip(weights.iter()) {
        let w = ar.read(&w)?;
        if !w.is_zero() {
            let dx = ar.sub(&ar.read(&x)?, &center)?;
            squares = ar.add(&squares, &ar.mul(&w, &ar.square(&dx)?)?)?;
        }
    }
    Ok(some(ar.value(ar.div(&squares, &total)?)?))
}

/// Center a shifted cross-product accumulator, sharing the same operation
/// for variance and covariance. Input shifts need not follow the window.
pub(super) fn center_product(
    product: &Q,
    sx: &Q,
    sy: &Q,
    n: &Q,
    ar: Arithmetic,
) -> NumericResult<Q> {
    ar.sub(product, &ar.mul(&ar.div(sx, n)?, sy)?)
}
