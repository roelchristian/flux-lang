//! First-class passive readers can use an independently verified table or
//! an exact read of a verified read-only formal.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyTableObserver {
    pub(crate) reference: ExprId,
    pub(crate) operation: CoreOp,
    input: ObserverInput,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ObserverInput {
    Certified(TableValueKind),
    Formal,
}

impl EmptyTableObserver {
    pub(crate) fn table_kind(self) -> Option<TableValueKind> {
        match self.input {
            ObserverInput::Certified(kind) => Some(kind),
            ObserverInput::Formal => None,
        }
    }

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
        reads_formal: impl Fn(ExprId) -> bool,
    ) -> Self {
        let mut result = Self::default();
        for (index, node) in source.arena.iter().enumerate() {
            let ExprKind::Call(Target::Builtin(CoreOp::Apply), args) = &node.kind else {
                continue;
            };
            let &[mut callee, operand] = args.as_slice() else {
                continue;
            };
            let origin = ExprId(index);
            let Some(site) = verified_layout(operand)
                .and_then(|kind| admit_for_operand(source, bindings, origin, operand, kind))
                .or_else(|| {
                    reads_formal(operand)
                        .then(|| admit_for_formal(source, bindings, origin, operand))
                        .flatten()
                })
            else {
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
    admit(
        source,
        bindings,
        call,
        operand,
        ObserverInput::Certified(kind),
    )
}

pub(super) fn admit_for_formal(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    call: ExprId,
    operand: ExprId,
) -> Option<EmptyTableObserver> {
    admit(source, bindings, call, operand, ObserverInput::Formal)
}

fn admit(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    call: ExprId,
    operand: ExprId,
    input: ObserverInput,
) -> Option<EmptyTableObserver> {
    let checked = native_callable::checked_unary_core_reference(source, bindings, call)?;
    let site = EmptyTableObserver {
        reference: checked.reference,
        operation: checked.operation,
        input,
    };
    (checked.operand == operand
        && checked.input.find_map(Type::variable_id).is_some()
        && !has_residual_row(checked.input)
        && site.admits_signature(checked.input, checked.output))
    .then_some(site)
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
            input: ObserverInput::Certified(TableValueKind::AbsentOptionals),
            ..site
        });
        assert!(verify::module(ir, &image).is_err());
        image.sites[index].empty_table_observer = Some(EmptyTableObserver {
            input: ObserverInput::Formal,
            ..site
        });
        assert!(verify::module(ir, &image).is_err());
    }
}
