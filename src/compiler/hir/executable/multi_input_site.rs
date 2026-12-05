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
        if call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let operands: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &source.node(*id).ty)
            .collect();
        let width = Self::checked_signature(operation, &operands, call.result())?;
        Some(Self {
            origin,
            operation,
            width,
        })
    }

    pub(super) fn checked_signature(
        operation: CoreOp,
        operands: &[&Type],
        output: &Type,
    ) -> Option<usize> {
        let naturals = |ty: &Type| matches!(ty, Type::Seq(item) if **item == Type::Prim(Prim::N));
        let mut inputs = [output; MAX_ALIGNED_WIDTH];
        let (mut signature, width) = match (operation, operands) {
            (CoreOp::ArrayRankPair, [ranks, callback, left, right]) if naturals(ranks) => {
                inputs[..2].copy_from_slice(&[*left, *right]);
                (*callback, 2)
            }
            (CoreOp::SequencePairMap, [callback, left, right]) => {
                inputs[..2].copy_from_slice(&[*left, *right]);
                (*callback, 2)
            }
            (CoreOp::ArrayRankMany, [ranks, callback, Type::Tuple(values)])
                if naturals(ranks) && (3..=MAX_ALIGNED_WIDTH).contains(&values.len()) =>
            {
                for (slot, item) in inputs.iter_mut().zip(values) {
                    *slot = item;
                }
                (*callback, values.len())
            }
            (CoreOp::ArrayCartesianMany | CoreOp::AlignedMap, [callback, Type::Tuple(values)])
                if (2..=MAX_ALIGNED_WIDTH).contains(&values.len()) =>
            {
                for (slot, item) in inputs.iter_mut().zip(values) {
                    *slot = item;
                }
                (*callback, values.len())
            }
            _ => return None,
        };
        let collection_item = if matches!(output, Type::Seq(_)) {
            sequence_item as fn(&Type) -> Option<&Type>
        } else {
            Type::array_element
        };
        if operation == CoreOp::SequencePairMap && !matches!(output, Type::Seq(_))
            || matches!(
                operation,
                CoreOp::ArrayRankPair | CoreOp::ArrayRankMany | CoreOp::ArrayCartesianMany
            ) && output.array_element().is_none()
        {
            return None;
        }
        for input in &inputs[..width] {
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
        equivalent_type(signature, collection_item(output)?).then_some(width)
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
