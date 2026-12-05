//! Verify the callback and collection types before staging sequence windows.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WindowMapSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl WindowMapSite {
    pub(crate) fn arity(self) -> usize {
        match self.operation {
            CoreOp::SequenceWindowMap | CoreOp::SequenceBlockMap => 3,
            _ => 2,
        }
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let (callback, input) = match (call.operation(), call.operands()) {
            (CoreOp::SequenceWindowMap | CoreOp::SequenceBlockMap, [width, callback, input])
                if source.node(*width).ty == Type::Prim(Prim::N) =>
            {
                (callback, input)
            }
            (CoreOp::PrefixWindowMap | CoreOp::SuffixWindowMap, [callback, input]) => {
                (callback, input)
            }
            _ => return None,
        };
        let input = &source.node(*input).ty;
        let (Type::Fun(from, to), Type::Seq(output)) = (&source.node(*callback).ty, call.result())
        else {
            return None;
        };
        (matches!(input, Type::Seq(_))
            && equivalent_type(from, input)
            && equivalent_type(to, output)
            && call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && call.source_operation_matches(ir))
        .then_some(Self {
            origin,
            operation: call.operation(),
        })
    }
}
