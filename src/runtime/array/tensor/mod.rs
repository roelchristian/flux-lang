//! Checked rank, cell, frame, and axis operations.
use super::{dense, element, invariant, rankmap, CoreOp, Dense, Eval, Rc, Span, Type, R, V};

mod contract;
pub(in crate::hir_eval) use contract::{DerivedContraction, DerivedStep};
mod multi_input;
pub(in crate::hir_eval) use multi_input::MultiInput;
mod index;
mod layout;
mod ordered;
mod rank;
mod reduce;
pub(in crate::hir_eval) use reduce::{AxisLane, ReductionLanes};
mod window;

/// The window view appends one cell dimension per validated axis.
pub(in crate::hir_eval) fn window_cells(
    axes: &V,
    widths: &V,
    source: &V,
    span: Span,
) -> R<(Rc<Dense>, usize)> {
    let input = dense(source, span)?;
    let V::Dense(view) = window::window(axes, widths, input, span)? else {
        return Err(invariant(span, "window kernel lost its dense view"));
    };
    let rank = view.shape().len() - input.shape().len();
    Ok((view, rank))
}

pub(super) fn handles(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        ArrayRankPair
            | ArrayRankMany
            | ArrayCartesianMany
            | ArrayStack
            | ArrayReduceAxes
            | ArrayFoldAxes
            | ArraySumAxes
            | ArrayContract
            | ArrayDerivedContract
            | ArrayGather
            | ArrayScatter
            | ArrayWindow
            | ArrayWindowMap
            | ArrayConvolve
    )
}

pub(super) fn apply(
    op: CoreOp,
    args: Vec<V>,
    types: &[Type],
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    if op == ArrayWindowMap {
        let [axes, widths, f, a]: [V; 4] = args
            .try_into()
            .map_err(|_| invariant(span, "invalid checked tensor window-map arity"))?;
        let [_, _, _, t] = types else {
            return Err(invariant(span, "missing checked tensor window-map inputs"));
        };
        let (view, rank) = window_cells(&axes, &widths, &a, span)?;
        // The view retains shared backing, not the consumed argument
        // wrappers or the now-unused axis and width sequences.
        drop((axes, widths, a));
        // Retain the work checkpoints of a separate dense rank-map
        // dispatch and kernel entry, after successful window admission.
        eval.tick(span)?;
        eval.tick(span)?;
        return rankmap(rank, &f, &view, t, element(output, span)?, eval, span);
    }
    match (op, args.as_slice(), types) {
        (ArrayRankPair, [ranks, callback, left, right], [_, _, ta, tb]) => MultiInput::rank_pair(
            ranks, left, right, eval, span,
        )?
        .apply_rank_pair(callback, [ta, tb], element(output, span)?, eval, span),
        (
            ArrayRankMany,
            [ranks, callback, V::Tuple(inputs)],
            [_, signature, Type::Tuple(types)],
        ) => MultiInput::rank_many(ranks, inputs, types.len(), eval, span)?.apply_reference(
            callback,
            signature,
            element(output, span)?,
            eval,
            span,
        ),
        (ArrayCartesianMany, [callback, V::Tuple(inputs)], [signature, Type::Tuple(types)]) => {
            MultiInput::cartesian(inputs, types.len(), eval, span)?.apply_reference(
                callback,
                signature,
                element(output, span)?,
                eval,
                span,
            )
        }
        (ArrayStack, [shape, cells], [_, _]) => rank::stack(shape, dense(cells, span)?, eval, span),
        (ArrayReduceAxes, [axes, f, a], [_, _, t]) => {
            reduce::reduce(axes, f, dense(a, span)?, element(t, span)?, eval, span)
        }
        (ArraySumAxes, [axes, a], [_, t]) => {
            reduce::sum(axes, dense(a, span)?, element(t, span)?, eval, span)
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
        (
            ArrayDerivedContract,
            [left_axes, right_axes, reduce, pair, a, b],
            [_, _, _, _, left, right],
        ) => {
            let Type::Optional(item) = element(output, span)? else {
                return Err(invariant(span, "missing checked contraction item"));
            };
            contract::derived(
                (left_axes, dense(a, span)?, element(left, span)?),
                (right_axes, dense(b, span)?, element(right, span)?),
                (reduce, pair, item),
                eval,
                span,
            )
        }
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
