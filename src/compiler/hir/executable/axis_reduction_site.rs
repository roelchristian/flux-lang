//! Verify a dense reducer's checked accumulator and cell equations.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AxisReductionSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl AxisReductionSite {
    pub(super) fn supports(operation: CoreOp, input: Option<&Type>) -> bool {
        use CoreOp::*;
        match operation {
            ArrayReduceAxes
            | ArrayFoldAxes
            | ArrayReduce
            | ArrayFold
            | ArrayScanAxis
            | ArrayInclusiveScanAxis
            | ArrayScan => true,
            Reduce | Fold | Scan => input.and_then(Type::array_element).is_some(),
            _ => false,
        }
    }

    pub(crate) fn implicit_axis(operation: CoreOp) -> bool {
        matches!(
            operation,
            CoreOp::Reduce | CoreOp::Fold | CoreOp::Scan | CoreOp::ArrayScan
        )
    }

    pub(super) fn arity(self) -> usize {
        crate::builtins::for_operation(self.operation)
            .expect("checked dense reduction")
            .arity
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        if call.lift().is_some()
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
        Self::checked_signature(operation, &inputs, call.result())
            .then_some(Self { origin, operation })
    }

    pub(crate) fn checked_signature(operation: CoreOp, inputs: &[&Type], output: &Type) -> bool {
        Self::supports(operation, inputs.last().copied())
            && super::super::validate::checked_tensor_signature(operation, inputs, output)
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

    #[test]
    fn implicit_dense_scan_rejects_a_forged_seed_and_uses_its_authored_arity() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/reduction-overloads.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .filter_map(|id| AxisReductionSite::admit(source, ExprId(id)))
            .find(|site| site.operation == CoreOp::ArrayScan)
            .unwrap();
        assert!(AxisReductionSite::implicit_axis(site.operation));
        assert_eq!(site.arity(), 3);
        let ExprKind::Call(_, args) = &source.node(site.origin).kind else {
            unreachable!()
        };
        let mut forged = source.clone();
        forged.arena[args[1].0].ty = Type::Prim(Prim::S);
        assert!(AxisReductionSite::admit(&forged, site.origin).is_none());
    }
}
