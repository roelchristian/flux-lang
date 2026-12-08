//! Root binding schedule, independently checked against admitted lexical slots.
//! Describing or claiming a schedule does not reserve runtime slots, call a
//! function, evaluate a global, force the entry action or grant host authority.
use super::{
    diagnose, generic_value_template, map_site, scalar, signature_variables,
    structural_value_type_in, vm_whole_type, Error, ExecutableModule, ExecutionIr, ExprId,
    FunctionId, Origin, Span, Ty, MAX_NODES,
};
use crate::{
    hir::{
        CoreOp, Definition, ExprKind, HirProgram, KernelFamily, LayoutId, LexicalSlots,
        NativeKernelSite, Target,
    },
    types::Type,
};
use std::{borrow::Cow, fmt::Write, rc::Rc};

mod data;
#[cfg(test)]
mod deferred_tests;
#[cfg(test)]
mod legacy_demand_tests;
mod matmul;
mod range_form;
mod ready_comparison;
mod stream;
mod table_rows;
pub(super) use data::DataStartup;
pub(super) use matmul::MatmulStartup;
pub(super) use stream::StreamStartup;
pub(super) use table_rows::LiteralRowsStartup;

/// A startup island may carry at most one narrow source certificate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum StartupClaim {
    Ordinary,
    Stream(StreamStartup),
    Matmul(MatmulStartup),
    ClosedData(DataStartup),
    LiteralRows(LiteralRowsStartup),
}

impl StartupClaim {
    fn checked(&self, ir: ExecutionIr<'_>) -> bool {
        match self {
            Self::Ordinary => true,
            Self::Stream(proof) => StreamStartup::derive(ir) == Some(*proof),
            Self::Matmul(proof) => MatmulStartup::derive(ir) == Some(*proof),
            Self::ClosedData(proof) => DataStartup::derive(ir).as_ref() == Some(proof),
            Self::LiteralRows(proof) => LiteralRowsStartup::derive(ir).as_ref() == Some(proof),
        }
    }

    pub(super) fn stream(&self) -> Option<StreamStartup> {
        match self {
            Self::Stream(proof) => Some(*proof),
            _ => None,
        }
    }

    pub(super) fn join_key_reference(&self, owner: Origin, id: ExprId) -> bool {
        matches!(self, Self::LiteralRows(proof) if proof.key_reference(owner, id))
    }

    fn join_result(&self, owner: Origin, id: ExprId) -> bool {
        matches!(self, Self::LiteralRows(proof) if proof.join_result(owner, id))
    }

    pub(super) fn register_type(&self, ty: &Type) -> bool {
        value_type(ty)
            || generic_value_template(ty)
            || matches!(self, Self::LiteralRows(proof) if proof.contains_result(ty))
    }

    fn kernel(&self, ir: ExecutionIr<'_>, owner: Origin, id: ExprId) -> Option<NativeKernelSite> {
        match self {
            Self::Ordinary => None,
            Self::Stream(proof) => proof.kernel(ir, owner, id),
            Self::Matmul(proof) => proof.kernel(ir, owner, id),
            Self::ClosedData(proof) => proof.kernel(owner, id),
            Self::LiteralRows(proof) => proof.kernel(ir, owner, id),
        }
    }
}

/// Closed, bounded register types for startup. Transporting an inert plan does
/// not authorize demand: every consuming operation retains its own proof.
pub(super) fn value_type(ty: &Type) -> bool {
    vm_whole_type(ty, true) && ty.find_map(Type::variable_id).is_none()
}

pub(super) fn initializer_signature(
    source: &HirProgram,
    def: &Definition,
    complete_callables: bool,
    retained_query_bundle: impl FnOnce() -> bool,
) -> bool {
    def.formals.is_empty()
        && def.scheme.ty == source.node(def.body).ty
        && (def.scheme.vars.is_empty()
            && def.scheme.constraints.is_empty()
            && def.scheme.row_lacks.is_empty()
            || complete_callables
                && (initializer_template(source, def)
                    || def.scheme.constraints.is_empty()
                        && def.scheme.row_lacks.is_empty()
                        && matches!(def.scheme.ty, Type::Tuple(_))
                        && retained_query_bundle()))
}

/// Startup may publish a generalized syntactic value. Ordinary expression
/// verification still checks each eager child and each latent callable owner.
pub(super) fn initializer_template(source: &HirProgram, def: &Definition) -> bool {
    !def.scheme.vars.is_empty()
        && (def.scheme.constraints.is_empty()
            || super::scalar_evidence::value_definition(source, def))
        && (def.scheme.row_lacks.is_empty()
            || super::scalar_evidence::open_row_value(source, def)
            || super::NativeCallableContract::stored_open_reference(source, def))
        && def.formals.is_empty()
        && def.scheme.ty == source.node(def.body).ty
        && initializer_template_expression(source, def, def.body)
}

fn initializer_template_expression(source: &HirProgram, def: &Definition, id: ExprId) -> bool {
    let node = source.node(id);
    (value_type(&node.ty) || initializer_template_type(def, &node.ty))
        && match node.kind {
            ExprKind::Literal(_)
            | ExprKind::Load(_)
            | ExprKind::Tuple(_)
            | ExprKind::Sequence(_)
            | ExprKind::Record(_)
            | ExprKind::Dictionary(_)
            | ExprKind::Closure { .. }
            | ExprKind::Reference(Target::Symbol(_)) => true,
            ExprKind::Reference(Target::Builtin(operation)) => {
                node.lift_mode.is_none()
                    && node.callee_type.is_none()
                    && (super::NativeCallableContract::admit_reference(
                        Some(source),
                        operation,
                        &node.ty,
                        node.table_schema.as_deref(),
                        true,
                    )
                    .is_some_and(|contract| {
                        node.table_schema.is_none() || contract.admits_template_layout()
                    }) || id == def.body
                        && (super::scalar_evidence::numeric_reference_definition(def, node)
                            || super::NativeCallableContract::stored_open_reference(source, def))
                        || super::CollectionReference::admit(
                            source,
                            operation,
                            &node.ty,
                            node.table_schema.as_deref(),
                            None,
                        )
                        .is_some())
            }
            ExprKind::Reference(Target::Projection(_) | Target::Constructor(_)) => {
                map_site::leaf_reference(source, id, !def.scheme.row_lacks.is_empty(), None, None)
            }
            ExprKind::Reference(Target::OrderedContext(..)) => {
                map_site::leaf_reference(source, id, true, None, None)
            }
            ExprKind::Call(Target::Builtin(CoreOp::Apply | CoreOp::ApplyTuple), _)
                if id == def.body =>
            {
                super::scalar_evidence::closure_factory(source, def).is_some()
            }
            ExprKind::Block { .. } if id == def.body => {
                super::scalar_evidence::closure_block(source, def).is_some()
            }
            _ => false,
        }
}

fn initializer_template_type(def: &Definition, ty: &Type) -> bool {
    !matches!(ty, Type::Var(_))
        && (generic_value_template(ty)
            || !def.scheme.row_lacks.is_empty() && structural_value_type_in(ty, true, true))
        && signature_variables(ty)
            .iter()
            .all(|id| def.scheme.vars.contains(id))
}

pub(super) fn initializer_template_register(source: &HirProgram, owner: Origin, ty: &Type) -> bool {
    matches!(owner, Origin::Initializer { .. })
        && owner.definition(source).is_some_and(|def| {
            initializer_template(source, def) && initializer_template_type(def, ty)
        })
}

/// Classify only the current expression. The iterative executable verifier
/// separately proves exact child order, checked operand types and return.
pub(super) fn may_evaluate(
    ir: ExecutionIr<'_>,
    owner: Origin,
    id: ExprId,
    claim: &StartupClaim,
) -> bool {
    let source = ir.program();
    let Some(def) = owner.definition(source) else {
        return false;
    };
    if claim
        .stream()
        .and_then(|proof| proof.kernel(ir, owner, id))
        .is_some()
    {
        return true;
    }
    if claim.join_result(owner, id) || claim.join_key_reference(owner, id) {
        return true;
    }
    // The ordinary verifier checks the expression before startup publication.
    // Generalized values also require evidence from their declaring scheme.
    let ty = &source.node(id).ty;
    value_type(ty)
        || *ty == Type::Never
        || initializer_template(source, def) && initializer_template_expression(source, def, id)
}

pub(super) fn initializer_kernel(
    ir: ExecutionIr<'_>,
    owner: Origin,
    id: ExprId,
    claim: &StartupClaim,
    complete_callables: bool,
) -> Option<NativeKernelSite> {
    claim
        .kernel(ir, owner, id)
        .or_else(|| {
            NativeKernelSite::admit_initializer(ir, id).filter(|site| {
                complete_callables
                    || !matches!(site.operation, CoreOp::ArrowFold | CoreOp::ArrowFoldUntil)
            })
        })
        .or_else(|| {
            complete_callables
                .then(|| {
                    NativeKernelSite::admit_dense_negate(ir, id)
                        .or_else(|| NativeKernelSite::admit_dense_binary(ir, id))
                        .or_else(|| NativeKernelSite::admit_lifted_primitive(ir, id))
                        .or_else(|| {
                            NativeKernelSite::admit(ir, id)
                                .filter(|site| site.family == KernelFamily::Dense)
                        })
                        .or_else(|| NativeKernelSite::admit_dense_read(ir, id, true))
                        .or_else(|| NativeKernelSite::admit_dense_form(ir, id, true))
                        .or_else(|| NativeKernelSite::admit_nominal_set(ir, id))
                        .or_else(|| NativeKernelSite::admit_dictionary_equality(ir, id))
                        .or_else(|| NativeKernelSite::admit_generic_value_transport(ir, id))
                        .or_else(|| NativeKernelSite::admit_carrier_count(ir, id))
                        .or_else(|| {
                            NativeKernelSite::admit_typed_deferred(ir, id, Default::default())
                        })
                })
                .flatten()
        })
}

pub(super) fn initializer_value(
    ir: ExecutionIr<'_>,
    owner: Origin,
    def: &Definition,
    claim: &StartupClaim,
    lexical_value: impl FnOnce() -> bool,
) -> bool {
    value_type(&def.scheme.ty)
        || initializer_template(ir.program(), def)
        || claim.join_result(owner, def.body)
        || claim
            .stream()
            .and_then(|proof| proof.kernel(ir, owner, def.body))
            .is_some()
        || lexical_value()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Install {
    /// These shells alone require the host's explicit pre-install cancellation poll.
    EarlyCallable,
    GroupCallable,
    Initializer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    group: u32,
    position: u32,
    install: Install,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Startup {
    /// The instruction's position is its admitted lexical root slot. The
    /// source definition retains the symbol, span, body and runtime policy.
    bindings: Vec<Binding>,
    /// None means finish with unit. Otherwise evaluate, then execute according
    /// to the checked entry contract (never force anything while planning).
    entry: Option<ExprId>,
}

impl Startup {
    fn lower(ir: ExecutionIr<'_>) -> Option<Self> {
        let p = ir.program();
        if p.groups.len() > MAX_NODES || p.arena.len() > MAX_NODES {
            return None;
        }
        // Admitted roots are uniquely owned nodes; this bounds both passes
        // and the size of the private instruction array, independent of calls.
        let total: usize = p.groups.iter().map(Vec::len).sum();
        let mut bindings = Vec::with_capacity(total);
        let early = p.early_callables();
        let mut push = |group: usize, position: usize, install| {
            bindings.push(Binding {
                group: group as u32,
                position: position as u32,
                install,
            });
        };
        if let Some(early) = &early {
            for &(group, position) in &early.positions {
                push(group, position, Install::EarlyCallable);
            }
        }
        for (group, definitions) in p.groups.iter().enumerate() {
            for (position, def) in definitions.iter().enumerate() {
                if !def.formals.is_empty()
                    && !early
                        .as_ref()
                        .is_some_and(|e| e.symbols.contains(&def.symbol))
                {
                    push(group, position, Install::GroupCallable);
                }
            }
            for (position, def) in definitions.iter().enumerate() {
                if def.formals.is_empty() {
                    push(group, position, Install::Initializer);
                }
            }
        }
        Some(Self {
            bindings,
            entry: p.entry,
        })
    }

    /// Consume the already independently admitted lexical addresses, rather
    /// than deriving the order again using the lowering traversal. Complete
    /// coverage plus unique slot ownership excludes both holes and duplicates.
    fn verify(&self, ir: ExecutionIr<'_>) -> Result<(), Error> {
        let p = ir.program();
        let slots = p
            .lexical_slots()
            .ok_or_else(|| diagnose(Span::default(), "missing root layout"))?;
        if self.bindings.len() != slots.width(LayoutId::ROOT) || self.entry != p.entry {
            return Err(diagnose(
                Span::default(),
                "incorrect startup extent or entry",
            ));
        }
        let early = p.early_callables();
        for (index, instruction) in self.bindings.iter().enumerate() {
            let def = p
                .groups
                .get(instruction.group as usize)
                .and_then(|group| group.get(instruction.position as usize))
                .ok_or_else(|| diagnose(Span::default(), "unowned startup binding"))?;
            let expected = if def.formals.is_empty() {
                Install::Initializer
            } else if early
                .as_ref()
                .is_some_and(|e| e.symbols.contains(&def.symbol))
            {
                Install::EarlyCallable
            } else {
                Install::GroupCallable
            };
            if !slots
                .binding(def.symbol)
                .is_some_and(|slot| slot.layout == LayoutId::ROOT && slot.index == index)
                || expected != instruction.install
            {
                return Err(diagnose(def.span, "startup binding order or role mismatch"));
            }
        }
        Ok(())
    }
}

/// A schedule paired with an independently verified image which owns every
/// eager initializer. Only this type issues steps to the startup driver.
pub(crate) struct ExecutableStartup<'hir, 'plan> {
    schedule: Cow<'plan, VerifiedStartup>,
    program: &'hir HirProgram,
}

#[derive(Clone)]
pub(crate) struct VerifiedStartup {
    schedule: Startup,
    slots: Rc<LexicalSlots>,
    initializers: Box<[FunctionId]>,
    claim: StartupClaim,
}

/// A value crosses from an initializer image only through this lexical
/// address. An action image may not import an initializer's function/PC.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct StartupImport {
    pub(super) slot: usize,
    pub(super) symbol: crate::resolve::SymbolId,
    pub(super) body: ExprId,
}

impl StartupImport {
    fn from_step(step: StartupStep<'_>) -> Option<Self> {
        match step {
            StartupStep::Initializer { slot, def, .. } => Some(Self {
                slot,
                symbol: def.symbol,
                body: def.body,
            }),
            StartupStep::Callable { .. } => None,
        }
    }
}

/// Evidence that this exact action image shares one callback-free table
/// publication. It does not identify a stream or authorize legacy demand.
#[derive(Clone, Copy)]
pub(super) struct ComposedLocalReturned<'a> {
    import: StartupImport,
    slots: &'a Rc<LexicalSlots>,
}

impl ComposedLocalReturned<'_> {
    pub(super) fn matches(self, source: &HirProgram, imports: &[StartupImport]) -> bool {
        imports == [self.import]
            && source
                .lexical_slots()
                .is_some_and(|slots| Rc::ptr_eq(&slots, self.slots))
    }
}

pub(crate) enum StartupStep<'hir> {
    Callable {
        slot: usize,
        def: &'hir Definition,
        early: bool,
    },
    Initializer {
        slot: usize,
        def: &'hir Definition,
        function: FunctionId,
    },
}

impl VerifiedStartup {
    pub(super) fn claim(
        ir: ExecutionIr<'_>,
        image: &ExecutableModule,
    ) -> Result<Option<Self>, Error> {
        let initializers = Self::image_initializers(image);
        let early_shells = image.general_actions()
            && ir
                .program()
                .early_callables()
                .is_some_and(|plan| !plan.positions.is_empty());
        if initializers.is_empty() && !early_shells {
            return Ok(None);
        }
        let Some(schedule) = Startup::lower(ir) else {
            return Ok(None);
        };
        schedule.verify(ir)?;
        if !Self::check_functions(ir, image, &schedule, &initializers)? {
            return Ok(None);
        }
        let slots = ir.program().lexical_slots().ok_or_else(|| {
            diagnose(Span::default(), "missing admitted startup lexical identity")
        })?;
        Ok(Some(Self {
            schedule,
            slots,
            initializers,
            claim: image.startup_claim.clone(),
        }))
    }

    fn image_initializers(image: &ExecutableModule) -> Box<[FunctionId]> {
        if image.islands {
            image
                .functions
                .iter()
                .enumerate()
                .filter_map(|(index, function)| {
                    matches!(function.origin, Origin::Initializer { .. })
                        .then_some(FunctionId(index as u32))
                })
                .collect()
        } else {
            image.globals.clone().into_boxed_slice()
        }
    }

    fn check_functions(
        ir: ExecutionIr<'_>,
        image: &ExecutableModule,
        schedule: &Startup,
        ids: &[FunctionId],
    ) -> Result<bool, Error> {
        if !image.startup_claim.checked(ir) {
            return Err(diagnose(
                Span::default(),
                match &image.startup_claim {
                    StartupClaim::Stream(_) => "incorrect inert startup stream certificate",
                    StartupClaim::ClosedData(_) => "incorrect numeric data startup certificate",
                    StartupClaim::LiteralRows(_) => "incorrect literal rows startup certificate",
                    _ => "incorrect eager matrix product certificate",
                },
            ));
        }
        // Publication coordinates alone do not establish execution ownership.
        // Ordinary partial islands may retain the synchronous deferred-demand
        // bridge for mixed Preview execution, but initium must never enter it,
        // directly or through a callable reached by an initializer.
        let graph = super::seeded_graph::SeededGraph::from_image(image)
            .ok_or_else(|| diagnose(Span::default(), "invalid startup execution call graph"))?;
        let mut initializer = vec![false; image.functions.len()];
        for id in ids {
            let owner = initializer
                .get_mut(id.0 as usize)
                .ok_or_else(|| diagnose(Span::default(), "invalid startup initializer function"))?;
            *owner = true;
        }
        if graph
            .owners_reaching_legacy_demand()
            .zip(initializer)
            .any(|(legacy, initializer)| legacy && initializer)
        {
            return Ok(false);
        }
        let program = ir.program();
        if image.general_actions() {
            let callables: std::collections::HashSet<_> = image
                .functions
                .iter()
                .filter_map(|function| match function.origin {
                    Origin::Named { group, slot } => Some((group, slot)),
                    _ => None,
                })
                .collect();
            if schedule.bindings.len() != callables.len()
                || schedule.bindings.iter().any(|binding| {
                    binding.install == Install::Initializer
                        || !callables.contains(&(binding.group, binding.position))
                })
            {
                return Ok(false);
            }
        }
        let mut initializers = ids.iter();
        let evidence = std::cell::OnceCell::new();
        let mut supported = true;
        for binding in &schedule.bindings {
            if binding.install != Install::Initializer {
                continue;
            }
            let def = &program.groups[binding.group as usize][binding.position as usize];
            let Some(function) = initializers
                .next()
                .and_then(|id| image.functions.get(id.0 as usize))
            else {
                // A partial island cannot claim or execute any of startup.
                return if image.islands {
                    Ok(false)
                } else {
                    Err(diagnose(def.span, "missing startup initializer function"))
                };
            };
            let expected = if image.islands {
                Origin::Initializer {
                    group: binding.group,
                    slot: binding.position,
                }
            } else {
                Origin::Named {
                    group: binding.group,
                    slot: binding.position,
                }
            };
            if function.origin != expected {
                // An absent earlier eager owner is a clean decline; image
                // verification already checks all present qualified origins.
                if image.islands {
                    return Ok(false);
                }
                return Err(diagnose(
                    def.span,
                    "incorrect startup initializer ownership",
                ));
            }
            if function.arity != 0
                || !function.variables.is_empty()
                || !image
                    .code
                    .get(function.start.0 as usize)
                    .is_some_and(|first| first.source == def.body)
            {
                return Err(diagnose(
                    def.span,
                    "incorrect startup initializer ownership",
                ));
            }
            supported &= if image.islands {
                let lexical_value = || {
                    image.complete_callables
                        && evidence
                            .get_or_init(|| {
                                super::evidence_scope::EvidenceScopes::derive(
                                    program,
                                    &super::captura::CapturaBindings::new(program, true),
                                )
                            })
                            .as_ref()
                            .is_some_and(|scopes| scopes.register_template(program, def.body))
                };
                scalar(&def.scheme.ty) == Some(function.result)
                    || matches!(function.result, Ty::Whole(index)
                        if image.whole_types.get(index as usize) == Some(&def.scheme.ty)
                            && initializer_value(ir, function.origin, def, &image.startup_claim, lexical_value))
            } else {
                matches!(function.result, Ty::Scalar(_))
            };
        }
        if initializers.next().is_some() {
            return Err(diagnose(
                Span::default(),
                "unclaimed startup initializer function",
            ));
        }
        Ok(supported)
    }

    pub(crate) fn view<'hir>(
        &self,
        ir: ExecutionIr<'hir>,
    ) -> Result<ExecutableStartup<'hir, '_>, Error> {
        self.verify_source(ir)?;
        Ok(ExecutableStartup {
            schedule: Cow::Borrowed(self),
            program: ir.program(),
        })
    }

    fn verify_source(&self, ir: ExecutionIr<'_>) -> Result<(), Error> {
        if ir
            .program()
            .lexical_slots()
            .is_some_and(|slots| Rc::ptr_eq(&slots, &self.slots))
        {
            Ok(())
        } else {
            Err(diagnose(
                Span::default(),
                "startup belongs to another HIR admission",
            ))
        }
    }

    pub(super) fn action_imports(&self, ir: ExecutionIr<'_>) -> Result<Vec<StartupImport>, Error> {
        Ok(self
            .view(ir)?
            .steps()
            .filter_map(StartupImport::from_step)
            .collect())
    }

    /// Only the exact single startup publication may supply the stream
    /// formal. Recheck same-HIR identity and import coordinates before
    /// exposing even its source callback body to the action verifier.
    pub(super) fn stream_import(
        &self,
        ir: ExecutionIr<'_>,
        imports: &[StartupImport],
    ) -> Result<Option<StreamStartup>, Error> {
        let Some(proof) = self.claim.stream() else {
            return Ok(None);
        };
        self.verify_imports(ir, imports)?;
        if imports != [proof.import] || StreamStartup::derive(ir) != Some(proof) {
            return Err(diagnose(
                Span::default(),
                "incorrect verified stream publication",
            ));
        }
        Ok(Some(proof))
    }

    pub(super) fn composed_local_return(
        &self,
        ir: ExecutionIr<'_>,
        imports: &[StartupImport],
    ) -> Result<Option<ComposedLocalReturned<'_>>, Error> {
        self.verify_imports(ir, imports)?;
        let &[import] = imports else {
            return Ok(None);
        };
        let ty = &ir.program().node(import.body).ty;
        Ok((self.claim.stream().is_none()
            && matches!(ty, Type::Table(row) if crate::hir::kernel_call::native_closed_record_row(row)))
        .then_some(ComposedLocalReturned {
            import,
            slots: &self.slots,
        }))
    }

    pub(super) fn verify_imports(
        &self,
        ir: ExecutionIr<'_>,
        imports: &[StartupImport],
    ) -> Result<(), Error> {
        let view = self.view(ir)?;
        if !view
            .steps()
            .filter_map(StartupImport::from_step)
            .eq(imports.iter().copied())
        {
            return Err(diagnose(
                Span::default(),
                "incorrect action startup import identity or order",
            ));
        }
        Ok(())
    }

    /// Compare against the plan rederived by ingress for the selected region.
    /// The fresh claim already checked the source schedule and runtime graph.
    pub(super) fn verify_selected_plan(&self, expected: &Self) -> Result<(), Error> {
        if !Rc::ptr_eq(&self.slots, &expected.slots)
            || self.schedule != expected.schedule
            || self.initializers != expected.initializers
            || self.claim != expected.claim
        {
            return Err(diagnose(
                Span::default(),
                "startup belongs to another executable image",
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn verify_attachment(
        &self,
        ir: ExecutionIr<'_>,
        image: &ExecutableModule,
    ) -> Result<(), Error> {
        let expected = Self::claim(ir, image)?.ok_or_else(|| {
            diagnose(
                Span::default(),
                "startup belongs to another executable image",
            )
        })?;
        self.verify_selected_plan(&expected)
    }
}

impl<'hir> ExecutableStartup<'hir, '_> {
    #[cfg(test)]
    pub(super) fn claim(
        ir: ExecutionIr<'hir>,
        image: &ExecutableModule,
    ) -> Result<Option<Self>, Error> {
        Ok(VerifiedStartup::claim(ir, image)?.map(|plan| Self {
            schedule: Cow::Owned(plan),
            program: ir.program(),
        }))
    }

    pub(crate) fn steps(&self) -> impl Iterator<Item = StartupStep<'hir>> + '_ {
        let mut initializers = self.schedule.initializers.iter().copied();
        self.schedule
            .schedule
            .bindings
            .iter()
            .enumerate()
            .map(move |(slot, binding)| {
                let def = &self.program.groups[binding.group as usize][binding.position as usize];
                match binding.install {
                    Install::Initializer => StartupStep::Initializer {
                        slot,
                        def,
                        function: initializers
                            .next()
                            .expect("independently checked initializer schedule"),
                    },
                    Install::EarlyCallable | Install::GroupCallable => StartupStep::Callable {
                        slot,
                        def,
                        early: binding.install == Install::EarlyCallable,
                    },
                }
            })
    }
}

pub(super) fn describe(ir: ExecutionIr<'_>, report: &mut String) -> Result<(), Error> {
    let Some(plan) = Startup::lower(ir) else {
        report.push_str("startup_schedule\tdeclined\n");
        return Ok(());
    };
    plan.verify(ir)?;
    let (mut early, mut grouped, mut values) = (0, 0, 0);
    for binding in &plan.bindings {
        match binding.install {
            Install::EarlyCallable => early += 1,
            Install::GroupCallable => grouped += 1,
            Install::Initializer => values += 1,
        }
    }
    let entry = if plan.entry.is_some() {
        "evaluate_then_execute"
    } else {
        "unit"
    };
    write!(report, "startup_schedule\tvalidated\nstartup_early_callables\t{}\nstartup_group_callables\t{}\nstartup_initializers\t{}\nstartup_entry\t{entry}\n", early, grouped, values).expect("writing to String");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::{prepare, Mode};

    #[test]
    fn claimed_startup_rejects_mismatched_or_missing_image_initializers() {
        let source = crate::parser::parse("first := 3z\nsecond := + first 4z\n").unwrap();
        let prepared = prepare(&source, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit(ir).unwrap().unwrap();
        assert!(image.claim_startup(ir).unwrap().is_some());

        let original = image.globals.clone();
        image.globals.swap(0, 1);
        assert!(image.claim_startup(ir).is_err());
        image.globals = original.clone();
        image.globals.pop();
        assert!(image.claim_startup(ir).is_err());
        image.globals = original.clone();
        image.globals.push(original[0]);
        assert!(image.claim_startup(ir).is_err());
        image.globals = original;
        let first = image.globals[0].0 as usize;
        let second = image.globals[1].0 as usize;
        image.functions[first].start = image.functions[second].start;
        assert!(image.claim_startup(ir).is_err());
    }

    #[test]
    fn initium_ii_initializer_origin_and_inert_suspension_cannot_be_forged() {
        let source = crate::parser::parse("a := [1z]\nb := [2z]\nsaved := ! =>\n    0n\n").unwrap();
        let ready = prepare(&source, Mode::Script).unwrap();
        let ir = ready.execution_ir();
        let mut image = ExecutableModule::admit_islands(ir).unwrap().unwrap();
        let plan = VerifiedStartup::claim(ir, &image).unwrap().unwrap();
        let ids = plan.initializers.clone();
        assert_eq!(ids.len(), 3);
        let first = ids[0].0 as usize;
        let second = ids[1].0 as usize;
        let original = image.functions[first].origin;
        image.functions[first].origin = image.functions[second].origin;
        assert!(super::super::verify::module(ir, &image).is_err());
        assert!(plan.verify_attachment(ir, &image).is_err());
        image.functions[first].origin = original;

        let last = ids[2].0 as usize;
        let at = image.functions[last].start.0 as usize + 1;
        let super::super::Instruction::Construct(super::super::Construct::SuspendInert(dest)) =
            image.code[at].op
        else {
            panic!("inert suspension not lowered");
        };
        image.code[at].op =
            super::super::Instruction::Action(super::super::ActionInstruction::Force {
                dest,
                action: dest,
            });
        assert!(super::super::verify::module(ir, &image).is_err());
    }

    #[test]
    fn schedule_is_checked_against_imported_slots_and_reference_outcome() {
        let loaded = crate::modules::load(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/modules/geometry/demo.flx"
        ))
        .unwrap();
        let prepared = loaded.prepare(Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut plan = Startup::lower(ir).unwrap();
        plan.verify(ir).unwrap();
        assert_eq!(Startup::lower(ir).unwrap(), plan);
        assert!(plan
            .bindings
            .iter()
            .any(|b| b.install == Install::Initializer));
        assert!(plan
            .bindings
            .iter()
            .any(|b| b.install == Install::GroupCallable));
        let output = prepared.run().unwrap();
        assert_eq!(output.status, 0);
        assert_eq!(output.stdout, "(12, 14, 60)\n");
        plan.bindings.swap(0, 1);
        assert!(plan.verify(ir).is_err());
        plan.bindings.swap(0, 1);
        let original = plan.bindings[0];
        plan.bindings[0].position = u32::MAX;
        assert!(plan.verify(ir).is_err());
        plan.bindings[0] = original;
        plan.bindings[1] = plan.bindings[0];
        assert!(plan.verify(ir).is_err());
    }

    #[test]
    fn inspection_does_not_run_failing_initializers_or_entry() {
        let src = "first := / 1q 0q\nsecond := / 2q 0q\n!^ =>\n    ! print 5z\n";
        let syntax = crate::parser::parse(src).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut plan = Startup::lower(ir).unwrap();
        plan.verify(ir).unwrap();
        assert_eq!(plan.bindings.len(), 2);
        let fail = prepared.run().unwrap_err();
        assert!(fail.message.contains("zero"), "{fail:?}");
        assert_eq!(fail.start, src.find('/').unwrap());
        plan.entry = Some(ir.program().groups[0][0].body);
        assert!(plan.verify(ir).is_err());
        plan.entry = None;
        assert!(plan.verify(ir).is_err());
        plan.entry = ir.program().entry;
        plan.bindings[0].install = Install::GroupCallable;
        assert!(plan.verify(ir).is_err());
        plan.bindings[0].install = Install::Initializer;
        plan.bindings.pop();
        assert!(plan.verify(ir).is_err());
    }

    #[test]
    fn forward_scc_is_installed_before_dependent_value_even_without_an_entry() {
        let src = "result := even base\nbase := 4n\neven(x:n):b := ? (= x 0) 1b (odd (- x 1))\nodd(x:n):b := ? (= x 0) 0b (even (- x 1))\n";
        let syntax = crate::parser::parse(src).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut plan = Startup::lower(ir).unwrap();
        plan.verify(ir).unwrap();
        assert_eq!(plan.entry, None);
        let peers: Vec<_> = plan
            .bindings
            .iter()
            .filter(|b| b.install == Install::GroupCallable)
            .collect();
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].group, peers[1].group);
        assert_eq!(plan.bindings.last().unwrap().install, Install::Initializer);
        assert_eq!(prepared.run().unwrap().status, 0);
        plan.entry = Some(ExprId(0));
        assert!(plan.verify(ir).is_err());
    }

    #[test]
    fn installed_early_shell_is_distinct_from_group_binding() {
        let src = r#"box[~a] ::
    | boxed ~a
inc(x:z):z := + x 1z
sample : box[z] := @: &inc (boxed 6z)
functor box ::
    map := &mapper
mapper(f: ~a -> ~b, item: box[~a]): box[~b] := ?= item =>
    boxed x : boxed (@ f x)
!^ =>
    ! print sample
"#;
        let syntax = crate::parser::parse(src).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut plan = Startup::lower(ir).unwrap();
        plan.verify(ir).unwrap();
        assert_eq!(plan.bindings[0].install, Install::EarlyCallable);
        assert!(prepared.run().unwrap().stdout.contains('7'));
        plan.bindings[0].install = Install::GroupCallable;
        assert!(plan.verify(ir).is_err());
    }
}
