//! Verify the callback and collection types before staging sequence windows.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WindowMapSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl WindowMapSite {
    pub(super) fn supports(operation: CoreOp) -> bool {
        matches!(
            operation,
            CoreOp::SequenceWindowMap
                | CoreOp::SequenceBlockMap
                | CoreOp::PrefixWindowMap
                | CoreOp::SuffixWindowMap
        )
    }

    pub(crate) fn arity(self) -> usize {
        match self.operation {
            CoreOp::SequenceWindowMap | CoreOp::SequenceBlockMap => 3,
            _ => 2,
        }
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        let operands: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &source.node(*id).ty)
            .collect();
        (call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && call.source_operation_matches(ir)
            && Self::checked_signature(operation, &operands, call.result()))
        .then_some(Self { origin, operation })
    }

    pub(super) fn checked_signature(operation: CoreOp, operands: &[&Type], output: &Type) -> bool {
        let (callback, input) = match (operation, operands) {
            (
                CoreOp::SequenceWindowMap | CoreOp::SequenceBlockMap,
                [Type::Prim(Prim::N), callback, input],
            )
            | (CoreOp::PrefixWindowMap | CoreOp::SuffixWindowMap, [callback, input]) => {
                (callback, input)
            }
            _ => return false,
        };
        let (Type::Fun(from, to), Type::Seq(output)) = (callback, output) else {
            return false;
        };
        matches!(input, Type::Seq(_)) && equivalent_type(from, input) && equivalent_type(to, output)
    }
}
