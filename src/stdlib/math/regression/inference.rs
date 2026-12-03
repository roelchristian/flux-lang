//! Classical inferential methods. Inputs are explicit reals; no exact quantity
//! is silently widened. Every test delegates its tails to the probability API.
use super::{
    bounded, error, fail, invalid, real, record, resources, scaled, Eval, Result, Span, Sum, V,
};
use crate::hir_eval::{
    as_seq, invariant,
    math::probability::{Distribution, ProbabilityError, Work},
};

#[derive(Clone, Copy)]
enum Alternative {
    Lower,
    TwoSided,
    Upper,
}

fn alternative(value: &V, span: Span) -> Result<Alternative> {
    match value {
        V::Exact(x) if x.denominator() == 1 => match x.numerator() {
            -1 => Ok(Alternative::Lower),
            0 => Ok(Alternative::TwoSided),
            1 => Ok(Alternative::Upper),
            _ => Err(invalid(
                "test alternative must be -1 (lower), 0 (two-sided), or 1 (upper)",
            )),
        },
        V::Wide(_) => Err(invalid(
            "test alternative must be -1 (lower), 0 (two-sided), or 1 (upper)",
        )),
        _ => Err(invariant(span, "checked alternative must be an integer").into()),
    }
}

pub(super) fn sample(value: &V, span: Span) -> Result<&[V]> {
    as_seq(value).map_err(|why| invariant(span, why).into())
}

fn enough(n: usize, minimum: usize) -> Result<()> {
    if n < minimum {
        Err(fail(
            "undefined",
            "sample is too short for this inference method",
        ))
    } else {
        Ok(())
    }
}

fn equal_len(a: &[V], b: &[V]) -> Result<()> {
    if a.len() != b.len() {
        Err(fail("badshape", "paired inputs must have equal lengths"))
    } else {
        Ok(())
    }
}

fn work(eval: &mut Eval<'_>, len: usize, factor: usize, span: Span) -> Result<()> {
    let cost = len
        .checked_mul(factor)
        .ok_or_else(|| error(span, "statistical work count exceeds host limits"))?;
    Ok(eval.charge_work(cost, span)?)
}

fn probability(result: std::result::Result<f64, ProbabilityError>, span: Span) -> Result<f64> {
    result.map_err(|err| match err {
        ProbabilityError::WorkLimit => error(span, "prototype execution limit exhausted").into(),
        ProbabilityError::Cancelled => error(span, "execution cancelled").into(),
        ProbabilityError::IterationLimit => {
            error(span, "runtime numeric iteration limit exceeded").into()
        }
        ProbabilityError::BadParams | ProbabilityError::BadProbability => {
            invalid("invalid parameters for a statistical probability calculation")
        }
        ProbabilityError::OutOfRange => fail(
            "range",
            "statistical probability is outside the finite domain",
        ),
        ProbabilityError::NonFinite => {
            fail("nonfinite", "nonfinite operand in statistical probability")
        }
        ProbabilityError::NoConvergence => fail(
            "noconverge",
            "statistical probability calculation did not converge",
        ),
        ProbabilityError::Undefined => fail("undefined", "statistical probability is undefined"),
    })
}

/// Normalize differences around the first observation to preserve small
/// deviations around a large common offset. Fall back to absolute scaling
/// only if the spread itself would overflow binary64.
struct Moments {
    origin: f64,
    scale: f64,
    mean: f64,
    /// Sum of squared deviations in normalized units.
    squares: f64,
    n: usize,
}

impl Moments {
    fn read(n: usize, at: impl Fn(usize) -> Result<f64>) -> Result<Self> {
        let first = at(0)?;
        let mut origin = first;
        let mut scale = 0.0_f64;
        let mut max_abs = 0.0_f64;
        for i in 0..n {
            let x = at(i)?;
            scale = scale.max((x - first).abs());
            max_abs = max_abs.max(x.abs());
        }
        if !scale.is_finite() {
            origin = 0.0;
            scale = max_abs;
        }
        if scale == 0.0 {
            return Ok(Self {
                origin,
                scale: 1.0,
                mean: 0.0,
                squares: 0.0,
                n,
            });
        }
        let mut sum = Sum::default();
        for i in 0..n {
            sum.push((at(i)? - origin) / scale);
        }
        let mean = sum.total() / n as f64;
        let mut squared = Sum::default();
        for i in 0..n {
            let delta = (at(i)? - origin) / scale - mean;
            squared.push(delta * delta);
        }
        Ok(Self {
            origin,
            scale,
            mean,
            squares: squared.total(),
            n,
        })
    }

    fn from_sample(values: &[V], span: Span) -> Result<Self> {
        Self::read(values.len(), |i| real(&values[i], span))
    }

    fn centered(&self, x: f64) -> f64 {
        (x - self.origin) / self.scale - self.mean
    }

    fn se(&self) -> f64 {
        (self.squares / (self.n - 1) as f64 / self.n as f64).sqrt()
    }

    fn point(&self, delta: f64) -> Result<f64> {
        bounded(
            self.scale.mul_add(self.mean + delta, self.origin),
            "confidence interval endpoint is not representable as a finite real",
        )
    }
}

/// Deliver the difference of two means as (dimensionless difference,
/// physical scale), incorporating origins before subtraction can overflow.
fn mean_difference(a: &Moments, b: &Moments) -> (f64, f64) {
    let offset = a.origin - b.origin;
    let scale = if offset.is_finite() {
        offset.abs().max(a.scale).max(b.scale)
    } else {
        a.origin.abs().max(b.origin.abs()).max(a.scale).max(b.scale)
    };
    let origin = if offset.is_finite() {
        offset / scale
    } else {
        a.origin / scale - b.origin / scale
    };
    let mut delta = Sum::default();
    delta.push(origin);
    delta.push(a.mean * (a.scale / scale));
    delta.push(-b.mean * (b.scale / scale));
    (delta.total(), scale)
}

fn defined(se: f64) -> Result<f64> {
    if se > 0.0 {
        Ok(se)
    } else {
        Err(fail("undefined", "test statistic has zero standard error"))
    }
}

fn test_result(stat: f64, p: f64, df: f64, span: Span) -> Result<V> {
    record(
        [
            ("stat", V::Real(stat)),
            ("p", V::Real(p)),
            ("df", V::Real(df)),
        ],
        span,
    )
    .map_err(Into::into)
}

fn t_result(t: f64, df: f64, alt: Alternative, eval: &mut Eval<'_>, span: Span) -> Result<V> {
    let t = bounded(t, "test statistic is not representable as a finite real")?;
    let want = Distribution::StudentT { df };
    let dist = want
        .validate()
        .map_err(|_| invalid("invalid test degrees of freedom"))?;
    // Evaluate the smaller tail directly, never as a difference near 1.
    let small = probability(
        dist.survival(
            t.abs(),
            &mut Work::new(&eval.fuel, resources::limits().max_numeric_iterations),
        ),
        span,
    )?;
    let p = match alt {
        Alternative::TwoSided => 2.0 * small,
        Alternative::Lower if t <= 0.0 => small,
        Alternative::Upper if t >= 0.0 => small,
        _ => 1.0 - small,
    };
    test_result(t, p.clamp(0.0, 1.0), df, span)
}

pub(super) fn level(value: &V, span: Span) -> Result<f64> {
    let level = real(value, span)?;
    if (0.0 < level) && (level < 1.0) {
        Ok(level)
    } else {
        Err(invalid(
            "confidence level must be strictly between zero and one",
        ))
    }
}

pub(super) fn mean_ci(data: &V, confidence: &V, eval: &mut Eval<'_>, span: Span) -> Result<V> {
    let level = level(confidence, span)?;
    let data = sample(data, span)?;
    enough(data.len(), 2)?;
    work(eval, data.len(), 4, span)?;
    let m = Moments::from_sample(data, span)?;
    if m.squares == 0.0 {
        let point = V::Real(m.point(0.0)?);
        return Ok(V::Tuple(resources::SharedValues::try_collect(
            2,
            span,
            [Ok(point.clone()), Ok(point)],
        )?));
    }
    let tail = (1.0 - level) * 0.5;
    let dist = Distribution::StudentT {
        df: (m.n - 1) as f64,
    };
    let critical = -probability(
        dist.quantile(
            tail,
            &mut Work::new(&eval.fuel, resources::limits().max_numeric_iterations),
        ),
        span,
    )?;
    let margin = m.se() * critical;
    Ok(V::Tuple(resources::SharedValues::try_collect(
        2,
        span,
        [
            Ok(V::Real(m.point(-margin)?)),
            Ok(V::Real(m.point(margin)?)),
        ],
    )?))
}

fn one_sample_stat(m: &Moments, null: f64) -> Result<f64> {
    let null = Moments {
        origin: null,
        scale: m.scale,
        mean: 0.0,
        squares: 0.0,
        n: m.n,
    };
    let (difference, scale) = mean_difference(m, &null);
    Ok(scaled(&[difference, scale], &[defined(m.se())?, m.scale]))
}

pub(super) fn ttest(data: &V, null: &V, alt: &V, eval: &mut Eval<'_>, span: Span) -> Result<V> {
    let mu = real(null, span)?;
    let alt = alternative(alt, span)?;
    let data = sample(data, span)?;
    enough(data.len(), 2)?;
    work(eval, data.len(), 4, span)?;
    let m = Moments::from_sample(data, span)?;
    t_result(one_sample_stat(&m, mu)?, (m.n - 1) as f64, alt, eval, span)
}

pub(super) fn welch(a: &V, b: &V, alt: &V, eval: &mut Eval<'_>, span: Span) -> Result<V> {
    let alt = alternative(alt, span)?;
    let a = sample(a, span)?;
    let b = sample(b, span)?;
    enough(a.len(), 2)?;
    enough(b.len(), 2)?;
    work(eval, a.len(), 4, span)?;
    work(eval, b.len(), 4, span)?;
    let a = Moments::from_sample(a, span)?;
    let b = Moments::from_sample(b, span)?;
    let (ea, eb) = (a.se(), b.se());
    let variance_scale = match (ea > 0.0, eb > 0.0) {
        (true, true) => a.scale.max(b.scale),
        (true, false) => a.scale,
        (false, true) => b.scale,
        (false, false) => return Err(fail("undefined", "both samples have zero variance")),
    };
    let sa = if ea == 0.0 {
        0.0
    } else {
        ea * (a.scale / variance_scale)
    };
    let sb = if eb == 0.0 {
        0.0
    } else {
        eb * (b.scale / variance_scale)
    };
    let se = defined(sa.hypot(sb))?;
    let weight_a = (sa / se).powi(2);
    let weight_b = (sb / se).powi(2);
    let df = (weight_a.powi(2) / (a.n - 1) as f64 + weight_b.powi(2) / (b.n - 1) as f64).recip();
    let (difference, mean_scale) = mean_difference(&a, &b);
    let t = scaled(&[difference, mean_scale], &[se, variance_scale]);
    t_result(t, df, alt, eval, span)
}

pub(super) fn paired(a: &V, b: &V, alt: &V, eval: &mut Eval<'_>, span: Span) -> Result<V> {
    let alt = alternative(alt, span)?;
    let a = sample(a, span)?;
    let b = sample(b, span)?;
    equal_len(a, b)?;
    enough(a.len(), 2)?;
    work(eval, a.len(), 10, span)?;
    let mut overflow = false;
    let mut scale = 0.0_f64;
    for (x, y) in a.iter().zip(b) {
        let x = real(x, span)?;
        let y = real(y, span)?;
        overflow |= !(x - y).is_finite();
        scale = scale.max(x.abs()).max(y.abs());
    }
    let differences = Moments::read(a.len(), |i| {
        let x = real(&a[i], span)?;
        let y = real(&b[i], span)?;
        Ok(if overflow {
            x / scale - y / scale
        } else {
            x - y
        })
    })?;
    t_result(
        one_sample_stat(&differences, 0.0)?,
        (a.len() - 1) as f64,
        alt,
        eval,
        span,
    )
}

pub(super) fn correlation(a: &V, b: &V, alt: &V, eval: &mut Eval<'_>, span: Span) -> Result<V> {
    let alt = alternative(alt, span)?;
    let a = sample(a, span)?;
    let b = sample(b, span)?;
    equal_len(a, b)?;
    enough(a.len(), 3)?;
    work(eval, a.len(), 10, span)?;
    let x = Moments::from_sample(a, span)?;
    let y = Moments::from_sample(b, span)?;
    if x.squares == 0.0 || y.squares == 0.0 {
        return Err(fail(
            "undefined",
            "correlation requires variation in both inputs",
        ));
    }
    let mut products = Sum::default();
    for (a, b) in a.iter().zip(b) {
        products.push(x.centered(real(a, span)?) * y.centered(real(b, span)?));
    }
    // The normalized sums are bounded by the sample size. Keeping the
    // squared form avoids two square-root roundings close to |r| = 1.
    let covariance = products.total();
    let r_squared = (covariance * covariance / (x.squares * y.squares)).clamp(0.0, 1.0);
    if r_squared == 1.0 {
        return Err(fail(
            "undefined",
            "perfect correlation does not have a finite t statistic",
        ));
    }
    let df = (a.len() - 2) as f64;
    t_result(
        (r_squared * df / (1.0 - r_squared))
            .sqrt()
            .copysign(covariance),
        df,
        alt,
        eval,
        span,
    )
}

pub(super) fn chisq(observed: &V, expected: &V, eval: &mut Eval<'_>, span: Span) -> Result<V> {
    let observed = sample(observed, span)?;
    let expected = sample(expected, span)?;
    equal_len(observed, expected)?;
    enough(observed.len(), 2)?;
    work(eval, observed.len(), 5, span)?;
    let mut max = 0.0_f64;
    for (observed, expected) in observed.iter().zip(expected) {
        let observed = real(observed, span)?;
        let expected = real(expected, span)?;
        if observed < 0.0 || expected <= 0.0 {
            return Err(invalid(
                "chi-square requires nonnegative observations and positive expected counts",
            ));
        }
        max = max.max(observed).max(expected);
    }
    let mut observed_total = Sum::default();
    let mut expected_total = Sum::default();
    for (observed, expected) in observed.iter().zip(expected) {
        let observed = real(observed, span)?;
        let expected = real(expected, span)?;
        observed_total.push(observed / max);
        expected_total.push(expected / max);
    }
    let actual = observed_total.total();
    let target = expected_total.total();
    if ((actual - target) / target).abs() > 1e-12 {
        return Err(invalid(
            "chi-square observed and expected totals must agree within 1e-12 relative",
        ));
    }
    let mut squares = Sum::default();
    for (observed, expected) in observed.iter().zip(expected) {
        let expected = real(expected, span)?;
        let delta = real(observed, span)? - expected;
        squares.push(bounded(
            scaled(&[delta, delta], &[expected]),
            "chi-square term is not representable as a finite real",
        )?);
    }
    let stat = bounded(squares.total(), "chi-square statistic is not a finite real")?;
    let df = (observed.len() - 1) as f64;
    let p = probability(
        Distribution::ChiSquare { df }.survival(
            stat,
            &mut Work::new(&eval.fuel, resources::limits().max_numeric_iterations),
        ),
        span,
    )?;
    test_result(stat, p, df, span)
}
