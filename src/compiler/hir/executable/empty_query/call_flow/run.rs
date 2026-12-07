//! Exact Run applications in named bodies with independently supplied plans.
use super::*;

pub(super) struct Terminal {
    pub(super) origin: ExprId,
    pub(super) operand: ExprId,
    pub(super) table_path: Vec<ExprId>,
    operator: Option<ExprId>,
    observation: Option<(ExprId, ExprId)>,
}

pub(super) struct RunSupply {
    pub(super) call: ExprId,
    pub(super) actual: ExprId,
    pub(super) reference: ExprId,
}

struct LocalValues<'a> {
    source: &'a HirProgram,
    bindings: &'a captura::CapturaBindings,
    aliases: HashMap<SymbolId, ExprId>,
    uses: Vec<(SymbolId, ExprId)>,
}

impl LocalValues<'_> {
    fn peel(&mut self, mut origin: ExprId, path: &mut Vec<ExprId>, blocks: bool) -> Option<ExprId> {
        for _ in 0..32 {
            let node = self.source.node(origin);
            if node.lift_mode.is_some()
                || node.callee_type.is_some()
                || node.table_schema != self.source.instance_schema(&node.ty)
            {
                return None;
            }
            path.push(origin);
            let next = match &node.kind {
                ExprKind::Block {
                    steps,
                    tail: Some(tail),
                    suspended: false,
                } if blocks && node.evidence.is_none() => {
                    for step in steps {
                        match step {
                            Step::Define(def)
                                if def.formals.is_empty()
                                    && def.scheme.vars.is_empty()
                                    && def.scheme.row_lacks.is_empty()
                                    && def.scheme.constraints.is_empty()
                                    && def.scheme.ty == self.source.node(def.body).ty
                                    && self.bindings.immutable_value(def.symbol)
                                        == Some(def.body) =>
                            {
                                self.aliases.insert(def.symbol, def.body);
                            }
                            Step::Evaluate { binding: None, .. } => {}
                            _ => return None,
                        }
                    }
                    *tail
                }
                ExprKind::Load(symbol) => {
                    let Some(&value) = self.aliases.get(symbol) else {
                        return Some(origin);
                    };
                    self.uses.push((*symbol, origin));
                    value
                }
                _ => return Some(origin),
            };
            let target = self.source.node(next);
            if target.ty != node.ty || target.table_schema != node.table_schema {
                return None;
            }
            origin = next;
        }
        None
    }

    fn formal(&mut self, origin: ExprId, formal: SymbolId, expected: &Type) -> Option<()> {
        let origin = self.peel(origin, &mut Vec::new(), false)?;
        let node = self.source.node(origin);
        if !equivalent_type(&node.ty, expected) {
            return None;
        }
        matches!(node.kind, ExprKind::Load(symbol) if symbol == formal)
            .then(|| self.uses.push((formal, origin)))
    }

    fn exact_uses(&self, actual: &HashMap<SymbolId, Vec<ExprId>>) -> bool {
        self.uses.iter().all(|&(symbol, _)| {
            actual.get(&symbol).is_some_and(|origins| {
                origins
                    .iter()
                    .all(|&origin| self.uses.contains(&(symbol, origin)))
            })
        })
    }
}

impl Terminal {
    pub(super) fn at(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        uses: &HashMap<SymbolId, Vec<ExprId>>,
        definition: &Definition,
        plan: SymbolId,
        operator: Option<SymbolId>,
    ) -> Option<Self> {
        let mut locals = LocalValues {
            source,
            bindings,
            aliases: HashMap::new(),
            uses: Vec::new(),
        };
        let mut table_path = Vec::new();
        let tail = locals.peel(definition.body, &mut table_path, true)?;
        let formal_type = |symbol| {
            let slot = definition
                .formals
                .iter()
                .position(|&formal| formal == symbol)?;
            formal_argument_types(&definition.scheme.ty, definition.formals.len()).nth(slot)
        };
        let (origin, observation) = match &source.node(tail).kind {
            ExprKind::Call(
                Target::Builtin(
                    CoreOp::Count | CoreOp::TableSchemaInfo | CoreOp::TableDescribeInfo,
                ),
                args,
            ) => {
                let &[operand] = args.as_slice() else {
                    return None;
                };
                table_path.clear();
                (
                    locals.peel(operand, &mut table_path, true)?,
                    Some((tail, operand)),
                )
            }
            _ => (tail, None),
        };
        let node = source.node(origin);
        if !matches!(node.ty, Type::Table(_)) || node.ty.find_map(Type::variable_id).is_none() {
            return None;
        }
        let (operand, operator) = if let Some(symbol) = operator {
            let application = native_callable::checked_unary_application(source, origin)?;
            locals.formal(application.callee, symbol, formal_type(symbol)?)?;
            if !fixed_query(application.input)
                || !QuerySite::terminal_signature(
                    CoreOp::QueryMaterialize,
                    application.input,
                    application.output,
                )
            {
                return None;
            }
            (application.operand, Some(application.callee))
        } else {
            let site =
                re_source::TerminalSite::at(ExecutionIr::from_prepared(source), bindings, origin)?;
            if site.operation != CoreOp::QueryMaterialize {
                return None;
            }
            (site.operand, None)
        };
        locals.formal(operand, plan, formal_type(plan)?)?;
        locals.exact_uses(uses).then_some(Self {
            origin,
            operand,
            table_path,
            operator,
            observation,
        })
    }

    pub(super) fn returns_table(&self) -> bool {
        self.observation.is_none()
    }

    pub(super) fn admits_output(
        &self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        kind: TableValueKind,
    ) -> bool {
        self.observation.is_none_or(|(observer, operand)| {
            table_layouts::passive_observation(source, bindings, observer, operand, kind)
        })
    }

    pub(super) fn suppliers(
        &self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        calls: &[ExprId],
    ) -> Option<Vec<RunSupply>> {
        let Some(operator) = self.operator else {
            return Some(Vec::new());
        };
        let expected = &source.node(operator).ty;
        calls
            .iter()
            .map(|&call| {
                let ExprKind::Call(Target::Symbol(_), actuals) = &source.node(call).kind else {
                    return None;
                };
                let &[actual, _] = actuals.as_slice() else {
                    return None;
                };
                let ty = &source.node(actual).ty;
                let (reference, operation) =
                    native_callable::checked_core_reference(source, bindings, actual)?;
                (operation == CoreOp::QueryMaterialize
                    && signature_instance_in(Some(source), expected, ty)
                    && signature_instance_in(Some(source), ty, expected))
                .then_some(RunSupply {
                    call,
                    actual,
                    reference,
                })
            })
            .collect()
    }
}
