//! Checked real-symmetric spectrum. Householder reduction does not construct
//! an orthogonal matrix. Full QL may accumulate all vectors; indexed Sturm
//! bisection and inverse iteration only allocate the requested columns.
use super::{bounded, real, Ctx, Fault, Matrix, Result};
use crate::hir_eval::{resources::MemoryReservation, V};

const CHUNK: usize = 256;
const QL_STEPS: usize = 64;
const BISECT_STEPS: usize = 96;
const INVERSE_STEPS: usize = 12;

#[derive(Clone, Copy)]
pub(super) enum Selection {
    All,
    Inclusive { lo: usize, hi: usize },
}

impl Selection {
    fn indices(self, n: usize) -> Result<(usize, usize)> {
        match self {
            Self::All => Ok((0, n)),
            Self::Inclusive { lo, hi } if lo != 0 && lo <= hi && hi <= n => Ok((lo - 1, hi)),
            Self::Inclusive { .. } => Err(Fault::BadRange(
                "eigenvalue positions must form a nonempty one-based interval within the matrix",
            )),
        }
    }
}

struct Buffer {
    values: Vec<f64>,
    lease: MemoryReservation,
}

impl Buffer {
    fn new(ctx: &Ctx<'_, '_>, len: usize) -> Result<Self> {
        let (values, lease) = ctx.zeros(len, 0.0)?;
        Ok(Self { values, lease })
    }

    fn pack(self, ctx: &Ctx<'_, '_>, shape: &[usize]) -> Result<V> {
        ctx.real_array(shape, self.values, self.lease)
    }
}

/// Poll and charge before each bounded block of native scalar work.
fn blocks(
    ctx: &mut Ctx<'_, '_>,
    len: usize,
    mut run: impl FnMut(std::ops::Range<usize>) -> Result<()>,
) -> Result<()> {
    for start in (0..len).step_by(CHUNK) {
        let end = start.saturating_add(CHUNK).min(len);
        ctx.charge(end - start)?;
        run(start..end)?;
    }
    Ok(())
}

fn norm(ctx: &mut Ctx<'_, '_>, x: &[f64]) -> Result<f64> {
    let mut scale = 0.0_f64;
    let mut ssq = 1.0_f64;
    blocks(ctx, x.len(), |part| {
        for i in part {
            let a = x[i].abs();
            if a > scale {
                ssq = 1.0 + ssq * (scale / a).powi(2);
                scale = a;
            } else if a != 0.0 {
                ssq += (a / scale).powi(2);
            }
        }
        Ok(())
    })?;
    bounded(scale * ssq.sqrt())
}

struct Reduction {
    diag: Buffer,
    off: Buffer,
    /// Scaled lower triangle and the completed Householder vector columns.
    reflectors: Option<Buffer>,
    scale: f64,
    diagonal: bool,
}

fn input(matrix: &Matrix<'_>, ctx: &mut Ctx<'_, '_>) -> Result<Reduction> {
    let n = matrix.rows;
    let mut max = 0.0_f64;
    let mut diagonal = true;
    let mut d = Buffer::new(ctx, n)?;
    let e = Buffer::new(ctx, n)?;
    // Compare the actual stored entries before any scaling; a rounded
    // comparison could wrongly accept unequal tiny values next to large ones.
    for i in 0..n {
        ctx.charge(1)?;
        let x = real(matrix.get(i, i), ctx)?;
        max = max.max(x.abs());
        d.values[i] = x;
        for start in (0..i).step_by(CHUNK) {
            let stop = start.saturating_add(CHUNK).min(i);
            ctx.charge(stop - start)?;
            for j in start..stop {
                let x = real(matrix.get(i, j), ctx)?;
                let y = real(matrix.get(j, i), ctx)?;
                if x != y {
                    return Err(Fault::NonSymmetric(
                        "real symmetric decomposition requires equal mirrored matrix entries",
                    ));
                }
                max = max.max(x.abs());
                diagonal &= x == 0.0;
            }
        }
    }
    if diagonal || n == 2 {
        // Exact diagonal readout preserves finite isolated values even when
        // their magnitudes differ by more than the binary64 dynamic range.
        // The analytic size-two case likewise needs no reflector storage.
        return Ok(Reduction {
            diag: d,
            off: e,
            reflectors: None,
            scale: if diagonal { 1.0 } else { max },
            diagonal,
        });
    }
    let mut a = Buffer::new(ctx, ctx.volume(&[n, n])?)?;
    for i in 0..n {
        for start in (0..=i).step_by(CHUNK) {
            let stop = start.saturating_add(CHUNK).min(i + 1);
            ctx.charge(stop - start)?;
            for j in start..stop {
                a.values[i * n + j] = real(matrix.get(i, j), ctx)? / max;
            }
        }
    }
    Ok(Reduction {
        diag: d,
        off: e,
        reflectors: Some(a),
        scale: max,
        diagonal,
    })
}

fn reduce(red: &mut Reduction, ctx: &mut Ctx<'_, '_>) -> Result<()> {
    let n = red.diag.values.len();
    let Some(a) = &mut red.reflectors else {
        return Ok(());
    };
    ctx.iterations(n.saturating_sub(2))?;
    let mut u = Buffer::new(ctx, n)?;
    let mut y = Buffer::new(ctx, n)?;
    for k in 0..n.saturating_sub(2) {
        let first = k + 1;
        let m = n - first;
        let av = &mut a.values;
        blocks(ctx, m, |part| {
            for i in part {
                u.values[i] = av[(first + i) * n + k];
            }
            Ok(())
        })?;
        let u = &mut u.values[..m];
        if norm(ctx, &u[1..])? == 0.0 {
            red.off.values[k] = u[0];
            blocks(ctx, m, |part| {
                for i in part {
                    av[(first + i) * n + k] = 0.0;
                }
                Ok(())
            })?;
            continue;
        }
        let scale = norm(ctx, u)?;
        let signed = scale.copysign(u[0]);
        red.off.values[k] = -signed;
        // Divide by the norm before adding the first entry: this also
        // normalizes a subnormal column without squaring it or overflowing.
        blocks(ctx, m, |part| {
            for i in part {
                u[i] /= scale;
            }
            Ok(())
        })?;
        u[0] += 1.0_f64.copysign(signed);
        let unit = norm(ctx, u)?;
        blocks(ctx, m, |part| {
            for i in part {
                u[i] /= unit;
                y.values[i] = 0.0;
            }
            Ok(())
        })?;
        // y = A u. Traverse stored rows contiguously; feed the mirrored
        // contribution through y rather than materializing the upper triangle.
        for i in 0..m {
            let row = (first + i) * n + first;
            blocks(ctx, i + 1, |part| {
                for j in part {
                    let x = av[row + j];
                    y.values[i] += x * u[j];
                    if j != i {
                        y.values[j] += x * u[i];
                    }
                }
                Ok(())
            })?;
        }
        let mut projection = 0.0;
        blocks(ctx, m, |part| {
            for i in part {
                projection += u[i] * y.values[i];
            }
            Ok(())
        })?;
        blocks(ctx, m, |part| {
            for i in part {
                y.values[i] = 2.0 * (y.values[i] - projection * u[i]);
            }
            Ok(())
        })?;
        // H A H = A - u wᵀ - w uᵀ, w = 2 (A u - (uᵀ A u) u).
        for i in 0..m {
            let row = (first + i) * n + first;
            blocks(ctx, i + 1, |part| {
                for j in part {
                    av[row + j] -= u[i] * y.values[j] + y.values[i] * u[j];
                }
                Ok(())
            })?;
            av[(first + i) * n + k] = u[i];
        }
    }
    if n >= 2 {
        red.off.values[n - 2] = bounded(a.values[(n - 1) * n + n - 2])?;
    }
    blocks(ctx, n, |part| {
        for i in part {
            red.diag.values[i] = bounded(a.values[i * n + i])?;
        }
        Ok(())
    })
}

/// Shifted implicit QL on a real symmetric tridiagonal. At entry, off[i]
/// couples diagonal entries i and i+1; the last slot is a sentinel. If
/// requested, columns of the returned row-major n×n matrix are eigenvectors.
pub(super) fn diagonalize_tridiagonal(
    ctx: &mut Ctx<'_, '_>,
    diag: &mut [f64],
    off: &mut [f64],
    mut vectors: Option<&mut [f64]>,
) -> Result<()> {
    let n = diag.len();
    if off.len() != n
        || vectors
            .as_ref()
            .is_some_and(|v| n.checked_mul(n) != Some(v.len()))
    {
        return Err(ctx.invariant("symmetric tridiagonal workspace shape mismatch"));
    }
    if n == 0 {
        return Ok(());
    }
    off[n - 1] = 0.0;
    blocks(ctx, n, |part| {
        for i in part {
            bounded(diag[i])?;
            bounded(off[i])?;
        }
        Ok(())
    })?;
    if let Some(v) = &mut vectors {
        blocks(ctx, v.len(), |part| {
            for i in part {
                v[i] = f64::from(i / n == i % n);
            }
            Ok(())
        })?;
    }
    let mut steps = 0;
    for l in 0..n {
        let mut iterations = 0;
        loop {
            let mut m = l;
            while m + 1 < n {
                // The safe minimum ensures the negligible test cannot
                // underflow in the region where the shifted solve divides.
                ctx.charge(1)?;
                let threshold = (f64::EPSILON * diag[m].abs() + f64::EPSILON * diag[m + 1].abs())
                    .max(f64::MIN_POSITIVE);
                if off[m].abs() <= threshold {
                    break;
                }
                m += 1;
            }
            if m == l {
                break;
            }
            iterations += 1;
            if iterations > QL_STEPS {
                return Err(Fault::NoConverge(
                    "symmetric tridiagonal QL did not converge",
                ));
            }
            steps += 1;
            ctx.iterations(steps)?;
            let mut g = (0.5 * diag[l + 1] - 0.5 * diag[l]) / off[l];
            let r = g.hypot(1.0);
            g = diag[m] - diag[l] + off[l] / (g + r.copysign(g));
            let (mut s, mut c, mut p) = (1.0, 1.0, 0.0);
            let mut split = false;
            for i in (l..m).rev() {
                ctx.charge(1)?;
                let f = s * off[i];
                let b = c * off[i];
                let r = f.hypot(g);
                off[i + 1] = bounded(r)?;
                if r == 0.0 {
                    diag[i + 1] = bounded(diag[i + 1] - p)?;
                    off[m] = 0.0;
                    split = true;
                    break;
                }
                s = f / r;
                c = g / r;
                g = diag[i + 1] - p;
                let r = (diag[i] - g) * s + 2.0 * c * b;
                p = s * r;
                diag[i + 1] = bounded(g + p)?;
                g = c * r - b;
                if let Some(v) = &mut vectors {
                    blocks(ctx, n, |part| {
                        for j in part {
                            let a = v[j * n + i];
                            let b = v[j * n + i + 1];
                            v[j * n + i + 1] = s * a + c * b;
                            v[j * n + i] = c * a - s * b;
                        }
                        Ok(())
                    })?;
                }
            }
            if !split {
                diag[l] = bounded(diag[l] - p)?;
                off[l] = bounded(g)?;
                off[m] = 0.0;
            }
        }
    }
    for i in 0..n {
        let mut best = i;
        blocks(ctx, n - i - 1, |part| {
            for j in part {
                let j = j + i + 1;
                if diag[j] < diag[best] {
                    best = j;
                }
            }
            Ok(())
        })?;
        if best != i {
            diag.swap(i, best);
            if let Some(v) = &mut vectors {
                blocks(ctx, n, |part| {
                    for j in part {
                        v.swap(j * n + i, j * n + best);
                    }
                    Ok(())
                })?;
            }
        }
    }
    Ok(())
}

fn bounds(ctx: &mut Ctx<'_, '_>, d: &[f64], e: &[f64]) -> Result<(f64, f64, f64)> {
    let (mut lo, mut hi, mut emax) = (f64::INFINITY, f64::NEG_INFINITY, 0.0_f64);
    blocks(ctx, d.len(), |part| {
        for i in part {
            let prev = i.checked_sub(1).map_or(0.0, |j| e[j].abs());
            let next = e[i].abs();
            let radius = prev + next;
            lo = lo.min(d[i] - radius);
            hi = hi.max(d[i] + radius);
            emax = emax.max(next);
        }
        Ok(())
    })?;
    let widen = (8.0 * f64::EPSILON) * lo.abs().max(hi.abs()).max(1.0);
    Ok((
        lo - widen,
        hi + widen,
        (16.0 * f64::MIN_POSITIVE) * emax.powi(2).max(1.0),
    ))
}

fn sturm_count(
    ctx: &mut Ctx<'_, '_>,
    d: &[f64],
    e: &[f64],
    shift: f64,
    pivmin: f64,
) -> Result<usize> {
    let mut count = 0;
    let mut previous = 1.0;
    blocks(ctx, d.len(), |part| {
        for i in part {
            let square = i.checked_sub(1).map_or(0.0, |j| e[j] * e[j]);
            let mut pivot = (d[i] - shift) - square / previous;
            if pivot.abs() < pivmin {
                pivot = -pivmin;
            }
            count += usize::from(pivot <= 0.0);
            previous = pivot;
        }
        Ok(())
    })?;
    Ok(count)
}

fn selected(
    ctx: &mut Ctx<'_, '_>,
    red: &Reduction,
    first: usize,
    values: &mut [f64],
) -> Result<f64> {
    let d = &red.diag.values;
    let e = &red.off.values;
    let (initial_lo, initial_hi, pivmin) = bounds(ctx, d, e)?;
    let magnitude = initial_lo.abs().max(initial_hi.abs()).max(1.0);
    let epsilon = 4.0 * f64::EPSILON * magnitude;
    let mut last_lo = initial_lo;
    let mut last_value = initial_lo;
    let mut steps = 0_usize;
    for (i, value) in values.iter_mut().enumerate() {
        let k = first + i;
        let mut lo = last_lo;
        let mut hi = initial_hi;
        for _ in 0..BISECT_STEPS {
            if hi - lo <= epsilon {
                break;
            }
            steps += 1;
            ctx.iterations(steps)?;
            let x = lo + 0.5 * (hi - lo);
            if x == lo || x == hi {
                break;
            }
            if sturm_count(ctx, d, e, x, pivmin)? <= k {
                lo = x;
            } else {
                hi = x;
            }
        }
        if hi - lo > epsilon {
            return Err(Fault::NoConverge(
                "selected symmetric eigenvalue bisection did not converge",
            ));
        }
        // A lower bound of kth root is also a lower bound of its successor.
        last_lo = lo;
        let estimate = bounded(lo + 0.5 * (hi - lo))?;
        // Nearly coincident ranks can have overlapping terminal brackets.
        // The earlier root is ordered, so its midpoint cannot exceed the
        // current root by more than its own bisection error. Do not publish
        // a descending pair due to differently rounded terminal midpoints.
        *value = last_value.max(estimate);
        last_value = *value;
    }
    Ok(magnitude)
}

struct Inverse {
    d: Buffer,
    l: Buffer,
    u: Buffer,
    u2: Buffer,
    x: Buffer,
    swap: Vec<bool>,
    _swap_lease: MemoryReservation,
}

impl Inverse {
    fn new(ctx: &Ctx<'_, '_>, n: usize) -> Result<Self> {
        let (swap, _swap_lease) = ctx.zeros(n, false)?;
        Ok(Self {
            d: Buffer::new(ctx, n)?,
            l: Buffer::new(ctx, n)?,
            u: Buffer::new(ctx, n)?,
            u2: Buffer::new(ctx, n)?,
            x: Buffer::new(ctx, n)?,
            swap,
            _swap_lease,
        })
    }

    /// Partial-pivoted tridiagonal LU: an adjacent row interchange creates
    /// precisely one additional superdiagonal. Guard tiny pivots after the
    /// interchange so exact/repeated shifts do not divide by zero.
    fn factor(
        &mut self,
        ctx: &mut Ctx<'_, '_>,
        d: &[f64],
        e: &[f64],
        shift: f64,
        tiny: f64,
    ) -> Result<()> {
        let n = d.len();
        let (ld, ll, lu, lu2) = (
            &mut self.d.values,
            &mut self.l.values,
            &mut self.u.values,
            &mut self.u2.values,
        );
        blocks(ctx, n, |part| {
            for i in part {
                ld[i] = d[i] - shift;
                ll[i] = e[i];
                lu[i] = e[i];
                lu2[i] = 0.0;
                self.swap[i] = false;
            }
            Ok(())
        })?;
        let safe = |v: f64| {
            if v.abs() < tiny {
                tiny.copysign(v)
            } else {
                v
            }
        };
        blocks(ctx, n - 1, |part| {
            for i in part {
                if ld[i].abs() >= ll[i].abs() {
                    ld[i] = safe(ld[i]);
                    let factor = ll[i] / ld[i];
                    ll[i] = factor;
                    ld[i + 1] -= factor * lu[i];
                } else {
                    let factor = ld[i] / ll[i];
                    ld[i] = ll[i];
                    ll[i] = factor;
                    let saved = lu[i];
                    lu[i] = ld[i + 1];
                    ld[i + 1] = saved - factor * ld[i + 1];
                    if i + 2 < n {
                        lu2[i] = lu[i + 1];
                        lu[i + 1] *= -factor;
                    }
                    self.swap[i] = true;
                }
            }
            Ok(())
        })?;
        ld[n - 1] = safe(ld[n - 1]);
        Ok(())
    }

    fn solve(&mut self, ctx: &mut Ctx<'_, '_>) -> Result<()> {
        let x = &mut self.x.values;
        let n = x.len();
        blocks(ctx, n - 1, |part| {
            for i in part {
                if self.swap[i] {
                    x.swap(i, i + 1);
                }
                x[i + 1] -= self.l.values[i] * x[i];
            }
            Ok(())
        })?;
        blocks(ctx, n, |part| {
            for rev in part {
                let i = n - 1 - rev;
                let a = x.get(i + 1).map_or(0.0, |v| self.u.values[i] * v);
                let b = x.get(i + 2).map_or(0.0, |v| self.u2.values[i] * v);
                x[i] = bounded((x[i] - a - b) / self.d.values[i])?;
            }
            Ok(())
        })
    }
}

fn seed(ctx: &mut Ctx<'_, '_>, x: &mut [f64], mut state: u64) -> Result<()> {
    blocks(ctx, x.len(), |part| {
        for i in part {
            // Repeatable signs/mantissas, independently keyed by each
            // selected column; never rely on a single coordinate seed.
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let z = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            x[i] = ((z ^ (z >> 31)) >> 11) as f64 / ((1_u64 << 53) as f64) - 0.5;
        }
        Ok(())
    })
}

fn selected_vectors(
    ctx: &mut Ctx<'_, '_>,
    red: &Reduction,
    eigenvalues: &[f64],
    magnitude: f64,
    vectors: &mut [f64],
) -> Result<()> {
    let d = &red.diag.values;
    let e = &red.off.values;
    let n = d.len();
    let width = eigenvalues.len();
    let mut inverse = Inverse::new(ctx, n)?;
    let tiny = f64::EPSILON * magnitude;
    let strict = 32.0 * tiny * (n as f64).sqrt();
    let mut work_steps = 0;
    for (col, &lambda) in eigenvalues.iter().enumerate() {
        let mut converged = false;
        for retry in 0..3_u64 {
            let offset = (4.0 + 4.0 * retry as f64) * tiny;
            let shift = if (col + retry as usize) % 2 == 0 {
                lambda + offset
            } else {
                lambda - offset
            };
            inverse.factor(ctx, d, e, shift, tiny)?;
            seed(
                ctx,
                &mut inverse.x.values,
                (col as u64).wrapping_mul(7).wrapping_add(retry),
            )?;
            for _ in 0..INVERSE_STEPS {
                work_steps += 1;
                ctx.iterations(work_steps)?;
                inverse.solve(ctx)?;
                let x = &mut inverse.x.values;
                let gained = norm(ctx, x)?;
                if gained == 0.0 {
                    break;
                }
                blocks(ctx, n, |part| {
                    for i in part {
                        x[i] /= gained;
                    }
                    Ok(())
                })?;
                // Two modified Gram–Schmidt sweeps. Keep distinct vectors
                // for a repeated or tightly clustered selected eigenvalue.
                for _ in 0..2 {
                    for prev in 0..col {
                        let mut dot = 0.0;
                        blocks(ctx, n, |part| {
                            for i in part {
                                dot += x[i] * vectors[i * width + prev];
                            }
                            Ok(())
                        })?;
                        blocks(ctx, n, |part| {
                            for i in part {
                                x[i] -= dot * vectors[i * width + prev];
                            }
                            Ok(())
                        })?;
                    }
                }
                let length = norm(ctx, x)?;
                if length <= 32.0 * f64::EPSILON {
                    break;
                }
                blocks(ctx, n, |part| {
                    for i in part {
                        x[i] /= length;
                    }
                    Ok(())
                })?;
                let mut residual_sq = 0.0;
                blocks(ctx, n, |part| {
                    for i in part {
                        let left = i.checked_sub(1).map_or(0.0, |j| e[j] * x[j]);
                        let right = x.get(i + 1).map_or(0.0, |v| e[i] * v);
                        let residual = (d[i] - lambda) * x[i] + left + right;
                        residual_sq += residual * residual;
                    }
                    Ok(())
                })?;
                if residual_sq.sqrt() <= strict {
                    blocks(ctx, n, |part| {
                        for i in part {
                            vectors[i * width + col] = x[i];
                        }
                        Ok(())
                    })?;
                    converged = true;
                    break;
                }
            }
            if converged {
                break;
            }
        }
        if !converged {
            return Err(Fault::NoConverge(
                "selected symmetric inverse iteration did not converge",
            ));
        }
    }
    Ok(())
}

fn back_transform(
    ctx: &mut Ctx<'_, '_>,
    red: &Reduction,
    width: usize,
    vectors: &mut [f64],
) -> Result<()> {
    let n = red.diag.values.len();
    if let Some(a) = &red.reflectors {
        for k in (0..n.saturating_sub(2)).rev() {
            let rows = n - k - 1;
            for col in 0..width {
                let mut dot = 0.0;
                blocks(ctx, rows, |part| {
                    for i in part {
                        let i = i + k + 1;
                        dot += a.values[i * n + k] * vectors[i * width + col];
                    }
                    Ok(())
                })?;
                let dot = 2.0 * dot;
                blocks(ctx, rows, |part| {
                    for i in part {
                        let i = i + k + 1;
                        vectors[i * width + col] -= dot * a.values[i * n + k];
                    }
                    Ok(())
                })?;
            }
        }
    }
    for col in 0..width {
        let mut leading = 0.0_f64;
        blocks(ctx, n, |part| {
            for i in part {
                let v = bounded(vectors[i * width + col])?;
                if v.abs() > leading.abs() {
                    leading = v;
                }
            }
            Ok(())
        })?;
        if leading < 0.0 {
            blocks(ctx, n, |part| {
                for i in part {
                    vectors[i * width + col] = -vectors[i * width + col];
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}

/// Stable terminal two-by-two solve. Use the compensated determinant
/// divided by the larger-magnitude root for the other root. Form the
/// determinant quotient directly in original units: two scaled products
/// would otherwise underflow even when the desired small root is finite.
fn terminal_roots(raw_a: f64, raw_b: f64, raw_c: f64, scale: f64) -> ([f64; 2], f64) {
    let (a, b, c) = (raw_a / scale, raw_b / scale, raw_c / scale);
    let mid = 0.5 * a + 0.5 * c;
    let radius = (0.5 * a - 0.5 * c).hypot(b);
    let smaller = |larger: f64| {
        let (d, ratio) = if a.abs() >= c.abs() {
            (raw_c, a / larger)
        } else {
            (raw_a, c / larger)
        };
        let ratio_b = b / larger;
        let product_b = raw_b * ratio_b;
        d.mul_add(ratio, -product_b) - raw_b.mul_add(ratio_b, -product_b)
    };
    if b == 0.0 {
        ([raw_a.min(raw_c), raw_a.max(raw_c)], a.max(c))
    } else if mid >= 0.0 {
        let hi = mid + radius;
        ([smaller(hi), hi * scale], hi)
    } else {
        let lo = mid - radius;
        let small = smaller(lo);
        ([lo * scale, small], small / scale)
    }
}

fn two_by_two(
    ctx: &mut Ctx<'_, '_>,
    input: &Matrix<'_>,
    scale: f64,
    first: usize,
    values: &mut [f64],
    mut vectors: Option<&mut [f64]>,
) -> Result<()> {
    ctx.charge(3 + values.len())?;
    let raw_a = real(input.get(0, 0), ctx)?;
    let raw_b = real(input.get(1, 0), ctx)?;
    let raw_c = real(input.get(1, 1), ctx)?;
    let (a, b, c) = (raw_a / scale, raw_b / scale, raw_c / scale);
    let (roots, hi) = terminal_roots(raw_a, raw_b, raw_c, scale);
    let k = values.len();
    for (slot, value) in values.iter_mut().zip(&roots[first..first + k]) {
        *slot = bounded(*value)?;
    }
    if let Some(v) = &mut vectors {
        let (x, y) = if b == 0.0 {
            if raw_a <= raw_c {
                (0.0, 1.0)
            } else {
                (1.0, 0.0)
            }
        } else if (hi - a).abs() >= (hi - c).abs() {
            (b, hi - a)
        } else {
            (hi - c, b)
        };
        let length = x.hypot(y);
        let highs = [x / length, y / length];
        let lows = [-highs[1], highs[0]];
        let cols = [lows, highs];
        for col in 0..k {
            v[col] = cols[first + col][0];
            v[k + col] = cols[first + col][1];
        }
    }
    Ok(())
}

fn diagonal_output(
    ctx: &mut Ctx<'_, '_>,
    diag: &[f64],
    first: usize,
    end: usize,
    values: &mut [f64],
    mut vectors: Option<&mut [f64]>,
) -> Result<()> {
    let n = diag.len();
    let k = end - first;
    // Selection on a diagonal never constructs an n×n eigensystem. Keep a
    // deterministic basis at repeated values: lower original index first.
    let (mut used, _used_lease) = ctx.zeros(n, false)?;
    let reverse = n - first < end;
    let scan = if reverse { n - first } else { end };
    for at in 0..scan {
        let rank = if reverse { n - 1 - at } else { at };
        let mut best = None;
        blocks(ctx, n, |part| {
            for i in part {
                if !used[i]
                    && best.is_none_or(|old| {
                        if reverse {
                            diag[i] >= diag[old]
                        } else {
                            diag[i] < diag[old]
                        }
                    })
                {
                    best = Some(i);
                }
            }
            Ok(())
        })?;
        let i = best.ok_or_else(|| ctx.invariant("missing diagonal eigenvalue occurrence"))?;
        used[i] = true;
        if (first..end).contains(&rank) {
            let col = rank - first;
            values[col] = diag[i];
            if let Some(v) = &mut vectors {
                v[i * k + col] = 1.0;
            }
        }
    }
    Ok(())
}

fn solve(
    matrix: &V,
    selection: Selection,
    with_vectors: bool,
    ctx: &mut Ctx<'_, '_>,
) -> Result<(V, Option<V>)> {
    let matrix = Matrix::read(matrix, ctx)?;
    let n = matrix.square()?;
    let (first, end) = selection.indices(n)?;
    let k = end - first;
    let mut red = input(&matrix, ctx)?;
    let mut v = with_vectors
        .then(|| Buffer::new(ctx, ctx.volume(&[n, k])?))
        .transpose()?;
    let mut d = Buffer::new(ctx, ctx.volume(&[k])?)?;
    if red.diagonal {
        diagonal_output(
            ctx,
            &red.diag.values,
            first,
            end,
            &mut d.values,
            v.as_mut().map(|v| v.values.as_mut_slice()),
        )?;
    } else {
        if n == 2 {
            two_by_two(
                ctx,
                &matrix,
                red.scale,
                first,
                &mut d.values,
                v.as_mut().map(|v| v.values.as_mut_slice()),
            )?;
        } else {
            reduce(&mut red, ctx)?;
            match selection {
                Selection::All => {
                    diagonalize_tridiagonal(
                        ctx,
                        &mut red.diag.values,
                        &mut red.off.values,
                        v.as_mut().map(|v| v.values.as_mut_slice()),
                    )?;
                    blocks(ctx, n, |part| {
                        for i in part {
                            d.values[i] = red.diag.values[i];
                        }
                        Ok(())
                    })?;
                }
                Selection::Inclusive { .. } => {
                    let magnitude = selected(ctx, &red, first, &mut d.values)?;
                    if let Some(v) = &mut v {
                        selected_vectors(ctx, &red, &d.values, magnitude, &mut v.values)?;
                    }
                }
            }
            blocks(ctx, k, |part| {
                for i in part {
                    d.values[i] = bounded(d.values[i] * red.scale)?;
                }
                Ok(())
            })?;
        }
        if let Some(v) = &mut v {
            back_transform(ctx, &red, k, &mut v.values)?;
        }
    }
    // Don't keep scratch live during generic array packing.
    drop(red);
    let values = d.pack(ctx, &[k])?;
    let vectors = v.map(|v| v.pack(ctx, &[n, k])).transpose()?;
    Ok((values, vectors))
}

pub(super) fn eigenvalues(matrix: &V, selection: Selection, ctx: &mut Ctx<'_, '_>) -> Result<V> {
    solve(matrix, selection, false, ctx).map(|(d, _)| d)
}

pub(super) fn eigh(matrix: &V, selection: Selection, ctx: &mut Ctx<'_, '_>) -> Result<(V, V)> {
    let (d, v) = solve(matrix, selection, true, ctx)?;
    let v = v.ok_or_else(|| ctx.invariant("missing checked symmetric eigenvectors"))?;
    Ok((d, v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_by_two_preserves_small_finite_roots_and_singular_multiplicity() {
        let (roots, _) = terminal_roots(1e300, 1e100, 0.0, 1e300);
        assert!((roots[0] / -1e-100 - 1.0).abs() < 4.0 * f64::EPSILON);
        assert_eq!(roots[1], 1e300);

        let (roots, _) = terminal_roots(-1e300, 1e100, 0.0, 1e300);
        assert_eq!(roots[0], -1e300);
        assert!((roots[1] / 1e-100 - 1.0).abs() < 4.0 * f64::EPSILON);

        let limit = f64::MAX;
        let (roots, _) = terminal_roots(limit, limit, limit, limit);
        assert_eq!(roots[0], 0.0);
        // The caller checks finiteness only for requested roots.
        assert_eq!(roots[1], f64::INFINITY);
    }

    #[test]
    fn position_selection_never_wraps_and_all_accepts_empty() {
        assert_eq!(Selection::All.indices(0).ok(), Some((0, 0)));
        for (lo, hi) in [(0, 1), (2, 1), (3, usize::MAX)] {
            assert!(matches!(
                Selection::Inclusive { lo, hi }.indices(3),
                Err(Fault::BadRange(_))
            ));
        }
        assert_eq!(
            Selection::Inclusive { lo: 3, hi: 3 }.indices(3).ok(),
            Some((2, 3))
        );
    }
}
