use super::*;
use crate::{
    hir::{ExprKind, HirProgram, Target},
    resolve::SymbolId,
    types::Type,
};
use std::collections::HashMap;

mod actio;
mod complete;
mod constructio;
pub(super) use complete::complete_startup;
mod exceptio;
#[cfg(test)]
mod scalar_preflight_tests;
pub(super) use actio::{
    actions, actions_with_composed_local_return, actions_with_formals,
    actions_with_imported_formals, actions_with_imports, actions_with_seeded_choices,
    actions_with_stream_import,
};

struct Decl {
    origin: Origin,
    body: ExprId,
    formals: Vec<SymbolId>,
    inputs: Vec<Ty>,
    result: Ty,
    variables: Vec<u32>,
}

struct Lower<'a> {
    source: &'a HirProgram,
    image: ExecutableModule,
    symbols: HashMap<SymbolId, FunctionId>,
    globals: HashMap<SymbolId, GlobalSlot>,
    root_locals: HashMap<SymbolId, u16>,
    root_locals_frame: bool,
    root_tail: Option<ExprId>,
    recovery_handler: Option<ExprId>,
    boundaries: Vec<ExprId>,
    decls: Vec<Decl>,
    literal_bytes: usize,
    callable_types: HashMap<&'a Type, Ty>,
    whole_types: HashMap<&'a Type, Ty>,
    active_owner: Option<(Origin, ExprId, Vec<u32>)>,
    active_inherited: Vec<TypeEvidenceCapture>,
    captura: captura::CapturaBindings,
    local_stream_aliases: bool,
    stream_formals: stream_site::formals::FormalSuppliers,
    captured_streams: stream_site::captures::ScopedPlans,
    formal_bindings: captura::FormalBindings,
    admit_seeded_choices: bool,
    strict_action_claims: bool,
    call_evidence: call_evidence::CallEvidence,
    bodies: HashMap<ExprId, FunctionId>,
    actions: HashMap<ExprId, FunctionId>,
    evidence_scopes: Option<evidence_scope::EvidenceScopes>,
    constructor_scopes: Option<constructor_evidence::ConstructorScopes>,
    active_constructors: Vec<ConstructorEvidence>,
}

pub(super) fn module(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    module_with_preflight::<true>(ir)
}

fn module_with_preflight<const PREFLIGHT: bool>(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    let source = ir.program();
    if source.arena.len() > MAX_NODES
        || source.groups.len() > MAX_NODES
        || source
            .early_callables()
            .is_some_and(|early| !early.positions.is_empty())
    {
        return None;
    }
    // The full scalar image must declare every global before emitting any
    // body. At that point its register domain is exactly scalar or closed
    // callable; an unsupported global therefore makes every root mode fail.
    // Avoid allocating the source/provenance image for that inevitable miss.
    // Ordinary generic/island admission remains independently available.
    if PREFLIGHT
        && source.groups.iter().flatten().any(|def| {
            def.formals.is_empty()
                && scalar(&def.scheme.ty).is_none()
                && !callable_type(&def.scheme.ty)
        })
    {
        return None;
    }
    // A new root claim is all-or-nothing at lowering. Decline it before
    // work and keep the exact earlier partial-image selection if its
    // startup, tail or callable dependencies cannot all lower.
    if source.entry.is_some_and(|id| {
        let node = source.node(id);
        matches!((&node.ty, &node.kind), (Type::Action(result),
            ExprKind::Block { suspended: true, steps, tail: Some(_) })
            if scalar_value_root(steps, result))
    }) {
        if let Some(image) = module_image(source, RootMode::ScalarValue) {
            return Some(image);
        }
    }
    let mixed = !source.groups.is_empty()
        && source
            .groups
            .iter()
            .flatten()
            .all(|def| !def.formals.is_empty())
        && source
            .entry
            .is_some_and(|id| reference_entry(source.node(id)));
    (mixed
        .then(|| module_image(source, RootMode::CallableShells))
        .flatten())
    .or_else(|| module_image(source, RootMode::RootOnly))
}

#[derive(Clone, Copy)]
enum RootMode {
    RootOnly,
    CallableShells,
    ScalarValue,
}

fn module_image(source: &HirProgram, mode: RootMode) -> Option<ExecutableModule> {
    let mut lower = Lower::new(source, false);
    lower.declare_all(mode)?;
    for i in 0..lower.decls.len() {
        let function = lower.emit_body(i)?;
        lower.image.functions.push(function);
    }
    if lower.declares_nested_action()
        && !matches!(mode, RootMode::CallableShells)
        && lower
            .image
            .functions
            .iter()
            .map(Function::register_count)
            .sum::<usize>()
            > MAX_ROOT_LOCAL_REGISTERS
    {
        return None;
    }
    Some(lower.finish())
}

impl<'a> Lower<'a> {
    fn new(source: &'a HirProgram, islands: bool) -> Self {
        Self {
            source,
            image: ExecutableModule {
                complete_callables: false,
                code: Vec::new(),
                functions: Vec::new(),
                groups: Vec::new(),
                islands,
                startup_claim: startup::StartupClaim::Ordinary,
                action_imports: Vec::new(),
                factory_forces: Vec::new(),
                dynamic_forces: false,
                globals: Vec::new(),
                entry: None,
                constants: Vec::new(),
                sites: Vec::new(),
                types: SCALARS,
                callable_types: Vec::new(),
                whole_types: Vec::new(),
                sources: Vec::new(),
                empty_query_callbacks: Vec::new(),
                empty_query_joins: Vec::new(),
                ordinary_query_links: Vec::new(),
            },
            symbols: HashMap::new(),
            globals: HashMap::new(),
            root_locals: HashMap::new(),
            root_locals_frame: false,
            root_tail: None,
            recovery_handler: None,
            boundaries: Vec::new(),
            decls: Vec::new(),
            literal_bytes: 0,
            callable_types: HashMap::new(),
            whole_types: HashMap::new(),
            active_owner: None,
            active_inherited: Vec::new(),
            captura: captura::CapturaBindings::new(source, islands),
            local_stream_aliases: false,
            stream_formals: Default::default(),
            captured_streams: Default::default(),
            formal_bindings: captura::FormalBindings::default(),
            admit_seeded_choices: false,
            strict_action_claims: false,
            call_evidence: Default::default(),
            bodies: HashMap::new(),
            actions: HashMap::new(),
            evidence_scopes: None,
            constructor_scopes: None,
            active_constructors: Vec::new(),
        }
    }

    fn finish(mut self) -> ExecutableModule {
        // Only a completed image needs its own source table.
        self.image.sources = self
            .source
            .arena
            .iter()
            .map(|node| Source {
                syntax: node.source_id,
                span: node.span,
            })
            .collect();
        if let (true, Some(scopes)) = (self.image.generic_calls(), &self.evidence_scopes) {
            self.image.empty_query_callbacks = scopes.empty_query_callbacks().to_vec();
            self.image.empty_query_joins = scopes.empty_query_joins().to_vec();
            self.image.ordinary_query_links = scopes.ordinary_query_links().to_vec();
        }
        self.image
    }

    fn declares_nested_action(&self) -> bool {
        self.nested_action_id().is_some()
    }

    fn nested_action_id(&self) -> Option<FunctionId> {
        let (_, tail) = self.image.closed_root_action()?;
        let id = FunctionId(tail.0.checked_add(1)?);
        matches!(
            self.decls.get(id.0 as usize)?.origin,
            Origin::NestedActionBody { .. }
        )
        .then_some(id)
    }

    fn ensure_evidence_scopes(&mut self) -> Option<()> {
        if self.evidence_scopes.is_none() {
            self.evidence_scopes = Some(evidence_scope::EvidenceScopes::derive(
                self.source,
                &self.captura,
            )?);
        }
        Some(())
    }

    fn constructor_authority(
        &mut self,
        origin: Origin,
        body: ExprId,
    ) -> Option<(Vec<ConstructorEvidence>, Vec<ConstructorEvidence>)> {
        self.ensure_evidence_scopes()?;
        if self.constructor_scopes.is_none() {
            self.constructor_scopes = Some(constructor_evidence::ConstructorScopes::derive(
                self.source,
                &self.evidence_scopes.as_ref()?.parents,
                self.strict_action_claims || self.image.complete_callables,
            )?);
        }
        self.constructor_scopes.as_ref()?.authority(
            body,
            matches!(
                origin,
                Origin::Named { .. } | Origin::Scoped { .. } | Origin::Anonymous(_)
            ),
        )
    }

    fn emit_body(&mut self, index: usize) -> Option<Function> {
        let decl = &self.decls[index];
        let locals: HashMap<_, _> = decl
            .formals
            .iter()
            .enumerate()
            .map(|(i, symbol)| Some((*symbol, Reg(u16::try_from(i).ok()?))))
            .collect::<Option<_>>()?;
        let mut registers = decl.inputs.clone();
        let (origin, body, result, arity) = (
            decl.origin,
            decl.body,
            decl.result,
            u16::try_from(registers.len()).ok()?,
        );
        let variables = decl.variables.clone();
        let constructor_variables = if self.image.generic_calls()
            && matches!(
                origin,
                Origin::Named { .. } | Origin::Scoped { .. } | Origin::Anonymous(_)
            ) {
            constructor_evidence::heads(&self.source.callable_descriptor(body)?.declared)
        } else {
            Vec::new()
        };
        let (constructors, inherited_constructors) = if self.image.generic_calls() {
            self.constructor_authority(origin, body)?
        } else {
            (Vec::new(), Vec::new())
        };
        self.active_constructors = constructors
            .iter()
            .chain(&inherited_constructors)
            .copied()
            .collect();
        self.active_inherited = if self.image.generic_calls() {
            self.evidence_scopes.as_ref()?.inherited(
                body,
                matches!(
                    origin,
                    Origin::Named { .. } | Origin::Scoped { .. } | Origin::Anonymous(_)
                ),
                self.strict_action_claims || self.image.complete_callables,
            )?
        } else {
            Vec::new()
        };
        self.active_owner = self
            .image
            .islands
            .then_some((origin, body, variables.clone()));
        let start = self.pc();
        self.root_locals.clear();
        self.root_locals_frame = false;
        self.root_tail = None;
        self.recovery_handler = None;
        if let Origin::RootActionTail { scope } = origin {
            let ExprKind::Block { steps, .. } = &self.source.node(scope).kind else {
                return None;
            };
            self.root_locals_frame = !steps.is_empty();
            for step in steps {
                let (definition, slot) = root_local_definition(self.source, scope, step)?;
                let span = definition.span;
                self.emit(
                    definition.body,
                    Instruction::PrepareRootLocal { slot, span },
                )?;
                let value = self.expr(definition.body, &locals, &mut registers, 0, None)?;
                self.emit(
                    definition.body,
                    Instruction::StoreRootLocal {
                        slot,
                        source: value,
                        span,
                    },
                )?;
                if self.root_locals.insert(definition.symbol, slot).is_some() {
                    return None;
                }
            }
            self.root_tail = Some(body);
        }
        let last = if let Origin::ActionBody { scope } = origin {
            self.emit_action_body(scope, result, &mut registers)?
        } else {
            self.expr(body, &locals, &mut registers, 0, None)?
        };
        let returned = registers[usize::from(last.0)];
        let equivalent_return = self.image.generic_calls()
            && self
                .image
                .checked_type(returned)
                .zip(self.image.checked_type(result))
                .is_some_and(|(returned, declared)| equivalent_type(&returned, &declared));
        if returned != result && !equivalent_return
            || self.root_locals_frame && registers.len() > MAX_ROOT_LOCAL_REGISTERS
        {
            return None;
        }
        self.emit(body, Instruction::Return(last))?;
        let end = self.pc();
        Some(Function {
            origin,
            start,
            end,
            arity,
            result,
            registers: registers.into_boxed_slice(),
            variables: variables.into_boxed_slice(),
            constructor_variables: constructor_variables.into_boxed_slice(),
            inherited: std::mem::take(&mut self.active_inherited).into_boxed_slice(),
            constructors: constructors.into_boxed_slice(),
            inherited_constructors: inherited_constructors.into_boxed_slice(),
        })
    }
    fn ty(&mut self, ty: &'a Type, local_template: bool) -> Option<Ty> {
        if self.image.generic_calls()
            && constructor_evidence::heads(ty).iter().any(|head| {
                !self
                    .active_constructors
                    .iter()
                    .any(|entry| entry.head == *head)
            })
        {
            return None;
        }
        if self.image.islands && matches!(ty, Type::Never) {
            return Some(Ty::Never);
        }
        if let Some(ty) = scalar(ty) {
            return Some(ty);
        }
        if self.root_locals_frame {
            if let Some(ty) = scalar_result(ty) {
                return Some(ty);
            }
        }
        if self.root_locals_frame && self.declares_nested_action() {
            if let Some(ty) = suspension_type(ty) {
                return Some(ty);
            }
        }
        if let Some((owner, _, variables)) = &self.active_owner {
            if self.image.generic_calls()
                && !available_signature_evidence(ty, variables, &self.active_inherited)
                && !local_template
                && !startup::initializer_template_register(self.source, *owner, ty)
            {
                return None;
            }
            if let Type::Var(id) = ty {
                if available_signature_evidence(ty, variables, &self.active_inherited) {
                    return Some(Ty::Variable(*id));
                }
                // An unwitnessed value can still occupy a whole register.
                // A variable register would require lexical type evidence.
            }
            let initializer = matches!(self.active_owner, Some((Origin::Initializer { .. }, _, _)));
            return self.intern_whole(ty, initializer);
        }
        if !callable_type(ty) {
            return None;
        }
        if let Some(id) = self.callable_types.get(ty) {
            return Some(*id);
        }
        if self.image.callable_types.len() == MAX_CALLABLE_TYPES {
            return None;
        }
        let id = Ty::Callable(u16::try_from(self.image.callable_types.len()).ok()?);
        self.image.callable_types.push(ty.clone());
        self.callable_types.insert(ty, id);
        Some(id)
    }

    fn whole_type(&mut self, ty: &'a Type) -> Option<Ty> {
        self.intern_whole(ty, false)
    }

    fn intern_whole(&mut self, ty: &'a Type, initializer: bool) -> Option<Ty> {
        if !(self.image.admits_whole_type(ty, self.strict_action_claims)
            || initializer && self.image.startup_claim.register_type(ty))
        {
            return None;
        }
        if let Some(id) = self.whole_types.get(ty) {
            return Some(*id);
        }
        let id = Ty::Whole(u16::try_from(self.image.whole_types.len()).ok()?);
        self.image.whole_types.push(ty.clone());
        self.whole_types.insert(ty, id);
        Some(id)
    }

    fn declare_all(&mut self, mode: RootMode) -> Option<()> {
        for (group, defs) in self.source.groups.iter().enumerate() {
            let start = self.decls.len();
            for (slot, def) in defs.iter().enumerate() {
                if self.decls.len() >= MAX_NODES
                    || !def.scheme.vars.is_empty()
                    || !def.scheme.constraints.is_empty()
                    || !def.scheme.row_lacks.is_empty()
                    || self.source.shape_contracts(def.symbol).is_some()
                    || self
                        .source
                        .action_effect_contracts()
                        .contains_key(&def.symbol)
                {
                    return None;
                }
                let formals = if def.formals.is_empty() {
                    Vec::new()
                } else {
                    self.source.callable_descriptor(def.body)?.formals.to_vec()
                };
                let mut result = &def.scheme.ty;
                let mut inputs = Vec::with_capacity(formals.len());
                for _ in &formals {
                    let Type::Fun(input, remainder) = result else {
                        return None;
                    };
                    inputs.push(scalar(input)?);
                    result = remainder;
                }
                let id = FunctionId(self.decls.len() as u32);
                if formals.is_empty() {
                    let global = GlobalSlot(self.image.globals.len() as u32);
                    self.globals.insert(def.symbol, global);
                    self.image.globals.push(id);
                } else {
                    self.symbols.insert(def.symbol, id);
                }
                let result = if formals.is_empty() {
                    self.ty(result, false)?
                } else {
                    scalar(result)?
                };
                self.decls.push(Decl {
                    origin: Origin::Named {
                        group: group as u32,
                        slot: slot as u32,
                    },
                    body: def.body,
                    formals,
                    inputs,
                    result,
                    variables: Vec::new(),
                });
            }
            self.image.groups.push(Group {
                first: FunctionId(start as u32),
                end: FunctionId(self.decls.len() as u32),
            });
        }
        if let Some(body) = self.source.entry {
            let node = self.source.node(body);
            if let Some(result) = scalar(&node.ty) {
                self.image.entry = Some(Entry::Scalar(FunctionId(self.decls.len() as u32)));
                self.decls.push(Decl {
                    origin: Origin::Entry,
                    body,
                    formals: Vec::new(),
                    inputs: Vec::new(),
                    result,
                    variables: Vec::new(),
                });
            } else if let (
                Type::Action(result),
                ExprKind::Block {
                    suspended: true,
                    steps,
                    tail: Some(tail),
                },
            ) = (&node.ty, &node.kind)
            {
                // The older cohort owns no eager global initializers. The
                // value root may also claim one complete scalar startup;
                // callable/aggregate initializers never enter the new lane.
                let claim = match mode {
                    RootMode::ScalarValue => {
                        scalar_value_root(steps, result)
                            && self
                                .image
                                .globals
                                .iter()
                                .all(|id| matches!(self.decls[id.0 as usize].result, Ty::Scalar(_)))
                    }
                    RootMode::RootOnly | RootMode::CallableShells => {
                        (self.source.groups.is_empty() || matches!(mode, RootMode::CallableShells))
                            && matches!(result.as_ref(), Type::Prim(Prim::N | Prim::Unit))
                    }
                };
                if !claim {
                    if matches!(mode, RootMode::ScalarValue) {
                        return None;
                    }

                    if reference_entry(node) && !self.decls.is_empty() {
                        self.image.entry = Some(Entry::Reference(body));
                        return Some(());
                    }
                    return None;
                }
                if steps.len() > MAX_ROOT_LOCALS || self.source.node(*tail).ty != **result {
                    return None;
                }
                let root = self.decls.len();
                self.image.entry = Some(Entry::ClosedAction {
                    scope: body,
                    tail: FunctionId(root as u32),
                });
                self.decls.push(Decl {
                    origin: Origin::RootActionTail { scope: body },
                    body: *tail,
                    formals: Vec::new(),
                    inputs: Vec::new(),
                    result: scalar(result)?,
                    variables: Vec::new(),
                });
                // Assign the held block body once, independent of the
                // number of times the stored action is explicitly forced.
                for step in steps {
                    let (def, _) = root_local_definition(self.source, body, step)?;
                    if let Some((tail, result)) = nested_action_body(self.source, def.body) {
                        if self.decls.len() != root + 1 {
                            return None;
                        }
                        self.decls.push(Decl {
                            origin: Origin::NestedActionBody { scope: def.body },
                            body: tail,
                            formals: Vec::new(),
                            inputs: Vec::new(),
                            result,
                            variables: Vec::new(),
                        });
                    }
                }
            } else if reference_entry(node) && !self.decls.is_empty() {
                self.image.entry = Some(Entry::Reference(body));
            } else {
                return None;
            }
        }
        Some(())
    }

    fn signature(&self, id: FunctionId) -> Option<&'a Type> {
        Some(
            &self
                .decls
                .get(id.0 as usize)?
                .origin
                .definition(self.source)?
                .scheme
                .ty,
        )
    }

    fn pc(&self) -> Pc {
        Pc(self.image.code.len() as u32)
    }

    fn emit(&mut self, source: ExprId, op: Instruction) -> Option<Pc> {
        if self.image.code.len() >= MAX_CODE {
            return None;
        }
        let at = self.pc();
        self.image.code.push(Located { source, op });
        Some(at)
    }

    fn local_template(&self, id: ExprId) -> bool {
        (self.strict_action_claims || self.image.complete_callables)
            && self
                .evidence_scopes
                .as_ref()
                .is_some_and(|scopes| scopes.register_template(self.source, id))
    }

    fn expr(
        &mut self,
        id: ExprId,
        locals: &HashMap<SymbolId, Reg>,
        registers: &mut Vec<Ty>,
        depth: usize,
        assigned: Option<Reg>,
    ) -> Option<Reg> {
        let nested_action = self.declares_nested_action();
        if depth >= MAX_DEPTH
            || self.image.general_actions() && depth >= MAX_ACTION_IMAGE_DEPTH
            || self.root_locals_frame && depth >= MAX_ROOT_LOCAL_DEPTH
            || nested_action && depth >= MAX_SUSPENDED_BODY_DEPTH
        {
            return None;
        }
        let node = self.source.node(id);
        if (self.strict_action_claims || self.image.complete_callables)
            && self
                .evidence_scopes
                .as_ref()
                .is_some_and(|scopes| scopes.requires_table_layout_proof(self.source, id))
        {
            return None;
        }
        let initializer = self.active_owner.as_ref().and_then(|(owner, _, _)| {
            matches!(owner, Origin::Initializer { .. }).then_some(*owner)
        });
        let local_template = self.local_template(id);
        if !local_template
            && initializer.is_some_and(|owner| {
                !startup::may_evaluate(
                    ExecutionIr::from_prepared(self.source),
                    owner,
                    id,
                    &self.image.startup_claim,
                )
            })
        {
            return None;
        }
        let ty = self.ty(&node.ty, local_template)?;
        let abrupt_aggregate = ty == Ty::Never
            && (self.strict_action_claims || self.image.complete_callables)
            && matches!(
                node.kind,
                ExprKind::Record(_) | ExprKind::Sequence(_) | ExprKind::Dictionary(_)
            );
        if ty == Ty::Never
            && !abrupt_aggregate
            && !matches!(node.kind, ExprKind::Raise { .. } | ExprKind::Pipeline(_))
            && !((self.strict_action_claims || self.image.complete_callables)
                && self.boundaries.last().is_some_and(|&owner| {
                    table_operand::raises_to_fallible_boundary(self.source, id, owner)
                }))
        {
            return None;
        }
        let dest = if let Some(reg) = assigned {
            if registers.get(usize::from(reg.0)) != Some(&ty) {
                return None;
            }
            reg
        } else {
            let reg = Reg(u16::try_from(registers.len()).ok()?);
            registers.push(ty);
            reg
        };
        let entry = if self.recovery_handler == Some(id) {
            Instruction::EnterRecoveryArm
        } else {
            Instruction::Enter
        };
        self.emit(id, entry)?;
        let roundtrip = (self.strict_action_claims || self.image.complete_callables)
            && node.table_schema.is_none()
            && matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::TableFrom), _)
            );
        let table = roundtrip
            .then(|| {
                super::super::kernel_call::tabular_transport::table_roundtrip_source(
                    ExecutionIr::from_prepared(self.source),
                    id,
                )
            })
            .flatten();
        match &node.kind {
            ExprKind::Literal(Literal::String(text)) if self.image.islands => {
                if node.ty != Type::Prim(Prim::S) {
                    return None;
                }
                self.literal_bytes += text.len();
                if self.literal_bytes > MAX_LITERAL_BYTES {
                    return None;
                }
                self.emit(id, Instruction::Construct(Construct::Text(dest)))?;
            }
            ExprKind::Literal(literal) => {
                // Keep the exact admitted token. Runtime policy still decides
                // whether and when numeric admission succeeds.
                self.literal_bytes += literal_bytes(ty, literal)?;
                if self.literal_bytes > MAX_LITERAL_BYTES {
                    return None;
                }
                let value = ConstId(self.image.constants.len() as u32);
                self.image.constants.push(Constant {
                    ty,
                    literal: literal.clone(),
                });
                self.emit(id, Instruction::Constant { dest, value })?;
            }
            ExprKind::Load(symbol) if self.root_locals_frame => {
                let slot = *self.root_locals.get(symbol)?;
                if !root_local_read(self.source, id, slot) {
                    return None;
                }
                self.emit(id, Instruction::ReadRootLocal { dest, slot })?;
            }
            ExprKind::Load(symbol) => {
                let binding = if let Some(reg) = locals.get(symbol) {
                    Binding::Formal(*reg)
                } else if let Some((origin, body, _)) = &self.active_owner {
                    lexical_binding(self.source, *origin, *body, *symbol)
                } else {
                    Binding::Global(*self.globals.get(symbol)?)
                };
                self.emit(id, Instruction::Read { dest, binding })?;
            }
            ExprKind::Closure { body, .. } if self.image.islands => {
                self.source.callable_descriptor(*body)?;
                self.emit(
                    id,
                    Instruction::Capture(Capture::Make { dest, body: *body }),
                )?;
            }
            ExprKind::Reference(Target::Projection(_))
                if initializer.is_some_and(|owner| {
                    self.image.startup_claim.join_key_reference(owner, id)
                }) =>
            {
                self.emit(id, Instruction::Capture(Capture::JoinKey { dest }))?;
            }
            ExprKind::Reference(Target::Builtin(_))
                if (self.strict_action_claims || self.image.complete_callables)
                    && self.evidence_scopes.as_ref().is_some_and(|scopes| {
                        scopes.empty_table_observer_reference(id)
                            || scopes.empty_table_materializer_reference(id)
                            || scopes.empty_query_reference(id)
                    }) =>
            {
                self.emit(id, Instruction::Capture(Capture::Native { dest }))?;
            }
            ExprKind::Reference(Target::Builtin(_))
                if (self.strict_action_claims || self.image.complete_callables)
                    && self
                        .evidence_scopes
                        .as_ref()
                        .is_some_and(|scopes| scopes.native_template(id)) =>
            {
                self.emit(id, Instruction::Capture(Capture::NativeTemplate { dest }))?;
            }
            ExprKind::Reference(Target::Contextual(_, head))
                if (self.strict_action_claims || self.image.complete_callables)
                    && map_site::lexical_method_reference(node, *head).is_some_and(
                        |evidence| {
                            evidence.supplied_by(|head, required| {
                                self.active_constructors
                                    .iter()
                                    .any(|entry| entry.head == head && entry.entails(required))
                            })
                        },
                    ) =>
            {
                self.emit(
                    id,
                    Instruction::Capture(Capture::WitnessedMethod { dest, head: *head }),
                )?;
            }
            ExprKind::Reference(Target::Builtin(operation))
                if (self.strict_action_claims
                    || self.image.complete_callables && node.table_schema.is_none())
                    && node.lift_mode.is_none()
                    && node.callee_type.is_none()
                    && (eager_map_reference(*operation, &node.ty)
                        || *operation == CoreOp::ActionMap && action_map_reference(&node.ty)) =>
            {
                self.emit(id, Instruction::Capture(Capture::Native { dest }))?;
            }
            ExprKind::Reference(Target::OrderedContext(..))
                if self.image.generic_calls()
                    && (self.strict_action_claims || self.image.complete_callables)
                    && OrderedTraversalSite::reference_head(self.source, node).is_some_and(
                        |head| {
                            self.active_constructors.iter().any(|entry| {
                                entry.head == head
                                    && entry.entails(crate::types::Class::Traversable)
                            })
                        },
                    ) =>
            {
                self.emit(id, Instruction::Capture(Capture::Native { dest }))?;
            }
            ExprKind::Reference(
                Target::Builtin(_)
                | Target::OrderedContext(..)
                | Target::Projection(_)
                | Target::Constructor(_),
            ) if self.image.generic_calls()
                && (map_site::leaf_reference(
                    self.source,
                    id,
                    self.strict_action_claims || self.image.complete_callables,
                    self.active_owner.as_ref().map(|(owner, _, _)| *owner),
                    self.active_owner
                        .as_ref()
                        .zip(self.evidence_scopes.as_ref())
                        .map(|((_, body, _), scopes)| (scopes, *body)),
                ) || (self.strict_action_claims || self.image.complete_callables)
                    && StructuralFoldSite::reference_head(node).is_some_and(|head| {
                        self.active_constructors.iter().any(|entry| {
                            entry.head == head && entry.entails(crate::types::Class::Foldable)
                        })
                    })) =>
            {
                self.emit(id, Instruction::Capture(Capture::Native { dest }))?;
            }
            ExprKind::Reference(Target::NominalContext(role, method))
                if (self.strict_action_claims || self.image.complete_callables)
                    && role.form().is_some() =>
            {
                let function = *self.symbols.get(method)?;
                let declaration = self.decls.get(function.0 as usize)?.origin;
                if !map_site::nominal_method_reference(self.source, id, declaration, *method) {
                    return None;
                }
                self.emit(
                    id,
                    Instruction::Capture(Capture::NominalMethod {
                        dest,
                        method: *method,
                        function,
                    }),
                )?;
            }
            ExprKind::Reference(Target::Symbol(symbol)) if self.image.islands => {
                self.source.lexical_slots()?.binding(*symbol)?;
                if self.image.generic_calls() {
                    if let Some(function) = self.symbols.get(symbol).copied() {
                        let declared = self.signature(function)?;
                        if !constructor_evidence::heads(declared).is_empty()
                            && !signature_instance_in(
                                (self.strict_action_claims || self.image.complete_callables)
                                    .then_some(self.source),
                                declared,
                                &node.ty,
                            )
                        {
                            return None;
                        }
                    }
                }
                self.emit(
                    id,
                    Instruction::Capture(Capture::Reify {
                        dest,
                        symbol: *symbol,
                    }),
                )?;
            }
            ExprKind::Reference(Target::Symbol(symbol)) if !self.image.islands => {
                let function = *self.symbols.get(symbol)?;
                if self.signature(function)? != &node.ty {
                    return None;
                }
                self.emit(id, Instruction::Reference { dest, function })?;
            }
            ExprKind::Block {
                suspended: true, ..
            } if self.image.islands && !self.image.general_actions() => {
                self.emit(id, Instruction::Construct(Construct::SuspendInert(dest)))?;
            }
            ExprKind::Block {
                suspended: true, ..
            } if self.image.general_actions() => {
                let function = *self.actions.get(&id)?;
                self.emit(
                    id,
                    Instruction::Action(ActionInstruction::Suspend { dest, function }),
                )?;
            }
            ExprKind::Call(Target::Builtin(CoreOp::Execute), _)
                if (self.root_locals_frame
                    || matches!(self.active_owner, Some((Origin::ActionBody { .. }, _, _))))
                    && HostLeafSite::admit(self.source, id).is_some() =>
            {
                let site = HostLeafSite::admit(self.source, id)?;
                let bound = if self.image.general_actions() {
                    MAX_ACTION_IMAGE_DEPTH
                } else if nested_action {
                    MAX_SUSPENDED_BODY_DEPTH
                } else {
                    MAX_ROOT_LOCAL_DEPTH
                };
                if depth + 1 >= bound {
                    return None;
                }
                let operand_ty = &self.source.node(site.operand).ty;
                let action_ty = match ty {
                    Ty::Whole(_) if self.image.general_actions() => self.whole_type(operand_ty),
                    _ => suspension_type(operand_ty),
                }?;
                let action = Reg(u16::try_from(registers.len()).ok()?);
                registers.push(action_ty);
                // Honor the constructor's authored evaluation and guard
                // separately from the outer force and its cancellation polls.
                self.emit(site.operand, Instruction::Enter)?;
                self.emit(
                    site.operand,
                    Instruction::ConstructHostLeaf { dest: action, site },
                )?;
                self.emit(site.operand, Instruction::Finish(action))?;
                self.emit(id, Instruction::ForceHostLeaf { dest, action, site })?;
            }
            ExprKind::Call(Target::Builtin(CoreOp::Execute), args)
                if self.image.general_actions() =>
            {
                let [operand] = args.as_slice() else {
                    return None;
                };
                if !matches!(self.active_owner, Some((Origin::ActionBody { .. }, _, _)))
                    || !action_force_type(self.source, id, *operand, self.strict_action_claims)
                {
                    return None;
                }
                let action = self.expr(*operand, locals, registers, depth + 1, None)?;
                self.emit(
                    id,
                    Instruction::Action(ActionInstruction::Force { dest, action }),
                )?;
            }
            ExprKind::Block {
                suspended: true, ..
            } if self.root_locals_frame && nested_action && depth == 0 => {
                let function = self.nested_action_id()?;
                if self.root_tail.is_some()
                    || self.decls[function.0 as usize].origin
                        != (Origin::NestedActionBody { scope: id })
                {
                    return None;
                }
                self.emit(id, Instruction::SuspendBlock { dest, function })?;
            }
            ExprKind::Call(Target::Builtin(CoreOp::Execute), args)
                if self.root_locals_frame && nested_action =>
            {
                let [source] = args.as_slice() else {
                    return None;
                };
                let Ty::Scalar(result) = ty else {
                    return None;
                };
                let function = self.nested_action_id()?;
                if self.decls[function.0 as usize].result != ty
                    || suspension_type(&self.source.node(*source).ty) != Some(Ty::Suspended(result))
                    || !matches!(self.source.node(*source).kind, ExprKind::Load(_))
                    || node.lift_mode.is_some()
                    || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "!")
                {
                    return None;
                }
                let action = self.expr(*source, locals, registers, depth + 1, None)?;
                self.emit(
                    id,
                    Instruction::ForceBlock {
                        dest,
                        action,
                        function,
                    },
                )?;
            }
            ExprKind::Block {
                suspended: false, ..
            } if self.image.islands => {
                if self.emit_block(id, dest, locals, registers, depth)? {
                    // The authored tail replaces this expression scope.
                    return Some(dest);
                }
            }
            ExprKind::Record(_) | ExprKind::Sequence(_) | ExprKind::Dictionary(_)
                if self.image.islands =>
            {
                if abrupt_aggregate {
                    self.emit_abrupt_aggregate(id, locals, registers, depth)?;
                    return Some(dest);
                }
                self.emit_aggregate(id, dest, locals, registers, depth)?;
            }
            ExprKind::Call(Target::Constructor(_), _) if self.image.islands => {
                self.emit_variant(id, dest, locals, registers, depth)?;
            }
            ExprKind::Tuple(items) if self.image.islands => {
                let Type::Tuple(types) = &node.ty else {
                    return None;
                };
                if !(structural_type(&node.ty)
                    || (self.strict_action_claims || self.image.complete_callables)
                        && (constructor_evidence::carrier_template(&node.ty)
                            || structural_value_type_in(&node.ty, true, true)))
                    || items.len() != types.len()
                {
                    return None;
                }
                self.emit(
                    id,
                    Instruction::BeginTuple {
                        width: u16::try_from(items.len()).ok()?,
                    },
                )?;
                for (&child, expected) in items.iter().zip(types) {
                    if &self.source.node(child).ty != expected {
                        return None;
                    }
                    let child = self.expr(child, locals, registers, depth + 1, None)?;
                    self.emit(id, Instruction::PushTuple { child })?;
                }
                self.emit(id, Instruction::FinishTuple { dest })?;
            }
            ExprKind::Call(Target::Projection(field), args) if self.image.islands => {
                let &[child] = args.as_slice() else {
                    return None;
                };
                let field_slot = structural_projection(
                    Some(self.source),
                    &self.source.node(child).ty,
                    field,
                    &node.ty,
                    self.strict_action_claims || self.image.complete_callables,
                )?;
                let operand = self.expr(child, locals, registers, depth + 1, None)?;
                self.emit(
                    id,
                    Instruction::Project {
                        dest,
                        operand,
                        field_slot,
                    },
                )?;
            }
            ExprKind::Call(Target::Builtin(CoreOp::ResultSuccess | CoreOp::ResultFailure), _)
                if self.root_locals_frame =>
            {
                let payload = scalar_result_operand(self.source, id)?;
                let payload = self.expr(payload, locals, registers, depth + 1, None)?;
                self.emit(id, Instruction::WrapScalarResult { dest, payload })?;
            }
            ExprKind::Recover { result, arms }
                if self.root_locals_frame && depth == 0 && self.root_tail == Some(id) =>
            {
                let handler = scalar_recovery_handler(self.source, id, *result, arms)?;
                let result = self.expr(*result, locals, registers, depth + 1, None)?;
                let branch = self.emit(
                    id,
                    Instruction::RecoverScalarResult {
                        dest,
                        result,
                        handler,
                        success: Pc(0),
                    },
                )?;
                self.recovery_handler = Some(handler);
                let source = self.expr(handler, locals, registers, depth + 1, None)?;
                self.recovery_handler = None;
                self.emit(id, Instruction::Move { dest, source })?;
                let success = self.pc();
                self.image.code[branch.0 as usize].op = Instruction::RecoverScalarResult {
                    dest,
                    result,
                    handler,
                    success,
                };
                return Some(dest);
            }
            ExprKind::Call(Target::Contextual(CoreOp::ContextPure, head), args)
                if self.image.islands
                    && (!self.image.generic_calls()
                        || !(self.strict_action_claims || self.image.complete_callables)
                            && self.active_owner.as_ref().is_some_and(|(origin, body, _)| {
                                self.call_evidence.owner_head(self.source, *origin, *body)
                                    == Some(*head)
                            })) =>
            {
                let [child] = args.as_slice() else {
                    return None;
                };
                if node.lift_mode.is_some()
                    || !matches!(&node.ty, Type::ApplyCtor(id, item)
                        if *id == *head && **item == self.source.node(*child).ty)
                {
                    return None;
                }
                let operand = self.expr(*child, locals, registers, depth + 1, None)?;
                self.emit(
                    id,
                    Instruction::Capture(Capture::Pure {
                        dest,
                        operand,
                        head: *head,
                    }),
                )?;
            }
            ExprKind::Match { .. } | ExprKind::Recover { .. } if self.image.islands => {
                self.emit_arms(id, dest, locals, registers, depth)?;
                return Some(dest);
            }
            ExprKind::Pipeline(_) if self.image.islands => {
                self.emit_pipeline(id, dest, locals, registers, depth)?;
                return Some(dest);
            }
            ExprKind::Fallible { .. } if self.image.islands => {
                self.emit_fallible(id, dest, locals, registers, depth)?;
            }
            ExprKind::Raise { boundary, payload } if self.image.islands => {
                if self.control_failure(*boundary)? != &self.source.node(*payload).ty {
                    return None;
                }
                let payload = self.expr(*payload, locals, registers, depth + 1, None)?;
                self.emit(id, Instruction::Control(ControlEdge::Raise { payload }))?;
            }
            ExprKind::Propagate { boundary, result } if self.image.islands => {
                let Type::Result(ok, failure) = &self.source.node(*result).ty else {
                    return None;
                };
                if **ok != node.ty || self.control_failure(*boundary)? != failure.as_ref() {
                    return None;
                }
                let value = self.expr(*result, locals, registers, depth + 1, None)?;
                self.emit(
                    id,
                    Instruction::Control(ControlEdge::Propagate { value, dest }),
                )?;
            }
            ExprKind::Call(Target::Builtin(CoreOp::Default), _)
                if self.image.generic_calls()
                    && (self.strict_action_claims || self.image.complete_callables) =>
            {
                let (fallback, stored) = checked_optional_default(self.source, id)?;
                let stored = self.expr(stored, locals, registers, depth + 1, None)?;
                let branch = self.emit(
                    id,
                    Instruction::OptionalDefault {
                        stored,
                        dest,
                        join: Pc(0),
                    },
                )?;
                self.emit(id, Instruction::TailArm)?;
                let source = self.expr(fallback, locals, registers, depth + 1, None)?;
                self.emit(id, Instruction::Move { dest, source })?;
                let join = self.pc();
                self.image.code[branch.0 as usize].op =
                    Instruction::OptionalDefault { stored, dest, join };
                return Some(dest);
            }
            ExprKind::Call(Target::Builtin(CoreOp::TableFrom), _) if table.is_some() => {
                let source = self.expr(table?, locals, registers, depth + 1, None)?;
                if !self
                    .image
                    .equivalent_register_types(registers[usize::from(source.0)], ty)
                {
                    return None;
                }
                self.emit(id, Instruction::Move { dest, source })?;
            }
            ExprKind::Call(target, args) => {
                let native_lift = if node.lift_mode.is_some_and(|mode| mode != LiftMode::Scalar) {
                    let ir = ExecutionIr::from_prepared(self.source);
                    if let Some(owner) = initializer {
                        Some(startup::initializer_kernel(
                            ir,
                            owner,
                            id,
                            &self.image.startup_claim,
                            self.image.complete_callables,
                        )?)
                    } else {
                        let (owner, root, _) = self.active_owner.as_ref()?;
                        Some(self.image.lifted_native_site(
                            ir,
                            *owner,
                            *root,
                            id,
                            self.strict_action_claims || self.image.complete_callables,
                        )?)
                    }
                } else {
                    None
                };
                let structure = (self.strict_action_claims || self.image.complete_callables)
                    .then(|| {
                        NominalStructureSite::admit(
                            self.source,
                            id,
                            |head| {
                                self.active_constructors.iter().any(|entry| {
                                    entry.head == head
                                        && entry.entails(crate::types::Class::TraversalEffect)
                                })
                            },
                            |method| {
                                let target = *self.symbols.get(&method)?;
                                Some((self.decls.get(target.0 as usize)?.origin, target))
                            },
                        )
                    })
                    .flatten();
                let lexical = self
                    .active_owner
                    .as_ref()
                    .zip(self.evidence_scopes.as_ref())
                    .map(|((_, body, _), scopes)| (scopes, *body));
                let native_prefix = (self.strict_action_claims || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.native_prefix_site(id))
                    .flatten();
                let deferred_extension = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.deferred_extension(id))
                    .flatten();
                let callee = match target {
                    _ if node.evidence == Some(Operation::ScalarLift)
                        && (self.strict_action_claims || self.image.complete_callables) =>
                    {
                        Callee::ScalarLift(ScalarLiftSite::admit(self.source, id, |symbol| {
                            let function = *self.symbols.get(&symbol)?;
                            Some((self.decls.get(function.0 as usize)?.origin, function))
                        })?)
                    }
                    _ if structure.is_some() => Callee::NominalStructure(structure?),
                    Target::OrderedContext(..)
                        if self.strict_action_claims || self.image.complete_callables =>
                    {
                        Callee::OrderedTraversal(OrderedTraversalSite::admit(
                            self.source,
                            id,
                            |head| {
                                self.active_constructors.iter().any(|entry| {
                                    entry.head == head
                                        && entry.entails(crate::types::Class::Traversable)
                                })
                            },
                        )?)
                    }
                    Target::Builtin(op)
                        if scalar_kernel(*op)
                            && (scalar(&node.ty).is_some()
                                && args
                                    .iter()
                                    .all(|arg| scalar(&self.source.node(*arg).ty).is_some())
                                || (self.strict_action_claims
                                    || self.image.complete_callables)
                                    && self
                                        .active_owner
                                        .as_ref()
                                        .zip(self.evidence_scopes.as_ref())
                                        .is_some_and(|((_, body, _), scopes)| {
                                            scalar_evidence::scalar_call(
                                                self.source,
                                                *body,
                                                node,
                                                scopes,
                                            )
                                        })) =>
                    {
                        Callee::Scalar(*op)
                    }
                    Target::Builtin(CoreOp::Apply | CoreOp::ApplyTuple)
                        if native_prefix.is_some() =>
                    {
                        Callee::NativePrefix(native_prefix?)
                    }
                    Target::Builtin(CoreOp::ApplyTuple) if self.image.islands => {
                        let factory = initializer
                            .filter(|_| self.image.complete_callables)
                            .and_then(|owner| {
                                TuplePlan::initializer_factory(self.source, owner, id, |body| {
                                    self.bodies.get(&body).copied()
                                })
                            });
                        Callee::StagedTuple(factory.or_else(|| {
                            TuplePlan::admit(
                                self.source,
                                id,
                                &self.captura,
                                self.image.generic_calls(),
                                |flow| {
                                    let function = *self.bodies.get(&flow.body)?;
                                    let decl = &self.decls[function.0 as usize];
                                    (decl.variables.is_empty()
                                        && decl.formals.len() == usize::from(flow.arity))
                                    .then_some(function)
                                },
                            )
                        })?)
                    }
                    Target::Builtin(CoreOp::Apply) if self.image.islands => {
                        let [callee, operand] = args.as_slice() else {
                            return None;
                        };
                        let Type::Fun(input, output) = &self.source.node(*callee).ty else {
                            return None;
                        };
                        if !(**input == self.source.node(*operand).ty
                            || self.image.generic_calls()
                                && equivalent_type(input, &self.source.node(*operand).ty))
                            || !(**output == node.ty
                                || self.image.generic_calls() && equivalent_type(output, &node.ty))
                        {
                            return None;
                        }
                        let specialized = || {
                            let ordinary = self.captura.application_flows(self.source, *callee);
                            let uses_formal = ordinary.is_none();
                            let [first, second] = ordinary.or_else(|| {
                                let (origin, body, _) = self.active_owner.as_ref()?;
                                self.formal_bindings
                                    .flows(self.source, (*origin, *body), id)
                            })?;
                            let target = |flow: captura::CallableFlow| {
                                let function = *self.bodies.get(&flow.body)?;
                                let decl = &self.decls[function.0 as usize];
                                if !decl.variables.is_empty()
                                    || usize::from(flow.arity) != decl.formals.len()
                                    || uses_formal
                                        && self
                                            .call_evidence
                                            .owner_head(self.source, decl.origin, flow.body)
                                            .is_some()
                                    || (flow.bound + 1 == flow.arity && decl.result != ty)
                                {
                                    return None;
                                }
                                Some(CapturedTarget {
                                    function,
                                    bound: flow.bound,
                                })
                            };
                            let first = target(first?)?;
                            if let Some(second) = second {
                                Some(Callee::CapturedChoice([first, target(second)?]))
                            } else {
                                Some(Callee::CapturedIndirect {
                                    function: first.function,
                                    bound: first.bound,
                                })
                            }
                        };
                        deferred_extension
                            .is_none()
                            .then(specialized)
                            .flatten()
                            .or_else(|| self.image.generic_calls().then_some(Callee::Indirect))?
                    }
                    Target::Builtin(op)
                        if (self.strict_action_claims || self.image.complete_callables)
                            && AxisReductionSite::supports(
                                *op,
                                args.last().map(|&arg| &self.source.node(arg).ty),
                            ) =>
                    {
                        Callee::AxisReduction(AxisReductionSite::admit(self.source, id)?)
                    }
                    Target::Builtin(CoreOp::Fold | CoreOp::Scan) if self.image.islands => {
                        let target = |flow: super::captura::CallableFlow| {
                            let function = *self.bodies.get(&flow.body)?;
                            let decl = &self.decls[function.0 as usize];
                            let shape = &self.source.callable_descriptor(flow.body)?.shape_contract;
                            (decl.variables.is_empty()
                                && decl.formals.len() == usize::from(flow.arity))
                            .then_some(SeededTarget {
                                function,
                                bound: flow.bound,
                                shaped: shape.is_some(),
                                returns_shape: shape
                                    .as_ref()
                                    .is_some_and(|shape| shape.output.is_some()),
                            })
                        };
                        let seeded = super::super::SeededSite::admit(
                            ExecutionIr::from_prepared(self.source),
                            id,
                        )
                        .and_then(|site| {
                            self.captura.seeded_plan(
                                self.source,
                                site,
                                self.admit_seeded_choices,
                                target,
                            )
                        });
                        match seeded {
                            Some(plan) => Callee::Seeded(plan),
                            None if self.strict_action_claims || self.image.complete_callables => {
                                Callee::StructuralFold(StructuralFoldSite::admit(
                                    self.source,
                                    id,
                                    |head| {
                                        self.active_constructors.iter().any(|entry| {
                                            entry.head == head
                                                && entry.entails(crate::types::Class::Foldable)
                                        })
                                    },
                                )?)
                            }
                            None => return None,
                        }
                    }
                    Target::Builtin(op)
                        if self.image.generic_calls()
                            && (*op != CoreOp::Absent || !has_residual_row(&node.ty))
                            && ContextSite::supports(
                                *op,
                                self.strict_action_claims || self.image.complete_callables,
                            ) =>
                    {
                        Callee::Context(
                            ContextSite::admit(
                                self.source,
                                id,
                                &self.captura,
                                self.strict_action_claims || self.image.complete_callables,
                                |body| {
                                    // An eager plan survives into another image.
                                    if self.image.complete_callables {
                                        return None;
                                    }
                                    let function = *self.bodies.get(&body)?;
                                    let decl = self.decls.get(function.0 as usize)?;
                                    (decl.formals.len() == 1 && decl.variables.is_empty())
                                        .then_some(function)
                                },
                            )
                            .or_else(|| {
                                (self.strict_action_claims || self.image.complete_callables)
                                    .then(|| ContextSite::admit_dynamic(self.source, id))
                                    .flatten()
                            })?,
                        )
                    }
                    Target::NominalContext(crate::core::operation::ContextMethod::Map, method)
                        if self.strict_action_claims =>
                    {
                        let function = *self.symbols.get(method)?;
                        let declaration = self.decls.get(function.0 as usize)?.origin;
                        Callee::Map(MapSite::admit_authored(
                            self.source,
                            id,
                            declaration,
                            function,
                        )?)
                    }
                    Target::NominalContext(role, method)
                        if (self.strict_action_claims || self.image.complete_callables)
                            && role.form().is_some() =>
                    {
                        let function = *self.symbols.get(method)?;
                        let declaration = self.decls.get(function.0 as usize)?.origin;
                        if !map_site::nominal_method_call(self.source, id, declaration) {
                            return None;
                        }
                        Callee::NominalMethod(function)
                    }
                    Target::Contextual(CoreOp::Map, head)
                        if self.image.generic_calls()
                            && self.active_constructors.iter().any(|entry| {
                                entry.head == *head && entry.entails(crate::types::Class::Functor)
                            }) =>
                    {
                        Callee::Map(MapSite::admit_with_witness(
                            self.source,
                            id,
                            self.strict_action_claims || self.image.complete_callables,
                        )?)
                    }
                    Target::Contextual(operation, _)
                        if *operation != CoreOp::Map
                            && self.image.generic_calls()
                            && (self.strict_action_claims || self.image.complete_callables) =>
                    {
                        let (site, evidence) = WitnessedContextSite::admit(self.source, id)?;
                        if !evidence.supplied_by(|head, required| {
                            self.active_constructors
                                .iter()
                                .any(|entry| entry.head == head && entry.entails(required))
                        }) {
                            return None;
                        }
                        Callee::WitnessedContext(site)
                    }
                    Target::Builtin(
                        op @ (CoreOp::Map
                        | CoreOp::ArrayMap
                        | CoreOp::OptMap
                        | CoreOp::ResMap
                        | CoreOp::ResMapErr),
                    ) if self.image.generic_calls()
                        && (*op != CoreOp::ArrayMap
                            || self.strict_action_claims
                            || self.image.complete_callables) =>
                    {
                        Callee::Map(MapSite::admit_with_witness(
                            self.source,
                            id,
                            self.strict_action_claims || self.image.complete_callables,
                        )?)
                    }
                    Target::Builtin(
                        CoreOp::OptTraverse | CoreOp::ResTraverse | CoreOp::SeqTraverse,
                    ) if self.strict_action_claims || self.image.complete_callables => {
                        Callee::ContextTraversal(ContextTraversalSite::admit(self.source, id)?)
                    }
                    Target::Builtin(
                        CoreOp::NumBisect
                        | CoreOp::NumNewton
                        | CoreOp::NumDiff
                        | CoreOp::NumInterp
                        | CoreOp::NumIntegrate
                        | CoreOp::InferBootstrap,
                    ) if self.strict_action_claims || self.image.complete_callables => {
                        Callee::Numerical(NumericalSite::admit(self.source, id)?)
                    }
                    Target::Builtin(CoreOp::LinEigshApply)
                        if self.image.islands
                            && (initializer.is_none()
                                || self.strict_action_claims
                                || self.image.complete_callables) =>
                    {
                        let owner = |body| {
                            let function = *self.bodies.get(&body)?;
                            let decl = self.decls.get(function.0 as usize)?;
                            (decl.formals.len() == 1 && decl.variables.is_empty())
                                .then_some(function)
                        };
                        Callee::Spectral(SpectralSite::admit(
                            self.source,
                            id,
                            &self.captura,
                            self.strict_action_claims || self.image.complete_callables,
                            owner,
                        )?)
                    }
                    Target::Builtin(CoreOp::ComprehensionDictionary)
                        if self.strict_action_claims || self.image.complete_callables =>
                    {
                        Callee::DictionaryComprehension(DictionarySite::admit(self.source, id)?)
                    }
                    Target::Builtin(CoreOp::SeqAp | CoreOp::SeqLift2)
                        if self.strict_action_claims || self.image.complete_callables =>
                    {
                        Callee::SequenceApplicative(SequenceApplicativeSite::admit(
                            self.source,
                            id,
                        )?)
                    }
                    Target::Builtin(op)
                        if PartialContextSite::supports(*op)
                            && (self.strict_action_claims || self.image.complete_callables) =>
                    {
                        Callee::PartialContext(PartialContextSite::admit(self.source, id)?)
                    }
                    Target::Builtin(
                        CoreOp::SequenceWindowMap
                        | CoreOp::SequenceBlockMap
                        | CoreOp::PrefixWindowMap
                        | CoreOp::SuffixWindowMap,
                    ) if self.strict_action_claims || self.image.complete_callables => {
                        Callee::WindowMap(WindowMapSite::admit(self.source, id)?)
                    }
                    Target::Builtin(CoreOp::SortAsc | CoreOp::SortDesc | CoreOp::ArrayGrade)
                        if self.image.generic_calls() =>
                    {
                        Callee::Sort(SortSite::admit(self.source, id, lexical)?)
                    }
                    Target::Builtin(CoreOp::SeqBind) if self.image.generic_calls() => {
                        Callee::SeqBind(SeqBindSite::admit(self.source, id)?)
                    }
                    Target::Builtin(CoreOp::Filter | CoreOp::DropNa)
                        if self.image.generic_calls() =>
                    {
                        Callee::Filter(FilterSite::admit(
                            self.source,
                            id,
                            self.strict_action_claims || self.image.complete_callables,
                        )?)
                    }
                    Target::Builtin(CoreOp::RecOver | CoreOp::RecOverSome)
                        if self.strict_action_claims || self.image.complete_callables =>
                    {
                        Callee::RecordUpdate(RecordUpdateSite::admit(self.source, id)?)
                    }
                    Target::Builtin(CoreOp::ArrayZip | CoreOp::ArrayOuter)
                        if self.strict_action_claims || self.image.complete_callables =>
                    {
                        Callee::Pairwise(PairwiseSite::admit(self.source, id)?)
                    }
                    Target::Builtin(CoreOp::ArrayRankMap | CoreOp::ArrayWindowMap)
                        if self.strict_action_claims || self.image.complete_callables =>
                    {
                        Callee::CellMap(CellMapSite::admit(self.source, id)?)
                    }
                    Target::Builtin(
                        CoreOp::ArrayRankPair
                        | CoreOp::ArrayRankMany
                        | CoreOp::ArrayCartesianMany
                        | CoreOp::AlignedMap
                        | CoreOp::SequencePairMap,
                    ) if self.strict_action_claims || self.image.complete_callables => {
                        Callee::MultiInput(MultiInputSite::admit(self.source, id)?)
                    }
                    Target::Builtin(CoreOp::ArrayDerivedContract)
                        if self.strict_action_claims || self.image.complete_callables =>
                    {
                        Callee::DerivedContraction(DerivedContractionSite::admit(self.source, id)?)
                    }
                    Target::Builtin(op)
                        if WindowColumnSite::supports(*op)
                            && (self.strict_action_claims || self.image.complete_callables) =>
                    {
                        Callee::WindowColumn(WindowColumnSite::admit(
                            self.source,
                            id,
                            self.active_owner.as_ref().map(|(origin, _, _)| *origin),
                        )?)
                    }
                    Target::Builtin(op)
                        if GroupSite::supports(*op)
                            && (self.strict_action_claims || self.image.complete_callables) =>
                    {
                        Callee::Group(GroupSite::admit(
                            self.source,
                            id,
                            self.active_owner.as_ref().map(|(origin, _, _)| *origin),
                            lexical,
                        )?)
                    }
                    Target::Builtin(op)
                        if op.grouped_summary()
                            && (self.strict_action_claims || self.image.complete_callables) =>
                    {
                        Callee::GroupSummary(GroupSummarySite::admit(
                            self.source,
                            id,
                            self.active_owner.as_ref().map(|(origin, _, _)| *origin),
                        )?)
                    }
                    Target::Builtin(CoreOp::DistinctBy)
                        if self.strict_action_claims || self.image.complete_callables =>
                    {
                        Callee::DistinctBy(DistinctBySite::admit(
                            self.source,
                            id,
                            self.active_owner.as_ref().map(|(origin, _, _)| *origin),
                            lexical,
                        )?)
                    }
                    Target::Builtin(
                        CoreOp::TableExplode | CoreOp::TableUnpivot | CoreOp::TablePivot,
                    ) if self.strict_action_claims || self.image.complete_callables => {
                        Callee::TableReshape(TableReshapeSite::admit(
                            self.source,
                            id,
                            self.active_owner.as_ref().map(|(origin, _, _)| *origin),
                        )?)
                    }
                    Target::Builtin(CoreOp::TableSelect)
                        if self.strict_action_claims || self.image.complete_callables =>
                    {
                        Callee::TableSelect(TableSelectSite::admit(self.source, id)?)
                    }
                    Target::Builtin(CoreOp::Iterate)
                        if self.strict_action_claims || self.image.complete_callables =>
                    {
                        Callee::Iterate(IterateSite::admit(self.source, id)?)
                    }
                    Target::Builtin(op)
                        if self.image.generic_calls()
                            && SequenceReductionSite::supports(
                                *op,
                                self.strict_action_claims || self.image.complete_callables,
                            ) =>
                    {
                        Callee::SequenceReduction(SequenceReductionSite::admit(self.source, id)?)
                    }
                    Target::Builtin(op)
                        if self.image.generic_calls()
                            && JoinSite::supports(
                                *op,
                                self.strict_action_claims || self.image.complete_callables,
                            ) =>
                    {
                        Callee::Join(JoinSite::admit(self.source, id)?)
                    }
                    Target::Builtin(CoreOp::StreamFold | CoreOp::StreamFoldWith)
                        if self.image.generic_calls() =>
                    {
                        Callee::Stream(StreamSite::admit_generic(self.source, id)?)
                    }
                    Target::Builtin(CoreOp::StreamCollect) if self.image.generic_calls() => {
                        let owner = |body| {
                            let function = *self.bodies.get(&body)?;
                            let decl = self.decls.get(function.0 as usize)?;
                            (decl.formals.len() == 1 && decl.variables.is_empty())
                                .then_some(function)
                        };
                        let site = StreamSite::admit(
                            self.source,
                            id,
                            &self.captura,
                            owner,
                            self.local_stream_aliases,
                            &self.stream_formals,
                            self.captured_streams.callback_at(
                                self.active_owner
                                    .as_ref()
                                    .map(|(owner, body, _)| (*owner, *body)),
                                id,
                            ),
                        )
                        .or_else(|| StreamSite::admit_generic(self.source, id))?;
                        Callee::Stream(site)
                    }
                    Target::Builtin(CoreOp::QueryMaterialize | CoreOp::QueryProfile)
                        if self.image.generic_calls() =>
                    {
                        let owner = |body| {
                            let function = *self.bodies.get(&body)?;
                            let decl = self.decls.get(function.0 as usize)?;
                            (decl.formals.len() == 1 && decl.variables.is_empty())
                                .then_some(function)
                        };
                        let site = lexical
                            .filter(|_| self.strict_action_claims || self.image.complete_callables)
                            .and_then(|(scopes, _)| {
                                QuerySite::admit_empty_plan(
                                    self.source,
                                    id,
                                    scopes.empty_query_terminal(id)?,
                                )
                            })
                            .or_else(|| {
                                QuerySite::admit(
                                    self.source,
                                    id,
                                    &self.captura,
                                    self.image.query_window_lane(),
                                    owner,
                                )
                            })
                            .or_else(|| QuerySite::admit_generic(self.source, id))?;
                        Callee::Query(site)
                    }
                    Target::Builtin(_) if initializer.is_some() => {
                        let ir = ExecutionIr::from_prepared(self.source);
                        let materializer = self
                            .image
                            .complete_callables
                            .then(|| {
                                self.evidence_scopes
                                    .as_ref()?
                                    .table_materializer_kernel(ir, id)
                            })
                            .flatten();
                        Callee::Native(
                            materializer
                                .or_else(|| {
                                    startup::initializer_kernel(
                                        ir,
                                        initializer?,
                                        id,
                                        &self.image.startup_claim,
                                        self.image.complete_callables,
                                    )
                                })
                                .or_else(|| {
                                    self.image
                                        .record_lens_site(ir, id, self.strict_action_claims)
                                })
                                .or_else(|| {
                                    if !self.image.complete_callables {
                                        return None;
                                    }
                                    let scopes = self.evidence_scopes.as_ref()?;
                                    scopes
                                        .table_layout_count(ir, id)
                                        .or_else(|| scopes.empty_query_constructor(ir, id))
                                })?,
                        )
                    }
                    Target::Builtin(_) if self.image.islands => {
                        let owner = |body| {
                            let function = *self.bodies.get(&body)?;
                            let decl = self.decls.get(function.0 as usize)?;
                            (decl.formals.len() == 1 && decl.variables.is_empty())
                                .then_some(function)
                        };
                        if let Some(site) = StreamSite::admit(
                            self.source,
                            id,
                            &self.captura,
                            owner,
                            self.local_stream_aliases,
                            &self.stream_formals,
                            self.captured_streams.callback_at(
                                self.active_owner
                                    .as_ref()
                                    .map(|(owner, body, _)| (*owner, *body)),
                                id,
                            ),
                        ) {
                            Callee::Stream(site)
                        } else if let Some(site) = QuerySite::admit(
                            self.source,
                            id,
                            &self.captura,
                            self.image.query_window_lane(),
                            owner,
                        ) {
                            Callee::Query(site)
                        } else if let Some(site) =
                            TraversalSite::admit(self.source, id, &self.captura, owner)
                        {
                            Callee::Traversal(site)
                        } else {
                            let &(owner, body, _) = self.active_owner.as_ref()?;
                            Callee::Native(
                                self.image
                                    .post_operand_site(
                                        ExecutionIr::from_prepared(self.source),
                                        owner,
                                        id,
                                        self.strict_action_claims,
                                        self.evidence_scopes.as_ref().map(|scopes| (scopes, body)),
                                    )
                                    .or(native_lift)?,
                            )
                        }
                    }
                    Target::Builtin(CoreOp::Apply) if !self.image.islands => {
                        let [callee, operand] = args.as_slice() else {
                            return None;
                        };
                        let signature = &self.source.node(*callee).ty;
                        let Type::Fun(input, output) = signature else {
                            return None;
                        };
                        if !callable_type(signature)
                            || **input != self.source.node(*operand).ty
                            || **output != node.ty
                        {
                            return None;
                        }
                        Callee::Indirect
                    }
                    Target::Symbol(symbol) if self.call_evidence.has_named(*symbol) => {
                        let target = *self.symbols.get(symbol)?;
                        let decl = &self.decls[target.0 as usize];
                        let (origin, body, _) = self.active_owner.as_ref()?;
                        Callee::WithEvidence(self.call_evidence.site(
                            self.source,
                            id,
                            (*origin, *body),
                            (decl.origin, target),
                        )?)
                    }
                    Target::Symbol(symbol) => {
                        let target = *self.symbols.get(symbol)?;
                        let decl = &self.decls[target.0 as usize];
                        let generic = self.image.generic_calls()
                            && self
                                .signature(target)?
                                .find_map(Type::variable_id)
                                .is_some();
                        let structural = self.strict_action_claims || self.image.complete_callables;
                        let compatible = |left: &Type, right: &Type| {
                            left == right || (generic || structural) && equivalent_type(left, right)
                        };
                        let shape = self
                            .image
                            .islands
                            .then(|| {
                                ShapeSite::admit(
                                    self.source,
                                    id,
                                    decl.origin,
                                    target,
                                    self.strict_action_claims || self.image.complete_callables,
                                )
                            })
                            .flatten();
                        if args.len() > decl.formals.len()
                            || args.is_empty()
                            || self.image.islands && !decl.variables.is_empty() && !generic
                            || shape.is_none() && self.source.shape_contracts(*symbol).is_some()
                        {
                            return None;
                        }
                        let declared = self.signature(target)?;
                        let signature = if generic {
                            node.callee_type.as_ref()?
                        } else {
                            declared
                        };
                        if generic
                            && !signature_instance_in(
                                (self.strict_action_claims || self.image.complete_callables)
                                    .then_some(self.source),
                                declared,
                                signature,
                            )
                            || !generic
                                && node
                                    .callee_type
                                    .as_ref()
                                    .is_some_and(|checked| !compatible(checked, signature))
                        {
                            return None;
                        }
                        let mut result = signature;
                        for arg in args {
                            let Type::Fun(input, next) = result else {
                                return None;
                            };
                            if !compatible(input, &self.source.node(*arg).ty) {
                                return None;
                            }
                            result = next;
                        }
                        if !compatible(result, &node.ty) {
                            return None;
                        }
                        shape.map_or(Callee::Direct(target), Callee::Shaped)
                    }
                    Target::Builtin(_)
                    | Target::Contextual(..)
                    | Target::OrderedContext(..)
                    | Target::NominalContext(..)
                    | Target::Constructor(_)
                    | Target::Projection(_) => return None,
                };
                let operands = OperandWindow::new(registers.len(), args.len())?;
                for &arg in args {
                    registers.push(self.ty(&self.source.node(arg).ty, self.local_template(arg))?);
                }
                let site = CallId(self.image.sites.len() as u32);
                let native_prefix_return = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| {
                        self.evidence_scopes
                            .as_ref()?
                            .native_prefix_return(id, callee)
                    })
                    .flatten();
                let empty_extension_return = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.empty_extension_return(id))
                    .flatten();
                let table_materializer_return = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.table_materializer_return(id))
                    .flatten();
                let table_operand_return = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.table_operand_return(id))
                    .flatten();
                if (empty_extension_return.is_some()
                    || table_materializer_return.is_some()
                    || table_operand_return.is_some())
                    && !matches!(callee, Callee::Direct(_))
                {
                    return None;
                }
                let predicate_return = (self.strict_action_claims || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.predicate_return(id))
                    .flatten();
                if predicate_return.is_some() && !matches!(callee, Callee::Direct(_)) {
                    return None;
                }
                if deferred_extension.is_some()
                    && !matches!(
                        (target, callee),
                        (Target::Symbol(_), Callee::Direct(_))
                            | (Target::Builtin(CoreOp::Apply), Callee::Indirect)
                    )
                {
                    return None;
                }
                let empty_table_observer = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.empty_table_observer(id))
                    .flatten();
                let empty_table_materializer = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.empty_table_materializer(id))
                    .flatten();
                let empty_query_application = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.empty_query_application(id))
                    .flatten();
                let symbolic_query_return = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.symbolic_query_return(id))
                    .flatten();
                let symbolic_plan_supplier = (self.strict_action_claims
                    || self.image.complete_callables)
                    && self
                        .evidence_scopes
                        .as_ref()
                        .is_some_and(|scopes| scopes.symbolic_plan_supplier(id));
                if (empty_table_observer.is_some() || empty_table_materializer.is_some())
                    && !matches!(callee, Callee::Indirect)
                    || empty_query_application.is_some_and(|site| !site.accepts_callee(callee))
                    || (symbolic_query_return.is_some() || symbolic_plan_supplier)
                        && !matches!(callee, Callee::Direct(_))
                {
                    return None;
                }
                self.image.sites.push(CallSite {
                    callee,
                    operands,
                    lift: node.lift_mode,
                    evidence: node.evidence.clone(),
                    empty_table_observer,
                    empty_table_materializer,
                    empty_query_application,
                    symbolic_query_return,
                    native_prefix_return,
                    empty_extension_return,
                    table_materializer_return,
                    table_operand_return,
                    predicate_return,
                    deferred_extension,
                });
                if callee.direct_function().is_some() {
                    self.emit(id, Instruction::Resolve(site))?;
                }
                for (&arg, reg) in args.iter().zip(operands.iter()) {
                    self.expr(arg, locals, registers, depth + 1, Some(reg))?;
                }
                let transfers = match callee {
                    Callee::CapturedIndirect { function, bound } => {
                        usize::from(bound) + 1 == self.decls[function.0 as usize].formals.len()
                    }
                    Callee::CapturedChoice(targets) => targets.iter().any(|target| {
                        usize::from(target.bound) + 1
                            == self.decls[target.function.0 as usize].formals.len()
                    }),
                    Callee::Direct(function)
                    | Callee::Shaped(ShapeSite {
                        target: function, ..
                    }) => {
                        let decl = &self.decls[function.0 as usize];
                        args.len() == decl.formals.len()
                            && (decl.result == ty
                                || (self.strict_action_claims || self.image.complete_callables)
                                    && self.image.equivalent_register_types(decl.result, ty)
                                || self.image.generic_calls()
                                    && self
                                        .signature(function)?
                                        .find_map(Type::variable_id)
                                        .is_some())
                    }
                    Callee::Map(site) => site.method.is_some() || site.nominal_witness,
                    Callee::OrderedTraversal(site) => site.transfers_to_authored(),
                    Callee::NominalMethod(_)
                    | Callee::NominalStructure(_)
                    | Callee::StructuralFold(_)
                    | Callee::WitnessedContext(_) => true,
                    Callee::StagedTuple(plan) => plan.transfers_call(),
                    Callee::WithEvidence(site) => self.decls[site.function.0 as usize].result == ty,
                    Callee::Indirect => self.image.generic_calls() || matches!(ty, Ty::Scalar(_)),
                    _ => false,
                };
                let resume = transfers.then(|| Pc(self.pc().0 + 2)); // after Call and Finish
                self.emit(id, Instruction::Call { dest, site, resume })?;
            }
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                let checked = self.strict_action_claims || self.image.complete_callables;
                // The bounded inline scratch can skip unselected register
                // gaps without a tracked allocation. Only the authored tail,
                // reached after every local store, gets one two-way choice.
                if self.root_locals_frame
                    && (depth != 0 || self.root_tail != Some(id) || branches.len() != 1)
                {
                    return None;
                }
                if !branches
                    .iter()
                    .map(|(_, arm)| arm)
                    .chain([otherwise])
                    .all(|arm| control_arm_matches(&self.source.node(*arm).ty, &node.ty, checked))
                {
                    return None;
                }
                let mut joins = Vec::with_capacity(branches.len());
                for (predicate, arm) in branches {
                    let cond = self.expr(*predicate, locals, registers, depth + 1, None)?;
                    let branch = self.emit(id, Instruction::BranchFalse { cond, next: Pc(0) })?;
                    self.emit(id, Instruction::TailArm)?;
                    let source = self.expr(*arm, locals, registers, depth + 1, None)?;
                    self.emit(id, Instruction::Move { dest, source })?;
                    joins.push(self.emit(id, Instruction::Jump(Pc(0)))?);
                    let next = self.pc();
                    self.image.code[branch.0 as usize].op = Instruction::BranchFalse { cond, next };
                }
                self.emit(id, Instruction::TailArm)?;
                let source = self.expr(*otherwise, locals, registers, depth + 1, None)?;
                self.emit(id, Instruction::Move { dest, source })?;
                let join = self.pc();
                for jump in joins {
                    self.image.code[jump.0 as usize].op = Instruction::Jump(join);
                }
                return Some(dest);
            }
            // Keep admission gaps explicit and exhaustive. Adding an HIR
            // variant must require a lowering decision, rather than silently
            // inheriting an unsupported catch-all. These are still real gaps;
            // exhaustive accounting does not confer execution closure.
            ExprKind::Reference(_)
            | ExprKind::Closure { .. }
            | ExprKind::Block { .. }
            | ExprKind::Record(_)
            | ExprKind::Sequence(_)
            | ExprKind::Dictionary(_)
            | ExprKind::Tuple(_)
            | ExprKind::Match { .. }
            | ExprKind::Recover { .. }
            | ExprKind::Fallible { .. }
            | ExprKind::Raise { .. }
            | ExprKind::Propagate { .. }
            | ExprKind::Pipeline(_) => return None,
        }
        self.emit(id, Instruction::Finish(dest))?;
        Some(dest)
    }
}

// The normal root image remains unchanged. If its deliberately strict cohort
// declines, select a bounded set of source-owned bodies. A declined factory
// does not prevent a scalar closure born inside it from running; a match or
// typed recovery can enter a compiled arm after the reference evaluator selects it.
pub(super) fn islands(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    use startup::StartupClaim::Ordinary;
    island_image(ir, true, Ordinary).or_else(|| island_image(ir, false, Ordinary))
}

pub(super) fn islands_stream_startup(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    let proof = startup::StreamStartup::derive(ir)?;
    let image = island_image(ir, true, startup::StartupClaim::Stream(proof))?;
    image
        .functions
        .iter()
        .any(|function| matches!(function.origin, Origin::Initializer { .. }))
        .then_some(image)
}

pub(super) fn islands_eager_matmul(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    let proof = startup::MatmulStartup::derive(ir)?;
    let image = island_image(ir, true, startup::StartupClaim::Matmul(proof))?;
    image
        .functions
        .iter()
        .any(|function| function.origin == proof.owner)
        .then_some(image)
}

pub(super) fn islands_closed_data(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    let proof = startup::DataStartup::derive(ir)?;
    let image = island_image(ir, true, startup::StartupClaim::ClosedData(proof))?;
    image
        .functions
        .iter()
        .any(|function| matches!(function.origin, Origin::Initializer { .. }))
        .then_some(image)
}

pub(super) fn islands_literal_rows(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    let proof = startup::LiteralRowsStartup::derive(ir)?;
    let image = island_image(ir, true, startup::StartupClaim::LiteralRows(proof))?;
    image
        .functions
        .iter()
        .any(|function| matches!(function.origin, Origin::Initializer { .. }))
        .then_some(image)
}

fn island_image(
    ir: ExecutionIr<'_>,
    startup: bool,
    claim: startup::StartupClaim,
) -> Option<ExecutableModule> {
    island_image_with_retention::<true>(ir, startup, claim)
}

fn island_image_with_retention<const RETAIN_COMPLETE: bool>(
    ir: ExecutionIr<'_>,
    startup: bool,
    claim: startup::StartupClaim,
) -> Option<ExecutableModule> {
    use crate::hir::Step;
    let source = ir.program();
    if source.arena.len() > MAX_NODES || source.groups.len() > MAX_NODES {
        return None;
    }
    let mut lower = Lower::new(source, true);
    lower.image.startup_claim = claim;
    for (group, defs) in source.groups.iter().enumerate() {
        for (slot, def) in defs.iter().enumerate() {
            let (group, slot) = (group as u32, slot as u32);
            if def.formals.is_empty() {
                if startup {
                    let _ = lower.add_initializer(Origin::Initializer { group, slot }, def);
                }
            } else {
                lower.add_definition(Origin::Named { group, slot }, def);
            }
        }
    }
    for (i, node) in source.arena.iter().enumerate() {
        let scope = ExprId(i);
        if let ExprKind::Closure { formals, body } = &node.kind {
            lower.add_island(Origin::Anonymous(scope), *body, None, formals, &node.ty);
        }
        match &node.kind {
            ExprKind::Match { arms, .. } => {
                for (arm, selected) in (0..).zip(arms) {
                    lower.add_control_arm(Origin::MatchArm { scope, arm }, selected.body, &node.ty);
                }
            }
            ExprKind::Recover { result, arms } if matches!(&source.node(*result).ty, Type::Result(success, _) if **success == node.ty) => {
                for (arm, selected) in (0..).zip(arms) {
                    lower.add_control_arm(
                        Origin::RecoveryArm { scope, arm },
                        selected.body,
                        &node.ty,
                    );
                }
            }
            _ => {}
        }
        if let ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } = &node.kind {
            for (step, item) in steps.iter().enumerate() {
                if let Step::Define(def) = item {
                    lower.add_definition(
                        Origin::Scoped {
                            scope,
                            step: step as u32,
                        },
                        def,
                    );
                }
            }
        }
    }
    // Attribute a lowering miss to its owner, then remove dependents by
    // reverse edges. This also rejects an incomplete recursive group without
    // retrying its bodies or walking the call graph recursively.
    let mut graph = seeded_graph::SeededGraph::new(lower.decls.len());
    let mut rejected = vec![false; lower.decls.len()];
    let mut queue = Vec::new();
    let mut scoped_pure = Vec::new();
    // A complete image needs no relocation. Keep its original emission until
    // the dependency checks below prove that every declared owner survives.
    // Functions stay separate so tentative emission cannot affect admission.
    let mut retaining = RETAIN_COMPLETE;
    let mut retained_functions = Vec::new();
    for (i, reject) in rejected.iter_mut().enumerate() {
        let mut code_start = lower.image.code.len();
        let mut site_start = lower.image.sites.len();
        #[cfg(test)]
        island_retention_tests::record_emission();
        let mut emitted = lower.emit_body(i);
        if retaining && emitted.is_none() {
            // Cumulative code/literal bounds can decline a body that the
            // original independent preflight accepted. Retry only that body
            // with empty pools, then use the original partial-image path.
            // No tentative instructions, IDs or offsets cross this boundary.
            retaining = false;
            retained_functions.clear();
            lower.image.code.clear();
            lower.image.constants.clear();
            lower.image.sites.clear();
            lower.literal_bytes = 0;
            code_start = 0;
            site_start = 0;
            #[cfg(test)]
            island_retention_tests::record_emission();
            emitted = lower.emit_body(i);
        }
        if let Some(function) = emitted {
            if lower
                .image
                .code
                .get(code_start..)?
                .iter()
                .any(|loc| matches!(loc.op, Instruction::Capture(Capture::Pure { .. })))
            {
                scoped_pure.push(i);
            }
            for site in &lower.image.sites[site_start..] {
                graph.observe(i, site.callee);
            }
            if retaining {
                retained_functions.push(function);
            }
        } else {
            *reject = true;
            queue.push(i);
        }
        if !retaining {
            lower.image.code.clear();
            lower.image.constants.clear();
            lower.image.sites.clear();
            lower.literal_bytes = 0;
        }
    }
    // A deferred demand might invoke a callback not owned by this image.
    // Decline the whole seeded owner before any of its operands execute.
    for owner in graph.unsafe_seeded_owners() {
        if !std::mem::replace(&mut rejected[owner], true) {
            queue.push(owner);
        }
    }
    // An island entered from HIR preflights the live constructor evidence.
    // An internal call has no such ingress claim yet, so only the contextual
    // body itself (not any potential machine caller) can use this lane.
    for target in scoped_pure {
        for &caller in &graph.reverse[target] {
            if !std::mem::replace(&mut rejected[caller], true) {
                queue.push(caller);
            }
        }
    }
    while let Some(bad) = queue.pop() {
        for &caller in &graph.reverse[bad] {
            if !std::mem::replace(&mut rejected[caller], true) {
                queue.push(caller);
            }
        }
    }
    let requested = source
        .groups
        .iter()
        .flatten()
        .filter(|def| def.formals.is_empty())
        .count();
    let admitted = lower
        .decls
        .iter()
        .zip(&rejected)
        .filter(|(decl, rejected)| !**rejected && matches!(decl.origin, Origin::Initializer { .. }))
        .count();
    if admitted != requested {
        for (decl, reject) in lower.decls.iter().zip(&mut rejected) {
            if matches!(decl.origin, Origin::Initializer { .. }) {
                *reject = true;
            }
        }
    }
    if retaining && !lower.decls.is_empty() && rejected.iter().all(|rejected| !rejected) {
        lower.image.functions = retained_functions;
        return Some(lower.finish());
    }
    // Dependency or capture rejection needs the existing relocation pass.
    // Discard all tentative bytecode rather than rewriting its provenance.
    lower.image.code.clear();
    lower.image.constants.clear();
    lower.image.sites.clear();
    lower.literal_bytes = 0;
    let mut index = 0;
    let mut next = 0;
    let relocated: Vec<_> = rejected
        .iter()
        .map(|&rejected| {
            if rejected {
                None
            } else {
                let id = FunctionId(next);
                next += 1;
                Some(id)
            }
        })
        .collect();
    lower.decls.retain(|_| {
        let keep = !rejected[index];
        index += 1;
        keep
    });
    lower.bodies.retain(|_, id| {
        if let Some(relocated) = relocated[id.0 as usize] {
            *id = relocated;
            true
        } else {
            false
        }
    });
    lower.symbols.retain(|_, id| {
        if let Some(relocated) = relocated[id.0 as usize] {
            *id = relocated;
            true
        } else {
            false
        }
    });
    if lower.decls.is_empty() {
        return None;
    }
    for i in 0..lower.decls.len() {
        #[cfg(test)]
        island_retention_tests::record_emission();
        let function = lower.emit_body(i)?;
        lower.image.functions.push(function);
    }
    Some(lower.finish())
}

impl<'a> Lower<'a> {
    fn add_initializer(&mut self, origin: Origin, def: &'a Definition) -> Option<()> {
        if self.decls.len() >= MAX_NODES {
            return None;
        }
        let complete_callables = self.image.complete_callables;
        if !startup::initializer_signature(self.source, def, complete_callables, || false) {
            complete_callables.then_some(())?;
            self.ensure_evidence_scopes()?;
            if !startup::initializer_signature(self.source, def, complete_callables, || {
                self.evidence_scopes
                    .as_ref()
                    .is_some_and(|scopes| scopes.retained_query_bundle(def.body))
            }) {
                return None;
            }
        }
        if !self.local_template(def.body)
            && !startup::may_evaluate(
                ExecutionIr::from_prepared(self.source),
                origin,
                def.body,
                &self.image.startup_claim,
            )
        {
            if !self.image.complete_callables {
                return None;
            }
            self.ensure_evidence_scopes()?;
            if !self.local_template(def.body) {
                return None;
            }
        }
        let result = scalar(&def.scheme.ty).or_else(|| self.intern_whole(&def.scheme.ty, true))?;
        self.decls.push(Decl {
            origin,
            body: def.body,
            formals: Vec::new(),
            inputs: Vec::new(),
            result,
            variables: Vec::new(),
        });
        Some(())
    }

    fn add_definition(&mut self, origin: Origin, def: &'a Definition) {
        if (self.strict_action_claims || self.image.complete_callables)
            && !def.scheme.row_lacks.is_empty()
            && self.ensure_evidence_scopes().is_none()
        {
            return;
        }
        if (def
            .scheme
            .constraints
            .iter()
            .all(|witness| witness.class == crate::types::Class::Applicative)
            || self.image.generic_calls() && constructor_evidence::definition(def).is_some()
            || (self.strict_action_claims || self.image.complete_callables)
                && scalar_evidence::definition(def))
            && (def.scheme.row_lacks.is_empty()
                || (self.strict_action_claims || self.image.complete_callables)
                    && checked_row_contract(self.source, def, self.evidence_scopes.as_ref()))
            && (self.strict_action_claims
                || self.image.complete_callables
                || !self
                    .source
                    .action_effect_contracts()
                    .contains_key(&def.symbol))
        {
            // HIR admission has proved construction and force requirements.
            // Strict images still verify each native constructor and force.
            self.add_island(
                origin,
                def.body,
                Some(def.symbol),
                &def.formals,
                &def.scheme.ty,
            );
        }
    }

    fn add_control_arm(&mut self, origin: Origin, body: ExprId, output: &Type) {
        if self.decls.len() >= MAX_NODES || &self.source.node(body).ty != output {
            return;
        }
        let Some(result) = scalar(output) else {
            return;
        };
        // The arm's own admitted lexical entry contains the pattern bindings.
        // It has no callable signature, arguments or substitution evidence.
        self.decls.push(Decl {
            origin,
            body,
            formals: Vec::new(),
            inputs: Vec::new(),
            result,
            variables: Vec::new(),
        });
    }

    fn add_island(
        &mut self,
        origin: Origin,
        body: ExprId,
        symbol: Option<SymbolId>,
        formals: &[SymbolId],
        declared: &'a Type,
    ) {
        if !crate::types::admissible_owned_type(declared) {
            return;
        }
        if self.image.generic_calls() {
            let Some((own, inherited)) = self.constructor_authority(origin, body) else {
                return;
            };
            if constructor_evidence::heads(declared).iter().any(|head| {
                !own.iter()
                    .chain(&inherited)
                    .any(|entry| entry.head == *head)
            }) {
                return;
            }
        }
        let Some(descriptor) = self.source.callable_descriptor(body) else {
            return;
        };
        if descriptor.shape_contract.is_some()
            && shape_call::shaped_declaration(
                self.source,
                origin,
                self.strict_action_claims || self.image.complete_callables,
            )
            .is_none()
            || self.decls.len() >= MAX_NODES
        {
            return;
        }
        // Reject a direct unsupported builtin before interning the signature
        // or allocating register scaffolding for a declined body.
        if let ExprKind::Call(Target::Builtin(op), _) = self.source.node(body).kind {
            let lexical = self.evidence_scopes.as_ref().map(|scopes| (scopes, body));
            let admitted = matches!(op, CoreOp::Apply | CoreOp::ApplyTuple)
                || op == CoreOp::TableFrom
                    && (self.strict_action_claims || self.image.complete_callables)
                    && super::super::kernel_call::tabular_transport::table_roundtrip_source(
                        ExecutionIr::from_prepared(self.source),
                        body,
                    )
                    .is_some()
                || op == CoreOp::Default
                    && self.image.generic_calls()
                    && (self.strict_action_claims || self.image.complete_callables)
                    && checked_optional_default(self.source, body).is_some()
                || self.image.generic_calls()
                    && ContextSite::supports(
                        op,
                        self.strict_action_claims || self.image.complete_callables,
                    )
                || self.image.generic_calls()
                    && MapSite::admit_with_witness(
                        self.source,
                        body,
                        self.strict_action_claims || self.image.complete_callables,
                    )
                    .is_some()
                || self.image.generic_calls()
                    && SortSite::admit(self.source, body, lexical).is_some()
                || (self.strict_action_claims || self.image.complete_callables)
                    && NominalStructureSite::supports(self.source, body)
                || (self.strict_action_claims || self.image.complete_callables)
                    && StructuralFoldSite::admit(self.source, body, |_| true).is_some()
                || (self.strict_action_claims || self.image.complete_callables)
                    && (PartialContextSite::admit(self.source, body).is_some()
                        || SequenceApplicativeSite::admit(self.source, body).is_some()
                        || DictionarySite::admit(self.source, body).is_some())
                || (self.strict_action_claims || self.image.complete_callables)
                    && WindowMapSite::admit(self.source, body).is_some()
                || self.image.generic_calls() && SeqBindSite::admit(self.source, body).is_some()
                || self.image.generic_calls()
                    && JoinSite::supports(
                        op,
                        self.strict_action_claims || self.image.complete_callables,
                    )
                    && JoinSite::admit(self.source, body).is_some()
                || self.image.generic_calls()
                    && FilterSite::admit(
                        self.source,
                        body,
                        self.strict_action_claims || self.image.complete_callables,
                    )
                    .is_some()
                || self.image.generic_calls()
                    && SequenceReductionSite::supports(
                        op,
                        self.strict_action_claims || self.image.complete_callables,
                    )
                    && SequenceReductionSite::admit(self.source, body).is_some()
                || (self.strict_action_claims || self.image.complete_callables)
                    && RecordUpdateSite::admit(self.source, body).is_some()
                || (self.strict_action_claims || self.image.complete_callables)
                    && (TableSelectSite::admit(self.source, body).is_some()
                        || GroupSummarySite::admit(self.source, body, Some(origin)).is_some()
                        || GroupSite::admit(self.source, body, Some(origin), lexical).is_some()
                        || WindowColumnSite::admit(self.source, body, Some(origin)).is_some()
                        || IterateSite::admit(self.source, body).is_some()
                        || DistinctBySite::admit(self.source, body, Some(origin), lexical)
                            .is_some())
                || (self.strict_action_claims || self.image.complete_callables)
                    && (TableReshapeSite::admit(self.source, body, Some(origin)).is_some()
                        || PairwiseSite::admit(self.source, body).is_some()
                        || CellMapSite::admit(self.source, body).is_some()
                        || MultiInputSite::admit(self.source, body).is_some()
                        || AxisReductionSite::admit(self.source, body).is_some()
                        || DerivedContractionSite::admit(self.source, body).is_some())
                || scalar_kernel(op)
                || (self.strict_action_claims || self.image.complete_callables)
                    && ScalarLiftSite::admit(self.source, body, |_| None).is_some()
                || StreamSite::can_stage(op)
                || QuerySite::can_stage(op, self.image.query_window_lane())
                || TraversalSite::supports(op)
                || (self.strict_action_claims || self.image.complete_callables)
                    && (ContextTraversalSite::admit(self.source, body).is_some()
                        || NumericalSite::admit(self.source, body).is_some())
                || SpectralSite::supports(op)
                || self
                    .image
                    .lifted_native_site(
                        ExecutionIr::from_prepared(self.source),
                        origin,
                        body,
                        body,
                        self.strict_action_claims || self.image.complete_callables,
                    )
                    .is_some()
                || super::super::SeededSite::admit(ExecutionIr::from_prepared(self.source), body)
                    .is_some()
                || self
                    .image
                    .post_operand_site(
                        ExecutionIr::from_prepared(self.source),
                        origin,
                        body,
                        self.strict_action_claims,
                        self.evidence_scopes.as_ref().map(|scopes| (scopes, body)),
                    )
                    .is_some();
            if !admitted {
                return;
            }
        }
        let Some((inputs, result, variables)) =
            island_signature(declared, formals.len(), self.image.generic_calls(), |ty| {
                self.whole_type(ty)
            })
        else {
            return;
        };
        let function = FunctionId(self.decls.len() as u32);
        if let Some(symbol) = symbol {
            self.symbols.insert(symbol, function);
        }
        self.bodies.insert(body, function);
        self.decls.push(Decl {
            origin,
            body,
            formals: formals.into(),
            inputs,
            result,
            variables,
        });
    }
}

#[cfg(test)]
mod island_retention_tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static BODY_EMISSIONS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn record_emission() {
        BODY_EMISSIONS.with(|count| count.set(count.get() + 1));
    }

    fn counted(
        run: impl FnOnce() -> Option<ExecutableModule>,
    ) -> (Option<ExecutableModule>, usize) {
        let before = BODY_EMISSIONS.with(Cell::get);
        let image = run();
        (image, BODY_EMISSIONS.with(Cell::get) - before)
    }

    fn compare(
        ir: ExecutionIr<'_>,
        claim: startup::StartupClaim,
    ) -> (Option<ExecutableModule>, usize, usize) {
        let (retained, retained_emissions) =
            counted(|| island_image_with_retention::<true>(ir, true, claim.clone()));
        let (original, original_emissions) =
            counted(|| island_image_with_retention::<false>(ir, true, claim));
        assert_eq!(
            retained, original,
            "retention must preserve the entire executable image"
        );
        (retained, retained_emissions, original_emissions)
    }

    #[test]
    fn complete_startup_images_keep_exact_provenance_and_emit_each_body_once() {
        for source in [
            include_str!("../../../../benchmarks/initium_ii/eager-fused-comparison.flx"),
            include_str!("../../../../benchmarks/initium_ii/eager-packed-expression.flx"),
            include_str!("../../../../benchmarks/initium_ii/eager-packed-contraction.flx"),
        ] {
            let syntax = crate::parser::parse(source).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let ir = prepared.execution_ir();
            let claim =
                startup::StartupClaim::ClosedData(startup::DataStartup::derive(ir).unwrap());
            let (image, retained, original) = compare(ir, claim);
            let image = image.unwrap();
            assert!(image.functions.len() >= 2);
            assert_eq!(retained, image.functions.len());
            assert_eq!(original, 2 * retained);
            verify::module_with_closed_data(ir, &image).unwrap();
        }
    }

    #[test]
    fn per_owner_capture_and_call_graphs_match_original_for_contextual_and_partial_images() {
        for source in [
            include_str!("../../../../tests/fixtures/captura-ii/injected.flx"),
            include_str!("../../../../tests/fixtures/streams/seeded/vm-staged.flx"),
            "make(s:z):z->~m[z] | applicative ~m := \\x -> @1 (+ s x)\nplain(s:z):z->z := \\x -> + s x\nunrelated(x:z):z := + x 1z\n",
            "a(x:z):z := + x 1z\nb(x:z):z := a (+ x 2z)\nc(x:z):z := * x 3z\n",
        ] {
            let syntax = crate::parser::parse(source).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let ir = prepared.execution_ir();
            let (image, retained, original) = compare(ir, startup::StartupClaim::Ordinary);
            assert!(
                retained <= original + 1,
                "a partial image can retry at most one body"
            );
            verify::module(ir, &image.unwrap()).unwrap();
        }
    }

    #[test]
    fn partial_callback_image_relocates_without_retrying_other_owners() {
        let source = "bad(x:z):z := +/ (@: &unrelated [x])\ncaller(x:z):z := bad x\nunrelated(x:z):z := + x 1z\n";
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let (image, retained, original) = compare(ir, startup::StartupClaim::Ordinary);
        let image = image.unwrap();
        assert_eq!(
            image.functions.len(),
            1,
            "only the unrelated scalar owner survives"
        );
        assert!(
            original > 2 * image.functions.len(),
            "the fixture must actually reject a candidate owner"
        );
        assert!(
            retained <= original + 1,
            "a partial image can retry at most one body"
        );
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn cumulative_literal_limit_uses_original_decline_without_publishing_tentative_bytecode() {
        let literal = "x".repeat(MAX_LITERAL_BYTES / 2 + 1);
        let source = format!("first := \"{literal}\"\nsecond := \"{literal}\"\n");
        let syntax = crate::parser::parse(&source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let (image, retained, original) =
            compare(prepared.execution_ir(), startup::StartupClaim::Ordinary);
        assert!(image.is_none());
        assert_eq!(retained, original + 1);
    }
}
