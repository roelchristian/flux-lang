//! Binary64 kernels with explicit finite-result and domain contracts.
use super::super::{finite, wide, CoreOp, NumericResult, Type, V};
use crate::hir_eval::numeric::real_lane::{self, CheckedBinary};
use num_bigint::BigInt;
use num_integer::Integer;
use num_rational::BigRational;
use num_traits::{One, Signed};
pub(super) use real_lane::{LN_DOMAIN, LOG_DOMAIN};
use std::f64::consts::{E, PI, TAU};

fn root(degree: &V, x: f64) -> NumericResult<f64> {
    let n = wide::integral(degree)?;
    if !n.is_positive() {
        return Err("math.root degree must be positive");
    }
    let odd = n.is_odd();
    if x < 0.0 && !odd {
        return Err("math.root of a negative number needs an odd degree");
    }
    if x == 0.0 {
        return Ok(if odd { x } else { 0.0 });
    }
    if n.is_one() {
        return Ok(x);
    }
    if n == BigInt::from(2) {
        return Ok(libm::sqrt(x));
    }
    if n == BigInt::from(3) {
        return Ok(libm::cbrt(x));
    }
    // Compute 1/n directly: an arbitrary-precision degree itself might not
    // be representable as a finite floating-point value.
    let reciprocal = wide::to_real(&BigRational::new_raw(BigInt::one(), n))?;
    Ok(libm::pow(x.abs(), reciprocal).copysign(x))
}

pub(super) fn apply(op: CoreOp, args: &[V], _ty: &Type) -> NumericResult<V> {
    use CoreOp::*;
    let result = match (op, args) {
        (MathPi, []) => PI,
        (MathE, []) => E,
        (MathTau, []) => TAU,
        (MathRoot, [degree, V::Real(x)]) => root(degree, *x)?,
        (op, [V::Real(x)]) => return real_lane::unary(op, *x).map(V::Real),
        (op, [V::Real(x), V::Real(y)]) => {
            return CheckedBinary::from_core(op)
                .ok_or("unknown checked binary transcendental operation")?
                .apply(*x, *y)
                .map(V::Real);
        }
        _ => return Err("invalid checked transcendental operands"),
    };
    finite(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Prim;

    #[test]
    fn stable_small_arguments_large_magnitudes_and_huge_degree() {
        let r = Type::Prim(Prim::R);
        for op in [CoreOp::MathExpm1, CoreOp::MathLog1p] {
            let v = apply(op, &[V::Real(1e-20)], &r).unwrap();
            assert!(matches!(v, V::Real(small) if small == 1e-20));
        }
        let v = apply(CoreOp::MathHypot, &[V::Real(3e200), V::Real(4e200)], &r).unwrap();
        assert!(matches!(v, V::Real(h) if (h / 5e200 - 1.0).abs() <= 2.0 * f64::EPSILON));
        let n = (BigInt::one() << 20_000_usize) + BigInt::one();
        let n = wide::ratio_value(
            BigRational::from_integer(n),
            super::super::super::Domain::Natural,
        )
        .unwrap();
        assert_eq!(root(&n, -10.0).unwrap(), -1.0);
        assert_eq!(root(&n, 0.0).unwrap(), 0.0);
    }
}
