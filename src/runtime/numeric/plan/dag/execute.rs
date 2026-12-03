//! One tracked packed output, computed in fixed cache-sized typed tiles.
//! A tentative failure leaves ordinary source precedence to replay.
use super::{
    kernel::{Binary, BoolBinary, Domain, RealBinary, Reduction, Source, Unary},
    layout::{Reader, Shape},
    proof::{Candidate, Checked, Input, LIMIT},
    Attempt,
};
use crate::hir_eval::{array::Dense, error, resources, CoreOp, Rc, Span, R, V};

const WIDTH: usize = 64;
const RANK: usize = resources::RANK_CEILING;
type Coordinates = [usize; RANK];
type Lanes<T> = [[T; WIDTH]; LIMIT];

#[derive(Clone, Copy)]
enum Op {
    Input(Domain, usize),
    Unary(Unary, usize),
    Binary(Binary, usize, usize),
}

struct Program<'a> {
    count: usize,
    ops: [Op; LIMIT],
    readers: [Option<Reader<'a>>; LIMIT],
    shape: Shape,
    strided: bool,
    reduction: Option<Reduction>,
}

struct Tile {
    reals: Lanes<f64>,
    bools: Lanes<bool>,
    coords: [Coordinates; WIDTH],
    current: Coordinates,
}

impl Tile {
    fn new() -> Self {
        Self {
            reals: [[0.0; WIDTH]; LIMIT],
            bools: [[false; WIDTH]; LIMIT],
            coords: [[0; RANK]; WIDTH],
            current: [0; RANK],
        }
    }

    fn coordinates(&mut self, dims: &[usize], n: usize) {
        for lane in &mut self.coords[..n] {
            // Reader strides only consult active axes. Avoid copying 16
            // coordinates per lane for common rank-one/two array views.
            lane[..dims.len()].copy_from_slice(&self.current[..dims.len()]);
            for (coord, &dim) in self.current.iter_mut().zip(dims).rev() {
                *coord += 1;
                if *coord < dim {
                    break;
                }
                *coord = 0;
            }
        }
    }
}

impl<'a> Program<'a> {
    fn new(candidate: &Candidate<'a>, checked: &Checked) -> Option<Self> {
        let mut ops = [Op::Input(Domain::Real, 0); LIMIT];
        let mut readers = std::array::from_fn(|_| None);
        let mut strided = false;
        let count = checked.lane_root.checked_add(1)?;
        for (i, slot) in ops.get_mut(..count)?.iter_mut().enumerate() {
            let stage = candidate.slots[i]?;
            *slot = match stage.source {
                Source::Load(_) | Source::Literal(_) => {
                    let reader = match stage.input? {
                        Input::Scalar(value) => Reader::scalar(value),
                        Input::Dense(array) => {
                            Reader::dense(array, stage.domain, checked.run_shape)?
                        }
                    };
                    strided |= reader.needs_coords();
                    readers[i] = Some(reader);
                    Op::Input(stage.domain, i)
                }
                Source::Unary(op, _) => Op::Unary(op, stage.children[0]?),
                Source::Map(_, _) => Op::Unary(stage.mapper?, stage.children[0]?),
                Source::Binary(op, _, _) => Op::Binary(op, stage.children[0]?, stage.children[1]?),
                Source::Reduce(..) => return None,
            };
        }
        let reduction = match candidate.slots[candidate.root]?.source {
            Source::Reduce(op, _) => Some(op),
            _ => None,
        };
        Some(Self {
            count,
            ops,
            readers,
            shape: checked.run_shape,
            strided,
            reduction,
        })
    }

    fn tile(&self, tile: &mut Tile, start: usize, n: usize) -> Option<()> {
        if self.strided {
            tile.coordinates(self.shape.dims(), n);
        }
        for (id, op) in self.ops[..self.count].iter().enumerate() {
            match *op {
                Op::Input(Domain::Bool, src) => self.readers[src].as_ref()?.fill_bool(
                    start,
                    &tile.coords[..n],
                    &mut tile.bools[id][..n],
                )?,
                Op::Input(_, src) => self.readers[src].as_ref()?.fill_real(
                    start,
                    &tile.coords[..n],
                    &mut tile.reals[id][..n],
                )?,
                Op::Unary(op, src) => match op {
                    Unary::ToReal => {
                        // Packed exact leaves were rounded once directly into
                        // real slots, exclusively for this checked cast.
                        let (previous, current) = tile.reals.split_at_mut(id);
                        current[0][..n].copy_from_slice(&previous[src][..n]);
                    }
                    Unary::Real(op) => {
                        let (previous, current) = tile.reals.split_at_mut(id);
                        for (dst, &x) in current[0][..n].iter_mut().zip(&previous[src][..n]) {
                            *dst = op.apply(x);
                        }
                    }
                    Unary::CheckedReal(op) => {
                        let (previous, current) = tile.reals.split_at_mut(id);
                        for (dst, &x) in current[0][..n].iter_mut().zip(&previous[src][..n]) {
                            *dst = op.apply(x).ok()?;
                        }
                    }
                    Unary::Not => {
                        let (previous, current) = tile.bools.split_at_mut(id);
                        for (dst, &x) in current[0][..n].iter_mut().zip(&previous[src][..n]) {
                            *dst = !x;
                        }
                    }
                },
                Op::Binary(op, left, right) => match op {
                    Binary::Real(op) => {
                        let (previous, current) = tile.reals.split_at_mut(id);
                        let dst = &mut current[0][..n];
                        let (left, right) = (&previous[left][..n], &previous[right][..n]);
                        match op {
                            RealBinary::Add => {
                                zip(dst, left, right, |a, b| RealBinary::Add.apply(a, b))
                            }
                            RealBinary::Sub => {
                                zip(dst, left, right, |a, b| RealBinary::Sub.apply(a, b))
                            }
                            RealBinary::Mul => {
                                zip(dst, left, right, |a, b| RealBinary::Mul.apply(a, b))
                            }
                            // IEEE division by ±0 yields inf/NaN. A replay
                            // will produce the original domain diagnostic.
                            RealBinary::Div => {
                                zip(dst, left, right, |a, b| RealBinary::Div.apply(a, b))
                            }
                        }
                        if !dst.iter().all(|x| x.is_finite()) {
                            return None;
                        }
                    }
                    Binary::CheckedReal(op) => {
                        let (previous, current) = tile.reals.split_at_mut(id);
                        let (left, right) = (&previous[left][..n], &previous[right][..n]);
                        for ((dst, &a), &b) in current[0][..n].iter_mut().zip(left).zip(right) {
                            *dst = op.apply(a, b).ok()?;
                        }
                    }
                    Binary::Compare(op) => {
                        let dst = &mut tile.bools[id][..n];
                        let (left, right) = (&tile.reals[left][..n], &tile.reals[right][..n]);
                        match op {
                            CoreOp::Equal => zip(dst, left, right, |a, b| a == b),
                            CoreOp::NotEqual => zip(dst, left, right, |a, b| a != b),
                            CoreOp::Lt => zip(dst, left, right, |a, b| a < b),
                            CoreOp::Le => zip(dst, left, right, |a, b| a <= b),
                            CoreOp::Gt => zip(dst, left, right, |a, b| a > b),
                            CoreOp::Ge => zip(dst, left, right, |a, b| a >= b),
                            _ => return None,
                        }
                    }
                    Binary::Bool(op) => {
                        let (previous, current) = tile.bools.split_at_mut(id);
                        let dst = &mut current[0][..n];
                        let (left, right) = (&previous[left][..n], &previous[right][..n]);
                        match op {
                            BoolBinary::And => {
                                zip(dst, left, right, |a, b| BoolBinary::And.apply(a, b))
                            }
                            BoolBinary::Or => {
                                zip(dst, left, right, |a, b| BoolBinary::Or.apply(a, b))
                            }
                            BoolBinary::Equal => {
                                zip(dst, left, right, |a, b| BoolBinary::Equal.apply(a, b))
                            }
                            BoolBinary::NotEqual => {
                                zip(dst, left, right, |a, b| BoolBinary::NotEqual.apply(a, b))
                            }
                        }
                    }
                },
            }
        }
        Some(())
    }

    fn emit<T: Cell>(&self, checked: &Checked, span: Span) -> Attempt {
        let Ok(lease) = resources::reserve_for::<T>(checked.result.len) else {
            return Attempt::Miss;
        };
        let mut output = Vec::new();
        if output.try_reserve_exact(checked.result.len).is_err() {
            return Attempt::Miss;
        }
        if let Some(reduction) = self.reduction {
            let Some(identity) = T::identity(reduction) else {
                return Attempt::Miss;
            };
            if checked.width == 0 {
                output.resize(checked.result.len, identity);
            } else {
                let mut row = (identity, checked.width);
                let mut tile = Tile::new();
                for i in (0..self.shape.len).step_by(WIDTH) {
                    let count = (self.shape.len - i).min(WIDTH);
                    if self.tile(&mut tile, i, count).is_none() {
                        return Attempt::Replay;
                    }
                    for &x in &T::output(&tile, self.count - 1)[..count] {
                        let Some(next) = T::combine(reduction, row.0, x) else {
                            return Attempt::Replay;
                        };
                        row.0 = next;
                        row.1 -= 1;
                        if row.1 == 0 {
                            output.push(row.0);
                            row = (identity, checked.width);
                        }
                    }
                }
            }
        } else {
            let mut tile = Tile::new();
            for i in (0..self.shape.len).step_by(WIDTH) {
                let count = (self.shape.len - i).min(WIDTH);
                if self.tile(&mut tile, i, count).is_none() {
                    return Attempt::Replay;
                }
                output.extend_from_slice(&T::output(&tile, self.count - 1)[..count]);
            }
        }
        match T::pack(checked.result.dims().into(), output, lease, span) {
            Ok(value) => Attempt::Done(Ok(value)),
            Err(_) => Attempt::Replay,
        }
    }
}

#[inline]
fn zip<T: Copy, U>(dst: &mut [U], left: &[T], right: &[T], f: impl Fn(T, T) -> U) {
    for ((dst, &left), &right) in dst.iter_mut().zip(left).zip(right) {
        *dst = f(left, right);
    }
}

trait Cell: Copy {
    fn output(tile: &Tile, slot: usize) -> &[Self; WIDTH];
    fn identity(op: Reduction) -> Option<Self>;
    fn combine(op: Reduction, acc: Self, value: Self) -> Option<Self>;
    fn pack(
        shape: Rc<[usize]>,
        values: Vec<Self>,
        lease: resources::MemoryReservation,
        span: Span,
    ) -> crate::hir_eval::R<V>;
}

impl Cell for f64 {
    fn output(tile: &Tile, slot: usize) -> &[Self; WIDTH] {
        &tile.reals[slot]
    }

    fn identity(op: Reduction) -> Option<Self> {
        (op == Reduction::Sum).then_some(0.0)
    }

    fn combine(op: Reduction, acc: Self, value: Self) -> Option<Self> {
        let sum = acc + value;
        (op == Reduction::Sum && sum.is_finite()).then_some(sum)
    }

    fn pack(
        shape: Rc<[usize]>,
        values: Vec<Self>,
        lease: resources::MemoryReservation,
        span: Span,
    ) -> crate::hir_eval::R<V> {
        Dense::pack_real_reserved(shape, values, lease, span)
    }
}

impl Cell for bool {
    fn output(tile: &Tile, slot: usize) -> &[Self; WIDTH] {
        &tile.bools[slot]
    }

    fn identity(op: Reduction) -> Option<Self> {
        match op {
            Reduction::All => Some(true),
            Reduction::Any => Some(false),
            _ => None,
        }
    }

    fn combine(op: Reduction, acc: Self, value: Self) -> Option<Self> {
        match op {
            Reduction::All => Some(acc & value),
            Reduction::Any => Some(acc | value),
            _ => None,
        }
    }

    fn pack(
        shape: Rc<[usize]>,
        values: Vec<Self>,
        lease: resources::MemoryReservation,
        span: Span,
    ) -> crate::hir_eval::R<V> {
        Dense::pack_bool_reserved(shape, values, lease, span)
    }
}

pub(super) fn run(candidate: &Candidate<'_>, checked: &Checked, span: Span) -> Attempt {
    let Some(program) = Program::new(candidate, checked) else {
        return Attempt::Miss;
    };
    match checked.domain {
        Domain::Real => program.emit::<f64>(checked, span),
        Domain::Bool => program.emit::<bool>(checked, span),
        Domain::Integer | Domain::Natural => Attempt::Miss,
    }
}

/// Emit a one-input program. Its stages were checked total and its input
/// and fuel already committed, so unlike a tentative tile, allocation
/// failure must retain this span rather than restart source evaluation.
pub(super) fn emit_real(
    input: &Dense,
    cells: impl ExactSizeIterator<Item = f64>,
    negate: Option<bool>,
    apply: impl Fn(f64) -> f64,
    span: Span,
) -> R<V> {
    emit_linear(input, cells.len(), span, || {
        match (negate, input.real_slice()) {
            // Keep the signed-zero-safe negation parity and contiguous copy.
            (Some(false), Some(slice)) => slice.to_vec(),
            (Some(false), None) => cells.collect(),
            (Some(true), Some(slice)) => slice.iter().map(|cell| -cell).collect(),
            (Some(true), None) => cells.map(|cell| -cell).collect(),
            (None, _) => cells.map(apply).collect(),
        }
    })
}

pub(super) fn emit_bool(
    input: &Dense,
    cells: impl ExactSizeIterator<Item = bool>,
    (when_false, when_true): (bool, bool),
    span: Span,
) -> R<V> {
    let len = cells.len();
    emit_linear(input, len, span, || {
        match (when_false, when_true, input.bool_slice()) {
            (false, true, Some(slice)) => slice.to_vec(),
            (false, true, None) => cells.collect(),
            (true, false, Some(slice)) => slice.iter().map(|cell| !cell).collect(),
            (true, false, None) => cells.map(|cell| !cell).collect(),
            (constant, _, _) => vec![constant; len],
        }
    })
}

fn emit_linear<T: Cell>(
    input: &Dense,
    len: usize,
    span: Span,
    fill: impl FnOnce() -> Vec<T>,
) -> R<V> {
    let lease = resources::reserve_for::<T>(len).map_err(|why| error(span, why))?;
    T::pack(input.shape().into(), fill(), lease, span)
}
