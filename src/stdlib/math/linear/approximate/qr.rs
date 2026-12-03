//! Thin Householder QR and its full-column-rank least-squares solve.
use super::{
    bounded, charge, max_abs, negligible, Buffer, Ctx, Fault, Matrix, Result, Rhs, ScaledSquares,
};
use crate::hir_eval::{
    math::{linear::real, record},
    resources::MemoryReservation,
    Control, Eval, Span, V,
};

pub(super) struct Householder {
    factor: Buffer,
    heads: Vec<f64>,
    _heads_lease: MemoryReservation,
    m: usize,
    n: usize,
    scale: f64,
}

#[derive(Clone, Copy)]
enum Delta {
    Plain(f64),
    Scaled { amount: f64, scale: f64 },
}

impl Delta {
    fn read(len: usize, read: impl Fn(usize) -> (f64, f64)) -> Result<Self> {
        Self::read_checked(len, read, || Ok(()))
    }

    fn read_checked(
        len: usize,
        read: impl Fn(usize) -> (f64, f64),
        mut checkpoint: impl FnMut() -> Result<()>,
    ) -> Result<Self> {
        let mut dot = 0.0;
        for i in 0..len {
            checkpoint()?;
            let (v, x) = read(i);
            dot = v.mul_add(x, dot);
        }
        let twice = 2.0 * dot;
        if twice.is_finite() {
            return Ok(Self::Plain(twice));
        }
        // The transformation can be representable even when the dot
        // or its doubled value alone would overflow.
        let mut scale = 0.0_f64;
        for i in 0..len {
            checkpoint()?;
            scale = scale.max(read(i).1.abs());
        }
        let mut normal = 0.0;
        for i in 0..len {
            checkpoint()?;
            let (v, x) = read(i);
            normal = v.mul_add(x / scale, normal);
        }
        Ok(Self::Scaled {
            amount: 2.0 * normal,
            scale,
        })
    }

    fn apply(self, v: f64, value: f64) -> Result<f64> {
        if v == 0.0 {
            return Ok(value);
        }
        bounded(match self {
            Self::Plain(amount) => (-amount).mul_add(v, value),
            Self::Scaled { amount, scale } => (-amount).mul_add(v, value / scale) * scale,
        })
    }
}

fn coefficient(a: &[f64], n: usize, column: usize, head: f64, row: usize) -> f64 {
    if row == column {
        head
    } else {
        a[row * n + column]
    }
}

/// One stored reflector applies to every RHS column, in authored order.
struct Reflector<'a> {
    cells: &'a [f64],
    rows: usize,
    cols: usize,
    column: usize,
    head: f64,
}

impl Reflector<'_> {
    fn apply(
        self,
        rhs: &mut [f64],
        width: usize,
        mut checkpoint: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let start = self.column;
        let coef = |row| coefficient(self.cells, self.cols, start, self.head, row);
        for j in 0..width {
            let delta = Delta::read_checked(
                self.rows - start,
                |i| (coef(start + i), rhs[(start + i) * width + j]),
                &mut checkpoint,
            )?;
            for row in start..self.rows {
                checkpoint()?;
                let slot = &mut rhs[row * width + j];
                *slot = delta.apply(coef(row), *slot)?;
            }
        }
        Ok(())
    }
}

impl Householder {
    fn factor(a: &Matrix<'_>, rhs: Option<(&mut [f64], usize)>, ctx: &Ctx<'_, '_>) -> Result<Self> {
        Self::factor_buffer(a.rows, a.cols, Buffer::matrix(ctx, a)?, rhs, ctx)
    }

    fn factor_buffer(
        m: usize,
        n: usize,
        factor: Buffer,
        rhs: Option<(&mut [f64], usize)>,
        ctx: &Ctx<'_, '_>,
    ) -> Result<Self> {
        Self::factor_buffer_checked(m, n, factor, rhs, ctx, || Ok(()))
    }

    fn factor_buffer_checked(
        m: usize,
        n: usize,
        mut factor: Buffer,
        mut rhs: Option<(&mut [f64], usize)>,
        ctx: &Ctx<'_, '_>,
        mut checkpoint: impl FnMut() -> Result<()>,
    ) -> Result<Self> {
        let k = m.min(n);
        let scale = max_abs(&factor.cells, &mut checkpoint)?;
        let (mut heads, lease) = ctx.zeros(k, 0.0)?;
        let cells = &mut factor.cells;
        for (j, head) in heads.iter_mut().enumerate() {
            let mut squares = ScaledSquares::default();
            for i in j..m {
                checkpoint()?;
                squares.add(cells[i * n + j]);
            }
            if squares.scale == 0.0 {
                continue;
            }
            let scale = squares.scale;
            let norm = squares.sum.sqrt();
            let first = cells[j * n + j];
            let scaled_first = first / scale;
            // Work with a normalized unit reflector. Adding two
            // same-sign scaled numbers avoids cancellation and overflow.
            let scaled_head = scaled_first + norm.copysign(first);
            let length = (2.0 * norm * (norm + scaled_first.abs())).sqrt();
            *head = scaled_head / length;
            for i in j + 1..m {
                checkpoint()?;
                cells[i * n + j] = (cells[i * n + j] / scale) / length;
            }
            cells[j * n + j] = bounded(-(scale * norm).copysign(first))?;

            for column in j + 1..n {
                let delta = Delta::read_checked(
                    m - j,
                    |i| {
                        let row = j + i;
                        (
                            coefficient(cells, n, j, *head, row),
                            cells[row * n + column],
                        )
                    },
                    &mut checkpoint,
                )?;
                for row in j..m {
                    checkpoint()?;
                    let v = coefficient(cells, n, j, *head, row);
                    let slot = &mut cells[row * n + column];
                    *slot = delta.apply(v, *slot)?;
                }
            }
            if let Some((b, width)) = &mut rhs {
                Reflector {
                    cells,
                    rows: m,
                    cols: n,
                    column: j,
                    head: *head,
                }
                .apply(b, *width, &mut checkpoint)?;
            }
        }
        Ok(Self {
            factor,
            heads,
            _heads_lease: lease,
            m,
            n,
            scale,
        })
    }

    pub(super) fn retained(tol: &V, value: &V, ctx: &mut Ctx<'_, '_>) -> Result<Self> {
        let tolerance = least_squares_tolerance(tol, ctx)?;
        let a = least_squares_matrix(value, ctx)?;
        let (m, n) = (a.rows, a.cols);
        ctx.iterations(n)?;
        charge(ctx, &[&[m, n], &[m, n, n]])?;
        let mut checkpoint = super::checkpoint(ctx);
        let data = Buffer::matrix_checked(ctx, &a, &mut checkpoint)?;
        let factor = Self::factor_buffer_checked(m, n, data, None, ctx, &mut checkpoint)?;
        factor.full_rank(tolerance, &mut checkpoint)?;
        Ok(factor)
    }

    pub(super) fn solve(&self, b: &V, ctx: &mut Ctx<'_, '_>) -> Result<V> {
        let (m, n) = (self.m, self.n);
        let rhs = Rhs::read(b, m, ctx)?;
        let (shape, rank) = rhs.out_shape(n);
        let width = rhs.cols;
        let out_len = ctx.volume(&shape[..rank])?;
        if n == 0 {
            return Buffer::zeroed(ctx, 0)?.output(&shape[..rank], ctx);
        }
        ctx.iterations(n)?;
        charge(ctx, &[&[m, n, width, 2], &[n, n, width], &[m, width]])?;
        let mut checkpoint = super::checkpoint(ctx);
        let mut transformed = Buffer::rhs_checked(ctx, &rhs, &mut checkpoint)?;
        for (j, &head) in self.heads.iter().enumerate() {
            if head != 0.0 {
                Reflector {
                    cells: &self.factor.cells,
                    rows: m,
                    cols: n,
                    column: j,
                    head,
                }
                .apply(&mut transformed.cells, width, &mut checkpoint)?;
            }
        }
        let out = self.back_substitute(&transformed, width, out_len, ctx, checkpoint)?;
        drop(transformed);
        out.output(&shape[..rank], ctx)
    }

    fn full_rank(&self, tolerance: f64, mut checkpoint: impl FnMut() -> Result<()>) -> Result<()> {
        for i in 0..self.n {
            checkpoint()?;
            if negligible(self.factor.cells[i * self.n + i], self.scale, tolerance) {
                return Err(Fault::RankDeficient(
                    "lin.lstsq requires full column rank at the supplied tolerance",
                ));
            }
        }
        Ok(())
    }

    fn back_substitute(
        &self,
        transformed: &Buffer,
        width: usize,
        out_len: usize,
        ctx: &Ctx<'_, '_>,
        mut checkpoint: impl FnMut() -> Result<()>,
    ) -> Result<Buffer> {
        let n = self.n;
        let r = &self.factor.cells;
        let mut out = Buffer::zeroed(ctx, out_len)?;
        for i in (0..n).rev() {
            for j in 0..width {
                checkpoint()?;
                let mut value = transformed.cells[i * width + j];
                for k in i + 1..n {
                    checkpoint()?;
                    value = bounded((-r[i * n + k]).mul_add(out.cells[k * width + j], value))?;
                }
                out.cells[i * width + j] = bounded(value / r[i * n + i])?;
            }
        }
        Ok(out)
    }

    fn thin_q(&self, ctx: &Ctx<'_, '_>, len: usize) -> Result<Buffer> {
        let k = self.heads.len();
        let mut q = Buffer::zeroed(ctx, len)?;
        for i in 0..k {
            q.cells[i * k + i] = 1.0;
        }
        let cells = &self.factor.cells;
        for (j, &head) in self.heads.iter().enumerate().rev() {
            if head == 0.0 {
                continue;
            }
            // Q = H0 H1 ... H(k−1) I. Start from the right.
            for column in j..k {
                let delta = Delta::read(self.m - j, |i| {
                    let row = j + i;
                    (
                        coefficient(cells, self.n, j, head, row),
                        q.cells[row * k + column],
                    )
                })?;
                for row in j..self.m {
                    let v = coefficient(cells, self.n, j, head, row);
                    let slot = &mut q.cells[row * k + column];
                    *slot = delta.apply(v, *slot)?;
                }
            }
        }
        Ok(q)
    }
}

pub(super) fn decompose(value: &V, ctx: &mut Ctx<'_, '_>) -> Result<V> {
    let a = Matrix::read(value, ctx)?;
    let (m, n) = (a.rows, a.cols);
    let k = m.min(n);
    let qshape = [m, k];
    let rshape = [k, n];
    let qlen = ctx.volume(&qshape)?;
    let rlen = ctx.volume(&rshape)?;
    ctx.iterations(k)?;
    charge(ctx, &[&[m, n], &[m, n, k], &[m, k, k], &[qlen], &[rlen]])?;
    let factor = Householder::factor(&a, None, ctx)?;
    let q = factor.thin_q(ctx, qlen)?;
    let mut r = Buffer::zeroed(ctx, rlen)?;
    for i in 0..k {
        let row = i * n + i..(i + 1) * n;
        r.cells[row.clone()].copy_from_slice(&factor.factor.cells[row]);
    }
    drop(factor);
    record(
        [
            ("q", q.output(&qshape, ctx)?),
            ("r", r.output(&rshape, ctx)?),
        ],
        ctx.span,
    )
    .map_err(Into::into)
}

fn least_squares_tolerance(tol: &V, ctx: &Ctx<'_, '_>) -> Result<f64> {
    let tolerance = real(tol.clone(), ctx)?;
    if !(0.0 < tolerance && tolerance < 1.0) {
        return Err(Fault::BadTolerance(
            "lin.lstsq tolerance must be strictly between zero and one",
        ));
    }
    Ok(tolerance)
}

fn least_squares_matrix<'a>(a: &'a V, ctx: &Ctx<'_, '_>) -> Result<Matrix<'a>> {
    let a = Matrix::read(a, ctx)?;
    if a.rows < a.cols {
        return Err(Fault::BadShape(
            "lin.lstsq requires at least as many rows as columns",
        ));
    }
    Ok(a)
}

pub(super) fn least_squares(tol: &V, a: &V, b: &V, ctx: &mut Ctx<'_, '_>) -> Result<V> {
    let tolerance = least_squares_tolerance(tol, ctx)?;
    let a = least_squares_matrix(a, ctx)?;
    let (m, n) = (a.rows, a.cols);
    let rhs = Rhs::read(b, m, ctx)?;
    let (shape, rank) = rhs.out_shape(n);
    let width = rhs.cols;
    let out_len = ctx.volume(&shape[..rank])?;
    // Avoid walking the potentially huge leading dimension of an empty view.
    if n == 0 {
        return Buffer::zeroed(ctx, 0)?.output(&shape[..rank], ctx);
    }
    ctx.iterations(n)?;
    charge(
        ctx,
        &[
            &[m, n],
            &[m, n, n],
            &[m, n, width, 2],
            &[n, n, width],
            &[m, width],
        ],
    )?;
    let mut transformed = Buffer::rhs(ctx, &rhs)?;
    let factor = Householder::factor(&a, Some((&mut transformed.cells, width)), ctx)?;
    factor.full_rank(tolerance, || Ok(()))?;
    let out = factor.back_substitute(&transformed, width, out_len, ctx, || Ok(()))?;
    drop(factor);
    drop(transformed);
    out.output(&shape[..rank], ctx)
}

pub(in crate::hir_eval) enum RegQrError {
    RankDeficient,
    Nonfinite,
    Host(Control),
}

pub(in crate::hir_eval) struct RegQr {
    pub coef: Vec<f64>,
    pub invnorm: Vec<f64>,
    _coef_memory: MemoryReservation,
    _diag_memory: MemoryReservation,
}

/// Solve a real design matrix and optionally compute the row norms of
/// the triangular inverse. No normal equations are formed.
#[allow(clippy::too_many_arguments)] // Checked operands, diagnostic context and SE policy.
pub(in crate::hir_eval) fn regression_fit(
    tolerance: f64,
    want_se: bool,
    rows: usize,
    cols: usize,
    x: &[f64],
    y: &[f64],
    eval: &mut Eval<'_>,
    span: Span,
) -> std::result::Result<RegQr, RegQrError> {
    let mut ctx = Ctx { eval, span };
    let solve = || -> Result<RegQr> {
        if cols == 0 || cols > rows || rows.checked_mul(cols) != Some(x.len()) || rows != y.len() {
            return Err(Fault::RankDeficient("incomplete regression design"));
        }
        ctx.iterations(cols)?;
        charge(
            &mut ctx,
            &[
                &[rows, cols, cols],
                &[rows, cols, 3],
                &[cols, cols, if want_se { cols } else { 0 }],
                &[cols, cols],
            ],
        )?;
        let mut work = Buffer::zeroed(&ctx, x.len())?;
        work.cells.copy_from_slice(x);
        let (mut rhs, _rhs_memory) = ctx.zeros(rows, 0.0)?;
        rhs.copy_from_slice(y);
        let factor = Householder::factor_buffer(rows, cols, work, Some((&mut rhs, 1)), &ctx)?;
        let r = &factor.factor.cells;
        for i in 0..cols {
            if negligible(r[i * cols + i], factor.scale, tolerance) {
                return Err(Fault::RankDeficient("rank-deficient regression design"));
            }
        }
        let backsolve = |target: &mut [f64], rhs: &dyn Fn(usize) -> f64| -> Result<()> {
            for i in (0..cols).rev() {
                let mut value = rhs(i);
                for k in i + 1..cols {
                    value = bounded((-r[i * cols + k]).mul_add(target[k], value))?;
                }
                target[i] = bounded(value / r[i * cols + i])?;
            }
            Ok(())
        };
        let (mut coef, coef_memory) = ctx.zeros(cols, 0.0)?;
        backsolve(&mut coef, &|i| rhs[i])?;
        let count = if want_se { cols } else { 0 };
        let (mut invnorm, diag_memory) = ctx.zeros(count, 0.0)?;
        if want_se {
            let (mut norms, _norms_memory) = ctx.zeros(count, (0.0, 0.0))?;
            let (mut column, _column_memory) = ctx.zeros(cols, 0.0)?;
            for j in 0..cols {
                backsolve(&mut column, &|i| if i == j { 1.0 } else { 0.0 })?;
                for ((scale, sum), &v) in norms.iter_mut().zip(&column) {
                    let mut accumulator = ScaledSquares {
                        scale: *scale,
                        sum: *sum,
                    };
                    accumulator.add(v);
                    *scale = accumulator.scale;
                    *sum = accumulator.sum;
                }
            }
            for (norm, (scale, sum)) in invnorm.iter_mut().zip(norms) {
                *norm = ScaledSquares { scale, sum }.norm()?;
            }
        }
        Ok(RegQr {
            coef,
            invnorm,
            _coef_memory: coef_memory,
            _diag_memory: diag_memory,
        })
    };
    let mut solve = solve;
    solve().map_err(|fault| match fault {
        Fault::RankDeficient(_) => RegQrError::RankDeficient,
        Fault::Host(control) => RegQrError::Host(control),
        _ => RegQrError::Nonfinite,
    })
}
