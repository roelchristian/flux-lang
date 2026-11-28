//! Checked rank, cell, frame, and axis operations.
use super::{dense, element, invariant, CoreOp, Eval, Span, Type, R, V};

mod contract;
mod index;
mod layout;
mod ordered;
mod rank;
mod reduce;
mod window;

pub(super) fn handles(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        ArrayRankPair
            | ArrayStack
            | ArrayReduceAxes
            | ArrayFoldAxes
            | ArrayContract
            | ArrayGather
            | ArrayScatter
            | ArrayWindow
            | ArrayConvolve
    )
}

pub(super) fn apply(
    op: CoreOp,
    args: &[V],
    types: &[Type],
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    match (op, args, types) {
        (ArrayRankPair, [ranks, f, a, b], [_, _, ta, tb]) => rank::rank2(
            ranks,
            f,
            (dense(a, span)?, ta),
            (dense(b, span)?, tb),
            element(output, span)?,
            eval,
            span,
        ),
        (ArrayStack, [shape, cells], [_, _]) => rank::stack(shape, dense(cells, span)?, eval, span),
        (ArrayReduceAxes, [axes, f, a], [_, _, t]) => {
            reduce::reduce(axes, f, dense(a, span)?, element(t, span)?, eval, span)
        }
        (ArrayFoldAxes, [axes, f, seed, a], [_, _, accumulator, t]) => reduce::fold(
            axes,
            f,
            seed,
            dense(a, span)?,
            (element(t, span)?, accumulator),
            eval,
            span,
        ),
        (ArrayContract, [left_axes, right_axes, a, b], [_, _, _, _]) => contract::contract(
            left_axes,
            right_axes,
            dense(a, span)?,
            dense(b, span)?,
            element(output, span)?,
            eval,
            span,
        ),
        (ArrayGather, [axis, indices, a], [_, _, _]) => {
            index::gather(axis, indices, dense(a, span)?, eval, span)
        }
        (ArrayScatter, [axis, indices, replacements, a], [_, _, _, _]) => index::scatter(
            axis,
            indices,
            dense(replacements, span)?,
            dense(a, span)?,
            eval,
            span,
        ),
        (ArrayWindow, [axes, widths, a], [_, _, _]) => {
            window::window(axes, widths, dense(a, span)?, span)
        }
        (ArrayConvolve, [axes, kernel, a], [_, _, _]) => window::convolve(
            axes,
            dense(kernel, span)?,
            dense(a, span)?,
            element(output, span)?,
            eval,
            span,
        ),
        _ => Err(invariant(span, "invalid checked tensor operands")),
    }
}
