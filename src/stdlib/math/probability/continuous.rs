use super::special::{
    beta_log_kernel, beta_log_tails, gamma_log_kernel, gamma_log_tails, ln_beta, LogPair, Tails,
    HALF_LOG_2PI,
};
use super::{meets_probability, Distribution, ProbabilityError, Work};
use Distribution::*;
use ProbabilityError::{OutOfRange, Undefined};

const INV_SQRT_2: f64 = std::f64::consts::FRAC_1_SQRT_2;

fn standardize(x: f64, mean: f64, sd: f64) -> f64 {
    let difference = x - mean;
    if difference.is_finite() {
        difference / sd
    } else {
        x / sd - mean / sd
    }
}

/// Real log(x/scale) retaining relative precision when the direct ratio
/// exists, and preserving exponents when the ratio itself under/overflows.
fn ln_quotient(x: f64, scale: f64) -> f64 {
    let ratio = x / scale;
    if ratio.is_normal() {
        libm::log(ratio)
    } else {
        libm::log(x) - libm::log(scale)
    }
}

fn t_fraction(x: f64, df: f64) -> LogPair {
    let t = x.abs() / libm::sqrt(df);
    let ln_odds = if t.is_normal() {
        2.0 * libm::log(t)
    } else {
        2.0 * libm::log(x.abs()) - libm::log(df)
    };
    LogPair::from_odds(-ln_odds)
}

fn f_fraction(x: f64, df1: f64, df2: f64) -> LogPair {
    let ratio = (df1 / df2) * x;
    let ln_odds = if ratio.is_normal() && (df1 / df2).is_normal() {
        libm::log(ratio)
    } else {
        libm::log(x) + libm::log(df1) - libm::log(df2)
    };
    LogPair::from_odds(ln_odds).with_mode_shift(libm::log(x))
}

fn unit_width(lo: f64, hi: f64) -> (f64, f64) {
    let width = hi - lo;
    if width.is_finite() {
        (width, 1.0)
    } else {
        // An opposite-sign interval can be twice as wide as binary64.
        (hi * 0.5 - lo * 0.5, 0.5)
    }
}

pub(super) fn density(dist: Distribution, x: f64) -> Result<f64, ProbabilityError> {
    Ok(match dist {
        Normal { mean, sd } => {
            let z = standardize(x, mean, sd);
            libm::exp(-0.5 * z * z - HALF_LOG_2PI - libm::log(sd))
        }
        StudentT { df } => {
            // Integrate the stable beta kernel's smaller scale factors:
            // N(y) = y^{df/2}(1-y)^{1/2}/B, where 1-y=x²/(df+x²).
            if x == 0.0 {
                let a = df * 0.5;
                libm::exp(-ln_beta(a, 0.5) - 0.5 * libm::log(df))
            } else {
                let pair = t_fraction(x, df);
                libm::exp(beta_log_kernel(df * 0.5, 0.5, pair) - libm::log(x.abs()))
            }
        }
        ChiSquare { df } => gamma_density(df * 0.5, 2.0, x)?,
        F { df1, df2 } => {
            let (a, b) = (df1 * 0.5, df2 * 0.5);
            if x < 0.0 {
                0.0
            } else if x == 0.0 {
                boundary(a, 1.0)?
            } else {
                libm::exp(beta_log_kernel(a, b, f_fraction(x, df1, df2)) - libm::log(x))
            }
        }
        Gamma { shape, scale } => gamma_density(shape, scale, x)?,
        Beta { alpha, beta } => {
            if !(0.0..=1.0).contains(&x) {
                0.0
            } else if x == 0.0 {
                boundary(alpha, beta)?
            } else if x == 1.0 {
                boundary(beta, alpha)?
            } else {
                libm::exp(
                    beta_log_kernel(alpha, beta, LogPair::from_unit(x))
                        - libm::log(x)
                        - libm::log1p(-x),
                )
            }
        }
        Uniform { lo, hi } => {
            if (lo..=hi).contains(&x) {
                let (width, scale) = unit_width(lo, hi);
                scale / width
            } else {
                0.0
            }
        }
        Exponential { rate } => {
            if x < 0.0 {
                0.0
            } else if x == 0.0 {
                rate
            } else {
                libm::exp(libm::log(rate) - rate * x)
            }
        }
        _ => unreachable!("continuous distribution"),
    })
}

fn boundary(shape: f64, unit_value: f64) -> Result<f64, ProbabilityError> {
    if shape < 1.0 {
        Err(Undefined)
    } else if shape == 1.0 {
        Ok(unit_value)
    } else {
        Ok(0.0)
    }
}

fn gamma_density(shape: f64, scale: f64, x: f64) -> Result<f64, ProbabilityError> {
    if x < 0.0 {
        Ok(0.0)
    } else if x == 0.0 {
        boundary(shape, scale.recip())
    } else if x / scale == f64::INFINITY {
        Ok(0.0)
    } else {
        Ok(libm::exp(
            gamma_log_kernel(shape, x / scale, ln_quotient(x, scale)) - libm::log(x),
        ))
    }
}

pub(super) fn tails(
    dist: Distribution,
    x: f64,
    work: &mut Work<'_>,
) -> Result<Tails, ProbabilityError> {
    work.charge(1)?;
    Ok(match dist {
        Normal { mean, sd } => {
            let z = standardize(x, mean, sd) * INV_SQRT_2;
            Tails {
                lower: 0.5 * libm::erfc(-z),
                upper: 0.5 * libm::erfc(z),
            }
        }
        StudentT { df } => {
            if x == 0.0 {
                Tails {
                    lower: 0.5,
                    upper: 0.5,
                }
            } else {
                let small = 0.5 * beta_log_tails(df * 0.5, 0.5, t_fraction(x, df), work)?.lower;
                let tails = Tails {
                    lower: small,
                    upper: 1.0 - small,
                };
                if x > 0.0 {
                    tails.reflected()
                } else {
                    tails
                }
            }
        }
        ChiSquare { df } => gamma_scale_tails(df * 0.5, 2.0, x, work)?,
        F { df1, df2 } => {
            if x <= 0.0 {
                Tails::BELOW
            } else {
                beta_log_tails(df1 * 0.5, df2 * 0.5, f_fraction(x, df1, df2), work)?
            }
        }
        Gamma { shape, scale } => gamma_scale_tails(shape, scale, x, work)?,
        Beta { alpha, beta } => {
            if x <= 0.0 {
                Tails::BELOW
            } else if x >= 1.0 {
                Tails::ABOVE
            } else {
                beta_log_tails(alpha, beta, LogPair::from_unit(x), work)?
            }
        }
        Uniform { lo, hi } => {
            if x <= lo {
                Tails::BELOW
            } else if x >= hi {
                Tails::ABOVE
            } else {
                let (width, factor) = unit_width(lo, hi);
                let x = x * factor;
                Tails {
                    lower: (x - lo * factor) / width,
                    upper: (hi * factor - x) / width,
                }
            }
        }
        Exponential { rate } => {
            if x <= 0.0 {
                Tails::BELOW
            } else {
                let exponent = -rate * x;
                Tails {
                    lower: -libm::expm1(exponent),
                    upper: libm::exp(exponent),
                }
            }
        }
        _ => unreachable!("continuous distribution"),
    })
}

fn gamma_scale_tails(
    shape: f64,
    scale: f64,
    x: f64,
    work: &mut Work<'_>,
) -> Result<Tails, ProbabilityError> {
    if x <= 0.0 {
        Ok(Tails::BELOW)
    } else {
        gamma_log_tails(shape, x / scale, ln_quotient(x, scale), work)
    }
}

pub(super) fn quantile(
    dist: Distribution,
    p: f64,
    work: &mut Work<'_>,
) -> Result<f64, ProbabilityError> {
    match dist {
        Uniform { lo, hi } => {
            if p == 0.0 {
                return Ok(lo);
            }
            if p == 1.0 {
                return Ok(hi);
            }
            let (width, factor) = unit_width(lo, hi);
            let (a, b) = (lo * factor, hi * factor);
            // Error-free width residual (TwoSum). If large opposite-sign
            // endpoints cancel, the low bits of b-a determine the quantile.
            let sum_part = width - b;
            let residual = (b - (width - sum_part)) - (a + sum_part);
            let (center, fraction) = if p <= 0.5 { (a, p) } else { (b, p - 1.0) };
            let result = libm::fma(fraction, width, center) + fraction * residual;
            return Ok((result / factor).clamp(lo, hi));
        }
        Normal { mean, sd } => {
            if p == 0.0 || p == 1.0 {
                return Err(OutOfRange);
            }
            if p == 0.5 {
                return Ok(mean);
            }
            let z = invert(Normal { mean: 0.0, sd: 1.0 }, p, -40.0, 40.0, work)?;
            return Ok(libm::fma(z, sd, mean));
        }
        Exponential { rate } => {
            if p == 1.0 {
                return Err(OutOfRange);
            }
            return Ok(-libm::log1p(-p) / rate);
        }
        _ => {}
    }
    let (lo, hi) = match dist {
        Beta { alpha, beta } if p == 0.5 && alpha == beta => return Ok(0.5),
        F { df1, df2 } if p == 0.5 && df1 == df2 => return Ok(1.0),
        Beta { .. } => (0.0, 1.0),
        StudentT { .. } => {
            if p == 0.0 || p == 1.0 {
                return Err(OutOfRange);
            }
            if p == 0.5 {
                return Ok(0.0);
            }
            (-f64::MAX, f64::MAX)
        }
        Gamma { .. } | ChiSquare { .. } | F { .. } => {
            if p == 1.0 {
                return Err(OutOfRange);
            }
            (0.0, f64::MAX)
        }
        _ => unreachable!("continuous distribution"),
    };
    if p == 0.0 {
        Ok(lo)
    } else if p == 1.0 {
        Ok(hi)
    } else {
        invert(dist, p, lo, hi, work)
    }
}

// Binary search ordered binary64 representations, not the arithmetic
// midpoint: at most 64 steps even at extreme/subnormal magnitudes.
fn invert(
    dist: Distribution,
    p: f64,
    lo: f64,
    hi: f64,
    work: &mut Work<'_>,
) -> Result<f64, ProbabilityError> {
    if !meets_probability(tails(dist, hi, work)?, p)
        || (lo < 0.0 && meets_probability(tails(dist, lo, work)?, p))
    {
        return Err(OutOfRange);
    }
    let mut lo = ordered_bits(lo);
    let mut hi = ordered_bits(hi);
    while lo < hi {
        work.steps(1)?;
        let mid = lo + (hi - lo) / 2;
        if meets_probability(tails(dist, from_ordered_bits(mid), work)?, p) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    Ok(from_ordered_bits(lo))
}

const SIGN: u64 = 1 << 63;

fn ordered_bits(x: f64) -> u64 {
    let bits = x.to_bits();
    if bits & SIGN == 0 {
        bits ^ SIGN
    } else {
        !bits
    }
}

fn from_ordered_bits(order: u64) -> f64 {
    f64::from_bits(if order & SIGN == 0 {
        !order
    } else {
        order ^ SIGN
    })
}

fn square(x: f64) -> f64 {
    x * x
}

pub(super) fn moment(dist: Distribution, variance: bool) -> Result<f64, ProbabilityError> {
    Ok(match (dist, variance) {
        (Normal { mean, .. }, false) => mean,
        (Normal { sd, .. }, true) => square(sd),
        (StudentT { df }, false) if df > 1.0 => 0.0,
        (StudentT { df }, true) if df > 2.0 => 1.0 + 2.0 / (df - 2.0),
        (StudentT { .. }, _) => return Err(Undefined),
        (ChiSquare { df }, false) => df,
        (ChiSquare { df }, true) => 2.0 * df,
        (F { df2, .. }, false) if df2 > 2.0 => 1.0 + 2.0 / (df2 - 2.0),
        (F { df1, df2 }, true) if df2 > 4.0 => {
            let mean = 1.0 + 2.0 / (df2 - 2.0);
            let shift = df2 - 4.0;
            2.0 * square(mean) * (shift.recip() + ((df2 - 2.0) / shift) / df1)
        }
        (F { .. }, _) => return Err(Undefined),
        (Gamma { shape, scale }, false) => shape * scale,
        (Gamma { shape, scale }, true) => (shape * scale) * scale,
        (Beta { alpha, beta }, variance) => {
            let (a, b) = (alpha.min(beta), alpha.max(beta));
            let ratio = a / b;
            let small = ratio / (1.0 + ratio);
            if variance {
                let reciprocal_sum = if (b + a).is_finite() {
                    (b + a + 1.0).recip()
                } else {
                    b.recip() / (1.0 + ratio)
                };
                small * (1.0 - small) * reciprocal_sum
            } else if alpha <= beta {
                small
            } else {
                1.0 - small
            }
        }
        (Uniform { lo, hi }, false) => {
            let sum = lo + hi;
            if sum.is_finite() {
                sum * 0.5
            } else {
                lo * 0.5 + hi * 0.5
            }
        }
        (Uniform { lo, hi }, true) => {
            let (width, factor) = unit_width(lo, hi);
            square((width / 3.464_101_615_137_754_4) / factor)
        }
        (Exponential { rate }, false) => rate.recip(),
        (Exponential { rate }, true) => square(rate.recip()),
        _ => unreachable!("continuous distribution"),
    })
}
