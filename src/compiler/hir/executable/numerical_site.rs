//! Verify solver continuations against the original checked call.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NumericalSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl NumericalSite {
    pub(crate) fn arity(self) -> usize {
        match self.operation {
            CoreOp::NumBisect | CoreOp::NumNewton | CoreOp::NumIntegrate => 4,
            CoreOp::InferBootstrap => 5,
            _ => 3,
        }
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        let site = Self { origin, operation };
        if !matches!(
            operation,
            CoreOp::NumBisect
                | CoreOp::NumNewton
                | CoreOp::NumDiff
                | CoreOp::NumInterp
                | CoreOp::NumIntegrate
                | CoreOp::InferBootstrap
        ) || call.operands().len() != site.arity()
            || call.lift().is_some()
            || call.schema().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let spec = crate::builtins::for_operation(operation)?;
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &source.node(*id).ty)
            .collect();
        super::super::validate::mathesis_signature(spec, &inputs, call.result(), call.span())
            .ok()
            .map(|()| site)
    }
}
