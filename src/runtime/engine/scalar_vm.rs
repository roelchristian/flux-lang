//! Opt-in iterative execution of the independently verified scalar image.
//! HIR still owns lexical frame leases, the shared call ABI and host actions.
use super::{
    application::ClosedSmallRoot,
    continuatio::{FoldSite, PendingFold, ReadyFold, Resumed, Step as FoldStep},
    control::Control,
    error,
    execution::Evaluation,
    invariant,
    measure::Event,
    shape::ReturnShape,
    Eval, LexicalEnv, R,
};
use crate::{
    hir::{
        executable::{
            ownership::{self, EntryOwner, Ingress, Region, RegionOwnership, StartupOwner},
            ActionBlock, ActionInstruction, Binding, Callee, Capture, ContextSite,
            DeferredExtensionResult, EmptyQueryReturn, ExecutableModule, FunctionId, Instruction,
            Origin, Pc, Reg, ReturnSite, TableOperandReturn, TableValueKind, TypeEvidenceKind,
        },
        CoreOp, Definition, ExecutionIr, ExprId, ExprKind, HirProgram, KernelFamily, Span, Target,
    },
    hir_eval::{
        as_bool,
        resources::{TrackedVec, ValueBuilder},
        wide, Action, ExecutionBackend, Function, V,
    },
    resolve::SymbolId,
    types::{Prim, Type},
};
use std::rc::Rc;

mod actio;
#[cfg(test)]
mod actio_tests;
use actio::ForceSlots;

mod captura;
#[cfg(test)]
mod captura_tests;
mod constructio;
#[cfg(test)]
mod constructio_tests;
mod context_action;
mod context_calls;
mod data_fold_demand;
mod empty_extension;
mod executable_cache;
pub(super) use executable_cache::explicit_plan;
pub(crate) use executable_cache::VmPlanCache;
mod exceptio;
#[cfg(test)]
mod exceptio_tests;
mod native_demand;
#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod preview_startup_tests;
mod query_demand;
mod range_form;
mod ready_entries;
use ready_entries::{OwnedReadyEntry, ReadyEntries, ReadyEntry};
mod axis_reduction_demand;
mod cell_map_demand;
#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod consummatio_sort_tests;
mod derived_contraction_demand;
mod dictionary_demand;
mod distinct_by_demand;
mod dyadic_demand;
mod filter_demand;
mod group_demand;
mod group_summary_demand;
mod iterate_demand;
mod join_demand;
#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod lifted_pointwise_tests;
mod map_demand;
mod multi_input_demand;
mod numerical_demand;
mod ordered_traversal;
mod pairwise_demand;
mod partial_context_demand;
mod record_update_demand;
mod scalar_lift_demand;
mod seeded;
mod seq_bind_demand;
mod sequence_applicative_demand;
mod sequence_reduction_demand;
mod sort_demand;
mod spectral_demand;
mod staged_packed;
mod staged_tuple;
mod stream_demand;
mod structural_fold_demand;
mod table_reshape_demand;
mod table_select_demand;
mod traversal_demand;
mod window_column_demand;

#[cfg(test)]
pub(super) fn test_reference_entry_forbidden() -> bool {
    constructio::watch::forbidden()
}

#[cfg(test)]
mod leaf_trial;
#[cfg(test)]
pub(super) mod mensura;
#[cfg(test)]
mod opcode_pairs;
#[cfg(test)]
mod ready_packed_tests;
#[cfg(test)]
mod reditus;
#[cfg(all(test, feature = "backend-audit"))]
mod reference_bridge_test;

/// Compatibility toggle for developer-only mixed execution. Explicit
/// [ExecutionBackend] scopes take precedence.
#[doc(hidden)]
pub fn with_registrum<T>(enabled: bool, run: impl FnOnce() -> T) -> T {
    ExecutionBackend::during_registrum(enabled, run)
}

pub(super) struct Image {
    code: ExecutableModule,
    owners: RegionOwnership,
    ready_entries: ReadyEntries,
    /// Only functions with a callback-free lexical site are stored here.
    contextual_captures: std::collections::HashMap<FunctionId, Box<[u32]>>,
    /// Producers whose returned value needs a source-specific check.
    return_producers: std::collections::HashMap<FunctionId, ReturnProducer>,
}

enum ReturnProducer {
    NativePrefix(ExprId),
    TableOperand(TableOperandReturn),
    ExtensionClosure(ExprId),
    SymbolicQuery(EmptyQueryReturn),
}

pub(super) struct Images {
    scalar: [Option<Image>; 3],
    ingress: Ingress,
    startup: Option<crate::hir::executable::VerifiedStartup>,
    // This HIR-owned adapter may discover a VM callback in another physical
    // image after preparation. It does not confer verified inter-region ownership.
    reference_folds: Box<[FoldSite]>,
}

/// A root claimed before any authored initialization or effect. A raw
/// non-action entry uses an ordinary verified return but never goes through
/// the reference action driver to produce its entry-contract diagnostic.
#[derive(Clone, Copy)]
pub(super) enum RootExecution<'a> {
    Absent,
    OwnedAction {
        source: ExprId,
        image: &'a Image,
        function: FunctionId,
    },
    NonAction {
        source: ExprId,
        image: &'a Image,
        function: FunctionId,
    },
    Reference(ExprId),
}

impl<'a> RootExecution<'a> {
    pub(super) fn select(
        entry: Option<ExprId>,
        images: Option<&'a Images>,
        backend: ExecutionBackend,
    ) -> Self {
        let Some(source) = entry else {
            return Self::Absent;
        };
        if let Some(images) = images {
            if let Some((image, function)) = images.entry_owner(source, images.ingress.closed) {
                return Self::OwnedAction {
                    source,
                    image,
                    function,
                };
            }
            // Keep the experimental Preview's reference treatment of raw
            // entries; strict VM uses only a verified raw expression owner.
            if backend == ExecutionBackend::Vm {
                if let Some((image, function)) = images.entry_owner(source, images.ingress.scalar) {
                    return Self::NonAction {
                        source,
                        image,
                        function,
                    };
                }
            }
        }
        Self::Reference(source)
    }
}

impl Images {
    pub(super) fn startup<'hir>(
        &self,
        ir: ExecutionIr<'hir>,
    ) -> R<Option<(&Image, crate::hir::executable::ExecutableStartup<'hir, '_>)>> {
        let StartupOwner::Verified(region) = self.ingress.startup else {
            return Ok(None);
        };
        let image = self.scalar[region.slot()]
            .as_ref()
            .expect("verified startup region");
        let schedule = self.startup.as_ref().expect("verified startup schedule");
        Ok(Some((image, schedule.view(ir).map_err(Control::Fatal)?)))
    }

    fn entry_owner(
        &self,
        entry: ExprId,
        claim: Option<EntryOwner>,
    ) -> Option<(&Image, FunctionId)> {
        let owner = claim.filter(|owner| owner.source == entry)?.target;
        Some((self.scalar[owner.region.slot()].as_ref()?, owner.function))
    }

    pub(super) fn eligible(
        &self,
        eval: &Eval<'_>,
        body: ExprId,
        env: usize,
    ) -> Option<(&Image, FunctionId)> {
        self.eligible_edge(eval, body, env, None)
    }

    pub(super) fn eligible_edge(
        &self,
        eval: &Eval<'_>,
        body: ExprId,
        env: usize,
        selected_arm: Option<Origin>,
    ) -> Option<(&Image, FunctionId)> {
        Region::ORDER.into_iter().find_map(|region| {
            let image = self.scalar[region.slot()].as_ref()?;
            let function = image.body(body)?;
            let origin = image.code.functions[function.0 as usize].origin;
            if matches!(
                origin,
                Origin::RootActionTail { .. }
                    | Origin::NestedActionBody { .. }
                    | Origin::ActionBody { .. }
                    | Origin::Initializer { .. }
            ) || matches!(origin, Origin::MatchArm { .. } | Origin::RecoveryArm { .. })
                && selected_arm != Some(origin)
            {
                return None;
            }
            image
                .eligible(eval, function, env)
                .then_some((image, function))
        })
    }

    pub(super) fn fold_site(&self, origin: ExprId) -> Option<FoldSite> {
        self.reference_folds
            .binary_search_by_key(&origin.0, |site| site.origin.0)
            .ok()
            .map(|index| self.reference_folds[index])
    }
}

/// Keep the developer preview's calibrated root domain. Explicit VM mode
/// can select the additional Radix roots. Both routes use the same checked
/// image and machine; this filter conveys no executable ownership.
fn in_legacy_action_preview(image: &ExecutableModule) -> bool {
    // A known older contextual operation later in the same image cannot
    // make the newer lexical evidence or factory cohort part of Preview.
    if image.has_factory_forces()
        || image.has_dynamic_forces()
        || image.sites.iter().any(|call| {
            matches!(
                call.callee,
                Callee::WithEvidence(_)
                    | Callee::Indirect
                    | Callee::NativePrefix(_)
                    | Callee::Map(_)
                    | Callee::NominalMethod(_)
                    | Callee::NominalStructure(_)
                    | Callee::StructuralFold(_)
                    | Callee::OrderedTraversal(_)
                    | Callee::WitnessedContext(_)
                    | Callee::Sort(_)
                    | Callee::WindowMap(_)
                    | Callee::PartialContext(_)
                    | Callee::SequenceApplicative(_)
                    | Callee::DictionaryComprehension(_)
                    | Callee::ContextTraversal(_)
                    | Callee::Numerical(_)
                    | Callee::Pairwise(_)
                    | Callee::CellMap(_)
                    | Callee::AxisReduction(_)
                    | Callee::DerivedContraction(_)
                    | Callee::MultiInput(_)
                    | Callee::SeqBind(_)
                    | Callee::Join(_)
                    | Callee::Filter(_)
                    | Callee::SequenceReduction(_)
                    | Callee::Iterate(_)
                    | Callee::RecordUpdate(_)
                    | Callee::TableSelect(_)
                    | Callee::TableReshape(_)
                    | Callee::DistinctBy(_)
                    | Callee::GroupSummary(_)
                    | Callee::Group(_)
                    | Callee::WindowColumn(_)
            ) || matches!(call.callee, Callee::Context(site) if site.is_dynamic_action())
                || matches!(call.callee, Callee::Stream(site) if site.generic)
                || matches!(call.callee, Callee::Query(site) if site.generic)
                || matches!(
                    call.callee,
                    Callee::StagedTuple(
                        crate::hir::executable::TuplePlan::Saturating { .. }
                            | crate::hir::executable::TuplePlan::StreamFold { .. }
                            | crate::hir::executable::TuplePlan::Dynamic { .. }
                    )
                )
        })
    {
        return false;
    }
    // Preserve the old selection before a contextual call can accept.
    // A verified ordinary dense leaf is not a legacy ready-fork proof.
    if image.sites.iter().any(|call| {
        matches!(call.callee, Callee::Native(site)
            if (site.operation == CoreOp::ArrayForm && site.family == KernelFamily::Dense)
                || matches!(site.family, KernelFamily::OrdinaryDenseUnary | KernelFamily::ExactRootRead | KernelFamily::HostConstructor)
                || matches!(site.operation, CoreOp::RecPath | CoreOp::RecSet))
    }) {
        return false;
    }
    let mut needs_context = false;
    for call in &image.sites {
        if let Callee::Context(site) = call.callee {
            if !ContextSite::leaf(site.op) && site.op != CoreOp::Absent {
                return true;
            }
            needs_context = true;
        }
    }
    !needs_context
}

pub(super) fn admit(program: &HirProgram, backend: ExecutionBackend) -> R<Option<Images>> {
    let ir = ExecutionIr::from_prepared(program);
    let root = ExecutableModule::admit(ir).map_err(Control::Fatal)?;
    let scoped = || {
        program.arena.iter().any(|node| match &node.kind {
            crate::hir::ExprKind::Closure { .. }
            | crate::hir::ExprKind::Match { .. }
            | crate::hir::ExprKind::Recover { .. } => true,
            crate::hir::ExprKind::Block { steps, .. }
            | crate::hir::ExprKind::Fallible { steps, .. } => steps.iter().any(
                |step| matches!(step, crate::hir::Step::Define(def) if !def.formals.is_empty()),
            ),
            _ => false,
        })
    };
    let needs_startup = program
        .groups
        .iter()
        .flatten()
        .any(|def| def.formals.is_empty())
        && root
            .as_ref()
            .is_none_or(|image| !image.closed_scalar_startup());
    let explicit_startup = needs_startup && backend == ExecutionBackend::Vm;
    let complete = if explicit_startup {
        ExecutableModule::admit_complete_startup_plan(ir).map_err(Control::Fatal)?
    } else {
        None
    };
    let (islands, selection) = if let Some(complete) = complete {
        let (image, selection) = complete.select(ir, root.as_ref()).map_err(Control::Fatal)?;
        (Some(image), selection)
    } else {
        let islands = if explicit_startup {
            if let Some(stream) =
                ExecutableModule::admit_stream_startup_islands(ir).map_err(Control::Fatal)?
            {
                Some(stream)
            } else if let Some(matmul) =
                ExecutableModule::admit_eager_matmul_islands(ir).map_err(Control::Fatal)?
            {
                Some(matmul)
            } else if let Some(data) =
                ExecutableModule::admit_closed_data_islands(ir).map_err(Control::Fatal)?
            {
                Some(data)
            } else if let Some(rows) =
                ExecutableModule::admit_literal_rows_islands(ir).map_err(Control::Fatal)?
            {
                Some(rows)
            } else {
                ExecutableModule::admit_islands(ir).map_err(Control::Fatal)?
            }
        } else if root.is_none() || needs_startup || scoped() {
            ExecutableModule::admit_islands(ir).map_err(Control::Fatal)?
        } else {
            None
        };
        let selection = ownership::select_startup(ir, [root.as_ref(), islands.as_ref()])
            .map_err(Control::Fatal)?;
        (islands, selection)
    };
    let actions = if root
        .as_ref()
        .is_some_and(|image| image.closed_root_action().is_some())
    {
        None
    } else if let Some(startup) = selection.plan().filter(|_| backend == ExecutionBackend::Vm) {
        // Only explicit VM admits a new composition cohort. The legacy
        // Preview's startup and root selection remain independent.
        ExecutableModule::admit_composed_actions(ir, startup).map_err(Control::Fatal)?
    } else if backend == ExecutionBackend::Vm {
        ExecutableModule::admit_strict_actions(ir).map_err(Control::Fatal)?
    } else {
        ExecutableModule::admit_actions(ir)
            .map_err(Control::Fatal)?
            .filter(|image| backend != ExecutionBackend::Preview || in_legacy_action_preview(image))
    };
    if root.is_none() && islands.is_none() && actions.is_none() {
        return Ok(None);
    }
    let physical = [root, islands, actions];
    let ownership::Ownership {
        ingress,
        regions,
        startup,
    } = ownership::assemble_with_startup(ir, physical.each_ref().map(Option::as_ref), selection)
        .map_err(Control::Fatal)?;
    let mut owners = regions.into_iter();
    let scalar = physical.map(|code| {
        let region = owners.next().expect("three independently verified regions");
        code.zip(region)
            .map(|(code, region)| Image::new(ir, code, region))
    });
    let reference_folds = (0..program.arena.len())
        .filter_map(|index| FoldSite::admit(ir, ExprId(index)))
        .filter(|site| site.verify(ir))
        .collect();
    Ok(Some(Images {
        scalar,
        ingress,
        startup,
        reference_folds,
    }))
}

impl Image {
    #[cfg(feature = "backend-audit")]
    pub(super) fn trace_delegate(
        &self,
        expr: ExprId,
        function: FunctionId,
    ) -> super::audit_trace::Delegate {
        let origin = match self.code.functions[function.0 as usize].origin {
            Origin::Named { .. } => "named",
            Origin::Scoped { .. } => "scoped",
            Origin::Anonymous(_) => "anonymous",
            Origin::MatchArm { .. } => "match_arm",
            Origin::RecoveryArm { .. } => "recovery_arm",
            Origin::Entry => "entry",
            Origin::RootActionTail { .. } => "root_action_tail",
            Origin::NestedActionBody { .. } => "nested_action_body",
            Origin::ActionBody { .. } => "action_body",
            Origin::Initializer { .. } => "initializer",
        };
        super::audit_trace::Delegate {
            expr_id: expr.0,
            function: function.0,
            origin,
        }
    }

    fn new(ir: ExecutionIr<'_>, code: ExecutableModule, owners: RegionOwnership) -> Self {
        let mut contextual_captures = std::collections::HashMap::new();
        let mut ready_entries = Vec::new();
        let return_producers = code
            .code
            .iter()
            .enumerate()
            .filter_map(|(index, located)| {
                let Instruction::Call { site, .. } = located.op else {
                    return None;
                };
                let at = Pc(u32::try_from(index).ok()?);
                let call = code.sites.get(site.0 as usize)?;
                if let Some(extension) = call.deferred_extension {
                    let target = owners.body(extension.callee_body)?;
                    if let Some(DeferredExtensionResult::Closure(body)) =
                        code.deferred_extension_return(at, target)
                    {
                        return Some((target, ReturnProducer::ExtensionClosure(body)));
                    }
                }
                let Callee::Direct(target) = call.callee else {
                    return None;
                };
                let producer = code
                    .native_prefix_return(at, target)
                    .map(ReturnProducer::NativePrefix)
                    .or_else(|| {
                        code.table_operand_return(at, target)
                            .map(ReturnProducer::TableOperand)
                    })
                    .or_else(|| {
                        code.symbolic_query_return(at, target)
                            .map(ReturnProducer::SymbolicQuery)
                    })?;
                Some((target, producer))
            })
            .collect();
        for index in 0..code.functions.len() {
            let id = FunctionId(index as u32);
            let mut heads = code.capture_heads(id).collect::<Vec<_>>();
            if !heads.is_empty() {
                heads.sort_unstable();
                heads.dedup();
                contextual_captures.insert(id, heads.into_boxed_slice());
            }
            if let Some(site) = OwnedReadyEntry::checked(ir, &code, id) {
                ready_entries.push(site);
            }
        }
        Self {
            code,
            owners,
            ready_entries: ReadyEntries::from_ordered(ready_entries),
            contextual_captures,
            return_producers,
        }
    }

    fn body(&self, body: ExprId) -> Option<FunctionId> {
        self.owners.body(body)
    }

    fn action(&self, scope: ExprId) -> Option<FunctionId> {
        self.owners.action(scope)
    }

    fn single_block(&self, function: FunctionId, scope: ExprId, span: Span) -> R<ActionBlock> {
        self.code
            .action_block(function)
            .filter(|block| block.scope == scope)
            .ok_or_else(|| invariant(span, "invalid verified action descriptor"))
    }

    pub(super) fn eligible(&self, eval: &Eval<'_>, function: FunctionId, env: usize) -> bool {
        use super::evidence::FrameEvidence;
        let info = &self.code.functions[function.0 as usize];
        if self
            .contextual_captures
            .get(&function)
            .is_some_and(|heads| {
                heads
                    .iter()
                    .any(|head| captura::injection(eval, *head, env).is_none())
            })
        {
            eval.record(Event::VmEvidenceDecline);
            return false;
        }
        if info.variables.is_empty() {
            return true;
        }
        let evidence = &eval.frames[env].evidence;
        let body = self.code.code[info.start.0 as usize].source;
        let eligible = matches!(evidence, FrameEvidence::Compact(descriptor, _) if descriptor.body == body)
            && info.variables.iter().all(|&variable| {
                evidence
                    .compact_type(variable)
                    .is_some_and(ExecutableModule::supports_primitive)
            });
        eval.record(if eligible {
            Event::VmCompactBodyEntry
        } else {
            Event::VmEvidenceDecline
        });
        eligible
    }

    fn declaration<'a>(
        &self,
        program: &'a HirProgram,
        function: FunctionId,
    ) -> Option<&'a Definition> {
        self.code.functions[function.0 as usize]
            .origin
            .definition(program)
    }

    fn start(
        &self,
        function: FunctionId,
        env: usize,
        base: usize,
        scopes_base: usize,
    ) -> Activation {
        Activation {
            function,
            pc: self.code.functions[function.0 as usize].start,
            env,
            base,
            scopes_base,
            fresh: true,
            retained: 0,
            embedded_guard: None,
        }
    }
}

/// Cursor over one function's operand/register window. Arguments still live
/// in an existing checked lexical activation; only temporaries live here.
struct Activation {
    function: FunctionId,
    pc: Pc,
    env: usize,
    base: usize,
    scopes_base: usize,
    fresh: bool,
    retained: u16,
    // A tail transfer through an authored application still owes its
    // embedded-result guard. Encode the admitted source index compactly.
    embedded_guard: Option<std::num::NonZeroU32>,
}

/// The caller is saved with its verified resume already installed. The
/// currently executing leaf may change by tail transfer; the continuation
/// always belongs to the original caller and to the inherited scope floor.
struct Continuation {
    caller: Activation,
    dest: Reg,
    mark: usize,
    // The caller's own evidence is read before preparing the callee:
    // a lexical block tail may retire part of that caller's environment
    // even though its Move/LeaveBlock register suffix must still resume.
    frame_free: bool,
}

struct BlockLease {
    mark: usize,
    force_span: Span,
    frame_free: bool,
}

struct BlockReturn {
    caller: Activation,
    dest: Reg,
    target: ActionBlock,
    lease: BlockLease,
    // Keep the original action live until the force has returned.
    _action: Rc<Action>,
}

enum Return {
    Ordinary(Continuation),
    Seeded(Box<seeded::SeededReturn>),
    StagedTuple(Box<staged_tuple::TupleReturn>),
    Context(Box<context_action::ContextReturn>),
    Demand(Box<native_demand::NativeReturn>),
    Force(BlockReturn),
    Root,
}

/// One logical LIFO return stack. Ordinary calls retain their existing
/// tracked storage with seeded native requests. Force storage is separately
/// reserved, but is indexed by that same stack height, not given priority.
/// Pending result checks use the combined depth of all live return owners.
struct ReturnStack<'a> {
    ordinary: TrackedVec<ReturnEntry>,
    force: ForceSlots<'a>,
}

enum ReturnEntry {
    Ordinary(Continuation),
    Seeded(Box<seeded::SeededReturn>),
    StagedTuple(Box<staged_tuple::TupleReturn>),
    Context(Box<context_action::ContextReturn>),
    Demand(Box<native_demand::NativeReturn>),
}

impl<'a> ReturnStack<'a> {
    fn new(force: Option<&'a mut Option<(usize, BlockReturn)>>) -> Self {
        Self {
            ordinary: TrackedVec::new(),
            force: force.map_or(ForceSlots::Disabled, ForceSlots::Inline),
        }
    }

    fn push_call(&mut self, resume: Continuation, span: Span) -> R<()> {
        self.ordinary
            .try_push(ReturnEntry::Ordinary(resume))
            .map_err(|why| error(span, why))
    }

    fn push_seeded(&mut self, resume: Box<seeded::SeededReturn>, span: Span) -> R<()> {
        self.ordinary
            .try_push(ReturnEntry::Seeded(resume))
            .map_err(|why| error(span, why))
    }

    fn push_tuple_application(
        &mut self,
        resume: Box<staged_tuple::TupleReturn>,
        span: Span,
    ) -> R<()> {
        self.ordinary
            .try_push(ReturnEntry::StagedTuple(resume))
            .map_err(|why| error(span, why))
    }

    fn push_context(&mut self, resume: Box<context_action::ContextReturn>, span: Span) -> R<()> {
        self.ordinary
            .try_push(ReturnEntry::Context(resume))
            .map_err(|why| error(span, why))
    }

    fn push_demand(&mut self, resume: Box<native_demand::NativeReturn>, span: Span) -> R<()> {
        self.ordinary
            .try_push(ReturnEntry::Demand(resume))
            .map_err(|why| error(span, why))
    }

    fn depth(&self) -> usize {
        self.ordinary.len() + self.force.live_len()
    }

    fn prepare_force(&mut self, span: Span) -> R<()> {
        self.force.prepare(self.ordinary.len(), span)
    }

    fn push_force(&mut self, resume: BlockReturn) {
        self.force.publish(self.ordinary.len(), resume);
    }

    #[cfg(feature = "backend-audit")]
    fn trace_continuation(&self) -> &'static str {
        let depth = self.ordinary.len();
        let force_next = match &self.force {
            ForceSlots::Disabled => false,
            ForceSlots::Inline(slot) => slot.as_ref().is_some_and(|(at, _)| *at == depth),
            ForceSlots::Tracked(slots) => slots
                .last()
                .is_some_and(|(at, value)| *at == depth && value.is_some()),
        };
        if force_next {
            return "action_force";
        }
        match self.ordinary.last() {
            Some(ReturnEntry::Ordinary(_)) => "ordinary_call",
            Some(ReturnEntry::Seeded(_)) => "seeded_reduction",
            Some(ReturnEntry::StagedTuple(_)) => "staged_tuple",
            Some(ReturnEntry::Context(_)) => "context_action",
            Some(ReturnEntry::Demand(pending)) => pending.trace_family(),
            None => "machine_root",
        }
    }

    fn pop(&mut self) -> Return {
        if let Some(resume) = self.force.pop_at(self.ordinary.len()) {
            return Return::Force(resume);
        }
        match self.ordinary.pop() {
            Some(ReturnEntry::Ordinary(resume)) => Return::Ordinary(resume),
            Some(ReturnEntry::Seeded(resume)) => Return::Seeded(resume),
            Some(ReturnEntry::StagedTuple(resume)) => Return::StagedTuple(resume),
            Some(ReturnEntry::Context(resume)) => Return::Context(resume),
            Some(ReturnEntry::Demand(resume)) => Return::Demand(resume),
            None => Return::Root,
        }
    }
}

struct Expression {
    mark: usize,
    resolved: Option<V>,
    builtin: bool,
}

/// The strictly bounded scalar root borrows inline scratch. Every other
/// machine keeps the same tracked allocation and growth protocol.
enum Scratch<'a, T> {
    Tracked(TrackedVec<T>),
    Inline {
        slots: &'a mut [Option<T>],
        len: usize,
    },
}

impl<T> Scratch<'_, T> {
    fn len(&self) -> usize {
        match self {
            Self::Tracked(values) => values.len(),
            Self::Inline { len, .. } => *len,
        }
    }

    fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        match self {
            Self::Tracked(values) => values.get_mut(index),
            Self::Inline { slots, len } if index < *len => slots[index].as_mut(),
            Self::Inline { .. } => None,
        }
    }

    fn tracked_window_mut(&mut self, range: std::ops::Range<usize>) -> Option<&mut [T]> {
        match self {
            Self::Tracked(values) => values.get_mut(range),
            // Verified straight inline roots cannot perform a user call.
            Self::Inline { .. } => None,
        }
    }

    fn last(&self) -> Option<&T> {
        match self {
            Self::Tracked(values) => values.last(),
            Self::Inline { slots, len } => slots.get(len.checked_sub(1)?)?.as_ref(),
        }
    }

    fn last_mut(&mut self) -> Option<&mut T> {
        let index = self.len().checked_sub(1)?;
        self.get_mut(index)
    }

    fn try_push(&mut self, value: T) -> Result<(), &'static str> {
        match self {
            Self::Tracked(values) => values.try_push(value),
            Self::Inline { slots, len } => {
                let slot = slots
                    .get_mut(*len)
                    .ok_or("invalid verified inline scratch extent")?;
                *slot = Some(value);
                *len += 1;
                Ok(())
            }
        }
    }

    fn pop(&mut self) -> Option<T> {
        match self {
            Self::Tracked(values) => values.pop(),
            Self::Inline { slots, len } => {
                *len = len.checked_sub(1)?;
                slots[*len].take()
            }
        }
    }

    fn truncate(&mut self, to: usize) {
        match self {
            Self::Tracked(values) => values.truncate(to),
            Self::Inline { slots, len } => {
                if to < *len {
                    for slot in &mut slots[to..*len] {
                        *slot = None;
                    }
                    *len = to;
                }
            }
        }
    }
}

struct PendingTuple {
    depth: usize,
    values: ValueBuilder<V>,
}

struct PendingShape {
    depth: usize,
    guard: Box<ReturnShape>,
}

struct Machine<'a> {
    image: &'a Image,
    regs: Scratch<'a, Option<V>>,
    scopes: Scratch<'a, Expression>,
    returns: ReturnStack<'a>,
    tuples: TrackedVec<PendingTuple>,
    construction: Option<Box<constructio::Construction>>,
    shapes: TrackedVec<PendingShape>,
    active: Activation,
    // An authored arm or tail callable inherits its eval-entry reclamation
    // mark but replaces its logical depth slot instead of nesting it.
    entering_mark: Option<usize>,
    // A user-call preparation can reclaim its caller's type-evidence frame.
    // Bind this one transient return proof before that preparation, never
    // recover the old caller's type from a reused frame index afterward.
    return_instance: Option<(FunctionId, Pc, FunctionId, Type)>,
}

/// The root driver and the explicit VM force share ownership and the two
/// force polls. Admission and construction do not enter this protocol.
fn enter_block(
    eval: &mut Eval<'_>,
    block: ActionBlock,
    parent: LexicalEnv,
    force_span: Span,
    root: bool,
) -> R<(usize, BlockLease)> {
    eval.before_force(force_span)?;
    eval.check_action_block_depth(force_span)?;
    eval.effects += 1;
    if root {
        eval.record(Event::VmRootActionForced);
    }
    let mark = eval.frames.len();
    let span = eval.p.node(block.scope).span;
    match eval.block_frame(block.scope, parent, span) {
        Ok(env) => {
            let frame_free = matches!(&eval.p.node(block.scope).ty, Type::Action(item)
                if eval.frame_free_at(item, env));
            Ok((
                env,
                BlockLease {
                    mark,
                    force_span,
                    frame_free,
                },
            ))
        }
        Err(error) => {
            eval.effects -= 1;
            Err(error)
        }
    }
}

fn finish_block(eval: &mut Eval<'_>, lease: BlockLease, result: R<V>) -> R<V> {
    if let Ok(value) = &result {
        // An action-valued payload may own lexical state from this activation.
        // Fatal/cancel exits retain the reference failure path.
        eval.finish_frame_scope(lease.mark, value, |_| lease.frame_free);
    }
    eval.effects -= 1;
    let value = result?;
    crate::hir_eval::cancellation::checkpoint(lease.force_span)?;
    Ok(value)
}

pub(super) fn run_closed_root_action(
    eval: &mut Eval<'_>,
    image: &Image,
    function: FunctionId,
    scope: ExprId,
) -> R<V> {
    let span = eval.p.node(scope).span;
    let block = image.single_block(function, scope, span)?;
    let parent = eval.with_expression(span, |eval| Ok(eval.capture_environment(scope, 0)))?;
    eval.record(Event::VmRootActionConstructed);
    let (env, lease) = enter_block(eval, block, parent, span, true)?;
    let entry_mark = eval.frames.len();
    let result = if image.code.inline_root_locals() {
        run_inline_root(eval, image, block.function, env, entry_mark)
    } else if image.code.general_actions() {
        let mut forces = TrackedVec::new();
        run_tracked(
            eval,
            image,
            block.function,
            env,
            (entry_mark, 0),
            ForceSlots::Tracked(&mut forces),
        )
    } else {
        let mut block_return = None;
        run_tracked(
            eval,
            image,
            block.function,
            env,
            (entry_mark, 0),
            ForceSlots::Inline(&mut block_return),
        )
    };
    finish_block(eval, lease, result)
}

/// Keep the bounded inline carriers off the normal action/VM stack. The
/// admitted body cannot transfer to another function or grow a continuation.
#[inline(never)]
fn run_inline_root(
    eval: &mut Eval<'_>,
    image: &Image,
    function: FunctionId,
    env: usize,
    entry_mark: usize,
) -> R<V> {
    use crate::hir::executable::{MAX_ROOT_LOCAL_DEPTH, MAX_ROOT_LOCAL_REGISTERS};
    const _: () = assert!(
        size_of::<[Option<Option<V>>; MAX_ROOT_LOCAL_REGISTERS]>()
            + size_of::<[Option<Expression>; MAX_ROOT_LOCAL_DEPTH]>()
            <= 8 * 1024
    );
    let mut registers = std::array::from_fn::<_, MAX_ROOT_LOCAL_REGISTERS, _>(|_| None);
    let mut scopes = std::array::from_fn::<_, MAX_ROOT_LOCAL_DEPTH, _>(|_| None);
    let depth = eval.depth;
    let effects = eval.effects;
    let mut block_return = None;
    let mut vm = Machine {
        image,
        regs: Scratch::Inline {
            slots: &mut registers,
            len: 0,
        },
        scopes: Scratch::Inline {
            slots: &mut scopes,
            len: 0,
        },
        returns: ReturnStack::new(Some(&mut block_return)),
        tuples: TrackedVec::new(),
        construction: None,
        shapes: TrackedVec::new(),
        active: image.start(function, env, 0, 0),
        entering_mark: Some(entry_mark),
        return_instance: None,
    };
    let result = vm.execute(eval, None);
    // A failing child never resumes, but its dynamic effect/depth entry
    // must unwind before the outer action's own ownership boundary.
    eval.depth = depth;
    eval.effects = effects;
    result
}

pub(super) fn run(
    eval: &mut Eval<'_>,
    image: &Image,
    function: FunctionId,
    env: usize,
    entry: (usize, u16),
) -> R<V> {
    run_tracked(eval, image, function, env, entry, ForceSlots::Disabled)
}

fn run_tracked(
    eval: &mut Eval<'_>,
    image: &Image,
    function: FunctionId,
    env: usize,
    entry: (usize, u16),
    block_return: ForceSlots<'_>,
) -> R<V> {
    let (entry_mark, retained) = entry;
    let depth = eval.depth;
    let effects = eval.effects;
    let mut vm = Machine {
        image,
        regs: Scratch::Tracked(TrackedVec::new()),
        scopes: Scratch::Tracked(TrackedVec::new()),
        returns: ReturnStack {
            ordinary: TrackedVec::new(),
            force: block_return,
        },
        tuples: TrackedVec::new(),
        construction: None,
        shapes: TrackedVec::new(),
        active: image.start(function, env, 0, 0),
        entering_mark: Some(entry_mark),
        return_instance: None,
    };
    vm.active.retained = retained;
    let result = vm.execute(eval, None);
    // The reference stack would have unwound each with_expression scope on
    // failure. Reset only this bridge's contribution, including on cancel.
    eval.depth = depth;
    eval.effects = effects;
    result
}

/// The strict fold's driver and verified scalar callback code share one
/// iterative machine. A non-scalar prefix can use the ordinary application
/// bridge once; supported scalar callbacks return directly to the fold driver
/// without a Rust stack bridge for each iteration.
pub(super) fn run_fold<'a>(
    eval: &mut Eval<'_>,
    images: &'a Images,
    f: V,
    seed: V,
    source: V,
    span: Span,
) -> R<V> {
    let depth = eval.depth;
    let ready = ReadyFold::start(f, seed, source, span)?;
    let step = ready.step(eval.frames.len());
    let (entry, pending) = match advance_fold(eval, images, step)? {
        FoldDispatch::Call(entry, pending) => (entry, pending),
        FoldDispatch::Done(value) => return Ok(value),
    };
    let mut vm = Machine {
        image: entry.image,
        regs: Scratch::Tracked(TrackedVec::new()),
        scopes: Scratch::Tracked(TrackedVec::new()),
        returns: ReturnStack::new(None),
        tuples: TrackedVec::new(),
        construction: None,
        shapes: TrackedVec::new(),
        active: entry.image.start(entry.function, entry.env, 0, 0),
        entering_mark: Some(entry.body_mark),
        return_instance: None,
    };
    let mut pending = Some(pending);
    let mut call_mark = entry.application_mark;
    let mut callback_span = entry.span;
    let mut receive = |vm: &mut Machine<'a>, eval: &mut Eval<'_>, value: V| {
        let value = wide::guard_value(value).map_err(|why| error(callback_span, why))?;
        eval.finish_frame_scope(call_mark, &value, |_| true);
        eval.record(Event::VmFoldCallbackVmReturn);
        let returned = pending
            .take()
            .ok_or_else(|| invariant(span, "missing native callback return token"))?;
        let next = finish_fold_callback(eval, returned, value)?;
        match advance_fold(eval, images, next)? {
            FoldDispatch::Done(value) => Ok(Some(value)),
            FoldDispatch::Call(entry, resume) => {
                pending = Some(resume);
                call_mark = entry.application_mark;
                callback_span = entry.span;
                vm.regs.truncate(0);
                vm.image = entry.image;
                vm.active = entry.image.start(entry.function, entry.env, 0, 0);
                vm.entering_mark = Some(entry.body_mark);
                Ok(None)
            }
        }
    };
    let result = vm.execute(eval, Some(&mut receive));
    eval.depth = depth;
    result
}

struct FoldEntry<'a> {
    image: &'a Image,
    function: FunctionId,
    env: usize,
    /// Preserve the frame prepared by the application while its body is
    /// live, including during any ordinary tail transfer by that body.
    body_mark: usize,
    /// Clean up the application frame only after delivery of its result.
    application_mark: usize,
    span: Span,
}

enum FoldDispatch<'a> {
    Done(V),
    Call(FoldEntry<'a>, PendingFold),
}

/// Only an ordinary user callable can begin the native protocol. A known
/// direct scalar callback or a code image with a checked candidate closure
/// can make progress. Authority and contextual dispatch are never checked
/// early or inferred from successful callback execution.
pub(super) fn can_resume_fold(program: &HirProgram, value: &V, images: &Images) -> bool {
    use crate::hir::ExprKind;
    let V::Fun(f) = value else {
        return false;
    };
    let Function::User { descriptor, .. } = &f.code else {
        return false;
    };
    let has_executable_body = |body: ExprId| {
        matches!(program.node(body).ty, Type::Prim(_))
            && images
                .scalar
                .iter()
                .flatten()
                .any(|image| image.body(body).is_some())
    };
    if has_executable_body(descriptor.body) {
        return true;
    }
    // Support the exact, statically known falling-through closure body, not
    // an arbitrary computed or branched function result. The checked
    // first stage still evaluates all its steps in the original order.
    let body = match &program.node(descriptor.body).kind {
        ExprKind::Block {
            suspended: false,
            tail: Some(tail),
            ..
        } => *tail,
        _ => descriptor.body,
    };
    matches!(program.node(body).kind, ExprKind::Closure { body, .. } if has_executable_body(body))
}

fn finish_fold_callback(eval: &mut Eval<'_>, pending: PendingFold, value: V) -> R<FoldStep> {
    eval.record(Event::VmFoldCallbackResume);
    Ok(match pending.resume(Ok(value))? {
        Resumed::Call(callback) => FoldStep::Call(callback),
        Resumed::Element(completed) => completed
            .finish(|mark, value| eval.finish_frame_scope(mark, value, |_| true))?
            .step(eval.frames.len()),
    })
}

fn advance_fold<'a>(
    eval: &mut Eval<'_>,
    images: &'a Images,
    mut step: FoldStep,
) -> R<FoldDispatch<'a>> {
    use super::call_args::CallArgs;
    loop {
        let call = match step {
            FoldStep::Call(call) => call,
            FoldStep::Done(value) => return Ok(FoldDispatch::Done(value)),
        };
        let mark = eval.frames.len();
        let frame_free = Eval::application_frame_free(&call.callee, 1, None);
        let prepared = eval.prepare_apply(
            call.callee,
            CallArgs::unary(call.argument),
            None,
            None,
            call.span,
            None,
        )?;
        if let Evaluation::Next(body, env) | Evaluation::Guarded(body, env) = prepared {
            // Closed scalar output cannot retain a callback frame or require
            // a deferred shape guard. Callable results and unchecked evidence
            // keep the existing application and ownership boundary.
            let node = eval.p.node(body);
            if matches!(node.ty, Type::Prim(_)) {
                if let Some((image, function)) = images.eligible(eval, body, env) {
                    return Ok(FoldDispatch::Call(
                        FoldEntry {
                            image,
                            function,
                            env,
                            body_mark: eval.frames.len(),
                            application_mark: mark,
                            span: node.span,
                        },
                        call.return_to,
                    ));
                }
            }
        }
        let value = eval.finish_application(prepared, mark, frame_free)?;
        step = finish_fold_callback(eval, call.return_to, value)?;
    }
}

type RootReturn<'a, 'h, 'f> = dyn FnMut(&mut Machine<'a>, &mut Eval<'h>, V) -> R<Option<V>> + 'f;

#[inline(never)]
fn wrap_scalar_result(
    eval: &mut Eval<'_>,
    env: usize,
    source: ExprId,
    value: V,
    span: Span,
) -> R<V> {
    let call = ExecutionIr::from_prepared(eval.p)
        .kernel_call(source)
        .ok_or_else(|| invariant(span, "missing verified scalar Result constructor"))?;
    eval.invoke_kernel_call(source, &call, env, vec![value])
}

impl<'a> Machine<'a> {
    fn index(&self, reg: Reg, span: Span) -> R<usize> {
        let formals = self.image.code.functions[self.active.function.0 as usize].arity;
        let index = reg
            .index()
            .checked_sub(usize::from(formals))
            .ok_or_else(|| invariant(span, "formal used as a VM temporary"))?;
        self.active
            .base
            .checked_add(index)
            .ok_or_else(|| invariant(span, "VM register index overflow"))
    }

    fn take(&mut self, reg: Reg, span: Span) -> R<V> {
        let index = self.index(reg, span)?;
        self.regs
            .get_mut(index)
            .and_then(Option::take)
            .ok_or_else(|| invariant(span, "uninitialized verified scalar register"))
    }

    fn put(&mut self, reg: Reg, value: V, span: Span) -> R<()> {
        let index = self.index(reg, span)?;
        if self.lazy_registers() {
            // Do not lease registers of unvisited later initializers
            // or the tail before an earlier authored failure can occur.
            while self.regs.len() <= index {
                self.regs.try_push(None).map_err(|why| error(span, why))?;
            }
        }
        let cell = self
            .regs
            .get_mut(index)
            .ok_or_else(|| invariant(span, "invalid verified scalar destination"))?;
        *cell = Some(value);
        Ok(())
    }

    fn exit_expression(&mut self, eval: &mut Eval<'_>, span: Span) -> R<Expression> {
        let scope = self
            .scopes
            .pop()
            .ok_or_else(|| invariant(span, "missing VM expression scope"))?;
        eval.depth -= 1;
        Ok(scope)
    }

    fn end_value(&mut self, eval: &mut Eval<'_>, reg: Reg, span: Span) -> R<()> {
        let scope = self.exit_expression(eval, span)?;
        let mut value = wide::guard_value(self.take(reg, span)?).map_err(|why| error(span, why))?;
        if scope.builtin {
            value = wide::guard_embedded(value).map_err(|why| error(span, why))?;
        }
        value = captura::instantiate_native_reference(
            eval.p,
            value,
            || {
                let ty = self.image.code.register_type(self.active.function, reg)?;
                Some(eval.type_at(&ty, self.active.env))
            },
            span,
        )?;
        if self.image.code.functions[self.active.function.0 as usize].has_type_evidence() {
            let template = self
                .image
                .code
                .register_type(self.active.function, reg)
                .ok_or_else(|| invariant(span, "generic value lost its verified type"))?;
            let checked = eval.type_at(&template, self.active.env);
            if matches!(checked, Type::Fun(..)) {
                value = Eval::specialize_result(value, checked);
            }
            eval.finish_frame_scope(scope.mark, &value, |eval| {
                eval.frame_free_at(&template, self.active.env)
            });
            return self.put(reg, value, span);
        }
        let callable = self.image.code.register_callable(self.active.function, reg);
        if let Some(signature) = callable {
            let signature = eval.type_for_dispatch(signature, self.active.env);
            value = Eval::specialize_result(value, signature.into_owned());
        }
        let whole = self.image.code.register_whole(self.active.function, reg);
        eval.finish_frame_scope(scope.mark, &value, |eval| {
            callable.is_none() && whole.is_none_or(|ty| eval.frame_free_at(ty, self.active.env))
        });
        self.put(reg, value, span)
    }

    fn binding(&self, program: &HirProgram, binding: Binding, span: Span) -> R<(usize, SymbolId)> {
        match binding {
            Binding::Formal(id) => self.image.code.functions[self.active.function.0 as usize]
                .origin
                .formals(program)
                .and_then(|formals| formals.get(id.index()))
                .map(|symbol| (self.active.env, *symbol))
                .ok_or_else(|| invariant(span, "invalid verified scalar formal")),
            Binding::Lexical(symbol) => Ok((self.active.env, symbol)),
            Binding::Capture { .. } => Err(invariant(span, "capture requires checked index")),
            Binding::Global(id) => self
                .image
                .declaration(program, self.image.code.globals[id.0 as usize])
                .map(|decl| (0, decl.symbol))
                .ok_or_else(|| invariant(span, "invalid verified scalar global")),
        }
    }

    fn lazy_registers(&self) -> bool {
        self.active_is_action()
            && (self.image.code.has_root_locals() || self.image.code.general_actions())
    }

    fn active_is_action(&self) -> bool {
        matches!(
            self.image.code.functions[self.active.function.0 as usize].origin,
            Origin::RootActionTail { .. }
                | Origin::NestedActionBody { .. }
                | Origin::ActionBody { .. }
        )
    }

    fn return_site(&self, at: Pc, callee: FunctionId, span: Span) -> R<ReturnSite> {
        self.image
            .code
            .return_site(self.active.function, at, callee)
            .ok_or_else(|| invariant(span, "missing verified return owner or destination"))
    }

    fn call_result_frame_free(&self, eval: &Eval<'_>, dest: Reg) -> bool {
        if self.image.code.functions[self.active.function.0 as usize].has_type_evidence() {
            return self
                .image
                .code
                .register_type(self.active.function, dest)
                .is_some_and(|ty| eval.frame_free_at(&ty, self.active.env));
        }
        self.image
            .code
            .register_callable(self.active.function, dest)
            .is_none()
            && self
                .image
                .code
                .register_whole(self.active.function, dest)
                .is_none_or(|ty| eval.frame_free_at(ty, self.active.env))
    }

    fn hold_shape_return(&mut self, depth: usize, guard: Box<ReturnShape>) -> R<()> {
        let span = guard.span;
        self.shapes
            .try_push(PendingShape { depth, guard })
            .map_err(|why| error(span, why))
    }

    fn enter_checked_call(
        &mut self,
        eval: &mut Eval<'_>,
        function: FunctionId,
        env: usize,
        at: Pc,
        (mark, guarded, frame_free, shape): (usize, bool, bool, Option<Box<ReturnShape>>),
        span: Span,
    ) -> R<()> {
        let checked_site = self.checked_call_return_site(eval, function, env, at, span)?;
        let ReturnSite {
            caller,
            dest,
            resume,
        } = checked_site;
        debug_assert_eq!(caller, self.active.function);
        let scope = self.exit_expression(eval, span)?;
        let embedded_guard = (scope.builtin && self.image.code.islands())
            .then(|| self.image.code.code[at.0 as usize].source.0 as u32 + 1)
            .and_then(std::num::NonZeroU32::new);
        self.entering_mark = Some(mark);
        let scopes = self.scopes.len();
        // An action owner must remain live even for a syntactically terminal
        // expression. In particular, a local initializer must still publish
        // its result, and the root must discharge its own force lease.
        let tail = scopes == self.active.scopes_base && !self.active_is_action();
        let retains = guarded || shape.is_some();
        let retained = u16::from(retains) + if tail { self.active.retained } else { 0 };
        if retains && retained >= eval.max_depth {
            return Err(match &shape {
                Some(guard) => error(
                    guard.span,
                    "pending result shape checks exceed the configured depth limit",
                ),
                None => error(span, "tail call may retain a recursively nested value or environment beyond the configured depth limit"),
            });
        }
        if let Some(guard) = shape {
            let depth = self.returns.depth() + usize::from(!tail);
            self.hold_shape_return(depth, guard)?;
        }
        if tail {
            self.relinquish_tail_blocks(span)?;
            eval.record(Event::VmTailTransfer);
            self.regs.truncate(self.active.base);
            let embedded_guard = embedded_guard.or(self.active.embedded_guard);
            self.active = self.image.start(function, env, self.active.base, scopes);
            self.active.retained = retained;
            self.active.embedded_guard = embedded_guard;
        } else {
            self.active.pc = resume;
            let mut next = self.image.start(function, env, self.regs.len(), scopes);
            next.retained = retained;
            next.embedded_guard = embedded_guard;
            let caller = std::mem::replace(&mut self.active, next);
            self.returns.push_call(
                Continuation {
                    caller,
                    dest,
                    mark: scope.mark,
                    frame_free,
                },
                span,
            )?;
        }
        Ok(())
    }

    fn checked_call_return_site(
        &mut self,
        eval: &Eval<'_>,
        function: FunctionId,
        env: usize,
        at: Pc,
        span: Span,
    ) -> R<ReturnSite> {
        let generic = self.image.code.functions[function.0 as usize].has_type_evidence()
            || self.image.code.functions[self.active.function.0 as usize].has_type_evidence();
        if generic {
            let invalid = || invariant(span, "generic VM return types changed lexical instance");
            let site = self
                .image
                .code
                .instantiated_return_site(self.active.function, at, function)
                .ok_or_else(invalid)?;
            let (caller, call, target, expected) =
                self.return_instance.take().ok_or_else(invalid)?;
            if caller != self.active.function || call != at || target != function {
                return Err(invalid());
            }
            let returned = self.image.code.result_type(function).ok_or_else(invalid)?;
            let returned = eval.type_at(&returned, env);
            let symbolic = expected.find_map(Type::variable_id).is_some();
            let checked_producer = || {
                let code = &self.image.code;
                let ir = ExecutionIr::from_prepared(eval.p);
                code.native_prefix_return(at, function).is_some()
                    || code.predicate_return(at, function).is_some()
                    || code
                        .symbolic_query_return(at, function)
                        .is_some_and(|proof| proof.accepts_type(eval.p, &returned))
                    || code
                        .table_operand_return(at, function)
                        .is_some_and(|proof| {
                            empty_extension::result_instance(eval.p, proof.origin, &returned)
                        })
                    || code
                        .empty_extension_return(at, function)
                        .is_some_and(|origin| {
                            crate::hir::NativeKernelSite::empty_extension_result(
                                ir, origin, &returned,
                            )
                        })
                    || code
                        .deferred_extension_return(at, function)
                        .is_some_and(|proof| match proof {
                            DeferredExtensionResult::Closure(body) => {
                                eval.p.callable_descriptor(body).is_some_and(|descriptor| {
                                    crate::hir::executable::signature_instance_in(
                                        Some(eval.p),
                                        &descriptor.declared,
                                        &returned,
                                    )
                                })
                            }
                            DeferredExtensionResult::Table(origin) => {
                                crate::hir::NativeKernelSite::empty_extension_result(
                                    ir, origin, &returned,
                                )
                            }
                        })
                    || code
                        .table_materializer_return(at, function)
                        .is_some_and(|origin| {
                            crate::hir::NativeKernelSite::table_materializer_result(
                                ir, origin, &returned,
                            )
                        })
            };
            // A checked producer may return an abstract variable under
            // another name. Both directions preserve its known structure
            // and repeated variables across the return boundary.
            let same_type =
                crate::hir::executable::equivalent_value_template(eval.p, &expected, &returned)
                    || symbolic
                        && checked_producer()
                        && crate::hir::executable::signature_instance_in(
                            Some(eval.p),
                            &expected,
                            &returned,
                        )
                        && crate::hir::executable::signature_instance_in(
                            Some(eval.p),
                            &returned,
                            &expected,
                        );
            if !same_type {
                return Err(invalid());
            }
            Ok(site)
        } else {
            // A resolved instance belongs to one exact pending generic call.
            // Ordinary entries must never retain it for a later transfer.
            debug_assert!(self.return_instance.is_none());
            self.return_instance = None;
            self.return_site(at, function, span)
        }
    }

    pub(super) fn prepare_return_instance(
        &mut self,
        eval: &Eval<'_>,
        at: Pc,
        function: FunctionId,
        span: Span,
    ) -> R<()> {
        self.return_instance = None;
        if !self.image.code.functions[function.0 as usize].has_type_evidence()
            && !self.image.code.functions[self.active.function.0 as usize].has_type_evidence()
        {
            return Ok(());
        }
        let invalid = || invariant(span, "generic VM return lacks its source type instance");
        let site = self
            .image
            .code
            .instantiated_return_site(self.active.function, at, function)
            .ok_or_else(invalid)?;
        let expected = self
            .image
            .code
            .register_type(self.active.function, site.dest)
            .ok_or_else(invalid)?;
        let expected = eval.type_at(&expected, self.active.env);
        let source = self.image.code.code[at.0 as usize].source;
        let authored = eval.type_at(&eval.p.node(source).ty, self.active.env);
        if !crate::hir::executable::equivalent_type(&expected, &authored)
            || expected.find_map(Type::variable_id).is_some()
                && !crate::hir::executable::generic_value_template(&expected)
                && !self.image.code.permits_symbolic_return(at, function)
        {
            return Err(invalid());
        }
        self.return_instance = Some((self.active.function, at, function, expected));
        Ok(())
    }

    fn check_extension_closure_return(
        &self,
        eval: &Eval<'_>,
        body: ExprId,
        value: &V,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "deferred extension returned a foreign closure");
        let V::Fun(fun) = value else {
            return Err(invalid());
        };
        let Function::User { env, .. } = &fun.code else {
            return Err(invalid());
        };
        let function = self.image.body(body).ok_or_else(invalid)?;
        // Finish specialized the result before its lexical frame could be retired.
        let signature = fun.instance.as_ref().ok_or_else(invalid)?;
        if captura::checked_user_callable(
            self.image,
            eval.p,
            eval.callable_descriptors.as_deref(),
            value,
            signature,
            span,
        )? != (function, 0)
        {
            return Err(invalid());
        }
        self.preflight_inherited_callable(eval, function, value, span)?;
        // Linked captures must come from this invocation. Root-only and
        // owned scalar captures have no activation reference to retain.
        let Some(mut frame) = env.linked_frame().filter(|&frame| frame != 0) else {
            return Ok(());
        };
        for _ in 0..eval.frames.len() {
            let active = eval.frames.get(frame).ok_or_else(invalid)?;
            if frame == self.active.env {
                return Ok(());
            }
            frame = active
                .parent
                .as_ref()
                .and_then(LexicalEnv::linked_frame)
                .ok_or_else(invalid)?;
        }
        Err(invalid())
    }

    fn check_inherited_evidence(
        &self,
        eval: &Eval<'_>,
        function: FunctionId,
        env: usize,
        span: Span,
    ) -> R<()> {
        let invalid = || {
            invariant(
                span,
                "VM inherited type evidence lost its lexical source owner",
            )
        };
        for capture in &self.image.code.functions[function.0 as usize].inherited {
            let layout = eval
                .lexical_slots
                .entry(capture.owner)
                .ok_or_else(invalid)?;
            let mut current = Some(env);
            let mut remaining = eval.frames.len();
            let mut found = false;
            while let Some(index) = current {
                if remaining == 0 {
                    break;
                }
                remaining -= 1;
                let frame = eval.frames.get(index).ok_or_else(invalid)?;
                if frame.layout == layout {
                    let template = match capture.kind {
                        TypeEvidenceKind::Type => {
                            let ty = Type::Var(capture.variable);
                            // A checked application may leave an ordinary type
                            // parameter abstract. Its exact lexical owner must
                            // still be present, and another frame cannot supply
                            // a different instance for that capture.
                            (frame.evidence.owns_type(capture.owner, capture.variable)
                                || eval.type_at(&ty, index) == ty)
                                .then_some(ty)
                        }
                        TypeEvidenceKind::Row if frame.evidence.owns_row(capture.variable) => {
                            Some(Type::Record(crate::types::Row {
                                fields: Vec::new(),
                                tail: Some(capture.variable),
                            }))
                        }
                        _ => None,
                    };
                    if let Some(template) = template {
                        let inherited = eval.type_at(&template, index);
                        let prepared = eval.type_at(&template, env);
                        // A call can fit the same row again from its checked
                        // result with a different order. The retained owner
                        // still has to supply the concrete residual shape.
                        found = (capture.kind == TypeEvidenceKind::Type
                            || inherited.find_map(Type::variable_id).is_none())
                            && crate::hir::executable::equivalent_type(&inherited, &prepared);
                    }
                    break;
                }
                current = frame.parent.as_ref().and_then(LexicalEnv::linked_frame);
            }
            if !found {
                return Err(invalid());
            }
        }
        Ok(())
    }

    fn preflight_inherited_env(
        &self,
        eval: &Eval<'_>,
        function: FunctionId,
        parent: &LexicalEnv,
        span: Span,
    ) -> R<()> {
        if self.image.code.functions[function.0 as usize]
            .inherited
            .is_empty()
            && self.image.code.functions[function.0 as usize]
                .inherited_constructors
                .is_empty()
        {
            return Ok(());
        }
        let env = parent.linked_frame().ok_or_else(|| {
            invariant(
                span,
                "VM inherited type evidence has no retained lexical link",
            )
        })?;
        self.check_inherited_evidence(eval, function, env, span)?;
        self.check_constructor_evidence(eval, function, env, false, span)
    }

    fn preflight_inherited_callable(
        &self,
        eval: &Eval<'_>,
        function: FunctionId,
        callable: &V,
        span: Span,
    ) -> R<()> {
        if self.image.code.functions[function.0 as usize]
            .inherited
            .is_empty()
            && self.image.code.functions[function.0 as usize]
                .inherited_constructors
                .is_empty()
        {
            return Ok(());
        }
        let V::Fun(fun) = callable else {
            return Err(invariant(span, "VM inherited callable is not a user body"));
        };
        let Function::User { env, .. } = &fun.code else {
            return Err(invariant(span, "VM inherited callable is not a user body"));
        };
        self.preflight_inherited_env(eval, function, env, span)
    }

    fn check_constructor_evidence(
        &self,
        eval: &Eval<'_>,
        function: FunctionId,
        env: usize,
        own: bool,
        span: Span,
    ) -> R<()> {
        let info = &self.image.code.functions[function.0 as usize];
        let invalid = || {
            invariant(
                span,
                "VM constructor evidence lost its source binder or supported instance",
            )
        };
        let required = info
            .constructors
            .iter()
            .filter(|_| own)
            .chain(&info.inherited_constructors);
        for capture in required {
            let layout = eval
                .lexical_slots
                .entry(capture.owner)
                .ok_or_else(invalid)?;
            let mut current = Some(env);
            let mut remaining = eval.frames.len();
            let mut found = false;
            while let Some(index) = current {
                if remaining == 0 {
                    break;
                }
                remaining -= 1;
                let frame = eval.frames.get(index).ok_or_else(invalid)?;
                if frame.layout == layout {
                    if frame.evidence.owns_head(capture.owner, capture.head) {
                        let template = Type::ApplyCtor(
                            capture.head,
                            Box::new(Type::Prim(crate::types::Prim::Unit)),
                        );
                        let captured = eval.type_at(&template, index);
                        let prepared = eval.type_at(&template, env);
                        found = !matches!(prepared, Type::ApplyCtor(..))
                            && crate::hir::executable::equivalent_type(&captured, &prepared)
                            && capture.capabilities.iter().all(|capability| {
                                context_calls::supports_constructor_capability(
                                    eval.p, &prepared, capability,
                                )
                            });
                    }
                    break;
                }
                current = frame.parent.as_ref().and_then(LexicalEnv::linked_frame);
            }
            if !found {
                return Err(invalid());
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn attempt_ready_packed(&mut self, eval: &mut Eval<'_>, at: Pc, span: Span) -> R<()> {
        use crate::hir_eval::numerical_plan::{self, Attempt};
        let (site, startup_compare) = match self.image.ready_entries.get(self.active.function, at) {
            Some(ReadyEntry::Body(site)) => (site, false),
            Some(ReadyEntry::StartupComparison(site))
                if eval.vm_startup_active
                    && eval.backend == ExecutionBackend::Vm
                    && self.active.env == 0
                    && !eval.controlled
                    && crate::hir_eval::resources::optimized() =>
            {
                eval.record(Event::VmStartupReadyCompareAttempt);
                (site, true)
            }
            _ => return Ok(()),
        };
        match numerical_plan::try_vm_ready(eval, site.origin, self.active.env) {
            Attempt::Done(value) => {
                self.put(site.dest, value?, span)?;
                let scope = self.scopes.last_mut().ok_or_else(|| {
                    invariant(span, "verified packed root lacks an expression scope")
                })?;
                scope.builtin = true;
                self.active.pc = site.finish;
                if startup_compare {
                    // Count the two authored startup kernels the checked plan
                    // charged. This is separate from its physical commitment.
                    eval.record(Event::VmStartupNumericCall); // Negate
                    eval.record(Event::VmStartupNumericCall); // Le
                    eval.record(Event::VmStartupReadyCompareCommit);
                } else {
                    eval.record(Event::VmReadyPackedCommit);
                }
            }
            Attempt::Replay => {
                if startup_compare {
                    eval.record(Event::VmStartupReadyCompareReplay);
                } else {
                    eval.record(Event::VmReadyPackedReplay);
                    #[cfg(test)]
                    ready_packed_tests::record_replay();
                }
            }
            Attempt::Miss => {}
        }
        Ok(())
    }

    fn execute<'h>(
        &mut self,
        eval: &mut Eval<'h>,
        mut on_root_return: Option<&mut RootReturn<'a, 'h, '_>>,
    ) -> R<V> {
        use super::call_args::CallArgs;
        #[cfg(feature = "backend-audit")]
        let _reference_scope = eval.reference_audit.map(|audit| audit.machine());
        #[cfg(feature = "backend-audit")]
        let trace = eval
            .reference_audit
            .and_then(super::audit::ReferenceAudit::trace);
        eval.record(Event::VmImageEntry);
        #[cfg(test)]
        let _construction_watch = constructio::watch::machine();
        #[cfg(test)]
        let (profiling, mut previous) = (opcode_pairs::active(), None);
        #[cfg(test)]
        let literal_finish_trial = leaf_trial::enabled();
        loop {
            let at = self.active.pc;
            let instruction = &self.image.code.code[at.0 as usize];
            if self.active.fresh
                && at == self.image.code.functions[self.active.function.0 as usize].start
            {
                self.check_inherited_evidence(
                    eval,
                    self.active.function,
                    self.active.env,
                    self.image.code.span(instruction.source),
                )?;
                self.check_constructor_evidence(
                    eval,
                    self.active.function,
                    self.active.env,
                    true,
                    self.image.code.span(instruction.source),
                )?;
            }
            #[cfg(feature = "backend-audit")]
            if let Some(trace) = trace {
                let kind = match instruction.op {
                    Instruction::Call { site, .. } => {
                        match self.image.code.sites[site.0 as usize].callee {
                            Callee::Native(native) => {
                                crate::builtins::for_operation(native.operation)
                                    .map_or("shared_kernel", |entry| entry.canonical)
                            }
                            Callee::Stream(_) => "stream_demand",
                            Callee::Query(_) => "query_demand",
                            Callee::Numerical(_) => "numerical_demand",
                            Callee::Traversal(_) | Callee::ContextTraversal(_) => {
                                "traversal_demand"
                            }
                            Callee::Map(_) => "sequence_map",
                            Callee::NominalMethod(_) | Callee::NominalStructure(_) => {
                                "authored_contextual"
                            }
                            Callee::StructuralFold(_) => "structural_fold",
                            Callee::OrderedTraversal(_) => "ordered_traversal",
                            Callee::WitnessedContext(_) => "witnessed_contextual",
                            Callee::Sort(_) => "stable_sort",
                            Callee::WindowMap(_) => "window_map",
                            Callee::PartialContext(_) => "partial_context",
                            Callee::DictionaryComprehension(_) => "dictionary_comprehension",
                            Callee::SequenceApplicative(_) => "sequence_applicative",
                            Callee::Pairwise(_) => "array_pairwise",
                            Callee::CellMap(_) => "array_cell_map",
                            Callee::AxisReduction(_) => "array_axis_reduction",
                            Callee::DerivedContraction(_) => "array_derived_contraction",
                            Callee::MultiInput(_) => "array_multi_input",
                            Callee::SeqBind(_) => "sequence_bind",
                            Callee::Join(_) => "join_keys",
                            Callee::Filter(_) => "filter_rows",
                            Callee::SequenceReduction(site) => {
                                if site.operation == CoreOp::InclusiveScan {
                                    "inclusive_scan"
                                } else {
                                    "sequence_reduce"
                                }
                            }
                            Callee::Iterate(_) => "iterate",
                            Callee::RecordUpdate(_) => "record_update",
                            Callee::TableSelect(_) => "table_select",
                            Callee::TableReshape(_) => "table_reshape",
                            Callee::DistinctBy(_) => "distinct_by",
                            Callee::GroupSummary(_) => "group_summary",
                            Callee::Group(_) => "group",
                            Callee::WindowColumn(_) => "window_column",
                            Callee::Spectral(_) => "spectral_demand",
                            Callee::Context(_) => "context",
                            Callee::Seeded(_) => "seeded",
                            _ => "call",
                        }
                    }
                    Instruction::ForceBlock { .. } | Instruction::ForceHostLeaf { .. } => "force",
                    Instruction::Action(_) => "action",
                    Instruction::Return(_) => "return",
                    Instruction::Finish(_) => "result_settlement",
                    _ => "instruction",
                };
                trace.machine_location(super::audit_trace::MachineLocation {
                    function: self.active.function.0,
                    pc: at.0,
                    expr_id: instruction.source.0,
                    instruction: kind,
                    continuation: self.returns.trace_continuation(),
                });
            }
            #[cfg(test)]
            if profiling {
                let site =
                    opcode_pairs::Site::new(self.active.function, self.active.pc, instruction);
                opcode_pairs::observe(previous.replace(site), site);
            }
            self.active.pc.0 += 1;
            let span = self.image.code.span(instruction.source);
            eval.record(Event::ScalarVmInstruction);
            match instruction.op {
                Instruction::Enter | Instruction::EnterRecoveryArm => {
                    eval.enter_expression(span)?;
                    let mark = self
                        .entering_mark
                        .take()
                        .unwrap_or_else(|| eval.frames.len());
                    self.scopes
                        .try_push(Expression {
                            mark,
                            resolved: None,
                            builtin: false,
                        })
                        .map_err(|why| error(span, why))?;
                    if matches!(instruction.op, Instruction::EnterRecoveryArm) {
                        eval.record(Event::VmRecoverSelected);
                    }
                    if self.active.fresh {
                        let desc = &self.image.code.functions[self.active.function.0 as usize];
                        if !self.lazy_registers() {
                            for _ in usize::from(desc.arity)..desc.register_count() {
                                self.regs.try_push(None).map_err(|why| error(span, why))?;
                            }
                        }
                        self.active.fresh = false;
                        match desc.origin {
                            Origin::MatchArm { .. } => eval.record(Event::VmMatchSelected),
                            Origin::RecoveryArm { .. } => eval.record(Event::VmRecoverSelected),
                            Origin::NestedActionBody { .. } => {
                                eval.record(Event::VmNestedActionEntered)
                            }
                            _ => {}
                        }
                        self.attempt_ready_packed(eval, at, span)?;
                    }
                }
                Instruction::Constant { dest } => {
                    let node = eval.p.node(instruction.source);
                    let ExprKind::Literal(literal) = &node.kind else {
                        return Err(invariant(
                            span,
                            "verified constant lacks its source literal",
                        ));
                    };
                    let value = eval.eval_literal(literal, &node.ty, self.active.env, span)?;
                    self.put(dest, value, span)?;
                    #[cfg(test)]
                    if literal_finish_trial {
                        if let Some((end, reg)) = self
                            .image
                            .code
                            .literal_finish(self.active.function, self.active.pc)
                        {
                            // Only the next dispatcher loop is omitted. Both
                            // virtual instructions still report their original
                            // attempted dispatch, at its original guard.
                            if profiling {
                                let site = opcode_pairs::Site::new(
                                    self.active.function,
                                    self.active.pc,
                                    end,
                                );
                                opcode_pairs::observe(previous.replace(site), site);
                            }
                            self.active.pc.0 += 1;
                            let end_span = self.image.code.span(end.source);
                            eval.record(Event::ScalarVmInstruction);
                            leaf_trial::attempt();
                            self.end_value(eval, reg, end_span)?;
                            leaf_trial::complete();
                        }
                    }
                }
                Instruction::Read { dest, binding } => {
                    let value = if let Binding::Capture { slot, symbol } = binding {
                        eval.vm_capture(self.active.env, instruction.source, slot, symbol, span)?
                    } else {
                        let (env, symbol) = self.binding(eval.p, binding, span)?;
                        eval.load_at(env, instruction.source, symbol, span)?
                    };
                    self.put(dest, value, span)?;
                }
                Instruction::Construct(op) => self.construct(eval, instruction.source, op, span)?,
                Instruction::Capture(op) => self.capture(eval, instruction.source, op, span)?,

                Instruction::PrepareRootLocal { slot, span } => {
                    eval.prepare_slot(self.active.env, usize::from(slot), span)?;
                }
                Instruction::StoreRootLocal { slot, source, span } => {
                    let value = self.take(source, span)?;
                    eval.put_slot(self.active.env, usize::from(slot), value, span)?;
                    eval.record(Event::VmRootLocalBind);
                }
                Instruction::BeginTuple { width } => {
                    let values = ValueBuilder::try_slots(usize::from(width))
                        .map_err(|reason| error(span, reason))?;
                    self.tuples
                        .try_push(PendingTuple {
                            depth: self.scopes.len(),
                            values,
                        })
                        .map_err(|reason| error(span, reason))?;
                }
                Instruction::PushTuple { child } => {
                    let value = self.take(child, span)?;
                    let tuple = self
                        .tuples
                        .last_mut()
                        .filter(|tuple| tuple.depth == self.scopes.len())
                        .ok_or_else(|| {
                            invariant(span, "verified tuple operand lacks its pending buffer")
                        })?;
                    tuple.values.push(Ok(value), |reason| error(span, reason))?;
                }
                Instruction::FinishTuple { dest } => {
                    let tuple = self
                        .tuples
                        .pop()
                        .filter(|tuple| tuple.depth == self.scopes.len())
                        .ok_or_else(|| {
                            invariant(span, "verified tuple lacks its pending buffer")
                        })?;
                    let value = tuple
                        .values
                        .finish()
                        .map_err(|reason| error(span, reason))?;
                    self.put(dest, V::Tuple(value), span)?;
                    eval.record(Event::VmTupleConstructions);
                }
                Instruction::Project {
                    dest,
                    operand,
                    field_slot,
                } => {
                    let ExprKind::Call(Target::Projection(field), _) =
                        &eval.p.node(instruction.source).kind
                    else {
                        return Err(invariant(
                            span,
                            "verified structural projection lost its source",
                        ));
                    };
                    let value = self.take(operand, span)?;
                    let projected = crate::hir_eval::value::projection_at(
                        field,
                        (field_slot != u8::MAX).then_some(usize::from(field_slot)),
                        value,
                        span,
                    )?;
                    self.put(dest, projected, span)?;
                    eval.record(Event::VmStructuralProjection);
                }
                Instruction::ReadRootLocal { dest, slot } => {
                    let value = eval.load_current_slot(self.active.env, usize::from(slot), span)?;
                    self.put(dest, value, span)?;
                }
                Instruction::SuspendBlock { dest, function } => {
                    let block = self
                        .image
                        .single_block(function, instruction.source, span)?;
                    let parent = eval.capture_environment(block.scope, self.active.env);
                    if parent.linked_frame() != Some(0) {
                        return Err(invariant(
                            span,
                            "verified ordinary action left its capture cohort",
                        ));
                    }
                    self.put(
                        dest,
                        V::Action(Rc::new(Action::Block {
                            expr: block.scope,
                            env: parent,
                        })),
                        span,
                    )?;
                    eval.record(Event::VmNestedActionConstructed);
                }
                Instruction::ForceBlock {
                    action, function, ..
                } => {
                    self.force_action(eval, at, action, Some(function), span)?;
                }
                Instruction::Action(op) => self.actio(eval, at, instruction.source, op, span)?,
                Instruction::ConstructHostLeaf { dest, site } => {
                    self.scopes
                        .last_mut()
                        .ok_or_else(|| invariant(span, "missing verified host construction scope"))?
                        .builtin = true;
                    let action = super::host_leaf::construct(eval, site, span)?;
                    self.put(dest, action, span)?;
                }
                Instruction::ForceHostLeaf { dest, action, site } => {
                    #[cfg(all(test, feature = "backend-audit"))]
                    if reference_bridge_test::take_at(span.start) {
                        // Intentionally attempt the actual, forbidden bridge
                        // while the normal VM audit owner is still active.
                        eval.eval(instruction.source, self.active.env)?;
                    }
                    let value = self.take(action, span)?;
                    self.scopes
                        .last_mut()
                        .ok_or_else(|| invariant(span, "missing verified host force scope"))?
                        .builtin = true;
                    let value = super::host_leaf::force(eval, site, value, span)?;
                    self.put(dest, value, span)?;
                }
                Instruction::Reference { dest, function } => {
                    let decl = self
                        .image
                        .declaration(eval.p, function)
                        .ok_or_else(|| invariant(span, "missing verified callable declaration"))?;
                    let value =
                        eval.load_at(self.active.env, instruction.source, decl.symbol, span)?;
                    self.put(dest, value, span)?;
                }
                Instruction::Resolve(id) => {
                    let Some(function) = self.image.code.sites[id.0 as usize]
                        .callee
                        .direct_function()
                    else {
                        return Err(invariant(span, "non-direct verified resolver"));
                    };
                    let decl = self
                        .image
                        .declaration(eval.p, function)
                        .ok_or_else(|| invariant(span, "missing verified callable declaration"))?;
                    let value =
                        eval.load_at(self.active.env, instruction.source, decl.symbol, span)?;
                    self.scopes
                        .last_mut()
                        .ok_or_else(|| invariant(span, "missing verified call scope"))?
                        .resolved = Some(value);
                }
                Instruction::Call { dest, .. } => {
                    let call = self
                        .image
                        .owners
                        .call(&self.image.code, self.active.function, at, instruction)
                        .ok_or_else(|| {
                            invariant(span, "missing verified program call ownership")
                        })?;
                    if matches!(call.callee, Callee::Native(native)
                        if native.operation == CoreOp::Negate
                            && native.family == KernelFamily::OrdinaryDenseUnary)
                        && self.attempt_staged_packed(eval, at, span)?
                    {
                        continue;
                    }
                    if matches!(call.callee, Callee::Native(native)
                        if native.operation == CoreOp::Range
                            && matches!(native.family, KernelFamily::StartupNumericData | KernelFamily::Leaf))
                        && self.attempt_packed_range_form(eval, at, span)?
                    {
                        continue;
                    }
                    if let Callee::Direct(function) = call.callee {
                        if !self.image.code.islands()
                            && call.operands.len() > 2
                            && self
                                .image
                                .code
                                .register_callable(self.active.function, dest)
                                .is_none()
                        {
                            let scope = self
                                .scopes
                                .last_mut()
                                .ok_or_else(|| invariant(span, "missing verified call scope"))?;
                            let mark = scope.mark;
                            let callable = scope.resolved.take().ok_or_else(|| {
                                invariant(span, "missing verified resolved callable")
                            })?;
                            let first = self.index(
                                call.operands.iter().next().expect("nonempty call window"),
                                span,
                            )?;
                            let window = self
                                .regs
                                .tracked_window_mut(first..first + call.operands.len())
                                .ok_or_else(|| {
                                    invariant(span, "invalid verified call register window")
                                })?;
                            eval.record(Event::VmDirectCall);
                            eval.record(Event::VmRegisterCall);
                            let (body, env) =
                                eval.prepare_register_call(callable, window, span, mark)?;
                            if self.image.body(body) != Some(function) {
                                return Err(invariant(
                                    span,
                                    "verified register call resolved to a different declaration",
                                ));
                            }
                            self.enter_checked_call(
                                eval,
                                function,
                                env,
                                at,
                                (mark, false, true, None),
                                span,
                            )?;
                            continue;
                        }
                    }
                    let args = CallArgs::try_from_exact(
                        call.operands.iter().map(|reg| self.take(reg, span)),
                    )?;
                    let scope = self
                        .scopes
                        .last_mut()
                        .ok_or_else(|| invariant(span, "missing verified call scope"))?;
                    let mut mark = scope.mark;
                    match call.callee {
                        Callee::Scalar(op) => {
                            scope.builtin = true;
                            let primitive;
                            let specialized;
                            let result = match &call.evidence {
                                Some(crate::core::operation::Operation::Numeric {
                                    result, ..
                                }) if matches!(result, Type::Var(_)) => {
                                    specialized = eval.type_at(result, self.active.env);
                                    if !matches!(
                                        specialized,
                                        Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R)
                                    ) {
                                        return Err(invariant(
                                            span,
                                            "verified numeric call has no scalar type evidence",
                                        ));
                                    }
                                    &specialized
                                }
                                Some(crate::core::operation::Operation::Numeric {
                                    result, ..
                                }) => result,
                                _ => {
                                    primitive = Type::Prim(
                                        self.image
                                            .code
                                            .register_primitive(self.active.function, dest),
                                    );
                                    &primitive
                                }
                            };
                            let value =
                                eval.core_inline_scalar(op, args, result, call.lift, span)?;
                            self.put(dest, value, span)?;
                        }
                        Callee::ScalarLift(site) => {
                            scope.builtin = true;
                            let callable = scope.resolved.take();
                            self.scalar_lift_operation(
                                eval,
                                (at, dest),
                                site,
                                (callable, args),
                                span,
                            )?;
                        }
                        Callee::Seeded(plan) => {
                            scope.builtin = true;
                            self.start_seeded(eval, at, plan, args, span)?;
                        }
                        Callee::StagedTuple(plan) => {
                            scope.builtin = true;
                            self.start_tuple_application(eval, at, plan, args, span)?;
                        }
                        Callee::Context(site) => {
                            scope.builtin = true;
                            self.construct_context(eval, site, args, dest, span)?;
                        }
                        Callee::Stream(site) => {
                            scope.builtin = true;
                            self.stream_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::Query(site) => {
                            scope.builtin = true;
                            self.query_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::Map(site) => {
                            self.map_operation(eval, (at, dest), site, args, mark, span)?;
                        }
                        Callee::NominalMethod(function) => {
                            let ExprKind::Call(Target::NominalContext(role, method), _) =
                                eval.p.node(instruction.source).kind
                            else {
                                return Err(invariant(
                                    span,
                                    "missing verified nominal method source",
                                ));
                            };
                            self.authored_context_call(
                                eval,
                                (instruction.source, at, dest),
                                (role, method, Some(function)),
                                args,
                                mark,
                                span,
                            )?;
                        }
                        Callee::NominalStructure(site) => {
                            self.authored_structure_call(eval, (at, dest), site, args, mark, span)?;
                        }
                        Callee::StructuralFold(site) => {
                            self.structural_fold_call(eval, (at, dest), site, args, mark, span)?;
                        }
                        Callee::OrderedTraversal(site) => {
                            self.ordered_traversal_call(
                                eval,
                                (at, dest),
                                (Callee::OrderedTraversal(site), None),
                                args,
                                mark,
                                span,
                            )?;
                        }
                        Callee::WitnessedContext(site) => {
                            self.witnessed_context_call(eval, (at, dest), site, args, mark, span)?;
                        }
                        Callee::Pairwise(site) => {
                            scope.builtin = true;
                            self.pairwise_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::CellMap(site) => {
                            scope.builtin = true;
                            self.cell_map_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::MultiInput(site) => {
                            scope.builtin = true;
                            self.multi_input_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::AxisReduction(site) => {
                            scope.builtin = true;
                            self.axis_reduction_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::DerivedContraction(site) => {
                            scope.builtin = true;
                            self.derived_contraction_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::DictionaryComprehension(site) => {
                            scope.builtin = true;
                            self.dictionary_comprehension(eval, at, site, args, dest, span)?;
                        }
                        Callee::SequenceApplicative(site) => {
                            scope.builtin = true;
                            self.sequence_applicative_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::PartialContext(site) => {
                            scope.builtin = true;
                            self.partial_context_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::WindowMap(site) => {
                            scope.builtin = true;
                            self.window_map_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::Sort(site) => {
                            scope.builtin = true;
                            self.sort_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::SeqBind(site) => {
                            scope.builtin = true;
                            self.seq_bind_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::Join(site) => {
                            scope.builtin = true;
                            self.join_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::Filter(site) => {
                            scope.builtin = true;
                            self.filter_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::DistinctBy(site) => {
                            scope.builtin = true;
                            self.distinct_by_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::GroupSummary(site) => {
                            scope.builtin = true;
                            self.group_summary_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::Group(site) => {
                            scope.builtin = true;
                            self.group_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::WindowColumn(site) => {
                            scope.builtin = true;
                            self.window_column_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::TableReshape(site) => {
                            scope.builtin = true;
                            self.table_reshape_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::TableSelect(site) => {
                            scope.builtin = true;
                            self.table_select_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::RecordUpdate(site) => {
                            scope.builtin = true;
                            self.record_update_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::SequenceReduction(site) => {
                            scope.builtin = true;
                            self.sequence_reduction_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::Iterate(site) => {
                            scope.builtin = true;
                            self.iterate_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::Numerical(site) => {
                            scope.builtin = true;
                            self.numerical_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::ContextTraversal(site) => {
                            scope.builtin = true;
                            self.context_traversal_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::Traversal(site) => {
                            scope.builtin = true;
                            self.traverse_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::Spectral(site) => {
                            scope.builtin = true;
                            self.spectral_operation(eval, at, site, args, dest, span)?;
                        }
                        Callee::Native(native) => {
                            scope.builtin = true;
                            // Both origin and register window were independently
                            // checked against this immutable HIR. Never fall
                            // back or enter a speculative planner after a claim.
                            let ir = ExecutionIr::from_prepared(eval.p);
                            let descriptor = ir.kernel_call(native.origin).ok_or_else(|| {
                                invariant(span, "invalid verified native call origin")
                            })?;
                            let checked_table_result = if matches!(
                                native.family,
                                KernelFamily::CollectionTemplate
                                    | KernelFamily::EmptyExtension
                                    | KernelFamily::EmptyTable
                                    | KernelFamily::AbsentTable
                            ) {
                                let inputs: Vec<_> = descriptor
                                    .operands()
                                    .iter()
                                    .map(|id| eval.type_at(&eval.p.node(*id).ty, self.active.env))
                                    .collect();
                                let inputs: Vec<_> = inputs.iter().collect();
                                let result = eval.type_at(descriptor.result(), self.active.env);
                                match native.family {
                                    KernelFamily::CollectionTemplate
                                        if crate::hir::NativeKernelSite::passive_collection_signature(
                                            native.operation,
                                            &inputs,
                                            &result,
                                        ) => None,
                                    KernelFamily::EmptyExtension
                                        if native.operation == CoreOp::Extend
                                            && native.origin == instruction.source
                                            && crate::hir::NativeKernelSite::passive_empty_extension(
                                                ir,
                                                native.origin,
                                                &inputs,
                                                &result,
                                            )
                                            && empty_extension::matches_operands(&inputs, &args) => Some(result),
                                    KernelFamily::EmptyTable
                                        if native.origin == instruction.source
                                            && matches!(native.operation, CoreOp::TableRows | CoreOp::TableFrom)
                                            && matches!((inputs.as_slice(), &*args), ([input], [value])
                                                if crate::hir::NativeKernelSite::passive_empty_table(
                                                    ir, native.origin, input, &result,
                                                ) && empty_extension::matches_producer(input, value))
                                        => Some(result),
                                    KernelFamily::AbsentTable
                                        if native.origin == instruction.source
                                            && matches!(native.operation, CoreOp::TableRows | CoreOp::TableFrom)
                                            && matches!((descriptor.operands(), inputs.as_slice(), &*args),
                                                ([operand], [input], [value])
                                                    if crate::hir::NativeKernelSite::passive_absent_table(
                                                        ir, native.origin, input, &result,
                                                    ) && empty_extension::matches_absent_producer(
                                                        &eval.p.node(*operand).ty,
                                                        value,
                                                    ))
                                        => Some(result),
                                    _ => {
                                        return Err(invariant(
                                            span,
                                            "invalid instantiated collection kernel",
                                        ));
                                    }
                                }
                            } else {
                                None
                            };
                            if native.operation == CoreOp::RecMerge
                                && descriptor.operands().get(1).is_some_and(|right| {
                                    matches!(&eval.p.node(*right).ty, Type::Record(row) if row.tail.is_some())
                                })
                            {
                                let [left, right] = &*args else {
                                    return Err(invariant(span, "verified merge requires two operands"));
                                };
                                let (left, right) = (crate::hir_eval::named(left, span)?, crate::hir_eval::named(right, span)?);
                                if left.iter().any(|(label, _)| right.field(label).is_some()) {
                                    return Err(invariant(span, "record merge operands overlap"));
                                }
                            }
                            eval.record(match native.family {
                                KernelFamily::Dense | KernelFamily::OrdinaryDenseUnary => {
                                    Event::NucleusArrayCall
                                }
                                KernelFamily::StartupData if eval.vm_startup_active => {
                                    match native.operation {
                                        CoreOp::ArrayForm | CoreOp::ArrayMatMul => {
                                            Event::NucleusArrayCall
                                        }
                                        CoreOp::StreamFrom | CoreOp::StreamMap => {
                                            Event::NucleusStreamCall
                                        }
                                        _ => Event::NucleusRelationalCall,
                                    }
                                }
                                KernelFamily::StartupNumericData if eval.vm_startup_active => {
                                    Event::VmStartupNumericCall
                                }
                                KernelFamily::StartupData | KernelFamily::StartupNumericData => {
                                    return Err(invariant(
                                        span,
                                        "startup kernel entered outside its schedule",
                                    ));
                                }
                                KernelFamily::Spectrum => Event::VmNativeSpectrumCall,
                                KernelFamily::Query => Event::NucleusRelationalCall,
                                KernelFamily::Stream => Event::NucleusStreamCall,
                                KernelFamily::ClosedOptional => Event::VmClosedOptional,
                                KernelFamily::Leaf
                                | KernelFamily::CollectionTemplate
                                | KernelFamily::EmptyExtension => Event::VmNativeLeafCall,
                                KernelFamily::EmptyTable
                                | KernelFamily::AbsentTable
                                | KernelFamily::ValueTransport => Event::VmNativeValueTransport,
                                KernelFamily::HostConstructor => Event::VmNativeHostConstructorCall,
                                KernelFamily::DeferredConstructor => {
                                    Event::VmDeferredPlanConstruction
                                }
                                KernelFamily::ExactRootRead => Event::VmExactRootRead,
                            });
                            eval.record(Event::DirectValueBuffer);
                            let value = eval.invoke_kernel_call(
                                native.origin,
                                &descriptor,
                                self.active.env,
                                args.into_vec(),
                            )?;
                            // Check the producer's layout while its resolved
                            // lexical witness is still available.
                            if let Some(result) = checked_table_result {
                                let (valid, reason) = match native.family {
                                    KernelFamily::EmptyTable => (
                                        empty_extension::matches_materialized(
                                            TableValueKind::Empty,
                                            &result,
                                            &value,
                                        ),
                                        "empty table lost its verified schema",
                                    ),
                                    KernelFamily::AbsentTable => (
                                        empty_extension::matches_materialized(
                                            TableValueKind::AbsentOptionals,
                                            &result,
                                            &value,
                                        ),
                                        "table with absent Optionals lost its verified schema",
                                    ),
                                    _ => (
                                        empty_extension::matches_result(&result, &value),
                                        "empty-column extension lost its verified schema",
                                    ),
                                };
                                if !valid {
                                    return Err(invariant(span, reason));
                                }
                            }
                            self.put(dest, value, span)?;
                        }
                        Callee::WithEvidence(transfer) => {
                            let callable = scope.resolved.take().ok_or_else(|| {
                                invariant(span, "missing verified constructor-bearing callable")
                            })?;
                            self.evidence_call(
                                eval,
                                at,
                                dest,
                                transfer,
                                (callable, args),
                                mark,
                                span,
                            )?;
                        }
                        Callee::Direct(function)
                        | Callee::Shaped(crate::hir::executable::ShapeSite {
                            target: function,
                            ..
                        }) => {
                            eval.record(Event::VmDirectCall);
                            if args.len() > 2 {
                                eval.record(Event::DirectValueBuffer);
                            }
                            let mut callable = scope.resolved.take().ok_or_else(|| {
                                invariant(span, "missing verified resolved callable")
                            })?;
                            let node = eval.p.node(instruction.source);
                            if self.image.code.functions[function.0 as usize]
                                .has_signature_evidence()
                            {
                                let checked = node.callee_type.as_ref().ok_or_else(|| {
                                    invariant(
                                        span,
                                        "generic direct call lacks checked specialization",
                                    )
                                })?;
                                callable = eval.specialize_fun(callable, checked, self.active.env);
                            }
                            self.preflight_inherited_callable(eval, function, &callable, span)?;
                            // As in reference application, fit residual rows from
                            // the checked operand types. The callee's signature can
                            // put the required fields in a different order.
                            let (input, output) = if matches!(&callable, V::Fun(fun)
                                if matches!(&fun.code, Function::User { descriptor, .. }
                                    if descriptor.open_rows))
                            {
                                let ExprKind::Call(Target::Symbol(_), operands) = &node.kind else {
                                    return Err(invariant(span, "open-row call lost its operands"));
                                };
                                let env = self.active.env;
                                (
                                    Some(CallArgs::from_exact(
                                        operands
                                            .iter()
                                            .map(|id| eval.type_at(&eval.p.node(*id).ty, env)),
                                    )),
                                    Some(eval.type_at(&node.ty, env)),
                                )
                            } else {
                                (None, None)
                            };
                            if args.len()
                                < usize::from(self.image.code.functions[function.0 as usize].arity)
                            {
                                let register_output = self
                                    .image
                                    .code
                                    .register_callable(self.active.function, dest)
                                    .ok_or_else(|| {
                                        invariant(span, "missing verified partial result signature")
                                    })?;
                                let callable = if let Some(sig) = &node.callee_type {
                                    eval.specialize_fun(callable, sig, self.active.env)
                                } else {
                                    callable
                                };
                                let pending = eval.prepare_apply(
                                    callable,
                                    args,
                                    input,
                                    output.or_else(|| {
                                        Some(eval.type_at(register_output, self.active.env))
                                    }),
                                    span,
                                    Some(&mut mark),
                                )?;
                                let Evaluation::Value(value @ V::Fun(_)) = pending else {
                                    return Err(invariant(
                                        span,
                                        "verified direct partial application produced no callable",
                                    ));
                                };
                                eval.record(Event::VmPartialCall);
                                self.put(dest, value, span)?;
                            } else {
                                if mark != 0 && matches!(call.callee, Callee::Direct(_)) {
                                    let arity = args.len();
                                    if let Some(target) = self
                                        .image
                                        .code
                                        .small_closed_root(eval.p, function, arity)
                                        .and_then(|body| {
                                            ClosedSmallRoot::borrow(&callable, body, arity, None)
                                        })
                                    {
                                        let env = eval
                                            .prepare_small_closed_call(target, args, mark, span)?;
                                        eval.record(Event::VmBorrowedSmallDirectCall);
                                        self.enter_checked_call(
                                            eval,
                                            function,
                                            env,
                                            at,
                                            (mark, false, true, None),
                                            span,
                                        )?;
                                        continue;
                                    }
                                }
                                let frame_free = self.call_result_frame_free(eval, dest);
                                let site = match call.callee {
                                    Callee::Shaped(site) => Some(site),
                                    _ => None,
                                };
                                #[cfg(test)]
                                if site.is_some() {
                                    mensura::input_attempt(span);
                                }
                                self.prepare_return_instance(eval, at, function, span)?;
                                let pending = eval.prepare_apply(
                                    callable,
                                    args,
                                    input,
                                    output,
                                    span,
                                    Some(&mut mark),
                                )?;
                                let returns_shape = site.is_some_and(|s| s.returns_shape);
                                let (body, env, guarded, shape) = match pending {
                                    Evaluation::Next(body, env) if !returns_shape => {
                                        (body, env, false, None)
                                    }
                                    Evaluation::Guarded(body, env)
                                        if self.image.code.islands() && !returns_shape =>
                                    {
                                        (body, env, true, None)
                                    }
                                    Evaluation::ShapeReturn(body, env, guard)
                                        if site
                                            .is_some_and(|s| s.returns_shape && s.body == body) =>
                                    {
                                        (body, env, false, Some(guard))
                                    }
                                    _ => {
                                        return Err(invariant(
                                            span,
                                            "verified direct call left its execution cohort",
                                        ))
                                    }
                                };
                                if self.image.body(body) != Some(function) {
                                    return Err(invariant(
                                        span,
                                        "verified direct call resolved to a different declaration",
                                    ));
                                }
                                self.enter_checked_call(
                                    eval,
                                    function,
                                    env,
                                    at,
                                    (mark, guarded, frame_free, shape),
                                    span,
                                )?;
                                if site.is_some() {
                                    eval.record(Event::VmShapeCall);
                                }
                            }
                        }
                        Callee::CapturedIndirect { .. } | Callee::CapturedChoice(_) => {
                            scope.builtin = true;
                            let CallArgs::Binary([callable, arg]) = args else {
                                return Err(invariant(span, "invalid captured indirect operands"));
                            };
                            let (function, bound) = match call.callee {
                                Callee::CapturedIndirect { function, bound } => (function, bound),
                                Callee::CapturedChoice(targets) => {
                                    self.captured_alternative(&callable, &targets, span)?
                                }
                                _ => unreachable!("matched captured call"),
                            };
                            self.captured_call(
                                eval,
                                at,
                                dest,
                                (function, bound),
                                (callable, arg),
                                mark,
                                span,
                            )?;
                        }
                        Callee::NativePrefix(site) => {
                            scope.builtin = true;
                            if site.origin != instruction.source {
                                return Err(invariant(
                                    span,
                                    "native prefix lost its checked source",
                                ));
                            }
                            let CallArgs::Binary([callable, argument]) = args else {
                                return Err(invariant(
                                    span,
                                    "invalid verified native prefix operands",
                                ));
                            };
                            self.native_prefix(eval, site, dest, (callable, argument), mark, span)?;
                        }
                        Callee::Indirect => {
                            scope.builtin = true;
                            let CallArgs::Binary([callable, arg]) = args else {
                                return Err(invariant(span, "invalid verified indirect operands"));
                            };
                            if self.image.code.generic_calls() {
                                self.dynamic_call(eval, at, dest, (callable, arg), mark, span)?;
                                continue;
                            }
                            eval.record(Event::VmIndirectCall);
                            let reg = call
                                .operands
                                .iter()
                                .next()
                                .expect("verified callee operand");
                            let Some(signature @ Type::Fun(input, output)) =
                                self.image.code.register_callable(self.active.function, reg)
                            else {
                                return Err(invariant(span, "missing verified indirect signature"));
                            };
                            let V::Fun(fun) = &callable else {
                                return Err(invariant(
                                    span,
                                    "verified indirect target is not callable",
                                ));
                            };
                            let Function::User {
                                descriptor,
                                env: LexicalEnv::Linked(0),
                            } = &fun.code
                            else {
                                return Err(invariant(
                                    span,
                                    "verified indirect target left its execution cohort",
                                ));
                            };
                            let function = self.image.body(descriptor.body).ok_or_else(|| {
                                invariant(span, "verified indirect target has no executable body")
                            })?;
                            if mark != 0 {
                                if let Some(target) = self
                                    .image
                                    .code
                                    .small_closed_root(eval.p, function, 1)
                                    .and_then(|body| {
                                        ClosedSmallRoot::borrow(&callable, body, 1, Some(signature))
                                    })
                                {
                                    let env = eval.prepare_small_closed_call(
                                        target,
                                        CallArgs::unary(arg),
                                        mark,
                                        span,
                                    )?;
                                    eval.record(Event::VmBorrowedSmallIndirectCall);
                                    self.enter_checked_call(
                                        eval,
                                        function,
                                        env,
                                        at,
                                        (mark, false, true, None),
                                        span,
                                    )?;
                                    continue;
                                }
                            }
                            let pending = eval.prepare_apply(
                                callable,
                                CallArgs::unary(arg),
                                Some(CallArgs::unary((**input).clone())),
                                Some((**output).clone()),
                                span,
                                Some(&mut mark),
                            )?;
                            match pending {
                                Evaluation::Value(value @ V::Fun(_))
                                    if matches!(**output, Type::Fun(..)) =>
                                {
                                    eval.record(Event::VmPartialCall);
                                    self.put(dest, value, span)?;
                                }
                                Evaluation::Next(body, env)
                                    if self.image.body(body) == Some(function) =>
                                {
                                    self.enter_checked_call(
                                        eval,
                                        function,
                                        env,
                                        at,
                                        (mark, false, true, None),
                                        span,
                                    )?;
                                }
                                _ => {
                                    return Err(invariant(
                                        span,
                                        "verified indirect call produced an unsupported transfer",
                                    ))
                                }
                            }
                        }
                    }
                }
                Instruction::Control(edge) => {
                    self.control_edge(eval, instruction.source, edge, span)?;
                }
                Instruction::WrapScalarResult { dest, payload } => {
                    let value = self.take(payload, span)?;
                    let wrapped =
                        wrap_scalar_result(eval, self.active.env, instruction.source, value, span)?;
                    self.scopes
                        .last_mut()
                        .ok_or_else(|| invariant(span, "missing scalar Result expression"))?
                        .builtin = true;
                    self.put(dest, wrapped, span)?;
                }
                Instruction::RecoverScalarResult {
                    dest,
                    result,
                    handler,
                    success,
                } => {
                    match self.take(result, span)? {
                        V::Outcome(Ok(value)) => {
                            self.put(dest, value.as_ref().clone(), span)?;
                            self.end_value(eval, dest, span)?;
                            self.active.pc = success;
                        }
                        V::Outcome(Err(_)) => {
                            // Recovery selects only a typed failure value. An
                            // operand diagnostic or cancellation never enters
                            // this branch. Preserve the authored lexical frame
                            // and inherit the tail's initial cleanup mark.
                            let env = eval.frame(
                                self.active.env,
                                eval.entry_layout(handler, span)?,
                                span,
                            )?;
                            let scope = self.exit_expression(eval, span)?;
                            self.active.env = env;
                            self.entering_mark = Some(scope.mark);
                        }
                        _ => {
                            return Err(invariant(span, "verified recovery operand is not Result"))
                        }
                    }
                }
                Instruction::BranchFalse { cond, next } => {
                    if !as_bool(&self.take(cond, span)?).map_err(|why| error(span, why))? {
                        self.active.pc = next;
                    }
                }
                Instruction::OptionalDefault { stored, dest, join } => {
                    match self.take(stored, span)? {
                        V::Optional(Some(payload)) => {
                            self.put(dest, payload.as_ref().clone(), span)?;
                            self.end_value(eval, dest, span)?;
                            self.active.pc = join;
                        }
                        V::Optional(None) => {}
                        _ => {
                            return Err(invariant(span, "verified default operand is not Optional"))
                        }
                    }
                }
                Instruction::TailArm => {
                    self.entering_mark = Some(self.exit_expression(eval, span)?.mark);
                }
                Instruction::Move { dest, source } => {
                    let value = self.take(source, span)?;
                    if matches!(
                        eval.p.node(instruction.source).kind,
                        ExprKind::Call(Target::Builtin(CoreOp::TableFrom), _)
                    ) {
                        // The verified row round trip skips both table kernels,
                        // but its outer builtin still checks the returned table.
                        if !matches!(value, V::Table(_)) {
                            return Err(invariant(span, "checked row round trip needs a table"));
                        }
                        self.scopes
                            .last_mut()
                            .ok_or_else(|| invariant(span, "missing VM expression scope"))?
                            .builtin = true;
                    }
                    self.put(dest, value, span)?;
                }
                Instruction::Jump(pc) => self.active.pc = pc,
                Instruction::Finish(reg) => self.end_value(eval, reg, span)?,
                Instruction::Return(reg) => {
                    let value = self.take(reg, span)?;
                    if self.scopes.len() != self.active.scopes_base
                        || !self.construction_is_settled()
                    {
                        return Err(invariant(
                            span,
                            "verified return has live expression scopes",
                        ));
                    }
                    let value = if let Some(source) = self.active.embedded_guard {
                        let span = self.image.code.span(ExprId((source.get() - 1) as usize));
                        wide::guard_embedded(value).map_err(|why| error(span, why))?
                    } else {
                        value
                    };
                    // A terminal transfer reuses its owner's logical depth.
                    // A nested ordinary, seeded or action owner keeps the
                    // caller's shape checks below its own return depth.
                    let depth = self.returns.depth();
                    while self.shapes.last().is_some_and(|shape| shape.depth == depth) {
                        let mut pending = self.shapes.pop().expect("live shape continuation");
                        #[cfg(test)]
                        mensura::return_attempt(pending.guard.span);
                        eval.check_shape_return(&mut pending.guard, &value)?;
                        eval.record(Event::VmShapeReturn);
                    }
                    let value = match self.image.return_producers.get(&self.active.function) {
                        Some(&ReturnProducer::NativePrefix(template)) => {
                            let signature = self
                                .image
                                .code
                                .result_type(self.active.function)
                                .ok_or_else(|| {
                                    invariant(span, "native prefix return lost its checked type")
                                })?;
                            captura::checked_native_prefix_result(
                                eval.p,
                                value,
                                template,
                                eval.type_at(&signature, self.active.env),
                                span,
                            )?
                        }
                        Some(&ReturnProducer::TableOperand(proof)) => {
                            // Finish may already have retired this frame. The
                            // absent payload is independent of its element type.
                            let ty = &eval.p.node(proof.origin).ty;
                            if instruction.source != proof.origin
                                || !empty_extension::matches_operand_return(proof.kind, ty, &value)
                            {
                                return Err(invariant(
                                    span,
                                    "table operand producer changed its checked payload",
                                ));
                            }
                            value
                        }
                        Some(&ReturnProducer::ExtensionClosure(body)) => {
                            self.check_extension_closure_return(eval, body, &value, span)?;
                            value
                        }
                        Some(&ReturnProducer::SymbolicQuery(proof)) => {
                            if instruction.source != proof.body() {
                                return Err(invariant(
                                    span,
                                    "symbolic query returned from a foreign body",
                                ));
                            }
                            query_demand::check_symbolic_query_return(
                                eval.p,
                                &self.image.code,
                                &value,
                                proof,
                                span,
                            )?;
                            value
                        }
                        None => value,
                    };
                    match self.returns.pop() {
                        Return::Ordinary(resume) => {
                            if self.active_is_action() {
                                return Err(invariant(span, "action attempted an ordinary return"));
                            }
                            self.regs.truncate(self.active.base);
                            self.active = resume.caller;
                            // The callee's checked result was already specialized
                            // in its live environment. The resumed block suffix
                            // may not dereference the caller's retired lexical
                            // frame while publishing the exact same typed value.
                            eval.finish_frame_scope(resume.mark, &value, |_| resume.frame_free);
                            self.put(resume.dest, value, span)?;
                        }
                        Return::Seeded(resume) => self.return_seeded(eval, resume, value, span)?,
                        Return::StagedTuple(resume) => {
                            self.return_tuple_application(eval, resume, value)?
                        }

                        Return::Context(resume) => {
                            self.return_context(eval, *resume, value, span)?
                        }
                        Return::Demand(resume) => self.return_demand(eval, resume, value, span)?,
                        Return::Force(resume) => {
                            if self.active.function != resume.target.function {
                                return Err(invariant(
                                    span,
                                    "forced return has a foreign action owner",
                                ));
                            }
                            let value = finish_block(eval, resume.lease, Ok(value))?;
                            eval.record(Event::VmNestedActionReturned);
                            self.regs.truncate(self.active.base);
                            self.active = resume.caller;
                            self.put(resume.dest, value, span)?;
                            if eval.backend == ExecutionBackend::Vm
                                && eval.execution_metrics.is_some()
                                && crate::hir::executable::finalization_body(
                                    eval.p,
                                    resume.target.scope,
                                )
                            {
                                eval.record(Event::VmFinalizationReturned);
                            }
                        }
                        Return::Root => {
                            if let Some(handler) = &mut on_root_return {
                                if let Some(result) = handler(self, eval, value)? {
                                    return Ok(result);
                                }
                            } else {
                                return Ok(value);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nucleus_native_dot_can_run_inside_a_continuatio_fold_callback() {
        let source = r#"
<< arr
weights := form [1n] [2z]
reduce(acc:z, x:z):z := + acc (* x (arr.dot weights weights))
! =>
    ? =>
        = (/: reduce 0z [1z 2z 3z]) 24z : 0n
        _ : 1n
"#;
        let program = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&program, crate::semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |enabled| {
                with_registrum(enabled, || {
                    let options = crate::RuntimeOptions {
                        optimize,
                        ..crate::RuntimeOptions::default()
                    };
                    let mut output = Vec::new();
                    let (exit, metrics, numerical) = prepared
                        .run_with_host_execution_metrics(
                            &mut crate::FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                            true,
                        )
                        .unwrap();
                    assert_eq!(exit.status, 0);
                    assert!(output.is_empty());
                    (metrics, numerical.unwrap().work_units)
                })
            };
            let (reference, work) = run(false);
            let (vm, vm_work) = run(true);
            assert_eq!(vm_work, work);
            assert_eq!(reference.nucleus_array_calls, 0);
            assert_eq!(reference.vm_fold_callback_vm_returns, 0);
            assert_eq!(vm.vm_startup_initializer_publications, 1);
            assert_eq!(vm.nucleus_array_calls, 4); // one dense constructor and three dots
            assert_eq!(vm.vm_fold_callback_vm_returns, 3);
            assert_eq!(vm.vm_fold_callback_resumes, 6);
        }
    }

    #[test]
    fn verified_closed_optional_calls_share_value_work_and_fatal_behavior() {
        const SOURCE: &str = r#"
inject(x:z):?z := @1 x
made(x:z):b := ?+ (?1 x)
item(x:?z):z := ?! x
!^ =>
    ! print (made 7z, item (inject 8z))
"#;
        for fail in [false, true] {
            let source = if fail {
                format!("{SOURCE}    ! print (item (?0))\n")
            } else {
                SOURCE.to_owned()
            };
            let syntax = crate::parser::parse(&source).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            for optimize in [false, true] {
                let run = |enabled| {
                    let mut output = Vec::new();
                    let result = with_registrum(enabled, || {
                        prepared.run_with_host_execution_metrics(
                            &mut crate::FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            crate::RuntimeOptions {
                                optimize,
                                ..crate::RuntimeOptions::default()
                            },
                            true,
                        )
                    });
                    (result, output)
                };
                let (reference, expected_output) = run(false);
                let (vm, actual_output) = run(true);
                assert_eq!(actual_output, expected_output);
                assert_eq!(actual_output, b"(1b, 8)\n");
                if fail {
                    let expected = reference.unwrap_err();
                    assert!(
                        expected.message.contains("cannot unwrap ?0"),
                        "{expected:?}"
                    );
                    assert_eq!(expected.start, source.find("?! x").unwrap());
                    assert_eq!(vm.unwrap_err(), expected);
                } else {
                    let (expected, ref_metrics, ref_numerical) = reference.unwrap();
                    let (actual, vm_metrics, vm_numerical) = vm.unwrap();
                    assert_eq!(actual.status, expected.status);
                    assert_eq!(ref_metrics.vm_closed_optional_calls, 0);
                    assert_eq!(vm_metrics.vm_closed_optional_calls, 4);
                    assert_eq!(
                        vm_numerical.unwrap().work_units,
                        ref_numerical.unwrap().work_units,
                    );
                }
            }
        }
    }

    #[test]
    fn verified_return_handoffs_preserve_authored_budget_and_partial_application() {
        let source = r#"
quad(a:n,b:n,c:n,d:n):n := + a (+ b (+ c d))
partial := @ &quad 8n
answer := + (quad 1n 2n 3n 4n) (@ (@ (@ partial 20n) 300n) 4000n)
!^ =>
    ! print answer
"#;
        let program = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&program, crate::semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |enabled, max_work| {
                let mut output = Vec::new();
                let result = with_registrum(enabled, || {
                    let options = crate::RuntimeOptions {
                        optimize,
                        resources: crate::ResourcePolicy {
                            max_work,
                            ..crate::ResourcePolicy::default()
                        },
                    };
                    prepared.run_with_host_execution_metrics(
                        &mut crate::FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        options,
                        true,
                    )
                });
                (result, output)
            };
            let (reference, ref_out) = run(false, crate::ResourcePolicy::default().max_work);
            let (ref_exit, ref_metrics, ref_numerical) = reference.unwrap();
            let (vm, vm_out) = run(true, crate::ResourcePolicy::default().max_work);
            let (vm_exit, vm_metrics, vm_numerical) = vm.unwrap();
            assert_eq!(ref_exit.status, 0);
            assert_eq!(vm_exit.status, ref_exit.status);
            assert_eq!(vm_out, b"4338\n");
            assert_eq!(vm_out, ref_out);
            assert_eq!(ref_metrics.vm_direct_calls, 0);
            // Eager calls now use the ordinary verified startup island;
            // the former scalar register-call specialization is optional.
            assert_eq!(vm_metrics.vm_register_calls, 0);
            assert_eq!(vm_metrics.vm_direct_calls, 1);
            assert_eq!(vm_metrics.vm_indirect_calls, 4);
            assert_eq!(vm_metrics.vm_partial_calls, 3);
            assert_eq!(vm_metrics.vm_tail_transfers, 0);
            let work = ref_numerical.unwrap().work_units;
            assert_eq!(vm_numerical.unwrap().work_units, work);
            // Charge conservation includes the exact authored location of
            // every exhausted budget, not just the final successful total.
            for limit in 1..work {
                let (reference, ref_out) = run(false, limit);
                let (vm, vm_out) = run(true, limit);
                assert_eq!(vm_out, ref_out, "budget {limit}");
                assert_eq!(vm.unwrap_err(), reference.unwrap_err(), "budget {limit}");
            }
        }
    }

    #[test]
    fn registrum_runs_deep_non_tail_mutual_and_tail_calls_on_a_small_native_stack() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let source = r#"
count(a:n):n := ? =>
    = a 0n : 0n
    _ : + 1n (peer (- a 1n))
peer(a:n):n := ? =>
    = a 0n : 0n
    _ : + 1n (count (- a 1n))
call(x:n):n := ? =>
    = x 0n : 0n
    _ : + 1n (@ &call (- x 1n))
loop(a:n, b:n):n := ? =>
    = a 0n : b
    _ : loop (- a 1n) (+ b 1n)
!^ =>
    ! print count 103n
    ! print loop 12000n 0n
    ! print call 103n
"#;
                let program = crate::parser::parse(source).unwrap();
                let prepared =
                    crate::semantic::prepare(&program, crate::semantic::Mode::Script).unwrap();
                with_registrum(true, || {
                    let mut output = Vec::new();
                    let (_, metrics, _) = prepared
                        .run_with_host_execution_metrics(
                            &mut crate::FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            crate::RuntimeOptions::default(),
                            false,
                        )
                        .unwrap();
                    assert_eq!(output, b"103\n12000\n103\n");
                    assert_eq!(metrics.vm_indirect_calls, 103);
                    assert!(metrics.scalar_vm_instructions > 100_000);
                });
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

#[cfg(test)]
mod closed_data_control_tests;
#[cfg(test)]
mod constructor_tests;
#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod consummatio_map_tests;
#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod contextual_map_tests;
#[cfg(test)]
mod inherited_tests;
#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod native_callable_tests;
#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod native_host_tests;
#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod table_transport_tests;
