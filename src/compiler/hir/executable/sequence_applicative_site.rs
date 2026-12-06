//! Verify the payload and curried callback relationships of sequence application.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SequenceApplicativeSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl SequenceApplicativeSite {
    pub(crate) fn arity(self) -> usize {
        if self.operation == CoreOp::SeqLift2 {
            3
        } else {
            2
        }
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let site = Self {
            origin,
            operation: call.operation(),
        };
        if call.operands().len() != site.arity()
            || call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let mut inputs = [call.result(); 3];
        let inputs = &mut inputs[..site.arity()];
        for (input, id) in inputs.iter_mut().zip(call.operands()) {
            *input = &source.node(*id).ty;
        }
        Self::checked_signature(site.operation, inputs, call.result()).then_some(site)
    }

    pub(super) fn checked_signature(operation: CoreOp, inputs: &[&Type], result: &Type) -> bool {
        let Type::Seq(output) = result else {
            return false;
        };
        let unary = |callback: &Type, input: &Type| {
            matches!(callback, Type::Fun(from, to)
            if equivalent_type(from, input) && equivalent_type(to, output))
        };
        match (operation, inputs) {
            (CoreOp::SeqAp, [Type::Seq(callback), Type::Seq(item)]) => unary(callback, item),
            (CoreOp::SeqLift2, [Type::Fun(from, to), Type::Seq(a), Type::Seq(b)]) => {
                equivalent_type(from, a) && unary(to, b)
            }
            _ => false,
        }
    }
}
