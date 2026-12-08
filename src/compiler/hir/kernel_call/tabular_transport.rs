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
        KernelFamily,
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
        (CoreOp::Extend, _, _) => table_extension_signature(inputs, output, false),
        _ => false,
    }
}

pub(in crate::compiler::hir) fn structural_table_row(ty: &Type) -> Option<&crate::types::Row> {
    let Type::Table(row) = ty else {
        return None;
    };
    match row.as_ref() {
        Type::Record(row) => Some(row),
        _ => None,
    }
}

pub(in crate::compiler::hir) fn table_extension_prefix(
    input: &crate::types::Row,
    output: &crate::types::Row,
) -> bool {
    input.tail == output.tail
        && input.fields.len() < output.fields.len()
        && unique_field_labels(input)
        && input.fields.iter().all(|(name, field)| {
            output
                .fields
                .iter()
                .any(|(other, actual)| name == other && equivalent_type(field, actual))
        })
}

pub(in crate::compiler::hir) fn table_extension_signature(
    inputs: &[&Type],
    output: &Type,
    residual: bool,
) -> bool {
    let [Type::Record(columns), input] = inputs else {
        return false;
    };
    let (Some(input), Some(output)) = (structural_table_row(input), structural_table_row(output))
    else {
        return false;
    };
    input.tail.is_some() == residual
        && table_extension_prefix(input, output)
        && input.fields.len() + columns.fields.len() == output.fields.len()
        && unique_field_labels(columns)
        && unique_field_labels(output)
        && columns
            .fields
            .iter()
            .all(|(name, _)| !input.fields.iter().any(|(existing, _)| name == existing))
        && columns_match_fields(columns, output)
}

fn unique_field_labels(row: &crate::types::Row) -> bool {
    row.fields
        .iter()
        .map(|(name, _)| name)
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        == row.fields.len()
}

/// The checked type and layout of a named table extension. A separate
/// producer proof establishes that the authored columns contain no cells.
pub(in crate::compiler::hir) struct EmptyExtension<'a> {
    pub(in crate::compiler::hir) columns: ExprId,
    pub(in crate::compiler::hir) input: &'a Type,
    pub(in crate::compiler::hir) output: &'a Type,
    pub(in crate::compiler::hir) columns_type: &'a Type,
    column_row: &'a crate::types::Row,
}

impl<'a> EmptyExtension<'a> {
    pub(in crate::compiler::hir) fn at(ir: ExecutionIr<'a>, origin: ExprId) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let [columns, input] = call.operands() else {
            return None;
        };
        let program = ir.program();
        let columns_type = &program.node(*columns).ty;
        let input = &program.node(*input).ty;
        let output = call.result();
        let Type::Record(row) = columns_type else {
            return None;
        };
        let residual = structural_table_row(input)?.tail.is_some();
        if call.operation() != CoreOp::Extend
            || call.lift().is_some()
            || call.source.callee_type.is_some()
            || !call.source_operation_matches(ir)
            || output != &call.source.ty
            || call.schema() != program.instance_schema(output).as_ref()
            || !table_extension_signature(&[columns_type, input], output, residual)
        {
            return None;
        }
        let proof = Self {
            columns: *columns,
            input,
            output,
            columns_type,
            column_row: row,
        };
        proof
            .column_row
            .fields
            .iter()
            .any(|(name, _)| proof.vacant_variable(name).is_some())
            .then_some(proof)
    }

    pub(in crate::compiler::hir) fn vacant_variable(&self, label: &str) -> Option<u32> {
        self.vacant_column(label).map(|(variable, _)| variable)
    }

    fn vacant_column(&self, label: &str) -> Option<(u32, usize)> {
        let (_, Type::Seq(item)) = self
            .column_row
            .fields
            .iter()
            .find(|(name, _)| name == label)?
        else {
            return None;
        };
        let (variable, optionals) = optional_variable_shape(item)?;
        let uses = |ty: &Type| {
            ty.find_map(|ty| (ty.variable_id() == Some(variable)).then_some(()))
                .is_some()
        };
        (!uses(self.input)
            && self
                .column_row
                .fields
                .iter()
                .all(|(_, ty)| matches!(ty, Type::Seq(other) if other == item) || !uses(ty)))
        .then_some((variable, optionals))
    }

    pub(in crate::compiler::hir) fn covers_result_fields(
        &self,
        result: &crate::types::Row,
        witnessed: impl Fn(&Type) -> bool,
    ) -> bool {
        result.fields.iter().all(|(label, field)| {
            witnessed(field)
                || optional_variable_shape(field).is_some_and(|(_, depth)| {
                    self.vacant_column(label)
                        .is_some_and(|(_, checked_depth)| depth == checked_depth)
                })
        })
    }
}

fn optional_variable_shape(mut ty: &Type) -> Option<(u32, usize)> {
    let mut depth = 0;
    while let Type::Optional(item) = ty {
        ty = item;
        depth += 1;
    }
    match ty {
        Type::Var(variable) => Some((*variable, depth)),
        _ => None,
    }
}

/// Exact authored materializer types. The executable verifier separately
/// follows the operand to its literal producer before admitting this kernel.
pub(in crate::compiler::hir) struct TableMaterializer<'a> {
    pub(in crate::compiler::hir) operand: ExprId,
    pub(in crate::compiler::hir) output: &'a Type,
    operation: CoreOp,
}

impl<'a> TableMaterializer<'a> {
    pub(in crate::compiler::hir) fn at(ir: ExecutionIr<'a>, origin: ExprId) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let [operand] = call.operands() else {
            return None;
        };
        let program = ir.program();
        let output = call.result();
        (call.lift().is_none()
            && call.source.callee_type.is_none()
            && call.source_operation_matches(ir)
            && output == &call.source.ty
            && call.schema().is_some()
            && call.schema() == program.instance_schema(output).as_ref()
            && materializer_signature(call.operation(), &program.node(*operand).ty, output))
        .then_some(Self {
            operand: *operand,
            output,
            operation: call.operation(),
        })
    }

    pub(in crate::compiler::hir) fn accepts_layout(
        &self,
        program: &HirProgram,
        result: &Type,
    ) -> bool {
        materializer_row(result).is_some()
            && super::super::executable::signature_instance_in(Some(program), self.output, result)
    }

    /// Every variable occurs in an optional cell, never in the row layout or
    /// in another live column. The source proof requires absence at each slot.
    pub(in crate::compiler::hir) fn has_optional_columns(&self) -> bool {
        let Some(row) = materializer_row(self.output) else {
            return false;
        };
        let mut symbolic = false;
        let mut checked = |field: &Type| {
            if field.find_map(Type::variable_id).is_some() {
                if !matches!(field, Type::Optional(_)) {
                    return false;
                }
                symbolic = true;
            }
            true
        };
        let valid = match row {
            Type::Record(row) => row.fields.iter().all(|(_, field)| checked(field)),
            Type::Tuple(items) => items.iter().all(checked),
            _ => false,
        };
        valid && symbolic
    }
}

fn materializer_row(output: &Type) -> Option<&Type> {
    let Type::Table(row) = output else {
        return None;
    };
    let named_or_positional = match row.as_ref() {
        Type::Record(row) => row.tail.is_none() && unique_field_labels(row),
        Type::Tuple(_) => true,
        _ => false,
    };
    (named_or_positional
        && !super::super::executable::has_residual_row(row)
        && row.find_map(Type::constructor_variable_id).is_none()
        && table_row_type(row))
    .then_some(row.as_ref())
}

fn materializer_signature(operation: CoreOp, input: &Type, output: &Type) -> bool {
    let Some(row) = materializer_row(output) else {
        return false;
    };
    match (operation, input, row) {
        (CoreOp::TableRows | CoreOp::TableFrom, Type::Seq(item), _) => {
            equivalent_type(item, row) && equivalent_type(row, item)
        }
        (CoreOp::TableFrom, Type::Record(columns), Type::Record(row)) => {
            columns.fields.len() == row.fields.len()
                && unique_field_labels(columns)
                && columns_match(columns, row)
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
    pub(in crate::compiler::hir) fn admit_empty_table(
        ir: ExecutionIr<'_>,
        origin: ExprId,
    ) -> Option<Self> {
        let proof = TableMaterializer::at(ir, origin)?;
        Some(Self {
            origin,
            operation: proof.operation,
            family: KernelFamily::EmptyTable,
        })
    }

    pub(crate) fn passive_empty_table(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        input: &Type,
        result: &Type,
    ) -> bool {
        TableMaterializer::at(ir, origin).is_some_and(|proof| {
            materializer_signature(proof.operation, input, result)
                && proof.accepts_layout(ir.program(), result)
        })
    }

    pub(crate) fn passive_empty_table_from_reference(input: &Type, result: &Type) -> bool {
        matches!(input, Type::Seq(_)) && materializer_signature(CoreOp::TableFrom, input, result)
    }

    pub(in crate::compiler::hir) fn admit_absent_table(
        ir: ExecutionIr<'_>,
        origin: ExprId,
    ) -> Option<Self> {
        let proof = TableMaterializer::at(ir, origin)?;
        proof.has_optional_columns().then_some(Self {
            origin,
            operation: proof.operation,
            family: KernelFamily::AbsentTable,
        })
    }

    pub(crate) fn passive_absent_table(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        input: &Type,
        result: &Type,
    ) -> bool {
        TableMaterializer::at(ir, origin).is_some_and(|proof| {
            proof.has_optional_columns()
                && materializer_signature(proof.operation, input, result)
                && proof.accepts_layout(ir.program(), result)
        })
    }

    pub(crate) fn table_materializer_result(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        result: &Type,
    ) -> bool {
        TableMaterializer::at(ir, origin)
            .is_some_and(|proof| proof.accepts_layout(ir.program(), result))
    }

    pub(in crate::compiler::hir) fn admit_empty_extension(
        ir: ExecutionIr<'_>,
        origin: ExprId,
    ) -> Option<Self> {
        EmptyExtension::at(ir, origin)?;
        Some(Self {
            origin,
            operation: CoreOp::Extend,
            family: KernelFamily::EmptyExtension,
        })
    }

    pub(in crate::compiler::hir) fn admit_carrier_count(
        ir: ExecutionIr<'_>,
        origin: ExprId,
    ) -> Option<Self> {
        Self::admit_layout_count(ir, origin, |operand| {
            value_transport_type(&ir.program().node(operand).ty)
        })
    }

    pub(in crate::compiler::hir) fn admit_layout_count(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        certified: impl FnOnce(ExprId) -> bool,
    ) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let [operand] = call.operands() else {
            return None;
        };
        (call.operation() == CoreOp::Count
            && call.lift().is_none()
            && call.schema().is_none()
            && call.source.callee_type.is_none()
            && call.result() == &Type::Prim(Prim::N)
            && call.result() == &call.source.ty
            && call.source_operation_matches(ir)
            && match &ir.program().node(*operand).ty {
                Type::Seq(_) => true,
                Type::Table(row) => matches!(row.as_ref(), Type::Record(_) | Type::Tuple(_)),
                _ => false,
            }
            && certified(*operand))
        .then_some(Self {
            origin,
            operation: CoreOp::Count,
            family: KernelFamily::Leaf,
        })
    }

    pub(crate) fn passive_empty_extension(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        inputs: &[&Type],
        result: &Type,
    ) -> bool {
        let Some(proof) = EmptyExtension::at(ir, origin) else {
            return false;
        };
        table_extension_signature(inputs, result, false)
            && matches!(inputs, [_, input] if input.find_map(Type::variable_id).is_none())
            && structural_table_row(result).is_some_and(|row| {
                proof.covers_result_fields(row, |field| field.find_map(Type::variable_id).is_none())
            })
    }

    pub(crate) fn empty_extension_result(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        result: &Type,
    ) -> bool {
        let Some(proof) = EmptyExtension::at(ir, origin) else {
            return false;
        };
        structural_table_row(result).is_some_and(|row| {
            row.tail.is_none()
                && super::super::executable::signature_instance_in(
                    Some(ir.program()),
                    proof.output,
                    result,
                )
                && proof
                    .covers_result_fields(row, |field| field.find_map(Type::variable_id).is_none())
        })
    }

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

    /// Verify a residual extension after its ordinary operand schedule.
    pub(in crate::compiler::hir) fn admit_residual_table_extend(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        evidence: super::super::executable::ResidualRowEvidence<'_>,
    ) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let [columns, source] = call.operands() else {
            return None;
        };
        let program = ir.program();
        let output = call.result();
        let inputs = [&program.node(*columns).ty, &program.node(*source).ty];
        (call.operation() == CoreOp::Extend
            && call.lift().is_none()
            && call.schema().is_none()
            && call.source.callee_type.is_none()
            && output == &call.source.ty
            && call.source_operation_matches(ir)
            && table_extension_signature(&inputs, output, true)
            && evidence.proves_layout(&inputs, output))
        .then_some(Self {
            origin,
            operation: CoreOp::Extend,
            family: KernelFamily::CollectionTemplate,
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
            (CoreOp::Take | CoreOp::Drop, [count, input], Type::Table(_) | Type::Seq(_)) => {
                window_signature(operation, &[ty(*count), ty(*input)], result)
            }
            (CoreOp::Slice, [start, count, input], Type::Table(_) | Type::Seq(_)) => {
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
    fn cartesian_table_products_require_the_checked_nominal_pair_layout() {
        use crate::hir::executable::NativeCallableContract;

        let syntax = crate::parser::parse(
            r#"leftrow :: { x:q }
rightrow :: { y:s }
empty:#leftrow := #[]
rows:#rightrow := #[rightrow { y := "paired" }]
result := *: empty rows
product:#leftrow -> #rightrow -> #(leftrow, rightrow) := &*:
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let ir = ExecutionIr::from_prepared(program);
        let origin = (0..program.arena.len())
            .map(ExprId)
            .find(|&origin| {
                ir.kernel_call(origin)
                    .is_some_and(|call| call.operation() == CoreOp::Cartesian)
            })
            .unwrap();
        let callable = program
            .arena
            .iter()
            .find(|node| {
                matches!(
                    node.kind,
                    ExprKind::Reference(Target::Builtin(CoreOp::Cartesian))
                )
            })
            .unwrap();
        let checked = NativeKernelSite::admit_leaf(ir, origin).unwrap();
        assert_eq!(checked.operation, CoreOp::Cartesian);
        assert_eq!(checked.family, KernelFamily::Leaf);
        assert_eq!(
            NativeCallableContract::admit_reference(
                Some(program),
                CoreOp::Cartesian,
                &callable.ty,
                callable.table_schema.as_deref(),
                false,
            ),
            Some(NativeCallableContract::ValueTransport)
        );
        let Some(TableSchema::Positional(fields)) = callable.table_schema.as_deref() else {
            panic!("Cartesian table reference must carry the positional pair layout");
        };
        let reversed = TableSchema::Positional(fields.iter().rev().cloned().collect());
        for layout in [None, Some(reversed)] {
            assert!(NativeCallableContract::admit_reference(
                Some(program),
                CoreOp::Cartesian,
                &callable.ty,
                layout.as_ref(),
                false,
            )
            .is_none());
            let mut forged = program.clone();
            forged.arena[origin.0].table_schema = layout.map(Rc::new);
            assert!(
                NativeKernelSite::admit_leaf(ExecutionIr::from_prepared(&forged), origin).is_none()
            );
        }

        let mut forged = program.clone();
        let ExprKind::Call(_, operands) = &mut forged.arena[origin.0].kind else {
            unreachable!();
        };
        operands.swap(0, 1);
        assert!(
            NativeKernelSite::admit_leaf(ExecutionIr::from_prepared(&forged), origin).is_none()
        );
    }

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
    fn residual_table_extension_checks_composed_operands_and_exclusions() {
        use crate::hir::executable::ResidualRowEvidence;

        let syntax = crate::parser::parse(
            r#"<< df
grow(rows:#.{id:z, | ~r}):#.{id:z, label:s, | ~r} :=
    df.extend .{label := ["a"]} (df.take 1n rows)
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let definition = &program.groups[0][0];
        let origin = definition.body;
        let ir = ExecutionIr::from_prepared(program);
        let admit = |ir, definition| {
            NativeKernelSite::admit_residual_table_extend(
                ir,
                origin,
                ResidualRowEvidence::from_definition(definition),
            )
        };
        assert!(admit(ir, definition).is_some());
        assert!(
            NativeKernelSite::admit_residual_table_extend(ir, origin, Default::default()).is_none()
        );

        let mut forged = definition.clone();
        let excludes = forged.scheme.row_lacks.values_mut().next().unwrap();
        assert!(excludes.remove("label"));
        excludes.insert("another".into());
        assert!(admit(ir, &forged).is_none());

        let mut forged = definition.clone();
        forged.formals.clear();
        assert!(admit(ir, &forged).is_none());

        let call = ir.kernel_call(origin).unwrap();
        let &[columns, source] = call.operands() else {
            unreachable!()
        };
        let mut forged = program.clone();
        let Type::Table(row) = &mut forged.arena[source.0].ty else {
            unreachable!()
        };
        let Type::Record(row) = row.as_mut() else {
            unreachable!()
        };
        row.tail = Some(u32::MAX);
        assert!(admit(ExecutionIr::from_prepared(&forged), definition).is_none());

        let mut forged = program.clone();
        let Type::Record(row) = &mut forged.arena[columns.0].ty else {
            unreachable!()
        };
        row.fields[0].1 = Type::Seq(Box::new(Type::Prim(Prim::Z)));
        assert!(admit(ExecutionIr::from_prepared(&forged), definition).is_none());

        let mut forged = program.clone();
        forged.arena[origin.0].table_schema = Some(Rc::new(TableSchema::Named(vec![])));
        assert!(admit(ExecutionIr::from_prepared(&forged), definition).is_none());
    }

    #[test]
    fn concrete_extension_rejects_duplicate_or_overlapping_labels() {
        use crate::types::Row;

        fn fields(items: &[(&str, Type)]) -> Type {
            Type::Record(Row {
                fields: items
                    .iter()
                    .map(|(label, ty)| (label.to_string(), ty.clone()))
                    .collect(),
                tail: None,
            })
        }

        fn table(items: &[(&str, Type)]) -> Type {
            Type::Table(Box::new(fields(items)))
        }

        let integer = Type::Prim(Prim::Z);
        let text = Type::Prim(Prim::S);
        let columns = fields(&[("label", Type::Seq(Box::new(text.clone())))]);
        let input = table(&[("id", integer.clone())]);
        let output = table(&[("id", integer.clone()), ("label", text.clone())]);
        let extends = |input: &Type, output: &Type| {
            NativeKernelSite::passive_collection_signature(
                CoreOp::Extend,
                &[&columns, input],
                output,
            )
        };
        assert!(extends(&input, &output));
        assert!(!extends(
            &output,
            &table(&[
                ("id", integer.clone()),
                ("label", text.clone()),
                ("label", text.clone())
            ])
        ));
        let item = Type::Seq(Box::new(text.clone()));
        let duplicate_columns = fields(&[("label", item.clone()), ("label", item)]);
        assert!(!NativeKernelSite::passive_collection_signature(
            CoreOp::Extend,
            &[&duplicate_columns, &input],
            &table(&[("id", integer), ("label", text.clone()), ("label", text)]),
        ));
    }

    #[test]
    fn residual_extension_requires_the_sibling_table_on_the_same_tail() {
        use crate::hir::executable::ResidualRowEvidence;

        let syntax = crate::parser::parse(
            r#"<< df
size(rows:#.{id:z, | ~r}, witness:#.{id:z, label:s, | ~r}):n :=
    # (df.extend .{label := ["added"]} rows)
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let definition = &program.groups[0][0];
        let origin = program
            .arena
            .iter()
            .position(|node| {
                matches!(
                    node.kind,
                    ExprKind::Call(Target::Builtin(CoreOp::Extend), _)
                )
            })
            .map(ExprId)
            .unwrap();
        let admit = |definition| {
            NativeKernelSite::admit_residual_table_extend(
                prepared.execution_ir(),
                origin,
                ResidualRowEvidence::from_definition(definition),
            )
        };
        assert!(admit(definition).is_some());

        let mut forged = definition.clone();
        let Type::Fun(_, remaining) = &mut forged.scheme.ty else {
            unreachable!()
        };
        let Type::Fun(witness, _) = remaining.as_mut() else {
            unreachable!()
        };
        let Type::Table(row) = witness.as_mut() else {
            unreachable!()
        };
        let Type::Record(row) = row.as_mut() else {
            unreachable!()
        };
        let old = row.tail.replace(u32::MAX).unwrap();
        let labels = forged.scheme.row_lacks[&old].clone();
        forged.scheme.vars.push(u32::MAX);
        forged.scheme.row_lacks.insert(u32::MAX, labels);
        assert!(admit(&forged).is_none());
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
