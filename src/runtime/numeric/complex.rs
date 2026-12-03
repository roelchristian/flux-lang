//! Finite binary64 complex numbers. Products and quotients have a single
//! rounding per component, without intermediate overflow or loss to underflow.
use super::wide;
use crate::{
    hir::CoreOp,
    hir_eval::{finite, resources, NumericResult, DIV_BY_ZERO, V},
};
use num_traits::{ToPrimitive, Zero};

fn pair(value: V) -> NumericResult<[f64; 2]> {
    match value {
        V::Complex(value) => Ok(value),
        _ => Err("expected a checked complex number"),
    }
}

fn checked(re: f64, im: f64) -> NumericResult<V> {
    if re.is_finite() && im.is_finite() {
        Ok(V::Complex([re, im]))
    } else {
        Err("nonfinite complex result")
    }
}

/// Explicit promotion shares the checked binary64 conversion used by :r.
pub(in crate::hir_eval) fn promote(value: V) -> NumericResult<V> {
    if matches!(value, V::Complex(_)) {
        return Ok(value);
    }
    let V::Real(re) = finite(crate::hir_eval::real_of(&value)?)? else {
        unreachable!("finite returns a checked real")
    };
    Ok(V::Complex([re, 0.0]))
}

pub(in crate::hir_eval) fn binary(op: CoreOp, a: V, b: V) -> NumericResult<V> {
    let [ar, ai] = pair(a)?;
    let [br, bi] = pair(b)?;
    match op {
        CoreOp::Add => checked(ar + br, ai + bi),
        CoreOp::Sub => checked(ar - br, ai - bi),
        CoreOp::Mul | CoreOp::Div => {
            // Conversion here is an internal exact view of the finite inputs.
            // Each component has at most binary64's fixed exponent/mantissa
            // width. The sizes of all temporaries are bounded independently
            // of any user exact atom or decimal scale.
            let (ar, ai, br, bi) = (
                wide::from_real(ar)?,
                wide::from_real(ai)?,
                wide::from_real(br)?,
                wide::from_real(bi)?,
            );
            let (re, im) = if op == CoreOp::Mul {
                (&ar * &br - &ai * &bi, &ar * &bi + &ai * &br)
            } else {
                let denom = &br * &br + &bi * &bi;
                if denom.is_zero() {
                    return Err(DIV_BY_ZERO);
                }
                (
                    (&ar * &br + &ai * &bi) / &denom,
                    (&ai * &br - &ar * &bi) / denom,
                )
            };
            checked(
                wide::to_real(&re).map_err(|_| "nonfinite complex result")?,
                wide::to_real(&im).map_err(|_| "nonfinite complex result")?,
            )
        }
        _ => Err("invalid checked complex arithmetic operation"),
    }
}

/// Use a scaled hypot to keep the larger component of the square root finite.
fn sqrt(re: f64, im: f64) -> NumericResult<V> {
    let a = re.abs();
    let scale = a.max(im.abs());
    if scale == 0.0 {
        return checked(0.0, im);
    }
    let a = a / scale;
    let large = libm::sqrt(scale) * libm::sqrt((libm::hypot(a, im / scale) + a) * 0.5);
    let small = im / (2.0 * large);
    if re < 0.0 {
        checked(small.abs(), large.copysign(im))
    } else {
        checked(large, small)
    }
}

fn log_radius(re: f64, im: f64) -> f64 {
    let a = re.abs().max(im.abs());
    let b = re.abs().min(im.abs());
    if (0.5..=1.25).contains(&a) {
        // Near the unit circle, compute |z|² - 1 before rounding the radius.
        return 0.5 * libm::log1p(a.mul_add(a, -1.0) + b * b);
    }
    let ratio = b / a;
    libm::log(a) + 0.5 * libm::log1p(ratio * ratio)
}

fn root(degree: &V, re: f64, im: f64) -> NumericResult<V> {
    let n = wide::exponent(degree)?;
    if n.is_zero() {
        return Err("complex root degree must be positive");
    }
    match n.to_u8() {
        Some(1) => return checked(re, im),
        Some(2) => return sqrt(re, im),
        _ => {}
    }
    if re == 0.0 && im == 0.0 {
        return checked(0.0, im);
    }
    let theta = libm::atan2(im, re);
    let (ln_radius, angle) = if n.bits() <= 1023 {
        let n = n.to_f64().expect("degree fits in binary64");
        (log_radius(re, im) / n, theta / n)
    } else if n.bits() > 1086 {
        // The quotients of either bounded binary64 logarithm/angle by
        // this degree round to signed zero, without converting it to f64.
        (0.0, 0.0_f64.copysign(theta))
    } else {
        // Keep the denominator conversion finite even when n exceeds f64::MAX.
        let shift = n.bits().saturating_sub(53) as usize;
        let mantissa = (&n >> shift).to_f64().expect("bounded 53-bit mantissa");
        let divide = |x| libm::scalbn(x / mantissa, -(shift as i32));
        (divide(log_radius(re, im)), divide(theta))
    };
    polar(libm::exp(ln_radius), angle)
}

fn polar(radius: f64, angle: f64) -> NumericResult<V> {
    checked(radius * libm::cos(angle), radius * libm::sin(angle))
}

fn exp(re: f64, im: f64) -> NumericResult<V> {
    let radius = libm::exp(re);
    if radius.is_normal() {
        return polar(radius, im);
    }
    // The radius can overflow while the rectangular components fit, or
    // double-round a component near the underflow threshold.
    let half = libm::exp(re * 0.5);
    checked((half * libm::cos(im)) * half, (half * libm::sin(im)) * half)
}

pub(in crate::hir_eval) fn power(base: V, exponent: &V) -> NumericResult<V> {
    let [re, im] = pair(base)?;
    let n = wide::exponent(exponent)?;
    if n.is_zero() {
        return checked(1.0, 0.0);
    }
    if n.to_u8() == Some(1) {
        return checked(re, im);
    }

    // Units and zero have bounded work even for wide natural exponents.
    let cycle = || (&n & num_bigint::BigInt::from(3u8)).to_u8().unwrap_or(0);
    match (re, im) {
        (0.0, 0.0) => return checked(0.0, 0.0),
        (1.0, 0.0) => return checked(1.0, 0.0),
        (-1.0, 0.0) => return checked(if n.bit(0) { -1.0 } else { 1.0 }, 0.0),
        (0.0, 1.0 | -1.0) => {
            return match cycle() {
                0 => checked(1.0, 0.0),
                1 => checked(0.0, im),
                2 => checked(-1.0, 0.0),
                _ => checked(0.0, -im),
            };
        }
        _ => {}
    }

    let mut n = n.to_u128().ok_or(wide::RESOURCE)?;
    let steps = (127 - n.leading_zeros() + n.count_ones()) as usize;
    resources::check_iterations(steps)?;
    resources::charge_native_work(steps)?;
    let mut base = V::Complex([re, im]);
    let mut value = V::Complex([1.0, 0.0]);
    while n != 0 {
        crate::hir_eval::cancellation::poll()?;
        if n & 1 != 0 {
            value = binary(CoreOp::Mul, value, base.clone())?;
        }
        n >>= 1;
        if n != 0 {
            base = binary(CoreOp::Mul, base.clone(), base)?;
        }
    }
    Ok(value)
}

pub(in crate::hir_eval) fn apply(op: CoreOp, args: &[V]) -> NumericResult<V> {
    use CoreOp::*;
    match (op, args) {
        (CxMake, [V::Real(re), V::Real(im)]) => checked(*re, *im),
        (CxRe, [V::Complex([re, _])]) => finite(*re),
        (CxIm, [V::Complex([_, im])]) => finite(*im),
        (CxConj, [V::Complex([re, im])]) => checked(*re, -*im),
        (CxAbs, [V::Complex([re, im])]) => finite(libm::hypot(*re, *im)),
        (CxArg, [V::Complex([re, im])]) => finite(libm::atan2(*im, *re)),
        (CxSqrt, [V::Complex([re, im])]) => sqrt(*re, *im),
        (CxRoot, [degree, V::Complex([re, im])]) => root(degree, *re, *im),
        (CxPolar, [V::Real(radius), V::Real(angle)]) => polar(*radius, *angle),
        (CxExp, [V::Complex([re, im])]) => exp(*re, *im),
        (CxLn, [V::Complex([re, im])]) => {
            if *re == 0.0 && *im == 0.0 {
                Err("complex logarithm of zero")
            } else {
                checked(log_radius(*re, *im), libm::atan2(*im, *re))
            }
        }
        _ => Err("invalid checked complex primitive operands"),
    }
}
