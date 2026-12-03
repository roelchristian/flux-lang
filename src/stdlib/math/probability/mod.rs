//! Checked scalar distribution kernels, independent of Flux values and RNG state.
mod continuous;
mod discrete;
mod dyadic;
mod special;

use crate::hir_eval::{cancellation::Periodic, resources::WorkBudget};
use special::Tails;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProbabilityError {
    BadParams,
    BadProbability,
    OutOfRange,
    NonFinite,
    NoConvergence,
    Undefined,
    WorkLimit,
    IterationLimit,
    Cancelled,
}

/// Logical operation fuel and the independent cap on algorithm iterations.
pub(crate) struct Work<'a> {
    remaining: &'a WorkBudget,
    iterations: usize,
    checkpoint: Option<Periodic>,
}

impl<'a> Work<'a> {
    pub(in crate::hir_eval) fn new(remaining: &'a WorkBudget, iterations: usize) -> Self {
        Self {
            remaining,
            iterations,
            checkpoint: None,
        }
    }

    pub(in crate::hir_eval) fn polled(remaining: &'a WorkBudget, iterations: usize) -> Self {
        Self {
            remaining,
            iterations,
            checkpoint: Some(Periodic::new()),
        }
    }

    fn charge(&mut self, units: usize) -> Result<(), ProbabilityError> {
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint.step().map_err(|_| ProbabilityError::Cancelled)?;
        }
        self.remaining
            .charge(units)
            .map_err(|_| ProbabilityError::WorkLimit)
    }

    fn steps(&mut self, n: usize) -> Result<(), ProbabilityError> {
        self.iterations = self
            .iterations
            .checked_sub(n)
            .ok_or(ProbabilityError::IterationLimit)?;
        self.charge(n)
    }
}

/// All represented integer observations and inclusive interval cardinalities
/// are exact as binary64, with room for one successor in the CDF identities.
const MAX_COUNT: u64 = (1_u64 << 53) - 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Distribution {
    Normal { mean: f64, sd: f64 },
    StudentT { df: f64 },
    ChiSquare { df: f64 },
    F { df1: f64, df2: f64 },
    Gamma { shape: f64, scale: f64 },
    Beta { alpha: f64, beta: f64 },
    Binomial { n: u64, p: f64 },
    Poisson { rate: f64 },
    Uniform { lo: f64, hi: f64 },
    UniformDiscrete { lo: i64, hi: i64 },
    Bernoulli { p: f64 },
    Geometric { p: f64 },
    Exponential { rate: f64 },
}

const fn positive(x: f64) -> bool {
    x.is_finite() && x > 0.0
}

fn probability(p: f64) -> bool {
    (0.0..=1.0).contains(&p)
}

fn represent(value: f64) -> Result<f64, ProbabilityError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(ProbabilityError::OutOfRange)
    }
}

fn observation(x: f64) -> Result<f64, ProbabilityError> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(ProbabilityError::NonFinite)
    }
}

impl Distribution {
    pub(crate) fn validate(self) -> Result<Self, ProbabilityError> {
        use Distribution::*;
        let valid = match self {
            Normal { mean, sd } => mean.is_finite() && positive(sd),
            StudentT { df } | ChiSquare { df } => positive(df * 0.5),
            F { df1, df2 } => positive(df1 * 0.5) && positive(df2 * 0.5),
            Gamma { shape, scale } => positive(shape) && positive(scale),
            Beta { alpha, beta } => positive(alpha) && positive(beta),
            Uniform { lo, hi } => lo.is_finite() && hi.is_finite() && lo < hi,
            UniformDiscrete { lo, hi } => {
                lo <= hi
                    && lo.unsigned_abs() <= MAX_COUNT
                    && hi.unsigned_abs() <= MAX_COUNT
                    && hi.abs_diff(lo) < MAX_COUNT
            }
            Bernoulli { p } => probability(p),
            Binomial { n, p } => n <= MAX_COUNT && probability(p),
            Geometric { p } => probability(p) && p > 0.0,
            Exponential { rate } => positive(rate),
            Poisson { rate } => rate.is_finite() && rate >= 0.0,
        };
        if valid {
            Ok(self)
        } else {
            Err(ProbabilityError::BadParams)
        }
    }

    fn is_discrete(self) -> bool {
        matches!(
            self,
            Self::UniformDiscrete { .. }
                | Self::Bernoulli { .. }
                | Self::Binomial { .. }
                | Self::Poisson { .. }
                | Self::Geometric { .. }
        )
    }

    pub(crate) fn pdf(self, x: f64) -> Result<f64, ProbabilityError> {
        let x = observation(x)?;
        represent(if self.is_discrete() {
            discrete::mass(self, x)?
        } else {
            continuous::density(self, x)?
        })
    }

    fn tails(self, x: f64, work: &mut Work<'_>) -> Result<Tails, ProbabilityError> {
        if self.is_discrete() {
            discrete::tails(self, x, work)
        } else {
            continuous::tails(self, x, work)
        }
    }

    pub(crate) fn cdf(self, x: f64, work: &mut Work<'_>) -> Result<f64, ProbabilityError> {
        Ok(self.tails(observation(x)?, work)?.lower)
    }

    pub(crate) fn survival(self, x: f64, work: &mut Work<'_>) -> Result<f64, ProbabilityError> {
        Ok(self.tails(observation(x)?, work)?.upper)
    }

    pub(crate) fn quantile(self, p: f64, work: &mut Work<'_>) -> Result<f64, ProbabilityError> {
        if !probability(p) {
            return Err(ProbabilityError::BadProbability);
        }
        work.charge(1)?;
        represent(if self.is_discrete() {
            discrete::quantile(self, p, work)?
        } else {
            continuous::quantile(self, p, work)?
        })
    }

    pub(crate) fn mean(self) -> Result<f64, ProbabilityError> {
        represent(if self.is_discrete() {
            discrete::moment(self, false)
        } else {
            continuous::moment(self, false)?
        })
    }

    pub(crate) fn variance(self) -> Result<f64, ProbabilityError> {
        represent(if self.is_discrete() {
            discrete::moment(self, true)
        } else {
            continuous::moment(self, true)?
        })
    }
}

/// When inverting a CDF, compare the *smaller* tail so the other rounding to
/// 1.0 cannot move an extreme quantile arbitrarily far into the support.
fn meets_probability(tails: Tails, p: f64) -> bool {
    if p <= 0.5 {
        tails.lower >= p
    } else {
        tails.upper <= 1.0 - p
    }
}

#[cfg(test)]
mod tests;
