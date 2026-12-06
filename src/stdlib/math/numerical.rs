//! Bounded binary64 solvers. Checked callbacks remain ordinary Flux calls.
use super::super::{
    as_seq, effects, error, exact_index, invariant, resources, succeeded, Control, CoreOp, Eval,
    Prim, Signed, Span, Type, R, V,
};

const MAX_WORK: usize = 100_000;
const REAL: Type = Type::Prim(Prim::R);

enum SolverError {
    Callback(Control),
    Failure {
        tag: &'static str,
        detail: &'static str,
    },
}

type Solve<T> = Result<T, SolverError>;

impl From<Control> for SolverError {
    fn from(control: Control) -> Self {
        Self::Callback(control)
    }
}

fn failure(tag: &'static str, detail: &'static str) -> SolverError {
    SolverError::Failure { tag, detail }
}

fn badparams(detail: &'static str) -> SolverError {
    failure("badparams", detail)
}

fn bounded(value: f64, detail: &'static str) -> Solve<f64> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(failure("nonfinite", detail))
    }
}

fn real(value: &V, span: Span) -> Solve<f64> {
    let V::Real(number) = value else {
        return Err(invariant(span, "checked numerical method expects a real value").into());
    };
    bounded(*number, "numerical method received a nonfinite value")
}

pub(in crate::hir_eval) struct Options {
    tol: f64,
    max: usize,
}

impl Options {
    fn read(value: &V, span: Span) -> Solve<Self> {
        let V::Record(fields) = value else {
            return Err(invariant(span, "checked numerical method expects solver options").into());
        };
        let field = |name| {
            fields
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value)
                .ok_or_else(|| invariant(span, format!("checked solver options lack {name}")))
        };
        let tol = real(field("tol")?, span)?;
        let max = exact_index(field("max")?).map_err(|detail| invariant(span, detail))?;
        if tol <= 0.0 || max == 0 {
            return Err(badparams(
                "solver tolerance and work limit must both be positive",
            ));
        }
        if max > MAX_WORK {
            return Err(failure("budget", "solver work limit exceeds 100000"));
        }
        Ok(Self { tol, max })
    }
}

struct Sampler<'session, 'eval> {
    eval: &'session mut Eval<'eval>,
    span: Span,
}

impl Sampler<'_, '_> {
    fn at(&mut self, callback: &V, x: f64) -> Solve<f64> {
        // In particular, a domain failure *in* the callback is fatal; unlike
        // failures of the method, it cannot be recovered as solvererr.
        let value = self
            .eval
            .apply_unary(callback.clone(), V::Real(x), REAL, REAL, self.span)?;
        real(&value, self.span)
    }
}

// A probe owns the solver state needed after its callback returns. Both
// evaluators use these transitions so limits and failures occur in the same order.
pub(in crate::hir_eval) enum SolverProbe {
    Integration(IntegrationProbe),
    DifferenceLeft {
        lo: f64,
        hi: f64,
    },
    DifferenceRight {
        lo: f64,
        hi: f64,
        left: f64,
    },
    BisectLow {
        lo: f64,
        hi: f64,
        opts: Options,
    },
    BisectHigh {
        lo: f64,
        hi: f64,
        low: f64,
        opts: Options,
    },
    BisectMid {
        lo: f64,
        hi: f64,
        low: f64,
        mid: f64,
        step: usize,
        opts: Options,
    },
    NewtonValue {
        x: f64,
        step: usize,
        opts: Options,
    },
    NewtonSlope {
        x: f64,
        value: f64,
        step: usize,
        opts: Options,
    },
}

enum SolverTransition {
    Done(f64),
    Probe {
        derivative: bool,
        x: f64,
        next: SolverProbe,
    },
}

impl SolverTransition {
    fn value(x: f64, next: SolverProbe) -> Solve<Self> {
        Ok(Self::Probe {
            derivative: false,
            x,
            next,
        })
    }

    fn bisect(lo: f64, hi: f64, opts: Options) -> Solve<Self> {
        if lo > hi {
            return Err(failure("badbracket", "bisection bounds are reversed"));
        }
        Self::value(lo, SolverProbe::BisectLow { lo, hi, opts })
    }

    fn bisect_mid(
        lo: f64,
        hi: f64,
        low: f64,
        step: usize,
        opts: Options,
        span: Span,
    ) -> Solve<Self> {
        let mid = lo.midpoint(hi);
        if (mid - lo).max(hi - mid) <= opts.tol {
            return Ok(Self::Done(mid));
        }
        if mid == lo || mid == hi {
            return Err(failure("noconverge", "bisection cannot refine its bracket"));
        }
        if step == opts.max {
            return Err(failure("noconverge", "bisection exhausted its iterations"));
        }
        resources::check_iterations(step + 1).map_err(|e| error(span, e))?;
        Self::value(
            mid,
            SolverProbe::BisectMid {
                lo,
                hi,
                low,
                mid,
                step,
                opts,
            },
        )
    }

    fn run(mut self, samples: &mut Sampler<'_, '_>, args: &[V]) -> Solve<f64> {
        loop {
            match self {
                Self::Done(value) => return Ok(value),
                Self::Probe {
                    derivative,
                    x,
                    next,
                } => {
                    self =
                        next.accept(samples.at(&args[usize::from(derivative)], x)?, samples.span)?;
                }
            }
        }
    }
}

impl SolverProbe {
    fn accept(self, sample: f64, span: Span) -> Solve<SolverTransition> {
        match self {
            Self::Integration(probe) => probe.accept(sample, span),
            Self::DifferenceLeft { lo, hi } => SolverTransition::value(
                hi,
                Self::DifferenceRight {
                    lo,
                    hi,
                    left: sample,
                },
            ),
            Self::DifferenceRight { lo, hi, left } => {
                difference_result(lo, hi, left, sample).map(SolverTransition::Done)
            }
            Self::BisectLow { lo, hi, opts } => {
                if sample == 0.0 {
                    return Ok(SolverTransition::Done(lo));
                }
                if lo == hi {
                    return Err(failure("badbracket", "singleton bracket is not a root"));
                }
                SolverTransition::value(
                    hi,
                    Self::BisectHigh {
                        lo,
                        hi,
                        low: sample,
                        opts,
                    },
                )
            }
            Self::BisectHigh { lo, hi, low, opts } => {
                if sample == 0.0 {
                    return Ok(SolverTransition::Done(hi));
                }
                if low.is_sign_negative() == sample.is_sign_negative() {
                    return Err(failure("badbracket", "bisection requires a sign change"));
                }
                SolverTransition::bisect_mid(lo, hi, low, 0, opts, span)
            }
            Self::BisectMid {
                lo,
                hi,
                low,
                mid,
                step,
                opts,
            } => {
                if sample == 0.0 {
                    return Ok(SolverTransition::Done(mid));
                }
                if sample.is_sign_negative() == low.is_sign_negative() {
                    SolverTransition::bisect_mid(mid, hi, sample, step + 1, opts, span)
                } else {
                    SolverTransition::bisect_mid(lo, mid, low, step + 1, opts, span)
                }
            }
            Self::NewtonValue { x, step, opts } => {
                if sample.abs() <= opts.tol {
                    return Ok(SolverTransition::Done(x));
                }
                if step == opts.max {
                    return Err(failure("noconverge", "Newton exhausted its iterations"));
                }
                resources::check_iterations(step + 1).map_err(|e| error(span, e))?;
                Ok(SolverTransition::Probe {
                    derivative: true,
                    x,
                    next: Self::NewtonSlope {
                        x,
                        value: sample,
                        step,
                        opts,
                    },
                })
            }
            Self::NewtonSlope {
                x,
                value,
                step,
                opts,
            } => {
                if sample == 0.0 {
                    return Err(failure("singular", "Newton derivative is zero"));
                }
                let next = newton_update(x, value, sample)?;
                if next == x {
                    return Err(failure("noconverge", "Newton iterate stopped changing"));
                }
                SolverTransition::value(
                    next,
                    Self::NewtonValue {
                        x: next,
                        step: step + 1,
                        opts,
                    },
                )
            }
        }
    }
}

fn newton_update(x: f64, value: f64, slope: f64) -> Solve<f64> {
    let delta = value / slope;
    let next = if delta.is_finite() {
        x - delta
    } else {
        // x - f/df can still be finite when the quotient alone overflows.
        // Cancel x*df against f before dividing, only on this fallback.
        x.mul_add(slope, -value) / slope
    };
    bounded(next, "Newton step is nonfinite")
}

fn mid_inside(lo: f64, hi: f64) -> Solve<f64> {
    let mid = lo.midpoint(hi);
    if lo < mid && mid < hi {
        Ok(mid)
    } else {
        Err(failure(
            "noconverge",
            "adaptive integration cannot refine an interval at real precision",
        ))
    }
}

#[derive(Clone, Copy)]
struct Sample {
    x: f64,
    y: f64,
}

fn simpson([a, m, b]: [Sample; 3]) -> Solve<f64> {
    let scale = a.y.abs().max(m.y.abs()).max(b.y.abs());
    if scale == 0.0 {
        return Ok(0.0);
    }
    let mean = ((a.y / scale + b.y / scale) + 4.0 * (m.y / scale)) / 6.0;
    let width = b.x - a.x;
    let (width, gain) = if width.is_finite() {
        (width, 1.0)
    } else {
        // Compute half the width before restoring its factor of two.
        (b.x * 0.5 - a.x * 0.5, 2.0)
    };
    // Enclosed estimates can be finite even when multiplying the width by
    // the sample scale first would overflow, or scaling the mean first
    // would underflow. Pair the smallest and largest magnitudes first.
    let mut factors = [width, scale, mean];
    factors.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
    bounded(
        ((factors[0] * factors[2]) * factors[1]) * gain,
        "integral estimate is nonfinite",
    )
}

struct Panel {
    points: [Sample; 3],
    estimate: f64,
    tol: f64,
}

impl Panel {
    fn new(points: [Sample; 3], tol: f64) -> Solve<Self> {
        Ok(Self {
            points,
            estimate: simpson(points)?,
            tol,
        })
    }
}

struct Integration {
    pending: Vec<Panel>,
    total: f64,
    orientation: f64,
    opts: Options,
    remaining: usize,
}

enum IntegrationStage {
    Initial { points: [Sample; 3], index: usize },
    Left { panel: Panel, right_x: f64 },
    Right { panel: Panel, left: Sample },
}

pub(in crate::hir_eval) struct IntegrationProbe {
    integration: Integration,
    stage: IntegrationStage,
    x: f64,
}

impl Integration {
    fn open(lo: f64, hi: f64, opts: Options, span: Span) -> Solve<SolverTransition> {
        if lo == hi {
            return Ok(SolverTransition::Done(0.0));
        }
        let (lo, hi, orientation) = if lo < hi {
            (lo, hi, 1.0)
        } else {
            (hi, lo, -1.0)
        };
        let mut integration = Self {
            pending: Vec::new(),
            total: 0.0,
            orientation,
            remaining: opts.max,
            opts,
        };
        integration.budget(3, span)?;
        let mid = mid_inside(lo, hi)?;
        let points = [lo, mid, hi].map(|x| Sample { x, y: 0.0 });
        integration.probe(lo, IntegrationStage::Initial { points, index: 0 })
    }

    fn budget(&mut self, count: usize, span: Span) -> Solve<()> {
        self.remaining = self
            .remaining
            .checked_sub(count)
            .ok_or_else(|| failure("budget", "adaptive integration exhausted its evaluations"))?;
        resources::check_iterations(self.opts.max - self.remaining).map_err(|e| error(span, e))?;
        Ok(())
    }

    fn probe(self, x: f64, stage: IntegrationStage) -> Solve<SolverTransition> {
        SolverTransition::value(
            x,
            SolverProbe::Integration(IntegrationProbe {
                integration: self,
                stage,
                x,
            }),
        )
    }

    fn next(mut self, span: Span) -> Solve<SolverTransition> {
        let Some(panel) = self.pending.pop() else {
            return Ok(SolverTransition::Done(self.orientation * self.total));
        };
        self.budget(2, span)?;
        let [a, m, b] = panel.points;
        let x = mid_inside(a.x, m.x)?;
        let right_x = mid_inside(m.x, b.x)?;
        self.probe(x, IntegrationStage::Left { panel, right_x })
    }

    fn refine(&mut self, panel: Panel, l: Sample, r: Sample) -> Solve<()> {
        let Panel {
            points: [a, m, b],
            estimate,
            tol,
        } = panel;
        let left = Panel::new([a, l, m], tol * 0.5)?;
        let right = Panel::new([m, r, b], tol * 0.5)?;
        let sum = bounded(
            left.estimate + right.estimate,
            "integral estimate is nonfinite",
        )?;
        let delta = sum - estimate;
        let correction = if delta.is_finite() {
            delta / 15.0
        } else {
            sum / 15.0 - estimate / 15.0
        };
        if correction.abs() <= tol {
            let refined = bounded(sum + correction, "refined integral is nonfinite")?;
            self.total = bounded(self.total + refined, "accumulated integral is nonfinite")?;
        } else {
            // LIFO worklist: left before right, reusing the known samples.
            self.pending.push(right);
            self.pending.push(left);
        }
        Ok(())
    }
}

impl IntegrationProbe {
    fn accept(self, value: f64, span: Span) -> Solve<SolverTransition> {
        let Self {
            mut integration,
            stage,
            x,
        } = self;
        let sample = Sample { x, y: value };
        match stage {
            IntegrationStage::Initial { mut points, index } => {
                points[index] = sample;
                let index = index + 1;
                if let Some(point) = points.get(index) {
                    integration.probe(point.x, IntegrationStage::Initial { points, index })
                } else {
                    integration
                        .pending
                        .push(Panel::new(points, integration.opts.tol)?);
                    integration.next(span)
                }
            }
            IntegrationStage::Left { panel, right_x } => integration.probe(
                right_x,
                IntegrationStage::Right {
                    panel,
                    left: sample,
                },
            ),
            IntegrationStage::Right { panel, left } => {
                integration.refine(panel, left, sample)?;
                integration.next(span)
            }
        }
    }
}

fn fraction(lo: f64, x: f64, hi: f64) -> f64 {
    let span = hi - lo;
    if span.is_finite() {
        (x - lo) / span
    } else {
        (x * 0.5 - lo * 0.5) / (hi * 0.5 - lo * 0.5)
    }
}

fn interpolate(xs: &[V], ys: &[V], x: f64, span: Span) -> Solve<f64> {
    if xs.len() != ys.len() || xs.len() < 2 {
        return Err(badparams("interpolation needs at least two paired samples"));
    }
    if xs.len() > MAX_WORK {
        return Err(failure("budget", "interpolation exceeds 100000 samples"));
    }
    resources::check_iterations(xs.len()).map_err(|e| error(span, e))?;
    let mut pair = None;
    let mut previous: Option<Sample> = None;
    for (sample, value) in xs.iter().zip(ys) {
        let current = Sample {
            x: real(sample, span)?,
            y: real(value, span)?,
        };
        if let Some(last) = previous {
            if last.x >= current.x {
                return Err(badparams(
                    "interpolation x samples must be strictly increasing",
                ));
            }
            if last.x <= x && x <= current.x {
                pair = Some((last, current));
            }
        }
        previous = Some(current);
    }
    let Some((lo, hi)) = pair else {
        return Err(badparams("interpolation does not extrapolate"));
    };
    if x == lo.x {
        return Ok(lo.y);
    }
    if x == hi.x {
        return Ok(hi.y);
    }
    let t = fraction(lo.x, x, hi.x);
    let interpolated = if lo.y.is_sign_negative() == hi.y.is_sign_negative() {
        lo.y + t * (hi.y - lo.y)
    } else {
        (1.0 - t) * lo.y + t * hi.y
    };
    bounded(interpolated, "interpolation result is nonfinite")
}

fn difference(x: f64, step: f64, span: Span) -> Solve<SolverTransition> {
    if step <= 0.0 {
        return Err(badparams("finite-difference step must be positive"));
    }
    let lo = bounded(x - step, "finite-difference left point is nonfinite")?;
    let hi = bounded(x + step, "finite-difference right point is nonfinite")?;
    if !(lo < x && x < hi) {
        return Err(badparams(
            "finite-difference step is too small at this point",
        ));
    }
    resources::check_iterations(2).map_err(|e| error(span, e))?;
    SolverTransition::value(lo, SolverProbe::DifferenceLeft { lo, hi })
}

fn difference_result(lo: f64, hi: f64, left: f64, right: f64) -> Solve<f64> {
    let dx = hi - lo;
    let dy = right - left;
    let estimate = if dx.is_finite() && dy.is_finite() {
        dy / dx
    } else {
        (right * 0.5 - left * 0.5) / (hi * 0.5 - lo * 0.5)
    };
    bounded(estimate, "finite-difference result is nonfinite")
}

fn open(op: CoreOp, args: &[V], span: Span) -> Solve<SolverTransition> {
    match (op, args) {
        (CoreOp::NumBisect, [_, lo, hi, opts]) => {
            SolverTransition::bisect(real(lo, span)?, real(hi, span)?, Options::read(opts, span)?)
        }
        (CoreOp::NumIntegrate, [_, lo, hi, opts]) => Integration::open(
            real(lo, span)?,
            real(hi, span)?,
            Options::read(opts, span)?,
            span,
        ),
        (CoreOp::NumNewton, [_, _, x, opts]) => {
            let x = real(x, span)?;
            let opts = Options::read(opts, span)?;
            SolverTransition::value(x, SolverProbe::NewtonValue { x, step: 0, opts })
        }
        (CoreOp::NumInterp, [xs, ys, x]) => {
            let seq = |v| as_seq(v).map_err(|detail| invariant(span, detail));
            interpolate(seq(xs)?, seq(ys)?, real(x, span)?, span).map(SolverTransition::Done)
        }
        (CoreOp::NumDiff, [_, x, step]) => difference(real(x, span)?, real(step, span)?, span),
        _ => Err(invariant(span, "invalid checked numerical method operands").into()),
    }
}

fn finish(result: Solve<f64>, eval: &Eval<'_>, span: Span) -> R<V> {
    match result {
        Ok(value) => Ok(succeeded(V::Real(value))),
        Err(SolverError::Callback(control)) => Err(control),
        Err(SolverError::Failure { tag, detail }) => {
            let payload = effects::variant(eval.p, "solvererr", tag, vec![], span)?;
            Ok(effects::failure(payload, span, Some(detail.to_owned())))
        }
    }
}

pub(in crate::hir_eval) enum SolverStep {
    Done(V),
    Probe {
        derivative: bool,
        x: f64,
        next: SolverProbe,
    },
}

impl SolverStep {
    fn checked(result: Solve<SolverTransition>, eval: &Eval<'_>, span: Span) -> R<Self> {
        match result {
            Ok(SolverTransition::Probe {
                derivative,
                x,
                next,
            }) => Ok(Self::Probe {
                derivative,
                x,
                next,
            }),
            Ok(SolverTransition::Done(value)) => finish(Ok(value), eval, span).map(Self::Done),
            Err(error) => finish(Err(error), eval, span).map(Self::Done),
        }
    }

    pub(in crate::hir_eval) fn open(
        op: CoreOp,
        args: &[V],
        eval: &Eval<'_>,
        span: Span,
    ) -> R<Self> {
        Self::checked(open(op, args, span), eval, span)
    }

    pub(in crate::hir_eval) fn resume(
        next: SolverProbe,
        value: V,
        eval: &Eval<'_>,
        span: Span,
    ) -> R<Self> {
        Self::checked(
            real(&value, span).and_then(|sample| next.accept(sample, span)),
            eval,
            span,
        )
    }
}

pub(super) fn apply(op: CoreOp, args: &[V], eval: &mut Eval<'_>, span: Span) -> R<V> {
    let result = open(op, args, span).and_then(|step| match step {
        SolverTransition::Done(value) => Ok(value),
        step => step.run(&mut Sampler { eval, span }, args),
    });
    finish(result, eval, span)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newton_can_cancel_an_unrepresentable_correction() {
        let x = 1.5e308;
        let value = 0.5 * x + 2.5e307;
        let next = newton_update(x, value, 0.5).ok().unwrap();
        assert!((next / -5e307 - 1.0).abs() < 2e-15);
        assert!(matches!(
            newton_update(0.0, value, 0.5),
            Err(SolverError::Failure {
                tag: "nonfinite",
                ..
            })
        ));
    }

    #[test]
    fn equation_panels_avoid_intermediate_overflow() {
        let samples = [
            Sample {
                x: 0.0,
                y: f64::MAX,
            },
            Sample {
                x: 0.5,
                y: f64::MAX,
            },
            Sample {
                x: 1.0,
                y: f64::MAX,
            },
        ];
        assert_eq!(simpson(samples).ok(), Some(f64::MAX));
        let width = [-f64::MAX, 0.0, f64::MAX];
        let samples = width.map(|x| Sample {
            x,
            y: f64::MIN_POSITIVE,
        });
        assert!((simpson(samples).ok().unwrap() - 8.0).abs() < 1e-14);
    }

    #[test]
    fn interpolation_is_bounded_and_validates_all_samples() {
        let xs = [-f64::MAX, f64::MAX].map(V::Real);
        let ys = [-f64::MAX, f64::MAX].map(V::Real);
        let span = Span::default();
        assert_eq!(interpolate(&xs, &ys, 0.0, span).ok(), Some(0.0));
        assert_eq!(interpolate(&xs, &ys, f64::MAX, span).ok(), Some(f64::MAX));
        let out_of_order = [0.0, 1.0, 0.0].map(V::Real);
        assert!(matches!(
            interpolate(&out_of_order, &out_of_order, 0.0, span),
            Err(SolverError::Failure {
                tag: "badparams",
                ..
            })
        ));
    }
}
