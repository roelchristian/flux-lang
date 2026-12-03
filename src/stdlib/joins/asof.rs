//! Linear as-of matching over checked exact or finite binary64 keys.
use super::{
    error, input_limit, invariant,
    pairs::{materialize, reserved, Pair, Plan},
    resources, Eval, KeyPlan, Rc, Span, TableSchema, Type, R, V,
};
use crate::{
    hir_eval::{wide, Wide},
    types::Prim,
};
use num_rational::BigRational;
use num_traits::Signed;
use std::cmp::Ordering;

#[derive(Clone, Copy)]
enum Direction {
    Backward,
    Nearest,
    Forward,
}

fn direction(value: &V, span: Span) -> R<Direction> {
    match value {
        V::Exact(n) if n.denominator() == 1 => match n.numerator() {
            -1 => Ok(Direction::Backward),
            0 => Ok(Direction::Nearest),
            1 => Ok(Direction::Forward),
            _ => Err(error(
                span,
                "as-of direction must be -1 (backward), 0 (nearest), or 1 (forward)",
            )),
        },
        V::Wide(_) => Err(error(
            span,
            "as-of direction must be -1 (backward), 0 (nearest), or 1 (forward)",
        )),
        _ => Err(invariant(
            span,
            "as-of direction requires a checked integer",
        )),
    }
}

fn checked_key(value: V, kind: Prim, span: Span) -> R<V> {
    match (&value, kind) {
        (V::Real(x), Prim::R) if x.is_finite() => Ok(value),
        (V::Real(_), Prim::R) => Err(error(span, "as-of keys and tolerance must be finite")),
        (V::Exact(_) | V::Wide(_), Prim::N | Prim::Z | Prim::Q | Prim::D) => Ok(value),
        _ => Err(invariant(
            span,
            "as-of key is not in its checked numeric domain",
        )),
    }
}

fn bits(value: &V) -> u64 {
    match value {
        V::Real(_) => 1_129, // An exact binary64 mantissa and worst dyadic denominator.
        V::Exact(x) => {
            u64::from(u128::BITS - x.numerator().unsigned_abs().leading_zeros())
                + u64::from(u128::BITS - x.denominator().unsigned_abs().leading_zeros())
        }
        V::Wide(x) => match x.repr() {
            Wide::Exact { ratio, .. } => ratio.numer().bits().saturating_add(ratio.denom().bits()),
            Wide::Decimal(decimal) => decimal
                .storage_bits()
                .saturating_add(1 + u64::from(decimal.scale()) * 4),
        },
        _ => unreachable!("checked as-of numeric value"),
    }
}

fn rational(value: &V, span: Span) -> R<BigRational> {
    if let V::Real(r) = value {
        wide::from_real(*r)
    } else {
        wide::ratio(value)
    }
    .map_err(|why| error(span, why))
}

fn exact<T>(
    values: &[&V],
    eval: &mut Eval<'_>,
    span: Span,
    f: impl FnOnce(&[BigRational]) -> T,
) -> R<T> {
    // Products use bounded input precision. Admit scratch before cloning
    // or crossing denominators; comparisons need not materialize a Flux
    // number and do not impose a new output precision requirement.
    let input_bits = values
        .iter()
        .try_fold(0u64, |total, value| total.checked_add(bits(value)))
        .ok_or_else(|| error(span, "as-of comparison exceeds resource limits"))?;
    let bytes = usize::try_from(input_bits.div_ceil(8))
        .ok()
        .and_then(|n| n.checked_mul(12))
        .and_then(|n| n.checked_add(512))
        .ok_or_else(|| error(span, "as-of comparison exceeds resource limits"))?;
    let limbs = usize::try_from(input_bits.div_ceil(64))
        .map_err(|_| error(span, "as-of comparison exceeds resource limits"))?;
    let work = limbs
        .checked_mul(limbs)
        .ok_or_else(|| error(span, "as-of comparison exceeds resource limits"))?;
    eval.charge_work(work.max(1), span)?;
    let _scratch = resources::reserve(bytes).map_err(|why| error(span, why))?;
    let qs = values
        .iter()
        .map(|value| rational(value, span))
        .collect::<R<Vec<_>>>()?;
    Ok(f(&qs))
}

fn order(a: &V, b: &V, eval: &mut Eval<'_>, span: Span) -> R<Ordering> {
    eval.tick(span)?;
    match (a, b) {
        (V::Real(x), V::Real(y)) => x
            .partial_cmp(y)
            .ok_or_else(|| error(span, "as-of keys and tolerance must be finite")),
        (V::Exact(x), V::Exact(y)) => Ok(x.order(*y)),
        _ => exact(&[a, b], eval, span, |v| v[0].cmp(&v[1])),
    }
}

fn is_negative(x: &V, eval: &mut Eval<'_>, span: Span) -> R<bool> {
    match x {
        V::Real(r) => Ok(*r < 0.0),
        V::Exact(n) => Ok(n.numerator() < 0),
        _ => exact(&[x], eval, span, |xs| xs[0].is_negative()),
    }
}

fn real_distance(a: f64, b: f64) -> (f64, Option<f64>) {
    let (a, b) = if a < b { (b, a) } else { (a, b) };
    let high = a - b;
    if !high.is_finite() {
        return (high, None);
    }
    // Knuth's error-free difference: when intermediate steps are finite,
    // (high + low) is the exact difference of the original binary64 cells.
    let virtual_b = a - high;
    let virtual_a = high + virtual_b;
    let low = (a - virtual_a) + (virtual_b - b);
    (high, low.is_finite().then_some(low))
}

fn distance_order(
    center: &V,
    before: &V,
    after: &V,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<Ordering> {
    eval.tick(span)?;
    match (center, before, after) {
        (V::Real(x), V::Real(a), V::Real(b)) => {
            let (da, ra) = real_distance(*x, *a);
            let (db, rb) = real_distance(*x, *b);
            let order = da
                .partial_cmp(&db)
                .expect("finite inputs give ordered distance");
            if order != Ordering::Equal {
                // Rounding is monotone; only equality is ambiguous.
                return Ok(order);
            }
            if let (Some(ra), Some(rb)) = (ra, rb) {
                return Ok(ra.partial_cmp(&rb).expect("finite residuals are ordered"));
            }
        }
        (V::Exact(x), V::Exact(a), V::Exact(b))
            if x.denominator() == 1 && a.denominator() == 1 && b.denominator() == 1 =>
        {
            return Ok(x
                .numerator()
                .abs_diff(a.numerator())
                .cmp(&x.numerator().abs_diff(b.numerator())));
        }
        _ => {}
    }
    exact(&[center, before, after], eval, span, |v| {
        (&v[0] - &v[1]).abs().cmp(&(&v[0] - &v[2]).abs())
    })
}

fn within(center: &V, match_key: &V, tol: &V, eval: &mut Eval<'_>, span: Span) -> R<bool> {
    eval.tick(span)?;
    match (center, match_key, tol) {
        (V::Real(x), V::Real(y), V::Real(t)) => {
            let (diff, residual) = real_distance(*x, *y);
            if diff != *t {
                // A rounded infinite difference is larger than any legal
                // finite tolerance, never a wrapped or spuriously equal one.
                return Ok(diff < *t);
            }
            if let Some(residual) = residual {
                return Ok(residual <= 0.0);
            }
        }
        (V::Exact(x), V::Exact(y), V::Exact(t))
            if x.denominator() == 1 && y.denominator() == 1 && t.denominator() == 1 =>
        {
            return Ok(x.numerator().abs_diff(y.numerator()) <= t.numerator() as u128);
        }
        _ => {}
    }
    exact(&[center, match_key, tol], eval, span, |v| {
        (&v[0] - &v[1]).abs() <= v[2]
    })
}

pub(super) fn apply(
    args: &[V],
    types: &[Type],
    schema: Rc<TableSchema>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let [left_fn, right_fn, direction_value, V::Optional(tol), V::Table(left), V::Table(right)] =
        args
    else {
        return Err(invariant(
            span,
            "as-of join requires two key functions, direction, tolerance and two tables",
        ));
    };
    let [Type::Fun(_, lk), Type::Fun(_, rk), _, Type::Optional(tk), Type::Table(lt), Type::Table(rt)] =
        types
    else {
        return Err(invariant(span, "as-of join is missing checked witnesses"));
    };
    let Type::Prim(kind @ (Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R)) = lk.as_ref() else {
        return Err(invariant(span, "as-of join requires a checked numeric key"));
    };
    if lk != rk || lk != tk {
        return Err(invariant(span, "as-of join checked key witnesses differ"));
    }
    input_limit(left, right, span)?;
    let direction = direction(direction_value, span)?;
    if let Some(tol) = tol {
        checked_key((**tol).clone(), *kind, span)?;
        if is_negative(tol, eval, span)? {
            return Err(error(span, "as-of tolerance must be nonnegative"));
        }
    }
    let left_keys = KeyPlan::new(left_fn, left, lt, lk);
    let right_keys = KeyPlan::new(right_fn, right, rt, rk);
    let mut plan = Plan::default();
    {
        let (mut keys, _keys) = reserved(right.len(), span)?;
        let (mut key_memory, _key_memory) = reserved(right.len(), span)?;
        for j in 0..right.len() {
            let key = checked_key(right_keys.value(eval, j, span)?, *kind, span)?;
            if let Some(previous) = keys.last() {
                if order(previous, &key, eval, span)?.is_gt() {
                    return Err(error(span, "as-of right keys must be sorted nondecreasing"));
                }
            }
            if let V::Wide(_) = key {
                let bytes = usize::try_from(bits(&key).div_ceil(8))
                    .map_err(|_| error(span, "as-of key storage exceeds resource limits"))?;
                key_memory.push(resources::reserve(bytes).map_err(|why| error(span, why))?);
            }
            keys.push(key);
        }
        let mut previous = None;
        let (mut lower, mut upper) = (0, 0);
        for i in 0..left.len() {
            let query = checked_key(left_keys.value(eval, i, span)?, *kind, span)?;
            if let Some(ref old) = previous {
                if order(old, &query, eval, span)?.is_gt() {
                    return Err(error(span, "as-of left keys must be sorted nondecreasing"));
                }
            }
            if !matches!(direction, Direction::Backward) {
                while lower < keys.len() && order(&keys[lower], &query, eval, span)?.is_lt() {
                    lower += 1;
                }
            }
            if !matches!(direction, Direction::Forward) {
                upper = upper.max(lower);
                while upper < keys.len() && !order(&keys[upper], &query, eval, span)?.is_gt() {
                    upper += 1;
                }
            }
            let before = upper.checked_sub(1);
            let after = (lower < keys.len()).then_some(lower);
            let candidate = match direction {
                Direction::Backward => before,
                Direction::Forward => after,
                Direction::Nearest => match (before, after) {
                    (Some(a), Some(b)) => Some(
                        if distance_order(&query, &keys[a], &keys[b], eval, span)?.is_gt() {
                            b
                        } else {
                            a
                        },
                    ),
                    (before, after) => before.or(after),
                },
            };
            let matched = match (candidate, tol) {
                (Some(j), Some(tol)) if !within(&query, &keys[j], tol, eval, span)? => None,
                (candidate, _) => candidate,
            };
            plan.push(
                matched.map_or_else(|| Pair::no_right(i), |j| Pair::matched(i, j)),
                span,
            )?;
            eval.tick(span)?;
            previous = Some(query);
        }
    }
    materialize(left, right, plan.pairs(), (false, true), schema, span)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_distance_preserves_threshold_residual_and_rounded_ties() {
        let (_d, lo_error) = real_distance(1., -f64::MIN_POSITIVE);
        let (_d, hi_error) = real_distance(1., f64::MIN_POSITIVE);
        assert_eq!(lo_error, Some(f64::MIN_POSITIVE));
        assert_eq!(hi_error, Some(-f64::MIN_POSITIVE));
        assert_eq!(real_distance(f64::MAX, -f64::MAX), (f64::INFINITY, None));
        assert_eq!(real_distance(-0.0, 0.0), (0.0, Some(0.0)));
    }
}
