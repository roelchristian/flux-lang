//! Verify the complete curried signature of a multi-input collection callback.
use super::*;
use crate::core::applicatio::MAX_ALIGNED_WIDTH;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MultiInputSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) width: usize,
}

impl MultiInputSite {
    pub(super) fn arity(self) -> usize {
        match self.operation {
            CoreOp::ArrayRankPair => 4,
            CoreOp::ArrayRankMany | CoreOp::SequencePairMap => 3,
            _ => 2,
        }
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        let ty = |id| &source.node(id).ty;
        let naturals = |id| matches!(ty(id), Type::Seq(item) if **item == Type::Prim(Prim::N));
        let pair;
        let (mut signature, inputs) = match (operation, call.operands()) {
            (CoreOp::ArrayRankPair, [ranks, callback, left, right]) if naturals(*ranks) => {
                pair = [ty(*left).clone(), ty(*right).clone()];
                (ty(*callback), pair.as_slice())
            }
            (CoreOp::SequencePairMap, [callback, left, right]) => {
                pair = [ty(*left).clone(), ty(*right).clone()];
                (ty(*callback), pair.as_slice())
            }
            (CoreOp::ArrayRankMany, [ranks, callback, tuple]) if naturals(*ranks) => {
                let Type::Tuple(inputs) = ty(*tuple) else {
                    return None;
                };
                if !(3..=MAX_ALIGNED_WIDTH).contains(&inputs.len()) {
                    return None;
                }
                (ty(*callback), inputs.as_slice())
            }
            (CoreOp::ArrayCartesianMany | CoreOp::AlignedMap, [callback, tuple]) => {
                let Type::Tuple(inputs) = ty(*tuple) else {
                    return None;
                };
                if !(2..=MAX_ALIGNED_WIDTH).contains(&inputs.len()) {
                    return None;
                }
                (ty(*callback), inputs.as_slice())
            }
            _ => return None,
        };
        let collection_item = if matches!(call.result(), Type::Seq(_)) {
            sequence_item as fn(&Type) -> Option<&Type>
        } else {
            Type::array_element
        };
        if operation == CoreOp::SequencePairMap && !matches!(call.result(), Type::Seq(_))
            || matches!(
                operation,
                CoreOp::ArrayRankPair | CoreOp::ArrayRankMany | CoreOp::ArrayCartesianMany
            ) && call.result().array_element().is_none()
        {
            return None;
        }
        for input in inputs {
            let Type::Fun(argument, rest) = signature else {
                return None;
            };
            let argument = if matches!(operation, CoreOp::ArrayRankPair | CoreOp::ArrayRankMany) {
                argument.array_element()?
            } else {
                argument.as_ref()
            };
            if !equivalent_type(argument, collection_item(input)?) {
                return None;
            }
            signature = rest;
        }
        (call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && call.source_operation_matches(ir)
            && equivalent_type(signature, collection_item(call.result())?))
        .then_some(Self {
            origin,
            operation,
            width: inputs.len(),
        })
    }
}

fn sequence_item(ty: &Type) -> Option<&Type> {
    match ty {
        Type::Seq(item) => Some(item),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_multi_input_rejects_forged_curried_cell_signature() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/dense-multi-input.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        for operation in [
            CoreOp::ArrayRankPair,
            CoreOp::ArrayRankMany,
            CoreOp::ArrayCartesianMany,
        ] {
            let site = (0..source.arena.len())
                .filter_map(|id| MultiInputSite::admit(source, ExprId(id)))
                .find(|site| site.operation == operation)
                .unwrap();
            let mut forged = source.clone();
            let ExprKind::Call(_, operands) = &forged.node(site.origin).kind else {
                unreachable!()
            };
            let index = usize::from(operation != CoreOp::ArrayCartesianMany);
            let callback = operands[index];
            let Type::Fun(_, rest) = &mut forged.arena[callback.0].ty else {
                unreachable!()
            };
            let Type::Fun(input, _) = rest.as_mut() else {
                unreachable!()
            };
            **input = Type::Prim(Prim::B);
            assert!(MultiInputSite::admit(&forged, site.origin).is_none());
        }
    }
}
