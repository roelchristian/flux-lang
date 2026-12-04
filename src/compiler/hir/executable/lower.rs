use super::*;
use crate::{
    hir::{ExprKind, HirProgram, Target},
    resolve::SymbolId,
    types::Type,
};
use std::collections::HashMap;

mod actio;
mod constructio;
mod exceptio;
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
    captura: captura::CapturaBindings,
    local_stream_aliases: bool,
    stream_formals: stream_site::formals::FormalSuppliers,
    captured_streams: stream_site::captures::ScopedPlans,
    formal_bindings: captura::FormalBindings,
    admit_seeded_choices: bool,
    call_evidence: call_evidence::CallEvidence,
    bodies: HashMap<ExprId, FunctionId>,
    actions: HashMap<ExprId, FunctionId>,
}

pub(super) fn module(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    let source = ir.program();
    if source.arena.len() > MAX_NODES
        || source.groups.len() > MAX_NODES
        || source
            .early_callables()
            .is_some_and(|early| !early.positions.is_empty())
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
    Some(lower.image)
}

impl<'a> Lower<'a> {
    fn new(source: &'a HirProgram, islands: bool) -> Self {
        Self {
            source,
            image: ExecutableModule {
                code: Vec::new(),
                functions: Vec::new(),
                groups: Vec::new(),
                islands,
                startup_claim: startup::StartupClaim::Ordinary,
                action_imports: Vec::new(),
                factory_forces: Vec::new(),
                globals: Vec::new(),
                entry: None,
                constants: Vec::new(),
                sites: Vec::new(),
                types: SCALARS,
                callable_types: Vec::new(),
                whole_types: Vec::new(),
                sources: source
                    .arena
                    .iter()
                    .map(|node| Source {
                        syntax: node.source_id,
                        span: node.span,
                    })
                    .collect(),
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
            captura: captura::CapturaBindings::new(source, islands),
            local_stream_aliases: false,
            stream_formals: Default::default(),
            captured_streams: Default::default(),
            formal_bindings: captura::FormalBindings::default(),
            admit_seeded_choices: false,
            call_evidence: Default::default(),
            bodies: HashMap::new(),
            actions: HashMap::new(),
        }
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
        self.active_owner = self
            .image
            .islands
            .then(|| (origin, body, variables.clone()));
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
        if registers[usize::from(last.0)] != result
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
        })
    }
    fn ty(&mut self, ty: &'a Type) -> Option<Ty> {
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
        if let Some((_, _, variables)) = &self.active_owner {
            if let Type::Var(id) = ty {
                return variables.contains(id).then_some(Ty::Variable(*id));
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
        if !(self.image.admits_whole_type(ty)
            || initializer && self.image.startup_claim.register_type(ty))
        {
            return None;
        }
        if let Some(id) = self.whole_types.get(ty) {
            return Some(*id);
        }
        if self.image.whole_types.len() == MAX_WHOLE_TYPES {
            return None;
        }
        let id = Ty::Whole(self.image.whole_types.len() as u16);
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
                    self.ty(result)?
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
        let initializer = self.active_owner.as_ref().and_then(|(owner, _, _)| {
            matches!(owner, Origin::Initializer { .. }).then_some(*owner)
        });
        if initializer.is_some_and(|owner| {
            !startup::may_evaluate(
                ExecutionIr::from_prepared(self.source),
                owner,
                id,
                &self.image.startup_claim,
            )
        }) {
            return None;
        }
        let ty = self.ty(&node.ty)?;
        if ty == Ty::Never && !matches!(node.kind, ExprKind::Raise { .. }) {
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
            ExprKind::Reference(Target::Symbol(symbol)) if self.image.islands => {
                self.source.lexical_slots()?.binding(*symbol)?;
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
            } if initializer.is_some() => {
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
                    || !action_force_type(self.source, id, *operand)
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
                self.emit_aggregate(id, dest, locals, registers, depth)?;
            }
            ExprKind::Call(Target::Constructor(_), _) if self.image.islands => {
                self.emit_variant(id, dest, locals, registers, depth)?;
            }
            ExprKind::Tuple(items) if self.image.islands => {
                let Type::Tuple(types) = &node.ty else {
                    return None;
                };
                if !structural_type(&node.ty) || items.len() != types.len() {
                    return None;
                }
                self.emit(
                    id,
                    Instruction::BeginTuple {
                        width: items.len() as u8,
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
                let field_slot =
                    structural_projection(&self.source.node(child).ty, field, &node.ty)?;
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
                    && (!self.image.general_actions()
                        || self.active_owner.as_ref().is_some_and(|(origin, body, _)| {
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
            ExprKind::Call(target, args) => {
                let native_lift = if node.lift_mode.is_some_and(|mode| mode != LiftMode::Scalar) {
                    let ir = ExecutionIr::from_prepared(self.source);
                    if let Some(owner) = initializer {
                        Some(startup::initializer_kernel(
                            ir,
                            owner,
                            id,
                            &self.image.startup_claim,
                        )?)
                    } else {
                        let (owner, root, _) = self.active_owner.as_ref()?;
                        Some(self.image.lifted_native_site(ir, *owner, *root, id)?)
                    }
                } else {
                    None
                };
                let callee = match target {
                    Target::Builtin(op)
                        if scalar_kernel(*op)
                            && scalar(&node.ty).is_some()
                            && args
                                .iter()
                                .all(|arg| scalar(&self.source.node(*arg).ty).is_some()) =>
                    {
                        Callee::Scalar(*op)
                    }
                    Target::Builtin(_) if initializer.is_some() => {
                        Callee::Native(startup::initializer_kernel(
                            ExecutionIr::from_prepared(self.source),
                            initializer?,
                            id,
                            &self.image.startup_claim,
                        )?)
                    }
                    Target::Builtin(CoreOp::ApplyTuple) if self.image.islands => {
                        Callee::StagedTuple(TuplePlan::admit(
                            self.source,
                            id,
                            &self.captura,
                            |flow, output, saturated| {
                                let function = *self.bodies.get(&flow.body)?;
                                let decl = &self.decls[function.0 as usize];
                                (decl.variables.is_empty()
                                    && decl.formals.len() == usize::from(flow.arity)
                                    && (!saturated || &self.source.node(flow.body).ty == output))
                                    .then_some(function)
                            },
                        )?)
                    }
                    Target::Builtin(CoreOp::Apply) if self.image.islands => {
                        let [callee, operand] = args.as_slice() else {
                            return None;
                        };
                        let Type::Fun(input, output) = &self.source.node(*callee).ty else {
                            return None;
                        };
                        if **input != self.source.node(*operand).ty || **output != node.ty {
                            return None;
                        }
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
                            Callee::CapturedChoice([first, target(second)?])
                        } else {
                            Callee::CapturedIndirect {
                                function: first.function,
                                bound: first.bound,
                            }
                        }
                    }
                    Target::Builtin(CoreOp::Fold | CoreOp::Scan) if self.image.islands => {
                        let site = super::super::SeededSite::admit(
                            ExecutionIr::from_prepared(self.source),
                            id,
                        )?;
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
                        Callee::Seeded(self.captura.seeded_plan(
                            self.source,
                            site,
                            self.admit_seeded_choices,
                            target,
                        )?)
                    }
                    Target::Builtin(op)
                        if self.image.general_actions() && ContextSite::supports(*op) =>
                    {
                        Callee::Context(ContextSite::admit(
                            self.source,
                            id,
                            &self.captura,
                            |body| {
                                let function = *self.bodies.get(&body)?;
                                let decl = self.decls.get(function.0 as usize)?;
                                (decl.formals.len() == 1 && decl.variables.is_empty())
                                    .then_some(function)
                            },
                        )?)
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
                        } else if let Some(site) =
                            SpectralSite::admit(self.source, id, &self.captura, owner)
                        {
                            Callee::Spectral(site)
                        } else {
                            Callee::Native(
                                self.image
                                    .post_operand_site(
                                        ExecutionIr::from_prepared(self.source),
                                        self.active_owner.as_ref()?.0,
                                        id,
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
                        let shape = self
                            .image
                            .islands
                            .then(|| ShapeSite::admit(self.source, id, decl.origin, target))
                            .flatten();
                        if args.len() > decl.formals.len()
                            || args.is_empty()
                            || self.image.islands && !decl.variables.is_empty()
                            || shape.is_none() && self.source.shape_contracts(*symbol).is_some()
                        {
                            return None;
                        }
                        let signature = self.signature(target)?;
                        if node
                            .callee_type
                            .as_ref()
                            .is_some_and(|checked| checked != signature)
                        {
                            return None;
                        }
                        let mut result = signature;
                        for arg in args {
                            let Type::Fun(input, next) = result else {
                                return None;
                            };
                            if **input != self.source.node(*arg).ty {
                                return None;
                            }
                            result = next;
                        }
                        if *result != node.ty {
                            return None;
                        }
                        shape.map_or(Callee::Direct(target), Callee::Shaped)
                    }
                    _ => return None,
                };
                let operands = OperandWindow::new(registers.len(), args.len())?;
                for arg in args {
                    registers.push(self.ty(&self.source.node(*arg).ty)?);
                }
                let site = CallId(self.image.sites.len() as u32);
                self.image.sites.push(CallSite {
                    callee,
                    operands,
                    lift: node.lift_mode,
                    evidence: node.evidence.clone(),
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
                        args.len() == decl.formals.len() && decl.result == ty
                    }
                    Callee::StagedTuple(plan) => plan.final_target().is_some(),
                    Callee::WithEvidence(site) => self.decls[site.function.0 as usize].result == ty,
                    Callee::Indirect => matches!(ty, Ty::Scalar(_)),
                    _ => false,
                };
                let resume = transfers.then(|| Pc(self.pc().0 + 2)); // after Call and Finish
                self.emit(id, Instruction::Call { dest, site, resume })?;
            }
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                // The bounded inline scratch can skip unselected register
                // gaps without a tracked allocation. Only the authored tail,
                // reached after every local store, gets one two-way choice.
                if self.root_locals_frame
                    && (depth != 0 || self.root_tail != Some(id) || branches.len() != 1)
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
            _ => return None,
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
    for (i, reject) in rejected.iter_mut().enumerate() {
        if lower.emit_body(i).is_some() {
            if lower
                .image
                .code
                .iter()
                .any(|loc| matches!(loc.op, Instruction::Capture(Capture::Pure { .. })))
            {
                scoped_pure.push(i);
            }
            for site in &lower.image.sites {
                graph.observe(i, site.callee);
            }
        } else {
            *reject = true;
            queue.push(i);
        }
        lower.image.code.clear();
        lower.image.constants.clear();
        lower.image.sites.clear();
        lower.literal_bytes = 0;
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
        let function = lower.emit_body(i)?;
        lower.image.functions.push(function);
    }
    Some(lower.image)
}

impl<'a> Lower<'a> {
    fn add_initializer(&mut self, origin: Origin, def: &'a Definition) -> Option<()> {
        if self.decls.len() >= MAX_NODES
            || !def.scheme.vars.is_empty()
            || !def.scheme.constraints.is_empty()
            || !def.scheme.row_lacks.is_empty()
            || def.scheme.ty != self.source.node(def.body).ty
            || !startup::may_evaluate(
                ExecutionIr::from_prepared(self.source),
                origin,
                def.body,
                &self.image.startup_claim,
            )
        {
            return None;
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
        if def
            .scheme
            .constraints
            .iter()
            .all(|witness| witness.class == crate::types::Class::Applicative)
            && def.scheme.row_lacks.is_empty()
            && !self
                .source
                .action_effect_contracts()
                .contains_key(&def.symbol)
        {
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
        let Some(descriptor) = self.source.callable_descriptor(body) else {
            return;
        };
        if descriptor.shape_contract.is_some()
            && shape_call::shaped_declaration(self.source, origin).is_none()
            || self.decls.len() >= MAX_NODES
        {
            return;
        }
        // Reject a direct unsupported builtin before interning the signature
        // or allocating register scaffolding for a declined body.
        if let ExprKind::Call(Target::Builtin(op), _) = self.source.node(body).kind {
            let admitted = matches!(op, CoreOp::Apply | CoreOp::ApplyTuple)
                || self.image.general_actions() && ContextSite::supports(op)
                || scalar_kernel(op)
                || StreamSite::can_stage(op)
                || QuerySite::can_stage(op, self.image.query_window_lane())
                || TraversalSite::supports(op)
                || SpectralSite::supports(op)
                || ready_packed::body(self.source, origin, body)
                || super::super::SeededSite::admit(ExecutionIr::from_prepared(self.source), body)
                    .is_some()
                || self
                    .image
                    .post_operand_site(ExecutionIr::from_prepared(self.source), origin, body)
                    .is_some();
            if !admitted {
                return;
            }
        }
        let Some((inputs, result, variables)) =
            island_signature(declared, formals.len(), |ty| self.whole_type(ty))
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
