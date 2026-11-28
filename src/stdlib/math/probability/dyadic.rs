//! Exact atom comparisons for small dyadic binomial and geometric CDFs.
//! All intermediates fit automatically in the admitted integer window.
use super::{ProbabilityError, Work};

const MAX_DENOMINATOR_EXPONENT: u64 = 120;

/// x = numerator / 2^exponent, with factors of two stripped.
fn decompose(value: f64) -> (u64, u32) {
    debug_assert!(value > 0.0 && value <= 1.0);
    let bits = value.to_bits();
    let encoded = (bits >> 52) as u32;
    let mantissa = bits & ((1 << 52) - 1);
    let (num, exp) = if encoded == 0 {
        (mantissa, 1074)
    } else {
        ((1 << 52) | mantissa, 1075 - encoded)
    };
    let zeroes = num.trailing_zeros();
    (num >> zeroes, exp - zeroes)
}

fn ge(numerator: u128, exponent: u32, probability: f64) -> bool {
    if numerator == 0 {
        return false;
    }
    let (other, exp) = decompose(probability);
    if exp <= exponent {
        return numerator >= u128::from(other) << (exponent - exp);
    }
    let shift = exp - exponent;
    // If the shifted numerator has more than 128 bits it trivially
    // exceeds the other numerator (which has at most 53 bits).
    shift > numerator.leading_zeros() || numerator << shift >= u128::from(other)
}

pub(super) fn geometric(
    k: i64,
    p: f64,
    query_p: f64,
    work: &mut Work<'_>,
) -> Result<Option<bool>, ProbabilityError> {
    if k <= 0 || p == 1.0 {
        return Ok(None);
    }
    let (success, exp) = decompose(p);
    let Some(bits) = (k as u64).checked_mul(u64::from(exp)) else {
        return Ok(None);
    };
    if bits > MAX_DENOMINATOR_EXPONENT {
        return Ok(None);
    }
    work.steps((k as u64).ilog2() as usize + 1)?;
    let failure = (1_u128 << exp) - u128::from(success);
    let numerator = (1_u128 << bits) - failure.pow(k as u32);
    Ok(Some(ge(numerator, bits as u32, query_p)))
}

pub(super) fn binomial(
    n: u64,
    k: i64,
    p: f64,
    query_p: f64,
    work: &mut Work<'_>,
) -> Result<Option<bool>, ProbabilityError> {
    if k < 0 || k as u64 >= n || p == 0.0 || p == 1.0 {
        return Ok(None);
    }
    let (success, exp) = decompose(p);
    let bits = n * u64::from(exp); // n <= 2^53 - 1
    if bits > MAX_DENOMINATOR_EXPONENT {
        return Ok(None);
    }
    let success = u128::from(success);
    let failure = (1_u128 << exp) - success;
    let n = n as u32;
    let k = k as u32;
    // Each term takes two fixed-width powers and a choose update.
    work.steps(((k + 1) * (2 * n.ilog2() + 3)) as usize)?;
    let (mut sum, mut choose) = (0, 1);
    for i in 0..=k {
        sum += choose * success.pow(i) * failure.pow(n - i);
        choose = choose * u128::from(n - i) / u128::from(i + 1);
    }
    Ok(Some(ge(sum, bits as u32, query_p)))
}
