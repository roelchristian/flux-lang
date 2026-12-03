//! Dense polynomials in ascending power order. Arithmetic uses the checked
//! scalar result domain; zero tails are never retained in polynomial outputs.
use super::{
    as_seq, exact_i128, numeric_identity, resources, scalar_binary, CoreOp, Domain, NumericResult,
    Prim, Rc, Type, Wide, Zero, V,
};
use crate::hir_eval::{
    cancellation::Periodic,
    resources::{SharedValues, TrackedVec},
};

const POLY_LIMIT: &str = "polynomial resource limit exceeded";
const MAX_PAIRS: usize = 1_000_000;
const MAX_WORK: u64 = 4_000_000;
const MAX_OUTPUT_BITS: u64 = 64 * 1024 * 1024 * 8;

fn payload_bits(value: &V) -> u64 {
    match value {
        V::Wide(w) => match w.repr() {
            Wide::Exact { ratio, .. } => ratio.numer().bits() + ratio.denom().bits(),
            Wide::Decimal(d) => d.storage_bits(),
        },
        _ => 0,
    }
}

fn is_zero(value: &V) -> bool {
    match value {
        V::Exact(n) => n.numerator() == 0,
        V::Real(r) => *r == 0.0,
        V::Wide(w) => match w.repr() {
            Wide::Exact { ratio, .. } => ratio.is_zero(),
            Wide::Decimal(d) => d.storage_bits() == 0,
        },
        _ => false,
    }
}

fn degree_len(coefficients: &[V]) -> NumericResult<usize> {
    let checkpoint = Periodic::new();
    for (i, value) in coefficients.iter().enumerate().rev() {
        checkpoint.step()?;
        resources::charge_native_work(1)?;
        if !is_zero(value) {
            return Ok(i + 1);
        }
    }
    Ok(0)
}

fn checked_coefficients(v: &V) -> NumericResult<&[V]> {
    let coefficients = as_seq(v)?;
    if coefficients.len() > resources::limits().max_elements {
        return Err(POLY_LIMIT);
    }
    Ok(&coefficients[..degree_len(coefficients)?])
}

struct Work {
    remaining: u64,
    checkpoint: Periodic,
}
impl Work {
    fn new() -> Self {
        Self {
            remaining: MAX_WORK,
            checkpoint: Periodic::new(),
        }
    }

    fn scalar(&mut self, op: CoreOp, a: &V, b: &V, ty: &Type) -> NumericResult<V> {
        let words = |value| payload_bits(value).div_ceil(64).max(1);
        // Conservative cross-product charge for exact rational operations,
        // also bounding arbitrary-precision Horner and coefficient updates.
        let charge = words(a).saturating_mul(words(b));
        self.checkpoint.step()?;
        self.remaining = self.remaining.checked_sub(charge).ok_or(POLY_LIMIT)?;
        resources::charge_native_work(charge as usize)?;
        scalar_binary(op, a.clone(), b.clone(), ty)
    }
}

fn replace_charge(total: &mut u64, a: &V, b: &V) -> NumericResult<()> {
    *total += payload_bits(b);
    *total -= payload_bits(a);
    if *total > MAX_OUTPUT_BITS {
        Err(POLY_LIMIT)
    } else {
        Ok(())
    }
}

fn collect_coefficients(
    items: impl IntoIterator<Item = NumericResult<V>>,
    len: usize,
    zero: &V,
) -> NumericResult<V> {
    if len > resources::limits().max_elements {
        return Err(POLY_LIMIT);
    }
    let mut output = TrackedVec::try_with_capacity(len)?;
    let mut total = 0;
    for value in items {
        let value = value?;
        replace_charge(&mut total, zero, &value)?;
        output.try_push(value)?;
    }
    normalize(output)
}

fn normalize(mut coefficients: TrackedVec<V>) -> NumericResult<V> {
    coefficients.truncate(degree_len(&coefficients)?);
    Ok(if coefficients.is_empty() {
        V::Sequence([].into())
    } else {
        V::Sequence(SharedValues::from_tracked(coefficients))
    })
}

fn eval(coefficients: &[V], at: &V, ty: &Type) -> NumericResult<V> {
    let Some((last, earlier)) = coefficients.split_last() else {
        return numeric_identity(ty, false);
    };
    let mut work = Work::new();
    earlier.iter().rev().try_fold(last.clone(), |acc, coeff| {
        let product = work.scalar(CoreOp::Mul, &acc, at, ty)?;
        work.scalar(CoreOp::Add, &product, coeff, ty)
    })
}

fn combine(op: CoreOp, lhs: &[V], rhs: &[V], ty: &Type) -> NumericResult<V> {
    let len = lhs.len().max(rhs.len());
    let zero = numeric_identity(ty, false)?;
    let mut work = Work::new();
    collect_coefficients(
        (0..len).map(|i| {
            work.scalar(
                op,
                lhs.get(i).unwrap_or(&zero),
                rhs.get(i).unwrap_or(&zero),
                ty,
            )
        }),
        len,
        &zero,
    )
}

fn convolve(lhs: &[V], rhs: &[V], ty: &Type) -> NumericResult<V> {
    if lhs.is_empty() || rhs.is_empty() {
        return Ok(V::Sequence(SharedValues::from([])));
    }
    let len = lhs.len().checked_add(rhs.len() - 1).ok_or(POLY_LIMIT)?;
    if len > resources::limits().max_elements || lhs.len().saturating_mul(rhs.len()) > MAX_PAIRS {
        return Err(POLY_LIMIT);
    }
    let mut work = Work::new();
    let initial = numeric_identity(ty, false)?;
    let mut output = TrackedVec::try_with_capacity(len)?;
    resources::charge_native_work(len)?;
    for _ in 0..len {
        work.checkpoint.step()?;
        output.try_push(initial.clone())?;
    }
    let mut total = 0;
    for (i, a) in lhs.iter().enumerate() {
        for (j, b) in rhs.iter().enumerate() {
            let p = work.scalar(CoreOp::Mul, a, b, ty)?;
            let dst = &mut output[i + j];
            let value = work.scalar(CoreOp::Add, dst, &p, ty)?;
            replace_charge(&mut total, dst, &value)?;
            *dst = value;
        }
    }
    normalize(output)
}

fn calculus(op: CoreOp, coefficients: &[V], ty: &Type) -> NumericResult<V> {
    let zero = numeric_identity(ty, false)?;
    let real = matches!(ty, Type::Prim(Prim::R));
    let index = |i: usize| {
        if real {
            V::Real(i as f64)
        } else {
            exact_i128(i as i128, Domain::Natural)
        }
    };
    let mut work = Work::new();
    if op == CoreOp::PolyDeriv {
        let len = coefficients.len().saturating_sub(1);
        collect_coefficients(
            coefficients
                .iter()
                .enumerate()
                .skip(1)
                .map(|(i, c)| work.scalar(CoreOp::Mul, c, &index(i), ty)),
            len,
            &zero,
        )
    } else if coefficients.is_empty() {
        Ok(V::Sequence(SharedValues::from([])))
    } else {
        collect_coefficients(
            std::iter::once(Ok(zero.clone())).chain(
                coefficients
                    .iter()
                    .enumerate()
                    .map(|(i, c)| work.scalar(CoreOp::Div, c, &index(i + 1), ty)),
            ),
            coefficients.len() + 1,
            &zero,
        )
    }
}

pub(super) fn apply(op: CoreOp, args: &[V], ty: &Type) -> NumericResult<V> {
    use CoreOp::*;
    match (op, args) {
        (PolyEval, [poly, at]) => eval(checked_coefficients(poly)?, at, ty),
        (PolyDegree, [poly]) => {
            let len = checked_coefficients(poly)?.len();
            Ok(V::Optional(len.checked_sub(1).map(|degree| {
                Rc::new(exact_i128(degree as i128, Domain::Natural))
            })))
        }
        (PolyAdd | PolySub | PolyMul | PolyDeriv | PolyInteg, [first, rest @ ..]) => {
            let Type::Seq(elem) = ty else {
                return Err("checked polynomial output is not a coefficient sequence");
            };
            let first = checked_coefficients(first)?;
            match (op, rest) {
                (PolyAdd, [second]) => combine(Add, first, checked_coefficients(second)?, elem),
                (PolySub, [second]) => combine(Sub, first, checked_coefficients(second)?, elem),
                (PolyMul, [second]) => convolve(first, checked_coefficients(second)?, elem),
                (PolyDeriv | PolyInteg, []) => calculus(op, first, elem),
                _ => Err("invalid checked polynomial operands"),
            }
        }
        _ => Err("invalid checked polynomial operation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coefficient_work_shares_the_execution_allowance_across_calls() {
        let mut options = resources::RuntimeOptions::default();
        options.resources.max_work = 2;
        let scope = resources::enter(options).unwrap();
        let one = exact_i128(1, Domain::Natural);
        let ty = Type::Prim(Prim::N);
        for _ in 0..2 {
            Work::new().scalar(CoreOp::Mul, &one, &one, &ty).unwrap();
        }
        assert_eq!(scope.work().remaining(), 0);
        assert!(matches!(
            Work::new().scalar(CoreOp::Mul, &one, &one, &ty),
            Err(resources::WORK_LIMIT)
        ));
    }

    #[test]
    fn coefficient_work_observes_cancellation() {
        use crate::hir_eval::cancellation::{CancellationToken, Scope, CANCELLED};
        let token = CancellationToken::new();
        let _scope = Scope::enter(Some(&token));
        token.cancel();
        let one = exact_i128(1, Domain::Natural);
        assert!(matches!(
            Work::new().scalar(CoreOp::Mul, &one, &one, &Type::Prim(Prim::N)),
            Err(CANCELLED)
        ));
    }

    #[test]
    fn zero_tail_scans_spend_work_even_without_coefficient_arithmetic() {
        let coefficients = vec![exact_i128(0, Domain::Integer); 16];
        let mut options = resources::RuntimeOptions::default();
        options.resources.max_work = 8;
        let scope = resources::enter(options).unwrap();
        assert_eq!(degree_len(&coefficients), Err(resources::WORK_LIMIT));
        assert_eq!(scope.work().remaining(), 0);
    }

    #[test]
    fn zero_tail_scans_observe_cancellation() {
        use crate::hir_eval::cancellation::{CancellationToken, Scope, CANCELLED};
        let token = CancellationToken::new();
        let _scope = Scope::enter(Some(&token));
        token.cancel();
        assert_eq!(
            degree_len(&[exact_i128(0, Domain::Integer)]),
            Err(CANCELLED)
        );
    }
}
