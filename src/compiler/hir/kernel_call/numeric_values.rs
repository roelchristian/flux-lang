//! Signatures for intrinsic reductions and checked exact arithmetic.
use super::{CoreOp, Prim, Type};

pub(super) fn numeric_value_signature(operation: CoreOp, inputs: &[&Type], output: &Type) -> bool {
    use CoreOp::*;
    let exact = |ty: &Type| matches!(ty, Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D));
    let numeric = |ty: &Type| exact(ty) || *ty == Type::Prim(Prim::R);
    let optional = |output: &Type, item: &Type| matches!(output, Type::Optional(value) if value.as_ref() == item);
    match (operation, inputs) {
        (Mean | Median | Variance, [Type::Seq(item)]) => {
            exact(item) && optional(output, &Type::Prim(Prim::Q))
        }
        (StdDev, [Type::Seq(item)]) => numeric(item) && optional(output, &Type::Prim(Prim::R)),
        (Percentile, [percent, Type::Seq(item)]) => {
            exact(percent) && exact(item) && optional(output, &Type::Prim(Prim::Q))
        }
        (Min | Max, [Type::Seq(item)]) => numeric(item) && optional(output, item),
        (Min | Max, [dense]) => match (dense.array_element(), output.array_element()) {
            (Some(item), Some(result)) => numeric(item) && optional(result, item),
            _ => false,
        },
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
