//! Transport already evaluated rows without invoking authored computations.
//! The source's exact schema remains authoritative; this does not lower or
//! execute a row producer, join selector, or deferred query.
use super::*;

pub(in crate::compiler::hir) fn structural_rows_signature(
    program: Option<&HirProgram>,
    inputs: &[&Type],
    output: &Type,
) -> bool {
    let ([input @ Type::Table(from)], Type::Table(to)) = (inputs, output) else {
        return false;
    };
    if !matches!(to.as_ref(), Type::Record(row) if row.tail.is_none()) {
        return false;
    }
    if matches!(from.as_ref(), Type::Record(row) if row.tail.is_none()) {
        return from == to && table_row_type(to);
    }
    let Some(program) = program else {
        return false;
    };
    let (Some(input), Some(output)) = (
        program.instance_schema(input),
        program.instance_schema(output),
    ) else {
        return false;
    };
    input == output
}

pub(super) fn cross_join_signature(inputs: &[&Type], output: &Type) -> bool {
    let ([Type::Table(left), Type::Table(right)], Type::Table(row)) = (inputs, output) else {
        return false;
    };
    matches!(row.as_ref(), Type::Tuple(items) if matches!(items.as_slice(), [a, b]
        if equivalent_type(left, a) && equivalent_type(right, b)))
}
use crate::{
    builtins::{Availability, Effect},
    core::semantics::CallbackBehavior,
    hir::{
        executable::{equivalent_type, table_row_type, value_transport_type},
        KernelFamily,
    },
};

pub(in crate::compiler::hir) fn window_signature(
    operation: CoreOp,
    inputs: &[&Type],
    output: &Type,
) -> bool {
    let [bounds @ .., source] = inputs else {
        return false;
    };
    let limits = match operation {
        CoreOp::Take | CoreOp::Drop => 1,
        CoreOp::Slice => 2,
        _ => return false,
    };
    bounds.len() == limits
        && bounds.iter().all(|bound| **bound == Type::Prim(Prim::N))
        && matches!(output, Type::Seq(_) | Type::Table(_) | Type::Prim(Prim::S))
        && equivalent_type(source, output)
}

pub(in crate::compiler::hir) fn flatten_signature(input: &Type, output: &Type) -> bool {
    let item = match input {
        Type::Seq(rows) => match rows.as_ref() {
            Type::Seq(item) => Some(item.as_ref()),
            _ => None,
        },
        dense => dense.array_element(),
    };
    matches!(output, Type::Seq(output) if item.is_some_and(|item| equivalent_type(item, output)))
}

impl NativeKernelSite {
    pub(crate) fn admit_tabular_transport(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let [input] = call.operands() else {
            return None;
        };
        let input = &ir.program().node(*input).ty;
        let operation = call.operation();
        let spec = crate::builtins::for_operation(operation)?;
        let program = ir.program();
        let spec_ok = spec.arity == 1
            && spec.availability == Availability::Runtime
            && spec.effect == Effect::Pure
            && call.lift().is_none()
            && call.source.callee_type.is_none()
            && call.result() == &call.source.ty
            && call.source_operation_matches(ir);
        if !spec_ok {
            return None;
        }
        let contract = spec.execution_contract(&[input], call.result(), call.lift());
        if contract.callbacks != CallbackBehavior::NoCallbacks {
            return None;
        }
        if operation == CoreOp::StructuralRows {
            return (structural_rows_signature(Some(program), &[input], call.result())
                && call.schema().is_some()
                && program.instance_schema(call.result()).as_ref() == call.schema())
            .then_some(Self {
                origin,
                operation,
                family: KernelFamily::ValueTransport,
            });
        }
        let (from, to) = match (operation, input, call.result()) {
            (CoreOp::TableRows, Type::Seq(from), Type::Table(to))
                if schema_matches_row(call.schema()?.as_ref(), to)
                    || to.nominal_parts().is_some()
                        && program.instance_schema(call.result()).as_ref() == call.schema() =>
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
        let sequence_identity =
            operation == CoreOp::ComprehensionRows && matches!(input, Type::Seq(_));
        (equivalent_type(from, to)
            && (table_row_type(from)
                || from.nominal_parts().is_some() && program.nominal_layout(from).is_some()
                || sequence_identity && value_transport_type(from)))
        .then_some(Self {
            origin,
            operation,
            family: KernelFamily::ValueTransport,
        })
    }

    pub(super) fn admit_collection_transport(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        call: KernelCallDescriptor<'_>,
    ) -> Option<Self> {
        let program = ir.program();
        let result = call.result();
        let operation = call.operation();
        let ty = |id| &program.node(id).ty;

        if call.lift().is_some()
            || call.source.callee_type.is_some()
            || result != &call.source.ty
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let valid = match (operation, call.operands(), result) {
            (CoreOp::Take | CoreOp::Drop, [count, input], Type::Table(_)) => {
                window_signature(operation, &[ty(*count), ty(*input)], result)
            }
            (CoreOp::Slice, [start, count, input], Type::Table(_)) => {
                window_signature(operation, &[ty(*start), ty(*count), ty(*input)], result)
            }
            (CoreOp::Reverse, [input], Type::Seq(_) | Type::Table(_) | Type::Prim(Prim::S)) => {
                equivalent_type(ty(*input), result)
            }
            (CoreOp::Flatten, [input], Type::Seq(_)) => {
                matches!(ty(*input), Type::Seq(_)) && flatten_signature(ty(*input), result)
            }
            (CoreOp::Transpose, [input], Type::Seq(rows))
                if matches!(rows.as_ref(), Type::Seq(_)) =>
            {
                equivalent_type(ty(*input), result)
            }
            (CoreOp::Concat, [left, right], Type::Seq(_) | Type::Table(_)) => {
                // The kernel checks live table schemas before joining rows.
                // Labels can agree by type while their live order differs.
                equivalent_type(ty(*left), result) && equivalent_type(ty(*right), result)
            }
            (CoreOp::TableFrom, [input], Type::Table(output)) => match ty(*input) {
                Type::Seq(row) => {
                    equivalent_type(row, output)
                        && (table_row_type(output) || program.nominal_layout(output).is_some())
                }
                Type::Record(columns) => match output.as_ref() {
                    Type::Record(row) => {
                        columns.fields.len() == row.fields.len() && columns_match(columns, row)
                    }
                    _ => false,
                },
                _ => false,
            },
            (CoreOp::Extend, [columns, input], Type::Table(output)) => {
                let (Type::Record(columns), Type::Table(input), Type::Record(output)) =
                    (ty(*columns), ty(*input), output.as_ref())
                else {
                    return None;
                };
                let Type::Record(input) = input.as_ref() else {
                    return None;
                };
                input.tail.is_none()
                    && input.fields.len() + columns.fields.len() == output.fields.len()
                    && input.fields.iter().all(|(name, field)| {
                        !columns.fields.iter().any(|(other, _)| name == other)
                            && output.fields.iter().any(|(other, actual)| {
                                name == other && equivalent_type(field, actual)
                            })
                    })
                    && columns_match(columns, output)
            }
            _ => false,
        };
        let layout = program.instance_schema(result);
        (valid && call.schema() == layout.as_ref()).then_some(Self {
            origin,
            operation,
            family: KernelFamily::Leaf,
        })
    }
}

fn columns_match(columns: &crate::types::Row, output: &crate::types::Row) -> bool {
    columns.tail.is_none()
        && output.tail.is_none()
        && !columns.fields.is_empty()
        && columns.fields.iter().all(|(name, column)| {
            matches!(column, Type::Seq(item) if output.fields.iter().any(|(label, field)|
                name == label && equivalent_type(item, field)))
        })
}

pub(super) fn schema_matches_row(schema: &TableSchema, row: &Type) -> bool {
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
    fn table_assembly_rejects_forged_column_types_and_result_layouts() {
        let syntax = crate::parser::parse(
            "<< df\nrows := #: .{id := [?1 1z]}\nmore := df.extend .{flag := [1b]} rows\n!^ =>\n    ! print (rev (df.concat more more))",
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        for operation in [
            CoreOp::TableFrom,
            CoreOp::Extend,
            CoreOp::Concat,
            CoreOp::Reverse,
        ] {
            let (origin, input) = source
                .arena
                .iter()
                .enumerate()
                .find_map(|(index, node)| match &node.kind {
                    ExprKind::Call(Target::Builtin(op), ids) if *op == operation => {
                        Some((ExprId(index), ids[0]))
                    }
                    _ => None,
                })
                .unwrap();
            let admit = |source: &crate::hir::HirProgram| {
                NativeKernelSite::admit_leaf(ExecutionIr::from_prepared(source), origin)
            };
            assert!(admit(source).is_some(), "{operation:?}");

            let mut forged = source.clone();
            forged.arena[origin.0].table_schema = None;
            assert!(admit(&forged).is_none());

            let mut forged = source.clone();
            forged.arena[input.0].ty = Type::Prim(Prim::Z);
            assert!(admit(&forged).is_none());
        }
    }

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
