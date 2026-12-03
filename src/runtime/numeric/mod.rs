//! Exact numeric representations and checked numerical execution plans.
pub(super) mod arithmetic;
pub(in crate::hir_eval) mod callback;
pub(in crate::hir_eval) mod complex;
pub(super) mod decimal;
pub(super) mod plan;
pub(in crate::hir_eval) mod real_lane;
mod weighted;
pub(super) mod wide;

// Checked r -> r operations whose results are finite for every finite input.
// The same implementations are used by scalar calls, packed kernels and plans.
use crate::hir::CoreOp;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::hir_eval) enum TotalRealUnary {
    Negate,
    Abs,
    Sin,
    Cos,
    Atan,
    Tanh,
}

impl TotalRealUnary {
    pub(in crate::hir_eval) fn from_core(op: CoreOp) -> Option<Self> {
        Some(match op {
            CoreOp::Negate => Self::Negate,
            CoreOp::Abs => Self::Abs,
            CoreOp::MathSin => Self::Sin,
            CoreOp::MathCos => Self::Cos,
            CoreOp::MathAtan => Self::Atan,
            CoreOp::MathTanh => Self::Tanh,
            _ => return None,
        })
    }

    /// A standalone array map already has a packed path for these callbacks.
    pub(in crate::hir_eval) fn has_packed_map(self) -> bool {
        matches!(self, Self::Negate | Self::Abs | Self::Sin)
    }

    #[inline]
    pub(in crate::hir_eval) fn apply(self, value: f64) -> f64 {
        match self {
            Self::Negate => -value,
            Self::Abs => value.abs(),
            Self::Sin => libm::sin(value),
            Self::Cos => libm::cos(value),
            Self::Atan => libm::atan(value),
            Self::Tanh => libm::tanh(value),
        }
    }
}
