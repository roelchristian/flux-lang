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
        let ty = |id| &source.node(id).ty;
        if call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let Type::Seq(output) = call.result() else {
            return None;
        };
        let unary = |callback: &Type, input: &Type| {
            matches!(callback, Type::Fun(from, to)
            if equivalent_type(from, input) && equivalent_type(to, output))
        };
        let valid = match (call.operation(), call.operands()) {
            (CoreOp::SeqAp, [functions, source]) => {
                matches!((ty(*functions), ty(*source)), (Type::Seq(callback), Type::Seq(item))
                    if unary(callback, item))
            }
            (CoreOp::SeqLift2, [callback, left, right]) => {
                matches!((ty(*callback), ty(*left), ty(*right)),
                    (Type::Fun(from, to), Type::Seq(a), Type::Seq(b))
                    if equivalent_type(from, a) && unary(to, b))
            }
            _ => false,
        };
        valid.then_some(Self {
            origin,
            operation: call.operation(),
        })
    }
}
