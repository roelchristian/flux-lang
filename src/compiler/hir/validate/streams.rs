//! Signature admission for stream calls and first-class references.
use super::{invalid, operations::relational_same as same};
use crate::{
    hir::{CoreOp, Span},
    types::{Prim, Type},
    Error,
};

pub(super) fn signature(op: CoreOp, xs: &[&Type], out: &Type, at: Span) -> Result<(), Error> {
    use CoreOp::*;
    if *out == Type::Never && xs.contains(&&Type::Never) {
        return Ok(());
    }
    let stream = |ty: &Type, elem: &Type| ty.stream_element().is_some_and(|t| same(t, elem));
    let natural = &Type::Prim(Prim::N);
    let valid = match (op, xs, out) {
        (StreamFrom, [Type::Seq(elem)], out) => stream(out, elem),
        (StreamRange, [start, count], out) => {
            *start == natural && *count == natural && stream(out, natural)
        }
        (StreamUnfold, [seed, Type::Fun(state, next)], out) => {
            same(seed, state)
                && matches!(next.as_ref(), Type::Optional(value)
                if matches!(value.as_ref(), Type::Tuple(items)
                    if matches!(items.as_slice(), [item, updated]
                        if stream(out, item) && same(seed, updated))))
        }
        (StreamIterate, [Type::Fun(input, output), seed], out) => {
            same(input, seed) && same(seed, output) && stream(out, seed)
        }
        (StreamRepeat, [item], out) => stream(out, item),
        (StreamZip, [left, right], out) => {
            matches!(out.stream_element(), Some(Type::Tuple(items))
                if matches!(items.as_slice(), [a, b] if stream(left, a) && stream(right, b)))
        }
        (StreamConcat | StreamInterleave, [left, right], out) => {
            left.stream_element().is_some() && same(left, right) && same(left, out)
        }
        (StreamFlatMap, [Type::Fun(input, output), plan], out) => {
            stream(plan, input) && out.stream_element().is_some() && same(out, output)
        }
        (StreamMap, [Type::Fun(input, output), plan], out) => {
            stream(plan, input) && stream(out, output)
        }
        (StreamFilter | StreamTakeWhile, [Type::Fun(input, output), plan], out) => {
            output.as_ref() == &Type::Prim(Prim::B) && stream(plan, input) && stream(out, input)
        }
        (StreamTake | StreamDrop, [limit, plan], out) => {
            *limit == natural && plan.stream_element().is_some() && same(plan, out)
        }
        (StreamBatch | StreamWindow, [size, plan], out) => {
            *size == natural
                && matches!(out.stream_element(), Some(Type::Seq(elem)) if stream(plan, elem))
        }
        (StreamWindowMap | StreamBatchMap, [size, Type::Fun(input, mapped), plan], out) => {
            *size == natural
                && matches!(input.as_ref(), Type::Seq(item) if stream(plan, item))
                && stream(out, mapped)
        }
        (StreamScan, [Type::Fun(acc, next), seed, plan], out) => {
            same(seed, acc)
                && stream(out, seed)
                && matches!(next.as_ref(), Type::Fun(input, output)
                    if stream(plan, input) && same(seed, output))
        }
        (StreamFold | StreamFoldWith, [_, _, plan], out) => {
            let seed_position = op.stream_fold_seed().expect("fold operand roles");
            let (seed, callback) = (xs[seed_position], xs[1 - seed_position]);
            matches!(callback, Type::Fun(acc, next)
                if same(seed, acc) && matches!(next.as_ref(), Type::Fun(input, output)
                    if stream(plan, input) && same(seed, output) && same(seed, out)))
        }
        (StreamCollect, [plan], Type::Seq(elem)) => stream(plan, elem),
        _ => false,
    };
    valid
        .then_some(())
        .ok_or_else(|| invalid(at, "HIR stream operation disagrees with checked signature"))
}
