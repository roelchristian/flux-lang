//! Exact Run applications in named bodies with independently supplied plans.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Terminal {
    pub(super) origin: ExprId,
    pub(super) operand: ExprId,
    operator: Option<ExprId>,
}

pub(super) struct RunSupply {
    pub(super) call: ExprId,
    pub(super) actual: ExprId,
    pub(super) reference: ExprId,
}

impl Terminal {
    pub(super) fn at(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        definition: &Definition,
        plan: SymbolId,
        operator: Option<SymbolId>,
    ) -> Option<Self> {
        let origin = match &source.node(definition.body).kind {
            ExprKind::Call(
                Target::Builtin(
                    CoreOp::Count | CoreOp::TableSchemaInfo | CoreOp::TableDescribeInfo,
                ),
                args,
            ) => *args.first().filter(|_| args.len() == 1)?,
            _ => definition.body,
        };
        let node = source.node(origin);
        if !matches!(node.ty, Type::Table(_)) || node.ty.find_map(Type::variable_id).is_none() {
            return None;
        }
        let (operand, operator) = if let Some(symbol) = operator {
            let application = native_callable::checked_unary_application(source, origin)?;
            if !matches!(source.node(application.callee).kind, ExprKind::Load(callee) if callee == symbol)
                || !fixed_query(application.input)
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
        matches!(source.node(operand).kind, ExprKind::Load(symbol) if symbol == plan).then_some(
            Self {
                origin,
                operand,
                operator,
            },
        )
    }

    pub(super) fn admits_output(
        self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        owner: ExprId,
        kind: TableValueKind,
    ) -> bool {
        self.origin == owner
            || table_layouts::passive_observation(source, bindings, owner, self.origin, kind)
    }

    pub(super) fn suppliers(
        self,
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
