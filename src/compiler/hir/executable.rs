//! Private, typed register image derived from independently admitted HIR.
//! Registrum optionally executes the verified scalar image.
mod action;
mod call_evidence;
mod constructor_evidence;
mod empty_query;
mod passive_print;
pub(crate) use empty_query::{
    bundle_instance, checked_closed_query_suffix, EmptyQueryApplication, EmptyQueryCallbackSource,
    EmptyQueryCallbackStage, EmptyQueryJoin, EmptyQueryMapper, EmptyQueryMapperApplication,
    EmptyQueryPlan, EmptyQueryReturn, EmptyQuerySuffixApplication, EmptyQueryTupleLimit,
    OrdinaryQueryCall, OrdinaryQueryLink, OrdinaryQueryPlan, QueryJoinInput, QueryJoinSite,
    QueryPlanAnchor, QueryTableClass,
};
mod empty_table_observer;
pub(crate) use empty_table_observer::EmptyTableObserver;
mod evidence_scope;
mod table_layouts;
mod table_operand;
pub(crate) use constructor_evidence::ConstructorEvidence;
pub(crate) use evidence_scope::{TypeEvidenceCapture, TypeEvidenceKind};
mod captura;
pub(crate) use call_evidence::{CallWitness, EvidenceSite};
mod host_leaf;

use action::{action_force_type, PlainAction};
pub(crate) use action::{finalization_body, ContextSite};
use startup::StartupImport;
mod lower;
pub(crate) mod ownership;
mod query_site;
mod ready_packed;
mod scalar_evidence;
mod scalar_lift_site;
pub(crate) use ready_packed::ReadyPackedEntry;
pub(crate) use scalar_lift_site::ScalarLiftSite;
mod seeded_graph;
mod shape_call;
mod spectral_site;
pub(crate) use spectral_site::SpectralSite;
mod startup;
mod stream_site;
pub(crate) use stream_site::StreamSite;
mod transfer;
mod tuple_call;
pub(crate) use tuple_call::TuplePlan;
mod map_site;
mod nominal_structure_site;
pub(crate) use map_site::{
    action_map_reference, eager_map_reference, method_signature, nominal_method_arrow, MapSite,
    WitnessedContextSite,
};
pub(crate) use nominal_structure_site::NominalStructureSite;
mod structural_fold_site;
pub(crate) use structural_fold_site::StructuralFoldSite;
mod ordered_traversal_site;
pub(crate) use ordered_traversal_site::OrderedTraversalSite;
mod axis_reduction_site;
mod derived_contraction_site;
pub(crate) use derived_contraction_site::DerivedContractionSite;
mod cell_map_site;
pub(crate) use axis_reduction_site::AxisReductionSite;
mod multi_input_site;
pub(crate) use multi_input_site::MultiInputSite;
mod pairwise_site;
pub(crate) use cell_map_site::CellMapSite;
mod context_traversal_site;
mod dictionary_site;
mod numerical_site;
mod partial_context_site;
mod sequence_applicative_site;
mod sort_site;
mod window_map_site;
pub(crate) use context_traversal_site::ContextTraversalSite;
pub(crate) use dictionary_site::DictionarySite;
pub(crate) use numerical_site::NumericalSite;
pub(crate) use pairwise_site::PairwiseSite;
pub(crate) use partial_context_site::PartialContextSite;
pub(crate) use sequence_applicative_site::SequenceApplicativeSite;
pub(crate) use sort_site::SortSite;
pub(crate) use window_map_site::WindowMapSite;
mod window_column_site;
pub(crate) use window_column_site::WindowColumnSite;
mod seq_bind_site;
pub(crate) use seq_bind_site::SeqBindSite;
mod join_site;
pub(crate) use join_site::JoinSite;
mod filter_site;
pub(crate) use filter_site::{FilterMode, FilterSite};
mod distinct_by_site;
pub(crate) use distinct_by_site::DistinctBySite;
mod group_summary_site;
pub(crate) use group_summary_site::GroupSummarySite;
mod group_site;
pub(crate) use group_site::GroupSite;
mod table_reshape_site;
pub(crate) use table_reshape_site::TableReshapeSite;
mod table_select_site;
pub(crate) use table_select_site::TableSelectSite;
mod record_update_site;
pub(crate) use record_update_site::RecordUpdateSite;
mod sequence_reduction_site;
pub(crate) use sequence_reduction_site::SequenceReductionSite;
mod collection_reference;
pub(crate) use collection_reference::CollectionReference;
mod iterate_site;
pub(crate) use iterate_site::IterateSite;
mod native_callable;
pub(crate) use native_callable::NativeCallableContract;
mod native_prefix;
pub(crate) use native_prefix::NativePrefixSite;
mod traversal_site;
pub(crate) use traversal_site::TraversalSite;

pub(crate) use transfer::ReturnSite;

pub(crate) use host_leaf::HostLeafSite;
pub(crate) use query_site::{
    window_signature as query_window_signature, QuerySite, QUERY_DEMAND_PLAN_LIMIT,
};
pub(crate) use shape_call::ShapeSite;
pub(crate) use startup::{ExecutableStartup, StartupStep, VerifiedStartup};
mod verify;

#[cfg(test)]
mod action_form_tests;
#[cfg(test)]
mod captura_tests;
#[cfg(test)]
mod closed_data_tests;
#[cfg(test)]
mod constructio_tests;
#[cfg(test)]
mod exceptio_tests;
#[cfg(test)]
mod generic_tests;
#[cfg(test)]
mod impulsus;
#[cfg(test)]
mod leaf_pair;
#[cfg(test)]
mod ordinary_dense_read_tests;
#[cfg(test)]
mod ordinary_negate_tests;
#[cfg(test)]
mod seeded_tests;
#[cfg(test)]
mod tests;

use super::{
    CaptureSite, CoreOp, Definition, ExecutionIr, ExprId, ExprKind, HirProgram, LayoutId, LiftMode,
    Literal, Span, Step, Target,
};
use crate::{
    core::operation::Operation,
    hir_eval::phase_detail,
    parser::SyntaxId,
    resolve::SymbolId,
    types::{Prim, Type},
    Error,
};

// Image offsets, including one-past-the-end function and code offsets,
// fit in u32. Leave room for the synthetic entry after source-owned bodies.
const MAX_IMAGE_ENTRIES: usize = u32::MAX as usize;
const MAX_NODES: usize = MAX_IMAGE_ENTRIES - 1;
const MAX_CODE: usize = MAX_IMAGE_ENTRIES;
const MAX_ROOT_LOCALS: usize = 16;
pub(crate) const MAX_ROOT_LOCAL_REGISTERS: usize = 64;
pub(crate) const MAX_ROOT_LOCAL_DEPTH: usize = 16;
// Both authored blocks keep their scopes live at an explicit force.
const MAX_SUSPENDED_BODY_DEPTH: usize = MAX_ROOT_LOCAL_DEPTH / 2;
// Keep the legacy Preview action cohort at its original depth.
const MAX_PREVIEW_ACTION_DEPTH: usize = 48;

// Lowering and verification follow the checked expression tree. Reserve
// native headroom before each recursive step, including in small-stack
// embeddings. The checked arena and image dimensions bound the traversal.
fn with_expression_stack<T>(visit: impl FnOnce() -> T) -> T {
    stacker::maybe_grow(128 * 1024, 1024 * 1024, visit)
}

const SCALARS: [Prim; 9] = [
    Prim::N,
    Prim::Z,
    Prim::Q,
    Prim::D,
    Prim::R,
    Prim::B,
    Prim::C,
    Prim::Unit,
    Prim::Cx,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ty {
    Never,
    Scalar(u8),
    Callable(u32),
    Whole(u32),
    Suspended(u8),
    ScalarResult { success: u8, failure: u8 },
    Variable(u32),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Reg(pub(crate) u32);

impl Reg {
    fn new(index: usize) -> Option<Self> {
        Some(Self(u32::try_from(index).ok()?))
    }

    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Pc(pub(crate) u32);
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct FunctionId(pub(crate) u32);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct GlobalSlot(pub(crate) u32);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CallId(pub(crate) u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Origin {
    Named {
        group: u32,
        slot: u32,
    },
    /// A zero-arity eager value; not a callable target or reference island.
    Initializer {
        group: u32,
        slot: u32,
    },
    Scoped {
        scope: ExprId,
        step: u32,
    },
    Anonymous(ExprId),
    /// The body of one independently admitted arm, not its pattern or scrutinee.
    MatchArm {
        scope: ExprId,
        arm: u32,
    },
    /// The handler body for one typed failure, never the protected computation.
    RecoveryArm {
        scope: ExprId,
        arm: u32,
    },
    Entry,
    RootActionTail {
        scope: ExprId,
    },
    NestedActionBody {
        scope: ExprId,
    },
    ActionBody {
        scope: ExprId,
    },
}

impl Origin {
    pub(crate) fn definition(self, source: &HirProgram) -> Option<&Definition> {
        match self {
            Self::Named { group, slot } => source.groups.get(group as usize)?.get(slot as usize),
            Self::Initializer { group, slot } => source
                .groups
                .get(group as usize)?
                .get(slot as usize)
                .filter(|def| def.formals.is_empty()),
            Self::Scoped { scope, step } => match &source.arena.get(scope.0)?.kind {
                ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } => {
                    match steps.get(step as usize)? {
                        Step::Define(def) if !def.formals.is_empty() => Some(def),
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn formals(self, source: &HirProgram) -> Option<&[SymbolId]> {
        if let Self::Anonymous(expr) = self {
            let ExprKind::Closure { formals, .. } = &source.arena.get(expr.0)?.kind else {
                return None;
            };
            return Some(formals);
        }
        Some(&self.definition(source)?.formals)
    }

    fn capture_site(self, body: ExprId) -> Option<CaptureSite> {
        match self {
            Self::Anonymous(expr) | Self::ActionBody { scope: expr } => {
                Some(CaptureSite::Expression(expr))
            }
            Self::Scoped { .. } => Some(CaptureSite::CallableBody(body)),
            _ => None,
        }
    }
}

/// The exact authored suspension and its admitted body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ActionBlock {
    pub(crate) scope: ExprId,
    pub(crate) function: FunctionId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Entry {
    Scalar(FunctionId),
    /// A checked closed suspension and its separately callable scalar tail.
    ClosedAction {
        scope: ExprId,
        tail: FunctionId,
    },
    /// Other authored suspended entries keep the reference route.
    Reference(ExprId),
}

/// A strict reducer has two separately admitted unary application edges.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SeededTarget {
    pub(crate) function: FunctionId,
    pub(crate) bound: u16,
    pub(crate) shaped: bool,
    pub(crate) returns_shape: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SeededPath {
    pub(crate) prefix: SeededTarget,
    pub(crate) element: SeededTarget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SeededPlan {
    pub(crate) mode: super::SeededMode,
    pub(crate) first: SeededPath,
    pub(crate) alternate: Option<SeededPath>,
}

impl SeededPlan {
    pub(crate) fn paths(self) -> impl Iterator<Item = SeededPath> {
        std::iter::once(self.first).chain(self.alternate)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CapturedTarget {
    pub(crate) function: FunctionId,
    pub(crate) bound: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Callee {
    Scalar(CoreOp),
    ScalarLift(ScalarLiftSite),
    Native(super::NativeKernelSite),
    Seeded(SeededPlan),
    Context(ContextSite),
    Stream(StreamSite),
    Query(QuerySite),
    Traversal(TraversalSite),
    Map(MapSite),
    NominalMethod(FunctionId),
    NominalStructure(NominalStructureSite),
    StructuralFold(StructuralFoldSite),
    OrderedTraversal(OrderedTraversalSite),
    WitnessedContext(WitnessedContextSite),
    Sort(SortSite),
    WindowMap(WindowMapSite),
    PartialContext(PartialContextSite),
    SequenceApplicative(SequenceApplicativeSite),
    DictionaryComprehension(DictionarySite),
    ContextTraversal(ContextTraversalSite),
    Numerical(NumericalSite),
    Pairwise(PairwiseSite),
    CellMap(CellMapSite),
    AxisReduction(AxisReductionSite),
    DerivedContraction(DerivedContractionSite),
    MultiInput(MultiInputSite),
    SeqBind(SeqBindSite),
    Join(JoinSite),
    Filter(FilterSite),
    SequenceReduction(SequenceReductionSite),
    Iterate(IterateSite),
    RecordUpdate(RecordUpdateSite),
    TableSelect(TableSelectSite),
    TableReshape(TableReshapeSite),
    DistinctBy(DistinctBySite),
    GroupSummary(GroupSummarySite),
    Group(GroupSite),
    WindowColumn(WindowColumnSite),
    Spectral(SpectralSite),
    Direct(FunctionId),
    Shaped(ShapeSite),
    WithEvidence(EvidenceSite),
    Indirect,
    NativePrefix(NativePrefixSite),
    CapturedIndirect { function: FunctionId, bound: u16 },
    CapturedChoice([CapturedTarget; 2]),
    StagedTuple(TuplePlan),
}

impl Callee {
    pub(crate) fn direct_function(self) -> Option<FunctionId> {
        match self {
            Self::Direct(function) => Some(function),
            Self::ScalarLift(site) => site.target,
            Self::Shaped(site) => Some(site.target),
            Self::WithEvidence(site) => Some(site.function),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Binding {
    Formal(Reg),
    Global(GlobalSlot),
    Lexical(SymbolId),
    Capture { slot: u8, symbol: SymbolId },
}

/// Staged structural construction. The located source owns each stage and
/// determines the ordered labels/key origins independently of runtime values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Aggregate {
    Sequence,
    Record,
    Dictionary,
}

impl Aggregate {
    fn accepts_child(
        self,
        actual: &Type,
        expected: &Type,
        owner: Option<Origin>,
        complete: bool,
    ) -> bool {
        // Equivalent field layouts keep the original value and field order
        // through packing.
        actual == expected
            || (complete
                || self == Self::Sequence
                    && matches!(owner, Some(Origin::Initializer { .. }))
                    && matches!(expected, Type::Record(row) if row.tail.is_none()))
                && equivalent_type(actual, expected)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Part {
    Value,
    Key,
}

type AggregateStage = (u32, Part, ExprId);

fn aggregate_stages(
    node: &super::ExprNode,
) -> Option<(Aggregate, u32, impl Iterator<Item = AggregateStage> + '_)> {
    let (kind, width) = match &node.kind {
        ExprKind::Sequence(items) => (Aggregate::Sequence, items.len()),
        ExprKind::Record(fields) => (Aggregate::Record, fields.len()),
        ExprKind::Dictionary(entries) => (Aggregate::Dictionary, entries.len()),
        _ => return None,
    };
    let width = u32::try_from(width).ok()?;
    let stages = (0..width).flat_map(move |index| {
        let slot = index as usize;
        match &node.kind {
            ExprKind::Sequence(items) => [Some((index, Part::Value, items[slot])), None],
            ExprKind::Record(fields) => [Some((index, Part::Value, fields[slot].1)), None],
            ExprKind::Dictionary(entries) => {
                let (key, value) = entries[slot];
                [
                    Some((index, Part::Key, key)),
                    Some((index, Part::Value, value)),
                ]
            }
            _ => unreachable!("checked aggregate owner"),
        }
        .into_iter()
        .flatten()
    });
    Some((kind, width, stages))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Construct {
    OpenBlock(LayoutId),
    OpenPipelineStage {
        stage: u32,
        layout: LayoutId,
        operand: Reg,
    },
    InstallCallable {
        step: u32,
        slot: u32,
    },
    PrepareBinding {
        slot: u32,
        span: Span,
    },
    PublishBinding {
        slot: u32,
        operand: Reg,
        span: Span,
    },
    Discard(Reg),
    TailBlock,
    LeaveBlock,
    EmptyBlock(Reg),
    Begin {
        kind: Aggregate,
        width: u32,
    },
    Push {
        index: u32,
        part: Part,
        operand: Reg,
    },
    Complete(Reg),
    Variant {
        dest: Reg,
        constructor: SymbolId,
        fields: OperandWindow,
    },
    Text(Reg),
    /// Capture an action as data; no executable force target is implied.
    SuspendInert(Reg),
}

fn pipeline_prefix<'a>(
    source: &HirProgram,
    node: &'a super::ExprNode,
) -> Option<(&'a [super::PipelineStage], bool)> {
    let ExprKind::Pipeline(stages) = &node.kind else {
        return None;
    };
    let reached = stages
        .iter()
        .position(|stage| source.node(stage.expr).ty == Type::Never)
        .map_or(stages.len(), |index| index + 1);
    let prefix = &stages[..reached];
    let last = source.node(prefix.last()?.expr);
    equivalent_type(&last.ty, &node.ty).then_some((prefix, reached == stages.len()))
}

/// An authored closure creation or named reification, with no HIR execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Capture {
    Make {
        dest: Reg,
        body: ExprId,
    },
    Reify {
        dest: Reg,
        symbol: SymbolId,
    },
    NominalMethod {
        dest: Reg,
        method: SymbolId,
        function: FunctionId,
    },
    WitnessedMethod {
        dest: Reg,
        head: u32,
    },
    JoinKey {
        dest: Reg,
    },
    Native {
        dest: Reg,
    },
    /// A verified stored native reference whose future formal witnesses a residual row.
    NativeTemplate {
        dest: Reg,
    },
    Pure {
        dest: Reg,
        operand: Reg,
        head: u32,
    },
}

/// Source-bound edges reconstructed independently from the admitted HIR.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ControlEdge {
    Arm {
        index: u32,
        value: Reg,
        next: Pc,
    },
    UnwrapSuccess {
        value: Reg,
        dest: Reg,
        join: Pc,
    },
    Exhausted,
    Open {
        layout: LayoutId,
        dest: Reg,
        join: Pc,
        floor: Reg,
    },
    Success {
        value: Reg,
        dest: Reg,
    },
    Raise {
        payload: Reg,
    },
    Propagate {
        value: Reg,
        dest: Reg,
    },
}

/// Whole plain-action transfer; the running value carries its authored owner,
/// never an executable address. Body marks the verified fresh block layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ActionInstruction {
    Body(LayoutId),
    Suspend { dest: Reg, function: FunctionId },
    Force { dest: Reg, action: Reg },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Instruction {
    /// Begin an authored expression; the future machine charges it here.
    Enter,
    /// Start the selected wildcard recovery body, after allocating its frame.
    EnterRecoveryArm,
    Constant {
        dest: Reg,
    },
    Read {
        dest: Reg,
        binding: Binding,
    },
    Construct(Construct),
    Capture(Capture),
    Control(ControlEdge),
    Action(ActionInstruction),
    PrepareRootLocal {
        slot: u16,
        span: Span,
    },
    StoreRootLocal {
        slot: u16,
        source: Reg,
        span: Span,
    },
    /// A checked payload allocation spanning all the authored children.
    BeginTuple {
        width: u16,
    },
    PushTuple {
        child: Reg,
    },
    FinishTuple {
        dest: Reg,
    },
    /// Project one independently checked step through closed tuple/record data.
    Project {
        dest: Reg,
        operand: Reg,
        field_slot: u8,
    },
    ReadRootLocal {
        dest: Reg,
        slot: u16,
    },
    SuspendBlock {
        dest: Reg,
        function: FunctionId,
    },
    ForceBlock {
        dest: Reg,
        action: Reg,
        function: FunctionId,
    },
    ConstructHostLeaf {
        dest: Reg,
        site: HostLeafSite,
    },
    ForceHostLeaf {
        dest: Reg,
        action: Reg,
        site: HostLeafSite,
    },
    Reference {
        dest: Reg,
        function: FunctionId,
    },
    /// Read/check the callable shell before any authored operand.
    Resolve(CallId),
    Call {
        dest: Reg,
        site: CallId,
        /// Only a saturated Flux call with an independently supported result can
        /// replace its Finish with the checked result. None keeps Finish.
        resume: Option<Pc>,
    },
    /// Apply the admitted, pure Result constructor after its scalar operand.
    WrapScalarResult {
        dest: Reg,
        payload: Reg,
    },
    /// At a root tail, return success directly or enter the exact fallback.
    RecoverScalarResult {
        dest: Reg,
        result: Reg,
        handler: ExprId,
        success: Pc,
    },
    BranchFalse {
        cond: Reg,
        next: Pc,
    },
    /// Complete the expression with its payload or continue to the authored default.
    OptionalDefault {
        stored: Reg,
        dest: Reg,
        join: Pc,
    },
    /// The selected arm is a tail transition, not an extra evaluation frame.
    TailArm,
    /// Move an already checked value without additional authored work.
    Move {
        dest: Reg,
        source: Reg,
    },
    Jump(Pc),
    Finish(Reg),
    Return(Reg),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Located {
    pub(crate) source: ExprId,
    pub(crate) op: Instruction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Source {
    syntax: SyntaxId,
    span: Span,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CallSite {
    pub(crate) callee: Callee,
    pub(crate) operands: OperandWindow,
    pub(crate) lift: Option<LiftMode>,
    pub(crate) evidence: Option<Operation>,
    pub(crate) empty_table_observer: Option<EmptyTableObserver>,
    pub(crate) empty_table_materializer: Option<ExprId>,
    pub(crate) empty_query_application: Option<EmptyQueryApplication>,
    symbolic_query_return: Option<EmptyQueryReturn>,
    native_prefix_return: Option<ExprId>,
    empty_extension_return: Option<ExprId>,
    table_materializer_return: Option<ExprId>,
    table_operand_return: Option<TableOperandReturn>,
    predicate_return: Option<ExprId>,
    pub(crate) deferred_extension: Option<DeferredExtensionSite>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DeferredExtensionSite {
    pub(crate) callee_body: ExprId,
    pub(crate) result: DeferredExtensionResult,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DeferredExtensionResult {
    Closure(ExprId),
    Table(ExprId),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum TableValueKind {
    Empty,
    AbsentOptionals,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TableOperandReturn {
    pub(crate) origin: ExprId,
    pub(crate) kind: TableValueKind,
}

/// Child destinations are consecutive, even when computing an operand
/// itself requires non-consecutive scratch registers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OperandWindow {
    first: Reg,
    width: u16,
}
impl OperandWindow {
    fn new(first: usize, width: usize) -> Option<Self> {
        Reg::new(first.checked_add(width.saturating_sub(1))?)?;
        Some(Self {
            first: Reg::new(first)?,
            width: u16::try_from(width).ok()?,
        })
    }
    pub(crate) fn len(self) -> usize {
        usize::from(self.width)
    }
    pub(crate) fn iter(self) -> impl ExactSizeIterator<Item = Reg> {
        (0..self.width).map(move |offset| Reg(self.first.0 + u32::from(offset)))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Function {
    pub(crate) origin: Origin,
    pub(crate) start: Pc,
    end: Pc,
    pub(crate) arity: u16,
    result: Ty,
    registers: Box<[Ty]>,
    pub(crate) variables: Box<[u32]>,
    pub(crate) constructor_variables: Box<[u32]>,
    pub(crate) inherited: Box<[TypeEvidenceCapture]>,
    pub(crate) constructors: Box<[ConstructorEvidence]>,
    pub(crate) inherited_constructors: Box<[ConstructorEvidence]>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Group {
    first: FunctionId,
    end: FunctionId,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ExecutableModule {
    pub(crate) code: Vec<Located>,
    pub(crate) functions: Vec<Function>,
    /// Install callable shells before each group's eager initializers.
    groups: Vec<Group>,
    islands: bool,
    // A claim rederived against every authored callable by the independent
    // verifier. It supplies invocation capability, never action ownership.
    complete_callables: bool,
    startup_claim: startup::StartupClaim,
    // Exact values supplied by a separately verified startup, never executable
    // transfers. Only an explicitly composed Action image can have imports.
    action_imports: Vec<StartupImport>,
    factory_forces: Vec<action::FactoryForce>,
    dynamic_forces: bool,
    pub(crate) globals: Vec<FunctionId>,
    entry: Option<Entry>,
    pub(crate) sites: Vec<CallSite>,
    types: [Prim; SCALARS.len()],
    callable_types: Vec<Type>,
    whole_types: Vec<Type>,
    sources: Vec<Source>,
    empty_query_callbacks: Vec<EmptyQueryCallbackStage>,
    empty_query_joins: Vec<EmptyQueryJoin>,
    ordinary_query_links: Vec<OrdinaryQueryLink>,
}

impl Function {
    pub(crate) fn has_type_evidence(&self) -> bool {
        self.has_signature_evidence()
            || !self.inherited.is_empty()
            || !self.inherited_constructors.is_empty()
    }

    pub(crate) fn has_signature_evidence(&self) -> bool {
        !self.variables.is_empty() || !self.constructor_variables.is_empty()
    }

    pub(crate) fn constructor(&self, head: u32) -> Option<ConstructorEvidence> {
        self.constructors
            .iter()
            .chain(&self.inherited_constructors)
            .copied()
            .find(|entry| entry.head == head)
    }

    pub(crate) fn register_count(&self) -> usize {
        self.registers.len()
    }
}

/// Shared type-domain check; the verifier still establishes ownership, scope,
/// expression structure and every emitted slot independently.
fn island_signature<'a>(
    declared: &'a Type,
    formals: usize,
    structural_evidence: bool,
    mut whole: impl FnMut(&'a Type) -> Option<Ty>,
) -> Option<(Vec<Ty>, Ty, Vec<u32>)> {
    if formals == 0
        || u16::try_from(formals).is_err()
        || !crate::types::admissible_owned_type(declared)
    {
        return None;
    }
    let mut ty = declared;
    let mut input = Vec::with_capacity(formals);
    let mut variables = if structural_evidence {
        signature_variables(declared)
    } else {
        Vec::new()
    };
    let mut slot = |ty: &'a Type| {
        scalar(ty).or_else(|| {
            if let Type::Var(id) = ty {
                if !variables.contains(id) {
                    variables.push(*id);
                }
                return Some(Ty::Variable(*id));
            }
            whole(ty)
        })
    };
    for _ in 0..formals {
        let Type::Fun(argument, tail) = ty else {
            return None;
        };
        input.push(slot(argument)?);
        ty = tail;
    }
    let result = slot(ty)?;
    if !variables.is_empty()
        && !structural_evidence
        && !matches!(
            super::EvidencePlan::checked(declared, formals),
            super::EvidencePlan::Compact(_)
        )
    {
        return None;
    }
    variables.sort_unstable();
    Some((input, result, variables))
}

fn template_variables(ty: &Type) -> Vec<u32> {
    collect_variables(ty, false)
}

fn signature_variables(ty: &Type) -> Vec<u32> {
    collect_variables(ty, true)
}

fn available_signature_evidence(
    ty: &Type,
    variables: &[u32],
    inherited: &[TypeEvidenceCapture],
) -> bool {
    ty.find_map(|part| {
        let (variable, kind) = match part {
            Type::Var(id) => (*id, TypeEvidenceKind::Type),
            Type::Record(row) => (row.tail?, TypeEvidenceKind::Row),
            _ => return None,
        };
        (!variables.contains(&variable)
            && !inherited
                .iter()
                .any(|entry| entry.variable == variable && entry.kind == kind))
        .then_some(())
    })
    .is_none()
}

fn collect_variables(ty: &Type, rows: bool) -> Vec<u32> {
    let mut variables = Vec::new();
    ty.visit(|part| {
        let id = match part {
            Type::Var(id) => Some(*id),
            Type::Record(row) if rows => row.tail,
            _ => None,
        };
        if let Some(id) = id {
            if !variables.contains(&id) {
                variables.push(id);
            }
        }
    });
    variables.sort_unstable();
    variables
}

/// Ordinary value variables use the same structural evidence fitter as HIR.
/// Constructor-head variables and open rows keep their separate witness proofs.
pub(crate) fn generic_value_template(ty: &Type) -> bool {
    if !crate::types::admissible_owned_type(ty)
        || ty
            .find_map(|part| {
                (part.constructor_variable_id().is_some()
                    || matches!(part, Type::Record(crate::types::Row { tail: Some(_), .. })))
                .then_some(())
            })
            .is_some()
    {
        return false;
    }
    let variables = template_variables(ty);
    if variables.is_empty() {
        return false;
    }
    let mut table_rows = std::collections::BTreeSet::new();
    ty.visit(|part| {
        if let Type::Table(row) = part {
            if let Type::Var(id) = row.as_ref() {
                table_rows.insert(*id);
            }
        }
    });
    // A unit is a useful witness for a value variable, but cannot be a
    // table row. Use an empty tuple to test the template's representation;
    // each actual invocation still checks its own row type.
    let arguments: Vec<_> = variables
        .iter()
        .map(|id| {
            if table_rows.contains(id) {
                Type::Tuple(Vec::new())
            } else {
                Type::Prim(Prim::Unit)
            }
        })
        .collect();
    Type::instantiate_templates(std::slice::from_ref(ty), &variables, &arguments)
        .is_some_and(|closed| vm_whole_type(&closed[0], true))
}

/// Two checked value types may name an unresolved ordinary parameter
/// differently. Preserve both the concrete parts and the sharing of parameters.
pub(crate) fn equivalent_value_template(source: &HirProgram, a: &Type, b: &Type) -> bool {
    equivalent_type(a, b)
        || generic_value_template(a)
            && generic_value_template(b)
            && signature_instance_in(Some(source), a, b)
            && signature_instance_in(Some(source), b, a)
}

/// Prove one checked signature is an instantiation, including repeated
/// variables. This never derives types from runtime value tags.
#[cfg(test)]
pub(crate) fn signature_instance(pattern: &Type, actual: &Type) -> bool {
    signature_instance_in(None, pattern, actual)
}

pub(crate) fn signature_instance_in(
    source: Option<&HirProgram>,
    pattern: &Type,
    actual: &Type,
) -> bool {
    use crate::types::{ConstructorHead as H, ConstructorHeadRef as R};
    use std::collections::BTreeMap;

    fn fit<'a>(
        source: Option<&HirProgram>,
        pattern: &Type,
        actual: &'a Type,
        bindings: &mut BTreeMap<u32, &'a Type>,
        heads: &mut BTreeMap<u32, R<'a>>,
        rows: &mut BTreeMap<u32, crate::types::Row>,
    ) -> bool {
        let head_matches = |heads: &mut BTreeMap<u32, R<'a>>, id, head| {
            super::validate::same_head(*heads.entry(id).or_insert(head), head)
        };
        match (pattern, actual) {
            (Type::ApplyCtor(id, item), actual) => {
                let Some((head, payload)) = actual.constructor_parts(|owner| {
                    source?.nominal_payload_positions.get(owner).copied()
                }) else {
                    return false;
                };
                (source.is_some() || !matches!(head, R::Named(_) | R::NamedFixed(..)))
                    && head_matches(heads, *id, head)
                    && fit(source, item, payload, bindings, heads, rows)
            }
            (Type::Constructor(a), Type::Constructor(b)) if source.is_some() => {
                match (a.as_ref(), b.as_ref()) {
                    (H::Var(id), actual) => head_matches(heads, *id, actual.borrowed()),
                    (H::Result(a), H::Result(b)) | (H::ActRes(a), H::ActRes(b)) => {
                        fit(source, a, b, bindings, heads, rows)
                    }
                    (H::NamedFixed(a), H::NamedFixed(b)) => {
                        a.owner == b.owner
                            && a.position == b.position
                            && a.fixed.len() == b.fixed.len()
                            && a.fixed
                                .iter()
                                .zip(&b.fixed)
                                .all(|(a, b)| fit(source, a, b, bindings, heads, rows))
                    }
                    _ => a == b,
                }
            }
            (Type::Var(_), Type::Constructor(_)) => false,
            (Type::Var(id), actual) => match bindings.get(id) {
                Some(previous) => equivalent_type(previous, actual),
                None => {
                    bindings.insert(*id, actual);
                    true
                }
            },
            (Type::Seq(a), Type::Seq(b))
            | (Type::Optional(a), Type::Optional(b))
            | (Type::Action(a), Type::Action(b)) => fit(source, a, b, bindings, heads, rows),
            (Type::Table(a), Type::Table(b)) => {
                (!matches!(a.as_ref(), Type::Var(_))
                    || matches!(b.as_ref(), Type::Record(_) | Type::Tuple(_) | Type::Var(_))
                    || source.is_some_and(|program| program.nominal_row(b).is_some()))
                    && fit(source, a, b, bindings, heads, rows)
            }
            (Type::Fun(a, b), Type::Fun(c, d))
            | (Type::Result(a, b), Type::Result(c, d))
            | (Type::Dict(a, b), Type::Dict(c, d)) => {
                fit(source, a, c, bindings, heads, rows) && fit(source, b, d, bindings, heads, rows)
            }
            (Type::Tuple(a), Type::Tuple(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b)
                        .all(|(a, b)| fit(source, a, b, bindings, heads, rows))
            }
            (Type::Applied(a, xs), Type::Applied(b, ys)) => {
                a == b
                    && xs.len() == ys.len()
                    && xs
                        .iter()
                        .zip(ys)
                        .all(|(a, b)| fit(source, a, b, bindings, heads, rows))
            }
            (Type::Record(a), Type::Record(b)) => {
                if !a.fields.iter().all(|(name, a)| {
                    b.fields
                        .iter()
                        .find(|(other, _)| name == other)
                        .is_some_and(|(_, b)| fit(source, a, b, bindings, heads, rows))
                }) {
                    return false;
                }
                match a.tail {
                    Some(tail) if source.is_some() => {
                        let residual = crate::types::Row {
                            fields: b
                                .fields
                                .iter()
                                .filter(|(name, _)| {
                                    !a.fields.iter().any(|(fixed, _)| fixed == name)
                                })
                                .cloned()
                                .collect(),
                            tail: b.tail,
                        };
                        match rows.entry(tail) {
                            std::collections::btree_map::Entry::Vacant(entry) => {
                                entry.insert(residual);
                                true
                            }
                            std::collections::btree_map::Entry::Occupied(entry) => {
                                equivalent_row(entry.get(), &residual)
                            }
                        }
                    }
                    Some(_) => false,
                    None => b.tail.is_none() && a.fields.len() == b.fields.len(),
                }
            }
            _ => pattern == actual,
        }
    }
    fit(
        source,
        pattern,
        actual,
        &mut std::collections::BTreeMap::new(),
        &mut std::collections::BTreeMap::new(),
        &mut std::collections::BTreeMap::new(),
    )
}

pub(crate) fn equivalent_type(a: &Type, b: &Type) -> bool {
    if a == b {
        return true;
    }
    match (a, b) {
        (Type::Seq(a), Type::Seq(b))
        | (Type::Optional(a), Type::Optional(b))
        | (Type::Action(a), Type::Action(b))
        | (Type::Table(a), Type::Table(b)) => equivalent_type(a, b),
        (Type::Fun(a, b), Type::Fun(c, d))
        | (Type::Dict(a, b), Type::Dict(c, d))
        | (Type::Result(a, b), Type::Result(c, d)) => {
            equivalent_type(a, c) && equivalent_type(b, d)
        }
        (Type::Tuple(a), Type::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equivalent_type(a, b))
        }
        (Type::Applied(a, xs), Type::Applied(b, ys)) => {
            a == b && xs.len() == ys.len() && xs.iter().zip(ys).all(|(a, b)| equivalent_type(a, b))
        }
        (Type::Constructor(a), Type::Constructor(b)) => {
            super::validate::same_head(a.borrowed(), b.borrowed())
        }
        (Type::Record(a), Type::Record(b)) => equivalent_row(a, b),
        _ => false,
    }
}

/// Control edges move the authored value. A complete image may join the
/// same checked type in another named-field order without rebuilding it.
fn control_types_match(actual: &Type, expected: &Type, checked: bool) -> bool {
    actual == expected
        || checked && equivalent_type(actual, expected) && equivalent_type(expected, actual)
}

fn control_arm_matches(actual: &Type, expected: &Type, checked: bool) -> bool {
    *actual == Type::Never || control_types_match(actual, expected, checked)
}

fn lexical_binding(source: &HirProgram, owner: Origin, body: ExprId, symbol: SymbolId) -> Binding {
    owner
        .capture_site(body)
        .and_then(|site| {
            source.with_capture_plan(site, |symbols| symbols.binary_search(&symbol).ok())
        })
        .flatten()
        .and_then(|slot| u8::try_from(slot).ok())
        .map_or(Binding::Lexical(symbol), |slot| Binding::Capture {
            slot,
            symbol,
        })
}

/// Structural slots exclude open rows. An admitted constructor
/// variable keeps its lexical witness; its runtime domain is not inferred.
/// Callable payloads retain their closed checked types, not body ownership.
/// The compiler's type-tree authority bounds this walk; representation adds
/// no field-count, label-size or shallower type-tree eligibility limits.
/// A nominal type is an identity, not a recursive walk of its schema.
fn equivalent_row(a: &crate::types::Row, b: &crate::types::Row) -> bool {
    a.tail == b.tail
        && a.fields.len() == b.fields.len()
        && a.fields.iter().all(|(name, a)| {
            b.fields
                .iter()
                .find(|(other, _)| name == other)
                .is_some_and(|(_, b)| equivalent_type(a, b))
        })
}

struct CheckedRowSignature<'a> {
    scheme: &'a crate::types::Scheme,
    extended_table_tails: std::collections::BTreeSet<u32>,
}

fn structural_row_signature(scheme: &crate::types::Scheme, arity: usize) -> bool {
    checked_structural_row_signature(scheme, arity).is_some()
}

fn row_matches_exclusions(
    row: &crate::types::Row,
    exclusions: &std::collections::BTreeSet<String>,
) -> bool {
    row.fields.len() == exclusions.len()
        && row
            .fields
            .iter()
            .map(|(name, _)| name)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .eq(exclusions)
}

/// Follow table types in structural carriers and checked callable results.
/// A callback formal supplies the row instance through its instantiated
/// return type. Ordinary application still evaluates the table operand.
fn table_value_rows(ty: &Type) -> impl Iterator<Item = &crate::types::Row> {
    use super::kernel_call::tabular_transport::structural_table_row;

    let mut pending = vec![ty];
    std::iter::from_fn(move || {
        while let Some(ty) = pending.pop() {
            match ty {
                Type::Action(value) | Type::Optional(value) | Type::Seq(value) => {
                    pending.push(value)
                }
                Type::Dict(first, second) | Type::Result(first, second) => {
                    pending.extend([first.as_ref(), second.as_ref()]);
                }
                Type::Tuple(items) => pending.extend(items),
                Type::Record(row) => pending.extend(row.fields.iter().map(|(_, field)| field)),
                Type::Fun(_, result) => pending.push(result),
                Type::Table(_) => {
                    if let Some(row) = structural_table_row(ty) {
                        return Some(row);
                    }
                }
                _ => {}
            }
        }
        None
    })
}

/// Every exposed label must be excluded from the shared tail. A checked
/// formal can exhibit the complete set. For table extension the checked
/// result can expose extra labels on that same tail. The underlying table
/// formal or callback result must supply the same row instance.
fn checked_structural_row_signature(
    scheme: &crate::types::Scheme,
    arity: usize,
) -> Option<CheckedRowSignature<'_>> {
    use super::kernel_call::tabular_transport::table_extension_prefix;

    let mut fully_witnessed = std::collections::BTreeSet::new();
    let mut table_prefixes = Vec::new();
    let mut result = &scheme.ty;
    let excludes = |row, id| {
        scheme
            .row_lacks
            .get(&id)
            .is_some_and(|excluded| row_matches_exclusions(row, excluded))
    };
    for _ in 0..arity {
        let Type::Fun(input, output) = result else {
            return None;
        };
        result = output;
        if let Type::Record(row) = input.as_ref() {
            fully_witnessed.extend(row.tail.filter(|&id| excludes(row, id)));
        }
        for row in table_value_rows(input) {
            if let Some(id) = row.tail {
                if excludes(row, id) {
                    fully_witnessed.insert(id);
                } else {
                    table_prefixes.push(row);
                }
            }
        }
    }
    let mut extended_table_tails = std::collections::BTreeSet::new();
    if !table_prefixes.is_empty() {
        for row in table_value_rows(result) {
            if let Some(id) = row.tail.filter(|&id| excludes(row, id)) {
                if table_prefixes
                    .iter()
                    .any(|prefix| table_extension_prefix(prefix, row))
                {
                    extended_table_tails.insert(id);
                }
            }
        }
    }
    let valid = scheme
        .ty
        .find_map(|ty| {
            let Type::Record(row) = ty else { return None };
            let id = row.tail?;
            let covered = scheme.row_lacks.get(&id).is_some_and(|excluded| {
                row.fields.iter().all(|(name, _)| excluded.contains(name))
                    && (row_matches_exclusions(row, excluded)
                        || fully_witnessed.contains(&id)
                        || extended_table_tails.contains(&id))
            });
            (!scheme.vars.contains(&id) || !covered).then_some(())
        })
        .is_none()
        && scheme.row_lacks.keys().all(|id| {
            scheme
                .ty
                .find_map(|ty| {
                    matches!(ty, Type::Record(row) if row.tail == Some(*id)).then_some(())
                })
                .is_some()
        });
    valid.then_some(CheckedRowSignature {
        scheme,
        extended_table_tails,
    })
}

#[derive(Clone, Copy)]
struct ReturnedClosure {
    origin: ExprId,
    body: ExprId,
    arity: usize,
}

fn checked_returned_closures(
    source: &HirProgram,
    def: &Definition,
) -> Option<Vec<ReturnedClosure>> {
    let mut signature = native_prefix::remaining_type(&def.scheme.ty, def.formals.len())?;
    let mut origin = def.body;
    let mut closures = Vec::new();
    for _ in 0..32 {
        let node = source.node(origin);
        if let ExprKind::Block {
            suspended: false,
            tail: Some(tail),
            ..
        } = &node.kind
        {
            if matches!(node.ty, Type::Fun(..)) && control_types_match(&node.ty, signature, true) {
                origin = *tail;
                continue;
            }
        }
        let ExprKind::Closure { body, formals } = &node.kind else {
            return (!closures.is_empty()).then_some(closures);
        };
        if formals.is_empty()
            || node.lift_mode.is_some()
            || node.callee_type.is_some()
            || !control_types_match(&node.ty, signature, true)
        {
            return None;
        }
        signature = native_prefix::remaining_type(signature, formals.len())?;
        closures.push(ReturnedClosure {
            origin,
            body: *body,
            arity: formals.len(),
        });
        origin = *body;
    }
    None
}

/// A named factory can certify the exclusions on exactly returned
/// callable formals. Each activation may witness only the types in the
/// formals it receives itself.
fn checked_returned_row_signature<'a>(
    source: &HirProgram,
    def: &'a Definition,
) -> Option<CheckedRowSignature<'a>> {
    let node = source.node(def.body);
    let predicate = native_prefix::returned_predicate(source, def.body).is_some();
    let future_formals = checked_returned_closures(source, def)
        .map(|closures| closures.iter().map(|closure| closure.arity).sum())
        .or_else(|| match &node.kind {
            ExprKind::Closure { formals, .. } => Some(formals.len()),
            _ => predicate.then_some(1),
        })?;
    if def.formals.is_empty() || future_formals == 0 {
        return None;
    }
    let mut remaining = &def.scheme.ty;
    for _ in &def.formals {
        let Type::Fun(_, result) = remaining else {
            return None;
        };
        remaining = result;
    }
    if remaining != &node.ty {
        return None;
    }
    checked_row_scheme(
        &def.scheme.ty,
        Some(&def.scheme),
        def.formals.len() + future_formals,
    )
    .filter(|checked| !checked.extended_table_tails.is_empty() || predicate)
}

fn structural_row_contract(def: &Definition) -> bool {
    structural_row_signature(&def.scheme, def.formals.len())
}

fn checked_row_contract(
    source: &HirProgram,
    def: &Definition,
    scopes: Option<&evidence_scope::EvidenceScopes>,
) -> bool {
    let ir = ExecutionIr::from_prepared(source);
    structural_row_contract(def)
        || checked_returned_row_signature(source, def).is_some()
        || NativeCallableContract::open_reference(source, def)
        || scopes.is_some_and(|scopes| scopes.checked_native_prefix_return(source, def))
        || super::NativeKernelSite::admit_record_prefix(ir, def).is_some()
}

fn structural_value_type(ty: &Type, actions: bool) -> bool {
    structural_value_type_in(ty, actions, false)
}

pub(super) fn structural_value_type_in(ty: &Type, actions: bool, open_rows: bool) -> bool {
    fn argument(ty: &Type, actions: bool, open_rows: bool) -> bool {
        if let Type::Constructor(head) = ty {
            return !matches!(head.as_ref(), crate::types::ConstructorHead::Var(_))
                && head
                    .fixed_arguments()
                    .iter()
                    .all(|ty| argument(ty, actions, open_rows));
        }
        visit(ty, actions, open_rows)
    }

    fn visit(ty: &Type, actions: bool, open_rows: bool) -> bool {
        match ty {
            Type::Tuple(items) => items.iter().all(|item| visit(item, actions, open_rows)),
            Type::Applied(_, items) => items.iter().all(|item| argument(item, actions, open_rows)),
            Type::Record(row) if (row.tail.is_none() || open_rows) => row
                .fields
                .iter()
                .all(|(_, item)| visit(item, actions, open_rows)),
            Type::Seq(item) | Type::Optional(item) | Type::ApplyCtor(_, item) => {
                visit(item, actions, open_rows)
            }
            // A nominal table can occupy a register. The operation that
            // constructs or consumes it still proves its own schema.
            Type::Table(row)
                if matches!(row.as_ref(), Type::Tuple(_) | Type::Record(_))
                    || row.nominal_parts().is_some()
                    || open_rows && matches!(row.as_ref(), Type::Var(_)) =>
            {
                visit(row, actions, open_rows)
            }
            Type::Result(ok, err) => {
                visit(ok, actions, open_rows) && visit(err, actions, open_rows)
            }
            Type::Dict(key, value) | Type::Fun(key, value) => {
                visit(key, actions, open_rows) && visit(value, actions, open_rows)
            }
            Type::Action(item) if actions => visit(item, actions, open_rows),
            // Callable admission independently checks that both the value
            // variable and the residual row have lexical signature evidence.
            Type::Var(_) => open_rows,
            Type::Prim(_) | Type::Nominal(_) => true,
            _ => false,
        }
    }
    if !crate::types::admissible_owned_type(ty) {
        return false;
    }
    let open_rows = open_rows && has_residual_row(ty);
    visit(ty, actions, open_rows)
}

pub(super) fn has_residual_row(ty: &Type) -> bool {
    ty.find_map(|part| matches!(part, Type::Record(row) if row.tail.is_some()).then_some(()))
        .is_some()
}

fn structural_type(ty: &Type) -> bool {
    matches!(ty, Type::Tuple(_) | Type::Record(_))
        && (structural_value_type(ty, true) || generic_value_template(ty))
}

pub(super) fn table_row_type(ty: &Type) -> bool {
    structural_type(ty)
}

pub(super) fn value_transport_type(ty: &Type) -> bool {
    structural_value_type(ty, true) || generic_value_template(ty)
}

fn checked_row_scheme<'a>(
    declared: &Type,
    scheme: Option<&'a crate::types::Scheme>,
    arity: usize,
) -> Option<CheckedRowSignature<'a>> {
    let scheme = scheme.filter(|scheme| {
        declared == &scheme.ty
            && !scheme.row_lacks.is_empty()
            && declared.find_map(Type::constructor_variable_id).is_none()
    })?;
    checked_structural_row_signature(scheme, arity)
}

fn formal_argument_types(declared: &Type, arity: usize) -> impl Iterator<Item = &Type> {
    std::iter::successors(Some(declared), |ty| match ty {
        Type::Fun(_, rest) => Some(rest.as_ref()),
        _ => None,
    })
    .take(arity)
    .filter_map(|ty| match ty {
        Type::Fun(input, _) => Some(input.as_ref()),
        _ => None,
    })
}

fn formal_type_evidence<'a>(
    declared: &Type,
    scheme: Option<&'a crate::types::Scheme>,
    arity: usize,
    checked: Option<&CheckedRowSignature<'a>>,
) -> (
    std::collections::BTreeSet<u32>,
    std::collections::BTreeMap<u32, &'a std::collections::BTreeSet<String>>,
) {
    let mut rows = std::collections::BTreeMap::new();
    let mut types = std::collections::BTreeSet::new();
    for input in formal_argument_types(declared, arity) {
        input.visit(|part| match part {
            Type::Var(id) if scheme.is_none_or(|scheme| scheme.vars.contains(id)) => {
                types.insert(*id);
            }
            Type::Record(row) => {
                if let Some((id, excluded)) = row
                    .tail
                    .and_then(|id| Some((id, checked?.scheme.row_lacks.get(&id)?)))
                    .filter(|(_, excluded)| row_matches_exclusions(row, excluded))
                {
                    rows.insert(id, excluded);
                }
            }
            _ => {}
        });
        if let Some(checked) = checked {
            for id in table_value_rows(input).filter_map(|row| row.tail) {
                if checked.extended_table_tails.contains(&id) {
                    rows.insert(id, &checked.scheme.row_lacks[&id]);
                }
            }
        }
    }
    (types, rows)
}

/// Each residual and ordinary field type must be witnessed by an admitted
/// formal, either here or in a retained enclosing lexical activation.
#[derive(Clone, Copy, Default)]
pub(super) struct ResidualRowEvidence<'a> {
    definition: Option<(&'a Definition, usize)>,
    lexical: Option<(&'a evidence_scope::EvidenceScopes, ExprId)>,
}

#[cfg(test)]
impl<'a> ResidualRowEvidence<'a> {
    pub(super) fn from_definition(definition: &'a Definition) -> Self {
        Self {
            definition: Some((definition, definition.formals.len())),
            lexical: None,
        }
    }
}

impl ResidualRowEvidence<'_> {
    pub(super) fn proves(self, inputs: &[&Type], output: &Type) -> bool {
        std::iter::once(output)
            .chain(inputs.iter().copied())
            .any(has_residual_row)
            && self.proves_types(inputs, output, |_| false)
    }

    // Layout-only operations can carry ordinary parameters symbolically.
    // Row tails still require an independently checked lexical witness.
    pub(super) fn proves_layout(self, inputs: &[&Type], output: &Type) -> bool {
        self.proves_types(inputs, output, |_| true)
    }

    fn proves_types(self, inputs: &[&Type], output: &Type, symbolic: impl Fn(u32) -> bool) -> bool {
        let formal =
            self.definition
                .filter(|_| self.lexical.is_none())
                .map(|(definition, arity)| {
                    let declared = &definition.scheme.ty;
                    let scheme = Some(&definition.scheme);
                    let checked = checked_row_scheme(declared, scheme, arity);
                    formal_type_evidence(declared, scheme, arity, checked.as_ref())
                });
        std::iter::once(output)
            .chain(inputs.iter().copied())
            .all(|ty| {
                (value_transport_type(ty) || structural_value_type_in(ty, true, true))
                    && ty
                        .find_map(|part| match part {
                            Type::Record(row) => {
                                let id = row.tail?;
                                let excludes = self
                                    .lexical
                                    .and_then(|(scopes, body)| scopes.row_exclusions(body, id))
                                    .or_else(|| formal.as_ref()?.1.get(&id).copied());
                                (!excludes.is_some_and(|excluded| {
                                    row.fields.iter().all(|(name, _)| excluded.contains(name))
                                }))
                                .then_some(())
                            }
                            Type::Var(id) => (!self
                                .lexical
                                .is_some_and(|(scopes, body)| scopes.formal_type(body, *id))
                                && !formal.as_ref().is_some_and(|(types, _)| types.contains(id))
                                && !symbolic(*id))
                            .then_some(()),
                            _ => part.constructor_variable_id().map(|_| ()),
                        })
                        .is_none()
            })
    }
}

fn vm_whole_type(ty: &Type, actions: bool) -> bool {
    super::kernel_call::native_whole_type(ty)
        || structural_value_type(ty, actions)
        || query_site::reshape_signature(ty)
}

fn block_slot(source: &HirProgram, layout: LayoutId, symbol: SymbolId) -> Option<u32> {
    let slot = source.lexical_slots()?.binding(symbol)?;
    (slot.layout == layout)
        .then(|| u32::try_from(slot.index).ok())
        .flatten()
}

fn constructor_fields(source: &HirProgram, ctor: SymbolId, result: &Type) -> Option<Vec<Type>> {
    let def = source.constructors.get(&ctor)?;
    let (owner, actual) = result.nominal_parts()?;
    if owner != &def.owner {
        return None;
    }
    let formals = source
        .constructor_parameters
        .get(&ctor)
        .map_or(&[][..], Vec::as_slice);
    Type::instantiate_templates(&def.payload, formals, actual)
}

pub(crate) fn constructor_reference_arity(
    source: &HirProgram,
    ctor: SymbolId,
    signature: &Type,
) -> Option<usize> {
    let arity = source.constructors.get(&ctor)?.payload.len();
    if arity == 0 {
        return None;
    }
    let mut result = signature;
    let mut inputs = Vec::with_capacity(arity);
    for _ in 0..arity {
        let Type::Fun(input, output) = result else {
            return None;
        };
        inputs.push(input.as_ref());
        result = output;
    }
    let fields = constructor_fields(source, ctor, result)?;
    inputs
        .into_iter()
        .zip(fields)
        .all(|(input, field)| equivalent_type(input, &field))
        .then_some(arity)
}

/// Use the admitted field identity, not the shape of a sampled value. A
/// record's declaration-derived index is only a hint for the shared runtime
/// accessor: old clients can supply the same closed row in another order.
fn record_layout<'a>(
    source: &HirProgram,
    ty: &'a Type,
) -> Option<std::borrow::Cow<'a, crate::types::Row>> {
    match ty {
        Type::Record(row) => Some(std::borrow::Cow::Borrowed(row)),
        _ => source.nominal_row(ty).map(std::borrow::Cow::Owned),
    }
}

fn structural_projection(
    source: Option<&HirProgram>,
    input: &Type,
    field: &str,
    result: &Type,
    open_rows: bool,
) -> Option<u8> {
    if !crate::types::admissible_owned_type(input) || !crate::types::admissible_owned_type(result) {
        return None;
    }
    let (mut input, mut result) = (input, result);
    while let (Type::Seq(row) | Type::Table(row), Type::Seq(output)) = (input, result) {
        input = row;
        result = output;
    }
    let structural = structural_type(input)
        || open_rows
            && matches!(input, Type::Record(_) | Type::Tuple(_))
            && structural_value_type_in(input, true, true);
    if let Type::Tuple(items) = input {
        let slot = field.parse::<usize>().ok()?.checked_sub(1)?;
        return (structural && items.get(slot)? == result)
            .then(|| u8::try_from(slot).unwrap_or(u8::MAX));
    }
    let row = match input {
        Type::Record(row) if structural => std::borrow::Cow::Borrowed(row),
        ty => std::borrow::Cow::Owned(source?.nominal_row(ty)?),
    };
    let (slot, (_, item)) = row
        .fields
        .iter()
        .enumerate()
        .find(|(_, (name, _))| name == field)?;
    // 255 denotes an absent compact hint. The accessor checks the authored
    // label before using a hint, including reordered nominal record literals.
    (item == result).then(|| {
        if row.tail.is_some() {
            u8::MAX
        } else {
            u8::try_from(slot).unwrap_or(u8::MAX)
        }
    })
}

fn scalar(ty: &crate::types::Type) -> Option<Ty> {
    let crate::types::Type::Prim(p) = ty else {
        return None;
    };
    SCALARS
        .iter()
        .position(|x| x == p)
        .map(|i| Ty::Scalar(i as u8))
}

/// Require the literal representation to agree with the checked scalar
/// slot, without parsing a numeric atom or charging its execution policy.
fn scalar_literal(ty: Ty, literal: &Literal) -> bool {
    let Ty::Scalar(index) = ty else {
        return false;
    };
    match (SCALARS.get(usize::from(index)), literal) {
        (Some(Prim::N | Prim::Z | Prim::Q | Prim::D), Literal::Numeric(text)) => {
            !text.ends_with('r')
        }
        (Some(Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R), Literal::Integer(_))
        | (Some(Prim::R), Literal::Numeric(_))
        | (Some(Prim::B), Literal::Bool(_))
        | (Some(Prim::C), Literal::Char(_))
        | (Some(Prim::Unit), Literal::Unit) => true,
        _ => false,
    }
}

/// Only closed, first-order curried primitive signatures. Callable formals,
/// array shape contracts, evidence and closures are not admitted here.
fn callable_type(ty: &Type) -> bool {
    if !crate::types::admissible_owned_type(ty) {
        return false;
    }
    let mut result = ty;
    let mut arity = 0;
    while let Type::Fun(input, output) = result {
        arity += 1;
        if scalar(input).is_none() {
            return false;
        }
        result = output;
    }
    arity != 0 && u16::try_from(arity).is_ok() && scalar(result).is_some()
}

fn scalar_result(ty: &Type) -> Option<Ty> {
    let Type::Result(ok, err) = ty else {
        return None;
    };
    let (Ty::Scalar(success), Ty::Scalar(failure)) = (scalar(ok)?, scalar(err)?) else {
        return None;
    };
    Some(Ty::ScalarResult { success, failure })
}

/// Both the emitter and verifier check the exact immutable source contract.
/// Runtime invokes the original constructor kernel, not a weaker VM-specific
/// Result representation or a new kind of lexical exception.
fn checked_optional_default(source: &HirProgram, id: ExprId) -> Option<(ExprId, ExprId)> {
    let node = source.node(id);
    let ExprKind::Call(Target::Builtin(CoreOp::Default), args) = &node.kind else {
        return None;
    };
    let &[fallback, stored] = args.as_slice() else {
        return None;
    };
    let checked = |ty: &Type| *ty == Type::Never || equivalent_type(ty, &node.ty);
    let stored_type = &source.node(stored).ty;
    (node.lift_mode.is_none()
        && node.callee_type.is_none()
        && matches!(&node.evidence, Some(crate::core::operation::Operation::Builtin(name)) if name == "??")
        && checked(&source.node(fallback).ty)
        && (*stored_type == Type::Never
            || matches!(stored_type, Type::Optional(payload) if equivalent_type(payload, &node.ty))))
    .then_some((fallback, stored))
}

fn scalar_result_operand(source: &HirProgram, id: ExprId) -> Option<ExprId> {
    let node = source.node(id);
    let Ty::ScalarResult { success, failure } = scalar_result(&node.ty)? else {
        return None;
    };
    let ExprKind::Call(Target::Builtin(op), args) = &node.kind else {
        return None;
    };
    let [payload] = args.as_slice() else {
        return None;
    };
    let (name, expected) = match op {
        CoreOp::ResultSuccess => ("^1", success),
        CoreOp::ResultFailure => ("^0", failure),
        _ => return None,
    };
    (node.lift_mode.is_none()
        && matches!(&node.evidence, Some(Operation::Builtin(actual)) if actual == name)
        && scalar(&source.node(*payload).ty) == Some(Ty::Scalar(expected)))
    .then_some(*payload)
}

fn scalar_recovery_handler(
    source: &HirProgram,
    id: ExprId,
    result: ExprId,
    arms: &[super::RecoveryArm],
) -> Option<ExprId> {
    let [arm] = arms else { return None };
    let result = source.node(result);
    let Ty::ScalarResult { success, .. } = scalar_result(&result.ty)? else {
        return None;
    };
    let dest = &source.node(id).ty;
    (matches!(result.kind, ExprKind::Load(_))
        && matches!(arm.pattern, super::Pattern::Wildcard)
        && scalar(dest) == Some(Ty::Scalar(success))
        && source.node(arm.body).ty == *dest)
        .then_some(arm.body)
}

fn suspension_type(ty: &Type) -> Option<Ty> {
    let Type::Action(result) = ty else {
        return None;
    };
    let Ty::Scalar(index) = scalar(result)? else {
        return None;
    };
    Some(Ty::Suspended(index))
}

// Admit only a plain authored scalar suspension with no lexical
// dependency on its creator's activation.
fn nested_action_body(source: &HirProgram, scope: ExprId) -> Option<(ExprId, Ty)> {
    let action = PlainAction::admit(source, scope)?;
    if !action.steps.is_empty() || !source.root_only_capture(action.scope) {
        return None;
    }
    Some((action.tail?, scalar(action.payload)?))
}

/// The HIR admission boundary owns the checked slot layout.
fn root_local_definition<'a>(
    source: &'a HirProgram,
    scope: ExprId,
    step: &'a Step,
) -> Option<(&'a Definition, u16)> {
    let Step::Define(def) = step else { return None };
    if !def.formals.is_empty()
        || !def.scheme.vars.is_empty()
        || !def.scheme.constraints.is_empty()
        || !def.scheme.row_lacks.is_empty()
        || (scalar(&def.scheme.ty).is_none()
            && nested_action_body(source, def.body).is_none()
            && scalar_result_operand(source, def.body).is_none())
        || def.scheme.ty != source.node(def.body).ty
        || source.shape_contracts(def.symbol).is_some()
        || source.action_effect_contracts().contains_key(&def.symbol)
    {
        return None;
    }
    let slots = source.lexical_slots()?;
    let slot = slots.binding(def.symbol)?;
    if slots.block(scope) != Some(slot.layout) {
        return None;
    }
    Some((def, u16::try_from(slot.index).ok()?))
}

fn root_local_read(source: &HirProgram, id: ExprId, slot: u16) -> bool {
    source
        .lexical_slots()
        .is_some_and(|slots| slots.read(id) == Some(super::DirectSlot::Current(usize::from(slot))))
}

fn reference_entry(node: &super::ExprNode) -> bool {
    matches!(node.ty, crate::types::Type::Action(_))
        && matches!(
            node.kind,
            super::ExprKind::Block {
                suspended: true,
                ..
            }
        )
}

/// Extra full-image root cohort: source scripts and inspection both use a
/// suspended wrapper, even when the authored computation yields a value.
/// Reuse the verified ClosedAction owner/force semantics for a single
/// integral expression, never treat the bare value as a host action.
fn scalar_value_root(steps: &[super::Step], result: &Type) -> bool {
    steps.is_empty() && matches!(result, Type::Prim(Prim::N | Prim::Z))
}

/// These kernels do not force actions, read the host or invoke callbacks.
/// The catalogue's purity bit alone would not establish the last property.
fn scalar_kernel(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        Add | Sub
            | Mul
            | Div
            | Quotient
            | Remainder
            | Pow
            | Negate
            | Abs
            | Sqrt
            | Lt
            | Le
            | Gt
            | Ge
            | Equal
            | NotEqual
            | EqualWhole
            | Not
            | And
            | Or
    )
}

/// Only the exact closed body `dim FORMAL` of a named real or Boolean array
/// helper can reuse the ordinary action dense-read kernel under that owner.
fn named_formal_shape(
    ir: ExecutionIr<'_>,
    owner: Origin,
    source: ExprId,
) -> Option<super::NativeKernelSite> {
    let p = ir.program();
    let def = owner.definition(p)?;
    let &[formal] = def.formals.as_slice() else {
        return None;
    };
    let call = ir.kernel_call(source)?;
    let &[input] = call.operands() else {
        return None;
    };
    if def.body != source
        || call.operation() != CoreOp::ArrayShape
        || !matches!(p.node(input).kind, ExprKind::Load(symbol) if symbol == formal)
        || !matches!(
            p.node(input).ty.array_element(),
            Some(Type::Prim(Prim::R | Prim::B))
        )
    {
        return None;
    }
    let slots = p.lexical_slots()?;
    let slot = slots.binding(formal)?;
    if slots.entry(source) != Some(slot.layout)
        || slots.read(input) != Some(super::DirectSlot::Current(slot.index))
    {
        return None;
    }
    super::NativeKernelSite::admit_dense_read(ir, source, false)
}

fn diagnose(span: Span, message: &str) -> Error {
    crate::diagnostic::Diagnostic::new(
        crate::diagnostic::Category::InvalidHir,
        span,
        format!("invalid executable IR: {message}"),
    )
    .into_error()
}

impl ExecutableModule {
    #[cfg(test)]
    pub(crate) fn claim_startup<'hir>(
        &self,
        ir: ExecutionIr<'hir>,
    ) -> Result<Option<ExecutableStartup<'hir, '_>>, Error> {
        ExecutableStartup::claim(ir, self)
    }

    pub(crate) fn closed_scalar_startup(&self) -> bool {
        !self.globals.is_empty()
            && self.globals.iter().all(|id| {
                self.functions
                    .get(id.0 as usize)
                    .is_some_and(|f| matches!(f.result, Ty::Scalar(_)))
            })
    }

    pub(crate) fn closed_root_action(&self) -> Option<(ExprId, FunctionId)> {
        match self.entry {
            Some(Entry::ClosedAction { scope, tail }) => Some((scope, tail)),
            _ => None,
        }
    }

    pub(crate) fn scalar_entry(&self, body: ExprId) -> Option<FunctionId> {
        let Some(Entry::Scalar(id)) = self.entry else {
            return None;
        };
        let function = self.functions.get(id.0 as usize)?;
        (function.origin == Origin::Entry
            && self.code.get(function.start.0 as usize)?.source == body)
            .then_some(id)
    }

    pub(crate) fn action_block(&self, function: FunctionId) -> Option<ActionBlock> {
        let scope = match self.functions.get(function.0 as usize)?.origin {
            Origin::RootActionTail { scope }
            | Origin::NestedActionBody { scope }
            | Origin::ActionBody { scope } => scope,
            _ => return None,
        };
        Some(ActionBlock { scope, function })
    }

    pub(crate) fn nested_action(&self, scope: ExprId) -> Option<ActionBlock> {
        let id = self.nested_action_id()?;
        let block = self.action_block(id)?;
        (block.scope == scope).then_some(block)
    }

    fn nested_action_id(&self) -> Option<FunctionId> {
        let (_, tail) = self.closed_root_action()?;
        let id = FunctionId(tail.0.checked_add(1)?);
        matches!(
            self.functions.get(id.0 as usize)?.origin,
            Origin::NestedActionBody { .. }
        )
        .then_some(id)
    }

    pub(crate) fn has_root_locals(&self) -> bool {
        self.closed_root_action().is_some_and(|(_, tail)| {
            let start = self.functions[tail.0 as usize].start.0 as usize;
            matches!(self.code[start].op, Instruction::PrepareRootLocal { .. })
        })
    }

    pub(crate) fn inline_root_locals(&self) -> bool {
        // Only the original root-only cohort can use fixed inline scratch.
        // A root with ordinary callables requires independently tracked windows.
        self.closed_root_action()
            .is_some_and(|(_, tail)| tail == FunctionId(0))
            && self.has_root_locals()
    }

    pub(crate) fn general_actions(&self) -> bool {
        self.islands && self.closed_root_action().is_some()
    }

    fn expression_depth_allowed(
        &self,
        depth: usize,
        root_locals: bool,
        nested_action: bool,
        strict_action: bool,
    ) -> bool {
        // Compact scalar roots use fixed inline scopes. Strict ordinary
        // action images use the VM machine's tracked expression stack.
        (!root_locals || depth < MAX_ROOT_LOCAL_DEPTH)
            && (!nested_action || depth < MAX_SUSPENDED_BODY_DEPTH)
            && (!self.general_actions() || strict_action || depth < MAX_PREVIEW_ACTION_DEPTH)
    }

    pub(crate) fn generic_calls(&self) -> bool {
        self.general_actions() || self.islands && self.complete_callables
    }

    pub(crate) fn empty_query_callback(&self, origin: ExprId) -> Option<EmptyQueryCallbackStage> {
        let index = self
            .empty_query_callbacks
            .binary_search_by_key(&origin.0, |stage| stage.origin.0)
            .ok()?;
        Some(self.empty_query_callbacks[index])
    }

    pub(crate) fn empty_query_join(&self, origin: ExprId) -> Option<EmptyQueryJoin> {
        let index = self
            .empty_query_joins
            .binary_search_by_key(&origin.0, |join| join.origin.0)
            .ok()?;
        Some(self.empty_query_joins[index])
    }

    pub(crate) fn ordinary_query_link(&self, origin: ExprId) -> Option<OrdinaryQueryLink> {
        let index = self
            .ordinary_query_links
            .binary_search_by_key(&origin.0, |link| link.plan.origin.0)
            .ok()?;
        Some(self.ordinary_query_links[index])
    }

    pub(crate) fn query_window_lane(&self) -> bool {
        // Only strict composed actions can have independently verified
        // startup imports. Ordinary islands and Preview remain unchanged.
        self.general_actions() && !self.action_imports.is_empty()
    }

    fn admits_whole_type(&self, ty: &Type, open_rows: bool) -> bool {
        // Transporting an inert action is an ordinary value operation. Its
        // eventual force still requires a separately verified action owner.
        vm_whole_type(ty, self.islands)
            || (open_rows || self.complete_callables) && structural_value_type_in(ty, true, true)
            || self.generic_calls()
                && (generic_value_template(ty) || constructor_evidence::carrier_template(ty))
            || self.query_window_lane() && query_site::window_register(ty)
    }

    pub(crate) fn islands(&self) -> bool {
        self.islands
    }

    pub(crate) fn supports_primitive(primitive: Prim) -> bool {
        SCALARS.contains(&primitive)
    }

    pub(crate) fn span(&self, id: ExprId) -> Span {
        self.sources[id.0].span
    }

    /// Only the original verified scalar image may elide a closed small
    /// call's type packet. The direct verifier relates these registers to
    /// this exact named declaration; an indirect caller must also check its
    /// operand signature against the live descriptor.
    pub(crate) fn small_closed_root(
        &self,
        source: &HirProgram,
        target: FunctionId,
        arity: usize,
    ) -> Option<ExprId> {
        if self.islands || !(1..=2).contains(&arity) {
            return None;
        }
        let function = self.functions.get(target.0 as usize)?;
        (matches!(function.origin, Origin::Named { .. })
            && usize::from(function.arity) == arity
            && function.variables.is_empty()
            && matches!(function.result, Ty::Scalar(_))
            && function
                .registers
                .get(..arity)?
                .iter()
                .all(|input| matches!(input, Ty::Scalar(_))))
        .then(|| {
            function
                .origin
                .definition(source)
                .map(|definition| definition.body)
        })
        .flatten()
    }

    pub(crate) fn register_primitive(&self, function: FunctionId, register: Reg) -> Prim {
        let id = self.functions[function.0 as usize].registers[register.index()];
        let Ty::Scalar(id) = id else {
            unreachable!("verified scalar kernel destination");
        };
        self.types[usize::from(id)]
    }

    pub(crate) fn capture_heads(&self, function: FunctionId) -> impl Iterator<Item = u32> + '_ {
        let info = &self.functions[function.0 as usize];
        self.code
            .get(info.start.0 as usize..info.end.0 as usize)
            .into_iter()
            .flatten()
            .filter_map(|located| match located.op {
                Instruction::Capture(Capture::Pure { head, .. }) => Some(head),
                _ => None,
            })
    }

    pub(crate) fn register_callable(&self, function: FunctionId, register: Reg) -> Option<&Type> {
        match self.functions[function.0 as usize].registers[register.index()] {
            Ty::Callable(id) => self.callable_types.get(id as usize),
            Ty::Whole(id) => self
                .whole_types
                .get(id as usize)
                .filter(|ty| matches!(ty, Type::Fun(..))),
            Ty::Scalar(_)
            | Ty::Variable(_)
            | Ty::Suspended(_)
            | Ty::ScalarResult { .. }
            | Ty::Never => None,
        }
    }

    pub(crate) fn register_whole(&self, function: FunctionId, register: Reg) -> Option<&Type> {
        let Ty::Whole(id) = self.functions[function.0 as usize].registers[register.index()] else {
            return None;
        };
        self.whole_types.get(id as usize)
    }

    fn checked_type(&self, ty: Ty) -> Option<Type> {
        Some(match ty {
            Ty::Never => Type::Never,
            Ty::Scalar(id) => Type::Prim(*self.types.get(usize::from(id))?),
            Ty::Variable(id) => Type::Var(id),
            Ty::Callable(id) => self.callable_types.get(id as usize)?.clone(),
            Ty::Whole(id) => self.whole_types.get(id as usize)?.clone(),
            Ty::Suspended(id) => {
                Type::Action(Box::new(Type::Prim(*self.types.get(usize::from(id))?)))
            }
            Ty::ScalarResult { success, failure } => Type::Result(
                Box::new(Type::Prim(*self.types.get(usize::from(success))?)),
                Box::new(Type::Prim(*self.types.get(usize::from(failure))?)),
            ),
        })
    }

    fn equivalent_register_types(&self, left: Ty, right: Ty) -> bool {
        match (left, right) {
            (Ty::Whole(left), Ty::Whole(right)) if left != right => self
                .whole_types
                .get(left as usize)
                .zip(self.whole_types.get(right as usize))
                .is_some_and(|(left, right)| equivalent_type(left, right)),
            _ => left == right,
        }
    }

    pub(crate) fn register_type(&self, function: FunctionId, register: Reg) -> Option<Type> {
        self.checked_type(
            *self
                .functions
                .get(function.0 as usize)?
                .registers
                .get(register.index())?,
        )
    }

    pub(crate) fn result_type(&self, function: FunctionId) -> Option<Type> {
        self.checked_type(self.functions.get(function.0 as usize)?.result)
    }

    pub(crate) fn admit_actions(ir: ExecutionIr<'_>) -> Result<Option<Self>, Error> {
        let image = phase_detail::lowering(|| lower::actions(ir));
        if let Some(image) = &image {
            phase_detail::verification(|| verify::module(ir, image))?;
        }
        Ok(image)
    }

    pub(crate) fn admit_strict_actions(ir: ExecutionIr<'_>) -> Result<Option<Self>, Error> {
        // The local image prefers independently verified reducer choices.
        // Generic demand owns reductions that cannot use that specialization.
        if let Some(image) = phase_detail::lowering(|| lower::actions_with_seeded_choices(ir)) {
            phase_detail::verification(|| verify::module_with_seeded_choices(ir, &image))?;
            return Ok(Some(image));
        }
        let image = phase_detail::lowering(|| lower::actions_with_formals(ir));
        if let Some(image) = &image {
            phase_detail::verification(|| verify::module_with_formals(ir, image))?;
        }
        Ok(image)
    }

    fn record_lens_site(
        &self,
        ir: ExecutionIr<'_>,
        source: ExprId,
        strict_lenses: bool,
    ) -> Option<super::NativeKernelSite> {
        self.generic_calls()
            .then(|| {
                super::NativeKernelSite::admit_record_lens(
                    ir,
                    source,
                    strict_lenses || self.complete_callables,
                )
            })
            .flatten()
    }

    fn post_operand_site(
        &self,
        ir: ExecutionIr<'_>,
        owner: Origin,
        source: ExprId,
        strict: bool,
        lexical: Option<(&evidence_scope::EvidenceScopes, ExprId)>,
    ) -> Option<super::NativeKernelSite> {
        let residual_rows = ResidualRowEvidence {
            definition: owner
                .definition(ir.program())
                .map(|def| (def, def.formals.len())),
            lexical,
        };
        let complete_scopes = lexical
            .filter(|_| strict || self.complete_callables)
            .map(|(scopes, _)| scopes);
        // The producer checks the live layout even when the caller supplied
        // a concrete column type.
        let table_producer = complete_scopes.and_then(|scopes| {
            if scopes.empty_extension_origin(source) {
                super::NativeKernelSite::admit_empty_extension(ir, source)
            } else {
                scopes.table_materializer_kernel(ir, source)
            }
        });
        table_producer
            .or_else(|| super::NativeKernelSite::admit(ir, source))
            .or_else(|| complete_scopes?.table_layout_count(ir, source))
            .or_else(|| {
                complete_scopes?;
                super::NativeKernelSite::admit_carrier_count(ir, source)
            })
            .or_else(|| {
                (strict
                    || self.complete_callables
                    || self.general_actions() && matches!(owner, Origin::ActionBody { .. }))
                .then(|| {
                    super::NativeKernelSite::admit_dense_form(
                        ir,
                        source,
                        strict || self.complete_callables,
                    )
                })
                .flatten()
            })
            .or_else(|| match owner {
                Origin::ActionBody { .. } if self.general_actions() => {
                    super::NativeKernelSite::admit_dense_read(ir, source, strict)
                        .or_else(|| super::NativeKernelSite::admit_exact_root_read(ir, source))
                }
                _ if strict || self.complete_callables => {
                    super::NativeKernelSite::admit_dense_read(ir, source, true)
                }
                Origin::Named { .. } if self.general_actions() => {
                    named_formal_shape(ir, owner, source)
                }
                _ => None,
            })
            .or_else(|| {
                let complete = strict || self.complete_callables;
                (complete || !self.action_imports.is_empty())
                    .then(|| super::NativeKernelSite::admit_composed_rows(ir, source, complete))
                    .flatten()
            })
            .or_else(|| {
                strict
                    .then(|| super::NativeKernelSite::admit_record_merge(ir, source, true))
                    .flatten()
            })
            .or_else(|| {
                let def = owner.definition(ir.program())?;
                if (strict || self.complete_callables) && def.body == source {
                    super::NativeKernelSite::admit_record_prefix(ir, def)
                } else {
                    None
                }
            })
            .or_else(|| self.record_lens_site(ir, source, strict))
            .or_else(|| {
                super::NativeKernelSite::admit_leaf_with_equality(ir, source, |item| {
                    let owner = (strict || self.complete_callables)
                        .then(|| owner.definition(ir.program()))
                        .flatten();
                    scalar_evidence::structural_class(crate::types::Class::Eq, item, owner)
                })
            })
            .or_else(|| {
                (strict || self.complete_callables)
                    .then(|| {
                        super::NativeKernelSite::admit_nominal_set(ir, source).or_else(|| {
                            super::NativeKernelSite::admit_dictionary_equality(ir, source)
                        })
                    })
                    .flatten()
            })
            .or_else(|| {
                let (scopes, body) = lexical.filter(|_| strict || self.complete_callables)?;
                let numeric = |head| scopes.scalar_permits(body, head, crate::types::Class::Num);
                super::NativeKernelSite::admit_numeric_reduction_template(ir, source, numeric)
                    .or_else(|| {
                        super::NativeKernelSite::admit_numeric_math_template(ir, source, numeric)
                    })
            })
            .or_else(|| {
                if !(strict || self.complete_callables) {
                    return None;
                }
                let signature = match owner {
                    Origin::Anonymous(expr) => {
                        let closure = ir.program().node(expr);
                        let ExprKind::Closure { formals, .. } = &closure.kind else {
                            return None;
                        };
                        if formals.is_empty() {
                            return None;
                        }
                        Some(&closure.ty)
                    }
                    _ => residual_rows.definition.map(|(def, _)| &def.scheme.ty),
                };
                super::NativeKernelSite::admit_collection_template(
                    ir,
                    source,
                    &signature.map(signature_variables).unwrap_or_default(),
                    residual_rows,
                )
            })
            .or_else(|| super::NativeKernelSite::admit_lifted_math(ir, source))
            .or_else(|| super::NativeKernelSite::admit_value_transport(ir, source))
            .or_else(|| {
                (strict || self.complete_callables)
                    .then(|| {
                        super::NativeKernelSite::admit_residual_value_transport(
                            ir,
                            source,
                            residual_rows,
                        )
                    })
                    .flatten()
            })
            .or_else(|| {
                self.generic_calls()
                    .then(|| super::NativeKernelSite::admit_generic_value_transport(ir, source))
                    .flatten()
            })
            .or_else(|| {
                super::NativeKernelSite::admit_host_constructor(ir, source).filter(|site| {
                    strict
                        || self.complete_callables
                        || !matches!(site.operation, CoreOp::ArrowFold | CoreOp::ArrowFoldUntil)
                })
            })
            .or_else(|| super::NativeKernelSite::admit_tabular_transport(ir, source))
            .or_else(|| {
                (strict || self.complete_callables)
                    .then(|| {
                        super::NativeKernelSite::admit_residual_table_from(
                            ir,
                            source,
                            residual_rows,
                        )
                        .or_else(|| {
                            super::NativeKernelSite::admit_residual_table_extend(
                                ir,
                                source,
                                residual_rows,
                            )
                        })
                    })
                    .flatten()
            })
            .or_else(|| complete_scopes?.empty_query_constructor(ir, source))
            .or_else(|| super::NativeKernelSite::admit_deferred_constructor(ir, source))
            .or_else(|| {
                (strict || self.complete_callables)
                    .then(|| {
                        super::NativeKernelSite::admit_typed_deferred(ir, source, residual_rows)
                    })
                    .flatten()
            })
    }

    fn lifted_native_site(
        &self,
        ir: ExecutionIr<'_>,
        owner: Origin,
        body: ExprId,
        source: ExprId,
        complete: bool,
        scopes: Option<&evidence_scope::EvidenceScopes>,
    ) -> Option<super::NativeKernelSite> {
        // Preserve pre-existing named packed forks and their ordinary
        // suffix. The new pure leaf is not evidence of a ready candidate,
        // and the legacy island compiler does not enroll it.
        ready_packed::replay_site(ir.program(), owner, body, source)
            .or_else(|| {
                if self.general_actions() || complete {
                    super::NativeKernelSite::admit_dense_negate(ir, source)
                } else {
                    None
                }
            })
            .or_else(|| super::NativeKernelSite::admit_lifted_math(ir, source))
            .or_else(|| {
                complete
                    .then(|| {
                        super::NativeKernelSite::admit_dense_binary(ir, source)
                            .or_else(|| super::NativeKernelSite::admit_lifted_primitive(ir, source))
                            .or_else(|| {
                                let scopes = scopes?;
                                super::NativeKernelSite::admit_lifted_exact_division(
                                    ir,
                                    source,
                                    |id| {
                                        scopes.scalar_permits(body, id, crate::types::Class::Exact)
                                    },
                                )
                            })
                    })
                    .flatten()
            })
    }

    pub(crate) fn admit_composed_actions(
        ir: ExecutionIr<'_>,
        startup: &VerifiedStartup,
    ) -> Result<Option<Self>, Error> {
        let imports = startup.action_imports(ir)?;
        let stream = startup.stream_import(ir, &imports)?;
        let image = if let Some(proof) = stream {
            phase_detail::lowering(|| lower::actions_with_stream_import(ir, imports, proof))
        } else {
            phase_detail::lowering(|| lower::actions_with_imports(ir, imports))
        };
        if let Some(image) = image {
            phase_detail::verification(|| verify::module_with_startup(ir, &image, Some(startup)))?;
            return Ok(Some(image));
        }
        if stream.is_some() {
            // A startup plan supplies a stream formal only through its
            // own certificate; it is not a generic callable donor.
            return Ok(None);
        }

        // This facade is reached only by explicit VM. Never let a failed
        // verified claim change Preview eligibility or run an eager producer
        // through the reference evaluator.
        let imports = startup.action_imports(ir)?;
        if imports.is_empty() {
            return Ok(None);
        }
        if let Some(proof) = startup.composed_local_return(ir, &imports)? {
            if let Some(image) = phase_detail::lowering(|| {
                lower::actions_with_composed_local_return(ir, imports.clone(), proof)
            }) {
                phase_detail::verification(|| {
                    verify::module_with_composed_local_return(ir, &image, startup)
                })?;
                return Ok(Some(image));
            }
        }
        let donors = captura::ImportedDonors::checked(ir, startup, &imports)?;
        let image =
            phase_detail::lowering(|| lower::actions_with_imported_formals(ir, imports, &donors));
        if let Some(image) = &image {
            phase_detail::verification(|| {
                verify::module_with_imported_formals(ir, image, startup)
            })?;
        }
        Ok(image)
    }

    fn verify_action_imports(
        &self,
        ir: ExecutionIr<'_>,
        startup: Option<&VerifiedStartup>,
    ) -> Result<(), Error> {
        let eager = ir
            .program()
            .groups
            .iter()
            .flatten()
            .any(|def| def.formals.is_empty());
        match (
            self.general_actions(),
            self.action_imports.is_empty(),
            eager,
            startup,
        ) {
            (false, true, _, _) | (true, true, false, _) => Ok(()),
            (true, false, true, Some(plan)) => plan.verify_imports(ir, &self.action_imports),
            _ => Err(diagnose(
                Span::default(),
                "action image has missing or unverified startup imports",
            )),
        }
    }

    pub(crate) fn admit_stream_startup_islands(ir: ExecutionIr<'_>) -> Result<Option<Self>, Error> {
        let image = phase_detail::lowering(|| lower::islands_stream_startup(ir));
        if let Some(image) = &image {
            phase_detail::verification(|| verify::module_with_stream_startup(ir, image))?;
            if VerifiedStartup::claim(ir, image)?.is_none() {
                return Ok(None);
            }
        }
        Ok(image)
    }

    pub(crate) fn admit_eager_matmul_islands(ir: ExecutionIr<'_>) -> Result<Option<Self>, Error> {
        let image = phase_detail::lowering(|| lower::islands_eager_matmul(ir));
        if let Some(image) = &image {
            phase_detail::verification(|| verify::module_with_eager_matmul(ir, image))?;
            if VerifiedStartup::claim(ir, image)?.is_none() {
                return Ok(None);
            }
        }
        Ok(image)
    }

    pub(crate) fn admit_closed_data_islands(ir: ExecutionIr<'_>) -> Result<Option<Self>, Error> {
        let image = phase_detail::lowering(|| lower::islands_closed_data(ir));
        if let Some(image) = &image {
            phase_detail::verification(|| verify::module_with_closed_data(ir, image))?;
            if VerifiedStartup::claim(ir, image)?.is_none() {
                return Ok(None);
            }
        }
        Ok(image)
    }

    pub(crate) fn admit_literal_rows_islands(ir: ExecutionIr<'_>) -> Result<Option<Self>, Error> {
        let image = phase_detail::lowering(|| lower::islands_literal_rows(ir));
        if let Some(image) = &image {
            phase_detail::verification(|| verify::module_with_literal_rows(ir, image))?;
            if VerifiedStartup::claim(ir, image)?.is_none() {
                return Ok(None);
            }
        }
        Ok(image)
    }

    pub(crate) fn admit_islands(ir: ExecutionIr<'_>) -> Result<Option<Self>, Error> {
        let image = phase_detail::lowering(|| lower::islands(ir));
        if let Some(image) = &image {
            phase_detail::verification(|| verify::module(ir, image))?;
        }
        Ok(image)
    }

    pub(crate) fn admit_complete_startup_plan(
        ir: ExecutionIr<'_>,
    ) -> Result<Option<ownership::StartupIsland>, Error> {
        let Some(image) = phase_detail::lowering(|| lower::complete_startup(ir)) else {
            return Ok(None);
        };
        phase_detail::verification(|| match &image.startup_claim {
            startup::StartupClaim::ClosedData(_) => verify::module_with_closed_data(ir, &image),
            _ => verify::module(ir, &image),
        })?;
        ownership::StartupIsland::checked(ir, image)
    }

    #[cfg(test)]
    pub(crate) fn admit_complete_startup(ir: ExecutionIr<'_>) -> Result<Option<Self>, Error> {
        Ok(Self::admit_complete_startup_plan(ir)?.map(ownership::StartupIsland::into_image))
    }

    /// Compile below the HIR admission boundary. A clean decline is different
    /// from a malformed compiler image.
    pub(crate) fn admit(ir: ExecutionIr<'_>) -> Result<Option<Self>, Error> {
        let image = phase_detail::lowering(|| lower::module(ir));
        if let Some(image) = &image {
            phase_detail::verification(|| verify::module(ir, image))?;
        }
        Ok(image)
    }
}

pub(crate) fn describe(ir: ExecutionIr<'_>) -> Result<String, Error> {
    let mut report = describe_body_image(ir)?;
    startup::describe(ir, &mut report)?;
    Ok(report)
}

fn describe_body_image(ir: ExecutionIr<'_>) -> Result<String, Error> {
    let Some(image) = ExecutableModule::admit(ir)? else {
        return Ok("executable_ir\tdeclined\n".to_owned());
    };
    let entry = match image.entry {
        Some(Entry::Scalar(_)) => "scalar",
        Some(Entry::ClosedAction { .. }) => "closed_action",
        Some(Entry::Reference(_)) => "reference",
        None => "none",
    };
    let constants = image
        .code
        .iter()
        .filter(|instruction| matches!(instruction.op, Instruction::Constant { .. }))
        .count();
    Ok(format!(
        "executable_ir\tvalidated\nfunctions\t{}\ninstructions\t{}\nconstants\t{constants}\ncall_sites\t{}\nentry\t{entry}\n",
        image.functions.len(),
        image.code.len(),
        image.sites.len()
    ))
}
