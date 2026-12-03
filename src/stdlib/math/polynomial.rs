//! Polynomials have logical ascending-degree coefficients, independent of
//! sparse tails or dense view stride. Every kernel uses checked scalar
//! operations in the original order; batched Horner never forms powers.
use super::{
    error, exact_i128, numeric_identity, resources, scalar_binary, CoreOp, Domain, NumericResult,
    Prim, Rc, Span, Type, Wide, Zero, R, V,
};
use crate::hir_eval::{
    array::Dense,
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

#[derive(Clone, Copy)]
enum Storage<'a> {
    Sequence(&'a [V]),
    Dense(&'a Dense),
}

#[derive(Clone, Copy)]
struct Coefficients<'a> {
    storage: Storage<'a>,
    len: usize,
}

impl<'a> Coefficients<'a> {
    fn sequence(values: &'a [V]) -> Self {
        Self {
            storage: Storage::Sequence(values),
            len: values.len(),
        }
    }

    fn read(value: &'a V) -> NumericResult<Self> {
        let series = match value {
            V::Sequence(values) => Self::sequence(values),
            V::Dense(values) if values.shape().len() == 1 => Self {
                storage: Storage::Dense(values),
                len: values.len(),
            },
            V::Dense(_) => return Err("polynomial coefficients require a rank-one dense vector"),
            _ => return Err("polynomial coefficients require a strict sequence or dense vector"),
        };
        if series.len > resources::limits().max_elements {
            return Err(POLY_LIMIT);
        }
        Ok(series)
    }

    fn get(self, index: usize) -> V {
        match self.storage {
            Storage::Sequence(values) => values[index].clone(),
            Storage::Dense(values) => values.value(index),
        }
    }

    fn trim(self) -> NumericResult<Self> {
        Ok(Self {
            len: degree_len(self)?,
            ..self
        })
    }

    fn dense(self) -> bool {
        matches!(self.storage, Storage::Dense(_))
    }
}

fn degree_len(coefficients: Coefficients<'_>) -> NumericResult<usize> {
    let checkpoint = Periodic::new();
    for i in (0..coefficients.len).rev() {
        checkpoint.step()?;
        resources::charge_native_work(1)?;
        if !is_zero(&coefficients.get(i)) {
            return Ok(i + 1);
        }
    }
    Ok(0)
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

    fn charge(&mut self, work: u64) -> NumericResult<()> {
        self.checkpoint.step()?;
        self.remaining = self.remaining.checked_sub(work).ok_or(POLY_LIMIT)?;
        resources::charge_native_work(work as usize)
    }

    fn scalar(&mut self, op: CoreOp, a: &V, b: &V, ty: &Type) -> NumericResult<V> {
        let words = |value| payload_bits(value).div_ceil(64).max(1);
        // Conservative cross-product charge for exact rational operations,
        // also bounding arbitrary-precision Horner and coefficient updates.
        self.charge(words(a).saturating_mul(words(b)))?;
        scalar_binary(op, a.clone(), b.clone(), ty)
    }
}

fn replace_charge(total: &mut u64, a: &V, b: &V) -> NumericResult<()> {
    *total = total
        .checked_sub(payload_bits(a))
        .and_then(|n| n.checked_add(payload_bits(b)))
        .filter(|&n| n <= MAX_OUTPUT_BITS)
        .ok_or(POLY_LIMIT)?;
    Ok(())
}

fn collect(
    items: impl IntoIterator<Item = NumericResult<V>>,
    len: usize,
) -> NumericResult<TrackedVec<V>> {
    if len > resources::limits().max_elements {
        return Err(POLY_LIMIT);
    }
    let mut output = TrackedVec::try_with_capacity(len)?;
    let mut total = 0;
    for value in items {
        let value = value?;
        replace_charge(&mut total, &V::Unit, &value)?;
        output.try_push(value)?;
    }
    Ok(output)
}

fn dense_result(shape: &[usize], output: TrackedVec<V>, span: Span) -> R<V> {
    let (cells, reservation) = output.into_parts();
    Dense::pack_values_reserved(shape.into(), cells, reservation, span)
}

fn coefficient_result(mut output: TrackedVec<V>, dense: bool, span: Span) -> R<V> {
    let logical = degree_len(Coefficients::sequence(&output)).map_err(|msg| error(span, msg))?;
    output.truncate(logical);
    if logical == 0 && dense {
        // Do not retain an allocation sized for the cancelled leading terms.
        drop(output);
        dense_result(&[0], TrackedVec::new(), span)
    } else if dense {
        dense_result(&[logical], output, span)
    } else if logical == 0 {
        Ok(V::Sequence([].into()))
    } else {
        Ok(V::Sequence(SharedValues::from_tracked(output)))
    }
}

fn horner(coefficients: Coefficients<'_>, at: &V, ty: &Type, work: &mut Work) -> NumericResult<V> {
    let Some(degree) = coefficients.len.checked_sub(1) else {
        return numeric_identity(ty, false);
    };
    let mut acc = coefficients.get(degree);
    for i in (0..degree).rev() {
        let product = work.scalar(CoreOp::Mul, &acc, at, ty)?;
        acc = work.scalar(CoreOp::Add, &product, &coefficients.get(i), ty)?;
    }
    Ok(acc)
}

fn evaluate(coefficients: Coefficients<'_>, at: &V, ty: &Type, span: Span) -> R<V> {
    let fault = |msg| error(span, msg);
    let mut work = Work::new();
    let evaluate_many = |points: &Storage<'_>, elem: &Type, work: &mut Work| {
        let len = match &points {
            Storage::Sequence(xs) => xs.len(),
            Storage::Dense(xs) => xs.len(),
        };
        // Empty points still checked the coefficient rank above, but no
        // authored Horner evaluation visits (or trims) any coefficients.
        if len == 0 {
            return Ok(TrackedVec::new());
        }
        let coefficients = coefficients.trim()?;
        collect(
            (0..len).map(|i| {
                work.charge(1)?;
                let point = match &points {
                    Storage::Sequence(xs) => xs[i].clone(),
                    Storage::Dense(xs) => xs.value(i),
                };
                horner(coefficients, &point, elem, work)
            }),
            len,
        )
    };
    match at {
        V::Sequence(points) => {
            let Type::Seq(elem) = ty else {
                return Err(fault(
                    "checked polynomial point sequence lost its result carrier",
                ));
            };
            let output =
                evaluate_many(&Storage::Sequence(points), elem, &mut work).map_err(fault)?;
            Ok(V::Sequence(SharedValues::from_tracked(output)))
        }
        V::Dense(points) => {
            let elem = ty.array_element().ok_or_else(|| {
                fault("checked dense polynomial points lost their result carrier")
            })?;
            let output = evaluate_many(&Storage::Dense(points), elem, &mut work).map_err(fault)?;
            dense_result(points.shape(), output, span)
        }
        _ => horner(coefficients.trim().map_err(fault)?, at, ty, &mut work).map_err(fault),
    }
}

fn combine(
    op: CoreOp,
    lhs: Coefficients<'_>,
    rhs: Coefficients<'_>,
    ty: &Type,
) -> NumericResult<TrackedVec<V>> {
    let len = lhs.len.max(rhs.len);
    let zero = numeric_identity(ty, false)?;
    let mut work = Work::new();
    collect(
        (0..len).map(|i| {
            let left = if i < lhs.len {
                lhs.get(i)
            } else {
                zero.clone()
            };
            let right = if i < rhs.len {
                rhs.get(i)
            } else {
                zero.clone()
            };
            work.scalar(op, &left, &right, ty)
        }),
        len,
    )
}

/// Full, zero-extended Cauchy convolution. For both coefficient carriers the
/// left index is outermost, all slots begin at the checked zero, and every
/// pair completes multiply then add. Valid array windows have a different
/// geometry and do not provide this arithmetic/order contract.
fn convolve(
    lhs: Coefficients<'_>,
    rhs: Coefficients<'_>,
    ty: &Type,
) -> NumericResult<TrackedVec<V>> {
    if lhs.len == 0 || rhs.len == 0 {
        return Ok(TrackedVec::new());
    }
    let len = lhs.len.checked_add(rhs.len - 1).ok_or(POLY_LIMIT)?;
    if len > resources::limits().max_elements || lhs.len.saturating_mul(rhs.len) > MAX_PAIRS {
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
    for i in 0..lhs.len {
        let a = lhs.get(i);
        for j in 0..rhs.len {
            let p = work.scalar(CoreOp::Mul, &a, &rhs.get(j), ty)?;
            let dst = &mut output[i + j];
            let value = work.scalar(CoreOp::Add, dst, &p, ty)?;
            replace_charge(&mut total, dst, &value)?;
            *dst = value;
        }
    }
    Ok(output)
}

fn calculus(op: CoreOp, coefficients: Coefficients<'_>, ty: &Type) -> NumericResult<TrackedVec<V>> {
    let real = matches!(ty, Type::Prim(Prim::R));
    let index = |i: usize| {
        if real {
            V::Real(i as f64)
        } else {
            exact_i128(i as i128, Domain::Natural)
        }
    };
    let mut work = Work::new();
    match op {
        CoreOp::PolyDeriv => collect(
            (1..coefficients.len)
                .map(|i| work.scalar(CoreOp::Mul, &coefficients.get(i), &index(i), ty)),
            coefficients.len.saturating_sub(1),
        ),
        CoreOp::PolyInteg if coefficients.len == 0 => Ok(TrackedVec::new()),
        CoreOp::PolyInteg => collect(
            std::iter::once(numeric_identity(ty, false)).chain(
                (0..coefficients.len)
                    .map(|i| work.scalar(CoreOp::Div, &coefficients.get(i), &index(i + 1), ty)),
            ),
            coefficients.len.checked_add(1).ok_or(POLY_LIMIT)?,
        ),
        _ => Err("invalid checked polynomial calculus operator"),
    }
}

pub(super) fn apply(op: CoreOp, args: &[V], ty: &Type, span: Span) -> R<V> {
    use CoreOp::*;
    let fault = |msg| error(span, msg);
    let coefficients = |value| Coefficients::read(value)?.trim();
    match (op, args) {
        (PolyEval, [poly, at]) => evaluate(Coefficients::read(poly).map_err(fault)?, at, ty, span),
        (PolyDegree, [poly]) => {
            let len = coefficients(poly).map_err(fault)?.len;
            Ok(V::Optional(len.checked_sub(1).map(|degree| {
                Rc::new(exact_i128(degree as i128, Domain::Natural))
            })))
        }
        (PolyAdd | PolySub | PolyMul | PolyDeriv | PolyInteg, [first, rest @ ..]) => {
            let first = coefficients(first).map_err(fault)?;
            let elem = match (first.dense(), ty) {
                (true, ty) => ty.array_element(),
                (false, Type::Seq(elem)) => Some(elem.as_ref()),
                _ => None,
            }
            .ok_or_else(|| fault("checked polynomial output lost its coefficient carrier"))?;
            let output = match (op, rest) {
                (PolyAdd | PolySub | PolyMul, [second]) => {
                    let second = coefficients(second).map_err(fault)?;
                    if first.dense() != second.dense() {
                        return Err(fault(
                            "polynomial coefficient operands have different carriers",
                        ));
                    }
                    match op {
                        PolyAdd => combine(Add, first, second, elem),
                        PolySub => combine(Sub, first, second, elem),
                        PolyMul => convolve(first, second, elem),
                        _ => unreachable!("checked binary polynomial operation"),
                    }
                }
                (PolyDeriv | PolyInteg, []) => calculus(op, first, elem),
                _ => return Err(fault("invalid checked polynomial operands")),
            }
            .map_err(fault)?;
            coefficient_result(output, first.dense(), span)
        }
        _ => Err(fault("invalid checked polynomial operation")),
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
        assert_eq!(
            degree_len(Coefficients::sequence(&coefficients)),
            Err(resources::WORK_LIMIT)
        );
        assert_eq!(scope.work().remaining(), 0);
    }

    #[test]
    fn polynomium_constant_batches_charge_and_poll_for_each_produced_value() {
        use crate::hir_eval::cancellation::{CancellationToken, Scope, CANCELLED};
        let cs = [exact_i128(7, Domain::Integer)];
        let points = V::Sequence([exact_i128(0, Domain::Integer)].into());
        let ty = Type::Seq(Box::new(Type::Prim(Prim::Z)));
        let coefficients = Coefficients::sequence(&cs);
        let mut options = resources::RuntimeOptions::default();
        options.resources.max_work = 1; // the sole coefficient's tail scan
        let scope = resources::enter(options).unwrap();
        let err = evaluate(coefficients, &points, &ty, Span::default())
            .err()
            .expect("the point's publication requires work");
        assert!(err.into_error().message.contains(resources::WORK_LIMIT));
        assert_eq!(scope.work().remaining(), 0);

        let token = CancellationToken::new();
        let _cancel = Scope::enter(Some(&token));
        token.cancel();
        let err = evaluate(coefficients, &points, &ty, Span::default())
            .err()
            .expect("the polynomial batch observes cancellation");
        assert!(err.into_error().message.contains(CANCELLED));
    }

    #[test]
    fn zero_tail_scans_observe_cancellation() {
        use crate::hir_eval::cancellation::{CancellationToken, Scope, CANCELLED};
        let token = CancellationToken::new();
        let _scope = Scope::enter(Some(&token));
        token.cancel();
        assert_eq!(
            degree_len(Coefficients::sequence(&[exact_i128(0, Domain::Integer)])),
            Err(CANCELLED)
        );
    }
}
