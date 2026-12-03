//! Heap representation and algorithms reached only when an exact value is
//! decimal or cannot be held in the inline fraction.
use super::super::{array::Dense, resources, CoreOp, Domain, Exact, NumericResult, DIV_BY_ZERO, V};
use super::{
    arithmetic::{NEGATIVE_SQRT, NONFINITE_REAL},
    decimal::Decimal,
    weighted,
};
use crate::hir_eval::resources::SharedValues;
use num_bigint::{BigInt, BigUint};
use num_integer::Integer;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};
use std::{cmp::Ordering, fmt, rc::Rc};

pub(in crate::hir_eval) const RESOURCE: &str = "exact numeric resource bit limit exceeded";

pub(in crate::hir_eval) fn max_bits() -> u64 {
    resources::limits().max_exact_bits
}

pub(in crate::hir_eval) fn decimal_digit_limit() -> usize {
    // 30103/100000 is just above log10(2); leave room for a sign and rounding.
    ((u128::from(max_bits()) * 30_103 / 100_000 + 4).min(usize::MAX as u128)) as usize
}

pub(in crate::hir_eval) fn guard_inline(value: Exact) -> NumericResult<Exact> {
    let limit = max_bits();
    if limit < 128 {
        let bits = |n: i128| u64::from(u128::BITS - n.unsigned_abs().leading_zeros());
        if bits(value.numerator()).max(bits(value.denominator())) > limit {
            return Err(RESOURCE);
        }
    }
    Ok(value)
}

pub(in crate::hir_eval) fn guard_value(value: V) -> NumericResult<V> {
    if let V::Exact(exact) = value {
        guard_inline(exact)?;
    }
    Ok(value)
}

/// User data and callback-built values have already gone through the scalar
/// guards. Some primitives synthesize integers inside a result, sequence, or
/// record (for example date offsets and stable sort indices). Check those
/// value boundaries under narrower host caps. The default fast path makes
/// no walk, and nested values use an explicit depth-first stack.
pub(in crate::hir_eval) fn guard_embedded(value: V) -> NumericResult<V> {
    let limit = max_bits();
    if limit >= 128 {
        return Ok(value);
    }
    let bits = |n: i128| u64::from(u128::BITS - n.unsigned_abs().leading_zeros());
    enum Next {
        Value(V),
        Items(SharedValues<V>, usize),
        Table(Rc<crate::hir_eval::Table>, usize),
        Dense(Rc<Dense>, usize),
        Record(crate::hir_eval::value::Record, usize),
        Dict(SharedValues<(V, V)>, usize),
    }
    let mut pending = vec![Next::Value(value.clone())];
    while let Some(next) = pending.pop() {
        match next {
            Next::Value(item) => match item {
                V::Exact(n) if bits(n.numerator()).max(bits(n.denominator())) > limit => {
                    return Err(RESOURCE)
                }
                V::Sequence(xs) | V::Tuple(xs) => pending.push(Next::Items(xs, 0)),
                V::Table(table) => pending.push(Next::Table(table, 0)),
                V::Dense(xs) => pending.push(Next::Dense(xs, 0)),
                V::Record(fs) => pending.push(Next::Record(fs, 0)),
                V::Dict(entries) => pending.push(Next::Dict(entries, 0)),
                V::Optional(Some(item)) | V::Outcome(Ok(item)) => {
                    pending.push(Next::Value((*item).clone()))
                }
                V::Outcome(Err(f)) => pending.push(Next::Value((*f.payload).clone())),
                V::Variant(v) => pending.push(Next::Items(v.fields.clone(), 0)),
                _ => {}
            },
            Next::Items(xs, i) if i < xs.len() => {
                let value = xs[i].clone();
                pending.push(Next::Items(xs, i + 1));
                pending.push(Next::Value(value));
            }
            Next::Table(table, i) => {
                if let Some(row) = table.get(i) {
                    pending.push(Next::Table(table, i + 1));
                    pending.push(Next::Value(row));
                }
            }
            Next::Dense(xs, i) if i < xs.len() => {
                let value = xs.value(i);
                pending.push(Next::Dense(xs, i + 1));
                pending.push(Next::Value(value));
            }
            Next::Record(fs, i) if i < fs.len() => {
                let value = fs.get(i).expect("checked record index").1.clone();
                pending.push(Next::Record(fs, i + 1));
                pending.push(Next::Value(value));
            }
            Next::Dict(entries, i) if i < entries.len() => {
                let (key, value) = entries[i].clone();
                pending.push(Next::Dict(entries, i + 1));
                pending.push(Next::Value(value));
                pending.push(Next::Value(key));
            }
            _ => {}
        }
    }
    Ok(value)
}

#[derive(Clone)]
pub(in crate::hir_eval) enum Wide {
    Exact { ratio: BigRational, domain: Domain },
    Decimal(Decimal),
}
/// The exact value and its one persistent reservation have identical lifetimes.
pub(in crate::hir_eval) struct TrackedWide {
    repr: Wide,
    _memory: resources::MemoryReservation,
}

impl TrackedWide {
    pub(in crate::hir_eval) fn repr(&self) -> &Wide {
        &self.repr
    }

    pub(super) fn admit(repr: Wide) -> NumericResult<V> {
        let payload = match &repr {
            Wide::Exact { ratio, .. } => {
                limb_bytes(ratio.numer().bits())?.checked_add(limb_bytes(ratio.denom().bits())?)
            }
            Wide::Decimal(decimal) => Some(limb_bytes(decimal.storage_bits())?),
        };
        let header = std::alloc::Layout::new::<[usize; 2]>()
            .extend(std::alloc::Layout::new::<Self>())
            .map_err(|_| resources::TRACKED_MEMORY_LIMIT)?
            .0
            .pad_to_align()
            .size();
        let bytes = payload
            .and_then(|payload| payload.checked_add(header))
            .ok_or(resources::TRACKED_MEMORY_LIMIT)?;
        let memory = resources::reserve_classified(bytes, resources::ReservationClass::WideExact)?;
        // BigInt arithmetic may retain excess digit capacity. The pinned
        // num-bigint's Clone rebuilds the normalized digits at used length
        // (zero and one limb are inline), after we reserve that payload.
        // Scratch space allocated during arithmetic is separate from this
        // lease; it does not survive in a shared Flux value.
        Ok(V::Wide(Rc::new(Self {
            repr: repr.clone(),
            _memory: memory,
        })))
    }
}

fn limb_bytes(bits: u64) -> NumericResult<usize> {
    // num-bigint's internal limb is u64 on 64-bit targets and u32 elsewhere.
    let digit_bytes = if cfg!(target_pointer_width = "64") {
        8
    } else {
        4
    };
    let digits = bits.div_ceil(digit_bytes as u64 * 8);
    if digits < 2 {
        return Ok(0);
    }
    usize::try_from(digits)
        .ok()
        .and_then(|n| n.checked_mul(digit_bytes))
        .ok_or(resources::TRACKED_MEMORY_LIMIT)
}

impl fmt::Display for TrackedWide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.repr, f)
    }
}

impl fmt::Display for Wide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exact { ratio, .. } => write!(f, "{ratio}"),
            Self::Decimal(d) => write!(f, "{d}"),
        }
    }
}
pub(in crate::hir_eval) fn guard(x: &BigInt) -> NumericResult<()> {
    if x.bits() > max_bits() {
        Err(RESOURCE)
    } else {
        Ok(())
    }
}
pub(in crate::hir_eval) fn parse_int(s: &str) -> NumericResult<BigInt> {
    if s.trim_start_matches(['-', '+'])
        .trim_start_matches('0')
        .len()
        > decimal_digit_limit()
    {
        return Err(RESOURCE);
    }
    let n = s
        .parse::<BigInt>()
        .map_err(|_| "expected an exact integer")?;
    guard(&n)?;
    Ok(n)
}
pub(in crate::hir_eval) fn ratio(v: &V) -> NumericResult<BigRational> {
    Ok(match v {
        V::Exact(x) => {
            BigRational::new_raw(BigInt::from(x.numerator()), BigInt::from(x.denominator()))
        }
        V::Wide(x) => match x.repr() {
            Wide::Exact { ratio, .. } => ratio.clone(),
            Wide::Decimal(x) => x.exact()?,
        },
        _ => return Err("expected an exact number"),
    })
}
pub(in crate::hir_eval) fn kind(v: &V) -> Option<Domain> {
    match v {
        V::Exact(x) => Some(x.domain),
        V::Wide(x) => match x.repr() {
            Wide::Exact { domain, .. } => Some(*domain),
            Wide::Decimal(_) => Some(Domain::Decimal),
        },
        _ => None,
    }
}
pub(in crate::hir_eval) fn ratio_value(ratio: BigRational, domain: Domain) -> NumericResult<V> {
    guard(ratio.numer())?;
    guard(ratio.denom())?;
    match domain {
        Domain::Natural if ratio.numer().is_negative() || !ratio.is_integer() => {
            return Err("cannot represent value as n")
        }
        Domain::Integer if !ratio.is_integer() => return Err("cannot represent value as z"),
        Domain::Decimal => return Err("decimal representation requires explicit scale metadata"),
        _ => {}
    }
    if let (Some(n), Some(d)) = (ratio.numer().to_i128(), ratio.denom().to_i128()) {
        Ok(V::Exact(Exact::from_reduced(n, d, domain)))
    } else {
        TrackedWide::admit(Wide::Exact { ratio, domain })
    }
}
pub(in crate::hir_eval) fn integral(v: &V) -> NumericResult<BigInt> {
    if let V::Exact(n) = v {
        return Ok(BigInt::from(n.integral()?));
    }
    let ratio = ratio(v)?;
    if !ratio.is_integer() {
        return Err("expected an integral value");
    }
    Ok(ratio.into_raw().0)
}
/// Cap a repetition count at the host's index width without cloning wide values.
pub(in crate::hir_eval) fn iteration_count(value: &V) -> NumericResult<usize> {
    match value {
        V::Exact(n)
            if n.domain == Domain::Natural && n.denominator() == 1 && n.numerator() >= 0 =>
        {
            Ok(usize::try_from(n.numerator()).unwrap_or(usize::MAX))
        }
        V::Wide(w) => match w.repr() {
            Wide::Exact {
                ratio,
                domain: Domain::Natural,
            } if ratio.is_integer() && !ratio.is_negative() => {
                Ok(ratio.numer().to_usize().unwrap_or(usize::MAX))
            }
            _ => Err("iteration requires a natural count"),
        },
        _ => Err("iteration requires a natural count"),
    }
}
pub(in crate::hir_eval) fn exponent(b: &V) -> NumericResult<BigInt> {
    let e = integral(b)?;
    if e.is_negative() || kind(b) != Some(Domain::Natural) {
        return Err("power requires a natural exponent");
    }
    Ok(e)
}
enum Input<'a> {
    Inline(&'a Exact),
    Rational(&'a BigRational),
    Decimal(&'a Decimal),
}

impl<'a> Input<'a> {
    fn of(value: &'a V) -> NumericResult<Self> {
        match value {
            V::Exact(n) => Ok(Self::Inline(n)),
            V::Wide(w) => match w.repr() {
                Wide::Exact { ratio, .. } => Ok(Self::Rational(ratio)),
                Wide::Decimal(d) => Ok(Self::Decimal(d)),
            },
            _ => Err("expected an exact number"),
        }
    }

    fn bits(&self) -> (u128, u128) {
        let bits = |n: i128| u128::from(u128::BITS - n.unsigned_abs().leading_zeros());
        match self {
            Self::Inline(n) => (bits(n.numerator()), bits(n.denominator())),
            Self::Rational(n) => (u128::from(n.numer().bits()), u128::from(n.denom().bits())),
            Self::Decimal(n) => (u128::from(n.storage_bits()), weighted::ten_bits(n.scale())),
        }
    }

    fn is_zero(&self) -> bool {
        self.bits().0 == 0
    }

    fn signed_unit(&self) -> Option<i8> {
        match self {
            Self::Inline(n) if n.numerator().unsigned_abs() == n.denominator() as u128 => {
                Some(n.numerator().signum() as i8)
            }
            Self::Rational(n) if n.numer().magnitude() == n.denom().magnitude() => {
                Some(if n.is_negative() { -1 } else { 1 })
            }
            _ => None,
        }
    }

    // An exact-decimal has no integer quotient/remainder signature in HIR.
    // Leave the old normalized-rational check for any mixed internal callers.
    fn integral(&self) -> Option<bool> {
        match self {
            Self::Inline(n) => Some(n.denominator() == 1),
            Self::Rational(n) => Some(n.is_integer()),
            Self::Decimal(_) => None,
        }
    }

    fn compare_integral_natural(&self, rhs: &Self) -> Option<Ordering> {
        // Only typed n results use this guard; their operands are
        // integral and nonnegative before either path executes.
        match (self, rhs) {
            (Self::Inline(a), Self::Inline(b)) if a.denominator() == 1 && b.denominator() == 1 => {
                Some(a.numerator().cmp(&b.numerator()))
            }
            (Self::Rational(a), Self::Rational(b)) if a.is_integer() && b.is_integer() => {
                Some(a.numer().cmp(b.numer()))
            }
            (Self::Inline(a), Self::Rational(b)) if a.denominator() == 1 && b.is_integer() => {
                Some(BigInt::from(a.numerator()).cmp(b.numer()))
            }
            (Self::Rational(a), Self::Inline(b)) if a.is_integer() && b.denominator() == 1 => {
                Some(a.numer().cmp(&BigInt::from(b.numerator())))
            }
            _ => None,
        }
    }
}

pub(in crate::hir_eval) fn gcd_scratch(
    a: &V,
    b: &V,
    lcm: bool,
) -> NumericResult<Option<resources::MemoryReservation>> {
    let left = Input::of(a)?;
    if left.integral() == Some(false) {
        return Err("expected an integral value");
    }
    let right = Input::of(b)?;
    if right.integral() == Some(false) {
        return Err("expected an integral value");
    }
    let (a, ad) = left.bits();
    let (b, bd) = right.bits();
    if lcm && a != 0 && b != 0 {
        // After GCD, LCM also divides and multiplies with an unreduced
        // product as its result-width bound.
        weighted::admit(
            &[a, b, ad, bd, a.max(b), weighted::product_bits(a, b)],
            &[(a, b), (a, b)],
        )
    } else {
        weighted::admit(&[a, b, ad, bd, a.max(b)], &[(a, b)])
    }
}

pub(in crate::hir_eval) fn unary_scratch(
    value: &V,
) -> NumericResult<Option<resources::MemoryReservation>> {
    let (n, d) = Input::of(value)?.bits();
    weighted::admit(&[n, d, n, d], &[])
}

/// Borrow a natural exponent instead of making an unadmitted wide copy.
fn exponent_parts(b: &V, input: &Input<'_>) -> NumericResult<(bool, bool, Option<u32>)> {
    let parts = match input {
        Input::Inline(n) => {
            let n = n.integral()?;
            (n < 0, n == 0, n & 1 != 0, u32::try_from(n).ok())
        }
        Input::Rational(n) if n.is_integer() => {
            let n = n.numer();
            (n.is_negative(), n.is_zero(), n.is_odd(), n.to_u32())
        }
        Input::Rational(_) => return Err("expected an integral value"),
        Input::Decimal(_) => {
            let exp = exponent(b)?;
            return Ok((exp.is_zero(), exp.is_odd(), exp.to_u32()));
        }
    };
    if kind(b) != Some(Domain::Natural) || parts.0 {
        return Err("power requires a natural exponent");
    }
    Ok((parts.1, parts.2, parts.3))
}

fn arithmetic_scratch(
    op: CoreOp,
    a: (u128, u128),
    b: (u128, u128),
) -> NumericResult<Option<resources::MemoryReservation>> {
    use CoreOp::*;
    let ((an, ad), (bn, bd)) = (a, b);
    let product = weighted::product_bits;
    match op {
        Add | Sub if ad == 1 && bd == 1 => weighted::admit(&[an, bn, an.max(bn) + 1], &[]),
        Add | Sub => {
            let (left, right, den) = (product(an, bd), product(bn, ad), product(ad, bd));
            weighted::admit(
                &[an, ad, bn, bd, left, right, den, left.max(right) + 1],
                &[(an, bd), (bn, ad), (ad, bd), (left.max(right) + 1, den)],
            )
        }
        Mul => weighted::admit(
            &[an, ad, bn, bd, product(an, bn), product(ad, bd)],
            &[(an, bn), (ad, bd), (an, bd), (bn, ad)],
        ),
        Div => weighted::admit(
            &[an, ad, bn, bd, product(an, bd), product(ad, bn)],
            &[(an, bd), (ad, bn), (an, bn), (ad, bd)],
        ),
        Quotient | Remainder => weighted::admit(&[an, ad, bn, bd, an.max(bn)], &[(an, bn)]),
        _ => Err("invalid wide exact operation"),
    }
}

pub(in crate::hir_eval) fn binary(op: CoreOp, a: &V, b: &V, domain: Domain) -> NumericResult<V> {
    use CoreOp::*;
    let (left, right) = (Input::of(a)?, Input::of(b)?);
    if op == Div && right.is_zero() {
        return Err(DIV_BY_ZERO);
    }
    if op == Sub
        && domain == Domain::Natural
        && left
            .compare_integral_natural(&right)
            .is_some_and(Ordering::is_lt)
    {
        return Err("natural subtraction underflow");
    }
    if matches!(op, Quotient | Remainder) {
        if left.integral() == Some(false) || right.integral() == Some(false) {
            return Err("expected an integral value");
        }
        if right.is_zero() && left.integral() == Some(true) {
            return Err(DIV_BY_ZERO);
        }
    }

    if op == Pow {
        let (zero, odd, exponent) = exponent_parts(b, &right)?;
        // Checked decimal powers use decimal_binary. A mixed internal
        // call still uses normalized magnitude bounds, not decimal scale.
        let _decimal_scratch = if matches!(left, Input::Decimal(_)) && !zero && !left.is_zero() {
            let (n, d) = left.bits();
            weighted::admit(&[n, d, n, d], &[(n, d)])?
        } else {
            None
        };
        let decimal_ratio = (matches!(left, Input::Decimal(_)) && !zero && !left.is_zero())
            .then(|| ratio(a))
            .transpose()?;
        let left = decimal_ratio.as_ref().map_or(left, Input::Rational);
        let n = if zero {
            Some(1)
        } else if left.is_zero() {
            Some(0)
        } else {
            left.signed_unit().map(|unit| if odd { unit } else { 1 })
        };
        if let Some(n) = n {
            return ratio_value(BigRational::from_integer(BigInt::from(n)), domain);
        }
        let exp = exponent.ok_or(RESOURCE)?;
        let (an, ad) = left.bits();
        if (an.max(ad) - 1) * u128::from(exp) >= u128::from(max_bits()) {
            return Err(RESOURCE);
        }
        let (nr, dr) = (weighted::power_bits(an, exp), weighted::power_bits(ad, exp));
        // Repeated squaring's operand sizes increase geometrically; the
        // terminal width bounds the aggregate word-pair estimate.
        let _scratch = weighted::admit(&[an, ad, nr, dr], &[(nr, nr), (dr, dr)])?;
        let x = decimal_ratio.map_or_else(|| ratio(a), Ok)?;
        let result = BigRational::new_raw(x.numer().pow(exp), x.denom().pow(exp));
        return ratio_value(result, domain);
    }

    // Both operands are integral in the checked n / z multiply path.
    // Reject a provably too-large result before weighted work or scratch.
    if op == Mul && left.integral() == Some(true) && right.integral() == Some(true) {
        let (an, bn) = (left.bits().0, right.bits().0);
        if an != 0 && bn != 0 && an + bn - 1 > u128::from(max_bits()) {
            return Err(RESOURCE);
        }
    }

    let _scratch = arithmetic_scratch(op, left.bits(), right.bits())?;
    let x = ratio(a)?;
    let y = ratio(b)?;
    let result = match op {
        Add => x + y,
        Sub => {
            let z = x - y;
            if domain == Domain::Natural && z.is_negative() {
                return Err("natural subtraction underflow");
            }
            z
        }
        Mul => x * y,
        Div => x / y,
        Quotient | Remainder => {
            if !x.is_integer() || !y.is_integer() {
                return Err("expected an integral value");
            }
            let (x, y) = (x.into_raw().0, y.into_raw().0);
            if y.is_zero() {
                return Err(DIV_BY_ZERO);
            }
            BigRational::from_integer(if op == Quotient {
                x.div_floor(&y)
            } else {
                x.mod_floor(&y)
            })
        }
        _ => return Err("invalid wide exact operation"),
    };
    ratio_value(result, if op == Div { Domain::Rational } else { domain })
}

/// Convert a stored finite binary64 payload to its exact mathematical value.
pub(in crate::hir_eval) fn from_real(value: f64) -> NumericResult<BigRational> {
    if !value.is_finite() {
        return Err("nonfinite real value");
    }
    let bits = value.to_bits();
    let e = ((bits >> 52) & 0x7ff) as i32;
    let m = bits & ((1u64 << 52) - 1);
    let (m, shift) = if e == 0 {
        (m, -1074)
    } else {
        (m | (1u64 << 52), e - 1075)
    };
    let mut n = BigInt::from(m);
    if bits >> 63 != 0 {
        n = -n
    }
    Ok(if shift >= 0 {
        BigRational::from_integer(n << (shift as usize))
    } else {
        BigRational::new(n, BigInt::one() << ((-shift) as usize))
    })
}

/// Round a reduced exact fraction straight to IEEE binary64; no double rounding.
pub(in crate::hir_eval) fn to_real(x: &BigRational) -> NumericResult<f64> {
    if x.is_zero() {
        return Ok(0.0);
    }
    let sign = u64::from(x.is_negative()) << 63;
    let n = x.numer().magnitude();
    let d = x.denom().magnitude();
    let mut e = n.bits() as i64 - d.bits() as i64;
    if e > 1024 {
        return Err("nonfinite real result");
    }
    if e < -1075 {
        return Ok(f64::from_bits(sign));
    }
    if if e >= 0 {
        n < &(d << (e as usize))
    } else {
        &(n << ((-e) as usize)) < d
    } {
        e -= 1;
    }
    if e >= 1024 {
        return Err("nonfinite real result");
    }
    let normal = e >= -1022;
    let scale = if normal { 52 - e } else { 1074 };
    let round = |n: &BigUint, d: &BigUint| -> NumericResult<u64> {
        let (q, r) = n.div_rem(d);
        let bump = (&r << 1usize).cmp(d);
        let q = q.to_u64().ok_or("nonfinite real result")?;
        Ok(q + u64::from(bump.is_gt() || (bump.is_eq() && q & 1 == 1)))
    };
    let mut q = if scale >= 0 {
        round(&(n << (scale as usize)), d)?
    } else {
        round(n, &(d << ((-scale) as usize)))?
    };
    if !normal {
        return Ok(f64::from_bits(sign | q));
    }
    if q == (1u64 << 53) {
        q >>= 1;
        e += 1;
    }
    if e >= 1024 {
        return Err("nonfinite real result");
    }
    Ok(f64::from_bits(
        sign | (((e + 1023) as u64) << 52) | (q & ((1u64 << 52) - 1)),
    ))
}

/// A wide exact radicand need not itself fit binary64. Round its square root
/// from integer bounds so neither intermediate overflow nor cancellation in a
/// lossy converted radicand determines the result.
pub(in crate::hir_eval) fn sqrt(x: &BigRational) -> NumericResult<f64> {
    if x.is_negative() {
        return Err(NEGATIVE_SQRT);
    }
    if x.is_zero() {
        return Ok(0.0);
    }
    let n = x.numer().magnitude();
    let d = x.denom().magnitude();
    let mut e = n.bits() as i64 - d.bits() as i64;
    // Only compare at nearby exponents. The most extreme estimates can be
    // classified before a shift, avoiding work proportional to input width.
    if e > 2048 {
        return Err(NONFINITE_REAL);
    }
    if e < -2150 {
        return Ok(0.0);
    }
    if if e >= 0 {
        n < &(d << e as usize)
    } else {
        &(n << (-e) as usize) < d
    } {
        e -= 1;
    }
    let mut exponent = e.div_euclid(2);
    if exponent >= 1024 {
        return Err(NONFINITE_REAL);
    }
    let normal = exponent >= -1022;
    let shift = 2 * if normal { 52 - exponent } else { 1074 };
    let rounded = |num: &BigUint, den: &BigUint| -> NumericResult<u64> {
        let q = (num / den).sqrt().to_u64().ok_or(NONFINITE_REAL)?;
        let mid = BigUint::from(2 * q + 1);
        let cmp = (num << 2usize).cmp(&(&mid * &mid * den));
        Ok(q + u64::from(cmp.is_gt() || (cmp.is_eq() && q & 1 == 1)))
    };
    let mut significand = if shift >= 0 {
        rounded(&(n << shift as usize), d)?
    } else {
        rounded(n, &(d << (-shift) as usize))?
    };
    if !normal {
        // This also encodes the carry into the smallest normal correctly.
        return Ok(f64::from_bits(significand));
    }
    if significand == 1u64 << 53 {
        significand >>= 1;
        exponent += 1;
    }
    if exponent >= 1024 {
        return Err(NONFINITE_REAL);
    }
    Ok(f64::from_bits(
        (((exponent + 1023) as u64) << 52) | (significand & ((1u64 << 52) - 1)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::{resources, ResourcePolicy, RuntimeOptions};

    fn scope(max_memory: usize, max_exact_bits: u64) -> resources::Scope {
        resources::enter(RuntimeOptions {
            resources: ResourcePolicy {
                max_memory,
                max_exact_bits,
                ..ResourcePolicy::default()
            },
            optimize: true,
        })
        .unwrap()
    }

    #[test]
    fn wide_payload_lease_is_shared_and_released_with_the_last_owner() {
        let _scope = scope(5_000, 32_000);
        let cap = resources::available_memory();
        let wide = || {
            ratio_value(
                BigRational::new(
                    (BigInt::one() << 8_000usize) + 1,
                    BigInt::one() << 8_000usize,
                ),
                Domain::Rational,
            )
        };
        let value = wide().unwrap();
        let charged = cap - resources::available_memory();
        assert!(
            (2_000..3_000).contains(&charged),
            "measure both wide magnitudes and the shared header: {charged}"
        );
        let second = wide();
        let alias = value.clone();
        assert_eq!(resources::available_memory(), cap - 2 * charged);
        let second = second.unwrap();
        assert!(matches!(wide(), Err(resources::TRACKED_MEMORY_LIMIT)));
        drop(value);
        assert_eq!(resources::available_memory(), cap - 2 * charged);
        assert_eq!(ratio(&alias).unwrap(), ratio(&second).unwrap());
        drop(second);
        assert_eq!(resources::available_memory(), cap - charged);
        drop(alias);
        assert_eq!(resources::available_memory(), cap);
    }

    #[test]
    fn boxed_decimals_admit_compact_coefficient_and_can_share_exact_conversion() {
        let _scope = scope(5_000, 32_000);
        let cap = resources::available_memory();
        let small = crate::hir_eval::decimal::decimal_literal("0.000").unwrap();
        let inline = cap - resources::available_memory();
        assert!(inline > 0, "even inline coefficients own a shared header");
        let source = "9".repeat(1000) + ".2300";
        let large = crate::hir_eval::decimal::decimal_literal(&source).unwrap();
        let after_pair = resources::available_memory();
        assert!(cap - after_pair >= inline * 2 + 400);
        let alias = crate::hir_eval::decimal::decimal_from_exact(&large).unwrap();
        assert_eq!(resources::available_memory(), after_pair);
        drop(large);
        assert_eq!(resources::available_memory(), after_pair);
        let V::Wide(alias) = alias else {
            panic!("exact conversion did not preserve the decimal");
        };
        assert_eq!(alias.to_string(), source);
        drop(alias);
        assert_eq!(resources::available_memory(), cap - inline);
        drop(small);
        assert_eq!(resources::available_memory(), cap);
    }

    #[test]
    fn exact_bit_guard_is_checked_before_persistent_admission() {
        let _scope = scope(1, 64);
        assert!(matches!(
            ratio_value(
                BigRational::from_integer(BigInt::one() << 256usize),
                Domain::Integer,
            ),
            Err(RESOURCE)
        ));
        assert!(matches!(
            crate::hir_eval::decimal::decimal_literal(&"9".repeat(64)),
            Err("decimal coefficient exceeds the resource bit limit")
        ));
        assert_eq!(resources::available_memory(), 1);
    }
}
