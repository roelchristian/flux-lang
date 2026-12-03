//! Matrix-free symmetric Ritz estimates via restarted, fully reorthogonalized
//! Lanczos. Explicit residual checks validate the published pairs, not their
//! global order or whether the callable satisfies the linearity assumption.
use super::{
    bounded, exact_index, package, real, Ctx, Eval, Fault, Prim, Result, Span, Type, Vector, R, V,
};
use crate::hir_eval::{cancellation, error, math::natural, ordering, resources::MemoryReservation};

const MAX_BASIS: usize = 256;
const MAX_RESTARTS: usize = 256;
const CHUNK: usize = 1024;

struct Options {
    n: usize,
    k: usize,
    basis: usize,
    restarts: usize,
    tolerance: f64,
}

impl Options {
    fn read(n: &V, k: &V, opts: &V, ctx: &Ctx<'_, '_>) -> Result<Self> {
        let V::Record(opts) = opts else {
            return Err(ctx.invariant("checked lin.eigsh_apply requires an options record"));
        };
        let field = |label| {
            opts.field(label)
                .ok_or_else(|| ctx.invariant("missing checked lin.eigsh_apply option"))
        };
        let count = |v, message| exact_index(v).map_err(|_| Fault::BadRange(message));
        let n = count(
            n,
            "lin.eigsh_apply dimension is outside the supported range",
        )?;
        let k = count(
            k,
            "lin.eigsh_apply pair count is outside the supported range",
        )?;
        let basis = count(field("basis")?, "lin.eigsh_apply basis exceeds its bound")?;
        let restarts = count(
            field("max_restarts")?,
            "lin.eigsh_apply restart count exceeds its bound",
        )?;
        if k == 0 || k > n {
            return Err(Fault::BadRange("lin.eigsh_apply requires 1 <= K <= N"));
        }
        if !(2.min(n)..=MAX_BASIS.min(n)).contains(&basis) {
            return Err(Fault::BadRange(
                "lin.eigsh_apply basis must be between min(2,N) and min(256,N)",
            ));
        }
        if restarts > MAX_RESTARTS {
            return Err(Fault::BadRange(
                "lin.eigsh_apply max_restarts must not exceed 256",
            ));
        }
        let V::Real(tolerance) = *field("tolerance")? else {
            return Err(ctx.invariant("checked lin.eigsh_apply tolerance must be real"));
        };
        if !tolerance.is_finite() || tolerance <= 0.0 {
            return Err(Fault::BadTolerance(
                "lin.eigsh_apply tolerance must be finite and positive",
            ));
        }
        Ok(Self {
            n,
            k,
            basis,
            restarts,
            tolerance,
        })
    }
}

struct Reals {
    cells: Vec<f64>,
    lease: MemoryReservation,
}

impl Reals {
    fn zeros(len: usize, ctx: &mut Ctx<'_, '_>) -> Result<Self> {
        let lease = ctx.reserve::<f64>(len)?;
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(len)
            .map_err(|_| ctx.host("lin.eigsh_apply scratch allocation exceeded host resources"))?;
        while cells.len() < len {
            let count = CHUNK.min(len - cells.len());
            ctx.charge(count)?;
            cells.resize(cells.len() + count, 0.0);
        }
        Ok(Self { cells, lease })
    }

    fn publish(self, shape: &[usize], ctx: &Ctx<'_, '_>) -> Result<V> {
        ctx.real_array(shape, self.cells, self.lease)
    }
}

fn size(a: usize, b: usize, ctx: &Ctx<'_, '_>) -> Result<usize> {
    a.checked_mul(b)
        .ok_or_else(|| ctx.host("lin.eigsh_apply scratch dimensions exceed host limits"))
}

fn dot(a: &[f64], b: &[f64], ctx: &mut Ctx<'_, '_>) -> Result<f64> {
    let mut result = 0.0;
    for (left, right) in a.chunks(CHUNK).zip(b.chunks(CHUNK)) {
        ctx.charge(left.len())?;
        for (&x, &y) in left.iter().zip(right) {
            result = x.mul_add(y, result);
        }
    }
    bounded(result)
}

fn axpy(a: &mut [f64], s: f64, b: &[f64], ctx: &mut Ctx<'_, '_>) -> Result<()> {
    for (left, right) in a.chunks_mut(CHUNK).zip(b.chunks(CHUNK)) {
        ctx.charge(left.len())?;
        for (dest, &x) in left.iter_mut().zip(right) {
            *dest = bounded(s.mul_add(x, *dest))?;
        }
    }
    Ok(())
}

fn max_abs(a: &[f64], ctx: &mut Ctx<'_, '_>) -> Result<f64> {
    let mut result = 0.0_f64;
    for block in a.chunks(CHUNK) {
        ctx.charge(block.len())?;
        for &x in block {
            result = result.max(x.abs());
        }
    }
    Ok(result)
}

fn norm(a: &[f64], ctx: &mut Ctx<'_, '_>) -> Result<f64> {
    let max = max_abs(a, ctx)?;
    if max == 0.0 {
        return Ok(0.0);
    }
    let mut sum = 0.0;
    for block in a.chunks(CHUNK) {
        ctx.charge(block.len())?;
        for &x in block {
            let y = x / max;
            sum = y.mul_add(y, sum);
        }
    }
    bounded(max * sum.sqrt())
}

fn quotient(a: &mut [f64], scale: f64, ctx: &mut Ctx<'_, '_>) -> Result<()> {
    if scale != 0.0 {
        for block in a.chunks_mut(CHUNK) {
            ctx.charge(block.len())?;
            for x in block {
                *x = bounded(*x / scale)?;
            }
        }
    }
    Ok(())
}

fn copy(a: &mut [f64], b: &[f64], ctx: &mut Ctx<'_, '_>) -> Result<()> {
    for (out, input) in a.chunks_mut(CHUNK).zip(b.chunks(CHUNK)) {
        ctx.charge(out.len())?;
        out.copy_from_slice(input);
    }
    Ok(())
}

fn clear(a: &mut [f64], ctx: &mut Ctx<'_, '_>) -> Result<()> {
    for block in a.chunks_mut(CHUNK) {
        ctx.charge(block.len())?;
        block.fill(0.0);
    }
    Ok(())
}

fn orthogonalize(
    a: &mut [f64],
    previous: &[f64],
    current: &[f64],
    ctx: &mut Ctx<'_, '_>,
) -> Result<()> {
    let n = a.len();
    for _ in 0..2 {
        for direction in previous.chunks_exact(n).chain(current.chunks_exact(n)) {
            let projection = dot(a, direction, ctx)?;
            axpy(a, -projection, direction, ctx)?;
        }
    }
    Ok(())
}

fn normalize(a: &mut [f64], previous: &[f64], ctx: &mut Ctx<'_, '_>) -> Result<bool> {
    orthogonalize(a, previous, &[], ctx)?;
    let magnitude = norm(a, ctx)?;
    if magnitude <= 16.0 * f64::EPSILON {
        return Ok(false);
    }
    quotient(a, magnitude, ctx)?;
    Ok(true)
}

fn mixed_bits(state: &mut u64) -> f64 {
    // Reproducible, entirely internal initial directions, with no user RNG
    // state. A particular spectrum is never promised to meet these starts.
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^= z >> 31;
    (z >> 11) as f64 * (2.0 / (1_u64 << 53) as f64) - 1.0
}

fn initial(
    a: &mut [f64],
    previous: &[f64],
    generation: usize,
    ctx: &mut Ctx<'_, '_>,
) -> Result<()> {
    let mut seed = 0xd1b54a32d192ed03 ^ (generation as u64);
    for block in a.chunks_mut(CHUNK) {
        ctx.charge(block.len())?;
        for v in block {
            *v = mixed_bits(&mut seed);
        }
    }
    if normalize(a, previous, ctx)? {
        return Ok(());
    }
    // A deterministic canonical direction can survive if the seeded vector
    // landed entirely in the already locked subspace.
    for i in 0..a.len() {
        clear(a, ctx)?;
        a[i] = 1.0;
        if normalize(a, previous, ctx)? {
            return Ok(());
        }
    }
    Err(Fault::NoConverge(
        "lin.eigsh_apply could not construct another independent direction",
    ))
}

fn sign(a: &mut [f64], ctx: &mut Ctx<'_, '_>) -> Result<()> {
    let mut max = 0.0_f64;
    let mut negate = false;
    for block in a.chunks(CHUNK) {
        ctx.charge(block.len())?;
        for &x in block {
            if x.abs() > max {
                max = x.abs();
                negate = x.is_sign_negative();
            }
        }
    }
    if negate {
        quotient(a, -1.0, ctx)?;
    }
    Ok(())
}

struct Krylov {
    q: Reals,
    w: Reals,
    candidate: Reals,
    diag: Reals,
    off: Reals,
    projected_vectors: Reals,
    scale: f64,
}

enum Projection {
    Extend,
    Complete(usize),
}

impl Krylov {
    fn new(n: usize, width: usize, ctx: &mut Ctx<'_, '_>) -> Result<Self> {
        Ok(Self {
            q: Reals::zeros(size(n, width, ctx)?, ctx)?,
            w: Reals::zeros(n, ctx)?,
            candidate: Reals::zeros(n, ctx)?,
            diag: Reals::zeros(width, ctx)?,
            off: Reals::zeros(width, ctx)?,
            projected_vectors: Reals::zeros(size(width, width, ctx)?, ctx)?,
            scale: 0.0,
        })
    }

    fn restart(&mut self, ctx: &mut Ctx<'_, '_>) -> Result<()> {
        let n = self.candidate.cells.len();
        self.scale = 0.0;
        copy(&mut self.q.cells[..n], &self.candidate.cells, ctx)
    }

    fn basis_column(
        &mut self,
        previous: &[f64],
        j: usize,
        width: usize,
        ctx: &mut Ctx<'_, '_>,
    ) -> Result<Projection> {
        let n = self.candidate.cells.len();
        let end = (j + 1) * n;
        let (basis, tail) = self.q.cells.split_at_mut(end);
        let q = &basis[j * n..end];
        let w = &mut self.w.cells;
        let current_scale = max_abs(w, ctx)?;
        if current_scale > self.scale {
            // Keep the complete projected matrix in common scaled units,
            // without overflowing beta or alpha on huge Aq.
            let ratio = self.scale / current_scale;
            ctx.charge(2 * j)?;
            for i in 0..j {
                self.diag.cells[i] *= ratio;
                self.off.cells[i] *= ratio;
            }
            self.scale = current_scale;
        }
        quotient(w, self.scale, ctx)?;
        let alpha = dot(q, w, ctx)?;
        self.diag.cells[j] = alpha;
        self.off.cells[j] = 0.0;
        if j + 1 == width {
            return Ok(Projection::Complete(width));
        }
        if j != 0 {
            axpy(w, -self.off.cells[j - 1], &basis[(j - 1) * n..j * n], ctx)?;
        }
        axpy(w, -alpha, q, ctx)?;
        orthogonalize(w, previous, basis, ctx)?;
        let beta = norm(w, ctx)?;
        if beta <= 16.0 * f64::EPSILON * (n as f64).sqrt() {
            // Invariant subspace or near-breakdown, not certification of
            // any target eigenvalue. Verify the resulting Ritz pair.
            return Ok(Projection::Complete(j + 1));
        }
        self.off.cells[j] = beta;
        quotient(w, beta, ctx)?;
        copy(&mut tail[..n], w, ctx)?;
        Ok(Projection::Extend)
    }

    fn candidate(
        &mut self,
        previous: &[f64],
        active: usize,
        ctx: &mut Ctx<'_, '_>,
    ) -> Result<bool> {
        let vectors = &mut self.projected_vectors.cells[..active * active];
        super::spectrum::diagonalize_tridiagonal(
            ctx,
            &mut self.diag.cells[..active],
            &mut self.off.cells[..active],
            Some(vectors),
        )?;
        let q = &mut self.candidate.cells;
        let n = q.len();
        clear(q, ctx)?;
        for (j, direction) in self.q.cells[..active * n].chunks_exact(n).enumerate() {
            axpy(q, vectors[j * active], direction, ctx)?;
        }
        if !normalize(q, previous, ctx)? {
            return Ok(false);
        }
        sign(q, ctx)?;
        Ok(true)
    }

    fn verified_pair(&mut self, ctx: &mut Ctx<'_, '_>) -> Result<(f64, f64)> {
        let q = &self.candidate.cells;
        let w = &mut self.w.cells;
        let scale = max_abs(w, ctx)?;
        quotient(w, scale, ctx)?;
        let rayleigh = dot(q, w, ctx)?;
        axpy(w, -rayleigh, q, ctx)?;
        let lambda = bounded(rayleigh * scale)?;
        let residual = bounded(norm(w, ctx)? * scale)?;
        Ok((lambda, residual))
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Basis(usize),
    VerifyRitz,
}

struct Solver {
    options: Options,
    vector_cells: usize,
    callback: V,
    signature: Type,
    span: Span,
    matvecs: usize,
    next: usize,
    restart: usize,
    locked: Reals,
    pairs: Reals,
    residuals: Reals,
    kernel: Krylov,
    _storage: MemoryReservation,
}

/// A passive demand contains only the next vector and its unique resume
/// owner. Neither transition can evaluate the callback or borrow an Eval
/// across stages. The ordinary driver and VM both consume this protocol.
pub(in crate::hir_eval) enum OperatorStep {
    Done(V),
    Call {
        argument: V,
        pending: OperatorPending,
    },
}

pub(in crate::hir_eval) struct OperatorPending {
    solver: Box<Solver>,
    phase: Phase,
}

impl OperatorPending {
    pub(in crate::hir_eval) fn callback(&self) -> (&V, &Type, Span) {
        (
            &self.solver.callback,
            &self.solver.signature,
            self.solver.span,
        )
    }

    fn accept_raw(self, value: V, ctx: &mut Ctx<'_, '_>) -> Result<OperatorStep> {
        self.solver.accept(self.phase, value, ctx)
    }

    pub(in crate::hir_eval) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<OperatorStep> {
        let mut ctx = Ctx {
            span: self.solver.span,
            eval,
        };
        let outcome = self.accept_raw(value, &mut ctx);
        checked_step(outcome, &ctx)
    }
}

impl Solver {
    fn start(args: &[V], ctx: &mut Ctx<'_, '_>) -> Result<OperatorStep> {
        let [dim, count, callback, opts] = args else {
            return Err(ctx.invariant("invalid checked lin.eigsh_apply operands"));
        };
        let options = Options::read(dim, count, opts, ctx)?;
        let (n, k) = (options.n, options.k);
        // Admit every public result and callback shape before the first call.
        ctx.volume(&[n])?;
        let vector_cells = ctx.volume(&[n, k])?;
        let storage = ctx.reserve::<Self>(1)?;
        let dense = Type::dense_array(Type::Prim(Prim::R));
        let state = Box::new(Self {
            kernel: Krylov::new(n, options.basis, ctx)?,
            options,
            vector_cells,
            callback: callback.clone(),
            signature: Type::Fun(Box::new(dense.clone()), Box::new(dense)),
            span: ctx.span,
            matvecs: 0,
            next: 0,
            restart: 0,
            locked: Reals::zeros(vector_cells, ctx)?,
            pairs: Reals::zeros(k, ctx)?,
            residuals: Reals::zeros(k, ctx)?,
            _storage: storage,
        });
        state.start_pair(ctx)
    }

    fn start_pair(mut self: Box<Self>, ctx: &mut Ctx<'_, '_>) -> Result<OperatorStep> {
        if self.next == self.options.k {
            return Ok(OperatorStep::Done((*self).finish(ctx)?));
        }
        self.restart = 0;
        initial(
            &mut self.kernel.candidate.cells,
            &self.locked.cells[..self.next * self.options.n],
            self.next,
            ctx,
        )?;
        self.restart_pair(ctx)
    }

    fn restart_pair(mut self: Box<Self>, ctx: &mut Ctx<'_, '_>) -> Result<OperatorStep> {
        self.kernel.restart(ctx)?;
        self.request(Phase::Basis(0), ctx)
    }

    fn request(mut self: Box<Self>, phase: Phase, ctx: &mut Ctx<'_, '_>) -> Result<OperatorStep> {
        self.matvecs = self
            .matvecs
            .checked_add(1)
            .ok_or_else(|| ctx.host("lin.eigsh_apply iteration count exceeds host limits"))?;
        ctx.iterations(self.matvecs)?;
        let n = self.options.n;
        let input = match phase {
            Phase::Basis(j) => &self.kernel.q.cells[j * n..(j + 1) * n],
            Phase::VerifyRitz => &self.kernel.candidate.cells,
        };
        let mut arg = Reals::zeros(n, ctx)?;
        copy(&mut arg.cells, input, ctx)?;
        Ok(OperatorStep::Call {
            argument: arg.publish(&[n], ctx)?,
            pending: OperatorPending {
                solver: self,
                phase,
            },
        })
    }

    fn accept(
        mut self: Box<Self>,
        phase: Phase,
        value: V,
        ctx: &mut Ctx<'_, '_>,
    ) -> Result<OperatorStep> {
        let n = self.options.n;
        let vector = Vector::read(&value, ctx)?;
        if vector.len != n {
            return Err(Fault::BadShape(
                "lin.eigsh_apply callback must return a rank-one vector of length N",
            ));
        }
        for (block, start) in self
            .kernel
            .w
            .cells
            .chunks_mut(CHUNK)
            .zip((0..n).step_by(CHUNK))
        {
            ctx.charge(block.len())?;
            for (i, out) in block.iter_mut().enumerate() {
                *out = real(vector.get(start + i), ctx)?;
            }
        }
        drop(value);
        let previous = &self.locked.cells[..self.next * n];
        match phase {
            Phase::Basis(j) => {
                let width = self.options.basis.min(n - self.next);
                let step = self.kernel.basis_column(previous, j, width, ctx)?;
                match step {
                    Projection::Extend => return self.request(Phase::Basis(j + 1), ctx),
                    Projection::Complete(active) => {
                        if self.kernel.candidate(previous, active, ctx)? {
                            return self.request(Phase::VerifyRitz, ctx);
                        }
                        if self.restart < self.options.restarts {
                            initial(
                                &mut self.kernel.candidate.cells,
                                previous,
                                self.next + self.restart + 1,
                                ctx,
                            )?;
                        }
                    }
                }
            }
            Phase::VerifyRitz => {
                let (lambda, residual) = self.kernel.verified_pair(ctx)?;
                if residual / lambda.abs().max(1.0) <= self.options.tolerance {
                    self.pairs.cells[self.next] = lambda;
                    self.residuals.cells[self.next] = residual;
                    copy(
                        &mut self.locked.cells[self.next * n..(self.next + 1) * n],
                        &self.kernel.candidate.cells,
                        ctx,
                    )?;
                    self.next += 1;
                    return self.start_pair(ctx);
                }
                // The unaccepted Ritz vector seeds the next cycle.
            }
        }
        if self.restart == self.options.restarts {
            return Err(Fault::NoConverge(
                "lin.eigsh_apply exhausted its restart bound before meeting residual tolerance",
            ));
        }
        self.restart += 1;
        self.restart_pair(ctx)
    }

    fn finish(self, ctx: &mut Ctx<'_, '_>) -> Result<V> {
        let Self {
            options: Options { n, k, .. },
            vector_cells,
            locked,
            pairs,
            residuals,
            matvecs,
            ..
        } = self;
        ctx.charge(size(
            k,
            usize::BITS as usize - k.leading_zeros() as usize,
            ctx,
        )?)?;
        let poll = cancellation::Periodic::new();
        let order = ordering::stable_permutation(
            k,
            || poll.step().map_err(|why| error(ctx.span, why)),
            |left, right| Ok(pairs.cells[left].total_cmp(&pairs.cells[right])),
            ctx.span,
        )?;
        let mut values = Reals::zeros(k, ctx)?;
        let mut checked_residuals = Reals::zeros(k, ctx)?;
        let mut vectors = Reals::zeros(vector_cells, ctx)?;
        for (start, block) in order.chunks(CHUNK).enumerate() {
            ctx.charge(2 * block.len())?;
            for (j, &i) in block.iter().enumerate() {
                values.cells[start * CHUNK + j] = pairs.cells[i];
                checked_residuals.cells[start * CHUNK + j] = residuals.cells[i];
            }
        }
        for (block, offset) in vectors
            .cells
            .chunks_mut(CHUNK)
            .zip((0..vector_cells).step_by(CHUNK))
        {
            ctx.charge(block.len())?;
            for (j, v) in block.iter_mut().enumerate() {
                let ix = offset + j;
                *v = locked.cells[order[ix % k] * n + ix / k];
            }
        }
        ctx.record(
            ["values", "vectors", "residuals", "iterations"],
            [
                values.publish(&[k], ctx)?,
                vectors.publish(&[n, k], ctx)?,
                checked_residuals.publish(&[k], ctx)?,
                natural(matvecs),
            ],
        )
    }
}

fn checked_step(outcome: Result<OperatorStep>, ctx: &Ctx<'_, '_>) -> R<OperatorStep> {
    match outcome {
        Ok(request @ OperatorStep::Call { .. }) => Ok(request),
        Ok(OperatorStep::Done(value)) => Ok(OperatorStep::Done(package(Ok(value), ctx)?)),
        Err(fault) => Ok(OperatorStep::Done(package(Err(fault), ctx)?)),
    }
}

pub(in crate::hir_eval) fn start_operator(
    args: &[V],
    eval: &mut Eval<'_>,
    span: Span,
) -> R<OperatorStep> {
    let mut ctx = Ctx { eval, span };
    let outcome = Solver::start(args, &mut ctx);
    checked_step(outcome, &ctx)
}

/// The reference driver uses the same one-shot demand and fault order as the
/// machine. No action is forced or checked caller expression re-entered
/// here except through the established checked application boundary.
pub(super) fn apply(args: &[V], ctx: &mut Ctx<'_, '_>) -> Result<V> {
    let mut step = Solver::start(args, ctx)?;
    loop {
        match step {
            OperatorStep::Done(value) => return Ok(value),
            OperatorStep::Call { argument, pending } => {
                let (callback, signature, span) = pending.callback();
                let Type::Fun(input, output) = signature else {
                    return Err(ctx.invariant("lin.eigsh_apply has no checked unary signature"));
                };
                let returned = ctx.eval.stream_frame_scope(output, |eval| {
                    eval.apply_unary(
                        callback.clone(),
                        argument,
                        input.as_ref().clone(),
                        output.as_ref().clone(),
                        span,
                    )
                })?;
                step = pending.accept_raw(returned, ctx)?;
            }
        }
    }
}
