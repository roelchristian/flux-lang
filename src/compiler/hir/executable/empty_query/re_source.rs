//! Recover the exact terminal behind a table consumed by a new query source.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum SourceSupplier {
    Terminal(ExprId),
    NamedRun(SymbolId),
}

#[derive(Clone, Copy)]
pub(super) struct SourceSite {
    pub(super) operand: ExprId,
    pub(super) reference: Option<ExprId>,
}

impl SourceSite {
    pub(super) fn at(
        ir: ExecutionIr<'_>,
        bindings: &captura::CapturaBindings,
        origin: ExprId,
    ) -> Option<Self> {
        let source = ir.program();
        match &source.node(origin).kind {
            ExprKind::Call(Target::Builtin(CoreOp::QueryFrom), args) => {
                let [operand] = args.as_slice() else {
                    return None;
                };
                admits_source(ir, origin, *operand).then_some(Self {
                    operand: *operand,
                    reference: None,
                })
            }
            ExprKind::Call(Target::Builtin(CoreOp::Apply), _) => {
                let checked = source_reference(source, bindings, origin)?;
                Some(Self {
                    operand: checked.operand,
                    reference: Some(checked.reference),
                })
            }
            _ => None,
        }
    }

    pub(super) fn supplier(
        self,
        ir: ExecutionIr<'_>,
        bindings: &captura::CapturaBindings,
        calls: &call_flow::PlanCalls<'_>,
    ) -> Option<SourceSupplier> {
        let source = ir.program();
        reaches(source, bindings, self.operand, |value| {
            if let Some(site) = TerminalSite::at(ir, bindings, value) {
                return (site.operation == CoreOp::QueryMaterialize)
                    .then_some(SourceSupplier::Terminal(site.operand));
            }
            if let Some(owner) = calls.named_table_supplier(value) {
                return Some(SourceSupplier::NamedRun(owner));
            }
            let node = source.node(value);
            let ExprKind::Call(Target::Projection(field), args) = &node.kind else {
                return None;
            };
            let [profile] = args.as_slice() else {
                return None;
            };
            if field.as_ref() != "table"
                || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == ".table")
                || !checked_profile_projection(source, value, *profile)
            {
                return None;
            }
            reaches(source, bindings, *profile, |value| {
                let site = TerminalSite::at(ir, bindings, value)?;
                (site.operation == CoreOp::QueryProfile)
                    .then_some(SourceSupplier::Terminal(site.operand))
            })
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct TerminalSite {
    pub(super) operation: CoreOp,
    pub(super) operand: ExprId,
    pub(super) reference: Option<ExprId>,
}

impl TerminalSite {
    pub(super) fn at(
        ir: ExecutionIr<'_>,
        bindings: &captura::CapturaBindings,
        origin: ExprId,
    ) -> Option<Self> {
        let source = ir.program();
        let node = source.node(origin);
        if let ExprKind::Call(
            Target::Builtin(operation @ (CoreOp::QueryMaterialize | CoreOp::QueryProfile)),
            args,
        ) = &node.kind
        {
            let [operand] = args.as_slice() else {
                return None;
            };
            (QuerySite::admit_generic(source, origin).is_some()
                && ir
                    .kernel_call(origin)
                    .is_some_and(|call| call.source_operation_matches(ir))
                && node.table_schema == source.instance_schema(&node.ty))
            .then_some(Self {
                operation: *operation,
                operand: *operand,
                reference: None,
            })
        } else {
            let checked = terminal_reference(source, bindings, origin)?;
            Some(Self {
                operation: checked.operation,
                operand: checked.operand,
                reference: Some(checked.reference),
            })
        }
    }
}

pub(super) fn table_plan(origin: ExprId, anchor: QueryPlanAnchor) -> Option<EmptyQueryPlan> {
    Some(EmptyQueryPlan {
        source: origin,
        anchor,
        depth: 1,
        last_callback: None,
        output_class: anchor.table_kind()?.into(),
        zero_limit_depth: None,
    })
}
