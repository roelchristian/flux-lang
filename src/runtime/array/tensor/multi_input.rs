//! Canonical row-major traversal and resource checkpoints for dense multi-input maps.
use super::{
    super::{
        as_seq, broadcast, broadcast_pair, broadcast_strides, error, exact_index, invariant,
        resources, volume, Dense, Eval, Rc, Span, Type, MAX_RANK, R, V,
    },
    layout::{decode_coords, CellViews, Frame},
};
use crate::core::applicatio::MAX_ALIGNED_WIDTH;

type DenseCell = CellViews<Rc<Dense>>;
type Strides = [usize; MAX_RANK];

#[allow(clippy::large_enum_variant)] // The two-cell kernel needs no heap metadata.
enum Source {
    Empty {
        _storage: Option<resources::MemoryReservation>,
    },
    Pair([DenseCell; 2], (Strides, Strides)),
    Rank {
        views: Vec<DenseCell>,
        strides: Vec<Strides>,
        _frames: resources::MemoryReservation,
        _views: resources::MemoryReservation,
        _strides: resources::MemoryReservation,
    },
    Cartesian {
        arrays: Vec<Rc<Dense>>,
        _storage: resources::MemoryReservation,
    },
}

pub(in crate::hir_eval) struct MultiInput {
    source: Source,
    shape: Rc<[usize]>,
    len: usize,
    next: usize,
    output: Vec<V>,
    pair: [Option<V>; 2],
    cells: Vec<V>,
    output_storage: Option<resources::MemoryReservation>,
    _cell_storage: Option<resources::MemoryReservation>,
}

fn array(value: &V, span: Span) -> R<&Rc<Dense>> {
    match value {
        V::Dense(value) => Ok(value),
        _ => Err(invariant(span, "checked array operation expected an array")),
    }
}

impl MultiInput {
    fn new(source: Source, shape: Rc<[usize]>, len: usize, width: usize, span: Span) -> R<Self> {
        let reserve = |count| resources::reserve_for::<V>(count).map_err(|why| error(span, why));
        let cell_storage = (width != 0).then(|| reserve(width)).transpose()?;
        let output_storage = (len != 0).then(|| reserve(len)).transpose()?;
        Ok(Self {
            source,
            shape,
            len,
            next: 0,
            output: Vec::with_capacity(len),
            pair: [None, None],
            cells: Vec::with_capacity(width),
            output_storage,
            _cell_storage: cell_storage,
        })
    }

    pub(in crate::hir_eval) fn rank_pair(
        ranks: &V,
        left: &V,
        right: &V,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<Self> {
        let left = array(left, span)?;
        let right = array(right, span)?;
        let ranks = as_seq(ranks).map_err(|why| invariant(span, why))?;
        let [left_rank, right_rank] = ranks else {
            return Err(error(span, "arr.rank2 requires exactly two cell ranks"));
        };
        let left_rank = exact_index(left_rank).map_err(|why| invariant(span, why))?;
        let right_rank = exact_index(right_rank).map_err(|why| invariant(span, why))?;
        let left_frame = Frame::split(left.clone(), left_rank, span)?;
        let right_frame = Frame::split(right.clone(), right_rank, span)?;
        let shape =
            broadcast(left_frame.shape(), right_frame.shape()).map_err(|why| error(span, why))?;
        let len = volume(&shape, span)?;
        if len == 0 {
            return Self::new(Source::Empty { _storage: None }, shape, 0, 0, span);
        }
        let strides = (
            broadcast_strides(left_frame.shape(), shape.len()),
            broadcast_strides(right_frame.shape(), shape.len()),
        );
        let views = [left_frame.cells(span)?, right_frame.cells(span)?];
        eval.charge_work(len, span)?;
        Self::new(Source::Pair(views, strides), shape, len, 0, span)
    }

    pub(in crate::hir_eval) fn rank_many(
        ranks: &V,
        values: &[V],
        checked_width: usize,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<Self> {
        let ranks = as_seq(ranks).map_err(|why| invariant(span, why))?;
        let width = ranks.len();
        if width != values.len()
            || width != checked_width
            || !(3..=MAX_ALIGNED_WIDTH).contains(&width)
        {
            return Err(invariant(span, "invalid checked rank map width"));
        }
        let frames_storage =
            resources::reserve_for::<Frame<Rc<Dense>>>(width).map_err(|why| error(span, why))?;
        let mut frames = Vec::with_capacity(width);
        let mut shape: Rc<[usize]> = Rc::from([]);
        for (value, rank) in values.iter().zip(ranks) {
            let rank = exact_index(rank).map_err(|why| invariant(span, why))?;
            let frame = Frame::split(array(value, span)?.clone(), rank, span)?;
            shape = broadcast(&shape, frame.shape()).map_err(|why| error(span, why))?;
            frames.push(frame);
        }
        let len = volume(&shape, span)?;
        if len == 0 {
            return Self::new(
                Source::Empty {
                    _storage: Some(frames_storage),
                },
                shape,
                0,
                0,
                span,
            );
        }
        let strides_storage =
            resources::reserve_for::<Strides>(width).map_err(|why| error(span, why))?;
        let strides = frames
            .iter()
            .map(|frame| broadcast_strides(frame.shape(), shape.len()))
            .collect();
        let views_storage =
            resources::reserve_for::<DenseCell>(width).map_err(|why| error(span, why))?;
        let views = frames
            .into_iter()
            .map(|frame| frame.cells(span))
            .collect::<R<Vec<_>>>()?;
        let work = len
            .checked_mul(width)
            .ok_or_else(|| error(span, "rank map work overflow"))?;
        eval.charge_work(work, span)?;
        Self::new(
            Source::Rank {
                views,
                strides,
                _frames: frames_storage,
                _views: views_storage,
                _strides: strides_storage,
            },
            shape,
            len,
            width,
            span,
        )
    }

    pub(in crate::hir_eval) fn cartesian(
        values: &[V],
        checked_width: usize,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<Self> {
        let width = values.len();
        if width != checked_width || !(2..=MAX_ALIGNED_WIDTH).contains(&width) {
            return Err(invariant(span, "invalid checked Cartesian map width"));
        }
        let storage = resources::reserve_for::<Rc<Dense>>(width).map_err(|why| error(span, why))?;
        let arrays = values
            .iter()
            .map(|value| array(value, span).cloned())
            .collect::<R<Vec<_>>>()?;
        let mut dims = [0; MAX_RANK];
        let mut rank = 0;
        for array in &arrays {
            let end = rank + array.shape().len();
            let part = dims
                .get_mut(rank..end)
                .ok_or_else(|| error(span, "array rank exceeds the supported limit"))?;
            part.copy_from_slice(array.shape());
            rank = end;
        }
        let shape: Rc<[usize]> = Rc::from(&dims[..rank]);
        let len = volume(&shape, span)?;
        if len == 0 {
            return Self::new(
                Source::Empty {
                    _storage: Some(storage),
                },
                shape,
                0,
                0,
                span,
            );
        }
        let work = len
            .checked_mul(width)
            .ok_or_else(|| error(span, "Cartesian map work overflow"))?;
        eval.charge_work(work, span)?;
        Self::new(
            Source::Cartesian {
                arrays,
                _storage: storage,
            },
            shape,
            len,
            width,
            span,
        )
    }

    pub(in crate::hir_eval) fn next(&mut self, eval: &mut Eval<'_>, span: Span) -> R<bool> {
        if self.next == self.len {
            return Ok(false);
        }
        let index = self.next;
        self.next += 1;
        match &self.source {
            Source::Pair([left, right], strides) => {
                let (a, b) = broadcast_pair(&self.shape, strides, index);
                self.pair = [Some(left.at(a, span)?), Some(right.at(b, span)?)];
            }
            Source::Rank { views, strides, .. } => {
                eval.tick(span)?;
                let mut coordinates = [0; MAX_RANK];
                let coords = &mut coordinates[..self.shape.len()];
                decode_coords(index, &self.shape, coords);
                for (view, strides) in views.iter().zip(strides) {
                    let offset = coords.iter().zip(strides).map(|(&c, &s)| c * s).sum();
                    self.cells.push(view.at(offset, span)?);
                }
            }
            Source::Cartesian { arrays, .. } => {
                eval.tick(span)?;
                let mut index = index;
                for array in arrays.iter().rev() {
                    let offset = index % array.len();
                    index /= array.len();
                    self.cells.push(array.value(offset));
                }
                self.cells.reverse();
            }
            Source::Empty { .. } => return Err(invariant(span, "empty dense frame advanced")),
        }
        Ok(true)
    }

    pub(in crate::hir_eval) fn pair(&mut self) -> Option<[V; 2]> {
        let [left, right] = &mut self.pair;
        Some([left.take()?, right.take()?])
    }

    pub(in crate::hir_eval) fn stack_arguments(&mut self) {
        self.pair.swap(0, 1);
        self.cells.reverse();
    }

    pub(in crate::hir_eval) fn pop_argument(&mut self) -> Option<V> {
        self.pair[1]
            .take()
            .or_else(|| self.pair[0].take())
            .or_else(|| self.cells.pop())
    }

    pub(in crate::hir_eval) fn peek_pair(&self) -> Option<[&V; 2]> {
        let [left, right] = &self.pair;
        match self.cells.as_slice() {
            [a, b] => Some([a, b]),
            _ => Some([left.as_ref()?, right.as_ref()?]),
        }
    }

    pub(in crate::hir_eval) fn clear_arguments(&mut self) {
        self.pair = [None, None];
        self.cells.clear();
    }

    pub(in crate::hir_eval) fn push(&mut self, value: V) {
        self.output.push(value);
    }

    pub(in crate::hir_eval) fn finish(self, span: Span) -> R<V> {
        match self.output_storage {
            Some(reservation) => {
                Dense::pack_values_reserved(self.shape, self.output, reservation, span)
            }
            None => Dense::pack(self.shape, [].into(), span),
        }
    }

    pub(super) fn apply_rank_pair(
        mut self,
        callback: &V,
        inputs: [&Type; 2],
        output: &Type,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<V> {
        while self.next(eval, span)? {
            let [left, right] = self
                .pair()
                .ok_or_else(|| invariant(span, "rank pair lost its checked cells"))?;
            let result = eval.apply_dyadic(
                callback,
                (left, inputs[0]),
                (right, inputs[1]),
                output,
                span,
            )?;
            self.push(result);
        }
        self.finish(span)
    }

    pub(super) fn apply_reference(
        mut self,
        callback: &V,
        signature: &Type,
        output: &Type,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<V> {
        while self.next(eval, span)? {
            let result = eval.apply_curried_cells(
                (callback, signature),
                self.cells.drain(..).map(Ok),
                output,
                span,
            )?;
            self.push(result);
        }
        self.finish(span)
    }
}
