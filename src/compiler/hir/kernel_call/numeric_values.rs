//! Signatures for intrinsic reductions and checked exact arithmetic.
use super::{CoreOp, Prim, Type};

/// Check the carrier and result equation before asking for element evidence.
pub(in crate::compiler::hir) fn reduction_signature(
    operation: CoreOp,
    input: &Type,
    output: &Type,
    numeric: impl FnOnce(&Type) -> bool,
) -> bool {
    use CoreOp::*;
    let (element, result) = match (input, output) {
        (Type::Seq(element), result) => (element.as_ref(), result),
        (dense, result) if matches!(operation, Sum | Product | Min | Max) => {
            let Some(pair) = dense.array_element().zip(result.array_element()) else {
                return false;
            };
            pair
        }
        _ => return false,
    };
    let optional = |item| matches!(result, Type::Optional(value) if value.as_ref() == item);
    let checked = match operation {
        Sum | Product => element == result,
        Min | Max => optional(element),
        StdDev => optional(&Type::Prim(Prim::R)),
        _ => false,
    };
    checked && numeric(element)
}

pub(super) fn numeric_value_signature(operation: CoreOp, inputs: &[&Type], output: &Type) -> bool {
    use CoreOp::*;
    let exact = |ty: &Type| matches!(ty, Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D));
    let numeric = |ty: &Type| exact(ty) || *ty == Type::Prim(Prim::R);
    let optional = |output: &Type, item: &Type| matches!(output, Type::Optional(value) if value.as_ref() == item);
    match (operation, inputs) {
        (Mean | Median | Variance, [Type::Seq(item)]) => {
            exact(item) && optional(output, &Type::Prim(Prim::Q))
        }
        (StdDev | Min | Max, [input]) => reduction_signature(operation, input, output, numeric),
        (Percentile, [percent, Type::Seq(item)]) => {
            exact(percent) && exact(item) && optional(output, &Type::Prim(Prim::Q))
        }
        (Quantize, [scale, value]) => {
            **scale == Type::Prim(Prim::N) && exact(value) && *output == Type::Prim(Prim::D)
        }
        (CheckedDiv, [left, right]) => {
            exact(left)
                && exact(right)
                && matches!(output, Type::Result(value, error)
                    if **value == Type::Prim(Prim::Q)
                        && matches!(error.as_ref(), Type::Nominal(id)
                            if id.name == "numerr"
                                && crate::standard_errors::owner_id("numerr") == Some(id.id)))
        }
        _ => false,
    }
}
