//! Pure checked statistics. Binary64 samples use their exact dyadic values as
//! an accumulation representation; a result is rounded only when emitted.
use super::natural;
use crate::hir_eval::{
    array::Dense, as_seq, error, resources, wide, CoreOp, Domain, Eval, NumericResult, Prim, Span,
    Type, R, V,
};
use num_bigint::BigInt;
use num_rational::BigRational as Q;
use num_traits::{One, Signed, ToPrimitive, Zero};
use resources::MemoryReservation;
use std::{borrow::Cow, ops::Deref, rc::Rc};

mod dyadic;
mod moments;
mod order;
mod series;
mod summary;

struct Call<'a, 'e> {
    eval: &'a mut Eval<'e>,
    span: Span,
}

impl Call<'_, '_> {
    fn work(&mut self, length: usize, passes: usize) -> R<()> {
        self.eval
            .charge_work(length.saturating_mul(passes), self.span)
    }

    fn sorting(&mut self, len: usize) -> R<()> {
        let levels = usize::BITS - len.leading_zeros();
        self.work(len, levels as usize + 1)
    }

    fn vec<T>(&self, len: usize) -> R<(Vec<T>, MemoryReservation)> {
        let lease = self.number(resources::reserve_for::<T>(len))?;
        let mut vec = Vec::new();
        vec.try_reserve_exact(len)
            .map_err(|_| error(self.span, "statistics allocation exceeded host resources"))?;
        Ok((vec, lease))
    }

    fn number<T>(&self, value: NumericResult<T>) -> R<T> {
        value.map_err(|message| error(self.span, message))
    }

    fn fail(&self, message: &'static str) -> crate::hir_eval::Control {
        error(self.span, message)
    }

    fn series<'a>(&self, value: &'a V) -> R<Series<'a>> {
        if let V::Dense(array) = value {
            debug_assert_eq!(array.shape().len(), 1, "statistical rank preflight");
            return Ok(array
                .real_slice()
                .map_or(Series::Dense(array), Series::Real));
        }
        self.number(as_seq(value)).map(Series::Sequence)
    }

    fn paired<'a>(&self, first: &'a V, second: &'a V) -> R<(Series<'a>, Series<'a>)> {
        let (a, b) = (self.series(first)?, self.series(second)?);
        if a.len() != b.len() {
            Err(self.fail("statistical samples must have equal lengths"))
        } else {
            Ok((a, b))
        }
    }
}

/// The statistical kernels retain their original traversal and arithmetic
/// order. Sequence inputs borrow existing values; packed contiguous reals
/// copy one scalar, and all other dense representations preserve logical
/// offset/stride through the admitted array view.
#[derive(Clone, Copy)]
enum Series<'a> {
    Sequence(&'a [V]),
    Real(&'a [f64]),
    Dense(&'a Dense),
}

impl<'a> Series<'a> {
    fn len(self) -> usize {
        match self {
            Self::Sequence(xs) => xs.len(),
            Self::Real(xs) => xs.len(),
            Self::Dense(xs) => xs.len(),
        }
    }

    fn is_empty(self) -> bool {
        self.len() == 0
    }

    fn at(self, index: usize) -> Cow<'a, V> {
        match self {
            Self::Sequence(xs) => Cow::Borrowed(&xs[index]),
            Self::Real(xs) => Cow::Owned(V::Real(xs[index])),
            Self::Dense(xs) => Cow::Owned(xs.value(index)),
        }
    }

    fn get(self, index: usize) -> Option<Cow<'a, V>> {
        (index < self.len()).then(|| self.at(index))
    }

    fn first(self) -> Option<Cow<'a, V>> {
        self.get(0)
    }

    fn iter(self) -> impl ExactSizeIterator<Item = Cow<'a, V>> {
        (0..self.len()).map(move |index| self.at(index))
    }
}

/// Checked numeric series domain. Exact results/intermediates respect the
/// exact-bit limit. Internal dyadic accumulators for real samples have fixed
/// exponent ranges and do not consume the user's exact-number allowance.
#[derive(Clone, Copy)]
enum Arithmetic {
    Exact,
    Real,
}

impl Arithmetic {
    fn is_real(self) -> bool {
        matches!(self, Self::Real)
    }

    fn check(self, number: Q) -> NumericResult<Q> {
        if !self.is_real() {
            wide::guard(number.numer())?;
            wide::guard(number.denom())?;
        }
        Ok(number)
    }

    fn read(self, value: &V) -> NumericResult<Q> {
        self.check(match value {
            V::Real(real) => wide::from_real(*real)?,
            _ => wide::ratio(value)?,
        })
    }

    fn add(self, x: &Q, y: &Q) -> NumericResult<Q> {
        self.check(x + y)
    }

    fn sub(self, x: &Q, y: &Q) -> NumericResult<Q> {
        self.check(x - y)
    }

    fn mul(self, x: &Q, y: &Q) -> NumericResult<Q> {
        self.check(x * y)
    }

    fn div(self, x: &Q, y: &Q) -> NumericResult<Q> {
        if y.is_zero() {
            return Err("undefined statistical denominator");
        }
        self.check(x / y)
    }

    fn square(self, x: &Q) -> NumericResult<Q> {
        self.mul(x, x)
    }

    fn value(self, number: Q) -> NumericResult<V> {
        if self.is_real() {
            Ok(V::Real(wide::to_real(&number)?))
        } else {
            wide::ratio_value(number, Domain::Rational)
        }
    }
}

fn q(n: usize) -> Q {
    Q::from_integer(BigInt::from(n))
}

fn real(num: &Q) -> NumericResult<V> {
    Ok(V::Real(wide::to_real(num)?))
}

fn signed_sqrt(num: &Q, negative: bool) -> NumericResult<V> {
    let root = wide::sqrt(num)?;
    Ok(V::Real(if negative { -root } else { root }))
}

fn some(value: V) -> V {
    V::Optional(Some(Rc::new(value)))
}

fn opt(value: Option<V>) -> V {
    V::Optional(value.map(Rc::new))
}

fn values(cells: Vec<V>, lease: MemoryReservation) -> V {
    V::Sequence(resources::SharedValues::adopt_slots(cells, lease))
}

fn empty_values() -> V {
    V::Sequence([].into())
}

fn probability(ar: Arithmetic, p: &V) -> NumericResult<Q> {
    let p = ar.read(p)?;
    if p.is_negative() || p > Q::one() {
        Err("statistical probability must be between 0 and 1")
    } else {
        Ok(p)
    }
}

fn percentile(ar: Arithmetic, p: &V) -> NumericResult<Q> {
    let p = ar.read(p)?;
    let hundred = q(100);
    if p.is_negative() || p > hundred {
        Err("statistical percentage must be between 0 and 100")
    } else {
        ar.div(&p, &hundred)
    }
}

fn offset(value: &V) -> NumericResult<usize> {
    // A natural beyond the host indexing range is also beyond every
    // admitted sequence length, so saturating preserves all index rules.
    let n = wide::integral(value)?;
    if n.is_negative() {
        return Err("statistical index must be a natural number");
    }
    Ok(n.to_usize().unwrap_or(usize::MAX))
}

fn window(value: &V) -> NumericResult<usize> {
    match offset(value)? {
        0 => Err("statistical window must be positive"),
        n => Ok(n),
    }
}

/// Exact values stored for stable ordering. In addition to tracking vector
/// slots, account for the limb payload while the keys are live.
struct KeyBuffer<T> {
    entries: Vec<T>,
    memory: Vec<MemoryReservation>,
    _slots: MemoryReservation,
    _leases: MemoryReservation,
}

impl<T> KeyBuffer<T> {
    fn new(call: &Call<'_, '_>, len: usize) -> R<Self> {
        let (entries, _slots) = call.vec(len)?;
        let (memory, _leases) = call.vec(len)?;
        Ok(Self {
            entries,
            memory,
            _slots,
            _leases,
        })
    }

    fn push(&mut self, call: &Call<'_, '_>, bytes: usize, value: T) -> R<()> {
        self.memory.push(call.number(resources::reserve(bytes))?);
        self.entries.push(value);
        Ok(())
    }
}

impl<T> Deref for KeyBuffer<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.entries
    }
}

fn ratio_bytes(value: &Q) -> usize {
    value
        .numer()
        .bits()
        .div_ceil(8)
        .saturating_add(value.denom().bits().div_ceil(8))
        .try_into()
        .unwrap_or(usize::MAX)
}

pub(in crate::hir_eval) fn apply(
    op: CoreOp,
    args: &[V],
    operand_types: &[Type],
    _ty: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    let mut call = Call { eval, span };
    let ar = if operand_types.iter().any(|ty| {
        matches!(ty, Type::Seq(element) if element.as_ref() == &Type::Prim(Prim::R))
            || ty.array_element() == Some(&Type::Prim(Prim::R))
    }) {
        Arithmetic::Real
    } else {
        Arithmetic::Exact
    };
    match (op, args) {
        (StatDescribe, [xs]) => {
            let xs = call.series(xs)?;
            summary::describe(xs, ar, &mut call)
        }
        (StatMean | StatVar | StatVars | StatSd | StatSds | StatSkew | StatKurt, [xs]) => {
            let xs = call.series(xs)?;
            call.work(
                xs.len(),
                if matches!(op, StatSkew | StatKurt) {
                    3
                } else {
                    2
                },
            )?;
            call.number(moments::describe(op, xs, ar))
        }
        (StatCov | StatCovs | StatCor, [xs, ys]) => {
            let (xs, ys) = call.paired(xs, ys)?;
            call.work(xs.len(), 4)?;
            call.number(moments::bivariate(op, xs, ys, ar))
        }
        (StatWmean | StatWvar, [weights, xs]) => {
            let (weights, xs) = call.paired(weights, xs)?;
            call.work(xs.len(), if op == StatWmean { 2 } else { 4 })?;
            call.number(moments::weighted(op, weights, xs, ar))
        }
        (StatMedian | StatMad | StatIqr | StatRank, [xs]) => {
            let xs = call.series(xs)?;
            order::describe(op, xs, ar, &mut call)
        }
        (StatQuantile | StatPercentile, [p, xs]) => {
            let p = call.number(if op == StatQuantile {
                probability(ar, p)
            } else {
                percentile(ar, p)
            })?;
            let xs = call.series(xs)?;
            order::quantile(&p, xs, ar, &mut call)
        }
        (StatWquantile, [p, weights, xs]) => {
            let p = call.number(probability(ar, p))?;
            let (weights, xs) = call.paired(weights, xs)?;
            order::weighted_quantile(&p, weights, xs, ar, &mut call)
        }
        (StatSpearman, [xs, ys]) => {
            let (xs, ys) = call.paired(xs, ys)?;
            order::spearman(xs, ys, ar, &mut call)
        }
        (StatMode | StatFreq, [xs]) => {
            let xs = call.series(xs)?;
            order::frequency(op, xs, &mut call)
        }
        (StatHistogram, [bins, xs]) => {
            let bins = call.number(offset(bins))?;
            if bins == 0 {
                return Err(call.fail("statistical histogram bin count must be positive"));
            }
            let xs = call.series(xs)?;
            order::histogram(bins, xs, ar, &mut call)
        }
        (StatCumsum | StatCummean | StatCumvar | StatCummin | StatCummax, [xs]) => {
            let xs = call.series(xs)?;
            series::cumulative(op, xs, ar, &mut call)
        }
        (StatCenter | StatScale | StatStandardize | StatNormalize, [xs]) => {
            let xs = call.series(xs)?;
            series::transform(op, xs, ar, &mut call)
        }
        (StatRollsum | StatRollmean | StatRollvar | StatRollmin | StatRollmax, [n, xs]) => {
            let n = call.number(window(n))?;
            let xs = call.series(xs)?;
            series::rolling(op, n, xs, ar, &mut call)
        }
        (StatRollcor, [n, xs, ys]) => {
            let n = call.number(window(n))?;
            let (xs, ys) = call.paired(xs, ys)?;
            series::rolling_correlation(n, xs, ys, ar, &mut call)
        }
        (StatLag | StatLead | StatDiff, [n, xs]) => {
            let n = call.number(offset(n))?;
            let xs = call.series(xs)?;
            series::lagged(op, n, xs, ar, &mut call)
        }
        (StatAutocov | StatAutocor, [n, xs]) => {
            let n = call.number(offset(n))?;
            let xs = call.series(xs)?;
            call.work(xs.len(), 3)?;
            call.number(series::autocorrelation(op, n, xs, ar))
        }
        (StatEwma, [alpha, xs]) => {
            let alpha = call.number(probability(ar, alpha))?;
            let xs = call.series(xs)?;
            series::ewma(&alpha, xs, ar, &mut call)
        }
        _ => Err(crate::hir_eval::invariant(
            span,
            "invalid checked statistical operands",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::{exact_i128, repr};

    fn numbers(values: &[i128]) -> Vec<V> {
        values
            .iter()
            .map(|&n| exact_i128(n, Domain::Rational))
            .collect()
    }

    fn real_optional(value: V) -> Option<f64> {
        match value {
            V::Optional(None) => None,
            V::Optional(Some(x)) => match x.as_ref() {
                V::Real(x) => Some(*x),
                _ => panic!("expected optional real"),
            },
            _ => panic!("expected optional value"),
        }
    }

    #[test]
    fn exact_moments_preserve_wide_offsets_and_sample_definitions() {
        use CoreOp::*;
        let ar = Arithmetic::Exact;
        let wide = ar.check(Q::from_integer(BigInt::from(1u8) << 200)).unwrap();
        let xs = [-1isize, 0, 1].map(|n| ar.value(&wide + Q::from_integer(n.into())).unwrap());
        let ys = numbers(&[3, 1, -1]);
        let singleton = Series::Sequence(&xs[..1]);
        let (xs, ys) = (Series::Sequence(&xs), Series::Sequence(&ys));
        assert_eq!(
            repr(&moments::describe(StatMean, xs, ar).unwrap()),
            format!("?1 {wide}")
        );
        assert_eq!(repr(&moments::describe(StatVar, xs, ar).unwrap()), "?1 2/3");
        assert_eq!(repr(&moments::describe(StatVars, xs, ar).unwrap()), "?1 1");
        assert_eq!(
            repr(&moments::bivariate(StatCov, xs, ys, ar).unwrap()),
            "?1 -4/3"
        );
        assert_eq!(
            repr(&moments::bivariate(StatCovs, xs, ys, ar).unwrap()),
            "?1 -2"
        );
        assert_eq!(
            real_optional(moments::bivariate(StatCor, xs, ys, ar).unwrap()),
            Some(-1.0)
        );
        assert_eq!(
            repr(&moments::describe(StatVars, singleton, ar).unwrap()),
            "?0"
        );
    }

    #[test]
    fn real_moments_avoid_cancellation_and_intermediate_overflow_or_underflow() {
        use CoreOp::*;
        let ar = Arithmetic::Real;
        let alternating = [f64::MAX, -f64::MAX, 1e-300].map(V::Real);
        let got =
            real_optional(moments::describe(StatMean, Series::Sequence(&alternating), ar).unwrap());
        assert_eq!(got, Some(1e-300 / 3.0));
        let huge = [f64::MAX, -f64::MAX].map(V::Real);
        let tiny = [-1e-300, 1e-300].map(V::Real);
        let (huge, tiny) = (Series::Sequence(&huge), Series::Sequence(&tiny));
        assert_eq!(
            real_optional(moments::describe(StatSd, huge, ar).unwrap()),
            Some(f64::MAX)
        );
        assert_eq!(
            real_optional(moments::describe(StatSd, tiny, ar).unwrap()),
            Some(1e-300)
        );
        assert_eq!(
            real_optional(moments::bivariate(StatCor, huge, tiny, ar).unwrap()),
            Some(-1.0)
        );
        assert!(moments::describe(StatVar, huge, ar).is_err());
    }

    #[test]
    fn weighted_and_time_series_undefined_cases_are_distinct_from_bad_input() {
        use CoreOp::*;
        let ar = Arithmetic::Exact;
        let xs = numbers(&[1, 2, 5, 8]);
        let zero = numbers(&[0, 0, 0, 0]);
        let negative = numbers(&[0, 0, 1, -1]);
        let weights = numbers(&[0, 0, 1, 3]);
        let xs = Series::Sequence(&xs);
        let zero = Series::Sequence(&zero);
        let negative = Series::Sequence(&negative);
        let weights = Series::Sequence(&weights);
        assert_eq!(
            repr(&moments::weighted(StatWmean, zero, xs, ar).unwrap()),
            "?0"
        );
        assert!(moments::weighted(StatWmean, negative, xs, ar).is_err());
        assert_eq!(
            repr(&moments::weighted(StatWmean, weights, xs, ar).unwrap()),
            "?1 29/4"
        );
        assert_eq!(
            repr(&moments::weighted(StatWvar, weights, xs, ar).unwrap()),
            "?1 27/16"
        );
        assert_eq!(
            repr(&series::autocorrelation(StatAutocov, 1, xs, ar).unwrap()),
            "?1 2"
        );
        assert_eq!(
            repr(&series::autocorrelation(StatAutocor, 1, xs, ar).unwrap()),
            "?1 0.26666666666666666"
        );
        assert_eq!(
            repr(&series::autocorrelation(StatAutocor, 0, zero, ar).unwrap()),
            "?0"
        );
    }
}
