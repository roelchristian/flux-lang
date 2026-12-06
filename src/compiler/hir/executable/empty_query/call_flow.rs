//! Exact named return edges and independently supplied unary query formals.
use super::*;

struct Candidate<'a> {
    definition: &'a Definition,
    formal: Option<SymbolId>,
    returns_query: bool,
    calls: Vec<ExprId>,
}

#[derive(Default)]
pub(super) struct PlanCalls<'a> {
    candidates: HashMap<SymbolId, Candidate<'a>>,
    returns: HashMap<ExprId, ExprId>,
    tails: HashMap<ExprId, ExprId>,
    supplies: HashMap<ExprId, ExprId>,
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
            let formal = match (definition.formals.as_slice(), &definition.scheme.ty) {
                ([formal], Type::Fun(input, _)) if fixed_query(input) => {
                    let Some(binding) = slots.binding(*formal) else {
                        continue;
                    };
                    if Some(binding.layout) != slots.entry(definition.body) || binding.index != 0 {
                        continue;
                    }
                    Some(*formal)
                }
                _ => None,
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
                        returns_query,
                        calls: Vec::new(),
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
                                } else {
                                    scopes
                                        .witnessed_native_operand(origin, &source.node(argument).ty)
                                }
                            },
                        );
                    if exact {
                        candidate.calls.push(origin);
                    } else {
                        flow.candidates.remove(symbol);
                    }
                }
                _ => {}
            }
        }
        for candidate in flow.candidates.values() {
            if candidate.returns_query && candidate.formal.is_none() {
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

    pub(super) fn admit_formals(
        &mut self,
        source: &HirProgram,
        proved: &mut HashMap<ExprId, EmptyQueryPlan>,
    ) -> bool {
        let mut formals = HashMap::new();
        for candidate in self.candidates.values() {
            let Some(formal) = candidate.formal else {
                continue;
            };
            let argument = |origin| match &source.node(origin).kind {
                ExprKind::Call(Target::Symbol(_), args) => args[0],
                _ => unreachable!("checked direct supply"),
            };
            let Some(plan) = candidate
                .calls
                .first()
                .and_then(|&call| proved.get(&argument(call)))
                .copied()
            else {
                continue;
            };
            if candidate
                .calls
                .iter()
                .any(|&call| proved.get(&argument(call)) != Some(&plan))
            {
                continue;
            }
            let Type::Fun(input, _) = &candidate.definition.scheme.ty else {
                unreachable!("checked unary signature");
            };
            formals.insert(formal, (input.as_ref(), plan));
            self.supplies
                .extend(candidate.calls.iter().map(|&call| (call, argument(call))));
            if candidate.returns_query {
                Self::record_return(source, &mut self.returns, &mut self.tails, candidate);
            }
        }
        if formals.is_empty() {
            return false;
        }
        for (index, node) in source.arena.iter().enumerate() {
            if let ExprKind::Load(symbol) = node.kind {
                if let Some(&(input, plan)) = formals.get(&symbol) {
                    if equivalent_type(input, &node.ty) {
                        proved.insert(ExprId(index), plan);
                    }
                }
            }
        }
        true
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
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/consummatio/symbolic-query-named-flow.flx"
    ));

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
            .filter_map(|(index, site)| Some((index, site.symbolic_plan_return?)))
            .collect();
        let &[(factory_slot, factory), (_, relay)] = returns.as_slice() else {
            panic!("expected verified factory and relay returns");
        };
        assert_ne!(factory.body, relay.body);
        assert_eq!(factory.plan, relay.plan);
        for forged in [
            EmptyQueryReturn {
                body: relay.body,
                ..factory
            },
            EmptyQueryReturn {
                plan: EmptyQueryPlan {
                    source: factory.body,
                    ..factory.plan
                },
                ..factory
            },
        ] {
            image.sites[factory_slot].symbolic_plan_return = Some(forged);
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
