//! One checked binary64 implementation for scalar, packed and speculative calls.
use super::arithmetic::{NumericResult, DIV_BY_ZERO};
use super::TotalRealUnary;
use crate::hir::CoreOp;
use std::f64::consts::PI;

pub(in crate::hir_eval) const LN_DOMAIN: &str = "logarithm requires a positive argument";
pub(in crate::hir_eval) const LOG_DOMAIN: &str =
    "math.log requires a positive base other than 1 and a positive argument";
pub(in crate::hir_eval) const NONFINITE_REAL: &str = "nonfinite real result";
pub(in crate::hir_eval) const NEGATIVE_SQRT: &str = "square root of a negative number";

#[inline]
pub(in crate::hir_eval) fn finite(x: f64) -> NumericResult<f64> {
    x.is_finite().then_some(x).ok_or(NONFINITE_REAL)
}

/// Checked real-to-real operations not proven total on their input domain.
/// They are eligible for speculative replay, never for a committed staged input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::hir_eval) enum CheckedUnary {
    Exp,
    Expm1,
    Ln,
    Log10,
    Log1p,
    Tan,
    Asin,
    Acos,
    Sinh,
    Cosh,
    Asinh,
    Acosh,
    Atanh,
    Rad,
    Deg,
    Sqrt,
}

impl CheckedUnary {
    pub(in crate::hir_eval) fn from_core(op: CoreOp) -> Option<Self> {
        Some(match op {
            CoreOp::MathExp => Self::Exp,
            CoreOp::MathExpm1 => Self::Expm1,
            CoreOp::MathLn => Self::Ln,
            CoreOp::MathLog10 => Self::Log10,
            CoreOp::MathLog1p => Self::Log1p,
            CoreOp::MathTan => Self::Tan,
            CoreOp::MathAsin => Self::Asin,
            CoreOp::MathAcos => Self::Acos,
            CoreOp::MathSinh => Self::Sinh,
            CoreOp::MathCosh => Self::Cosh,
            CoreOp::MathAsinh => Self::Asinh,
            CoreOp::MathAcosh => Self::Acosh,
            CoreOp::MathAtanh => Self::Atanh,
            CoreOp::MathRad => Self::Rad,
            CoreOp::MathDeg => Self::Deg,
            CoreOp::Sqrt => Self::Sqrt,
            _ => return None,
        })
    }

    #[inline]
    pub(in crate::hir_eval) fn apply(self, x: f64) -> NumericResult<f64> {
        use CheckedUnary::*;
        finite(match self {
            Exp => libm::exp(x),
            Expm1 => libm::expm1(x),
            Ln | Log10 if x <= 0.0 => return Err(LN_DOMAIN),
            Ln => libm::log(x),
            Log10 => libm::log10(x),
            Log1p if x <= -1.0 => return Err("math.log1p requires an argument greater than -1"),
            Log1p => libm::log1p(x),
            Tan => libm::tan(x),
            Asin | Acos if x.abs() > 1.0 => {
                return Err("inverse sine and cosine require an argument in [-1, 1]");
            }
            Asin => libm::asin(x),
            Acos => libm::acos(x),
            Sinh => libm::sinh(x),
            Cosh => libm::cosh(x),
            Asinh => libm::asinh(x),
            Acosh if x < 1.0 => return Err("math.acosh requires an argument at least 1"),
            Acosh => libm::acosh(x),
            Atanh if x.abs() >= 1.0 => return Err("math.atanh requires an argument in (-1, 1)"),
            Atanh => libm::atanh(x),
            Rad => x * (PI / 180.0),
            Deg => x * (180.0 / PI),
            Sqrt if x < 0.0 => return Err(NEGATIVE_SQRT),
            Sqrt => x.sqrt(),
        })
    }
}

pub(in crate::hir_eval) fn unary(op: CoreOp, x: f64) -> NumericResult<f64> {
    if let Some(op) = TotalRealUnary::from_core(op) {
        finite(op.apply(x))
    } else {
        CheckedUnary::from_core(op)
            .ok_or("unknown checked unary transcendental operation")?
            .apply(x)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::hir_eval) enum CheckedBinary {
    Log,
    Pow,
    Hypot,
    Atan2,
}

impl CheckedBinary {
    pub(in crate::hir_eval) fn from_core(op: CoreOp) -> Option<Self> {
        Some(match op {
            CoreOp::MathLog => Self::Log,
            CoreOp::MathPow => Self::Pow,
            CoreOp::MathHypot => Self::Hypot,
            CoreOp::MathAtan2 => Self::Atan2,
            _ => return None,
        })
    }

    #[inline]
    pub(in crate::hir_eval) fn apply(self, x: f64, y: f64) -> NumericResult<f64> {
        use CheckedBinary::*;
        finite(match self {
            Log if x <= 0.0 || x == 1.0 || y <= 0.0 => return Err(LOG_DOMAIN),
            Log => libm::log(y) / libm::log(x),
            Pow if x == 0.0 && y < 0.0 => return Err(DIV_BY_ZERO),
            Pow if x < 0.0 && y.fract() != 0.0 => {
                return Err("math.pow of a negative base needs an integral exponent");
            }
            Pow => libm::pow(x, y),
            Hypot => libm::hypot(x, y),
            Atan2 if x == 0.0 && y == 0.0 => return Err("math.atan2 is undefined at the origin"),
            Atan2 => libm::atan2(x, y),
        })
    }
}

/// Real rounding still returns an exact unbounded integer. The packed
/// caller may represent the result as i64 only after an explicit range check.
pub(in crate::hir_eval) fn round(op: CoreOp, x: f64) -> Option<f64> {
    Some(match op {
        CoreOp::MathFloor => x.floor(),
        CoreOp::MathCeil => x.ceil(),
        CoreOp::MathTrunc => x.trunc(),
        CoreOp::MathRound => x.round_ties_even(),
        _ => return None,
    })
}
