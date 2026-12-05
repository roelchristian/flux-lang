//! Verify a dense reducer's checked accumulator and cell equations.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AxisReductionSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl AxisReductionSite {
    pub(super) fn arity(self) -> usize {
        if matches!(
            self.operation,
            CoreOp::ArrayFoldAxes | CoreOp::ArrayFold | CoreOp::ArrayScanAxis
        ) {
            4
        } else {
            3
        }
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        if !matches!(
            operation,
            CoreOp::ArrayReduceAxes
                | CoreOp::ArrayFoldAxes
                | CoreOp::ArrayReduce
                | CoreOp::ArrayFold
                | CoreOp::ArrayScanAxis
                | CoreOp::ArrayInclusiveScanAxis
        ) || call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|&id| &source.node(id).ty)
            .collect();
        super::super::validate::checked_tensor_signature(operation, &inputs, call.result())
            .then_some(Self { origin, operation })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_axis_reductions_reject_a_forged_accumulator() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/dense-axis-reductions.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .filter_map(|id| AxisReductionSite::admit(source, ExprId(id)))
            .find(|site| site.operation == CoreOp::ArrayFoldAxes)
            .unwrap();
        let mut forged = source.clone();
        let ExprKind::Call(_, args) = &forged.node(site.origin).kind else {
            unreachable!()
        };
        let seed = args[2];
        forged.arena[seed.0].ty = Type::Prim(Prim::S);
        assert!(AxisReductionSite::admit(&forged, site.origin).is_none());
    }
}
