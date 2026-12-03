//! Checked dense-array dispatch and shape traversal.
use super::{
    as_bool, as_seq, error, exact_i128, exact_index, invariant, numeric_identity, numeric_reduce,
    order, resources, scalar_binary, CoreOp, Domain, Eval, LiftMode, NumericResult, Rc, Span, Type,
    R, V,
};
use crate::hir_eval::resources::SharedValues;

mod algebra;
pub(super) mod aligned;
pub(super) mod builder;
mod diagonal;
pub(in crate::hir_eval) use diagonal::Diagonal;
pub(super) mod packed;
pub(super) mod sequence;
mod storage;
mod tensor;

pub(in crate::hir_eval) use algebra::ordered_matrix_product;
use algebra::{axis, last_axis, LaneOp};
pub(super) use storage::{checked_volume, Dense};
use storage::{volume, Storage};

const MAX_RANK: usize = resources::RANK_CEILING;

fn shape(arg: &V, span: Span) -> R<Rc<[usize]>> {
    let xs = as_seq(arg).map_err(|e| invariant(span, e))?;
    if xs.len() > MAX_RANK {
        return Err(error(span, "array rank exceeds 16"));
    }
    if xs.len() > resources::limits().max_rank {
        return Err(error(span, "array rank exceeds the configured limit"));
    }
    xs.iter()
        .map(|n| exact_index(n).map_err(|e| error(span, e)))
        .collect::<Result<Rc<[usize]>, _>>()
}

fn seq(arg: &V, span: Span) -> R<SharedValues<V>> {
    match arg {
        V::Sequence(xs) => Ok(xs.clone()),
        _ => Err(invariant(
            span,
            "checked array operation expected a sequence",
        )),
    }
}

fn dense(arg: &V, span: Span) -> R<&Dense> {
    match arg {
        V::Dense(xs) => Ok(xs),
        _ => Err(invariant(span, "checked array operation expected an array")),
    }
}

fn element(ty: &Type, span: Span) -> R<&Type> {
    ty.array_element()
        .ok_or_else(|| invariant(span, "array operation is missing checked element type"))
}

fn one_based_index(index: usize, width: usize) -> Option<usize> {
    index.checked_sub(1).filter(|&offset| offset < width)
}

fn coordinate_value(arg: &V, arr: &Dense, span: Span) -> R<Option<V>> {
    let coords = as_seq(arg).map_err(|e| invariant(span, e))?;
    let mut off = 0usize;
    if coords.len() != arr.shape.len() {
        return Ok(None);
    }
    for (coord, &dim) in coords.iter().zip(arr.shape.iter()) {
        let coord = exact_index(coord).map_err(|e| error(span, e))?;
        let Some(index) = one_based_index(coord, dim) else {
            return Ok(None);
        };
        // With an empty array, earlier prefixes can be too large for
        // offsets; the zero axis already proves there is no element.
        if arr.len() == 0 {
            return Ok(None);
        }
        off = off * dim + index;
    }
    Ok(arr.get(off))
}

pub(super) fn broadcast(a: &[usize], b: &[usize]) -> NumericResult<Rc<[usize]>> {
    let mut shape = [0; MAX_RANK];
    let rank = broadcast_shape(a, b, &mut shape)?;
    Ok(Rc::from(&shape[..rank]))
}

/// Shared allocation-free trailing-axis rule for checked layouts and plans.
pub(in crate::hir_eval) fn broadcast_shape(
    a: &[usize],
    b: &[usize],
    output: &mut [usize; MAX_RANK],
) -> NumericResult<usize> {
    let rank = a.len().max(b.len());
    if rank > MAX_RANK {
        return Err("array rank exceeds the supported limit");
    }
    let axis = |xs: &[usize], i: usize| i.checked_sub(rank - xs.len()).map_or(1, |j| xs[j]);
    for (i, result) in output[..rank].iter_mut().enumerate() {
        *result = match (axis(a, i), axis(b, i)) {
            (x, y) if x == y => x,
            (1, y) => y,
            (x, 1) => x,
            _ => return Err("incompatible trailing axes for array broadcasting"),
        };
    }
    Ok(rank)
}

fn broadcast_strides(shape: &[usize], rank: usize) -> [usize; MAX_RANK] {
    let mut out = [0; MAX_RANK];
    let mut suffix = 1;
    for (i, &dim) in shape.iter().enumerate().rev() {
        if dim != 1 {
            out[rank - shape.len() + i] = suffix;
        }
        suffix *= dim;
    }
    out
}

/// Enumerate offsets in output row-major order. Do not construct strides
/// for zero-volume arrays: other axes of an empty shape can be very large.
fn broadcast_indices<'a>(
    shape: &'a [usize],
    left: &[usize],
    right: &[usize],
    len: usize,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    let axes = if len == 0 {
        ([0; MAX_RANK], [0; MAX_RANK])
    } else {
        (
            broadcast_strides(left, shape.len()),
            broadcast_strides(right, shape.len()),
        )
    };
    (0..len).map(move |mut index| {
        let (mut x, mut y) = (0, 0);
        for (i, &n) in shape.iter().enumerate().rev() {
            let coord = index % n;
            index /= n;
            x += axes.0[i] * coord;
            y += axes.1[i] * coord;
        }
        (x, y)
    })
}

/// Complex contractions reuse the checked ordered product/add loop.
pub(in crate::hir_eval) fn contract_complex(
    left: impl Iterator<Item = V>,
    right: impl Iterator<Item = V>,
) -> NumericResult<V> {
    algebra::contracted(left, right, &Type::Prim(crate::types::Prim::Cx))
}

fn expect_dense(arg: &V) -> NumericResult<&Dense> {
    match arg {
        V::Dense(array) => Ok(array),
        _ => Err("expected a checked dense array operand"),
    }
}

fn collect_values<E>(
    len: usize,
    items: impl IntoIterator<Item = Result<V, E>>,
) -> Result<Vec<V>, E> {
    // Result's iterator collector loses the exact lower bound; reserve exactly
    // the amount already pre-admitted rather than growing a rounded capacity.
    let mut values = Vec::with_capacity(len);
    for item in items {
        values.push(item?);
    }
    Ok(values)
}

pub(super) fn lift_binary(
    a: V,
    b: V,
    mode: LiftMode,
    f: &impl Fn(V, V) -> NumericResult<V>,
) -> NumericResult<V> {
    match mode {
        LiftMode::LeftArray => {
            let a = expect_dense(&a)?;
            let reservation = resources::reserve_for::<V>(a.len())?;
            let cells = collect_values(a.len(), a.iter().map(|x| f(x, b.clone())))?;
            Dense::owned(a.shape.clone(), Storage::Generic(cells), reservation)
        }
        LiftMode::RightArray => {
            let b = expect_dense(&b)?;
            let reservation = resources::reserve_for::<V>(b.len())?;
            let cells = collect_values(b.len(), b.iter().map(|x| f(a.clone(), x)))?;
            Dense::owned(b.shape.clone(), Storage::Generic(cells), reservation)
        }
        LiftMode::ArrayPair => {
            let (a, b) = (expect_dense(&a)?, expect_dense(&b)?);
            let shape = broadcast(&a.shape, &b.shape)?;
            let len = checked_volume(&shape)?;
            let reservation = resources::reserve_for::<V>(len)?;
            let pairs = broadcast_indices(&shape, &a.shape, &b.shape, len);
            let cells = collect_values(len, pairs.map(|(i, j)| f(a.value(i), b.value(j))))?;
            Dense::owned(shape, Storage::Generic(cells), reservation)
        }
        _ => Err("invalid dense lifting mode in typed HIR"),
    }
}

pub(super) fn lift_unary(a: V, f: &impl Fn(V) -> NumericResult<V>) -> NumericResult<V> {
    let a = expect_dense(&a)?;
    let reservation = resources::reserve_for::<V>(a.len())?;
    let cells = collect_values(a.len(), a.iter().map(f))?;
    Dense::owned(a.shape.clone(), Storage::Generic(cells), reservation)
}

fn pairwise(
    outer: bool,
    f: &V,
    a: (&Dense, &Type),
    b: (&Dense, &Type),
    out: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let shape = if outer {
        a.0.shape.iter().chain(b.0.shape.iter()).copied().collect()
    } else {
        broadcast(&a.0.shape, &b.0.shape).map_err(|message| error(span, message))?
    };
    let len = volume(&shape, span)?;
    let reservation = resources::reserve_for::<V>(len).map_err(|message| error(span, message))?;
    let mut cells = Vec::with_capacity(len);
    if outer {
        if len != 0 {
            for x in a.0.iter() {
                for y in b.0.iter() {
                    cells.push(eval.apply_dyadic(f, (x.clone(), a.1), (y, b.1), out, span)?);
                }
            }
        }
    } else {
        for (x, y) in broadcast_indices(&shape, &a.0.shape, &b.0.shape, len) {
            cells.push(eval.apply_dyadic(
                f,
                (a.0.value(x), a.1),
                (b.0.value(y), b.1),
                out,
                span,
            )?);
        }
    }
    Dense::pack_values_reserved(shape, cells, reservation, span)
}

fn rankmap(
    rank: usize,
    f: &V,
    input: &Dense,
    in_type: &Type,
    out_type: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let split = input
        .shape
        .len()
        .checked_sub(rank)
        .ok_or_else(|| error(span, "requested cell rank exceeds array rank"))?;
    let frame: Rc<[usize]> = Rc::from(&input.shape[..split]);
    let n = volume(&frame, span)?;
    let reservation = resources::reserve_for::<V>(n).map_err(|message| error(span, message))?;
    let mut out = Vec::with_capacity(n);
    if n != 0 {
        let cell_shape: Rc<[usize]> = Rc::from(&input.shape[split..]);
        let cell_len = volume(&cell_shape, span)?;
        let cell_strides: Rc<[usize]> = Rc::from(&input.strides[split..]);
        for i in 0..n {
            let offset = if cell_len == 0 {
                0
            } else {
                input.logical_offset(i * cell_len)
            };
            let dense = input.view(cell_shape.clone(), cell_strides.clone(), offset, span)?;
            out.push(eval.apply_unary(
                f.clone(),
                dense,
                in_type.clone(),
                out_type.clone(),
                span,
            )?);
        }
    }
    Dense::pack_values_reserved(frame, out, reservation, span)
}

/// Position of the collection argument for operations overloaded on checked
/// array/sequence evidence. No choice of semantics is made from a value tag.
pub(super) fn overloaded_operand(op: CoreOp) -> Option<usize> {
    use CoreOp::*;
    match op {
        Count | Flatten | Transpose | Sum | Product | Max | Min | All | Any => Some(0),
        Lookup | Map | Reduce => Some(1),
        Fold | Scan => Some(2),
        _ => None,
    }
}

pub(super) fn handles(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        ArrayReshape
            | ArrayForm
            | ArrayShape
            | ArrayRavel
            | ArrayAt
            | ArrayGet
            | ArrayBindVector
            | ArrayMap
            | ArrayZip
            | ArrayOuter
            | ArrayRankMap
            | ArrayScan
            | ArrayAxes
            | ArraySection
            | ArrayReduce
            | ArraySumAxis
            | ArrayFold
            | ArrayScanAxis
            | ArrayInclusiveScanAxis
            | ArrayDot
            | ArrayMatMul
            | ArrayDiag
    ) || tensor::handles(op)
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
    eval.tick(span)?;
    if tensor::handles(op) {
        return tensor::apply(op, args, types, output, eval, span);
    }
    let args = args.as_slice();
    match (op, args, types) {
        (ArrayReshape, [dims, xs], [_, _]) => Dense::pack(shape(dims, span)?, seq(xs, span)?, span),
        (ArrayForm, [dims, xs], [_, input]) => {
            let dims = shape(dims, span)?;
            if input.array_element().is_some() {
                dense(xs, span)?.reshape(dims, span)
            } else {
                Dense::pack(dims, seq(xs, span)?, span)
            }
        }
        (ArrayShape, [xs], [_]) => Ok(V::Sequence(
            dense(xs, span)?
                .shape
                .iter()
                .map(|&n| exact_i128(n as i128, Domain::Natural))
                .collect(),
        )),
        (Count, [xs], [_]) => Ok(exact_i128(dense(xs, span)?.len() as i128, Domain::Natural)),
        (ArrayRavel | Flatten, [xs], [_]) => dense(xs, span)?.sequence(span),
        (ArrayAt | Lookup, [coords, xs], [_, _]) => {
            coordinate_value(coords, dense(xs, span)?, span)
                .map(|item| V::Optional(item.map(Rc::new)))
        }
        (ArrayBindVector, [_, xs], [_, _]) => {
            let array = dense(xs, span)?;
            let Type::Tuple(cells) = output else {
                return Err(invariant(
                    span,
                    "dense binding requires a checked tuple result",
                ));
            };
            if array.shape() != [cells.len()] {
                return Err(invariant(
                    span,
                    "dense binding shape proof disagrees with runtime input",
                ));
            }
            let values = SharedValues::try_collect(
                cells.len(),
                span,
                array.iter().map(|item| {
                    eval.tick(span)?;
                    Ok(item)
                }),
            )?;
            Ok(V::Tuple(values))
        }
        (ArrayGet, [coords, xs], [_, _]) => coordinate_value(coords, dense(xs, span)?, span)?
            .ok_or_else(|| {
                invariant(
                    span,
                    "arr.get shape proof disagrees with runtime coordinates",
                )
            }),
        (ArrayMap | Map, [f, xs], [_, t]) => {
            let array = dense(xs, span)?;
            let input = element(t, span)?;
            let out = element(output, span)?;
            if let Some(result) = packed::mapped(xs, f, (input, output), eval, span) {
                return result;
            }
            let reservation =
                resources::reserve_for::<V>(array.len()).map_err(|message| error(span, message))?;
            let mut cells = Vec::with_capacity(array.len());
            let mut items = array.iter();
            // A restricted body proof does not replace admission. Run the
            // first cell with the same lexical frame, type evidence, depth
            // and memory lease as reference execution. Every later cell is
            // admitted identically: same scalar domain, no escape, and the
            // first (now reclaimed) frame already grew the backing arena.
            if resources::optimized() && array.len() >= 16 && eval.native_leaf_headroom() {
                use super::numeric::callback::CallbackBody;
                if let Some(body) = CallbackBody::checked(eval.p, f, array, input, out) {
                    let remaining = eval.fuel.remaining();
                    let per_call = body.work_per_call();
                    if let Some(work) = per_call
                        .checked_mul(array.len())
                        .filter(|work| *work <= remaining)
                    {
                        let item = items.next().expect("nonempty admitted array map");
                        cells.push(eval.apply_unary(
                            f.clone(),
                            item,
                            input.clone(),
                            out.clone(),
                            span,
                        )?);
                        // Never assume more about metering than the checked
                        // instruction schedule and the actual call agree on.
                        if remaining - eval.fuel.remaining() == per_call {
                            eval.charge_work(work - per_call, span)?;
                            cells.extend(items.by_ref().map(|value| body.lane(value)));
                        }
                    }
                }
            }
            for value in items {
                cells.push(eval.apply_unary(f.clone(), value, input.clone(), out.clone(), span)?);
            }
            Dense::pack_values_reserved(array.shape.clone(), cells, reservation, span)
        }
        (ArrayZip | ArrayOuter, [f, a, b], [_, ta, tb]) => pairwise(
            op == ArrayOuter,
            f,
            (dense(a, span)?, element(ta, span)?),
            (dense(b, span)?, element(tb, span)?),
            element(output, span)?,
            eval,
            span,
        ),
        (ArrayRankMap, [rank, f, xs], [_, _, t]) => rankmap(
            exact_index(rank).map_err(|e| error(span, e))?,
            f,
            dense(xs, span)?,
            t,
            element(output, span)?,
            eval,
            span,
        ),
        (Transpose, [xs], [_]) => {
            let input = dense(xs, span)?;
            let permutation: Vec<_> = (0..input.shape.len()).rev().collect();
            algebra::reorder(input, &permutation, span)
        }
        (ArrayAxes, [permutation, xs], [_, _]) => {
            let indices = as_seq(permutation).map_err(|e| invariant(span, e))?;
            let input = dense(xs, span)?;
            if indices.len() != input.shape.len() {
                return Err(error(
                    span,
                    "arr.axes requires a complete one-based axis permutation",
                ));
            }
            let indices = indices
                .iter()
                .map(|index| exact_index(index).map_err(|e| error(span, e)))
                .collect::<R<Vec<_>>>()?;
            algebra::axes(&indices, input, span)
        }
        (ArraySection, [starts, counts, xs], [_, _, _]) => {
            let starts = shape(starts, span)?;
            let counts = shape(counts, span)?;
            algebra::section(&starts, &counts, dense(xs, span)?, span)
        }
        (Sum | Product | Max | Min | All | Any, [xs], [_]) => {
            let input = dense(xs, span)?;
            let kernel = LaneOp::Intrinsic(op, element(output, span)?);
            algebra::along_axis(input, last_axis(input, span)?, kernel, eval, span)
        }
        (ArraySumAxis, [written_axis, xs], [_, _]) => {
            let input = dense(xs, span)?;
            let kernel = LaneOp::Intrinsic(Sum, element(output, span)?);
            algebra::along_axis(input, axis(written_axis, input, span)?, kernel, eval, span)
        }
        (Reduce, [f, xs], [_, t]) | (ArrayReduce, [_, f, xs], [_, _, t]) => {
            let input = dense(xs, span)?;
            let axis = if op == ArrayReduce {
                axis(&args[0], input, span)?
            } else {
                last_axis(input, span)?
            };
            let kernel = LaneOp::Reduce {
                callback: f,
                item: element(t, span)?,
            };
            algebra::along_axis(input, axis, kernel, eval, span)
        }
        (ArrayInclusiveScanAxis, [written_axis, f, xs], [_, _, t]) => {
            let input = dense(xs, span)?;
            let kernel = LaneOp::Inclusive {
                callback: f,
                item: element(t, span)?,
            };
            algebra::along_axis(input, axis(written_axis, input, span)?, kernel, eval, span)
        }
        (Fold | Scan | ArrayScan, [f, seed, xs], [_, _, t])
        | (ArrayFold | ArrayScanAxis, [_, f, seed, xs], [_, _, _, t]) => {
            let input = dense(xs, span)?;
            let explicit_axis = matches!(op, ArrayFold | ArrayScanAxis);
            let axis = if explicit_axis {
                axis(&args[0], input, span)?
            } else {
                last_axis(input, span)?
            };
            let kernel = LaneOp::Seeded {
                callback: f,
                seed,
                item: element(t, span)?,
                accumulator: element(output, span)?,
                scan: matches!(op, Scan | ArrayScan | ArrayScanAxis),
            };
            algebra::along_axis(input, axis, kernel, eval, span)
        }
        (ArrayDot, [a, b], [_, _]) => {
            algebra::dot(dense(a, span)?, dense(b, span)?, output, eval, span)
        }
        (ArrayMatMul, [a, b], [_, _]) => algebra::matmul(
            dense(a, span)?,
            dense(b, span)?,
            element(output, span)?,
            eval,
            span,
        ),
        (ArrayDiag, [a], [_]) => diagonal::view(dense(a, span)?, span),
        _ => Err(invariant(span, "invalid checked array operands")),
    }
}
