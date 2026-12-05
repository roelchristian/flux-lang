//! Verified callbacks and result layouts for eager table reshaping.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TableReshapeSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl TableReshapeSite {
    pub(super) fn arity(self) -> usize {
        if self.operation == CoreOp::TablePivot {
            4
        } else {
            2
        }
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        owner: Option<Origin>,
    ) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        if call.operation() == CoreOp::TablePivot {
            return Self::admit_pivot(
                source,
                origin,
                call,
                owner.and_then(|owner| owner.definition(source)),
            );
        }
        let [callback, table] = call.operands() else {
            return None;
        };
        let node = source.node(origin);
        let Type::Fun(input, output) = &source.node(*callback).ty else {
            return None;
        };
        let Type::Seq(items) = output.as_ref() else {
            return None;
        };
        let (Type::Table(row), Type::Table(result)) = (&source.node(*table).ty, call.result())
        else {
            return None;
        };
        let Type::Tuple(fields) = result.as_ref() else {
            return None;
        };
        let operation = call.operation();
        let (name, fields_match) = match (operation, fields.as_slice()) {
            (CoreOp::TableExplode, [original, value]) => (
                "df.explode",
                equivalent_type(row, original) && equivalent_type(items, value),
            ),
            (CoreOp::TableUnpivot, [original, Type::Prim(Prim::S), value]) => (
                "df.unpivot",
                equivalent_type(row, original)
                    && matches!(items.as_ref(), Type::Tuple(pair)
                        if matches!(pair.as_slice(), [Type::Prim(Prim::S), item]
                            if equivalent_type(item, value))),
            ),
            _ => return None,
        };
        let layout = source.instance_schema(call.result())?;
        (fields_match
            && equivalent_type(input, row)
            && call.lift().is_none()
            && node.callee_type.is_none()
            && matches!(&node.evidence, Some(crate::core::operation::Operation::Builtin(authored))
                if authored == name)
            && call.schema() == Some(&layout))
        .then_some(Self { origin, operation })
    }

    fn admit_pivot(
        source: &HirProgram,
        origin: ExprId,
        call: super::super::KernelCallDescriptor<'_>,
        owner: Option<&Definition>,
    ) -> Option<Self> {
        let [key, label, cell, table] = call.operands() else {
            return None;
        };
        let (Type::Table(row), Type::Table(result)) = (&source.node(*table).ty, call.result())
        else {
            return None;
        };
        let Type::Record(result) = result.as_ref() else {
            return None;
        };
        let callback_result = |id| match &source.node(id).ty {
            Type::Fun(input, output) if equivalent_type(input, row) => Some(output.as_ref()),
            _ => None,
        };
        let key = callback_result(*key)?;
        let cell = callback_result(*cell)?;
        let output_key = result.fields.iter().find(|(name, _)| name == "key")?;
        let output_cells = result.fields.iter().find(|(name, _)| name == "cells")?;
        let Type::Dict(label_type, cell_type) = &output_cells.1 else {
            return None;
        };
        let layout = source.instance_schema(call.result())?;
        (result.tail.is_none()
            && result.fields.len() == 2
            && equivalent_type(key, &output_key.1)
            && crate::types::admissible_owned_type(cell)
            && scalar_evidence::structural_class(crate::types::Class::Hash, key, owner)
            && equivalent_type(cell, cell_type)
            && **label_type == Type::Prim(Prim::S)
            && callback_result(*label)? == label_type.as_ref()
            && call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && matches!(&source.node(origin).evidence, Some(crate::core::operation::Operation::Builtin(name))
                if name == "df.pivot")
            && call.schema() == Some(&layout))
        .then_some(Self { origin, operation: CoreOp::TablePivot })
    }
}
