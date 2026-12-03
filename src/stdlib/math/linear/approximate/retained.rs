//! One immutable checked factorization per solver callable. Each use allocates
//! its own RHS scratch and cannot mutate the factors, reuse old authority, or
//! evade the current execution's shape/resource policy.
use super::{
    bounded, charge, checkpoint, lu::LowerUpper, qr::Householder, real, relative_epsilon, Buffer,
    Ctx, Fault, Matrix, Result, Rhs,
};
use crate::hir_eval::{
    math::linear::package, resources::MemoryReservation, value::function, CoreOp, Eval, Function,
    Span, R, V,
};
use std::rc::Rc;

enum Factors {
    Lu(LowerUpper),
    Qr(Householder),
    Cholesky { n: usize, lower: Buffer },
}

pub(in crate::hir_eval) struct LinearSolver {
    factors: Factors,
    _memory: (MemoryReservation, MemoryReservation),
}

impl LinearSolver {
    pub(in crate::hir_eval) fn solve(&self, rhs: V, eval: &mut Eval<'_>, span: Span) -> R<V> {
        let mut ctx = Ctx { eval, span };
        let value = match &self.factors {
            Factors::Lu(factor) => factor.solve(&rhs, &mut ctx),
            Factors::Qr(factor) => factor.solve(&rhs, &mut ctx),
            Factors::Cholesky { n, lower } => cholesky_solve(*n, lower, &rhs, &mut ctx),
        };
        package(value, &ctx)
    }
}

pub(in crate::hir_eval::math::linear) fn prepare(
    op: CoreOp,
    args: &[V],
    ctx: &mut Ctx<'_, '_>,
) -> Result<V> {
    let factors = match (op, args) {
        (CoreOp::LinLuSolver, [a]) => Factors::Lu(LowerUpper::retained(a, ctx)?),
        (CoreOp::LinQrSolver, [tolerance, a]) => {
            Factors::Qr(Householder::retained(tolerance, a, ctx)?)
        }
        (CoreOp::LinCholeskySolver, [a]) => {
            let (n, lower) = cholesky_factor(a, ctx, checkpoint(ctx))?;
            Factors::Cholesky { n, lower }
        }
        _ => return Err(ctx.invariant("invalid operands for checked linear solver construction")),
    };
    // Both the sealed object and its ordinary callable wrapper follow the
    // final Rc alias. The factor buffers themselves already carry their leases.
    let memory = (
        ctx.reserve::<LinearSolver>(1)?,
        ctx.reserve::<crate::hir_eval::value::Fun>(1)?,
    );
    Ok(function(Function::LinearSolver(Rc::new(LinearSolver {
        factors,
        _memory: memory,
    }))))
}

pub(super) fn cholesky(value: &V, ctx: &mut Ctx<'_, '_>) -> Result<V> {
    let (n, lower) = cholesky_factor(value, ctx, || Ok(()))?;
    lower.output(&[n, n], ctx)
}

fn cholesky_factor(
    value: &V,
    ctx: &mut Ctx<'_, '_>,
    mut checkpoint: impl FnMut() -> Result<()>,
) -> Result<(usize, Buffer)> {
    let matrix = Matrix::read(value, ctx)?;
    let n = matrix.square()?;
    ctx.iterations(n)?;
    charge(ctx, &[&[n, n], &[n, n, n]])?;
    let mut lower = Buffer::zeroed(ctx, matrix.dense.len())?;
    for i in 0..n {
        for j in 0..i {
            checkpoint()?;
            if real(matrix.get(i, j), ctx)? != real(matrix.get(j, i), ctx)? {
                return Err(Fault::NotPositiveDefinite(
                    "lin.cholesky requires a symmetric matrix",
                ));
            }
        }
    }
    for i in 0..n {
        for j in 0..=i {
            checkpoint()?;
            let original = real(matrix.get(i, j), ctx)?;
            let mut remaining = original;
            for k in 0..j {
                checkpoint()?;
                remaining =
                    bounded((-lower.cells[i * n + k]).mul_add(lower.cells[j * n + k], remaining))?;
            }
            lower.cells[i * n + j] = if i == j {
                // Compare to this original diagonal, not the global norm:
                // a scaled positive definite diagonal can span all of binary64.
                if remaining <= 0.0 || remaining / original <= relative_epsilon(n, n) {
                    return Err(Fault::NotPositiveDefinite(
                        "lin.cholesky encountered a nonpositive or numerically zero pivot",
                    ));
                }
                remaining.sqrt()
            } else {
                bounded(remaining / lower.cells[j * n + j])?
            };
        }
    }
    Ok((n, lower))
}

fn cholesky_solve(n: usize, lower: &Buffer, rhs: &V, ctx: &mut Ctx<'_, '_>) -> Result<V> {
    let rhs = Rhs::read(rhs, n, ctx)?;
    let cols = rhs.cols;
    let (shape, rank) = rhs.out_shape(n);
    ctx.volume(&shape[..rank])?;
    ctx.iterations(n)?;
    charge(ctx, &[&[n, n, cols, 2], &[n, cols]])?;
    let mut checkpoint = checkpoint(ctx);
    let mut out = Buffer::rhs_checked(ctx, &rhs, &mut checkpoint)?;
    let l = &lower.cells;
    for i in 0..n {
        for j in 0..cols {
            checkpoint()?;
            let mut x = out.cells[i * cols + j];
            for k in 0..i {
                checkpoint()?;
                x = bounded((-l[i * n + k]).mul_add(out.cells[k * cols + j], x))?;
            }
            out.cells[i * cols + j] = bounded(x / l[i * n + i])?;
        }
    }
    for i in (0..n).rev() {
        for j in 0..cols {
            checkpoint()?;
            let mut x = out.cells[i * cols + j];
            for k in i + 1..n {
                checkpoint()?;
                x = bounded((-l[k * n + i]).mul_add(out.cells[k * cols + j], x))?;
            }
            out.cells[i * cols + j] = bounded(x / l[i * n + i])?;
        }
    }
    out.output(&shape[..rank], ctx)
}
