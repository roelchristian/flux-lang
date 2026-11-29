//! Full-rank least squares; reuse Algebra's Householder factorization.
//! No normal equations are formed. WLS works on square-root weighted rows.
use super::{
    allocate, array, array_output, bounded, error, fail, invalid, natural, optional, real, record,
    resources, scaled, scaled_at, Dense, Eval, Result, Span, Sum, V,
};
use crate::hir_eval::{
    invariant,
    math::linear::{regression_fit, RegQrError},
    wide,
};
use num_bigint::BigInt;
use num_rational::BigRational;

fn dense(value: &V, span: Span) -> Result<&Dense> {
    match value {
        V::Dense(dense) => Ok(dense),
        _ => Err(invariant(span, "checked regression requires a dense array").into()),
    }
}

fn cell(value: &Dense, index: usize, span: Span) -> Result<f64> {
    real(&value.value(index), span)
}

fn shape(detail: &'static str) -> super::Failure {
    fail("badshape", detail)
}

struct Center {
    anchor: f64,
    scale: f64,
    mean_delta: f64,
}

impl Center {
    fn read(x: &Dense, span: Span) -> Result<Self> {
        let first = cell(x, 0, span)?;
        let mut anchor = first;
        let mut scale = 0.0_f64;
        let mut abs = 0.0_f64;
        for i in 0..x.len() {
            let xi = cell(x, i, span)?;
            scale = scale.max((xi - first).abs());
            abs = abs.max(xi.abs());
        }
        if scale == 0.0 {
            return Err(fail(
                "rankdef",
                "simple regression requires varying predictors",
            ));
        }
        if !scale.is_finite() {
            // When subtracting opposite extremes would overflow, scaling
            // by the absolute extremes first is safe; the signal is large.
            anchor = 0.0;
            scale = abs;
        }
        let mut sums = Sum::default();
        for i in 0..x.len() {
            sums.push((cell(x, i, span)? - anchor) / scale);
        }
        let mean_delta = sums.total() / x.len() as f64;
        Ok(Self {
            anchor,
            scale,
            mean_delta,
        })
    }

    fn normalized(&self, x: f64) -> f64 {
        (x - self.anchor) / self.scale - self.mean_delta
    }

    fn shift(&self) -> f64 {
        self.anchor / self.scale + self.mean_delta
    }
}

fn weight_at(weights: Option<&Dense>, i: usize, span: Span) -> Result<f64> {
    weights.map_or(Ok(1.0), |values| cell(values, i, span))
}

/// Sum squares of products without first squaring a possibly subnormal
/// weight, or representing an intermediate exponent as a real.
#[derive(Default)]
struct Energy {
    exponent: i32,
    sum: Sum,
}

impl Energy {
    fn push(&mut self, a: f64, b: f64) {
        if a == 0.0 || b == 0.0 {
            return;
        }
        let (a, ea) = libm::frexp(a);
        let (b, eb) = libm::frexp(b);
        let exponent = ea + eb;
        if self.sum.sum == 0.0 {
            self.exponent = exponent;
        } else if exponent > self.exponent {
            let delta = 2 * (self.exponent - exponent);
            self.sum.sum = libm::scalbn(self.sum.sum, delta);
            self.sum.error = libm::scalbn(self.sum.error, delta);
            self.exponent = exponent;
        }
        self.sum.push(libm::scalbn(
            (a * b).powi(2),
            2 * (exponent - self.exponent),
        ));
    }
}

fn dot(xs: &[f64], ys: &[f64], eval: &mut Eval<'_>, span: Span) -> Result<f64> {
    let mut sum = Sum::default();
    for (&x, &y) in xs.iter().zip(ys) {
        let product = x * y;
        if !product.is_finite() || (x != 0.0 && y != 0.0 && product.abs() < f64::MIN_POSITIVE) {
            return exact_dot(xs, ys, eval, span);
        }
        sum.push(product);
    }
    let result = sum.total();
    if result.is_finite() {
        Ok(result)
    } else {
        exact_dot(xs, ys, eval, span)
    }
}

// A prediction for a zero-weight row may span much more of binary64 than
// the training data. If a product leaves the normal range, accumulate the
// exact dyadic products and round once. The scratch size is bounded by the
// IEEE exponent range plus at most usize::BITS carry bits, independent of
// the magnitude of input values or columns.
fn exact_dot(xs: &[f64], ys: &[f64], eval: &mut Eval<'_>, span: Span) -> Result<f64> {
    let units = xs
        .len()
        .checked_mul(128)
        .ok_or_else(|| error(span, "regression dot work count exceeds host limits"))?;
    eval.charge_work(units, span)?;
    let _scratch = resources::reserve(8192).map_err(|why| error(span, why))?;
    fn binary(value: f64) -> (i128, i32) {
        let bits = value.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i32;
        let fraction = bits & ((1 << 52) - 1);
        let (mantissa, shift) = if exponent == 0 {
            (fraction, -1074)
        } else {
            (fraction | (1 << 52), exponent - 1075)
        };
        let mantissa = i128::from(mantissa);
        (if bits >> 63 == 0 { mantissa } else { -mantissa }, shift)
    }
    let mut total = BigInt::from(0);
    for (&x, &y) in xs.iter().zip(ys) {
        let (a, ea) = binary(x);
        let (b, eb) = binary(y);
        total += BigInt::from(a * b) << ((ea + eb + 2148) as usize);
    }
    wide::to_real(&BigRational::new_raw(total, BigInt::from(1) << 2148_usize)).map_err(|_| {
        fail(
            "nonfinite",
            "regression fitted value is outside the finite real range",
        )
    })
}

pub(super) fn regress(
    simple: bool,
    x: &V,
    y: &V,
    weights: Option<&V>,
    tol: &V,
    eval: &mut Eval<'_>,
    span: Span,
) -> Result<V> {
    let tolerance = real(tol, span)?;
    if !(0.0 < tolerance && tolerance < 1.0) {
        return Err(invalid(
            "regression tolerance must be strictly between zero and one",
        ));
    }
    let x = dense(x, span)?;
    let y = dense(y, span)?;
    let weights = weights.map(|value| dense(value, span)).transpose()?;
    let (rows, cols) = match (simple, x.shape()) {
        (true, &[rows]) => (rows, 2),
        (false, &[rows, cols]) => (rows, cols),
        (true, _) => return Err(shape("reg.simple requires a rank-one predictor")),
        (false, _) => return Err(shape("regression design must be a rank-two matrix")),
    };
    if cols == 0 || rows < cols {
        return Err(shape(
            "regression requires at least one column and at least as many rows",
        ));
    }
    if y.shape() != [rows] || weights.is_some_and(|w| w.shape() != [rows]) {
        return Err(shape(
            "response and weights must be rank-one and match the design rows",
        ));
    }
    let volume = array::checked_volume(&[rows, cols]).map_err(|message| error(span, message))?;
    let work = volume
        .checked_mul(8)
        .and_then(|n| n.checked_add(rows.checked_mul(16)?))
        .ok_or_else(|| error(span, "regression work count exceeds host limits"))?;
    eval.charge_work(work, span)?;

    let mut active = 0;
    let mut w_scale = 0.0_f64;
    let mut y_scale = 0.0_f64;
    let mut y_origin = if simple { cell(y, 0, span)? } else { 0.0 };
    let mut y_abs = 0.0_f64;
    let (mut scales, _scales) = allocate(cols, 0.0_f64, span)?;
    for i in 0..rows {
        let wi = weight_at(weights, i, span)?;
        if wi < 0.0 {
            return Err(invalid("regression weights must be nonnegative"));
        }
        if wi > 0.0 {
            active += 1;
            w_scale = w_scale.max(wi);
            let value = cell(y, i, span)?;
            y_scale = y_scale.max((value - y_origin).abs());
            y_abs = y_abs.max(value.abs());
            if !simple {
                for (j, scale) in scales.iter_mut().enumerate() {
                    *scale = scale.max(cell(x, i * cols + j, span)?.abs());
                }
            }
        }
    }
    if active < cols {
        return Err(fail(
            "rankdef",
            "too few positive-weight observations for a full-rank fit",
        ));
    }
    if !y_scale.is_finite() {
        y_origin = 0.0;
        y_scale = y_abs;
    }
    if y_scale == 0.0 {
        y_scale = 1.0;
    }
    let center = simple.then(|| Center::read(x, span)).transpose()?;
    if let Some(center) = &center {
        scales.copy_from_slice(&[1.0, center.scale]);
    } else if scales.contains(&0.0) {
        return Err(fail(
            "rankdef",
            "regression design has a column identically zero",
        ));
    }
    let (mut design, design_lease) = allocate(volume, 0.0, span)?;
    let (mut response, response_lease) = allocate(rows, 0.0, span)?;
    let sqrt_weight = w_scale.sqrt();
    let mut weights_sum = Sum::default();
    let mut response_sum = Sum::default();
    for i in 0..rows {
        let root_w = weight_at(weights, i, span)?.sqrt() / sqrt_weight;
        if root_w == 0.0 {
            continue;
        }
        let w = root_w * root_w;
        let y = (cell(y, i, span)? - y_origin) / y_scale;
        weights_sum.push(w);
        response_sum.push(w * y);
        response[i] = root_w * y;
        let row = &mut design[i * cols..(i + 1) * cols];
        if let Some(center) = &center {
            row[0] = root_w;
            row[1] = root_w * center.normalized(cell(x, i, span)?);
        } else {
            for (j, slot) in row.iter_mut().enumerate() {
                *slot = root_w * (cell(x, i * cols + j, span)? / scales[j]);
            }
        }
    }
    let response_mean = response_sum.total() / weights_sum.total();
    let solved = regression_fit(
        tolerance,
        active > cols,
        rows,
        cols,
        &design,
        &response,
        eval,
        span,
    )
    .map_err(|fault| match fault {
        RegQrError::RankDeficient => fail(
            "rankdef",
            "regression design is not full rank at the supplied tolerance",
        ),
        RegQrError::Nonfinite => fail("nonfinite", "regression QR produced a nonfinite value"),
        RegQrError::Host(control) => control.into(),
    })?;
    drop(design);
    drop(design_lease);
    drop(response);
    drop(response_lease);

    let (mut coefficients, coef_lease) = allocate(cols, 0.0, span)?;
    for (j, coef) in coefficients.iter_mut().enumerate() {
        if simple && j == 0 {
            continue; // Reconstruct the shifted intercept directly below.
        }
        *coef = bounded(
            scaled(&[solved.coef[j], y_scale], &[scales[j]]),
            "regression coefficient cannot be represented as a finite real",
        )?;
    }
    if let Some(center) = &center {
        coefficients[0] = bounded(
            y_scale.mul_add(
                (-center.shift()).mul_add(solved.coef[1], solved.coef[0]),
                y_origin,
            ),
            "regression intercept cannot be represented as a finite real",
        )?;
    }
    let mut rss = Energy::default();
    let mut total = Energy::default();
    let (mut fit, fit_lease) = allocate(rows, 0.0, span)?;
    let (mut residual, residual_lease) = allocate(rows, 0.0, span)?;
    let (mut row, _row) = allocate(cols, 0.0, span)?;
    for i in 0..rows {
        let wi = weight_at(weights, i, span)?;
        let observed = cell(y, i, span)?;
        if wi > 0.0 {
            if let Some(center) = &center {
                row[0] = 1.0;
                row[1] = center.normalized(cell(x, i, span)?);
            } else {
                for (j, slot) in row.iter_mut().enumerate() {
                    *slot = cell(x, i * cols + j, span)? / scales[j];
                }
            }
            let y_hat = dot(&row, &solved.coef, eval, span)?;
            let y_norm = (observed - y_origin) / y_scale;
            let delta = y_norm - y_hat;
            fit[i] = bounded(
                y_scale.mul_add(y_hat, y_origin),
                "regression fitted value is nonfinite",
            )?;
            residual[i] = bounded(delta * y_scale, "regression residual is nonfinite")?;
            let root_w = wi.sqrt();
            rss.push(root_w, delta);
            total.push(root_w, y_norm - response_mean);
        } else {
            // A zero-weight row does not affect the fit, but it remains in
            // the prediction/residual vectors and can exceed training scales.
            for (j, slot) in row.iter_mut().enumerate() {
                *slot = cell(x, i * cols + j, span)?;
            }
            fit[i] = dot(&coefficients, &row, eval, span)?;
            residual[i] = bounded(observed - fit[i], "regression residual is nonfinite")?;
        }
    }
    let rss_norm = rss.sum.total();
    let tss_norm = total.sum.total();
    let df = active - cols;
    let se = if df == 0 {
        None
    } else {
        let sigma = (rss_norm / df as f64).sqrt();
        let (mut errors, se_lease) = allocate(cols, 0.0, span)?;
        for (j, se) in errors.iter_mut().enumerate() {
            *se = bounded(
                scaled_at(
                    &[sigma, solved.invnorm[j], y_scale],
                    &[scales[j], sqrt_weight],
                    rss.exponent,
                ),
                "regression standard error cannot be represented as a finite real",
            )?;
        }
        if let Some(center) = &center {
            // The centered simple design has orthogonal intercept and
            // slope, so transforming back combines their variances.
            let s0 = 1.0 / (active as f64).sqrt();
            let s1 = center.shift() * solved.invnorm[1];
            errors[0] = bounded(
                scaled_at(
                    &[sigma, s0.hypot(s1), y_scale],
                    &[sqrt_weight],
                    rss.exponent,
                ),
                "regression intercept standard error is nonfinite",
            )?;
        }
        Some(array_output(errors, se_lease, span)?)
    };
    let final_rss = bounded(
        scaled_at(&[rss_norm, y_scale, y_scale], &[], 2 * rss.exponent),
        "regression residual sum of squares is nonfinite",
    )?;
    let r2 = if tss_norm == 0.0 {
        None
    } else {
        Some(V::Real(bounded(
            1.0 - libm::scalbn(rss_norm / tss_norm, 2 * (rss.exponent - total.exponent)),
            "regression R-squared is nonfinite",
        )?))
    };
    record(
        [
            ("coef", array_output(coefficients, coef_lease, span)?),
            ("fit", array_output(fit, fit_lease, span)?),
            ("resid", array_output(residual, residual_lease, span)?),
            ("rank", natural(cols)),
            ("rss", V::Real(final_rss)),
            ("r2", optional(r2)),
            ("df", natural(df)),
            ("se", optional(se)),
        ],
        span,
    )
    .map_err(Into::into)
}
