//! Packed dot products and matrix contractions.
use super::{
    array, compact_exact, error, finite_real, resources, Dense, Fast, NumericResult, Packed, Prim,
    Rc, Span, Type, V,
};

trait Contract: Packed {
    const ZERO: Self;
    fn mac(sum: Self, left: Self, right: Self) -> NumericResult<Option<Self>>;
    fn magnitude(self) -> u64;
    fn bounded(a: u64, b: u64, width: usize) -> bool;
    fn total_mac(sum: Self, left: Self, right: Self) -> Self;
}
impl Contract for f64 {
    const ZERO: Self = 0.0;

    fn mac(sum: Self, left: Self, right: Self) -> NumericResult<Option<Self>> {
        let product = finite_real(left * right)?;
        finite_real(sum + product).map(Some)
    }

    fn magnitude(self) -> u64 {
        self.to_bits() & !(1 << 63)
    }

    fn bounded(a: u64, b: u64, width: usize) -> bool {
        let (a, b) = (f64::from_bits(a), f64::from_bits(b));
        if !a.is_finite() || !b.is_finite() || width > u32::MAX as usize {
            return false;
        }
        if a == 0.0 || b == 0.0 {
            return true;
        }
        let (_, ae) = libm::frexp(a);
        let (_, be) = libm::frexp(b);
        let width_bits = usize::BITS - (width - 1).leading_zeros();
        // Bound each rounded product by a binary power (incl. subnormal
        // products). With <= 2^32 steps the rounding amplification is <2;
        // keep at least a factor-four margin from the finite limit.
        (ae + be).max(-1074) + width_bits as i32 <= 1021
    }

    fn total_mac(sum: Self, left: Self, right: Self) -> Self {
        let product = left * right;
        sum + product
    }
}
impl Contract for i64 {
    const ZERO: Self = 0;

    fn mac(sum: Self, left: Self, right: Self) -> NumericResult<Option<Self>> {
        Ok(left.checked_mul(right).and_then(|x| sum.checked_add(x)))
    }

    fn magnitude(self) -> u64 {
        self.unsigned_abs()
    }

    fn bounded(a: u64, b: u64, width: usize) -> bool {
        u128::from(a) * u128::from(b) <= i64::MAX as u128 / width as u128
    }

    fn total_mac(sum: Self, left: Self, right: Self) -> Self {
        sum + left * right
    }
}
impl Contract for u64 {
    const ZERO: Self = 0;

    fn mac(sum: Self, left: Self, right: Self) -> NumericResult<Option<Self>> {
        Ok(left.checked_mul(right).and_then(|x| sum.checked_add(x)))
    }

    fn magnitude(self) -> u64 {
        self
    }

    fn bounded(a: u64, b: u64, width: usize) -> bool {
        u128::from(a) * u128::from(b) <= u64::MAX as u128 / width as u128
    }

    fn total_mac(sum: Self, left: Self, right: Self) -> Self {
        sum + left * right
    }
}

fn contraction<T: Contract>(
    left: impl Iterator<Item = T>,
    right: impl Iterator<Item = T>,
) -> NumericResult<Option<T>> {
    let mut sum = T::ZERO;
    for (a, b) in left.zip(right) {
        let Some(result) = T::mac(sum, a, b)? else {
            return Ok(None);
        };
        sum = result;
    }
    Ok(Some(sum))
}

#[derive(Clone, Copy)]
struct Lane<'a, T> {
    data: &'a [T],
    stride: usize,
}

impl<'a, T: Copy> Lane<'a, T> {
    fn new(data: &'a [T], start: usize, stride: usize) -> Self {
        Self {
            data: &data[start..],
            stride,
        }
    }

    fn slice(self, width: usize) -> Option<&'a [T]> {
        (self.stride == 1).then(|| &self.data[..width])
    }

    fn iter(self, width: usize) -> impl ExactSizeIterator<Item = T> + 'a {
        (0..width).map(move |i| self.data[i * self.stride])
    }
}

fn contract_lanes<T: Contract>(
    left: Lane<'_, T>,
    right: Lane<'_, T>,
    width: usize,
) -> NumericResult<Option<T>> {
    // Select the traversal outside the loop so unit-stride operands retain
    // the unboxed, bounds-check-free slice path of ordinary packed inputs.
    match (left.slice(width), right.slice(width)) {
        (Some(a), Some(b)) => contraction(a.iter().copied(), b.iter().copied()),
        (Some(a), None) => contraction(a.iter().copied(), right.iter(width)),
        (None, Some(b)) => contraction(left.iter(width), b.iter().copied()),
        (None, None) => contraction(left.iter(width), right.iter(width)),
    }
}

fn dot_packed<T: Contract>(left: &Dense, right: &Dense, span: Span) -> Fast<V> {
    let (a, [a_stride], a_start) = T::view(left)? else {
        return None;
    };
    let (b, [b_stride], b_start) = T::view(right)? else {
        return None;
    };
    if left.len() == 0 {
        return Some(Ok(T::ZERO.value()));
    }
    let a = Lane::new(a, a_start, *a_stride);
    let b = Lane::new(b, b_start, *b_stride);
    match contract_lanes(a, b, left.len()) {
        Ok(Some(value)) => Some(Ok(value.value())),
        Ok(None) => None,
        Err(message) => Some(Err(error(span, message))),
    }
}

pub(in crate::hir_eval) fn dot(left: &Dense, right: &Dense, ty: &Type, span: Span) -> Fast<V> {
    if !resources::optimized() {
        return None;
    }
    match ty {
        Type::Prim(Prim::R) => dot_packed::<f64>(left, right, span),
        Type::Prim(Prim::Z) if compact_exact() => dot_packed::<i64>(left, right, span),
        Type::Prim(Prim::N) if compact_exact() => dot_packed::<u64>(left, right, span),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Matrix<'a, T> {
    data: &'a [T],
    offset: usize,
    row: usize,
    col: usize,
}

impl<T: Contract> Matrix<'_, T> {
    fn lanes(&self, row: usize) -> Lane<'_, T> {
        Lane::new(self.data, self.offset + row * self.row, self.col)
    }

    fn magnitude(&self, rows: usize, cols: usize) -> u64 {
        let mut bound = 0;
        for i in 0..rows {
            let row = self.lanes(i);
            if let Some(cells) = row.slice(cols) {
                for &x in cells {
                    bound = bound.max(x.magnitude());
                }
            } else {
                for x in row.iter(cols) {
                    bound = bound.max(x.magnitude());
                }
            }
        }
        bound
    }
}

/// Every scalar operation has already been proved total. Interleave columns
/// to keep source rows hot and allow SIMD across independent accumulators.
/// Each accumulator still sees k=0,1,... with no FMA or reassociation.
fn panel<T: Contract>(
    left: Matrix<'_, T>,
    right: Matrix<'_, T>,
    width: usize,
    height: usize,
    inner: usize,
) -> Vec<T> {
    const TILE: usize = 128;
    let mut output = vec![T::ZERO; height * width];
    for (i, row) in output.chunks_exact_mut(width).enumerate() {
        for (j, acc) in row.chunks_mut(TILE).enumerate() {
            let start = right.offset + j * TILE;
            for (p, x) in left.lanes(i).iter(inner).enumerate() {
                let base = start + p * right.row;
                let cells = &right.data[base..base + acc.len()];
                for (sum, &y) in acc.iter_mut().zip(cells) {
                    *sum = T::total_mac(*sum, x, y);
                }
            }
        }
    }
    output
}

fn matrix_packed<T: Contract>(
    left: &Dense,
    right: &Dense,
    shape: Rc<[usize]>,
    span: Span,
) -> Fast<V> {
    let &[m, k] = left.shape() else { return None };
    let &[_, n] = right.shape() else { return None };
    let right_len = right.len();
    let (left, &[left_row, left_col], left_start) = T::view(left)? else {
        return None;
    };
    let (right, &[right_row, right_col], right_start) = T::view(right)? else {
        return None;
    };
    let len = match array::checked_volume(&shape) {
        Ok(len) => len,
        Err(message) => return Some(Err(error(span, message))),
    };
    let output = match resources::reserve_for::<T>(len) {
        Ok(token) => token,
        Err(message) => return Some(Err(error(span, message))),
    };
    if k == 0 {
        return Some(T::pack(shape, vec![T::ZERO; len], output, span));
    }
    // Amortize the two linear scans over a genuine matrix contraction.
    // A proof failure never attempts interleaved arithmetic: preserve
    // row-major failure and exact widening in the checked path below.
    if m >= 8 && n >= 8 && k >= 8 && right_col == 1 {
        let a = Matrix {
            data: left,
            offset: left_start,
            row: left_row,
            col: left_col,
        };
        let b = Matrix {
            data: right,
            offset: right_start,
            row: right_row,
            col: right_col,
        };
        if T::bounded(a.magnitude(m, k), b.magnitude(k, n), k) {
            return Some(T::pack(shape, panel(a, b, n, m, k), output, span));
        }
    }
    // A column-contiguous view already provides the useful locality. Other
    // views can borrow a tracked copy, or traverse the original columns
    // directly if the memory allowance cannot accommodate scratch.
    let scratch = (m > 1 && n > 1 && k > 1 && right_row != 1)
        .then(|| resources::reserve_for::<T>(right_len).ok())
        .flatten();
    let columns = scratch.as_ref().map(|_| {
        // Transpose rectangular panels of the logical right operand into
        // scratch. Read neighboring source columns while a panel is hot,
        // but keep each actual dot product ordered in k as before.
        const TILE: usize = 32;
        let mut columns = vec![T::ZERO; right_len];
        for first_j in (0..n).step_by(TILE) {
            for first_k in (0..k).step_by(TILE) {
                let end_j = (first_j + TILE).min(n);
                let end_k = (first_k + TILE).min(k);
                for inner in first_k..end_k {
                    let start = right_start + inner * right_row;
                    for j in first_j..end_j {
                        columns[j * k + inner] = right[start + j * right_col];
                    }
                }
            }
        }
        columns
    });
    // A transposed or sectioned left operand may also have scattered rows.
    // Gather one row at a time only when the output can reuse it.
    let row_scratch = (n > 1 && k > 1 && left_col != 1)
        .then(|| resources::reserve_for::<T>(k).ok())
        .flatten();
    let mut row_values = row_scratch.as_ref().map(|_| Vec::with_capacity(k));
    let mut values = Vec::with_capacity(len);
    for i in 0..m {
        let row = Lane::new(left, left_start + i * left_row, left_col);
        let row = if let Some(ref mut cells) = row_values {
            cells.clear();
            cells.extend(row.iter(k));
            Lane::new(cells, 0, 1)
        } else {
            row
        };
        for j in 0..n {
            let column = if let Some(columns) = columns.as_ref() {
                Lane::new(columns, j * k, 1)
            } else {
                Lane::new(right, right_start + j * right_col, right_row)
            };
            match contract_lanes(row, column, k) {
                Ok(Some(value)) => values.push(value),
                Ok(None) => return None,
                Err(message) => return Some(Err(error(span, message))),
            }
        }
    }
    Some(T::pack(shape, values, output, span))
}

pub(in crate::hir_eval) fn matmul(
    left: &Dense,
    right: &Dense,
    output: Rc<[usize]>,
    ty: &Type,
    span: Span,
) -> Fast<V> {
    if !resources::optimized() {
        return None;
    }
    match ty {
        Type::Prim(Prim::R) => matrix_packed::<f64>(left, right, output, span),
        Type::Prim(Prim::Z) if compact_exact() => matrix_packed::<i64>(left, right, output, span),
        Type::Prim(Prim::N) if compact_exact() => matrix_packed::<u64>(left, right, output, span),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_proofs_guard_product_and_intermediate_accumulator_range() {
        let real = |x: f64| x.to_bits();
        assert!(f64::bounded(real(1.0), real(1e200), 1024));
        assert!(f64::bounded(real(f64::MIN_POSITIVE), real(0.5), 1024));
        assert!(!f64::bounded(real(1e200), real(1e200), 8));
        assert!(!f64::bounded(real(f64::MAX), real(0.5), 8));
        assert!(!f64::bounded(real(f64::NAN), real(0.0), 8));
        assert!(i64::bounded(2, 5, 128));
        assert!(i64::bounded(i64::MIN.unsigned_abs(), 0, 128));
        assert!(!i64::bounded(i64::MIN.unsigned_abs(), 1, 8));
        assert!(u64::bounded(u64::MAX, 0, 8));
        assert!(!u64::bounded(u64::MAX, 1, 8));
    }

    #[test]
    fn total_panel_matches_ordered_dots_bit_for_bit_with_strides_and_partial_tail() {
        let (m, k, n) = (9, 8, 131);
        let a = (0..m * k)
            .map(|i| {
                if i % 3 == 0 {
                    -0.0
                } else {
                    (i % 13) as f64 - 5.0
                }
            })
            .collect::<Vec<_>>();
        let mut b = vec![0.0; k * (n + 2)];
        for (i, row) in b.chunks_exact_mut(n + 2).enumerate() {
            for (j, y) in row[1..=n].iter_mut().enumerate() {
                *y = [1e16, 1.0, -1e16, -0.0, -5e-323, 2.0, 7.5, 0.0][(i + j) % k];
            }
        }
        let left = Matrix {
            data: &a,
            offset: 0,
            row: 1,
            col: m,
        };
        let right = Matrix {
            data: &b,
            offset: 1,
            row: n + 2,
            col: 1,
        };
        let produced = panel(left, right, n, m, k);
        for i in 0..m {
            for j in 0..n {
                let y = Lane::new(&b, 1 + j, n + 2);
                let expected = contract_lanes(left.lanes(i), y, k).unwrap().unwrap();
                assert_eq!(
                    produced[i * n + j].to_bits(),
                    expected.to_bits(),
                    "row={i} col={j}"
                );
            }
        }
    }
}
