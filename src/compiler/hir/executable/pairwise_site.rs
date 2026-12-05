//! Source evidence for dense zip and Cartesian application.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PairwiseSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl PairwiseSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let [callback, left, right] = call.operands() else {
            return None;
        };
        let Type::Fun(first, residual) = &source.node(*callback).ty else {
            return None;
        };
        let Type::Fun(second, output) = residual.as_ref() else {
            return None;
        };
        let operation = call.operation();
        (matches!(operation, CoreOp::ArrayZip | CoreOp::ArrayOuter)
            && call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && call.source_operation_matches(ir)
            && equivalent_type(first, source.node(*left).ty.array_element()?)
            && equivalent_type(second, source.node(*right).ty.array_element()?)
            && equivalent_type(output, call.result().array_element()?))
        .then_some(Self { origin, operation })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifier_rejects_foreign_dense_pairwise_operation() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/dense-pairwise.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        let site = image.sites.iter_mut().find(|site| {
            matches!(site.callee, Callee::Pairwise(proof) if proof.operation == CoreOp::ArrayZip)
        }).unwrap();
        let Callee::Pairwise(proof) = &mut site.callee else {
            unreachable!();
        };
        proof.operation = CoreOp::ArrayOuter;
        assert!(verify::module(ir, &image).is_err());
    }
}
