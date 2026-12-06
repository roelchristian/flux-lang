//! A first-class passive reader may use the layout of an independently
//! verified table whose unresolved columns have no payloads.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyTableObserver {
    pub(crate) reference: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) kind: TableValueKind,
}

impl EmptyTableObserver {
    pub(crate) fn admits_signature(self, input: &Type, output: &Type) -> bool {
        match self.operation {
            CoreOp::Count => matches!(input, Type::Table(_)) && *output == Type::Prim(Prim::N),
            CoreOp::TableSchemaInfo | CoreOp::TableDescribeInfo => {
                super::super::kernel_call::table_inspector_signature(
                    self.operation,
                    &[input],
                    output,
                )
            }
            _ => false,
        }
    }
}

#[derive(Default)]
pub(super) struct EmptyTableObservers {
    calls: HashMap<ExprId, EmptyTableObserver>,
    references: HashSet<ExprId>,
    values: HashSet<ExprId>,
}

impl EmptyTableObservers {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        verified_layout: impl Fn(ExprId) -> Option<TableValueKind>,
    ) -> Self {
        let mut result = Self::default();
        for (index, node) in source.arena.iter().enumerate() {
            let ExprKind::Call(Target::Builtin(CoreOp::Apply), args) = &node.kind else {
                continue;
            };
            let &[mut callee, operand] = args.as_slice() else {
                continue;
            };
            let Some(kind) = verified_layout(operand) else {
                continue;
            };
            let origin = ExprId(index);
            let Some(site) = admit_for_operand(source, bindings, origin, operand, kind) else {
                continue;
            };
            result.calls.insert(origin, site);
            result.references.insert(site.reference);
            for _ in 0..32 {
                result.values.insert(callee);
                let ExprKind::Load(symbol) = source.node(callee).kind else {
                    break;
                };
                let Some(next) = bindings.immutable_value(symbol) else {
                    break;
                };
                callee = next;
            }
        }
        result
    }

    pub(super) fn call(&self, origin: ExprId) -> Option<EmptyTableObserver> {
        self.calls.get(&origin).copied()
    }

    pub(super) fn reference(&self, origin: ExprId) -> bool {
        self.references.contains(&origin)
    }

    pub(super) fn retains(&self, origin: ExprId) -> bool {
        self.values.contains(&origin)
    }
}

pub(super) fn admit_for_operand(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    call: ExprId,
    operand: ExprId,
    kind: TableValueKind,
) -> Option<EmptyTableObserver> {
    let application = source.node(call);
    let ExprKind::Call(Target::Builtin(CoreOp::Apply), args) = &application.kind else {
        return None;
    };
    let &[callee, table] = args.as_slice() else {
        return None;
    };
    if table != operand
        || application.lift_mode.is_some()
        || application.callee_type.is_some()
        || !matches!(&application.evidence, Some(Operation::Builtin(name)) if name == "@")
        || application.table_schema != source.instance_schema(&application.ty)
    {
        return None;
    }
    let signature = &source.node(callee).ty;
    let Type::Fun(input, output) = signature else {
        return None;
    };
    if input.find_map(Type::variable_id).is_none()
        || has_residual_row(input)
        || !equivalent_type(input, &source.node(operand).ty)
        || !equivalent_type(output, &application.ty)
    {
        return None;
    }
    let mut reference = callee;
    for _ in 0..32 {
        let node = source.node(reference);
        match node.kind {
            ExprKind::Reference(Target::Builtin(operation)) => {
                let site = EmptyTableObserver {
                    reference,
                    operation,
                    kind,
                };
                return (site.admits_signature(input, output)
                    && node.lift_mode.is_none()
                    && node.callee_type.is_none()
                    && signature_instance_in(Some(source), &node.ty, signature)
                    && node.table_schema == source.instance_schema(&node.ty))
                .then_some(site);
            }
            ExprKind::Load(symbol) => reference = bindings.immutable_value(symbol)?,
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_table_observer_rechecks_its_exact_authored_operation() {
        let syntax = crate::parser::parse(
            r#"<< df
empty(unit:()):#.{id:z,value:~a} := #[]
!^ =>
    ! print (@ &df.schema (empty ()))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_strict_actions(ir)
            .unwrap()
            .expect("verified first-class empty table observer");
        let (index, site) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, call)| Some((index, call.empty_table_observer?)))
            .unwrap();
        assert_eq!(site.operation, CoreOp::TableSchemaInfo);
        image.sites[index].empty_table_observer = Some(EmptyTableObserver {
            operation: CoreOp::Count,
            ..site
        });
        assert!(verify::module(ir, &image).is_err());
        image.sites[index].empty_table_observer = Some(EmptyTableObserver {
            kind: TableValueKind::AbsentOptionals,
            ..site
        });
        assert!(verify::module(ir, &image).is_err());
    }
}
