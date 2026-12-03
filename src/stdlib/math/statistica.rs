//! Checked adapters for statistical, probability and deterministic sampling kernels.
use super::{probability, random, regression, statistical};
use crate::builtins::{for_operation, MathFamily};
use crate::hir_eval::resources::{MemoryReservation, SharedValues};
use crate::hir_eval::{
    as_seq, effects, error, exact_i128, invariant, resources, succeeded, wide, CoreOp, Domain,
    Eval, Rc, Span, ToPrimitive, Type, VariantValue, R, V,
};
use crate::resolve::SymbolId;

mod bulk;

pub(in crate::hir_eval) fn apply(
    op: CoreOp,
    args: &[V],
    inputs: &[Type],
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    match for_operation(op).and_then(|spec| spec.statistica_family()) {
        Some(MathFamily::Statistical) => statistics_call(op, args, inputs, output, eval, span),
        Some(MathFamily::Probability) => distribution_call(op, args, eval, span),
        Some(MathFamily::Random) => random_call(op, args, eval, span),
        Some(MathFamily::Regression) => regression::apply(op, args, eval, span),
        _ => Err(invariant(span, "unknown checked statistical operation")),
    }
}

fn statistics_call(
    op: CoreOp,
    args: &[V],
    inputs: &[Type],
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    // The common statistical kernels are representation-independent. Keep
    // one ownership boundary for boxed logical cells while using them.
    if !inputs.iter().any(|ty| ty.array_element().is_some()) {
        return statistical::apply(op, args, inputs, output, eval, span);
    }
    for (arg, operand) in args.iter().zip(inputs) {
        if operand.array_element().is_some() {
            let V::Dense(array) = arg else {
                return Err(invariant(
                    span,
                    "checked statistical operand must be a dense array",
                ));
            };
            if array.shape().len() != 1 {
                return Err(error(
                    span,
                    "statistical series requires a rank-one dense array",
                ));
            }
        }
    }
    let mut adapted = args.to_vec();
    let mut types = inputs.to_vec();
    for (arg, ty) in adapted.iter_mut().zip(&mut types) {
        if let Some(elem) = ty.array_element().cloned() {
            let V::Dense(array) = arg else {
                unreachable!("checked above")
            };
            let len = array.len();
            eval.charge_work(len, span)?;
            *arg = V::Sequence(SharedValues::try_collect(len, span, array.iter().map(Ok))?);
            *ty = Type::Seq(Box::new(elem));
        }
    }
    statistical::apply(op, &adapted, &types, output, eval, span)
}

pub(super) fn success(value: V) -> V {
    succeeded(value)
}

pub(super) fn failure(tag: &str, detail: impl Into<String>, eval: &Eval<'_>, span: Span) -> R<V> {
    let payload = effects::variant(eval.p, "staterr", tag, vec![], span)?;
    Ok(effects::failure(payload, span, Some(detail.into())))
}

const STATE: SymbolId = SymbolId(usize::MAX - 40);
const DISTRIBUTION: SymbolId = SymbolId(usize::MAX - 41);

fn opaque(constructor: SymbolId, name: &'static str, fields: SharedValues<V>) -> V {
    V::Variant(Rc::new(VariantValue {
        constructor,
        name: name.into(),
        // Opaque distribution parameters and random-state words are scalars.
        depth: 1,
        fields,
    }))
}

fn natural(n: u64) -> V {
    exact_i128(i128::from(n), Domain::Natural)
}

fn uint(v: &V) -> Option<u64> {
    wide::ratio(v).ok()?.to_integer().to_u64()
}

fn integer(v: &V) -> Option<i64> {
    wide::ratio(v).ok()?.to_integer().to_i64()
}

fn real(v: &V, span: Span) -> R<f64> {
    if let V::Real(x) = v {
        return Ok(*x);
    }
    Err(invariant(
        span,
        "statistical operation needs a checked real argument",
    ))
}

pub(super) fn make_state(state: random::State, span: Span) -> R<V> {
    Ok(opaque(
        STATE,
        "rngstate",
        SharedValues::try_collect(
            2,
            span,
            [Ok(natural(random::VERSION)), Ok(natural(state.word()))],
        )?,
    ))
}

pub(super) fn state(v: &V, span: Span) -> R<random::State> {
    if let V::Variant(value) = v {
        if value.constructor == STATE {
            if let [version, word] = value.fields.as_ref() {
                if let Some(word) = uint(word).filter(|_| uint(version) == Some(random::VERSION)) {
                    return Ok(random::State::from_seed(word));
                }
            }
        }
    }
    Err(invariant(span, "invalid checked RNG state"))
}

fn probability_failure(cause: probability::ProbabilityError, eval: &Eval<'_>, span: Span) -> R<V> {
    use probability::ProbabilityError::*;
    let (tag, message) = match cause {
        WorkLimit => return Err(error(span, "prototype execution limit exhausted")),
        Cancelled => return Err(error(span, "execution cancelled")),
        IterationLimit => return Err(error(span, "runtime numeric iteration limit exceeded")),
        BadParams => ("badparams", "invalid distribution parameters"),
        BadProbability => ("badparams", "probability must be in [0,1]"),
        OutOfRange => (
            "range",
            "distribution result is outside the finite supported range",
        ),
        NonFinite => ("nonfinite", "distribution result is not a finite real"),
        NoConvergence => (
            "noconverge",
            "bounded probability calculation did not converge",
        ),
        Undefined => (
            "undefined",
            "distribution result is undefined at these parameters",
        ),
    };
    failure(tag, message, eval, span)
}

fn decode_distribution(op: CoreOp, args: &[V], span: Span) -> R<Option<probability::Distribution>> {
    use probability::Distribution::*;
    let r = |i: usize| real(&args[i], span);
    Ok(Some(match op {
        CoreOp::DistNormal => Normal {
            mean: r(0)?,
            sd: r(1)?,
        },
        CoreOp::DistUniform => Uniform {
            lo: r(0)?,
            hi: r(1)?,
        },
        CoreOp::DistDuniform => {
            let (Some(lo), Some(hi)) = (integer(&args[0]), integer(&args[1])) else {
                return Ok(None);
            };
            UniformDiscrete { lo, hi }
        }
        CoreOp::DistExponential => Exponential { rate: r(0)? },
        CoreOp::DistGamma => Gamma {
            shape: r(0)?,
            scale: r(1)?,
        },
        CoreOp::DistBeta => Beta {
            alpha: r(0)?,
            beta: r(1)?,
        },
        CoreOp::DistT => StudentT { df: r(0)? },
        CoreOp::DistChisq => ChiSquare { df: r(0)? },
        CoreOp::DistF => F {
            df1: r(0)?,
            df2: r(1)?,
        },
        CoreOp::DistBernoulli => Bernoulli { p: r(0)? },
        CoreOp::DistBinomial => {
            let Some(n) = uint(&args[0]) else {
                return Ok(None);
            };
            Binomial { n, p: r(1)? }
        }
        CoreOp::DistPoisson => Poisson { rate: r(0)? },
        CoreOp::DistGeometric => Geometric { p: r(0)? },
        _ => return Err(invariant(span, "invalid checked distribution constructor")),
    }))
}

const DIST_CONSTRUCTORS: &[CoreOp] = &[
    CoreOp::DistNormal,
    CoreOp::DistUniform,
    CoreOp::DistDuniform,
    CoreOp::DistExponential,
    CoreOp::DistGamma,
    CoreOp::DistBeta,
    CoreOp::DistT,
    CoreOp::DistChisq,
    CoreOp::DistF,
    CoreOp::DistBernoulli,
    CoreOp::DistBinomial,
    CoreOp::DistPoisson,
    CoreOp::DistGeometric,
];

fn distribution(v: &V, span: Span) -> R<probability::Distribution> {
    if let V::Variant(value) = v {
        if value.constructor == DISTRIBUTION {
            if let [index, args @ ..] = value.fields.as_ref() {
                if let Some(op) =
                    uint(index).and_then(|index| DIST_CONSTRUCTORS.get(index as usize))
                {
                    if let Some(distribution) = decode_distribution(*op, args, span)? {
                        return Ok(distribution);
                    }
                }
            }
        }
    }
    Err(invariant(span, "invalid checked distribution"))
}

fn distribution_call(op: CoreOp, args: &[V], eval: &mut Eval<'_>, span: Span) -> R<V> {
    if let Some(index) = DIST_CONSTRUCTORS.iter().position(|item| *item == op) {
        let Some(dist) = decode_distribution(op, args, span)? else {
            return failure(
                "range",
                "distribution integer parameter is outside supported range",
                eval,
                span,
            );
        };
        return match dist.validate() {
            Ok(_) => {
                let fields = SharedValues::try_collect(
                    args.len() + 1,
                    span,
                    std::iter::once(natural(index as u64))
                        .chain(args.iter().cloned())
                        .map(Ok),
                )?;
                Ok(success(opaque(DISTRIBUTION, "distribution", fields)))
            }
            Err(cause) => probability_failure(cause, eval, span),
        };
    }
    let dist = distribution(&args[0], span)?;
    if let Some(points @ (V::Sequence(_) | V::Dense(_))) = args.get(1) {
        return bulk::evaluate(op, dist, points, eval, span);
    }
    let mut work = probability::Work::new(&eval.fuel, resources::limits().max_numeric_iterations);
    let value = match op {
        CoreOp::DistPdf => dist.pdf(real(&args[1], span)?),
        CoreOp::DistCdf => dist.cdf(real(&args[1], span)?, &mut work),
        CoreOp::DistSf => dist.survival(real(&args[1], span)?, &mut work),
        CoreOp::DistQuantile => dist.quantile(real(&args[1], span)?, &mut work),
        CoreOp::DistMean => dist.mean(),
        CoreOp::DistVar => dist.variance(),
        _ => return Err(invariant(span, "invalid checked distribution operation")),
    };
    match value {
        Ok(x) if x.is_finite() => Ok(success(V::Real(x))),
        Ok(_) => probability_failure(probability::ProbabilityError::NonFinite, eval, span),
        Err(cause) => probability_failure(cause, eval, span),
    }
}

fn pair(value: V, state: random::State, span: Span) -> R<V> {
    SharedValues::try_collect(2, span, [Ok(value), make_state(state, span)]).map(V::Tuple)
}

fn sample_failure(cause: random::RandomError, eval: &Eval<'_>, span: Span) -> R<V> {
    use random::RandomError::*;
    match cause {
        EmptyPopulation | SampleTooLarge => failure(
            "badparams",
            "invalid sampling population or cardinality",
            eval,
            span,
        ),
        Budget | Allocation => Err(error(span, "random sampling exceeded host resources")),
    }
}

fn random_call(op: CoreOp, args: &[V], eval: &mut Eval<'_>, span: Span) -> R<V> {
    let rng = |n| uint(&args[n]);
    let count = |n| rng(n).and_then(|n| usize::try_from(n).ok());
    let bad_range = |eval: &Eval<'_>| {
        failure(
            "range",
            "random argument exceeds supported integer range",
            eval,
            span,
        )
    };
    if op == CoreOp::RngSeed {
        return rng(0).map_or_else(
            || bad_range(eval),
            |seed| make_state(random::State::from_seed(seed), span).map(success),
        );
    }
    let start = state(&args[0], span)?;
    if op == CoreOp::RngDerive {
        return rng(1).map_or_else(
            || bad_range(eval),
            |stream| make_state(start.derive(stream), span).map(success),
        );
    }
    if op == CoreOp::RngReal {
        let (next, x) = start.real();
        return pair(V::Real(x), next, span);
    }
    if op == CoreOp::RngSamples {
        let distribution = distribution(&args[1], span)?;
        return bulk::sample(start, distribution, &args[2], eval, span);
    }
    if op == CoreOp::RngSample {
        let distribution = distribution(&args[1], span)?;
        let (next, p) = start.open_real();
        let mut work =
            probability::Work::new(&eval.fuel, resources::limits().max_numeric_iterations);
        return match distribution.quantile(p, &mut work) {
            Ok(x) if x.is_finite() => pair(V::Real(x), next, span).map(success),
            Ok(_) => probability_failure(probability::ProbabilityError::NonFinite, eval, span),
            Err(cause) => probability_failure(cause, eval, span),
        };
    }
    // Check output cardinality and reserve space before sampling, including
    // cases such as a singleton population which consume no random words.
    let limits = resources::limits();
    let sequence_input =
        |index: usize| as_seq(&args[index]).map_err(|reason| invariant(span, reason));
    let count_outputs = match op {
        CoreOp::RngUint => Some(0),
        CoreOp::RngPerm => {
            let Some(len) = count(1) else {
                return bad_range(eval);
            };
            Some(len)
        }
        CoreOp::RngIndices => {
            let (Some(population), Some(draws), V::Bool(replace)) = (rng(1), count(2), &args[3])
            else {
                return bad_range(eval);
            };
            if draws > 0 && population == 0 || !replace && draws as u128 > u128::from(population) {
                return sample_failure(random::RandomError::SampleTooLarge, eval, span);
            }
            Some(draws)
        }
        CoreOp::RngBootstrap => {
            let (Some(population), Some(draws), Some(reps)) = (rng(1), count(2), count(3)) else {
                return bad_range(eval);
            };
            if population == 0 && draws != 0 && reps != 0 {
                return sample_failure(random::RandomError::EmptyPopulation, eval, span);
            }
            draws
                .checked_mul(reps)
                .and_then(|cells| cells.checked_add(reps))
        }
        CoreOp::RngShuffle => Some(sequence_input(1)?.len()),
        CoreOp::RngPick => {
            let (Some(draws), V::Bool(replace)) = (count(1), &args[2]) else {
                return bad_range(eval);
            };
            let population = sequence_input(3)?.len();
            if (draws != 0 && population == 0) || (!replace && draws > population) {
                return sample_failure(random::RandomError::SampleTooLarge, eval, span);
            }
            Some(draws)
        }
        _ => return Err(invariant(span, "invalid checked RNG operation")),
    };
    let Some(cells) = count_outputs.filter(|&n| n <= limits.max_elements) else {
        return Err(error(
            span,
            "random sampling exceeded host collection limits",
        ));
    };
    let mut output =
        resources::reserve_for::<[V; 2]>(cells).map_err(|reason| error(span, reason))?;
    eval.charge_work(cells, span)?;
    let mut sampler = random::Sampler::new(
        start,
        random::Limits {
            max_words: eval.fuel.remaining().min(limits.max_numeric_iterations),
            max_elements: limits.max_elements,
            max_bytes: resources::available_memory(),
        },
    );
    let results = match op {
        CoreOp::RngUint => {
            let Some(population) = rng(1) else {
                return bad_range(eval);
            };
            sampler.index(population).map(|index| Ok(natural(index)))
        }
        CoreOp::RngPerm => {
            let Some(len) = count(1) else {
                return bad_range(eval);
            };
            sampler
                .permutation(len)
                .map(|items| sequence(items.into_iter().map(natural), &mut output, span))
        }
        CoreOp::RngIndices => {
            let (Some(population), Some(draws), V::Bool(replace)) = (rng(1), count(2), &args[3])
            else {
                return bad_range(eval);
            };
            sampler
                .sample_indices(population, draws, *replace)
                .map(|items| sequence(items.into_iter().map(natural), &mut output, span))
        }
        CoreOp::RngBootstrap => {
            let (Some(population), Some(draws), Some(reps)) = (rng(1), count(2), count(3)) else {
                return bad_range(eval);
            };
            sampler
                .bootstrap_indices(population, draws, reps)
                .map(|samples| -> R<V> {
                    let count = samples.len();
                    let lease = output
                        .split_for::<V>(count)
                        .map_err(|why| error(span, why))?;
                    SharedValues::try_build_with_slots(
                        count,
                        samples.into_iter().map(|items| {
                            sequence(items.into_iter().map(natural), &mut output, span)
                        }),
                        lease,
                        |why| error(span, why),
                    )
                    .map(V::Sequence)
                })
        }
        CoreOp::RngShuffle => sampler.shuffle(sequence_input(1)?).map(|items| {
            let lease = output
                .split_for::<V>(items.capacity())
                .map_err(|why| error(span, why))?;
            Ok(V::Sequence(SharedValues::adopt_slots(items, lease)))
        }),
        CoreOp::RngPick => {
            let Some(draws) = count(1) else {
                return bad_range(eval);
            };
            let V::Bool(replace) = args[2] else {
                return Err(invariant(span, "expected checked replacement flag"));
            };
            let population = sequence_input(3)?;
            sampler
                .sample_indices(population.len() as u64, draws, replace)
                .map(|items| {
                    sequence(
                        items
                            .into_iter()
                            .map(|i| population[i as usize - 1].clone()),
                        &mut output,
                        span,
                    )
                })
        }
        _ => return Err(invariant(span, "invalid checked RNG operation")),
    };
    eval.charge_work(sampler.words_used(), span)?;
    match results {
        Ok(value) => {
            // Temporary allowance still covers generation and conversion.
            // Only the checked slot partitions follow their backing values.
            drop(output);
            pair(value?, sampler.state(), span).map(success)
        }
        Err(cause) => sample_failure(cause, eval, span),
    }
}
fn sequence(
    values: impl ExactSizeIterator<Item = V>,
    output: &mut MemoryReservation,
    span: Span,
) -> R<V> {
    let len = values.len();
    let lease = output.split_for::<V>(len).map_err(|why| error(span, why))?;
    SharedValues::try_build_with_slots(len, values.map(Ok), lease, |why| error(span, why))
        .map(V::Sequence)
}
