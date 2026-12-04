//! Transport already evaluated rows without invoking authored computations.
//! The source's exact schema remains authoritative; this does not lower or
//! execute a row producer, join selector, or deferred query.
use super::*;
use crate::{
    builtins::{Availability, Effect},
    core::semantics::CallbackBehavior,
    hir::{
        executable::{table_row_type, value_transport_type},
        KernelFamily,
    },
};

impl NativeKernelSite {
    pub(crate) fn admit_tabular_transport(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let [input] = call.operands() else {
            return None;
        };
        let input = &ir.program().node(*input).ty;
        let operation = call.operation();
        let spec = crate::builtins::for_operation(operation)?;
        let (from, to) = match (operation, input, call.result()) {
            (CoreOp::TableRows, Type::Seq(from), Type::Table(to))
                if schema_matches_row(call.schema()?.as_ref(), to) =>
            {
                (from, to)
            }
            (CoreOp::Rows | CoreOp::ComprehensionRows, Type::Table(from), Type::Seq(to))
                if call.schema().is_none() =>
            {
                (from, to)
            }
            (CoreOp::ComprehensionRows, Type::Seq(from), Type::Seq(to))
                if call.schema().is_none() =>
            {
                (from, to)
            }
            _ => return None,
        };
        let contract = spec.execution_contract(&[input], call.result(), call.lift());
        let sequence_identity =
            operation == CoreOp::ComprehensionRows && matches!(input, Type::Seq(_));
        (crate::hir::executable::equivalent_type(from, to)
            && (table_row_type(from) || sequence_identity && value_transport_type(from))
            && spec.arity == 1
            && spec.availability == Availability::Runtime
            && spec.effect == Effect::Pure
            && call.lift().is_none()
            && call.source.callee_type.is_none()
            && call.result() == &call.source.ty
            && call.source_operation_matches(ir)
            && contract.callbacks == CallbackBehavior::NoCallbacks)
            .then_some(Self {
                origin,
                operation,
                family: KernelFamily::ValueTransport,
            })
    }
}

pub(super) fn schema_matches_row(schema: &TableSchema, row: &Type) -> bool {
    use crate::hir::executable::equivalent_type;
    match (schema, row) {
        (TableSchema::Positional(fields), Type::Tuple(items)) => {
            fields.len() == items.len()
                && fields
                    .iter()
                    .zip(items)
                    .all(|(field, item)| equivalent_type(field, item))
        }
        (TableSchema::Named(fields), Type::Record(row)) if row.tail.is_none() => {
            fields.len() == row.fields.len()
                && row.fields.iter().all(|(name, ty)| {
                    fields
                        .iter()
                        .find(|(field, _)| field == name)
                        .is_some_and(|(_, field)| equivalent_type(field, ty))
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabular_transport_keeps_exact_row_schema_and_operation_identity() {
        let syntax = crate::parser::parse(
            "rows := #[ (.{key := 2z}, .{id := 1z}) (.{key := 1z}, .{id := 2z}) ]\n!^ =>\n    ! print (:# rows)\n",
        ).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let sites: Vec<_> = (0..source.arena.len())
            .filter_map(|id| {
                NativeKernelSite::admit_tabular_transport(
                    ExecutionIr::from_prepared(source),
                    ExprId(id),
                )
            })
            .collect();
        assert_eq!(sites.len(), 2);
        for site in sites {
            let mut forged = source.clone();
            let ExprKind::Call(_, operands) = &forged.arena[site.origin.0].kind else {
                panic!("tabular source call");
            };
            let input = operands[0];
            forged.arena[input.0].ty = Type::Seq(Box::new(Type::Prim(Prim::Z)));
            assert!(NativeKernelSite::admit_tabular_transport(
                ExecutionIr::from_prepared(&forged),
                site.origin
            )
            .is_none());
            let mut forged = source.clone();
            forged.arena[site.origin.0].ty =
                Type::Seq(Box::new(Type::Tuple(vec![Type::Prim(Prim::Z)])));
            assert!(NativeKernelSite::admit_tabular_transport(
                ExecutionIr::from_prepared(&forged),
                site.origin
            )
            .is_none());
            let mut forged = source.clone();
            forged.arena[site.origin.0].evidence = Some(Operation::Builtin("#:".into()));
            assert!(NativeKernelSite::admit_tabular_transport(
                ExecutionIr::from_prepared(&forged),
                site.origin
            )
            .is_none());
            if site.operation == CoreOp::TableRows {
                let mut forged = source.clone();
                forged.arena[site.origin.0].table_schema =
                    Some(Rc::new(TableSchema::Positional(vec![Type::Prim(Prim::Z)])));
                assert!(NativeKernelSite::admit_tabular_transport(
                    ExecutionIr::from_prepared(&forged),
                    site.origin
                )
                .is_none());
            }
        }
    }
}
