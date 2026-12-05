//! Verify grouping keys, grouped inputs and result carriers before native demand.
use super::*;
use crate::types::Class;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct GroupSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl GroupSite {
    pub(super) fn supports(operation: CoreOp) -> bool {
        matches!(
            operation,
            CoreOp::Group | CoreOp::GroupedReduce | CoreOp::Aggregate
        )
    }

    pub(super) fn arity(self) -> usize {
        if self.operation == CoreOp::Group {
            2
        } else {
            3
        }
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        owner: Option<Origin>,
    ) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let site = Self {
            origin,
            operation: call.operation(),
        };
        if !Self::supports(site.operation)
            || call.operands().len() != site.arity()
            || call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let input = &source.node(*call.operands().last()?).ty;
        let row = match input {
            Type::Seq(row) if site.operation == CoreOp::Group => row,
            Type::Table(row) => row,
            _ => return None,
        };
        let Type::Fun(key_input, key) = &source.node(call.operands()[0]).ty else {
            return None;
        };
        if !equivalent_type(key_input, row)
            || !scalar_evidence::structural_class(
                Class::Hash,
                key,
                owner.and_then(|owner| owner.definition(source)),
            )
        {
            return None;
        }
        if site.operation == CoreOp::Group {
            return (matches!(call.result(), Type::Dict(result_key, result_rows)
                if equivalent_type(result_key, key) && equivalent_type(result_rows, input))
                && call.schema().is_none())
            .then_some(site);
        }
        let Type::Fun(summary_input, summary_result) = &source.node(call.operands()[1]).ty else {
            return None;
        };
        let Type::Table(result_row) = call.result() else {
            return None;
        };
        if call.schema() != Some(&source.instance_schema(call.result())?) {
            return None;
        }
        let valid = if site.operation == CoreOp::Aggregate {
            equivalent_type(summary_input, key)
                && matches!(summary_result.as_ref(), Type::Fun(rows, output)
                    if equivalent_type(rows, input) && equivalent_type(output, result_row))
        } else {
            equivalent_type(summary_input, input)
                && matches!(result_row.as_ref(), Type::Record(record) if record.tail.is_none()
                    && matches!(record.fields.as_slice(), [(k, key_type), (s, summary_type)]
                        if k == "key" && s == "summary" && equivalent_type(key_type, key)
                            && equivalent_type(summary_type, summary_result)))
        };
        valid.then_some(site)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_reduce_rejects_a_summary_over_a_different_row_carrier() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/eager-grouping.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .filter_map(|id| GroupSite::admit(source, ExprId(id), None))
            .find(|site| site.operation == CoreOp::GroupedReduce)
            .unwrap();
        let ExprKind::Call(_, operands) = &source.node(site.origin).kind else {
            unreachable!()
        };
        let mut forged = source.clone();
        let Type::Fun(input, _) = &mut forged.arena[operands[1].0].ty else {
            unreachable!()
        };
        let Type::Table(row) = input.as_ref() else {
            unreachable!()
        };
        **input = Type::Seq(row.clone());
        assert!(GroupSite::admit(&forged, site.origin, None).is_none());
    }
}
