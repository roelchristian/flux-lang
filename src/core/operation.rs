//! Checked primitive identities shared by the registry, HIR and runtime.
use crate::types::Type;

mod context;
mod host_effect;
pub use context::ContextMethod;
pub(crate) use context::{
    ContextCapability, ContextForm, ContextKind, OrderedEffectCarrier, TraversalShape,
};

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
    ComprehensionDictionary,
    ComprehensionRows,
    ComprehensionEntries,
    SequenceZipProduct,
    SequenceCartesianProduct,
    InclusiveScan,
    ArrayInclusiveScanAxis,
    TableFrom,
    Rows,
    Filter,
    Group,
    Aggregate,
    GroupedReduce,
    DistinctBy,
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
    ComposedWrap,
    ComposedUnwrap,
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
    ToComplex,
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
    ClockNow,
    ClockMonotonic,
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
    MaterializeSequence,
    ArrayAt,
    ArrayGet,
    ArrayBindVector,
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
    ArraySumAxis,
    ArraySumAxes,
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
    LinEigvalsh,
    LinEigh,
    LinEigvalshRange,
    LinEighRange,
    LinEigshApply,
    LinLuSolver,
    LinQrSolver,
    LinCholeskySolver,
    CxMake,
    CxRe,
    CxIm,
    CxConj,
    CxAbs,
    CxArg,
    CxSqrt,
    CxRoot,
    CxPolar,
    CxExp,
    CxLn,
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
    StatDescribe,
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
    RngSamples,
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
    QuerySortAsc,
    QuerySortDesc,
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
    ArrowFoldUntil,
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
    ArrayRankMany,
    ArrayCartesianMany,
    ArrayStack,
    ArrayReduceAxes,
    ArrayFoldAxes,
    ArrayContract,
    ArrayDerivedContract,
    SequencePairMap,
    AlignedMap,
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
    StreamFlatMap,
    StreamRange,
    StreamMap,
    StreamFilter,
    StreamTake,
    StreamBatch,
    StreamWindow,
    StreamWindowMap,
    StreamBatchMap,
    StreamFold,
    StreamCollect,
    StreamUnfold,
    StreamIterate,
    StreamRepeat,
    StreamDrop,
    StreamTakeWhile,
    StreamScan,
    StreamZip,
    StreamConcat,
    StreamInterleave,
    ActionBindResult,
    ActionTraverseResult,
    StreamFoldWith,
    RegOlsWith,
    InferMeanciWith,
    ActionMapResult,
    ActionApResult,
    ActionCollectResult,
    ActionMapOptional,
    ActionBindOptional,
    ActionApOptional,
    ActionTraverseOptional,
    ActionCollectOptional,
    ContextCollect,
    SequenceWindowMap,
    ArrayWindowMap,
    PrefixWindowMap,
    SuffixWindowMap,
    SequenceBlockMap,
    ContextPure,
    SequencePure,
    SeqCollect,
    SeqTraverse,
    OptOrElse,
    OptFilter,
    OptFold,
    OptJoin,
    OptZip,
    OptGuard,
    ResJoin,
    SeqJoin,
    ActionJoin,
    OptLift2,
    ResLift2,
    SeqLift2,
    ActionLift2,
    ActResPure,
    ActResMap,
    ActResApply,
    ActResBind,
    ActResTraverse,
    ActResCollect,
    ActResWrap,
    ActResUnwrap,
    ActResLift,
    ActResFromInner,
    ActResRecover,
    ActOptPure,
    ActOptMap,
    ActOptApply,
    ActOptBind,
    ActOptTraverse,
    ActOptCollect,
    ActOptWrap,
    ActOptUnwrap,
    ActOptLift,
    ActOptFromInner,
    ActOptRecover,
    CxDot,
    CxMatMul,
    CxAdjoint,
}

#[derive(Clone, Copy)]
pub(crate) enum CollectionFamily {
    Stream,
    Query,
}

impl CollectionFamily {
    pub(crate) const ALL: [Self; 2] = [Self::Stream, Self::Query];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Stream => "stream",
            Self::Query => "query",
        }
    }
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
        ContextForm::alias(self).is_some()
    }

    pub(crate) const fn contextual_unary_alias(self) -> bool {
        matches!(
            ContextForm::alias(self),
            Some(ContextForm::Pure | ContextForm::Collect)
        )
    }

    /// The unit never infers its context from the operand. In particular, a
    /// contextual payload may be wrapped in an entirely different context.
    pub(crate) fn contextual_pure(output: &Type) -> Option<Self> {
        Self::ContextPure.contextual_kernel_for(ContextKind::outer(output)?)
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
        if self == ContextPure {
            return Some(first);
        }
        if self == ContextCollect {
            return match first {
                Type::Var(_) => Some(first),
                input => TraversalShape::of(input)?
                    .parts(input)
                    .map(|(item, _)| item),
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
        if !self.context_alias() {
            return None;
        }
        if self == Self::ContextPure {
            let output = output?;
            // Unreachable calls can lose their expected types. The operand
            // cannot return in this case, so this identity never dispatches.
            return Self::contextual_pure(output).or_else(|| {
                (argument == &Type::Never && output == &Type::Never).then_some(Self::Present)
            });
        }
        let argument = match (argument, output) {
            (Type::Var(_), Some(output)) => output,
            _ => argument,
        };
        // Unproductive calls with bottom operands never dispatch.
        let kind = if argument == &Type::Never && output == Some(&Type::Never) {
            ContextKind::Optional
        } else {
            ContextKind::outer(argument)?
        };
        self.contextual_kernel_for(kind)
    }

    /// Lexical operand positions that may select a collection implementation.
    pub(crate) const fn collection_operands(self) -> &'static [usize] {
        use CoreOp::*;
        match self {
            Concat => &[0, 1],
            MaterializeSequence | TableFrom => &[0],
            Map | Filter | Take | Drop | SortAsc | SortDesc => &[1],
            Fold | Scan | SequenceWindowMap | SequenceBlockMap => &[2],
            _ => &[],
        }
    }

    /// Select only from an already checked collection type, never its value.
    pub(crate) fn collection_kernel(self, source: &Type) -> Option<Self> {
        if self == Self::MaterializeSequence && source.array_element().is_some() {
            return Some(Self::ArrayRavel);
        }
        let family = if source.stream_element().is_some() {
            CollectionFamily::Stream
        } else if source.query_row().is_some() {
            CollectionFamily::Query
        } else {
            return None;
        };
        self.collection_kernel_for(family)
    }

    pub(crate) const fn collection_kernel_for(self, family: CollectionFamily) -> Option<Self> {
        use CollectionFamily::*;
        use CoreOp::*;
        Some(match (family, self) {
            (Stream, Map) => StreamMap,
            (Stream, MaterializeSequence) => StreamCollect,
            (Query, TableFrom) => QueryMaterialize,
            (Stream, Filter) => StreamFilter,
            (Stream, Take) => StreamTake,
            (Stream, Drop) => StreamDrop,
            (Stream, Concat) => StreamConcat,
            (Stream, Fold) => StreamFoldWith,
            (Stream, Scan) => StreamScan,
            (Stream, SequenceWindowMap) => StreamWindowMap,
            (Stream, SequenceBlockMap) => StreamBatchMap,
            (Query, Filter) => QueryFilter,
            (Query, SortAsc) => QuerySortAsc,
            (Query, SortDesc) => QuerySortDesc,
            _ => return None,
        })
    }

    /// Checked contextual specialization of an unqualified surface operation.
    /// Map retains its shared kernel except on the action contexts; the other
    /// selector aliases require a concrete contextual kernel at admission.
    pub(crate) fn contextual_kernel_for(self, kind: ContextKind) -> Option<Self> {
        if self == Self::Map {
            return match kind {
                ContextKind::Action | ContextKind::ActRes | ContextKind::ActOpt => {
                    ContextForm::Map.builtin_kernel(kind)
                }
                _ => None,
            };
        }
        ContextForm::alias(self)?.builtin_kernel(kind)
    }

    pub(crate) const fn lazy_stream(self) -> bool {
        matches!(
            self,
            Self::StreamFrom
                | Self::StreamFlatMap
                | Self::StreamRange
                | Self::StreamMap
                | Self::StreamFilter
                | Self::StreamTake
                | Self::StreamBatch
                | Self::StreamWindow
                | Self::StreamWindowMap
                | Self::StreamBatchMap
                | Self::StreamFold
                | Self::StreamFoldWith
                | Self::StreamCollect
                | Self::StreamUnfold
                | Self::StreamIterate
                | Self::StreamRepeat
                | Self::StreamDrop
                | Self::StreamTakeWhile
                | Self::StreamScan
                | Self::StreamZip
                | Self::StreamConcat
                | Self::StreamInterleave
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
        match self.context_signature() {
            Some(signature) => signature.action(),
            None => false,
        }
    }

    /// Optional-specific choice, elimination and derived operations, not
    /// optimizations or extensions of ordinary outer-context binding.
    pub(crate) const fn optional_utility(self) -> bool {
        matches!(
            self,
            Self::OptOrElse
                | Self::OptFilter
                | Self::OptFold
                | Self::OptJoin
                | Self::OptZip
                | Self::OptGuard
        )
    }

    pub(crate) const fn pure_context_combinator(self) -> bool {
        if self.optional_utility() {
            return true;
        }
        match self.context_signature() {
            Some(signature) => signature.shared_pure_kernel(),
            None => false,
        }
    }

    /// Contextual signature checking. Result collection keeps its existing
    /// evaluator path and allocation policy instead of the traversal kernel.
    pub(crate) const fn context_combinator(self) -> bool {
        if self.optional_utility() {
            return true;
        }
        self.context_signature().is_some()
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
                | Self::ArrowFoldUntil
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
                | Self::QuerySortAsc
                | Self::QuerySortDesc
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
    /// Checked pointwise application of a saturated scalar callable.
    ScalarLift,
    Numeric {
        operator: String,
        result: Type,
    },
}
