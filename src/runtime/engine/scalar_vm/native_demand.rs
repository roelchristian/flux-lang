//! One-machine checked callbacks for consuming native demand. The pending
//! token owns its cursor; this envelope owns the ordinary callable lease and
//! the exact authored terminal destination on the shared ordered return stack.
use super::super::{application::ClosedNativeUnary, call_args::CallArgs, contexts::ContextCursor};
use super::{
    context_action::ContextNativeReturn, spectral_demand::SpectralPending,
    traversal_demand::TraversalPending, *,
};
use crate::hir_eval::{
    relational::query::demand::Pending as PendingQuery, resources, streams::OriginalCollectLayout,
    value::OrderedCarrier,
};
use std::borrow::Cow;

enum SymbolicCallbackResult {
    QueryValue,
    Reshape(ExprId),
    AggregatePrefix(ExprId),
}

/// Resolve direct callbacks in their lexical frame. A saturated reference
/// carries its checked argument type and the original application lease.
pub(super) enum CallbackSignature {
    Lexical {
        origin: ExprId,
        env: usize,
    },
    Retained {
        types: Vec<Type>,
        _argument_storage: resources::MemoryReservation,
    },
}

impl CallbackSignature {
    pub(super) fn retained(
        mut types: Vec<Type>,
        index: usize,
        storage: resources::MemoryReservation,
        span: Span,
    ) -> R<Self> {
        if index >= types.len() {
            return Err(invariant(span, "missing checked callback operand type"));
        }
        // Reuse the charged type buffer so this continuation fits the
        // existing return envelope even for a large checked signature.
        types.swap(0, index);
        types.truncate(1);
        Ok(Self::Retained {
            types,
            _argument_storage: storage,
        })
    }

    pub(super) fn resolve<'a>(&'a self, eval: &'a Eval<'_>) -> Cow<'a, Type> {
        match self {
            Self::Lexical { origin, env } => eval.type_for_dispatch(&eval.p.node(*origin).ty, *env),
            Self::Retained { types, .. } => Cow::Borrowed(&types[0]),
        }
    }
}

pub(super) fn retain_native_storage(
    bytes: usize,
    argument_storage: Option<resources::MemoryReservation>,
    span: Span,
) -> R<resources::MemoryReservation> {
    if let Some(mut storage) = argument_storage {
        storage.grow(bytes).map_err(|why| error(span, why))?;
        Ok(storage)
    } else {
        resources::reserve(bytes).map_err(|why| error(span, why))
    }
}

pub(super) fn retain_native_signature<T>(
    signature: &Type,
    storage: Option<resources::MemoryReservation>,
    span: Span,
) -> R<resources::MemoryReservation> {
    let bytes = if storage.is_some() {
        size_of::<T>()
    } else {
        super::super::type_heap_bytes(signature)
            .map_err(|why| error(span, why))?
            .checked_add(size_of::<T>())
            .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))?
    };
    retain_native_storage(bytes, storage, span)
}

#[derive(Clone, Copy)]
pub(super) enum NativeFamily {
    Tuple,
    Stream,
    StreamFold,
    DataFold,
    Query,
    Traversal,
    NominalStructure,
    StructuralFold,
    StructuralScan,
    OrderedCarrier,
    OrderedTraversal,
    Numerical,
    Spectral,
    Map,
    Sort,
    Grade,
    PartialContext,
    SequenceApplicative,
    DictionaryComprehension,
    Pairwise,
    CellMap,
    AxisReduction,
    DerivedContraction,
    MultiInput,
    SeqBind,
    Join,
    Filter,
    DropNa,
    InclusiveScan,
    SequenceReduce,
    Iterate,
    RecordUpdate,
    TableSelect,
    TableReshape,
    DistinctBy,
    GroupSummary,
    Group,
    WindowColumn,
}

impl NativeFamily {
    fn entered(self) -> Event {
        match self {
            Self::Tuple => Event::VmTupleApplyStageEnter,
            Self::Stream | Self::StreamFold => Event::VmStreamCallbackEnter,
            Self::DataFold => Event::VmDataFoldCallbackEnter,
            Self::Query => Event::VmQueryCallbackEnter,
            Self::Traversal => Event::VmTraversalCallbackEnter,
            Self::NominalStructure => Event::VmNominalStructureEnter,
            Self::StructuralFold => Event::VmStructuralFoldEnter,
            Self::StructuralScan => Event::VmStructuralScanEnter,
            Self::OrderedCarrier => Event::VmOrderedCarrierEnter,
            Self::OrderedTraversal => Event::VmTraversalCallbackEnter,
            Self::Numerical => Event::VmNumericalCallbackEnter,
            Self::Spectral => Event::VmSpectralCallbackEnter,
            Self::Map => Event::VmMapCallbackEnter,
            Self::Sort => Event::VmSortCallbackEnter,
            Self::Grade => Event::VmGradeCallbackEnter,
            Self::PartialContext => Event::VmPartialContextCallbackEnter,
            Self::SequenceApplicative => Event::VmSequenceApplicativeCallbackEnter,
            Self::DictionaryComprehension => Event::VmDictionaryComprehensionCallbackEnter,
            Self::Pairwise => Event::VmPairwiseCallbackEnter,
            Self::CellMap => Event::VmCellMapCallbackEnter,
            Self::AxisReduction => Event::VmAxisReductionCallbackEnter,
            Self::DerivedContraction => Event::VmDerivedContractionCallbackEnter,
            Self::MultiInput => Event::VmMultiInputCallbackEnter,
            Self::SeqBind => Event::VmSequenceBindCallbackEnter,
            Self::Join => Event::VmJoinCallbackEnter,
            Self::Filter => Event::VmFilterCallbackEnter,
            Self::DropNa => Event::VmDropNaCallbackEnter,
            Self::InclusiveScan => Event::VmInclusiveScanCallbackEnter,
            Self::SequenceReduce => Event::VmSequenceReduceCallbackEnter,
            Self::Iterate => Event::VmIterateCallbackEnter,
            Self::TableSelect => Event::VmTableSelectCallbackEnter,
            Self::TableReshape => Event::VmTableReshapeCallbackEnter,
            Self::DistinctBy => Event::VmDistinctByCallbackEnter,
            Self::GroupSummary => Event::VmGroupSummaryCallbackEnter,
            Self::Group => Event::VmGroupCallbackEnter,
            Self::WindowColumn => Event::VmWindowColumnCallbackEnter,
            Self::RecordUpdate => Event::VmRecordUpdateCallbackEnter,
        }
    }
    fn returned(self) -> Event {
        match self {
            Self::Tuple => Event::VmTupleApplyStageReturn,
            Self::Stream | Self::StreamFold => Event::VmStreamCallbackReturn,
            Self::DataFold => Event::VmDataFoldCallbackReturn,
            Self::Query => Event::VmQueryCallbackReturn,
            Self::Traversal => Event::VmTraversalCallbackReturn,
            Self::NominalStructure => Event::VmNominalStructureReturn,
            Self::StructuralFold => Event::VmStructuralFoldReturn,
            Self::StructuralScan => Event::VmStructuralScanReturn,
            Self::OrderedCarrier => Event::VmOrderedCarrierReturn,
            Self::OrderedTraversal => Event::VmTraversalCallbackReturn,
            Self::Numerical => Event::VmNumericalCallbackReturn,
            Self::Spectral => Event::VmSpectralCallbackReturn,
            Self::Map => Event::VmMapCallbackReturn,
            Self::Sort => Event::VmSortCallbackReturn,
            Self::Grade => Event::VmGradeCallbackReturn,
            Self::PartialContext => Event::VmPartialContextCallbackReturn,
            Self::SequenceApplicative => Event::VmSequenceApplicativeCallbackReturn,
            Self::DictionaryComprehension => Event::VmDictionaryComprehensionCallbackReturn,
            Self::Pairwise => Event::VmPairwiseCallbackReturn,
            Self::CellMap => Event::VmCellMapCallbackReturn,
            Self::AxisReduction => Event::VmAxisReductionCallbackReturn,
            Self::DerivedContraction => Event::VmDerivedContractionCallbackReturn,
            Self::MultiInput => Event::VmMultiInputCallbackReturn,
            Self::SeqBind => Event::VmSequenceBindCallbackReturn,
            Self::Join => Event::VmJoinCallbackReturn,
            Self::Filter => Event::VmFilterCallbackReturn,
            Self::DropNa => Event::VmDropNaCallbackReturn,
            Self::InclusiveScan => Event::VmInclusiveScanCallbackReturn,
            Self::SequenceReduce => Event::VmSequenceReduceCallbackReturn,
            Self::Iterate => Event::VmIterateCallbackReturn,
            Self::TableSelect => Event::VmTableSelectCallbackReturn,
            Self::TableReshape => Event::VmTableReshapeCallbackReturn,
            Self::DistinctBy => Event::VmDistinctByCallbackReturn,
            Self::GroupSummary => Event::VmGroupSummaryCallbackReturn,
            Self::Group => Event::VmGroupCallbackReturn,
            Self::WindowColumn => Event::VmWindowColumnCallbackReturn,
            Self::RecordUpdate => Event::VmRecordUpdateCallbackReturn,
        }
    }
    fn publication(self) -> Event {
        match self {
            Self::Tuple => Event::VmTupleApplyPublication,
            Self::Stream => Event::VmStreamPublication,
            Self::StreamFold => Event::VmStreamFoldPublication,
            Self::DataFold => Event::VmDataFoldPublication,
            Self::Query => Event::VmQueryPublication,
            Self::Traversal => Event::VmTraversalPublication,
            Self::NominalStructure => Event::VmNominalStructurePublication,
            Self::StructuralFold => Event::VmStructuralFoldPublication,
            Self::StructuralScan => Event::VmStructuralScanPublication,
            Self::OrderedCarrier => Event::VmOrderedCarrierPublication,
            Self::OrderedTraversal => Event::VmOrderedRecordPublication,
            Self::Numerical => Event::VmNumericalPublication,
            Self::Spectral => Event::VmSpectralPublication,
            Self::Map => Event::VmMapPublication,
            Self::Sort => Event::VmSortPublication,
            Self::Grade => Event::VmGradePublication,
            Self::PartialContext => Event::VmPartialContextPublication,
            Self::SequenceApplicative => Event::VmSequenceApplicativePublication,
            Self::DictionaryComprehension => Event::VmDictionaryComprehensionPublication,
            Self::Pairwise => Event::VmPairwisePublication,
            Self::CellMap => Event::VmCellMapPublication,
            Self::AxisReduction => Event::VmAxisReductionPublication,
            Self::DerivedContraction => Event::VmDerivedContractionPublication,
            Self::MultiInput => Event::VmMultiInputPublication,
            Self::SeqBind => Event::VmSequenceBindPublication,
            Self::Join => Event::VmJoinPublication,
            Self::Filter => Event::VmFilterPublication,
            Self::DropNa => Event::VmDropNaPublication,
            Self::InclusiveScan => Event::VmInclusiveScanPublication,
            Self::SequenceReduce => Event::VmSequenceReducePublication,
            Self::Iterate => Event::VmIteratePublication,
            Self::TableSelect => Event::VmTableSelectPublication,
            Self::TableReshape => Event::VmTableReshapePublication,
            Self::DistinctBy => Event::VmDistinctByPublication,
            Self::GroupSummary => Event::VmGroupSummaryPublication,
            Self::Group => Event::VmGroupPublication,
            Self::WindowColumn => Event::VmWindowColumnPublication,
            Self::RecordUpdate => Event::VmRecordUpdatePublication,
        }
    }
}

// Pending storage belongs to the already tracked return envelope.
#[allow(clippy::large_enum_variant)]
pub(super) enum NativePending {
    Tuple(super::staged_tuple::DynamicTuplePending),
    ScalarLift(Box<super::scalar_lift_demand::ScalarLiftPending>),
    Stream(super::stream_demand::StreamPending),
    LinearStream(super::stream_demand::LinearStreamPending),
    GraphStream(Box<super::stream_demand::graph::GraphStreamPending>),
    DataFold(Box<super::data_fold_demand::DataFoldPending>),
    Query(PendingQuery),
    QueryRows(super::query_demand::QueryRowPending),
    QueryProfile(Box<super::query_demand::profile::ProfilePending>),
    Traversal(TraversalPending),
    NominalStructure(Option<resources::MemoryReservation>),
    StructuralFold(Box<super::structural_fold_demand::FoldPending>),
    OrderedCarrier(std::rc::Rc<OrderedCarrier>, Span),
    OrderedRecord(Box<super::ordered_traversal::OrderedRecordPending>),
    Numerical(super::numerical_demand::SolverPending),
    Bootstrap(super::numerical_demand::BootstrapPending),
    ContextTraversal(super::traversal_demand::ContextTraversalPending),
    Spectral(SpectralPending),
    Map(super::map_demand::MapPending),
    Sort(super::sort_demand::SortPending),
    Grade(super::sort_demand::GradePending),
    PartialContext(super::partial_context_demand::PartialContextPending),
    SequenceApplicative(super::sequence_applicative_demand::SequenceApplicativePending),
    DictionaryComprehension(Box<super::dictionary_demand::DictionaryPending>),
    Pairwise(Box<super::pairwise_demand::PairwisePending>),
    CellMap(Box<super::cell_map_demand::CellMapPending>),
    AxisReduction(Box<super::axis_reduction_demand::AxisReductionPending>),
    DerivedContraction(Box<super::derived_contraction_demand::DerivedContractionPending>),
    MultiInput(Box<super::multi_input_demand::MultiInputPending>),
    SeqBind(super::seq_bind_demand::SeqBindPending),
    Join(super::join_demand::JoinPending),
    Filter(super::filter_demand::FilterPending),
    SequenceReduction(super::sequence_reduction_demand::SequenceReductionPending),
    Iterate(super::iterate_demand::IteratePending),
    TableSelect(super::table_select_demand::ProjectPending),
    TableReshape(super::table_reshape_demand::ReshapePending),
    Pivot(Box<super::table_reshape_demand::PivotPending>),
    DistinctBy(Box<super::distinct_by_demand::DistinctByPending>),
    GroupSummary(super::group_summary_demand::SummaryPending),
    Group(super::group_demand::GroupPending),
    WindowColumn(super::window_column_demand::WindowColumnPending),
    RecordUpdate(
        crate::hir_eval::records::RecordUpdate,
        Span,
        Option<resources::MemoryReservation>,
    ),
}

impl NativePending {
    pub(super) fn accept(
        self,
        machine: &Machine<'_>,
        eval: &mut Eval<'_>,
        value: V,
    ) -> R<NativeStep> {
        match self {
            Self::Tuple(pending) => pending.next(value),
            Self::ScalarLift(pending) => pending.accept(eval, value),
            Self::Stream(pending) => pending.accept(eval, value),
            Self::LinearStream(pending) => pending.accept(eval, value),
            Self::GraphStream(pending) => pending.accept(machine, eval, value),
            Self::DataFold(pending) => pending.accept(eval, value),
            Self::Query(pending) => {
                super::query_demand::query_step(pending.accept(eval, value)?, eval)
            }
            Self::QueryRows(pending) => pending.accept(eval, value),
            Self::QueryProfile(pending) => pending.accept(eval, value),
            Self::Traversal(pending) => pending.accept(eval, value),
            Self::NominalStructure(_argument_storage) => Ok(NativeStep::Done(value)),
            Self::StructuralFold(pending) => pending.accept(eval, value),
            Self::OrderedCarrier(_adapter, span) => {
                crate::hir_eval::value::projection_at("value", Some(0), value, span)
                    .map(NativeStep::Done)
            }
            Self::OrderedRecord(pending) => pending.accept(machine, eval, value),
            Self::Numerical(pending) => pending.accept(eval, value),
            Self::Bootstrap(pending) => pending.accept(eval, value),
            Self::ContextTraversal(pending) => pending.accept(eval, value),
            Self::Spectral(pending) => pending.accept(eval, value),
            Self::Map(pending) => pending.accept(eval, value),
            Self::Sort(pending) => Ok(super::sort_demand::sort_step(pending.accept(eval, value)?)),
            Self::Grade(pending) => pending.accept(eval, value),
            Self::PartialContext(pending) => pending.accept(eval, value),
            Self::SequenceApplicative(pending) => pending.accept(eval, value),
            Self::DictionaryComprehension(pending) => pending.accept(eval, value),
            Self::SeqBind(pending) => pending.accept(eval, value),
            Self::Pairwise(pending) => pending.accept(eval, value),
            Self::CellMap(pending) => pending.accept(eval, value),
            Self::AxisReduction(pending) => pending.accept(eval, value),
            Self::DerivedContraction(pending) => pending.accept(eval, value),
            Self::MultiInput(pending) => pending.accept(eval, value),
            Self::Join(pending) => pending.accept(eval, value),
            Self::Filter(pending) => Ok(super::filter_demand::filter_step(
                pending.accept(eval, value)?,
            )),
            Self::SequenceReduction(pending) => pending.accept(eval, value),
            Self::Iterate(pending) => pending.advance(eval, value),
            Self::TableSelect(pending) => Ok(pending.accept(eval, value)?.into()),
            Self::TableReshape(pending) => pending.accept(eval, value),
            Self::Pivot(pending) => pending.accept(eval, value),
            Self::DistinctBy(pending) => pending.accept(eval, value),
            Self::GroupSummary(pending) => pending.accept(eval, value),
            Self::Group(pending) => Ok(pending.accept(eval, value)?.into()),
            Self::WindowColumn(pending) => pending.accept(eval, value),
            Self::RecordUpdate(update, span, _argument_storage) => {
                Ok(NativeStep::Done(update.finish(value, eval, span)?))
            }
        }
    }
}

// The temporary step must not allocate for every yielded element. Only
// the reusable, tracked return envelope is boxed.
#[allow(clippy::large_enum_variant)]
pub(super) enum NativeStep {
    Done(V),
    Call(NativeRequest, NativePending),
}

enum NativeCallable {
    Closed(ClosedNativeUnary),
    StreamTicket(VerifiedStreamCallback),
    Generic {
        callback: V,
        input: Type,
        output: Type,
    },
    NominalStructure {
        callback: V,
        target: FunctionId,
        prefix: Vec<V>,
        inputs: Vec<Type>,
        output: Type,
    },
    ScalarLift {
        callback: V,
        target: FunctionId,
        prefix: ScalarLiftPrefix,
        output: Type,
    },
    ScalarDyadic {
        callback: V,
        first: Type,
        second: (V, Type),
        output: Type,
    },
}

enum ScalarLiftPrefix {
    Empty,
    One(V),
    Wide(Vec<V>),
}

/// Minted only by the owning machine while preflighting one live
/// immutable stream stage. Never lives in an executable image or a plan.
#[derive(Clone)]
pub(super) struct VerifiedStreamCallback {
    callback: ClosedNativeUnary,
    target: FunctionId,
    pub(super) ordinal: u8,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ApplicationMode {
    Callback,
    TupleIntermediate,
    TupleFinal,
}

pub(super) struct NativeRequest {
    callable: NativeCallable,
    argument: V,
    span: Span,
    mode: ApplicationMode,
}

impl NativeRequest {
    pub(super) fn scalar_lift(
        (callback, target): (V, FunctionId),
        args: CallArgs<V>,
        output: Type,
        span: Span,
    ) -> R<Self> {
        let missing = || invariant(span, "scalar lift has no cell arguments");
        let (prefix, argument) = match args {
            CallArgs::Empty => return Err(missing()),
            CallArgs::Unary([value]) => (ScalarLiftPrefix::Empty, value),
            CallArgs::Binary([first, last]) => (ScalarLiftPrefix::One(first), last),
            CallArgs::Owned(mut values) => {
                let last = values.pop().ok_or_else(missing)?;
                (ScalarLiftPrefix::Wide(values), last)
            }
        };
        Ok(Self {
            callable: NativeCallable::ScalarLift {
                callback,
                target,
                prefix,
                output,
            },
            argument,
            span,
            mode: ApplicationMode::Callback,
        })
    }

    pub(super) fn nominal_structure(
        (callback, target): (V, FunctionId),
        mut args: Vec<V>,
        inputs: Vec<Type>,
        output: Type,
        argument_storage: Option<resources::MemoryReservation>,
        span: Span,
    ) -> R<NativeStep> {
        let argument = args
            .pop()
            .ok_or_else(|| invariant(span, "missing verified nominal structural source"))?;
        Ok(NativeStep::Call(
            Self {
                callable: NativeCallable::NominalStructure {
                    callback,
                    target,
                    prefix: args,
                    inputs,
                    output,
                },
                argument,
                span,
                mode: ApplicationMode::Callback,
            },
            NativePending::NominalStructure(argument_storage),
        ))
    }

    pub(super) fn checked_scalar_dyadic(
        callback: &V,
        signature: &Type,
        arguments: impl FnOnce() -> [V; 2],
        span: Span,
        backend: ExecutionBackend,
    ) -> R<Option<Self>> {
        Self::scalar_dyadic(
            callback,
            signature,
            arguments,
            span,
            backend == ExecutionBackend::Vm,
        )
    }

    pub(super) fn tuple_dyadic(
        callback: &V,
        signature: &Type,
        arguments: impl FnOnce() -> [V; 2],
        span: Span,
    ) -> R<Option<Self>> {
        Ok(
            Self::scalar_dyadic(callback, signature, arguments, span, true)?.map(|mut request| {
                request.mode = ApplicationMode::TupleFinal;
                request
            }),
        )
    }

    fn scalar_dyadic(
        callback: &V,
        signature: &Type,
        arguments: impl FnOnce() -> [V; 2],
        span: Span,
        enabled: bool,
    ) -> R<Option<Self>> {
        let Type::Fun(a, residual) = signature else {
            return Err(invariant(span, "dyadic native callback has no first arrow"));
        };
        let Type::Fun(b, output) = residual.as_ref() else {
            return Err(invariant(
                span,
                "dyadic native callback has no second arrow",
            ));
        };
        if !enabled || !super::super::application::scalar_dyadic_prefix(callback, a, b, output) {
            return Ok(None);
        }
        let [first, second] = arguments();
        Ok(Some(Self {
            callable: NativeCallable::ScalarDyadic {
                callback: callback.clone(),
                first: a.as_ref().clone(),
                second: (second, b.as_ref().clone()),
                output: output.as_ref().clone(),
            },
            argument: first,
            span,
            mode: ApplicationMode::Callback,
        }))
    }

    pub(super) fn verified_stream(
        ticket: &VerifiedStreamCallback,
        argument: V,
        span: Span,
    ) -> Self {
        Self {
            callable: NativeCallable::StreamTicket(ticket.clone()),
            argument,
            span,
            mode: ApplicationMode::Callback,
        }
    }

    pub(super) fn checked(
        callback: &V,
        signature: &Type,
        argument: V,
        span: Span,
        backend: ExecutionBackend,
    ) -> R<Self> {
        let Type::Fun(input, output) = signature else {
            return Err(invariant(
                span,
                "native demand callback has no unary signature",
            ));
        };
        // Do not change Preview's packet or read the request TLS here: a
        // nested host run may have selected a different current backend.
        let closed = match backend {
            ExecutionBackend::Vm => ClosedNativeUnary::capture(callback, signature),
            _ => None,
        };
        let callable = closed.map_or_else(
            || NativeCallable::Generic {
                callback: callback.clone(),
                input: input.as_ref().clone(),
                output: output.as_ref().clone(),
            },
            NativeCallable::Closed,
        );
        Ok(Self {
            callable,
            argument,
            span,
            mode: ApplicationMode::Callback,
        })
    }

    pub(super) fn tuple_stage(
        callback: V,
        signature: &Type,
        argument: V,
        actual: Type,
        span: Span,
        final_result: Option<&Type>,
    ) -> R<Self> {
        let Type::Fun(input, output) = signature else {
            return Err(invariant(span, "tuple application lost its checked arrow"));
        };
        if !crate::hir::executable::equivalent_type(input, &actual) {
            return Err(invariant(
                span,
                "tuple application lost its checked operand type",
            ));
        }
        let result = final_result.unwrap_or(output);
        if !crate::hir::executable::equivalent_type(output, result) {
            return Err(invariant(
                span,
                "tuple application lost its checked result type",
            ));
        }
        Ok(Self {
            callable: NativeCallable::Generic {
                callback,
                input: actual,
                output: result.clone(),
            },
            argument,
            span,
            mode: if final_result.is_some() {
                ApplicationMode::TupleFinal
            } else {
                ApplicationMode::TupleIntermediate
            },
        })
    }
}

// Preserve the existing tracked-byte admission exactly for all native
// families. The ticket-bearing return fits in the pre-ticket charge.
#[allow(dead_code, clippy::large_enum_variant)]
enum OriginalNativePending {
    Stream(OriginalCollectLayout),
    Query(crate::hir_eval::relational::query::demand::OriginalPendingQueryLayout),
    Traversal(TraversalPending),
    ContextTraversal(super::traversal_demand::OriginalSequenceTraversalLayout),
    Spectral(SpectralPending),
}

pub(super) struct NativeReturn<Pending = NativePending, Parents = Option<Box<DemandParents>>> {
    destination: ReturnSite,
    family: NativeFamily,
    site_span: Span,
    awaiting: Option<(Activation, Pending, CallbackLease<Parents>)>,
    _storage: resources::MemoryReservation,
}

const NATIVE_RETURN_CHARGE: usize = std::mem::size_of::<NativeReturn<OriginalNativePending, ()>>();
const _: () = assert!(std::mem::size_of::<NativeReturn>() <= NATIVE_RETURN_CHARGE);

#[cfg(feature = "backend-audit")]
impl NativeReturn {
    pub(super) fn trace_family(&self) -> &'static str {
        match self.family {
            NativeFamily::Tuple => "staged_tuple",
            NativeFamily::Stream | NativeFamily::StreamFold => "stream_demand",
            NativeFamily::DataFold => "arrow_fold",
            NativeFamily::Query => "query_demand",
            NativeFamily::Numerical => "numerical",
            NativeFamily::Traversal => "sequence_traversal",
            NativeFamily::NominalStructure => "nominal_structure",
            NativeFamily::StructuralFold => "structural_fold",
            NativeFamily::StructuralScan => "structural_scan",
            NativeFamily::OrderedCarrier => "ordered_carrier",
            NativeFamily::OrderedTraversal => "ordered_traversal",
            NativeFamily::Spectral => "spectral_operator",
            NativeFamily::Map => "sequence_map",
            NativeFamily::Sort => "collection_sort",
            NativeFamily::Grade => "sequence_grade",
            NativeFamily::PartialContext => "partial_context",
            NativeFamily::SequenceApplicative => "sequence_applicative",
            NativeFamily::DictionaryComprehension => "dictionary_comprehension",
            NativeFamily::Pairwise => "array_pairwise",
            NativeFamily::CellMap => "array_cell_map",
            NativeFamily::AxisReduction => "array_axis_reduction",
            NativeFamily::DerivedContraction => "array_derived_contraction",
            NativeFamily::MultiInput => "array_multi_input",
            NativeFamily::SeqBind => "sequence_bind",
            NativeFamily::Join => "equijoin",
            NativeFamily::Filter => "collection_filter",
            NativeFamily::DropNa => "table_dropna",
            NativeFamily::InclusiveScan => "inclusive_scan",
            NativeFamily::SequenceReduce => "sequence_reduce",
            NativeFamily::Iterate => "iterate",
            NativeFamily::RecordUpdate => "record_update",
            NativeFamily::TableSelect => "table_select",
            NativeFamily::TableReshape => "table_reshape",
            NativeFamily::DistinctBy => "distinct_by",
            NativeFamily::GroupSummary => "group_summary",
            NativeFamily::Group => "group",
            NativeFamily::WindowColumn => "window_column",
        }
    }
}

/// A native callback may open another native cursor without re-entering the
/// Rust evaluator. Keep the outer cursor and its result scope until that
/// inner cursor publishes, even when an authored callback suspends the drive.
#[allow(clippy::large_enum_variant)]
enum DemandParent {
    Native(NativeCallbackReturn),
    Context(Box<ContextNativeReturn>),
}

const _: () = assert!(size_of::<DemandParent>() == size_of::<NativeCallbackReturn>());

struct NativeCallbackReturn {
    family: NativeFamily,
    span: Span,
    token: NativePending,
    mark: usize,
    frame_free: bool,
}

pub(super) struct DemandParents {
    entries: resources::TrackedVec<DemandParent>,
    _storage: resources::MemoryReservation,
}

struct DemandDrive {
    destination: ReturnSite,
    family: NativeFamily,
    span: Span,
    parents: Option<Box<DemandParents>>,
}

impl DemandDrive {
    fn push_parent(&mut self, parent: DemandParent, call_span: Span) -> R<()> {
        if self.parents.is_none() {
            let storage =
                resources::reserve_for::<DemandParents>(1).map_err(|why| error(call_span, why))?;
            self.parents = Some(Box::new(DemandParents {
                entries: resources::TrackedVec::new(),
                _storage: storage,
            }));
        }
        self.parents
            .as_mut()
            .expect("reserved native parents")
            .entries
            .try_push(parent)
            .map_err(|why| error(call_span, why))
    }

    fn pop_parent(&mut self) -> Option<DemandParent> {
        self.parents.as_mut()?.entries.pop()
    }
}

struct CallbackLease<Parents> {
    register_base: usize,
    scope_base: usize,
    mark: usize,
    frame_free: bool,
    parents: Parents,
}

fn partial_request(callback: &V) -> bool {
    let V::Fun(fun) = callback else {
        return false;
    };
    let arity = match &fun.code {
        Function::User { descriptor, .. } => descriptor.formals.len(),
        Function::Core(operation, ..) => {
            crate::builtins::for_operation(*operation).map_or(0, |spec| spec.arity)
        }
        Function::Constructor(_, arity) => *arity,
        _ => 1,
    };
    fun.bound.as_ref().map_or(0, |prefix| prefix.values.len()) + 1 < arity
}

impl Machine<'_> {
    /// Side-effect-free preflight for a live native cursor. Ownership of an
    /// authored body comes from the same checked epoch and complete image;
    /// immediate native values instead require their distinct value contract.
    pub(super) fn checked_native_callable(
        &self,
        eval: &Eval<'_>,
        value: &V,
        signature: &Type,
        span: Span,
    ) -> R<Option<FunctionId>> {
        if let Some((_, adapter)) =
            super::ordered_traversal::checked_adapter(eval.p, value, signature, span)?
        {
            self.checked_native_callable(
                eval,
                &adapter.callback,
                &super::ordered_traversal::adapter_signature(adapter),
                span,
            )?;
            return Ok(None);
        }
        if matches!(value, V::Fun(fun) if matches!(fun.code, Function::User { .. })) {
            let (target, _) = captura::checked_user_callable(
                self.image,
                eval.p,
                eval.callable_descriptors.as_deref(),
                value,
                signature,
                span,
            )?;
            self.preflight_inherited_callable(eval, target, value, span)?;
            Ok(Some(target))
        } else {
            let Type::Fun(input, output) = signature else {
                return Err(invariant(span, "native callback has no unary signature"));
            };
            if self
                .checked_core_demand(eval.p, value, signature, span)?
                .is_none()
            {
                self.check_native_leaf_callback(eval.p, value, input, output, span)?;
            }
            Ok(None)
        }
    }

    pub(super) fn native_callback(&self, value: &V, signature: &Type, at: Span) -> R<FunctionId> {
        self.checked_native_callback(value, |actual| actual == signature, at)
    }

    fn checked_native_callback(
        &self,
        value: &V,
        compatible: impl Fn(&Type) -> bool,
        at: Span,
    ) -> R<FunctionId> {
        let V::Fun(fun) = value else {
            return Err(invariant(at, "native demand callback is not callable"));
        };
        let Function::User { descriptor, .. } = &fun.code else {
            return Err(invariant(at, "native demand callback has a foreign kind"));
        };
        if fun.bound.is_some()
            || descriptor.formals.len() != 1
            || descriptor.shape_contract.is_some()
            || !compatible(&descriptor.declared)
            || fun
                .instance
                .as_ref()
                .is_some_and(|actual| !compatible(actual))
        {
            return Err(invariant(at, "native demand callback signature changed"));
        }
        self.native_callback_owner(descriptor.body, at)
    }

    /// The caller has just validated this exact callback and signature
    /// against the same image to obtain `target`. No source admission change.
    pub(super) fn stream_callback_ticket(
        &self,
        callback: &V,
        signature: &Type,
        target: FunctionId,
        ordinal: usize,
    ) -> Option<VerifiedStreamCallback> {
        let ordinal = u8::try_from(ordinal).ok()?;
        ClosedNativeUnary::capture(callback, signature).map(|callback| VerifiedStreamCallback {
            callback,
            target,
            ordinal,
        })
    }

    fn native_callback_owner(&self, body: ExprId, at: Span) -> R<FunctionId> {
        self.image
            .body(body)
            .filter(|id| {
                self.image.code.functions[id.0 as usize]
                    .variables
                    .is_empty()
                    && !self.image.contextual_captures.contains_key(id)
            })
            .ok_or_else(|| invariant(at, "native demand callback has no verified executable body"))
    }

    fn check_native_leaf_callback(
        &self,
        program: &HirProgram,
        callback: &V,
        input: &Type,
        output: &Type,
        span: Span,
    ) -> R<()> {
        let invalid = || {
            invariant(
                span,
                "native callback has no verified user body or callback-free leaf",
            )
        };
        let V::Fun(fun) = callback else {
            return Err(invalid());
        };
        let signature = Type::Fun(Box::new(input.clone()), Box::new(output.clone()));
        if fun.instance.as_ref().is_some_and(|actual| {
            !crate::hir::executable::equivalent_type(actual, &signature)
                && !(matches!(&fun.code, Function::Projection(..))
                    && crate::hir::executable::equivalent_value_template(
                        program, actual, &signature,
                    ))
        }) {
            return Err(invalid());
        }
        match &fun.code {
            Function::Core(..) => {
                captura::checked_native_core_callable(Some(program), callback, &signature, span)
                    .map(|_| ())
            }
            Function::Identity
            | Function::Projection(..)
            | Function::Constructor(..)
            | Function::LinearSolver(_) => Ok(()),
            Function::User { .. } | Function::OrderedCarrier(_) => Err(invalid()),
        }
    }

    pub(super) fn advance_native(
        &mut self,
        eval: &mut Eval<'_>,
        destination: ReturnSite,
        family: NativeFamily,
        step: NativeStep,
        reuse: Option<Box<NativeReturn>>,
        site_span: Span,
    ) -> R<()> {
        if self
            .drive_native(
                eval,
                DemandDrive {
                    destination,
                    family,
                    span: site_span,
                    parents: None,
                },
                step,
                reuse,
            )?
            .is_some()
        {
            return Err(invariant(
                site_span,
                "native operation returned a foreign context",
            ));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn advance_context_native(
        &mut self,
        eval: &mut Eval<'_>,
        destination: ReturnSite,
        family: NativeFamily,
        step: NativeStep,
        context: Box<ContextNativeReturn>,
        span: Span,
    ) -> R<Option<ContextCursor>> {
        let mut drive = DemandDrive {
            destination,
            family,
            span,
            parents: None,
        };
        drive.push_parent(DemandParent::Context(context), span)?;
        self.drive_native(eval, drive, step, None)
            .map(|result| result.map(|(cursor, _)| cursor))
    }

    fn drive_native(
        &mut self,
        eval: &mut Eval<'_>,
        mut drive: DemandDrive,
        mut step: NativeStep,
        mut reuse: Option<Box<NativeReturn>>,
    ) -> R<Option<(ContextCursor, Span)>> {
        loop {
            match step {
                NativeStep::Done(value) => {
                    if let Some(parent) = drive.pop_parent() {
                        let value = if matches!(
                            drive.family,
                            NativeFamily::Map
                                | NativeFamily::Stream
                                | NativeFamily::Query
                                | NativeFamily::SeqBind
                                | NativeFamily::SequenceApplicative
                                | NativeFamily::Traversal
                                | NativeFamily::PartialContext
                                | NativeFamily::Numerical
                                | NativeFamily::Spectral
                                | NativeFamily::AxisReduction
                                | NativeFamily::SequenceReduce
                                | NativeFamily::InclusiveScan
                                | NativeFamily::Join
                                | NativeFamily::Filter
                                | NativeFamily::DropNa
                                | NativeFamily::TableSelect
                                | NativeFamily::RecordUpdate
                                | NativeFamily::Sort
                                | NativeFamily::Grade
                                | NativeFamily::Group
                                | NativeFamily::GroupSummary
                                | NativeFamily::TableReshape
                                | NativeFamily::Pairwise
                                | NativeFamily::CellMap
                                | NativeFamily::MultiInput
                                | NativeFamily::WindowColumn
                        ) {
                            wide::guard_embedded(value).map_err(|why| error(drive.span, why))?
                        } else {
                            value
                        };
                        eval.record(drive.family.publication());
                        let parent = match parent {
                            DemandParent::Native(parent) => parent,
                            DemandParent::Context(context) => {
                                drop(drive.parents.take());
                                drop(reuse);
                                return self
                                    .complete_context_native(
                                        eval,
                                        drive.destination,
                                        *context,
                                        value,
                                    )
                                    .map(Some);
                            }
                        };
                        eval.finish_frame_scope(parent.mark, &value, |_| parent.frame_free);
                        eval.record(parent.family.returned());
                        drive.family = parent.family;
                        drive.span = parent.span;
                        step = parent.token.accept(self, eval, value)?;
                        continue;
                    }
                    self.put(drive.destination.dest, value, drive.span)?;
                    eval.record(drive.family.publication());
                    return Ok(None);
                }
                NativeStep::Call(request, token) => {
                    let NativeRequest {
                        callable,
                        argument,
                        span,
                        mode,
                    } = request;
                    // A stage that resumes the caller still needs its lexical
                    // evidence at Finish. Only an authored tail transfer can
                    // reclaim the caller's own activation during preparation.
                    let mut mark = eval.frames.len();
                    let (target, body, env, frame_free, verify_body) = match callable {
                        NativeCallable::StreamTicket(ticket) => {
                            let body = ticket.callback.body();
                            self.preflight_inherited_env(
                                eval,
                                ticket.target,
                                ticket.callback.environment(),
                                span,
                            )?;
                            eval.record(Event::VmIndirectCall);
                            let (env, frame_free) =
                                eval.prepare_closed_native_unary(&ticket.callback, argument, span)?;
                            (ticket.target, body, env, frame_free, false)
                        }
                        NativeCallable::Closed(callback) => {
                            // The demand packet already bound the borrowed signature
                            // to this *same* immutable live closure. Scope, authority
                            // to execute the body, and every callback guard remain
                            // separately verified here; the packet has no image ID.
                            let body = callback.body();
                            if !eval
                                .callable_descriptors
                                .as_ref()
                                .and_then(|items| items.get(&body))
                                .is_some_and(|checked| callback.matches_descriptor(checked))
                            {
                                return Err(invariant(
                                    span,
                                    "native demand callback belongs to another execution epoch",
                                ));
                            }
                            let target = self.native_callback_owner(body, span)?;
                            self.preflight_inherited_env(
                                eval,
                                target,
                                callback.environment(),
                                span,
                            )?;
                            eval.record(Event::VmIndirectCall);
                            let (env, frame_free) =
                                eval.prepare_closed_native_unary(&callback, argument, span)?;
                            (target, body, env, frame_free, true)
                        }
                        NativeCallable::Generic {
                            callback,
                            input,
                            output,
                        } => {
                            let signature =
                                Type::Fun(Box::new(input.clone()), Box::new(output.clone()));
                            if matches!(&callback, V::Fun(fun) if matches!(fun.code, Function::OrderedCarrier(_)))
                            {
                                step = super::ordered_traversal::prepare_adapter(
                                    eval,
                                    (&callback, argument),
                                    &signature,
                                    span,
                                )?;
                                let frame_free =
                                    Eval::application_frame_free(&callback, 1, Some(&output));
                                drive.push_parent(
                                    DemandParent::Native(NativeCallbackReturn {
                                        family: drive.family,
                                        span: drive.span,
                                        token,
                                        mark,
                                        frame_free,
                                    }),
                                    span,
                                )?;
                                eval.record(drive.family.entered());
                                drive.family = NativeFamily::OrderedCarrier;
                                drive.span = span;
                                continue;
                            }
                            if captura::is_saturated_action_map(&callback) {
                                let source = self.image.code.code
                                    [drive.destination.resume.0 as usize]
                                    .source;
                                // The checked demand destination retains the
                                // authored origin even across nested cursors.
                                let owns_origin = mode == ApplicationMode::TupleFinal
                                    || mode == ApplicationMode::Callback
                                        && matches!(drive.family, NativeFamily::Map);
                                if !owns_origin {
                                    return Err(invariant(
                                        span,
                                        "Action map callback has no verified construction origin",
                                    ));
                                }
                                let frame_free =
                                    Eval::application_frame_free(&callback, 1, Some(&output));
                                let value = Self::prepare_action_map(
                                    eval,
                                    (callback, argument),
                                    &signature,
                                    source,
                                    span,
                                    Some(&mut mark),
                                )?;
                                eval.finish_frame_scope(mark, &value, |_| frame_free);
                                eval.record(drive.family.entered());
                                eval.record(drive.family.returned());
                                step = token.accept(self, eval, value)?;
                                continue;
                            }
                            if let Some(demand) =
                                self.checked_core_demand(eval.p, &callback, &signature, span)?
                            {
                                let frame_free =
                                    Eval::application_frame_free(&callback, 1, Some(&output));
                                drive.push_parent(
                                    DemandParent::Native(NativeCallbackReturn {
                                        family: drive.family,
                                        span: drive.span,
                                        token,
                                        mark,
                                        frame_free,
                                    }),
                                    span,
                                )?;
                                eval.record(drive.family.entered());
                                let tail_target = mode == ApplicationMode::TupleFinal;
                                (drive.family, step) = self.prepare_core_demand(
                                    eval,
                                    demand,
                                    (callback, argument),
                                    &signature,
                                    tail_target,
                                    span,
                                )?;
                                drive.span = span;
                                continue;
                            }
                            let target =
                                self.checked_native_callable(eval, &callback, &signature, span)?;
                            let frame_free =
                                Eval::application_frame_free(&callback, 1, Some(&output));
                            let partial = partial_request(&callback);
                            let expected_output = output.clone();
                            let tail = target.filter(|_| !partial).and_then(|target| {
                                self.dynamic_tuple_tail_site(&drive, mode, target)
                                    .map(|(at, mark)| (at, target, mark))
                            });
                            if let Some((at, target, tail_mark)) = tail {
                                mark = tail_mark;
                                self.prepare_return_instance(eval, at, target, span)?;
                            }
                            if captura::saturated_host_constructor(&callback) {
                                eval.record(Event::VmNativeHostConstructorCall);
                            }
                            eval.record(Event::VmIndirectCall);
                            let args = if mode == ApplicationMode::TupleIntermediate
                                && matches!(&callback, V::Fun(fun) if matches!(fun.code, Function::Core(..)))
                            {
                                eval.record(Event::UnaryValueBuffer);
                                CallArgs::Owned(vec![argument])
                            } else {
                                CallArgs::unary(argument)
                            };
                            let pending = eval.prepare_apply(
                                callback,
                                args,
                                Some(CallArgs::unary(input)),
                                Some(output),
                                span,
                                (mode == ApplicationMode::TupleFinal).then_some(&mut mark),
                            )?;
                            if let Some((at, target, _)) = tail {
                                drop(token);
                                drop(reuse);
                                drop(drive);
                                return self
                                    .enter_dynamic_tuple_tail(
                                        eval,
                                        at,
                                        target,
                                        pending,
                                        (mark, frame_free),
                                        span,
                                    )
                                    .map(|()| None);
                            }
                            if let Evaluation::Value(value) = pending {
                                if partial {
                                    eval.record(Event::VmPartialCall);
                                }
                                eval.finish_frame_scope(mark, &value, |_| frame_free);
                                eval.record(drive.family.entered());
                                eval.record(drive.family.returned());
                                step = token.accept(self, eval, value)?;
                                // Immediate native leaves and partial prefixes
                                // resume this loop, never the Rust call stack.
                                continue;
                            }
                            let symbolic_result = match &token {
                                NativePending::Query(pending) => {
                                    Some(pending.symbolic_reshape_body().map_or(
                                        SymbolicCallbackResult::QueryValue,
                                        SymbolicCallbackResult::Reshape,
                                    ))
                                }
                                NativePending::QueryRows(pending) => {
                                    Some(pending.curried_summary_factory(eval.p)?.map_or(
                                        SymbolicCallbackResult::QueryValue,
                                        SymbolicCallbackResult::AggregatePrefix,
                                    ))
                                }
                                NativePending::QueryProfile(pending) => {
                                    Some(if let Some(body) = pending.symbolic_reshape_body() {
                                        SymbolicCallbackResult::Reshape(body)
                                    } else {
                                        pending.curried_summary_factory(eval.p)?.map_or(
                                            SymbolicCallbackResult::QueryValue,
                                            SymbolicCallbackResult::AggregatePrefix,
                                        )
                                    })
                                }
                                _ => None,
                            };
                            let (body, env) = self.native_body(
                                eval,
                                pending,
                                &expected_output,
                                symbolic_result,
                                span,
                            )?;
                            let target = target.ok_or_else(|| {
                                invariant(
                                    span,
                                    "callback-free native leaf attempted authored execution",
                                )
                            })?;
                            (target, body, env, frame_free, true)
                        }
                        NativeCallable::NominalStructure {
                            callback,
                            target,
                            mut prefix,
                            inputs,
                            output,
                        } => {
                            // The checked core wrapper has already paid for its
                            // saturation. Apply the registered method at full arity.
                            prefix.push(argument);
                            let frame_free = Eval::application_frame_free(
                                &callback,
                                prefix.len(),
                                Some(&output),
                            );
                            eval.record(Event::VmDirectCall);
                            let pending = eval.prepare_apply(
                                callback,
                                CallArgs::Owned(prefix),
                                Some(CallArgs::Owned(inputs)),
                                Some(output.clone()),
                                span,
                                None,
                            )?;
                            let (body, env) =
                                self.native_body(eval, pending, &output, None, span)?;
                            (target, body, env, frame_free, true)
                        }
                        NativeCallable::ScalarLift {
                            callback,
                            target,
                            prefix,
                            output,
                        } => {
                            let args = match prefix {
                                ScalarLiftPrefix::Empty => CallArgs::unary(argument),
                                ScalarLiftPrefix::One(first) => CallArgs::Binary([first, argument]),
                                ScalarLiftPrefix::Wide(mut values) => {
                                    values.push(argument);
                                    CallArgs::Owned(values)
                                }
                            };
                            let frame_free =
                                Eval::application_frame_free(&callback, args.len(), Some(&output));
                            eval.record(Event::VmDirectCall);
                            let pending = eval.prepare_apply(
                                callback,
                                args,
                                None,
                                Some(output.clone()),
                                span,
                                None,
                            )?;
                            let (body, env) =
                                self.native_body(eval, pending, &output, None, span)?;
                            (target, body, env, frame_free, true)
                        }
                        NativeCallable::ScalarDyadic {
                            callback,
                            first,
                            second: (second, second_type),
                            output,
                        } => {
                            let signature = Type::Fun(
                                Box::new(first.clone()),
                                Box::new(Type::Fun(
                                    Box::new(second_type.clone()),
                                    Box::new(output.clone()),
                                )),
                            );
                            let (target, _) = captura::checked_user_callable(
                                self.image,
                                eval.p,
                                eval.callable_descriptors.as_deref(),
                                &callback,
                                &signature,
                                span,
                            )?;
                            // This sealed shortcut retains both original call
                            // checkpoints without allocating a partial prefix.
                            // One actual callback packet/activation is attributed
                            // here; the shared helper retains two logical calls.
                            self.preflight_inherited_callable(eval, target, &callback, span)?;
                            eval.record(Event::VmIndirectCall);
                            let tail = self.dynamic_tuple_tail_site(&drive, mode, target);
                            if let Some((at, tail_mark)) = tail {
                                mark = tail_mark;
                                self.prepare_return_instance(eval, at, target, span)?;
                            }
                            let pending = if mode == ApplicationMode::TupleFinal {
                                eval.elide_scalar_prefix(span)?;
                                eval.prepare_apply(
                                    callback,
                                    CallArgs::Binary([argument, second]),
                                    Some(CallArgs::Binary([first, second_type])),
                                    Some(output.clone()),
                                    span,
                                    Some(&mut mark),
                                )?
                            } else {
                                eval.prepare_scalar_dyadic(
                                    &callback,
                                    (argument, &first),
                                    || Ok(second),
                                    &second_type,
                                    &output,
                                    span,
                                )?
                            };
                            if let Some((at, _)) = tail {
                                drop(token);
                                drop(reuse);
                                drop(drive);
                                return self
                                    .enter_dynamic_tuple_tail(
                                        eval,
                                        at,
                                        target,
                                        pending,
                                        (mark, true),
                                        span,
                                    )
                                    .map(|()| None);
                            }
                            let (Evaluation::Next(body, env) | Evaluation::Guarded(body, env)) =
                                pending
                            else {
                                return Err(invariant(
                                    span,
                                    "scalar dyadic callback changed its preparation protocol",
                                ));
                            };
                            let actual = eval.type_at(&eval.p.node(body).ty, env);
                            if !crate::hir::executable::equivalent_type(&actual, &output)
                                || actual.find_map(Type::variable_id).is_some()
                            {
                                return Err(invariant(
                                    span,
                                    "scalar dyadic callback changed output",
                                ));
                            }
                            (target, body, env, true, true)
                        }
                    };
                    if verify_body && self.image.body(body) != Some(target) {
                        return Err(invariant(
                            span,
                            "native demand callback resolved to a different body",
                        ));
                    }
                    // Capture frame-free evidence before the callback can tail-transfer
                    // and retire its original lexical evidence scope.
                    let frame_free = frame_free || eval.frame_free_at(&eval.p.node(body).ty, env);
                    let mut packet = match reuse.take() {
                        Some(packet) => packet,
                        None => Box::new(NativeReturn {
                            destination: drive.destination,
                            family: drive.family,
                            site_span: drive.span,
                            awaiting: None,
                            _storage: resources::reserve(NATIVE_RETURN_CHARGE)
                                .map_err(|why| error(span, why))?,
                        }),
                    };
                    packet.family = drive.family;
                    packet.site_span = drive.span;
                    let register_base = self.regs.len();
                    let scope_base = self.scopes.len();
                    let next = self.image.start(target, env, register_base, scope_base);
                    packet.awaiting = Some((
                        std::mem::replace(&mut self.active, next),
                        token,
                        CallbackLease {
                            mark,
                            frame_free,
                            register_base,
                            scope_base,
                            parents: drive.parents.take(),
                        },
                    ));
                    self.entering_mark = Some(eval.frames.len());
                    self.returns.push_demand(packet, span)?;
                    if !verify_body {
                        eval.record(Event::VmStreamCallbackTicketEnter);
                    }
                    eval.record(drive.family.entered());
                    return Ok(None);
                }
            }
        }
    }

    fn native_body(
        &mut self,
        eval: &Eval<'_>,
        pending: Evaluation,
        expected_output: &Type,
        symbolic_result: Option<SymbolicCallbackResult>,
        span: Span,
    ) -> R<(ExprId, usize)> {
        let (body, env) = match pending {
            Evaluation::Next(body, env) | Evaluation::Guarded(body, env) => (body, env),
            Evaluation::ShapeReturn(body, env, guard) => {
                self.hold_shape_return(self.returns.depth() + 1, guard)?;
                eval.record(Event::VmShapeCall);
                (body, env)
            }
            Evaluation::Value(_) | Evaluation::SelectedArm { .. } => {
                return Err(invariant(
                    span,
                    "native callback lost its verified authored body",
                ));
            }
        };
        let actual_output = eval.type_at(&eval.p.node(body).ty, env);
        let resolved = crate::hir::executable::equivalent_type(&actual_output, expected_output)
            && actual_output.find_map(Type::variable_id).is_none();
        // These continuations recheck the table or closure on resume.
        let verified_shape = match symbolic_result {
            Some(SymbolicCallbackResult::Reshape(expected)) => {
                expected == body
                    && matches!(
                        (&actual_output, expected_output),
                        (Type::Table(_), Type::Table(_))
                    )
            }
            Some(SymbolicCallbackResult::AggregatePrefix(expected)) => {
                let summary_arrow = |ty: &Type| {
                    matches!(ty, Type::Fun(table, row)
                        if matches!(table.as_ref(), Type::Table(_)) && row.frame_free())
                };
                expected == body && summary_arrow(&actual_output) && summary_arrow(expected_output)
            }
            Some(SymbolicCallbackResult::QueryValue) | None => false,
        };
        let verified_symbolic_result = verified_shape
            && crate::hir::executable::signature_instance_in(
                Some(eval.p),
                expected_output,
                &actual_output,
            )
            && crate::hir::executable::signature_instance_in(
                Some(eval.p),
                &actual_output,
                expected_output,
            );
        if !resolved
            && !verified_symbolic_result
            && !(matches!(symbolic_result, Some(SymbolicCallbackResult::QueryValue))
                && crate::hir::executable::equivalent_value_template(
                    eval.p,
                    &actual_output,
                    expected_output,
                ))
        {
            return Err(invariant(
                span,
                "native callback return changed its checked type instance",
            ));
        }
        Ok((body, env))
    }

    fn dynamic_tuple_tail_site(
        &self,
        drive: &DemandDrive,
        mode: ApplicationMode,
        target: FunctionId,
    ) -> Option<(Pc, usize)> {
        if mode != ApplicationMode::TupleFinal
            || self.active_is_action()
            || self.scopes.len().checked_sub(1) != Some(self.active.scopes_base)
            || drive
                .parents
                .as_ref()
                .is_some_and(|parents| !parents.entries.is_empty())
        {
            return None;
        }
        let caller = self.active.function;
        let at = Pc(drive.destination.resume.0.checked_sub(1)?);
        let image = &self.image.code;
        let evidence = image.functions[caller.0 as usize].has_type_evidence()
            || image.functions[target.0 as usize].has_type_evidence();
        let site = if evidence {
            image.instantiated_return_site(caller, at, target)
        } else {
            image.return_site(caller, at, target)
        }?;
        (site.dest == drive.destination.dest).then_some((at, self.scopes.last()?.mark))
    }

    fn enter_dynamic_tuple_tail(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        target: FunctionId,
        pending: Evaluation,
        (mark, frame_free): (usize, bool),
        span: Span,
    ) -> R<()> {
        let (body, env, guarded, shape) = match pending {
            Evaluation::Next(body, env) => (body, env, false, None),
            Evaluation::Guarded(body, env) => (body, env, true, None),
            Evaluation::ShapeReturn(body, env, shape) => {
                eval.record(Event::VmShapeCall);
                (body, env, false, Some(shape))
            }
            _ => {
                return Err(invariant(
                    span,
                    "dynamic tuple tail lost its verified authored body",
                ))
            }
        };
        if self.image.body(body) != Some(target) {
            return Err(invariant(
                span,
                "dynamic tuple tail resolved to a different body",
            ));
        }
        self.enter_checked_call(
            eval,
            target,
            env,
            at,
            (mark, guarded, frame_free, shape),
            span,
        )
    }

    #[inline(never)]
    pub(super) fn return_demand(
        &mut self,
        eval: &mut Eval<'_>,
        mut packet: Box<NativeReturn>,
        value: V,
        span: Span,
    ) -> R<()> {
        let destination = packet.destination;
        let (caller, token, lease) = packet
            .awaiting
            .take()
            .filter(|(caller, _, lease)| {
                caller.function == destination.caller
                    && caller.pc == destination.resume
                    && lease.register_base == self.active.base
                    && lease.scope_base == self.active.scopes_base
            })
            .ok_or_else(|| invariant(span, "native demand callback returns to a foreign owner"))?;
        if self.active_is_action() {
            return Err(invariant(
                span,
                "action attempted to resume a native demand callback",
            ));
        }
        eval.finish_frame_scope(lease.mark, &value, |_| lease.frame_free);
        self.regs.truncate(self.active.base);
        self.active = caller;
        let family = packet.family;
        eval.record(family.returned());
        let step = token.accept(self, eval, value)?;
        let site_span = packet.site_span;
        if let Some((cursor, at)) = self.drive_native(
            eval,
            DemandDrive {
                destination,
                family,
                span: site_span,
                parents: lease.parents,
            },
            step,
            Some(packet),
        )? {
            self.advance_context(eval, destination, cursor, at)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod cross_tests;
