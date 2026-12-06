use super::*;

#[derive(Clone, Copy)]
enum StreamClaims<'a> {
    None,
    Local,
    Startup(startup::StreamStartup),
    ComposedLocalReturned(startup::ComposedLocalReturned<'a>),
}

/// Lexical plain-action roots without cross-image startup dependencies.
pub(in super::super) fn actions(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    actions_with_claims(ir, Vec::new(), false, None, StreamClaims::None, false)
}

/// The composed root shares already published values, not initializer code.
pub(in super::super) fn actions_with_imports(
    ir: ExecutionIr<'_>,
    imports: Vec<StartupImport>,
) -> Option<ExecutableModule> {
    actions_with_claims(ir, imports, false, None, StreamClaims::Local, false)
}

/// Explicit VM only; this lane cannot borrow an eager initializer image.
pub(in super::super) fn actions_with_formals(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    actions_with_claims(ir, Vec::new(), true, None, StreamClaims::Local, false)
}

/// Explicit VM only; the initial reducer cohort has no startup imports.
pub(in super::super) fn actions_with_seeded_choices(
    ir: ExecutionIr<'_>,
) -> Option<ExecutableModule> {
    actions_with_claims(ir, Vec::new(), false, None, StreamClaims::Local, true)
}

pub(in super::super) fn actions_with_imported_formals(
    ir: ExecutionIr<'_>,
    imports: Vec<StartupImport>,
    donors: &captura::ImportedDonors,
) -> Option<ExecutableModule> {
    actions_with_claims(ir, imports, true, Some(donors), StreamClaims::Local, false)
}

pub(in super::super) fn actions_with_stream_import(
    ir: ExecutionIr<'_>,
    imports: Vec<StartupImport>,
    stream: startup::StreamStartup,
) -> Option<ExecutableModule> {
    actions_with_claims(
        ir,
        imports,
        false,
        None,
        StreamClaims::Startup(stream),
        false,
    )
}

pub(in super::super) fn actions_with_composed_local_return(
    ir: ExecutionIr<'_>,
    imports: Vec<StartupImport>,
    proof: startup::ComposedLocalReturned<'_>,
) -> Option<ExecutableModule> {
    actions_with_claims(
        ir,
        imports,
        false,
        None,
        StreamClaims::ComposedLocalReturned(proof),
        false,
    )
}

fn actions_with_claims(
    ir: ExecutionIr<'_>,
    imports: Vec<StartupImport>,
    admit_formals: bool,
    donors: Option<&captura::ImportedDonors>,
    stream: StreamClaims<'_>,
    admit_seeded_choices: bool,
) -> Option<ExecutableModule> {
    let source = ir.program();
    let scope = source.entry?;
    PlainAction::admit(source, scope)?;
    if source.arena.len() > MAX_NODES
        || source.groups.len() > MAX_NODES
        || matches!(stream, StreamClaims::None)
            && source
                .early_callables()
                .is_some_and(|plan| !plan.positions.is_empty())
        || imports.is_empty()
            && source
                .groups
                .iter()
                .flatten()
                .any(|def| def.formals.is_empty())
    {
        return None;
    }
    let mut lower = Lower::new(source, true);
    lower.local_stream_aliases = matches!(stream, StreamClaims::Local | StreamClaims::Startup(_));
    match stream {
        StreamClaims::Local if imports.is_empty() => {
            lower.stream_formals =
                stream_site::formals::FormalSuppliers::derive(source, &lower.captura);
            lower.captured_streams =
                stream_site::captures::ScopedPlans::derive(source, &lower.captura);
        }
        StreamClaims::Startup(proof) => {
            if imports != [proof.import] {
                return None;
            }
            lower.stream_formals = stream_site::formals::FormalSuppliers::derive_with_stream(
                source,
                &lower.captura,
                proof,
            )?;
        }
        StreamClaims::ComposedLocalReturned(proof) => {
            lower.stream_formals =
                stream_site::formals::FormalSuppliers::derive_composed_local_return(
                    source,
                    &lower.captura,
                    proof,
                    &imports,
                )?;
        }
        _ => {}
    }
    lower.admit_seeded_choices = admit_seeded_choices;
    // Only the explicit VM and composed lanes request additional action
    // ownership. The legacy preview entry uses StreamClaims::None.
    lower.strict_action_claims = !matches!(stream, StreamClaims::None);
    if admit_formals {
        lower.formal_bindings = captura::FormalBindings::derive(source, &lower.captura, donors)?;
    }
    lower.call_evidence = call_evidence::CallEvidence::admit(
        source,
        !imports.is_empty(),
        lower.strict_action_claims,
    )?;
    lower.image.action_imports = imports;
    // Set the root mode before interning any action-bearing checked types.
    let root = FunctionId(0);
    lower.image.entry = Some(Entry::ClosedAction { scope, tail: root });
    lower.add_action_owner(scope)?;
    for (group, defs) in source.groups.iter().enumerate() {
        for (slot, def) in defs.iter().enumerate() {
            if def.formals.is_empty() {
                // Program admission checks every imported identity and
                // initialization order independently before exposing the root.
                continue;
            }
            let before = lower.decls.len();
            lower.add_definition(
                Origin::Named {
                    group: group as u32,
                    slot: slot as u32,
                },
                def,
            );
            if lower.decls.len() != before + 1
                || !lower
                    .call_evidence
                    .covers_contract(def, lower.strict_action_claims)
            {
                return None;
            }
        }
    }
    for (index, node) in source.arena.iter().enumerate() {
        let id = ExprId(index);
        match &node.kind {
            ExprKind::Closure { formals, body } => {
                let before = lower.decls.len();
                lower.add_island(Origin::Anonymous(id), *body, None, formals, &node.ty);
                if lower.decls.len() != before + 1 {
                    return None;
                }
            }
            ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } => {
                if matches!(
                    node.kind,
                    ExprKind::Block {
                        suspended: true,
                        ..
                    }
                ) && id != scope
                {
                    lower.add_action_owner(id)?;
                }
                for (step, item) in steps.iter().enumerate() {
                    if let Step::Define(def) = item {
                        if def.formals.is_empty() {
                            continue;
                        }
                        let before = lower.decls.len();
                        lower.add_definition(
                            Origin::Scoped {
                                scope: id,
                                step: step as u32,
                            },
                            def,
                        );
                        if lower.decls.len() != before + 1
                            || !lower
                                .call_evidence
                                .covers_contract(def, lower.strict_action_claims)
                        {
                            return None;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let mut graph = seeded_graph::SeededGraph::new(lower.decls.len());
    for index in 0..lower.decls.len() {
        let first_site = lower.image.sites.len();
        let function = lower.emit_body(index)?;
        for site in &lower.image.sites[first_site..] {
            graph.observe(index, site.callee);
        }
        lower.image.functions.push(function);
    }
    if graph.unsafe_dynamic_action_image()
        || !lower.image.action_imports.is_empty() && graph.has_legacy_demand()
        || lower.image.sites.iter().any(|site| {
            matches!(
                site.callee,
                Callee::Context(ContextSite { callback: Some(target), .. })
                    | Callee::Stream(StreamSite { stored: true, callback: Some(target), .. })
                    if lower.image.capture_heads(target).next().is_some()
            )
        })
    {
        return None;
    }
    (lower.image.factory_forces, lower.image.dynamic_forces) =
        super::super::action::action_force_ownership(source, &lower.image, &lower.captura).ok()?;
    Some(lower.finish())
}

impl Lower<'_> {
    fn add_action_owner(&mut self, scope: ExprId) -> Option<()> {
        let action = PlainAction::admit(self.source, scope)?;
        let result = scalar(action.payload).or_else(|| self.whole_type(action.payload))?;
        if self.decls.len() == MAX_NODES {
            return None;
        }
        let function = FunctionId(self.decls.len() as u32);
        self.actions.insert(scope, function);
        self.decls.push(Decl {
            origin: Origin::ActionBody { scope },
            body: scope,
            formals: Vec::new(),
            inputs: Vec::new(),
            result,
            variables: Vec::new(),
        });
        Some(())
    }

    pub(super) fn emit_action_body(
        &mut self,
        owner: ExprId,
        result: Ty,
        registers: &mut Vec<Ty>,
    ) -> Option<Reg> {
        let action = PlainAction::admit(self.source, owner)?;
        self.emit(
            owner,
            Instruction::Action(ActionInstruction::Body(action.layout)),
        )?;
        let locals = HashMap::new();
        self.emit_steps(owner, action.steps, action.layout, &locals, registers, 0)?;
        if let Some(tail) = action.tail {
            self.expr(tail, &locals, registers, 0, None)
        } else {
            let dest = Reg(u16::try_from(registers.len()).ok()?);
            registers.push(result);
            self.emit(owner, Instruction::Construct(Construct::EmptyBlock(dest)))?;
            Some(dest)
        }
    }
}
