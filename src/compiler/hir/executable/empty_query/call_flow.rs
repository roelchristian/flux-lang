//! Exact named query returns and their checked formal suppliers.
use super::*;

mod run;

#[derive(Clone, Copy)]
struct PlanFormal {
    symbol: SymbolId,
    slot: usize,
}

struct Candidate<'a> {
    definition: &'a Definition,
    formal: Option<PlanFormal>,
    terminal: Option<run::Terminal>,
    returns_query: bool,
    calls: Vec<ExprId>,
    plan_arguments: Vec<ExprId>,
    returns_table: bool,
}

pub(super) struct FormalProof {
    pub(super) plan: EmptyQueryPlan,
    run: Option<RunProof>,
}

impl FormalProof {
    pub(super) fn materialized_kind(&self) -> Option<TableValueKind> {
        self.run.as_ref().map(|run| run.kind)
    }
}

struct RunProof {
    kind: TableValueKind,
    suppliers: Vec<run::RunSupply>,
}

#[derive(Default)]
pub(super) struct PlanCalls<'a> {
    candidates: HashMap<SymbolId, Candidate<'a>>,
    call_owners: HashMap<ExprId, SymbolId>,
    formal_owners: HashMap<SymbolId, (SymbolId, &'a Type)>,
    returns: HashMap<ExprId, ExprId>,
    tails: HashMap<ExprId, ExprId>,
    supplies: HashMap<ExprId, ExprId>,
    run_sites: HashMap<ExprId, re_source::TerminalSite>,
    run_uses: HashMap<(ExprId, ExprId), ExprId>,
    table_returns: HashMap<ExprId, ExprId>,
    table_paths: HashMap<ExprId, (ExprId, TableValueKind)>,
}

impl<'a> PlanCalls<'a> {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&'a Definition],
    ) -> Self {
        let Some(slots) = source.lexical_slots() else {
            return Self::default();
        };
        let methods: HashSet<_> = source.contextual_methods.values().copied().collect();
        let root_bodies: HashSet<_> = source.groups.iter().flatten().map(|def| def.body).collect();
        let mut uses = HashMap::<SymbolId, Vec<ExprId>>::new();
        for (index, node) in source.arena.iter().enumerate() {
            if let ExprKind::Load(symbol)
            | ExprKind::Reference(Target::Symbol(symbol))
            | ExprKind::Call(Target::Symbol(symbol), _) = node.kind
            {
                uses.entry(symbol).or_default().push(ExprId(index));
            }
        }
        let mut flow = Self::default();
        for &definition in definitions {
            let symbol = definition.symbol;
            let Some(descriptor) = source.callable_descriptor(definition.body) else {
                continue;
            };
            if definition.formals.is_empty()
                || !definition.scheme.constraints.is_empty()
                || !definition.scheme.row_lacks.is_empty()
                || bindings.callable_body(symbol) != Some(definition.body)
                || descriptor.body != definition.body
                || descriptor.formals.as_ref() != definition.formals.as_slice()
                || descriptor.declared != definition.scheme.ty
                || descriptor.open_rows
                || descriptor.shape_contract.is_some()
                || methods.contains(&symbol)
                || source.action_effect_contracts().contains_key(&symbol)
            {
                continue;
            }
            let query_slot = |slot| {
                formal_argument_types(&definition.scheme.ty, definition.formals.len())
                    .nth(slot)
                    .is_some_and(fixed_query)
            };
            let exact_slot = |symbol, slot| {
                slots.binding(symbol).is_some_and(|binding| {
                    Some(binding.layout) == slots.entry(definition.body) && binding.index == slot
                })
            };
            let (formal, terminal) = match *definition.formals.as_slice() {
                [plan] if query_slot(0) => {
                    if !exact_slot(plan, 0) {
                        continue;
                    }
                    let terminal = root_bodies
                        .contains(&definition.body)
                        .then(|| run::Terminal::at(source, bindings, &uses, definition, plan, None))
                        .flatten();
                    (
                        Some(PlanFormal {
                            symbol: plan,
                            slot: 0,
                        }),
                        terminal,
                    )
                }
                [operator, plan]
                    if root_bodies.contains(&definition.body)
                        && query_slot(1)
                        && exact_slot(operator, 0)
                        && exact_slot(plan, 1) =>
                {
                    let terminal = run::Terminal::at(
                        source,
                        bindings,
                        &uses,
                        definition,
                        plan,
                        Some(operator),
                    );
                    (
                        terminal.as_ref().map(|_| PlanFormal {
                            symbol: plan,
                            slot: 1,
                        }),
                        terminal,
                    )
                }
                _ => (None, None),
            };
            let Some(result) =
                native_prefix::remaining_type(&definition.scheme.ty, definition.formals.len())
            else {
                continue;
            };
            let body_type = &source.node(definition.body).ty;
            let returns_query = fixed_query(result)
                && equivalent_type(result, body_type)
                && equivalent_type(body_type, result);
            if returns_query || formal.is_some() {
                flow.candidates.insert(
                    symbol,
                    Candidate {
                        definition,
                        formal,
                        terminal,
                        returns_query,
                        calls: Vec::new(),
                        plan_arguments: Vec::new(),
                        returns_table: false,
                    },
                );
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            match &node.kind {
                ExprKind::Load(symbol)
                | ExprKind::Reference(Target::Symbol(symbol) | Target::NominalContext(_, symbol))
                | ExprKind::Call(Target::NominalContext(_, symbol), _) => {
                    flow.candidates.remove(symbol);
                }
                ExprKind::Call(Target::Symbol(symbol), args) => {
                    let Some(candidate) = flow.candidates.get_mut(symbol) else {
                        continue;
                    };
                    let definition = candidate.definition;
                    let recursive = std::iter::successors(Some(index), |&id| scopes.parents[id])
                        .any(|id| id == definition.body.0);
                    let exact = !recursive
                        && args.len() == definition.formals.len()
                        && table_operand::checked_arguments_with(
                            source,
                            origin,
                            &definition.scheme.ty,
                            args,
                            |formal, argument| {
                                if candidate.formal.is_some() {
                                    fixed_query(formal) && fixed_query(&source.node(argument).ty)
                                        || candidate.terminal.is_some()
                                            && matches!(formal, Type::Fun(..))
                                } else {
                                    scopes
                                        .witnessed_native_operand(origin, &source.node(argument).ty)
                                }
                            },
                        );
                    if exact {
                        candidate.calls.push(origin);
                        if let Some(formal) = candidate.formal {
                            candidate.plan_arguments.push(args[formal.slot]);
                        }
                    } else {
                        flow.candidates.remove(symbol);
                    }
                }
                _ => {}
            }
        }
        for (&symbol, candidate) in &mut flow.candidates {
            if candidate.calls.is_empty() {
                continue;
            }
            if let Some(formal) = candidate.formal {
                let definition = candidate.definition;
                let ty = formal_argument_types(&definition.scheme.ty, definition.formals.len())
                    .nth(formal.slot)
                    .expect("checked query formal");
                flow.formal_owners.insert(formal.symbol, (symbol, ty));
                flow.call_owners
                    .extend(candidate.calls.iter().map(|&origin| (origin, symbol)));
                candidate.returns_table = candidate
                    .terminal
                    .as_ref()
                    .is_some_and(run::Terminal::returns_table)
                    && candidate.calls.iter().all(|&call| {
                        let node = source.node(call);
                        matches!(node.ty, Type::Table(_))
                            && node.ty.find_map(Type::variable_id).is_some()
                            && node.table_schema == source.instance_schema(&node.ty)
                    });
            }
            if candidate.returns_query {
                Self::record_return(source, &mut flow.returns, &mut flow.tails, candidate);
            }
        }
        flow
    }

    fn record_return(
        source: &HirProgram,
        returns: &mut HashMap<ExprId, ExprId>,
        tails: &mut HashMap<ExprId, ExprId>,
        candidate: &Candidate<'_>,
    ) {
        if candidate.calls.is_empty() {
            return;
        }
        let body = candidate.definition.body;
        returns.extend(candidate.calls.iter().map(|&origin| (origin, body)));
        let mut origin = body;
        while let ExprKind::Block {
            tail: Some(tail),
            suspended: false,
            ..
        } = source.node(origin).kind
        {
            if !equivalent_type(&source.node(origin).ty, &source.node(tail).ty) {
                break;
            }
            tails.insert(origin, tail);
            origin = tail;
        }
    }

    pub(super) fn formal_load(&self, source: &HirProgram, origin: ExprId) -> Option<SymbolId> {
        let node = source.node(origin);
        let ExprKind::Load(symbol) = node.kind else {
            return None;
        };
        let &(owner, expected) = self.formal_owners.get(&symbol)?;
        equivalent_type(expected, &node.ty).then_some(owner)
    }

    pub(super) fn call_owner(&self, origin: ExprId) -> Option<SymbolId> {
        self.call_owners.get(&origin).copied()
    }

    pub(super) fn named_table_supplier(&self, origin: ExprId) -> Option<SymbolId> {
        let owner = self.call_owner(origin)?;
        self.candidates[&owner].returns_table.then_some(owner)
    }

    pub(super) fn formal_arguments(&self, owner: SymbolId) -> &[ExprId] {
        &self.candidates[&owner].plan_arguments
    }

    pub(super) fn prove_formal(
        &self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        owner: SymbolId,
        proved: &HashMap<ExprId, EmptyQueryPlan>,
    ) -> Option<FormalProof> {
        let candidate = &self.candidates[&owner];
        let (first, more) = candidate.plan_arguments.split_first()?;
        let plan = *proved.get(first)?;
        if more.iter().any(|origin| proved.get(origin) != Some(&plan)) {
            return None;
        }
        let run = candidate.terminal.as_ref().and_then(|terminal| {
            let kind = plan.output_class.table_kind()?;
            terminal
                .admits_output(source, bindings, kind)
                .then_some(())?;
            Some(RunProof {
                kind,
                suppliers: terminal.suppliers(source, bindings, &candidate.calls)?,
            })
        });
        (candidate.formal?.slot == 0 || run.is_some()).then_some(FormalProof { plan, run })
    }

    pub(super) fn record_formals(&mut self, proved: HashMap<SymbolId, FormalProof>) {
        for (owner, proof) in proved {
            let candidate = &self.candidates[&owner];
            self.supplies.extend(
                candidate
                    .calls
                    .iter()
                    .copied()
                    .zip(candidate.plan_arguments.iter().copied()),
            );
            let (Some(terminal), Some(run)) = (&candidate.terminal, proof.run) else {
                continue;
            };
            if let Some(first) = run.suppliers.first() {
                self.run_sites.insert(
                    terminal.origin,
                    re_source::TerminalSite {
                        operation: CoreOp::QueryMaterialize,
                        operand: terminal.operand,
                        reference: Some(first.reference),
                    },
                );
            }
            self.run_uses.extend(
                run.suppliers
                    .into_iter()
                    .map(|run| ((run.call, run.actual), run.reference)),
            );
            self.table_paths.extend(
                terminal
                    .table_path
                    .iter()
                    .copied()
                    .map(|origin| (origin, (terminal.origin, run.kind))),
            );
            if candidate.returns_table {
                self.table_returns.extend(
                    candidate
                        .calls
                        .iter()
                        .map(|&call| (call, candidate.definition.body)),
                );
            }
        }
    }

    pub(super) fn value_edge(&self, origin: ExprId) -> Option<ExprId> {
        self.returns
            .get(&origin)
            .or_else(|| self.tails.get(&origin))
            .copied()
    }

    pub(super) fn return_body(&self, origin: ExprId) -> Option<ExprId> {
        self.returns.get(&origin).copied()
    }

    pub(super) fn tail_value(&self, origin: ExprId) -> Option<ExprId> {
        self.tails.get(&origin).copied()
    }

    pub(super) fn supply(&self, origin: ExprId) -> Option<ExprId> {
        self.supplies.get(&origin).copied()
    }

    pub(super) fn run_site(&self, origin: ExprId) -> Option<re_source::TerminalSite> {
        self.run_sites.get(&origin).copied()
    }

    pub(super) fn run_references(&self) -> impl Iterator<Item = ExprId> + '_ {
        self.run_uses.values().copied()
    }

    pub(super) fn exact_run_use(&self, call: ExprId, actual: ExprId, reference: ExprId) -> bool {
        self.run_uses.get(&(call, actual)) == Some(&reference)
    }

    pub(super) fn owns_table_path(
        &self,
        origin: ExprId,
        tables: &HashMap<ExprId, TableValueKind>,
    ) -> bool {
        self.table_paths
            .get(&origin)
            .is_some_and(|&(terminal, kind)| tables.get(&terminal) == Some(&kind))
    }

    pub(super) fn table_paths(
        &self,
    ) -> impl Iterator<Item = (ExprId, ExprId, TableValueKind)> + '_ {
        self.table_paths
            .iter()
            .map(|(&origin, &(terminal, kind))| (origin, terminal, kind))
    }

    pub(super) fn table_returns(&self) -> impl Iterator<Item = (ExprId, ExprId)> + '_ {
        self.table_returns.iter().map(|(&call, &body)| (call, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/consummatio/symbolic-query-named-flow.flx"
    ));

    #[test]
    fn named_run_re_source_rechecks_the_materialized_anchor() {
        let syntax = crate::parser::parse(
            r#"<< df
<< query
make(unit:()):#.{id:z,hole:?~a} := #[.{id := 1z, hole := ?0}]
relay(run:query[.{id:z,hole:?~a}] -> #.{id:z,hole:?~a}, plan:query[.{id:z,hole:?~a}]):#.{id:z,hole:?~a} :=
    input := plan
    execute := run
    result := @ execute input
    result
!^ =>
    original := query.from (make ())
    rows := relay &query.run original
    renewed := @ &query.from rows
    ! print (df.schema (query.run renewed))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified named re-source");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let (slot, reference) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(slot, site)| match site.empty_query_application? {
                EmptyQueryApplication::Source {
                    reference,
                    anchor: QueryPlanAnchor::MaterializedTable(TableValueKind::AbsentOptionals),
                } => Some((slot, reference)),
                _ => None,
            })
            .unwrap();
        for anchor in [
            QueryPlanAnchor::Table(TableValueKind::AbsentOptionals),
            QueryPlanAnchor::MaterializedTable(TableValueKind::Empty),
        ] {
            image.sites[slot].empty_query_application =
                Some(EmptyQueryApplication::Source { reference, anchor });
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
    }

    #[test]
    fn named_run_return_rechecks_the_exact_terminal_and_table_class() {
        let syntax = crate::parser::parse(
            r#"<< df
<< query
make(unit:()):#.{id:z,hole:?~a} := #[.{id := 1z, hole := ?0}]
materialize(plan:query[.{id:z,hole:?~a}]):#.{id:z,hole:?~a} := @ &query.run plan
!^ =>
    raw := query.from (make ())
    ! print (df.schema (materialize raw))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified Run return");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let (slot, body) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(slot, site)| match site.symbolic_query_return? {
                EmptyQueryReturn::Table {
                    body,
                    kind: TableValueKind::AbsentOptionals,
                } => Some((slot, body)),
                _ => None,
            })
            .unwrap();
        for forged in [
            EmptyQueryReturn::Table {
                body,
                kind: TableValueKind::Empty,
            },
            EmptyQueryReturn::Table {
                body: ir.program().entry.unwrap(),
                kind: TableValueKind::AbsentOptionals,
            },
        ] {
            image.sites[slot].symbolic_query_return = Some(forged);
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
    }

    #[test]
    fn returned_query_plan_requires_the_exact_named_body_and_source() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified direct plan flow");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let returns: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, site)| match site.symbolic_query_return? {
                EmptyQueryReturn::Plan { body, plan } => Some((index, body, plan)),
                EmptyQueryReturn::Table { .. } => None,
            })
            .collect();
        let &[(factory_slot, factory, plan), (_, relay, relay_plan)] = returns.as_slice() else {
            panic!("expected verified factory and relay returns");
        };
        assert_ne!(factory, relay);
        assert_eq!(plan, relay_plan);
        for forged in [
            EmptyQueryReturn::Plan { body: relay, plan },
            EmptyQueryReturn::Plan {
                body: factory,
                plan: EmptyQueryPlan {
                    source: factory,
                    ..plan
                },
            },
        ] {
            image.sites[factory_slot].symbolic_query_return = Some(forged);
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
    }

    #[test]
    fn direct_query_formals_require_agreeing_suppliers_and_no_callable_escape() {
        for replacement in [
            "alternate := query.limit 2n (query.filter &keep (query.from (make ())))\n    ! print (work prepared, work alternate)",
            "saved := &work\n    ! print (@ saved prepared, work forwarded)",
        ] {
            let source = SOURCE.replace("! print (work prepared, work forwarded)", replacement);
            let syntax = crate::parser::parse(&source).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            assert!(
                ExecutableModule::admit_strict_actions(prepared.execution_ir())
                    .unwrap()
                    .is_none()
            );
        }
    }
}
