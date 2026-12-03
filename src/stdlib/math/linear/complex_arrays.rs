//! Rank-strict checked complex contractions. Scalar arithmetic stays with
//! the same kernel as ordinary complex application.
use super::{Ctx, Fault, Matrix, Result, Vector};
use crate::hir_eval::{array, cancellation, numeric::complex, resources, CoreOp, V};
use array::Dense;

#[derive(Clone, Copy)]
enum Cells<'a> {
    Packed(&'a [[f64; 2]]),
    Logical(&'a Dense),
}

impl<'a> Cells<'a> {
    fn new(dense: &'a Dense) -> Self {
        dense
            .complex_slice()
            .map_or(Self::Logical(dense), Self::Packed)
    }

    fn at(self, index: usize) -> V {
        match self {
            Self::Packed(cells) => V::Complex(cells[index]),
            Self::Logical(dense) => dense.value(index),
        }
    }
}

/// Preserve the real component and flip the imaginary sign bit even at
/// zero. If an impossible non-complex value reaches a contraction, the
/// shared checked scalar multiplication diagnoses its bad domain.
fn conjugate(value: V) -> V {
    match value {
        V::Complex([re, im]) => V::Complex([re, -im]),
        other => other,
    }
}

fn dense_output(
    shape: [usize; 2],
    len: usize,
    ctx: &Ctx<'_, '_>,
    mut value: impl FnMut(usize) -> Result<V>,
) -> Result<V> {
    if resources::optimized() {
        let (mut cells, lease) = ctx.zeros(len, [0.0_f64; 2])?;
        for (index, slot) in cells.iter_mut().enumerate() {
            let V::Complex(cell) = value(index)? else {
                return Err(ctx.invariant("checked complex array result lost its domain"));
            };
            *slot = cell;
        }
        Dense::pack_complex_reserved(shape.into(), cells, lease, ctx.span).map_err(Into::into)
    } else {
        let (mut cells, lease) = ctx.zeros(len, V::Unit)?;
        for (index, slot) in cells.iter_mut().enumerate() {
            *slot = value(index)?;
        }
        ctx.array_reserved(&shape, cells, lease)
    }
}

fn dot(a: &V, b: &V, ctx: &mut Ctx<'_, '_>) -> Result<V> {
    let left = Vector::read(a, ctx)?;
    let right = Vector::read(b, ctx)?;
    if left.len != right.len {
        return Err(Fault::BadShape("cx.dot requires equal vector lengths"));
    }
    ctx.charge(left.len)?;
    let a = Cells::new(left.dense);
    let b = Cells::new(right.dense);
    ctx.numeric(array::contract_complex(
        (0..left.len).map(|i| conjugate(a.at(i))),
        (0..right.len).map(|i| b.at(i)),
    ))
}

fn product(a: &V, b: &V, ctx: &mut Ctx<'_, '_>) -> Result<V> {
    let left = Matrix::read(a, ctx)?;
    let right = Matrix::read(b, ctx)?;
    if left.cols != right.rows {
        return Err(Fault::BadShape("cx.mul inner dimensions differ"));
    }
    let shape = [left.rows, right.cols];
    let len = ctx.volume(&shape)?;
    let work = len
        .checked_mul(left.cols.max(1))
        .ok_or_else(|| ctx.host("linear algebra work exceeds host resources"))?;
    ctx.charge(work)?;
    let a = Cells::new(left.dense);
    let b = Cells::new(right.dense);
    let empty_cell = cancellation::Periodic::new();
    dense_output(shape, len, ctx, |index| {
        if left.cols == 0 {
            ctx.numeric(empty_cell.step())?;
        }
        let (row, col) = (index / right.cols, index % right.cols);
        ctx.numeric(array::contract_complex(
            (0..left.cols).map(|k| a.at(row * left.cols + k)),
            (0..right.rows).map(|k| b.at(k * right.cols + col)),
        ))
    })
}

fn adjoint(a: &V, ctx: &mut Ctx<'_, '_>) -> Result<V> {
    let matrix = Matrix::read(a, ctx)?;
    let shape = [matrix.cols, matrix.rows];
    let len = ctx.volume(&shape)?;
    ctx.charge(len)?;
    let a = Cells::new(matrix.dense);
    let checkpoint = cancellation::Periodic::new();
    dense_output(shape, len, ctx, |index| {
        ctx.numeric(checkpoint.step())?;
        let (row, col) = (index / matrix.rows, index % matrix.rows);
        ctx.numeric(complex::apply(
            CoreOp::CxConj,
            &[a.at(col * matrix.cols + row)],
        ))
    })
}

pub(super) fn apply(op: CoreOp, args: &[V], ctx: &mut Ctx<'_, '_>) -> Result<V> {
    match (op, args) {
        (CoreOp::CxDot, [a, b]) => dot(a, b, ctx),
        (CoreOp::CxMatMul, [a, b]) => product(a, b, ctx),
        (CoreOp::CxAdjoint, [a]) => adjoint(a, ctx),
        _ => Err(ctx.invariant("invalid checked complex array operation")),
    }
}
