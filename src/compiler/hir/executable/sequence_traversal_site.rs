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
        let (Type::Fun(input, mapped), Type::Seq(item)) =
            (&source.node(*callback).ty, &source.node(*sequence).ty)
        else {
            return None;
        };
        if call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
            || !equivalent_type(input, item)
        {
            return None;
        }
        let (leaf, result) = match (call.operation(), mapped.as_ref(), call.result()) {
            (CoreOp::OptTraverse, Type::Optional(leaf), Type::Optional(result))
            | (CoreOp::SeqTraverse, Type::Seq(leaf), Type::Seq(result)) => (leaf, result),
            (CoreOp::ResTraverse, Type::Result(leaf, err), Type::Result(result, out_err))
                if equivalent_type(err, out_err) =>
            {
                (leaf, result)
            }
            _ => return None,
        };
        matches!(result.as_ref(), Type::Seq(item) if equivalent_type(item, leaf)).then_some(Self {
            origin,
            operation: call.operation(),
        })
    }
}
