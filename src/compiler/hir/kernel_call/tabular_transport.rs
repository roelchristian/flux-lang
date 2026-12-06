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

pub(in crate::compiler::hir) fn cross_join_signature(inputs: &[&Type], output: &Type) -> bool {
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
        Definition, KernelFamily,
    },
};

/// The layout-free authored table/rows round trip returns its table operand.
/// Only the outer expression and the original table expression are evaluated.
pub(in crate::compiler::hir) fn table_roundtrip_source(
    ir: ExecutionIr<'_>,
    origin: ExprId,
) -> Option<ExprId> {
    let rebuild = ir.kernel_call(origin)?;
    let [unpack_id] = rebuild.operands() else {
        return None;
    };
    let unpack = ir.kernel_call(*unpack_id)?;
    let [table] = unpack.operands() else {
        return None;
    };
    let Type::Table(output) = rebuild.result() else {
        return None;
    };
    let Type::Table(input) = &ir.program().node(*table).ty else {
        return None;
    };
    (rebuild.operation() == CoreOp::TableFrom
        && unpack.operation() == CoreOp::Rows
        && ir.program().instance_schema(rebuild.result()).is_none()
        && [&rebuild, &unpack].into_iter().all(|call| {
            call.lift().is_none()
                && call.schema().is_none()
                && call.source.callee_type.is_none()
                && call.result() == &call.source.ty
                && call.source_operation_matches(ir)
        })
        && matches!(unpack.result(), Type::Seq(item) if equivalent_type(input, item))
        && equivalent_type(input, output))
    .then_some(*table)
}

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

pub(super) fn sequence_transpose_signature(input: &Type, output: &Type) -> bool {
    matches!(input, Type::Seq(rows) if matches!(rows.as_ref(), Type::Seq(_)))
        && equivalent_type(input, output)
}

pub(in crate::compiler::hir) fn collection_assembly_signature(
    operation: CoreOp,
    inputs: &[&Type],
    output: &Type,
) -> bool {
    match (operation, inputs, output) {
        (CoreOp::Reverse, [input], Type::Seq(_) | Type::Table(_) | Type::Prim(Prim::S)) => {
            equivalent_type(input, output)
        }
        (CoreOp::Concat, [left, right], Type::Seq(_) | Type::Table(_)) => {
            // Live table schemas can differ in order even for equivalent rows.
            equivalent_type(left, output) && equivalent_type(right, output)
        }
        (CoreOp::Extend, [Type::Record(columns), Type::Table(input)], Type::Table(output)) => {
            matches!((input.as_ref(), output.as_ref()), (Type::Record(input), Type::Record(output))
                if input.tail.is_none() && extension_signature(columns, input, output))
        }
        _ => false,
    }
}

pub(in crate::compiler::hir) fn table_from_signature(
    program: Option<&HirProgram>,
    inputs: &[&Type],
    output: &Type,
) -> bool {
    let ([input], Type::Table(output)) = (inputs, output) else {
        return false;
    };
    match input {
        Type::Seq(row) => {
            equivalent_type(row, output)
                && (table_row_type(output)
                    || program.is_some_and(|program| program.nominal_layout(output).is_some()))
        }
        Type::Record(columns) => {
            matches!(output.as_ref(), Type::Record(row)
                if columns.fields.len() == row.fields.len() && columns_match(columns, row))
        }
        _ => false,
    }
}

pub(in crate::compiler::hir) fn residual_table_from_signature(
    inputs: &[&Type],
    output: &Type,
) -> bool {
    matches!((inputs, output), ([Type::Seq(input)], Type::Table(row))
        if matches!(row.as_ref(), Type::Record(_) | Type::Tuple(_))
            && super::super::executable::has_residual_row(row)
            && equivalent_type(input, row))
}

impl NativeKernelSite {
    pub(in crate::compiler::hir) fn admit_residual_table_from(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        evidence: super::super::executable::ResidualRowEvidence<'_>,
    ) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let [input] = call.operands() else {
            return None;
        };
        let program = ir.program();
        let input = program.node(*input);
        let output = call.result();
        (call.operation() == CoreOp::TableFrom
            && call.lift().is_none()
            && call.source.callee_type.is_none()
            && output == &call.source.ty
            && call.source_operation_matches(ir)
            && call.schema() == program.instance_schema(output).as_ref()
            && !(call.schema().is_none()
                && matches!(input.kind, ExprKind::Call(Target::Builtin(CoreOp::Rows), _)))
            && residual_table_from_signature(&[&input.ty], output)
            && evidence.proves(&[&input.ty], output))
        .then_some(Self {
            origin,
            operation: CoreOp::TableFrom,
            family: KernelFamily::Leaf,
        })
    }

    /// A direct extension of a formal table preserves its residual row. The
    /// declaration excludes every retained and appended label from that row.
    pub(crate) fn admit_open_table_extend(
        ir: ExecutionIr<'_>,
        definition: &Definition,
    ) -> Option<Self> {
        let [formal] = definition.formals.as_slice() else {
            return None;
        };
        let Type::Fun(input_type, output_type) = &definition.scheme.ty else {
            return None;
        };
        let (Type::Table(input), Type::Table(output)) = (input_type.as_ref(), output_type.as_ref())
        else {
            return None;
        };
        let (Type::Record(input), Type::Record(output)) = (input.as_ref(), output.as_ref()) else {
            return None;
        };
        let tail = input.tail?;
        let excludes = definition.scheme.row_lacks.get(&tail)?;
        let call = ir.kernel_call(definition.body)?;
        let &[columns, source] = call.operands() else {
            return None;
        };
        let node = ir.program().node(source);
        let Type::Record(columns) = &ir.program().node(columns).ty else {
            return None;
        };
        (call.operation() == CoreOp::Extend
            && call.lift().is_none()
            && call.schema().is_none()
            && call.source.callee_type.is_none()
            && call.source_operation_matches(ir)
            && matches!(node.kind, ExprKind::Load(symbol) if symbol == *formal)
            && equivalent_type(&node.ty, input_type)
            && equivalent_type(call.result(), output_type)
            && definition.scheme.vars.contains(&tail)
            && definition.scheme.row_lacks.len() == 1
            && excludes.len() == output.fields.len()
            && output
                .fields
                .iter()
                .all(|(label, _)| excludes.contains(label))
            && extension_signature(columns, input, output))
        .then_some(Self {
            origin: definition.body,
            operation: CoreOp::Extend,
            family: KernelFamily::Leaf,
        })
    }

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
            (CoreOp::Reverse, [input], _) => {
                collection_assembly_signature(operation, &[ty(*input)], result)
            }
            (CoreOp::Flatten, [input], Type::Seq(_)) => {
                matches!(ty(*input), Type::Seq(_)) && flatten_signature(ty(*input), result)
            }
            (CoreOp::Transpose, [input], _) => sequence_transpose_signature(ty(*input), result),
            (CoreOp::Concat | CoreOp::Extend, [left, right], _) => {
                collection_assembly_signature(operation, &[ty(*left), ty(*right)], result)
            }
            (CoreOp::TableFrom, [input], _) => {
                table_from_signature(Some(program), &[ty(*input)], result)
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
    output.tail.is_none() && columns_match_fields(columns, output)
}

fn extension_signature(
    columns: &crate::types::Row,
    input: &crate::types::Row,
    output: &crate::types::Row,
) -> bool {
    input.tail == output.tail
        && input.fields.len() + columns.fields.len() == output.fields.len()
        && input.fields.iter().all(|(name, field)| {
            !columns.fields.iter().any(|(other, _)| name == other)
                && output
                    .fields
                    .iter()
                    .any(|(other, actual)| name == other && equivalent_type(field, actual))
        })
        && columns_match_fields(columns, output)
}

fn columns_match_fields(columns: &crate::types::Row, output: &crate::types::Row) -> bool {
    columns.tail.is_none()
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
    fn table_roundtrip_requires_an_absent_layout_and_matching_rows() {
        let syntax = crate::parser::parse(
            "open(rows:#.{x:z, | ~r}):#.{x:z, | ~r} := #: (:# rows)\n\
             closed(rows:#.{x:z}):#.{x:z} := #: (:# rows)\n",
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let ir = ExecutionIr::from_prepared(program);
        let mut definitions = program.groups.iter().flatten();
        let open = definitions.next().unwrap().body;
        let closed = definitions.next().unwrap().body;
        let unpack = ir.kernel_call(open).unwrap().operands()[0];
        let table = ir.kernel_call(unpack).unwrap().operands()[0];
        assert_eq!(table_roundtrip_source(ir, open), Some(table));
        assert!(table_roundtrip_source(ir, closed).is_none());

        let mut forged = program.clone();
        forged.arena[closed.0].table_schema = None;
        assert!(table_roundtrip_source(ExecutionIr::from_prepared(&forged), closed).is_none());

        let mut forged = program.clone();
        forged.arena[unpack.0].ty = Type::Seq(Box::new(Type::Prim(Prim::Z)));
        assert!(table_roundtrip_source(ExecutionIr::from_prepared(&forged), open).is_none());

        let mut forged = program.clone();
        forged.arena[open.0].table_schema = Some(Rc::new(TableSchema::Positional(vec![])));
        assert!(table_roundtrip_source(ExecutionIr::from_prepared(&forged), open).is_none());
    }

    #[test]
    fn residual_table_materialization_requires_lexical_evidence_and_exact_layout() {
        use crate::hir::executable::ResidualRowEvidence;

        let syntax =
            crate::parser::parse("pack(rows:[.{x:z, | ~r}]):#.{x:z, | ~r} := #: rows").unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let ir = ExecutionIr::from_prepared(program);
        let definition = &program.groups[0][0];
        let origin = definition.body;
        let evidence = ResidualRowEvidence::from_definition(definition);
        assert!(NativeKernelSite::admit_residual_table_from(ir, origin, evidence).is_some());
        assert!(
            NativeKernelSite::admit_residual_table_from(ir, origin, Default::default()).is_none()
        );
        let mut forged = program.clone();
        forged.arena[origin.0].table_schema = Some(Rc::new(TableSchema::Positional(vec![])));
        assert!(NativeKernelSite::admit_residual_table_from(
            ExecutionIr::from_prepared(&forged),
            origin,
            evidence
        )
        .is_none());
    }

    #[test]
    fn open_table_extension_requires_the_formal_and_the_appended_label_exclusion() {
        let syntax =
            crate::parser::parse(include_str!("../../../../examples/tables/open-rows.flx"))
                .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let ir = ExecutionIr::from_prepared(source);
        let definition = source
            .groups
            .iter()
            .flatten()
            .find(|definition| NativeKernelSite::admit_open_table_extend(ir, definition).is_some())
            .unwrap();
        let mut forged = definition.clone();
        let excluded = forged.scheme.row_lacks.values_mut().next().unwrap();
        assert!(excluded.remove("squared"));
        excluded.insert("station".into());
        assert!(NativeKernelSite::admit_open_table_extend(ir, &forged).is_none());

        let mut forged = definition.clone();
        forged.formals[0] = definition.symbol;
        assert!(NativeKernelSite::admit_open_table_extend(ir, &forged).is_none());
    }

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
