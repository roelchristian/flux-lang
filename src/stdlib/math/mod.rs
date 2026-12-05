//! Mathesis kernels reached through checked HIR operations and the ordinary lift plan.
use super::{
    error, exact_i128, inner_type, invariant, lift, lift_one, numeric_identity, resources,
    scalar_binary, wide, BigRational, CoreOp, Domain, Eval, Integer, LiftMode, NumericResult, Prim,
    Rc, Span, ToPrimitive, Type, Wide, Zero, COLLECTION_LIMIT, R, V,
};
mod elementary;
pub(super) mod linear;
mod number_theory;
pub(in crate::hir_eval) mod numerical;
mod polynomial;
mod probability;
mod random;
pub(in crate::hir_eval) mod regression;
mod special;
pub(super) mod statistica;
pub(in crate::hir_eval) mod statistical;
mod transcendental;

fn natural(n: usize) -> V {
    exact_i128(n as i128, Domain::Natural)
}

/// Construct a checked math result record, reserving field-label and slot
/// bytes before allocating either. Keep the caller's field order and span.
fn record<const N: usize>(fields: [(&'static str, V); N], span: Span) -> R<V> {
    let labels = fields.each_ref().map(|(name, _)| *name);
    Ok(V::Record(crate::hir_eval::value::Record::pack_at(
        N,
        labels.into_iter(),
        span,
        fields.into_iter().map(|(_, value)| Ok(value)),
    )?))
}

pub(super) fn apply(
    op: CoreOp,
    args: &[V],
    ty: &Type,
    mode: Option<LiftMode>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    // Recover only the mathematical failure modes of these scalar kernels.
    // In particular, checked arguments and runtime control failures are not
    // intercepted by lifting or by a general diagnostic-to-result conversion.
    use crate::hir_eval::arithmetic::{sqrt, NEGATIVE_SQRT, NONFINITE_REAL};
    use transcendental::{LN_DOMAIN, LOG_DOMAIN};
    let checked = match (op, args) {
        (CheckedSqrt, [v]) => Some(sqrt(v)),
        (CheckedLn, [V::Real(_)]) => Some(transcendental::apply(MathLn, args, ty)),
        (CheckedLog, [V::Real(_), V::Real(_)]) => Some(transcendental::apply(MathLog, args, ty)),
        (CheckedExp, [V::Real(_)]) => Some(transcendental::apply(MathExp, args, ty)),
        _ => None,
    };
    if let Some(result) = checked {
        return match result {
            Ok(value) => Ok(super::succeeded(value)),
            Err(fault @ (NEGATIVE_SQRT | LN_DOMAIN | LOG_DOMAIN | NONFINITE_REAL)) => {
                super::effects::numeric_failure(eval.p, fault, span)
            }
            Err(fault) => Err(error(span, fault)),
        };
    }
    let kernel: fn(CoreOp, &[V], &Type) -> NumericResult<V> = match op {
        MathFloor | MathCeil | MathTrunc | MathRound | MathSign | MathFrac | MathRecip => {
            elementary::apply
        }
        MathExp | MathExpm1 | MathLn | MathLog10 | MathLog1p | MathSin | MathCos | MathTan
        | MathAsin | MathAcos | MathAtan | MathSinh | MathCosh | MathTanh | MathAsinh
        | MathAcosh | MathAtanh | MathRad | MathDeg | MathLog | MathPow | MathHypot | MathAtan2
        | MathRoot | MathPi | MathE | MathTau => transcendental::apply,
        MathGcd | MathLcm | MathFact | MathChoose | MathPerm | MathModPow | MathIsqrt
        | MathPrime | MathFactor | MathDivisors | MathFib => number_theory::apply,
        MathGamma | MathLgamma | MathErf | MathErfc | MathBeta => special::apply,
        PolyEval | PolyAdd | PolySub | PolyMul | PolyDeriv | PolyInteg | PolyDegree => {
            return polynomial::apply(op, args, ty, span)
        }
        NumBisect | NumNewton | NumIntegrate | NumInterp | NumDiff => {
            return numerical::apply(op, args, eval, span)
        }

        _ => return Err(invariant(span, "unknown Mathesis operation")),
    };
    let scalar_type = if mode.is_some() { inner_type(ty) } else { ty };
    let allowance = (mode.is_some_and(|shape| shape != LiftMode::Scalar)
        && matches!(
            op,
            MathGcd | MathLcm | MathFact | MathChoose | MathPerm | MathIsqrt | MathPrime | MathFib
        ))
    .then(number_theory::LiftBudget::new);
    let scalar = |args: &[V]| match &allowance {
        Some(budget) => number_theory::apply_budgeted(op, args, scalar_type, budget),
        None => kernel(op, args, scalar_type),
    };
    let result = match (mode, args) {
        (None, _) => kernel(op, args, ty),
        (Some(_), [a]) => lift_one(a.clone(), mode, &|a| scalar(&[a])),
        (Some(_), [a, b]) => lift(a.clone(), b.clone(), mode, &|a, b| scalar(&[a, b])),
        _ => return Err(invariant(span, "invalid Mathesis lift arity")),
    };
    result.map_err(|message| error(span, message))
}
