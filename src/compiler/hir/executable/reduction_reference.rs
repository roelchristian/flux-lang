//! Checked operand roles for first-class collection reductions.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReductionReference {
    Sequence(CoreOp),
    Axis(CoreOp),
}

impl ReductionReference {
    pub(crate) fn admit(operation: CoreOp, signature: &Type) -> Option<Self> {
        if !SequenceReductionSite::supports(operation, true)
            && !matches!(operation, CoreOp::Fold | CoreOp::Scan)
            && !AxisReductionSite::supports(operation, None)
        {
            return None;
        }
        let arity = crate::builtins::for_operation(operation)?.arity;
        let mut operands = [signature; 4];
        let operands = operands.get_mut(..arity)?;
        let mut output = signature;
        for operand in operands.iter_mut() {
            let Type::Fun(input, residual) = output else {
                return None;
            };
            *operand = input;
            output = residual;
        }
        if let [reducer, source] = operands {
            if SequenceReductionSite::checked_signature(operation, reducer, source, output) {
                return Some(Self::Sequence(operation));
            }
        }
        AxisReductionSite::checked_signature(operation, operands, output)
            .then_some(Self::Axis(operation))
    }
}
