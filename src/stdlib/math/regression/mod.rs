//! Checked regression and statistical inference over explicit binary64 data.
use crate::hir_eval::{
    array::{self, Dense},
    error, exact_i128, invariant, resources, Control, CoreOp, Domain, Eval, Span, R, V,
};

mod bootstrap;
mod fit;
mod inference;

use super::statistica;
enum Failure {
    Statistical(&'static str, &'static str),
    Host(Control),
}

type Result<T> = std::result::Result<T, Failure>;

impl From<Control> for Failure {
    fn from(control: Control) -> Self {
        Self::Host(control)
    }
}

fn fail(tag: &'static str, detail: &'static str) -> Failure {
    Failure::Statistical(tag, detail)
}

fn invalid(detail: &'static str) -> Failure {
    fail("badparams", detail)
}

fn bounded(x: f64, detail: &'static str) -> Result<f64> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(fail("nonfinite", detail))
    }
}

fn real(value: &V, span: Span) -> Result<f64> {
    let V::Real(x) = value else {
        return Err(invariant(span, "checked statistics expected a real").into());
    };
    bounded(*x, "statistics received a nonfinite real")
}

fn record<const N: usize>(fields: [(&'static str, V); N], span: Span) -> Result<V> {
    let lengths = fields.each_ref().map(|(name, _)| name.len());
    Ok(V::Record(resources::SharedValues::try_named(
        N,
        lengths.into_iter(),
        span,
        fields
            .into_iter()
            .map(|(name, value)| Ok((name.into(), value))),
    )?))
}

fn natural(n: usize) -> V {
    exact_i128(n as i128, Domain::Natural)
}

fn optional(value: Option<V>) -> V {
    V::Optional(value.map(std::rc::Rc::new))
}

fn allocate<T: Clone>(
    len: usize,
    value: T,
    span: Span,
) -> Result<(Vec<T>, resources::MemoryReservation)> {
    let lease = resources::reserve_for::<T>(len).map_err(|detail| error(span, detail))?;
    let mut xs = Vec::new();
    xs.try_reserve_exact(len)
        .map_err(|_| error(span, "statistics allocation exceeded host resources"))?;
    xs.resize(len, value);
    Ok((xs, lease))
}

fn array_output(cells: Vec<f64>, lease: resources::MemoryReservation, span: Span) -> Result<V> {
    let len = cells.len();
    array::checked_volume(&[len]).map_err(|detail| error(span, detail))?;
    if resources::optimized() {
        Ok(Dense::pack_real_reserved(
            [len].as_slice().into(),
            cells,
            lease,
            span,
        )?)
    } else {
        let (mut values, tracked) = allocate(len, V::Unit, span)?;
        for (value, cell) in values.iter_mut().zip(cells) {
            *value = V::Real(cell);
        }
        drop(lease);
        Ok(Dense::pack_values_reserved(
            [len].as_slice().into(),
            values,
            tracked,
            span,
        )?)
    }
}

/// Neumaier summation for normalized values in a fixed order.
#[derive(Default)]
struct Sum {
    sum: f64,
    error: f64,
}

impl Sum {
    fn push(&mut self, x: f64) {
        let t = self.sum + x;
        self.error += if self.sum.abs() >= x.abs() {
            (self.sum - t) + x
        } else {
            (x - t) + self.sum
        };
        self.sum = t;
    }

    fn total(self) -> f64 {
        self.sum + self.error
    }
}

/// A handful of finite factors, computed without first squaring huge or tiny
/// real scales. libm's exponent split is exact, including subnormal operands.
fn scaled(numerators: &[f64], denominators: &[f64]) -> f64 {
    scaled_at(numerators, denominators, 0)
}

fn scaled_at(numerators: &[f64], denominators: &[f64], mut exponent: i32) -> f64 {
    let mut mantissa = 1.0;
    for &x in numerators {
        let (m, e) = libm::frexp(x);
        mantissa *= m;
        exponent += e;
    }
    for &x in denominators {
        let (m, e) = libm::frexp(x);
        mantissa /= m;
        exponent -= e;
    }
    libm::scalbn(mantissa, exponent)
}

pub(in crate::hir_eval) fn apply(op: CoreOp, args: &[V], eval: &mut Eval<'_>, span: Span) -> R<V> {
    use CoreOp::*;
    let outcome = match (op, args) {
        (RegOls | RegMultiple | RegSimple, [x, y, tol]) => {
            fit::regress(op == RegSimple, x, y, None, tol, eval, span)
        }
        (RegOlsWith, [tol, x, y]) => fit::regress(false, x, y, None, tol, eval, span),
        (RegWls, [x, y, weights, tol]) => fit::regress(false, x, y, Some(weights), tol, eval, span),
        (InferMeanci, [x, level]) | (InferMeanciWith, [level, x]) => {
            inference::mean_ci(x, level, eval, span)
        }
        (InferTtest, [a, b, c]) => inference::ttest(a, b, c, eval, span),
        (InferWelch, [a, b, c]) => inference::welch(a, b, c, eval, span),
        (InferPaired, [a, b, c]) => inference::paired(a, b, c, eval, span),
        (InferChisq, [a, b]) => inference::chisq(a, b, eval, span),
        (InferCorr, [a, b, c]) => inference::correlation(a, b, c, eval, span),
        (InferBootstrap, _) => bootstrap::interval(args, eval, span),
        _ => Err(invariant(span, "invalid checked regression/inference operands").into()),
    };
    match outcome {
        Ok(value) => Ok(statistica::success(value)),
        Err(Failure::Host(control)) => Err(control),
        Err(Failure::Statistical(tag, detail)) => statistica::failure(tag, detail, eval, span),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_scaling_does_not_lose_representable_intermediates() {
        assert!((scaled(&[1e300, 1e300, 1e-300], &[1e300]) - 1.).abs() <= f64::EPSILON);
        assert!((scaled(&[1e-200, 1e-200, 1e200], &[]) / 1e-200 - 1.).abs() < 1e-14);
        assert_eq!(scaled(&[0., 1e300], &[]), 0.);
    }
}
