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
        let operation = call.operation();
        (matches!(operation, CoreOp::ArrayZip | CoreOp::ArrayOuter)
            && call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && call.source_operation_matches(ir)
            && Self::checked_signature(
                &source.node(*callback).ty,
                (&source.node(*left).ty, &source.node(*right).ty),
                call.result(),
            )
            .is_some())
        .then_some(Self { origin, operation })
    }

    pub(super) fn checked_signature(
        callback: &Type,
        (left, right): (&Type, &Type),
        output: &Type,
    ) -> Option<()> {
        let Type::Fun(first, residual) = callback else {
            return None;
        };
        let Type::Fun(second, result) = residual.as_ref() else {
            return None;
        };
        (equivalent_type(first, left.array_element()?)
            && equivalent_type(second, right.array_element()?)
            && equivalent_type(result, output.array_element()?))
        .then_some(())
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
