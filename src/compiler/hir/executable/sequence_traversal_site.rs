//! Check sequence traversal independently of the callback's runtime identity.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SequenceTraversalSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl SequenceTraversalSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let [callback, sequence] = call.operands() else {
            return None;
        };
        (call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && call.source_operation_matches(ir)
            && Self::checked_signature(
                call.operation(),
                &source.node(*callback).ty,
                &source.node(*sequence).ty,
                call.result(),
            ))
        .then_some(Self {
            origin,
            operation: call.operation(),
        })
    }

    pub(super) fn checked_signature(
        operation: CoreOp,
        callback: &Type,
        source: &Type,
        output: &Type,
    ) -> bool {
        let (Type::Fun(input, mapped), Type::Seq(item)) = (callback, source) else {
            return false;
        };
        if !equivalent_type(input, item) {
            return false;
        }
        let (leaf, result) = match (operation, mapped.as_ref(), output) {
            (CoreOp::OptTraverse, Type::Optional(leaf), Type::Optional(result))
            | (CoreOp::SeqTraverse, Type::Seq(leaf), Type::Seq(result)) => (leaf, result),
            (CoreOp::ResTraverse, Type::Result(leaf, err), Type::Result(result, out_err))
                if equivalent_type(err, out_err) =>
            {
                (leaf, result)
            }
            _ => return false,
        };
        matches!(result.as_ref(), Type::Seq(item) if equivalent_type(item, leaf))
    }
}
