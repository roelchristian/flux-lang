//! Stable binary64 evaluation of paired regularized beta and gamma tails.
//!
//! The power series and continued fractions follow NIST DLMF §§8.7, 8.9, 8.17;
//! Stirling corrections follow §5.11. Iterations have an explicit ceiling.
use super::{ProbabilityError, Work};

const TOL: f64 = 4.0 * f64::EPSILON;
const TINY: f64 = 1e-300;
const MAX_ITERATIONS: usize = 4096;
pub(super) const HALF_LOG_2PI: f64 = 0.918_938_533_204_672_8;

#[derive(Clone, Copy)]
pub(super) struct Tails {
    pub(super) lower: f64,
    pub(super) upper: f64,
}

impl Tails {
    pub(super) const BELOW: Self = Self {
        lower: 0.0,
        upper: 1.0,
    };
    pub(super) const ABOVE: Self = Self {
        lower: 1.0,
        upper: 0.0,
    };

    pub(super) fn reflected(self) -> Self {
        Self {
            lower: self.upper,
            upper: self.lower,
        }
    }

    fn from_log_lower(log_lower: f64) -> Result<Self, ProbabilityError> {
        if log_lower.is_nan() || log_lower > 1e-12 {
            return Err(ProbabilityError::NoConvergence);
        }
        if log_lower >= 0.0 {
            return Ok(Self::ABOVE);
        }
        Ok(Self {
            lower: libm::exp(log_lower),
            upper: -libm::expm1(log_lower),
        })
    }

    fn from_log_upper(log_upper: f64) -> Result<Self, ProbabilityError> {
        Ok(Self::from_log_lower(log_upper)?.reflected())
    }
}

/// A logistic pair represented in log space, so the smaller side remains
/// available even if the corresponding ordinary ratio underflows.
#[derive(Clone, Copy)]
pub(super) struct LogPair {
    a: f64,
    b: f64,
    unit: f64,
    complement: f64,
    // F uses its observation directly as the odds relative to the mode.
    mode_shift: Option<f64>,
}

impl LogPair {
    pub(super) fn from_odds(log_odds: f64) -> Self {
        if log_odds <= 0.0 {
            let d = libm::log1p(libm::exp(log_odds));
            Self {
                a: log_odds - d,
                b: -d,
                unit: libm::exp(log_odds - d),
                complement: libm::exp(-d),
                mode_shift: None,
            }
        } else {
            Self::from_odds(-log_odds).reflected()
        }
    }

    pub(super) fn from_unit(x: f64) -> Self {
        Self {
            a: libm::log(x),
            b: libm::log1p(-x),
            unit: x,
            complement: 1.0 - x,
            mode_shift: None,
        }
    }

    pub(super) fn with_mode_shift(mut self, delta: f64) -> Self {
        self.mode_shift = Some(delta);
        self
    }

    /// x and its independently computed complement. Prefer the small side
    /// when available (the rounded larger side can equal one).
    fn from_unit_pair(x: f64, y: f64) -> Self {
        if x <= y {
            Self::from_unit(x)
        } else {
            Self::from_unit(y).reflected()
        }
    }

    fn scaled(self, a: f64, b: f64) -> (f64, f64) {
        fn product(ln_side: f64, ln_other: f64, scale: f64) -> f64 {
            if ln_side == 0.0 && ln_other.is_finite() {
                -libm::exp(libm::log(scale) + ln_other)
            } else {
                scale * ln_side
            }
        }
        (product(self.a, self.b, a), product(self.b, self.a, b))
    }

    fn reflected(self) -> Self {
        Self {
            a: self.b,
            b: self.a,
            unit: self.complement,
            complement: self.unit,
            mode_shift: self.mode_shift.map(|shift| -shift),
        }
    }
}

pub(super) fn stirling_error(x: f64) -> f64 {
    if x < 8.0 {
        return libm::lgamma(x + 1.0) - (x + 0.5) * libm::log(x) + x - HALF_LOG_2PI;
    }
    let inv = x.recip();
    let z = inv * inv;
    inv * (1.0 / 12.0
        + z * (-1.0 / 360.0
            + z * (1.0 / 1260.0
                + z * (-1.0 / 1680.0 + z * (1.0 / 1188.0 + z * (-691.0 / 360360.0 + z / 156.0))))))
}

/// log(1+x)-x without cancellation at zero. For |x|<=1/8 the Taylor
/// series terms decrease rapidly and its fixed remainder is below 1 ulp.
pub(super) fn log1pmx(x: f64) -> f64 {
    if x.abs() > 0.125 {
        return libm::log1p(x) - x;
    }
    let mut acc = 0.0;
    for k in (2..=20).rev() {
        acc = 1.0 / f64::from(k) - x * acc;
    }
    -x * x * acc
}

/// x log(x/mean) + mean - x, accurate even when x is close to mean.
pub(super) fn deviance(x: f64, mean: f64) -> f64 {
    let delta = (mean - x) / x;
    if delta.abs() < 0.125 {
        -x * log1pmx(delta)
    } else {
        x * (libm::log(x) - libm::log(mean)) + (mean - x)
    }
}

pub(super) fn ln_beta(a: f64, b: f64) -> f64 {
    let (a, b) = (a.min(b), a.max(b));
    if a == 1.0 {
        return -libm::log(b);
    }
    if b == 1.0 {
        return -libm::log(a);
    }
    if b < 8.0 {
        return libm::lgamma(a) + libm::lgamma(b) - libm::lgamma(a + b);
    }
    let ratio = a / b;
    let shift = libm::log1p(ratio);
    let ln_sum = libm::log(b) + shift;
    let correction = stirling_error(b) - stirling_error(b + a);
    if a < 8.0 {
        // Gamma(a+b)/Gamma(b) without subtracting huge log-gammas.
        let loss = if ratio == 0.0 {
            0.0
        } else {
            a * (log1pmx(ratio) / ratio)
        };
        libm::lgamma(a) - a * ln_sum - loss + 0.5 * shift + correction
    } else {
        HALF_LOG_2PI + (a - 0.5) * (libm::log(ratio) - shift) - (b - 0.5) * shift - 0.5 * ln_sum
            + stirling_error(a)
            + correction
    }
}

/// log(x^a (1-x)^b / B(a,b)). For two large shapes compute the
/// entropy difference before scaling (two cancelling summands near the mode).
pub(super) fn beta_log_kernel(a: f64, b: f64, x: LogPair) -> f64 {
    if a < 8.0 || b < 8.0 {
        let (ax, bx) = x.scaled(a, b);
        return ax + bx - ln_beta(a, b);
    }
    let odds = a / b;
    let mean = if odds > 0.0 && odds.is_finite() {
        LogPair::from_odds(libm::log(odds))
    } else {
        LogPair::from_odds(libm::log(a) - libm::log(b))
    };
    let use_left = a <= b;
    let delta = if use_left {
        libm::exp(mean.a) * libm::expm1(x.a - mean.a)
    } else {
        -libm::exp(mean.b) * libm::expm1(x.b - mean.b)
    };
    let da = delta / libm::exp(mean.a);
    let db = -delta / libm::exp(mean.b);
    let deviation = if da.abs() <= 0.125 && db.abs() <= 0.125 {
        a * log1pmx(da) + b * log1pmx(db)
    } else {
        a * (x.a - mean.a) + b * (x.b - mean.b)
    };
    deviation + 0.5 * (libm::log(a.min(b)) + mean.a.max(mean.b))
        - HALF_LOG_2PI
        - stirling_error(a)
        - stirling_error(b)
        + stirling_error(a + b)
}

fn signed_floor(value: f64) -> f64 {
    if value.abs() < TINY {
        TINY.copysign(value)
    } else {
        value
    }
}

fn lentz_step(coefficient: f64, c: &mut f64, d: &mut f64) -> f64 {
    *d = signed_floor(1.0 + coefficient * *d).recip();
    *c = signed_floor(1.0 + coefficient / *c);
    *c * *d
}

pub(super) fn beta_tails(
    a: f64,
    b: f64,
    x: f64,
    complement: f64,
    work: &mut Work<'_>,
) -> Result<Tails, ProbabilityError> {
    beta_log_tails(a, b, LogPair::from_unit_pair(x, complement), work)
}

pub(super) fn beta_log_tails(
    a: f64,
    b: f64,
    x: LogPair,
    work: &mut Work<'_>,
) -> Result<Tails, ProbabilityError> {
    if x.a == f64::NEG_INFINITY {
        return Ok(Tails::BELOW);
    }
    if x.b == f64::NEG_INFINITY {
        return Ok(Tails::ABOVE);
    }
    if a == b && x.a == x.b {
        return Ok(Tails {
            lower: 0.5,
            upper: 0.5,
        });
    }
    if a == 1.0 {
        return Tails::from_log_upper(x.scaled(a, b).1);
    }
    if b == 1.0 {
        return Tails::from_log_lower(x.scaled(a, b).0);
    }
    if a.min(b) >= 1e6 && a.max(b) <= 1e18 {
        if let Some(tails) = concentrated_beta(a, b, x, work)? {
            return Ok(tails);
        }
    }
    let lower = x.a - x.b <= libm::log(a + 1.0) - libm::log(b + 1.0);
    let (a, b, x) = if lower {
        (a, b, x)
    } else {
        (b, a, x.reflected())
    };
    if a < 1e-4 {
        let result = small_beta_shape(a, b, x, work)?;
        return Ok(if lower { result } else { result.reflected() });
    }
    let log_kernel = beta_log_kernel(a, b, x);
    if log_kernel == f64::NEG_INFINITY {
        return Ok(if lower { Tails::BELOW } else { Tails::ABOVE });
    }
    let z = libm::exp(x.a);
    // 8.17.22. Factor products/divisions to avoid intermediate overflow.
    // Use exp(b*log(z)) alternatives nowhere: the fraction is bounded by
    // the requested convergence criterion, not by falling back to subtraction.
    let mut c = 1.0;
    let initial = libm::exp((x.a + libm::log(b)) - libm::log(a + 1.0)) + z * (a / (a + 1.0));
    let mut d = signed_floor(1.0 - initial).recip();
    let mut fraction = d;
    for m in 1..=MAX_ITERATIONS {
        work.steps(1)?;
        let m = m as f64;
        let a2m = a + 2.0 * m;
        let scaled_b = if z == 0.0 {
            libm::exp((x.a + libm::log(b)) - libm::log(a2m)) - z * (m / a2m)
        } else {
            (b - m) * z / a2m
        };
        fraction *= lentz_step((m / (a2m - 1.0)) * scaled_b, &mut c, &mut d);
        let scaled_abm = z * ((a + m) / (a2m + 1.0))
            + if z == 0.0 {
                libm::exp((x.a + libm::log(b)) - libm::log(a2m + 1.0))
            } else {
                b * z / (a2m + 1.0)
            };
        let step = lentz_step(-((a + m) / a2m) * scaled_abm, &mut c, &mut d);
        fraction *= step;
        if (step - 1.0).abs() <= TOL {
            let result = Tails::from_log_lower(log_kernel + libm::log(fraction) - libm::log(a))?;
            return Ok(if lower { result } else { result.reflected() });
        }
    }
    Err(ProbabilityError::NoConvergence)
}

// ln(Gamma(b+a)/Gamma(b)), without subtracting almost equal log-gammas.
fn ln_gamma_offset(a: f64, mut b: f64) -> f64 {
    let mut recurrence = 0.0;
    while b < 8.0 {
        let ratio = a / b;
        recurrence -= if ratio.is_finite() {
            libm::log1p(ratio)
        } else {
            libm::log(a) - libm::log(b)
        };
        b += 1.0;
    }
    let ratio = a / b;
    let shift = libm::log1p(ratio);
    let small = if ratio == 0.0 {
        0.0
    } else {
        a * (log1pmx(ratio) / ratio)
    };
    let mut corrections = 0.0;
    let inv = b.recip();
    let mut power = inv;
    for (k, coefficient) in [
        (1, 1.0 / 12.0),
        (3, -1.0 / 360.0),
        (5, 1.0 / 1260.0),
        (7, -1.0 / 1680.0),
        (9, 1.0 / 1188.0),
        (11, -691.0 / 360_360.0),
        (13, 1.0 / 156.0),
    ] {
        corrections += coefficient * power * libm::expm1(-f64::from(k) * shift);
        power *= inv * inv;
    }
    recurrence + a * (libm::log(b) + shift) + small - 0.5 * shift + corrections
}

/// The fraction's ordinary log normalizer would erase a tiny complementary
/// tail when a approaches zero. Factor out a and use the lower hypergeometric
/// series (DLMF 8.17.7). Reflection chooses a well-conditioned early interval.
fn small_beta_shape(
    a: f64,
    b: f64,
    x: LogPair,
    work: &mut Work<'_>,
) -> Result<Tails, ProbabilityError> {
    let (mut sum, mut term) = (0.0, 1.0);
    let z = libm::exp(x.a);
    for k in 1..=MAX_ITERATIONS {
        work.steps(1)?;
        let k = k as f64;
        let product = if z == 0.0 {
            -libm::exp(x.a + libm::log(b))
        } else {
            (k - b) * z
        };
        term *= product / k;
        let add = term / (a + k);
        sum += add;
        if add.abs() <= TOL * sum.abs() {
            return Tails::from_log_lower(
                a * x.a + libm::log1p(a * sum) - ln_gamma_1p(a) + ln_gamma_offset(a, b),
            );
        }
    }
    Err(ProbabilityError::NoConvergence)
}

// Exponential remainder, evaluated without subtracting the linear term.
fn expm1mx(x: f64) -> f64 {
    if x.abs() > 0.125 {
        return libm::expm1(x) - x;
    }
    x * x
        * (3..=12)
            .rev()
            .fold(1.0, |sum, n| 1.0 + sum * x / f64::from(n))
        * 0.5
}

/// Near the center of two large shapes, integrate the exact logit density
/// in standardized coordinates; the ordinary fraction may be ill-conditioned
/// or require thousands of unnecessary iterations. Concentration makes the
/// quadrature domain finite to binary64 precision (Chernoff tilt bound).
fn concentrated_beta(
    a: f64,
    b: f64,
    x: LogPair,
    work: &mut Work<'_>,
) -> Result<Option<Tails>, ProbabilityError> {
    if a > b {
        return Ok(concentrated_beta(b, a, x.reflected(), work)?.map(Tails::reflected));
    }
    let total = a + b;
    let p = a / total;
    let sigma = libm::sqrt(a.recip() + b.recip());
    let shift = x.mode_shift.unwrap_or_else(|| {
        // Compensation preserves x(a+b)-a even across the sharply peaked
        // center. Derive both logit parts from the same signed correction.
        let sum_part = total - b;
        let residual = (b - (total - sum_part)) + (a - sum_part);
        let offset = (libm::fma(x.unit, total, -a) + x.unit * residual) / total;
        if offset.abs() < 0.25 * p {
            libm::log1p(offset / p) - libm::log1p(-offset / (b / total))
        } else {
            x.a - x.b - libm::log(a / b)
        }
    });
    let z = shift / sigma;
    let kernel = |eta: f64| -a * expm1mx(eta) - total * log1pmx(p * libm::expm1(eta));
    if z.abs() > 40.0 {
        // Well outside the useful range, let the bounded continued fraction
        // handle the tail unless the Chernoff bound proves it rounds to zero.
        if shift.abs() <= 1.0 && kernel(shift) < -746.0 {
            return Ok(Some(if z < 0.0 { Tails::BELOW } else { Tails::ABOVE }));
        }
        return Ok(None);
    }
    // Integrate outwards from z. Tilt steepness scales like 1+|z|; extend
    // until the log density is at least 48 below its value at the endpoint.
    let direction = if z <= 0.0 { -1.0 } else { 1.0 };
    let height = kernel(shift);
    let mut width = 8.0 / (1.0 + z.abs());
    for _ in 0..8 {
        work.steps(1)?;
        if kernel(shift + direction * width * sigma) < height - 48.0 {
            break;
        }
        width *= 2.0;
    }
    let integrate = |panels: usize, work: &mut Work<'_>| -> Result<f64, ProbabilityError> {
        // Standard eight-point Gauss-Legendre nodes and weights on [-1,1].
        const NODES: [(f64, f64); 4] = [
            (0.183_434_642_495_649_8, 0.362_683_783_378_362),
            (0.525_532_409_916_329, 0.313_706_645_877_887_3),
            (0.796_666_477_413_626_7, 0.222_381_034_453_374_5),
            (0.960_289_856_497_536_3, 0.101_228_536_290_376_3),
        ];
        work.steps(8 * panels)?;
        let half = width / (2 * panels) as f64;
        let mut integral = 0.0;
        for panel in 0..panels {
            for (node, weight) in NODES {
                let at = |offset| {
                    libm::exp(
                        kernel(
                            shift + direction * ((2 * panel + 1) as f64 + offset) * half * sigma,
                        ) - height,
                    )
                };
                integral += weight * (at(-node) + at(node));
            }
        }
        Ok(integral * half)
    };
    let mut previous = integrate(4, work)?;
    for panels in [8, 16, 32] {
        let value = integrate(panels, work)?;
        if (value - previous).abs() <= 2e-12 * value {
            let log_tail =
                libm::log(value) + height - HALF_LOG_2PI - stirling_error(a) - stirling_error(b)
                    + stirling_error(total);
            let tails = Tails::from_log_lower(log_tail)?;
            return Ok(Some(if direction < 0.0 {
                tails
            } else {
                tails.reflected()
            }));
        }
        previous = value;
    }
    // Never publish an extrapolated/unchecked probability.
    Ok(None)
}

/// log Γ(1+x) near one; using lgamma(1+x) would round the input
/// to one long before x ceases to matter to a tiny gamma upper tail.
fn ln_gamma_1p(x: f64) -> f64 {
    if x > 0.03125 {
        return libm::lgamma(1.0 + x);
    }
    const COEFFICIENTS: [f64; 10] = [
        -0.577_215_664_901_532_9,
        0.822_467_033_424_113_2,
        -0.400_685_634_386_531_43,
        0.270_580_808_427_784_54,
        -0.207_385_551_028_673_98,
        0.169_557_176_997_408_2,
        -0.144_049_896_768_846_1,
        0.125_509_669_524_743_04,
        -0.111_334_265_869_564_69,
        0.100_099_457_512_781_8,
    ];
    x * COEFFICIENTS.iter().rev().fold(0.0, |acc, c| c + x * acc)
}

pub(super) fn gamma_log_kernel(a: f64, x: f64, ln_x: f64) -> f64 {
    if a < 8.0 {
        return a * ln_x - x - libm::lgamma(a);
    }
    let r = (x - a) / a;
    let deviation = if r.abs() < 0.125 {
        a * log1pmx(r)
    } else {
        a * (ln_x - libm::log(a)) - (x - a)
    };
    deviation + 0.5 * libm::log(a) - HALF_LOG_2PI - stirling_error(a)
}

// Large shape removes the slow transition region of both the power series
// and the fraction. Temme's paired approximation: DLMF 8.12.1–4 and 8.12.7,
// coefficients 8.12.12–14. In this branch nonzero tails require |eta|<0.123.
fn large_gamma_tails(a: f64, x: f64) -> Tails {
    let delta = (x - a) / a;
    if !delta.is_finite() {
        return Tails::ABOVE;
    }
    let half_eta_square = -log1pmx(delta);
    let exponent = a * half_eta_square;
    // The corresponding Chernoff bound is below half the least subnormal.
    if exponent > 746.0 {
        return if x < a { Tails::BELOW } else { Tails::ABOVE };
    }
    let eta = libm::sqrt(2.0 * half_eta_square).copysign(delta);
    const C0: [f64; 7] = [
        -1.0 / 3.0,
        1.0 / 12.0,
        -4.0 / 270.0,
        5.0 / 4320.0,
        6.0 / 17010.0,
        -7.0 * 139.0 / 5_443_200.0,
        8.0 / 204_120.0,
    ];
    let (c0, c1) = (
        C0.iter().rev().fold(0.0, |acc, c| c + eta * acc),
        (0..5).rev().fold(0.0, |acc, n| {
            -C0[n] / 12.0 + (n + 2) as f64 * C0[n + 2] + eta * acc
        }),
    );
    let correction = (c0 + c1 / a) * libm::exp(-exponent - HALF_LOG_2PI - 0.5 * libm::log(a));
    let z = libm::sqrt(exponent).copysign(delta);
    Tails {
        lower: (0.5 * libm::erfc(-z) - correction).clamp(0.0, 1.0),
        upper: (0.5 * libm::erfc(z) + correction).clamp(0.0, 1.0),
    }
}

pub(super) fn gamma_tails(a: f64, x: f64, work: &mut Work<'_>) -> Result<Tails, ProbabilityError> {
    gamma_log_tails(a, x, libm::log(x), work)
}

pub(super) fn gamma_log_tails(
    a: f64,
    x: f64,
    ln_x: f64,
    work: &mut Work<'_>,
) -> Result<Tails, ProbabilityError> {
    if ln_x == f64::NEG_INFINITY {
        return Ok(Tails::BELOW);
    }
    if x == f64::INFINITY {
        return Ok(Tails::ABOVE);
    }
    if a >= 100_000.0 {
        return Ok(large_gamma_tails(a, x));
    }
    if a == 0.5 && x > 0.0 {
        let z = libm::sqrt(x);
        return Ok(Tails {
            lower: libm::erf(z),
            upper: libm::erfc(z),
        });
    }
    if a == 1.0 {
        return Tails::from_log_upper(-x);
    }
    if a < 0.125 && x < 1.0 {
        // 8.7.3 expanded around x=0; factor out a before summation so
        // cases where a<<epsilon still retain the upper tail.
        let log_left_factor = a * ln_x - ln_gamma_1p(a);
        let mut sum = 0.0;
        let mut term = -x;
        for k in 1..=64 {
            work.steps(1)?;
            sum += term / (a + f64::from(k));
            term *= -x / f64::from(k + 1);
            if term.abs() <= TOL * sum.abs() {
                break;
            }
        }
        let log_lower = log_left_factor + libm::log1p(a * sum);
        if log_lower < -std::f64::consts::LN_2 {
            return Tails::from_log_lower(log_lower);
        }
        let upper = -libm::expm1(log_left_factor) - a * (libm::exp(log_left_factor) * sum);
        return Tails::from_log_upper(libm::log(upper));
    }
    let log_scale = gamma_log_kernel(a, x, ln_x);
    if log_scale == f64::NEG_INFINITY {
        return Ok(if x < a { Tails::BELOW } else { Tails::ABOVE });
    }
    if x < a + 1.0 {
        // γ(a,x) through its positive lower-tail series.
        let mut term = 1.0;
        let mut sum = 1.0;
        for i in 1..=MAX_ITERATIONS {
            work.steps(1)?;
            term *= x / (a + i as f64);
            sum += term;
            if term <= TOL * sum {
                return Tails::from_log_lower(log_scale + libm::log(sum) - libm::log(a));
            }
        }
    } else {
        // 8.9.2, modified Lentz evaluation of upper-tail fraction.
        let mut b = x - a + 1.0;
        let mut c = TINY.recip();
        let mut d = b.recip();
        let mut fraction = d;
        for i in 1..=MAX_ITERATIONS {
            work.steps(1)?;
            let i = i as f64;
            b += 2.0;
            // Multiply by i after division, avoiding overflow when a is large.
            d = signed_floor(b + i * ((a - i) * d)).recip();
            c = signed_floor(b + i * ((a - i) / c));
            let step = c * d;
            fraction *= step;
            if (step - 1.0).abs() <= TOL {
                // Work from log scale/ratio; if the fraction itself is
                // subnormal, its small relative error is immaterial here.
                return Tails::from_log_upper(log_scale + libm::log(fraction));
            }
        }
    }
    Err(ProbabilityError::NoConvergence)
}
