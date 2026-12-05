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
        let operation = call.operation();
        let name = match operation {
            CoreOp::TableExplode => "df.explode",
            CoreOp::TableUnpivot => "df.unpivot",
            CoreOp::TablePivot => "df.pivot",
            _ => return None,
        };
        let node = source.node(origin);
        if call.lift().is_some()
            || node.callee_type.is_some()
            || !matches!(&node.evidence, Some(crate::core::operation::Operation::Builtin(authored))
                if authored == name)
            || call.schema() != Some(&source.instance_schema(call.result())?)
        {
            return None;
        }
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &source.node(*id).ty)
            .collect();
        Self::checked_signature(
            operation,
            &inputs,
            call.result(),
            owner.and_then(|owner| owner.definition(source)),
        )
        .then_some(Self { origin, operation })
    }

    pub(super) fn checked_signature(
        operation: CoreOp,
        inputs: &[&Type],
        output: &Type,
        owner: Option<&Definition>,
    ) -> bool {
        let (Some((Type::Table(row), selectors)), Type::Table(result)) =
            (inputs.split_last(), output)
        else {
            return false;
        };
        match (operation, selectors) {
            (CoreOp::TableExplode | CoreOp::TableUnpivot, [Type::Fun(input, items)]) => {
                let (Type::Seq(items), Type::Tuple(fields)) = (items.as_ref(), result.as_ref())
                else {
                    return false;
                };
                equivalent_type(input, row)
                    && match (operation, fields.as_slice()) {
                        (CoreOp::TableExplode, [original, value]) => {
                            equivalent_type(row, original) && equivalent_type(items, value)
                        }
                        (CoreOp::TableUnpivot, [original, Type::Prim(Prim::S), value]) => {
                            equivalent_type(row, original)
                                && matches!(items.as_ref(), Type::Tuple(pair)
                                    if matches!(pair.as_slice(), [Type::Prim(Prim::S), item]
                                        if equivalent_type(item, value)))
                        }
                        _ => false,
                    }
            }
            (CoreOp::TablePivot, [key, label, cell]) => {
                Self::checked_pivot(row, result, (key, label, cell), owner)
            }
            _ => false,
        }
    }

    fn checked_pivot(
        row: &Type,
        output: &Type,
        (key, label, cell): (&Type, &Type, &Type),
        owner: Option<&Definition>,
    ) -> bool {
        let Type::Record(result) = output else {
            return false;
        };
        let (Type::Fun(key_input, key), Type::Fun(label_input, label), Type::Fun(cell_input, cell)) =
            (key, label, cell)
        else {
            return false;
        };
        let Some((_, output_key)) = result.fields.iter().find(|(name, _)| name == "key") else {
            return false;
        };
        let Some((_, Type::Dict(label_type, cell_type))) =
            result.fields.iter().find(|(name, _)| name == "cells")
        else {
            return false;
        };
        result.tail.is_none()
            && result.fields.len() == 2
            && equivalent_type(key_input, row)
            && equivalent_type(label_input, row)
            && equivalent_type(cell_input, row)
            && equivalent_type(key, output_key)
            && crate::types::admissible_owned_type(cell)
            && scalar_evidence::structural_class(crate::types::Class::Hash, key, owner)
            && equivalent_type(cell, cell_type)
            && **label_type == Type::Prim(Prim::S)
            && **label == Type::Prim(Prim::S)
    }
}
