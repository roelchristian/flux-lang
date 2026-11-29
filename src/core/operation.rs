//! Checked primitive identities shared by the registry, HIR and runtime.
use crate::types::Type;

#[repr(usize)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CoreOp {
    Add,
    Sub,
    Mul,
    Div,
    Quotient,
    Remainder,
    Pow,
    Negate,
    Abs,
    Equal,
    NotEqual,
    EqualWhole,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Not,
    Range,
    Sum,
    Product,
    Count,
    TableRows,
    TableFrom,
    Rows,
    Filter,
    Group,
    Aggregate,
    Extend,
    SortAsc,
    SortDesc,
    Concat,
    Distinct,
    Lookup,
    Zip,
    Cartesian,
    Take,
    Drop,
    Slice,
    Reverse,
    Flatten,
    Transpose,
    Variance,
    Percentile,
    Min,
    Max,
    All,
    Any,
    Fold,
    Reduce,
    Scan,
    CsvRead,
    CsvWrite,
    CsvDecode,
    CsvEncode,
    Mean,
    Median,
    StdDev,
    Apply,
    ApplyTuple,
    Map,
    Execute,
    IoRead,
    IoWrite,
    IoExists,
    IoPrint,
    CheckedDiv,
    CheckedSqrt,
    CheckedLn,
    CheckedLog,
    CheckedExp,
    Quantize,
    Sqrt,
    Present,
    Absent,
    Has,
    Unwrap,
    Default,
    ToNatural,
    ToInteger,
    ToRational,
    ToDecimal,
    ToReal,
    OptMap,
    OptBind,
    OptResult,
    ResMap,
    ResMapErr,
    ResCollect,
    ResPartition,
    ResOk,
    ResOptional,
    ReadLine,
    FsList,
    FsMkdir,
    FsBase,
    FsJoin,
    SysArgs,
    SysEnv,
    SysPid,
    StrUpper,
    StrLower,
    StrTrim,
    StrSplit,
    StrJoin,
    RenderScalar,
    RenderFormat,
    StrGraphemes,
    StrGraphemeCount,
    StrNfc,
    StrNfd,
    StrNfkc,
    StrNfkd,
    RxFind,
    DtDays,
    DtDate,
    JsonEncode,
    JsonDecode,
    InnerJoin,
    LeftJoin,
    SemiJoin,
    AntiJoin,
    TableUnion,
    TableDistinct,
    TableSelect,
    DropNa,
    Fill,
    PresentOnly,
    StructuralRows,
    ArrayReshape,
    ArrayShape,
    ArrayRavel,
    ArrayAt,
    ArrayMap,
    ArrayZip,
    ArrayOuter,
    ArrayRankMap,
    ArrayScan,
    ArrayWindows,
    ArraySelect,
    ArrayGrade,
    ArrayPermute,
    ArrayForm,
    ArrayAxes,
    ArraySection,
    ArrayReduce,
    ArrayFold,
    ArrayScanAxis,
    ArrayDot,
    ArrayMatMul,
    ArrayDiag,
    MathFloor,
    MathCeil,
    MathTrunc,
    MathRound,
    MathSign,
    MathFrac,
    MathRecip,
    MathExp,
    MathExpm1,
    MathLn,
    MathLog10,
    MathLog1p,
    MathSin,
    MathCos,
    MathTan,
    MathAsin,
    MathAcos,
    MathAtan,
    MathSinh,
    MathCosh,
    MathTanh,
    MathAsinh,
    MathAcosh,
    MathAtanh,
    MathRad,
    MathDeg,
    MathGamma,
    MathLgamma,
    MathErf,
    MathErfc,
    MathLog,
    MathPow,
    MathHypot,
    MathAtan2,
    MathBeta,
    MathRoot,
    MathPi,
    MathE,
    MathTau,
    MathGcd,
    MathLcm,
    MathFact,
    MathIsqrt,
    MathFib,
    MathChoose,
    MathPerm,
    MathModPow,
    MathPrime,
    MathFactor,
    MathDivisors,
    PolyEval,
    PolyAdd,
    PolySub,
    PolyMul,
    PolyDeriv,
    PolyInteg,
    PolyDegree,
    NumBisect,
    NumNewton,
    NumIntegrate,
    NumInterp,
    NumDiff,
    LinEye,
    LinDiag,
    LinTrace,
    LinNorm,
    LinFrob,
    LinDet,
    LinRank,
    LinSolve,
    LinInv,
    LinPow,
    LinLu,
    LinQr,
    LinCholesky,
    LinLstsq,
    CxMake,
    CxRe,
    CxIm,
    CxConj,
    CxAbs,
    CxArg,
    StatMedian,
    StatVar,
    StatVars,
    StatMad,
    StatIqr,
    StatSds,
    StatSkew,
    StatKurt,
    StatMode,
    StatCummin,
    StatCummax,
    StatRank,
    StatCumsum,
    StatCummean,
    StatCumvar,
    StatCenter,
    StatScale,
    StatStandardize,
    StatNormalize,
    StatFreq,
    StatMean,
    StatSd,
    StatQuantile,
    StatPercentile,
    StatCov,
    StatCovs,
    StatCor,
    StatSpearman,
    StatWmean,
    StatWvar,
    StatWquantile,
    StatHistogram,
    StatRollsum,
    StatRollmean,
    StatRollvar,
    StatRollmin,
    StatRollmax,
    StatRollcor,
    StatLag,
    StatLead,
    StatDiff,
    StatAutocov,
    StatAutocor,
    StatEwma,
    DistNormal,
    DistUniform,
    DistDuniform,
    DistExponential,
    DistGamma,
    DistBeta,
    DistT,
    DistChisq,
    DistF,
    DistBernoulli,
    DistBinomial,
    DistPoisson,
    DistGeometric,
    DistPdf,
    DistCdf,
    DistSf,
    DistQuantile,
    DistMean,
    DistVar,
    RngSeed,
    RngDerive,
    RngUint,
    RngReal,
    RngPerm,
    RngIndices,
    RngBootstrap,
    RngSample,
    RngShuffle,
    RngPick,
    RegOls,
    RegWls,
    RegSimple,
    RegMultiple,
    InferMeanci,
    InferTtest,
    InferWelch,
    InferPaired,
    InferChisq,
    InferCorr,
    InferBootstrap,
    RightJoin,
    FullJoin,
    CrossJoin,
    AsofJoin,
    QueryFrom,
    QuerySelect,
    QueryFilter,
    QuerySort,
    QueryLimit,
    QueryDistinct,
    QueryMaterialize,
    QueryExplain,
    QueryJoin,
    QueryLeft,
    QuerySemi,
    QueryAnti,
    QueryAggregate,
    QueryProfile,
    QueryWindow,
    QueryReshape,
    ArrowRead,
    ArrowWrite,
    ArrowFold,
    ParquetRead,
    ParquetWrite,
    GroupCount,
    GroupDistinctCount,
    GroupSum,
    GroupProduct,
    GroupMean,
    GroupMedian,
    GroupQuantile,
    GroupVariance,
    GroupSd,
    GroupMin,
    GroupMax,
    GroupFirst,
    GroupLast,
    GroupAll,
    GroupAny,
    GroupCov,
    GroupCor,
    WindowRownum,
    WindowRank,
    WindowDenseRank,
    WindowLag,
    WindowLead,
    WindowCumsum,
    WindowRollMean,
    TableExplode,
    TableUnpivot,
    TablePivot,
    TableSchemaInfo,
    TableDescribeInfo,
    ResultSuccess,
    ResultFailure,
    ResBind,
    ArrayRankPair,
    ArrayStack,
    ArrayReduceAxes,
    ArrayFoldAxes,
    ArrayContract,
    ArrayGather,
    ArrayScatter,
    ArrayWindow,
    ArrayConvolve,
    ActionPure,
    ActionMap,
    ActionAp,
    ActionBind,
    ActionCollect,
    ActionTraverse,
    OptAp,
    OptCollect,
    OptTraverse,
    ResAp,
    ResTraverse,
    ResBimap,
    SeqAp,
    SeqBind,
    RecMerge,
    RecDrop,
    RecPath,
    RecThen,
    RecGet,
    RecSet,
    RecOver,
    RecPreview,
    RecOverSome,
    ContextApply,
    ContextBind,
    ContextTraverse,
    Iterate,
    StreamFrom,
    StreamRange,
    StreamMap,
    StreamFilter,
    StreamTake,
    StreamBatch,
    StreamFold,
    StreamCollect,
    StreamUnfold,
    ActionBindResult,
    ActionTraverseResult,
    StreamFoldWith,
    RegOlsWith,
    InferMeanciWith,
    ActionMapResult,
    ContextCollect,
    SequenceWindowMap,
    ArrayWindowMap,
    PrefixWindowMap,
    SuffixWindowMap,
    SequenceBlockMap,
}

impl CoreOp {
    /// Ordinary sequence neighborhoods are not overloaded on dense arrays.
    pub(crate) const fn sequence_window_map(self) -> bool {
        matches!(
            self,
            Self::SequenceWindowMap
                | Self::PrefixWindowMap
                | Self::SuffixWindowMap
                | Self::SequenceBlockMap
        )
    }

    /// Surface aliases replaced with concrete, checked operations before HIR admission.
    pub(crate) const fn context_alias(self) -> bool {
        matches!(
            self,
            Self::ContextApply | Self::ContextBind | Self::ContextTraverse | Self::ContextCollect
        )
    }

    pub(crate) fn context_selector<'a>(
        self,
        first: &'a Type,
        second: Option<&'a Type>,
    ) -> Option<&'a Type> {
        use CoreOp::*;
        if first == &Type::Never || second == Some(&Type::Never) {
            return Some(&Type::Never);
        }
        if self == ContextCollect {
            return match first {
                Type::Seq(items) => Some(items),
                Type::Var(_) => Some(first),
                _ => None,
            };
        }
        let second = second?;
        match self {
            ContextApply if matches!(second, Type::Var(_)) && !matches!(first, Type::Var(_)) => {
                Some(first)
            }
            ContextBind if matches!(second, Type::Var(_)) => match first {
                Type::Fun(_, output) => Some(output),
                _ => Some(second),
            },
            ContextApply | ContextBind => Some(second),
            ContextTraverse => match first {
                Type::Fun(_, output) => Some(output),
                // The result expected by a first-class reference can already
                // fix its context even before the input callback is typed.
                Type::Var(_) => Some(first),
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn context_identity(self, argument: &Type, output: Option<&Type>) -> Option<Self> {
        use CoreOp::*;
        let argument = match (argument, output) {
            (Type::Var(_), Some(output)) => output,
            _ => argument,
        };
        let matches = match (self, argument) {
            (ContextApply, Type::Optional(_)) => OptAp,
            (ContextApply, Type::Result(..)) => ResAp,
            (ContextApply, Type::Action(_)) => ActionAp,
            (ContextApply, Type::Seq(_)) => SeqAp,
            (ContextBind, Type::Optional(_)) => OptBind,
            (ContextBind, Type::Result(..)) => ResBind,
            (ContextBind, Type::Action(_)) => ActionBind,
            (ContextBind, Type::Seq(_)) => SeqBind,
            (ContextTraverse, Type::Optional(_)) => OptTraverse,
            (ContextTraverse, Type::Result(..)) => ResTraverse,
            (ContextTraverse, Type::Action(_)) => ActionTraverse,
            (ContextCollect, Type::Optional(_)) => OptCollect,
            (ContextCollect, Type::Result(..)) => ResCollect,
            (ContextCollect, Type::Action(_)) => ActionCollect,
            // Unproductive calls with bottom operands never dispatch.
            (ContextApply, Type::Never) if output == Some(&Type::Never) => OptAp,
            (ContextBind, Type::Never) if output == Some(&Type::Never) => OptBind,
            (ContextTraverse, Type::Never) if output == Some(&Type::Never) => OptTraverse,
            (ContextCollect, Type::Never) if output == Some(&Type::Never) => OptCollect,
            _ => return None,
        };
        Some(matches)
    }

    pub(crate) const fn lazy_stream(self) -> bool {
        matches!(
            self,
            Self::StreamFrom
                | Self::StreamRange
                | Self::StreamMap
                | Self::StreamFilter
                | Self::StreamTake
                | Self::StreamBatch
                | Self::StreamFold
                | Self::StreamFoldWith
                | Self::StreamCollect
                | Self::StreamUnfold
        )
    }

    /// Position of the seed for the two strict stream fold spellings.
    /// Both keep the stream last and invoke the same accumulator-first callback.
    pub(crate) const fn stream_fold_seed(self) -> Option<usize> {
        match self {
            Self::StreamFold => Some(0),
            Self::StreamFoldWith => Some(1),
            _ => None,
        }
    }

    pub(crate) const fn action_combinator(self) -> bool {
        matches!(
            self,
            Self::ActionPure
                | Self::ActionMap
                | Self::ActionAp
                | Self::ActionBind
                | Self::ActionCollect
                | Self::ActionTraverse
                | Self::ActionBindResult
                | Self::ActionTraverseResult
                | Self::ActionMapResult
        )
    }

    pub(crate) const fn pure_context_combinator(self) -> bool {
        matches!(
            self,
            Self::OptAp
                | Self::OptCollect
                | Self::OptTraverse
                | Self::ResAp
                | Self::ResTraverse
                | Self::ResBimap
                | Self::SeqAp
                | Self::SeqBind
        )
    }

    /// Contextual signature checking. Result collection keeps its existing
    /// evaluator path and allocation policy instead of the traversal kernel.
    pub(crate) const fn context_combinator(self) -> bool {
        self.action_combinator()
            || self.pure_context_combinator()
            || matches!(self, Self::ResCollect)
    }

    pub(crate) fn record_operation(self) -> bool {
        use CoreOp::*;
        matches!(
            self,
            RecMerge
                | RecDrop
                | RecPath
                | RecThen
                | RecGet
                | RecSet
                | RecOver
                | RecPreview
                | RecOverSome
        )
    }

    pub(crate) const fn structured_io(self) -> bool {
        matches!(
            self,
            Self::ArrowRead
                | Self::ArrowWrite
                | Self::ArrowFold
                | Self::ParquetRead
                | Self::ParquetWrite
        )
    }

    pub(crate) const fn deferred_query(self) -> bool {
        matches!(
            self,
            Self::QueryFrom
                | Self::QuerySelect
                | Self::QueryFilter
                | Self::QuerySort
                | Self::QueryLimit
                | Self::QueryDistinct
                | Self::QueryMaterialize
                | Self::QueryExplain
                | Self::QueryJoin
                | Self::QueryLeft
                | Self::QuerySemi
                | Self::QueryAnti
                | Self::QueryAggregate
                | Self::QueryProfile
                | Self::QueryWindow
                | Self::QueryReshape
        )
    }

    pub(crate) const fn grouped_summary(self) -> bool {
        matches!(
            self,
            Self::GroupCount
                | Self::GroupDistinctCount
                | Self::GroupSum
                | Self::GroupProduct
                | Self::GroupMean
                | Self::GroupMedian
                | Self::GroupQuantile
                | Self::GroupVariance
                | Self::GroupSd
                | Self::GroupMin
                | Self::GroupMax
                | Self::GroupFirst
                | Self::GroupLast
                | Self::GroupAll
                | Self::GroupAny
                | Self::GroupCov
                | Self::GroupCor
        )
    }

    pub(crate) const fn tabular_window(self) -> bool {
        matches!(
            self,
            Self::WindowRownum
                | Self::WindowRank
                | Self::WindowDenseRank
                | Self::WindowLag
                | Self::WindowLead
                | Self::WindowCumsum
                | Self::WindowRollMean
                | Self::TableExplode
                | Self::TableUnpivot
                | Self::TablePivot
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Builtin(String),
    Numeric { operator: String, result: Type },
}
