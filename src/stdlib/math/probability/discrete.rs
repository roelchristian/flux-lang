use super::special::{beta_tails, deviance, gamma_tails, stirling_error, Tails, HALF_LOG_2PI};
use super::{dyadic, meets_probability, Distribution, ProbabilityError, Work, MAX_COUNT};
use Distribution::*;

const MAX_REAL_COUNT: f64 = MAX_COUNT as f64;

pub(super) fn mass(dist: Distribution, x: f64) -> Result<f64, ProbabilityError> {
    if x.fract() != 0.0 {
        return Ok(0.0);
    }
    Ok(match dist {
        UniformDiscrete { lo, hi } => {
            if (lo as f64..=hi as f64).contains(&x) {
                1.0 / (hi - lo + 1) as f64
            } else {
                0.0
            }
        }
        Bernoulli { p } => {
            if x == 0.0 {
                1.0 - p
            } else if x == 1.0 {
                p
            } else {
                0.0
            }
        }
        Binomial { n, p } => binomial_mass(n as f64, p, x),
        Poisson { rate } => {
            if x < 0.0 {
                0.0
            } else if x == 0.0 {
                libm::exp(-rate)
            } else if rate == 0.0 {
                0.0
            } else {
                checked_count(x)?;
                let log_mass =
                    -deviance(x, rate) - stirling_error(x) - HALF_LOG_2PI - 0.5 * libm::log(x);
                libm::exp(log_mass)
            }
        }
        Geometric { p } => {
            if x < 1.0 {
                0.0
            } else if x == 1.0 {
                p
            } else if p == 1.0 {
                0.0
            } else {
                checked_count(x)?;
                p * libm::exp((x - 1.0) * libm::log1p(-p))
            }
        }
        _ => unreachable!("discrete distribution"),
    })
}

/// Binomial log-mass expressed via two deviance terms and Stirling errors
/// (C. Loader, 2000, https://www.r-project.org/doc/reports/CLoader-dbinom-2002.pdf).
fn binomial_mass(n: f64, p: f64, k: f64) -> f64 {
    if k < 0.0 || k > n {
        0.0
    } else if k == 0.0 && n == 0.0 {
        1.0
    } else if k == 0.0 {
        libm::exp(n * libm::log1p(-p))
    } else if k == n {
        libm::exp(n * libm::log(p))
    } else if p == 0.0 || p == 1.0 {
        0.0
    } else {
        let nk = n - k;
        let log_mass = stirling_error(n)
            - stirling_error(k)
            - stirling_error(nk)
            - deviance(k, n * p)
            - deviance(nk, n * (1.0 - p))
            - HALF_LOG_2PI
            - 0.5 * (libm::log(k) + libm::log(nk / n));
        libm::exp(log_mass)
    }
}

fn checked_count(x: f64) -> Result<(), ProbabilityError> {
    if x > MAX_REAL_COUNT {
        Err(ProbabilityError::OutOfRange)
    } else {
        Ok(())
    }
}

pub(super) fn tails(
    dist: Distribution,
    x: f64,
    work: &mut Work<'_>,
) -> Result<Tails, ProbabilityError> {
    work.charge(1)?;
    let k = libm::floor(x);
    Ok(match dist {
        UniformDiscrete { lo, hi } => {
            if k < lo as f64 {
                Tails::BELOW
            } else if k >= hi as f64 {
                Tails::ABOVE
            } else {
                let k = k as i64;
                let width = (hi - lo + 1) as f64;
                Tails {
                    lower: (k - lo + 1) as f64 / width,
                    upper: (hi - k) as f64 / width,
                }
            }
        }
        Bernoulli { p } => {
            if k < 0.0 {
                Tails::BELOW
            } else if k >= 1.0 {
                Tails::ABOVE
            } else {
                Tails {
                    lower: 1.0 - p,
                    upper: p,
                }
            }
        }
        Binomial { n, p } => {
            let n = n as f64;
            if k < 0.0 {
                Tails::BELOW
            } else if k >= n || p == 0.0 {
                Tails::ABOVE
            } else if p == 1.0 {
                Tails::BELOW
            } else {
                beta_tails(k + 1.0, n - k, p, 1.0 - p, work)?.reflected()
            }
        }
        Poisson { rate } => {
            if k < 0.0 {
                Tails::BELOW
            } else if rate == 0.0 {
                Tails::ABOVE
            } else {
                checked_count(k)?;
                gamma_tails(k + 1.0, rate, work)?.reflected()
            }
        }
        Geometric { p } => {
            if k < 1.0 {
                Tails::BELOW
            } else if p == 1.0 {
                Tails::ABOVE
            } else {
                checked_count(k)?;
                let log_upper = k * libm::log1p(-p);
                Tails {
                    lower: -libm::expm1(log_upper),
                    upper: libm::exp(log_upper),
                }
            }
        }
        _ => unreachable!("discrete distribution"),
    })
}

pub(super) fn quantile(
    dist: Distribution,
    p: f64,
    work: &mut Work<'_>,
) -> Result<f64, ProbabilityError> {
    let (mut lo, mut hi, bounded) = match dist {
        UniformDiscrete { lo, hi } => (lo, hi, true),
        Bernoulli { p: 0.0 } | Binomial { p: 0.0, .. } | Poisson { rate: 0.0 } => (0, 0, true),
        Bernoulli { p: 1.0 } | Geometric { p: 1.0 } => (1, 1, true),
        Bernoulli { .. } => (0, 1, true),
        Binomial { n, p: 1.0 } => (n as i64, n as i64, true),
        Binomial { n, .. } => (0, n as i64, true),
        Poisson { .. } => (0, MAX_COUNT as i64, false),
        Geometric { .. } => (1, MAX_COUNT as i64, false),
        _ => unreachable!("discrete distribution"),
    };
    if p == 0.0 {
        return Ok(lo as f64);
    }
    if p == 1.0 {
        return if bounded {
            Ok(hi as f64)
        } else {
            Err(ProbabilityError::OutOfRange)
        };
    }
    if !bounded {
        // Bracket near the center before bisection; a universally large
        // bracket wastes many iterations and may probe stiff gamma shapes.
        let start = lo;
        let mut probe = start;
        let mut step = 1;
        loop {
            work.steps(1)?;
            if reaches(dist, probe, p, work)? {
                hi = probe;
                break;
            }
            if probe == hi {
                return Err(ProbabilityError::OutOfRange);
            }
            lo = probe + 1;
            probe = (start + step).min(hi);
            step *= 2;
        }
    }
    while lo < hi {
        work.steps(1)?;
        let mid = lo + (hi - lo) / 2;
        if reaches(dist, mid, p, work)? {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    Ok(lo as f64)
}

fn reaches(
    dist: Distribution,
    k: i64,
    p: f64,
    work: &mut Work<'_>,
) -> Result<bool, ProbabilityError> {
    match dist {
        UniformDiscrete { lo, hi } => {
            let numerator = (k - lo + 1) as f64;
            let denominator = (hi - lo + 1) as f64;
            return Ok(libm::fma(-p, denominator, numerator) >= 0.0);
        }
        Bernoulli { p: success } if k == 0 => {
            return Ok(if p >= 0.5 {
                success <= 1.0 - p
            } else {
                success <= 0.5 || p <= 1.0 - success
            });
        }
        _ => {}
    }
    let cdf = tails(dist, k as f64, work)?;
    let (value, threshold) = if p <= 0.5 {
        (cdf.lower, p)
    } else {
        (cdf.upper, 1.0 - p)
    };
    if (value - threshold).abs() <= 1e-11 * value.max(threshold) {
        // Near a discontinuity, use an exact small-integer comparison where
        // the dyadic denominators fit. No epsilon shifts the actual jump.
        let exact = match dist {
            Binomial { n, p: success } => dyadic::binomial(n, k, success, p, work)?,
            Geometric { p: success } => dyadic::geometric(k, success, p, work)?,
            _ => None,
        };
        if let Some(answer) = exact {
            return Ok(answer);
        }
    }
    Ok(meets_probability(cdf, p))
}

pub(super) fn moment(dist: Distribution, variance: bool) -> f64 {
    match (dist, variance) {
        (UniformDiscrete { lo, hi }, false) => (lo as f64 + hi as f64) * 0.5,
        (UniformDiscrete { lo, hi }, true) => {
            let span = (hi - lo) as f64;
            span * (span + 2.0) / 12.0
        }
        (Bernoulli { p }, false) => p,
        (Bernoulli { p }, true) => p * (1.0 - p),
        (Binomial { n, p }, false) => n as f64 * p,
        (Binomial { n, p }, true) => n as f64 * (p * (1.0 - p)),
        (Poisson { rate }, _) => rate,
        (Geometric { p }, false) => p.recip(),
        (Geometric { p }, true) => ((1.0 - p) / p) / p,
        _ => unreachable!("discrete distribution"),
    }
}
