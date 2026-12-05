//! A verified callback that expands a table row into zero or more rows.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TableReshapeSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl TableReshapeSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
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
}
