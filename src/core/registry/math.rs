//! Mathematical primitive signatures and their catalogue entries.
use super::{Builtin, CoreOp};
use crate::types::{NominalId, Prim, Row, Type};

pub(crate) const MOMENTA_FIELDS: [&str; 9] = [
    "count", "mean", "variance", "sd", "min", "max", "q1", "median", "q3",
];

/// Runtime family and checked scalar signature are co-located with registry identity and arity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MathFamily {
    Elementary,
    Transcendental,
    NumberTheory,
    Polynomial,
    Numerical,
    Statistical,
    Probability,
    Random,
    Regression,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MathSignature {
    pub family: MathFamily,
    pub inputs: &'static [MathType],
    pub output: MathType,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MathType {
    N,
    Z,
    R,
    B,
    SeqN,
    SeqR,
    OptN,
    FnR,
    Options,
    SolverResult,
    CheckedReal,
    T,
    SeqT,
    QuotientT,
    SeqQuotientT,
    OptQuotientT,
    OptR,
    SeqQ,
    OptSeqR,
    OptSeqQuotientT,
    FrequencyT,
    QT,
    HistogramT,
    SummaryT,
    SeqOptR,
    SeqOptT,
    Distribution,
    DistResult,
    StatRealResult,
    Rng,
    RngResult,
    RngUintResult,
    RngReal,
    RngSeqResult,
    RngBootstrapResult,
    RngRealResult,
    RngDenseRealResult,
    DenseR,
    RegressionResult,
    InferInterval,
    InferTest,
    InferBootstrapResult,
    FnSeqR,
    SeqAny,
    SeqEq,
    RngGenericResult,
}

impl MathType {
    /// Instantiate the one homogeneous numeric parameter used by generic operations.
    pub fn instantiate(self, numeric: &Type) -> Option<Type> {
        let p = Type::Prim;
        let seq = |ty| Type::Seq(Box::new(ty));
        let optional = |ty| Type::Optional(Box::new(ty));
        let nominal = |name: &str| {
            Type::Nominal(NominalId {
                name: name.into(),
                id: crate::standard_errors::owner_id(name).expect("builtin nominal identity"),
            })
        };
        let checked = |ty| Type::Result(Box::new(ty), Box::new(nominal("staterr")));
        let pairing = |ty| Type::Tuple(vec![ty, nominal("rngstate")]);
        let quotient = || match numeric {
            Type::Prim(Prim::R) => Some(p(Prim::R)),
            Type::Prim(Prim::N | Prim::Z | Prim::D | Prim::Q) => Some(p(Prim::Q)),
            _ => None,
        };
        use MathType::*;
        Some(match self {
            N => p(Prim::N),
            Z => p(Prim::Z),
            R => p(Prim::R),
            B => p(Prim::B),
            SeqN => seq(p(Prim::N)),
            SeqR => seq(p(Prim::R)),
            OptN => Type::Optional(Box::new(p(Prim::N))),
            FnR => Type::Fun(Box::new(p(Prim::R)), Box::new(p(Prim::R))),
            Options => Type::Record(Row {
                fields: vec![("tol".into(), p(Prim::R)), ("max".into(), p(Prim::N))],
                tail: None,
            }),
            CheckedReal => Type::Result(Box::new(p(Prim::R)), Box::new(nominal("numerr"))),
            SolverResult => Type::Result(
                Box::new(p(Prim::R)),
                Box::new(Type::Nominal(NominalId {
                    name: "solvererr".into(),
                    id: crate::standard_errors::owner_id("solvererr")
                        .expect("standard solver error"),
                })),
            ),
            OptQuotientT => optional(quotient()?),
            OptR => optional(p(Prim::R)),
            SeqQ => seq(p(Prim::Q)),
            OptSeqR => optional(seq(p(Prim::R))),
            OptSeqQuotientT => optional(seq(quotient()?)),
            FrequencyT => seq(Type::Tuple(vec![numeric.clone(), p(Prim::N)])),
            QT => quotient()?,
            HistogramT => seq(Type::Tuple(vec![quotient()?, quotient()?, p(Prim::N)])),
            SummaryT => {
                let field = optional(quotient()?);
                Type::Record(Row {
                    fields: MOMENTA_FIELDS
                        .into_iter()
                        .zip([
                            p(Prim::N),
                            field.clone(),
                            field.clone(),
                            optional(p(Prim::R)),
                            field.clone(),
                            field.clone(),
                            field.clone(),
                            field.clone(),
                            field,
                        ])
                        .map(|(name, ty)| (name.to_owned(), ty))
                        .collect(),
                    tail: None,
                })
            }
            SeqOptR => seq(optional(p(Prim::R))),
            SeqOptT => seq(optional(numeric.clone())),
            DenseR => Type::dense_array(p(Prim::R)),
            Distribution => nominal("distribution"),
            DistResult => checked(nominal("distribution")),
            StatRealResult => checked(p(Prim::R)),
            Rng => nominal("rngstate"),
            RngResult => checked(nominal("rngstate")),
            RngUintResult => checked(pairing(p(Prim::N))),
            RngReal => pairing(p(Prim::R)),
            RngRealResult => checked(pairing(p(Prim::R))),
            RngDenseRealResult => checked(pairing(Type::dense_array(p(Prim::R)))),
            RngSeqResult => checked(pairing(seq(p(Prim::N)))),
            RngBootstrapResult => checked(pairing(seq(seq(p(Prim::N))))),
            InferInterval => checked(Type::Tuple(vec![p(Prim::R), p(Prim::R)])),
            InferBootstrapResult => checked(pairing(Type::Tuple(vec![p(Prim::R), p(Prim::R)]))),
            InferTest => checked(Type::Record(Row {
                fields: ["stat", "p", "df"]
                    .into_iter()
                    .map(|name| (name.to_owned(), p(Prim::R)))
                    .collect(),
                tail: None,
            })),
            FnSeqR => Type::Fun(Box::new(seq(p(Prim::R))), Box::new(p(Prim::R))),
            RegressionResult => checked(Type::Record(Row {
                fields: [
                    ("coef", Type::dense_array(p(Prim::R))),
                    ("fit", Type::dense_array(p(Prim::R))),
                    ("resid", Type::dense_array(p(Prim::R))),
                    ("rank", p(Prim::N)),
                    ("rss", p(Prim::R)),
                    ("r2", optional(p(Prim::R))),
                    ("df", p(Prim::N)),
                    ("se", optional(Type::dense_array(p(Prim::R)))),
                ]
                .into_iter()
                .map(|(name, ty)| (name.to_owned(), ty))
                .collect(),
                tail: None,
            })),
            T => numeric.clone(),
            SeqT | SeqAny | SeqEq => seq(numeric.clone()),
            RngGenericResult => checked(pairing(seq(numeric.clone()))),
            QuotientT | SeqQuotientT => {
                let domain = match numeric {
                    Type::Prim(Prim::R) => Prim::R,
                    Type::Prim(Prim::N | Prim::Z | Prim::D | Prim::Q) => Prim::Q,
                    _ => return None,
                };
                if self == SeqQuotientT {
                    seq(p(domain))
                } else {
                    p(domain)
                }
            }
        })
    }

    pub const fn fallible(self) -> bool {
        matches!(
            self,
            Self::SolverResult
                | Self::CheckedReal
                | Self::DistResult
                | Self::StatRealResult
                | Self::RngResult
                | Self::RngGenericResult
                | Self::RngUintResult
                | Self::RngSeqResult
                | Self::RngBootstrapResult
                | Self::RngRealResult
                | Self::RngDenseRealResult
                | Self::RegressionResult
                | Self::InferInterval
                | Self::InferTest
                | Self::InferBootstrapResult
        )
    }

    pub const fn domain_dependent(self) -> bool {
        matches!(
            self,
            Self::QT
                | Self::QuotientT
                | Self::SeqQuotientT
                | Self::OptQuotientT
                | Self::OptSeqQuotientT
                | Self::HistogramT
                | Self::SummaryT
        )
    }

    pub const fn numeric_parameter(self) -> bool {
        matches!(self, Self::T | Self::SeqT)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MathShape {
    Scalar,
    Sequence,
    Dense,
}

impl MathShape {
    pub fn wrap(self, ty: Type) -> Type {
        match self {
            Self::Scalar => ty,
            Self::Sequence => Type::Seq(Box::new(ty)),
            Self::Dense => Type::dense_array(ty),
        }
    }

    pub fn inner(self, ty: &Type) -> Option<&Type> {
        match (self, ty) {
            (Self::Scalar, t) => Some(t),
            (Self::Sequence, Type::Seq(elem)) => Some(elem.as_ref()),
            (Self::Dense, t) => t.array_element(),
            _ => None,
        }
    }

    pub fn of(ty: &Type) -> Self {
        if matches!(ty, Type::Seq(_)) {
            Self::Sequence
        } else if ty.array_element().is_some() {
            Self::Dense
        } else {
            Self::Scalar
        }
    }
}

macro_rules! with_math_catalog {
    ($emit:ident($($prefix:tt)*)) => {
        $emit! {
            $($prefix)*;
            MathFloor, "math.floor", Elementwise, Elementary, [T] -> Z;
            MathCeil, "math.ceil", Elementwise, Elementary, [T] -> Z;
            MathTrunc, "math.trunc", Elementwise, Elementary, [T] -> Z;
            MathRound, "math.round", Elementwise, Elementary, [T] -> Z;
            MathSign, "math.sign", Elementwise, Elementary, [T] -> Z;
            MathFrac, "math.frac", Elementwise, Elementary, [T] -> T;
            MathRecip, "math.recip", Elementwise, Elementary, [T] -> QuotientT;
            MathExp, "math.exp", Elementwise, Transcendental, [R] -> R;
            CheckedSqrt, "math.sqrt_checked", Scalar, Transcendental, [T] -> CheckedReal;
            CheckedLn, "math.ln_checked", Scalar, Transcendental, [R] -> CheckedReal;
            CheckedLog, "math.log_checked", Scalar, Transcendental, [R, R] -> CheckedReal;
            CheckedExp, "math.exp_checked", Scalar, Transcendental, [R] -> CheckedReal;
            MathExpm1, "math.expm1", Elementwise, Transcendental, [R] -> R;
            MathLn, "math.ln", Elementwise, Transcendental, [R] -> R;
            MathLog10, "math.log10", Elementwise, Transcendental, [R] -> R;
            MathLog1p, "math.log1p", Elementwise, Transcendental, [R] -> R;
            MathSin, "math.sin", Elementwise, Transcendental, [R] -> R;
            MathCos, "math.cos", Elementwise, Transcendental, [R] -> R;
            MathTan, "math.tan", Elementwise, Transcendental, [R] -> R;
            MathAsin, "math.asin", Elementwise, Transcendental, [R] -> R;
            MathAcos, "math.acos", Elementwise, Transcendental, [R] -> R;
            MathAtan, "math.atan", Elementwise, Transcendental, [R] -> R;
            MathSinh, "math.sinh", Elementwise, Transcendental, [R] -> R;
            MathCosh, "math.cosh", Elementwise, Transcendental, [R] -> R;
            MathTanh, "math.tanh", Elementwise, Transcendental, [R] -> R;
            MathAsinh, "math.asinh", Elementwise, Transcendental, [R] -> R;
            MathAcosh, "math.acosh", Elementwise, Transcendental, [R] -> R;
            MathAtanh, "math.atanh", Elementwise, Transcendental, [R] -> R;
            MathRad, "math.rad", Elementwise, Transcendental, [R] -> R;
            MathDeg, "math.deg", Elementwise, Transcendental, [R] -> R;
            MathGamma, "math.gamma", Elementwise, Transcendental, [R] -> R;
            MathLgamma, "math.lgamma", Elementwise, Transcendental, [R] -> R;
            MathErf, "math.erf", Elementwise, Transcendental, [R] -> R;
            MathErfc, "math.erfc", Elementwise, Transcendental, [R] -> R;
            MathLog, "math.log", Elementwise, Transcendental, [R, R] -> R;
            MathPow, "math.pow", Elementwise, Transcendental, [R, R] -> R;
            MathHypot, "math.hypot", Elementwise, Transcendental, [R, R] -> R;
            MathAtan2, "math.atan2", Elementwise, Transcendental, [R, R] -> R;
            MathBeta, "math.beta", Elementwise, Transcendental, [R, R] -> R;
            MathRoot, "math.root", Elementwise, Transcendental, [N, R] -> R;
            MathPi, "math.pi", Scalar, Transcendental, [] -> R;
            MathE, "math.e", Scalar, Transcendental, [] -> R;
            MathTau, "math.tau", Scalar, Transcendental, [] -> R;
            MathGcd, "math.gcd", Elementwise, NumberTheory, [Z, Z] -> N;
            MathLcm, "math.lcm", Elementwise, NumberTheory, [Z, Z] -> N;
            MathFact, "math.fact", Elementwise, NumberTheory, [N] -> N;
            MathIsqrt, "math.isqrt", Elementwise, NumberTheory, [N] -> N;
            MathFib, "math.fib", Elementwise, NumberTheory, [N] -> N;
            MathChoose, "math.choose", Elementwise, NumberTheory, [N, N] -> N;
            MathPerm, "math.perm", Elementwise, NumberTheory, [N, N] -> N;
            MathModPow, "math.modpow", Scalar, NumberTheory, [N, N, N] -> N;
            MathPrime, "math.prime", Elementwise, NumberTheory, [N] -> B;
            MathFactor, "math.factor", Collection, NumberTheory, [N] -> SeqN;
            MathDivisors, "math.divisors", Collection, NumberTheory, [N] -> SeqN;
            PolyEval, "poly.eval", Collection, Polynomial, [SeqT, T] -> T;
            PolyAdd, "poly.add", Collection, Polynomial, [SeqT, SeqT] -> SeqT;
            PolySub, "poly.sub", Collection, Polynomial, [SeqT, SeqT] -> SeqT;
            PolyMul, "poly.mul", Collection, Polynomial, [SeqT, SeqT] -> SeqT;
            PolyDeriv, "poly.deriv", Collection, Polynomial, [SeqT] -> SeqT;
            PolyInteg, "poly.integ", Collection, Polynomial, [SeqT] -> SeqQuotientT;
            PolyDegree, "poly.degree", Collection, Polynomial, [SeqT] -> OptN;
            NumBisect, "num.bisect", Scalar, Numerical, [FnR, R, R, Options] -> SolverResult;
            NumNewton, "num.newton", Scalar, Numerical, [FnR, FnR, R, Options] -> SolverResult;
            NumIntegrate, "num.integrate", Scalar, Numerical, [FnR, R, R, Options] -> SolverResult;
            NumInterp, "num.interp", Scalar, Numerical, [SeqR, SeqR, R] -> SolverResult;
            NumDiff, "num.diff", Scalar, Numerical, [FnR, R, R] -> SolverResult;
            StatMedian, "stat.median", Scalar, Statistical, [SeqT] -> OptQuotientT;
            StatVar, "stat.var", Scalar, Statistical, [SeqT] -> OptQuotientT;
            StatVars, "stat.vars", Scalar, Statistical, [SeqT] -> OptQuotientT;
            StatMad, "stat.mad", Scalar, Statistical, [SeqT] -> OptQuotientT;
            StatIqr, "stat.iqr", Scalar, Statistical, [SeqT] -> OptQuotientT;
            StatSds, "stat.sds", Scalar, Statistical, [SeqT] -> OptR;
            StatSkew, "stat.skew", Scalar, Statistical, [SeqT] -> OptR;
            StatKurt, "stat.kurt", Scalar, Statistical, [SeqT] -> OptR;
            StatMode, "stat.mode", Scalar, Statistical, [SeqEq] -> SeqT;
            StatCummin, "stat.cummin", Scalar, Statistical, [SeqT] -> SeqT;
            StatCummax, "stat.cummax", Scalar, Statistical, [SeqT] -> SeqT;
            StatRank, "stat.rank", Scalar, Statistical, [SeqT] -> SeqQ;
            StatCumsum, "stat.cumsum", Scalar, Statistical, [SeqT] -> SeqQuotientT;
            StatCummean, "stat.cummean", Scalar, Statistical, [SeqT] -> SeqQuotientT;
            StatCumvar, "stat.cumvar", Scalar, Statistical, [SeqT] -> SeqQuotientT;
            StatCenter, "stat.center", Scalar, Statistical, [SeqT] -> SeqQuotientT;
            StatScale, "stat.scale", Scalar, Statistical, [SeqT] -> OptSeqR;
            StatStandardize, "stat.standardize", Scalar, Statistical, [SeqT] -> OptSeqR;
            StatNormalize, "stat.normalize", Scalar, Statistical, [SeqT] -> OptSeqQuotientT;
            StatFreq, "stat.freq", Scalar, Statistical, [SeqEq] -> FrequencyT;
            StatMean, "stat.mean", Scalar, Statistical, [SeqT] -> OptQuotientT;
            StatDescribe, "stat.describe", Scalar, Statistical, [SeqT] -> SummaryT;
            StatSd, "stat.sd", Scalar, Statistical, [SeqT] -> OptR;
            StatQuantile, "stat.quantile", Scalar, Statistical, [QT,SeqT] -> OptQuotientT;
            StatPercentile, "stat.percentile", Scalar, Statistical, [QT,SeqT] -> OptQuotientT;
            StatCov, "stat.cov", Scalar, Statistical, [SeqT,SeqT] -> OptQuotientT;
            StatCovs, "stat.covs", Scalar, Statistical, [SeqT,SeqT] -> OptQuotientT;
            StatCor, "stat.cor", Scalar, Statistical, [SeqT,SeqT] -> OptR;
            StatSpearman, "stat.spearman", Scalar, Statistical, [SeqT,SeqT] -> OptR;
            StatWmean, "stat.wmean", Scalar, Statistical, [SeqT,SeqT] -> OptQuotientT;
            StatWvar, "stat.wvar", Scalar, Statistical, [SeqT,SeqT] -> OptQuotientT;
            StatWquantile, "stat.wquantile", Scalar, Statistical, [QT,SeqT,SeqT] -> OptQuotientT;
            StatHistogram, "stat.histogram", Scalar, Statistical, [N,SeqT] -> HistogramT;
            StatRollsum, "stat.rollsum", Scalar, Statistical, [N,SeqT] -> SeqQuotientT;
            StatRollmean, "stat.rollmean", Scalar, Statistical, [N,SeqT] -> SeqQuotientT;
            StatRollvar, "stat.rollvar", Scalar, Statistical, [N,SeqT] -> SeqQuotientT;
            StatRollmin, "stat.rollmin", Scalar, Statistical, [N,SeqT] -> SeqT;
            StatRollmax, "stat.rollmax", Scalar, Statistical, [N,SeqT] -> SeqT;
            StatRollcor, "stat.rollcor", Scalar, Statistical, [N,SeqT,SeqT] -> SeqOptR;
            StatLag, "stat.lag", Scalar, Statistical, [N,SeqT] -> SeqOptT;
            StatLead, "stat.lead", Scalar, Statistical, [N,SeqT] -> SeqOptT;
            StatDiff, "stat.diff", Scalar, Statistical, [N,SeqT] -> SeqQuotientT;
            StatAutocov, "stat.autocov", Scalar, Statistical, [N,SeqT] -> OptQuotientT;
            StatAutocor, "stat.autocor", Scalar, Statistical, [N,SeqT] -> OptR;
            StatEwma, "stat.ewma", Scalar, Statistical, [QT,SeqT] -> SeqQuotientT;
            DistNormal, "dist.normal", Scalar, Probability, [R,R] -> DistResult;
            DistUniform, "dist.uniform", Scalar, Probability, [R,R] -> DistResult;
            DistDuniform, "dist.duniform", Scalar, Probability, [Z,Z] -> DistResult;
            DistExponential, "dist.exponential", Scalar, Probability, [R] -> DistResult;
            DistGamma, "dist.gamma", Scalar, Probability, [R,R] -> DistResult;
            DistBeta, "dist.beta", Scalar, Probability, [R,R] -> DistResult;
            DistT, "dist.t", Scalar, Probability, [R] -> DistResult;
            DistChisq, "dist.chisq", Scalar, Probability, [R] -> DistResult;
            DistF, "dist.f", Scalar, Probability, [R,R] -> DistResult;
            DistBernoulli, "dist.bernoulli", Scalar, Probability, [R] -> DistResult;
            DistBinomial, "dist.binomial", Scalar, Probability, [N,R] -> DistResult;
            DistPoisson, "dist.poisson", Scalar, Probability, [R] -> DistResult;
            DistGeometric, "dist.geometric", Scalar, Probability, [R] -> DistResult;
            DistPdf, "dist.pdf", Scalar, Probability, [Distribution,R] -> StatRealResult;
            DistCdf, "dist.cdf", Scalar, Probability, [Distribution,R] -> StatRealResult;
            DistSf, "dist.sf", Scalar, Probability, [Distribution,R] -> StatRealResult;
            DistQuantile, "dist.quantile", Scalar, Probability, [Distribution,R] -> StatRealResult;
            DistMean, "dist.mean", Scalar, Probability, [Distribution] -> StatRealResult;
            DistVar, "dist.var", Scalar, Probability, [Distribution] -> StatRealResult;
            RngSeed, "rng.seed", Scalar, Random, [N] -> RngResult;
            RngDerive, "rng.derive", Scalar, Random, [Rng,N] -> RngResult;
            RngUint, "rng.uint", Scalar, Random, [Rng,N] -> RngUintResult;
            RngReal, "rng.real", Scalar, Random, [Rng] -> RngReal;
            RngPerm, "rng.perm", Scalar, Random, [Rng,N] -> RngSeqResult;
            RngIndices, "rng.indices", Scalar, Random, [Rng,N,N,B] -> RngSeqResult;
            RngBootstrap, "rng.bootstrap", Scalar, Random, [Rng,N,N,N] -> RngBootstrapResult;
            RngSample, "rng.sample", Scalar, Random, [Rng,Distribution] -> RngRealResult;
            RngSamples, "rng.samples", Collection, Random, [Rng,Distribution,SeqN] -> RngDenseRealResult;
            RngShuffle, "rng.shuffle", Scalar, Random, [Rng,SeqAny] -> RngGenericResult;
            RngPick, "rng.pick", Scalar, Random, [Rng,N,B,SeqAny] -> RngGenericResult;
            RegOls, "reg.ols", Scalar, Regression, [DenseR,DenseR,R] -> RegressionResult;
            RegOlsWith, "reg.olswith", Scalar, Regression, [R,DenseR,DenseR] -> RegressionResult;
            RegWls, "reg.wls", Scalar, Regression, [DenseR,DenseR,DenseR,R] -> RegressionResult;
            RegSimple, "reg.simple", Scalar, Regression, [DenseR,DenseR,R] -> RegressionResult;
            RegMultiple, "reg.multiple", Scalar, Regression, [DenseR,DenseR,R] -> RegressionResult;
            InferMeanci, "infer.meanci", Scalar, Regression, [SeqR,R] -> InferInterval;
            InferMeanciWith, "infer.meanciwith", Scalar, Regression, [R,SeqR] -> InferInterval;
            InferTtest, "infer.ttest", Scalar, Regression, [SeqR,R,Z] -> InferTest;
            InferWelch, "infer.welch", Scalar, Regression, [SeqR,SeqR,Z] -> InferTest;
            InferPaired, "infer.paired", Scalar, Regression, [SeqR,SeqR,Z] -> InferTest;
            InferChisq, "infer.chisq", Scalar, Regression, [SeqR,SeqR] -> InferTest;
            InferCorr, "infer.corr", Scalar, Regression, [SeqR,SeqR,Z] -> InferTest;
            InferBootstrap, "infer.bootstrap", Scalar, Regression, [Rng,N,R,FnSeqR,SeqR] -> InferBootstrapResult;
        }
    };
}

macro_rules! math_metadata {
    ($actual:expr;
     $($op:ident, $name:literal, $shape:expr, $family:ident,
        [$($input:ident),*] -> $output:ident;)*) => {
        match $actual {
            $(CoreOp::$op => Some(MathSignature {
                family: MathFamily::$family,
                inputs: &[$(MathType::$input),*],
                output: MathType::$output,
            }),)*
            _ => None,
        }
    };
}

impl Builtin {
    pub(crate) fn distribution_grid(&self) -> bool {
        matches!(
            self.op,
            Some(CoreOp::DistPdf | CoreOp::DistCdf | CoreOp::DistSf | CoreOp::DistQuantile)
        )
    }

    /// One checked outcome around the whole grid, not a grid of outcomes.
    pub(crate) fn distribution_output(&self, shape: MathShape) -> Option<Type> {
        if !self.distribution_grid() {
            return None;
        }
        let Type::Result(value, error) =
            MathType::StatRealResult.instantiate(&Type::Prim(Prim::R))?
        else {
            return None;
        };
        Some(Type::Result(Box::new(shape.wrap(*value)), error))
    }

    /// Statistica accepts a homogeneous sequence or rank-one dense series.
    /// Rank is dynamic; the adapter checks it before reading any cells.
    pub(crate) fn statistical_series(&self, param: MathType) -> bool {
        matches!(param, MathType::SeqT | MathType::SeqEq)
            && self.statistica_family() == Some(MathFamily::Statistical)
    }

    /// These catalogued kernels evaluate values without invoking a callback.
    pub(crate) fn callback_free_math(&self) -> bool {
        self.math_signature().is_some_and(|signature| {
            matches!(
                signature.family,
                MathFamily::Elementary
                    | MathFamily::Transcendental
                    | MathFamily::NumberTheory
                    | MathFamily::Polynomial
                    | MathFamily::Statistical
                    | MathFamily::Probability
                    | MathFamily::Random
                    | MathFamily::Regression
            ) && !signature
                .inputs
                .iter()
                .any(|input| matches!(input, MathType::FnR | MathType::FnSeqR))
        })
    }

    pub(crate) fn polynomial(&self) -> bool {
        self.math_signature()
            .is_some_and(|signature| signature.family == MathFamily::Polynomial)
    }

    pub(crate) fn mathematical_series(&self, param: MathType) -> bool {
        self.statistical_series(param) || (param == MathType::SeqT && self.polynomial())
    }

    /// The polynomial coefficient carrier is not a lift axis. Only the
    /// point argument of poly.eval determines its result carrier.
    pub(super) fn polynomial_operands<'a>(
        &self,
        inputs: &[&'a Type],
    ) -> Result<(MathShape, Vec<&'a Type>), &'static str> {
        let signature = self
            .math_signature()
            .ok_or("missing polynomial signature")?;
        let coefficient = |ty| match MathShape::of(ty) {
            MathShape::Scalar if !matches!(ty, Type::Var(_)) => {
                Err("polynomial coefficients require a strict sequence or dense vector")
            }
            MathShape::Scalar => Ok(MathShape::Sequence),
            shape => Ok(shape),
        };
        for (&actual, param) in inputs.iter().zip(signature.inputs) {
            if *param == MathType::SeqT {
                coefficient(actual)?;
            }
        }
        match (self.op, inputs) {
            (Some(CoreOp::PolyEval), [coefficients, points]) => {
                let carrier = MathShape::of(points);
                let point = carrier
                    .inner(points)
                    .ok_or("invalid polynomial point carrier")?;
                if MathShape::of(point) != MathShape::Scalar {
                    return Err("polynomial point collections must have scalar elements");
                }
                Ok((carrier, vec![*coefficients, point]))
            }
            (Some(CoreOp::PolyDegree), [_]) => Ok((MathShape::Scalar, inputs.to_vec())),
            (Some(CoreOp::PolyDeriv | CoreOp::PolyInteg), [coefficients]) => {
                Ok((coefficient(coefficients)?, inputs.to_vec()))
            }
            (Some(CoreOp::PolyAdd | CoreOp::PolySub | CoreOp::PolyMul), [left, right]) => {
                let shape = coefficient(left)?;
                if shape != coefficient(right)? {
                    return Err(
                        "polynomial coefficient operands cannot mix sequences and dense vectors",
                    );
                }
                Ok((shape, inputs.to_vec()))
            }
            _ => Err("invalid polynomial operand width"),
        }
    }

    /// Interpret unchanged scalar/sequence Mathesis signatures against the
    /// checked output carrier. In particular, don't nest a dense array around
    /// the historical sequence result template of a coefficient operation.
    pub(crate) fn math_output(&self, shape: MathShape, numeric: &Type) -> Option<Type> {
        if let Some(output) = self.distribution_output(shape) {
            return Some(output);
        }
        let output = self.math_signature()?.output.instantiate(numeric)?;
        if self.polynomial() && self.op != Some(CoreOp::PolyEval) {
            return match (shape, output) {
                (MathShape::Dense, Type::Seq(item)) => Some(Type::dense_array(*item)),
                (_, ty) => Some(ty),
            };
        }
        Some(shape.wrap(output))
    }

    pub(crate) fn statistica_family(&self) -> Option<MathFamily> {
        let family = self.math_signature()?.family;
        matches!(
            family,
            MathFamily::Statistical
                | MathFamily::Probability
                | MathFamily::Random
                | MathFamily::Regression
        )
        .then_some(family)
    }

    pub(crate) fn math_signature(&self) -> Option<MathSignature> {
        // Keep the historically assigned operation, rule and migration alias
        // in the main registry; inference and admission share the standard
        // numerical lifting contract.
        if self.op == Some(CoreOp::Sqrt) {
            return Some(MathSignature {
                family: MathFamily::Elementary,
                inputs: &[MathType::T],
                output: MathType::R,
            });
        }
        with_math_catalog!(math_metadata(self.op?))
    }
}
