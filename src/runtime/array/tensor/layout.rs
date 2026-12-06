//! Rank-bounded coordinate plans shared by checked tensor operations.

use super::super::{
    as_seq, error, exact_index, invariant, volume, Dense, Rc, Span, MAX_RANK, R, V,
};

/// Selected axes in specified order and their complement in source order.
/// Both lists are zero-based, disjoint, and bounded by the array rank.
pub(super) struct Axes {
    order: [usize; MAX_RANK],
    split: usize,
    rank: usize,
}

impl Axes {
    pub(super) fn parse(arg: &V, rank: usize, span: Span) -> R<Self> {
        let input = as_seq(arg).map_err(|e| invariant(span, e))?;
        if rank > MAX_RANK {
            return Err(invariant(
                span,
                "checked tensor rank exceeds the supported limit",
            ));
        }
        if input.len() > rank {
            return Err(error(span, "tensor axis list exceeds the array rank"));
        }
        let mut order = [0; MAX_RANK];
        let mut seen = [false; MAX_RANK];
        for (slot, index) in order.iter_mut().zip(input.iter()) {
            let axis = exact_index(index)
                .map_err(|e| invariant(span, e))?
                .checked_sub(1)
                .filter(|&axis| axis < rank)
                .ok_or_else(|| error(span, "tensor axis must be within the one-based rank"))?;
            if std::mem::replace(&mut seen[axis], true) {
                return Err(error(span, "tensor axes must be distinct"));
            }
            *slot = axis;
        }
        let split = input.len();
        for (slot, axis) in order[split..]
            .iter_mut()
            .zip((0..rank).filter(|&i| !seen[i]))
        {
            *slot = axis;
        }
        Ok(Self { order, split, rank })
    }

    pub(super) fn all(rank: usize) -> Self {
        debug_assert!(rank <= MAX_RANK);
        Self {
            order: std::array::from_fn(|axis| axis),
            split: rank,
            rank,
        }
    }

    pub(super) fn selected(&self) -> &[usize] {
        &self.order[..self.split]
    }

    pub(super) fn remaining(&self) -> &[usize] {
        &self.order[self.split..self.rank]
    }
}

pub(super) fn dims_at(shape: &[usize], axes: &[usize]) -> Rc<[usize]> {
    axes.iter().map(|&axis| shape[axis]).collect()
}

/// Decode a checked logical row-major index. Never call for empty layouts.
pub(super) fn decode_coords(mut flat: usize, shape: &[usize], out: &mut [usize]) {
    debug_assert_eq!(out.len(), shape.len());
    for (&dim, coord) in shape.iter().zip(out).rev() {
        *coord = flat % dim;
        flat /= dim;
    }
    debug_assert_eq!(flat, 0);
}

/// Encode checked coordinates for a nonempty logical layout.
pub(super) fn row_index(shape: &[usize], coords: &[usize]) -> usize {
    debug_assert_eq!(shape.len(), coords.len());
    shape.iter().zip(coords).fold(0, |flat, (&dim, &coord)| {
        debug_assert!(coord < dim);
        flat * dim + coord
    })
}

pub(super) struct Frame<S> {
    source: S,
    split: usize,
}

impl<S: std::borrow::Borrow<Dense>> Frame<S> {
    pub(super) fn split(source: S, cell_rank: usize, span: Span) -> R<Self> {
        let split = source
            .borrow()
            .shape
            .len()
            .checked_sub(cell_rank)
            .ok_or_else(|| error(span, "requested cell rank exceeds array rank"))?;
        Ok(Self { source, split })
    }

    pub(super) fn shape(&self) -> &[usize] {
        &self.source.borrow().shape[..self.split]
    }

    /// Prepare cell metadata only for frames with accessible trailing cells.
    pub(super) fn cells(self, span: Span) -> R<CellViews<S>> {
        let source = self.source.borrow();
        let shape = Rc::from(&source.shape[self.split..]);
        let len = volume(&shape, span)?;
        let strides = Rc::from(&source.strides[self.split..]);
        Ok(CellViews {
            shape,
            strides,
            len,
            source: self.source,
        })
    }
}

pub(super) struct CellViews<S> {
    shape: Rc<[usize]>,
    strides: Rc<[usize]>,
    len: usize,
    source: S,
}

impl<S: std::borrow::Borrow<Dense>> CellViews<S> {
    pub(super) fn at(&self, flat: usize, span: Span) -> R<V> {
        let offset = if self.len == 0 {
            0
        } else {
            self.source.borrow().logical_offset(flat * self.len)
        };
        self.source
            .borrow()
            .view(self.shape.clone(), self.strides.clone(), offset, span)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{exact_i128, Domain};
    use super::*;

    #[test]
    fn ordered_axes_and_complement_are_rank_bounded() {
        let indices = |items: &[i128]| -> V {
            V::Sequence(
                items
                    .iter()
                    .map(|&i| exact_i128(i, Domain::Natural))
                    .collect(),
            )
        };
        let span = Span::at(0);
        let axes = Axes::parse(&indices(&[4, 2]), 4, span)
            .unwrap_or_else(|error| panic!("{}", error.into_error()));
        assert_eq!(axes.selected(), &[3, 1]);
        assert_eq!(axes.remaining(), &[0, 2]);
        assert_eq!(dims_at(&[1, 2, 3, 4], axes.selected()).as_ref(), &[4, 2]);
        assert!(Axes::parse(&indices(&[1, 1]), 3, span).is_err());
        assert!(Axes::parse(&indices(&[0]), 3, span).is_err());
        assert!(Axes::parse(&indices(&[4]), 3, span).is_err());
        assert!(Axes::parse(&indices(&[i128::MAX]), 3, span).is_err());
    }

    #[test]
    fn cells_of_a_transposed_frame_share_the_admitted_backing() {
        use super::super::super::{algebra, dense, resources};
        use crate::hir_eval::{repr, Control};

        let _scope = resources::enter(resources::RuntimeOptions::default()).unwrap();
        let span = Span::at(0);
        let source = Dense::pack(
            Rc::from([2, 3]),
            (1..=6).map(|i| exact_i128(i, Domain::Integer)).collect(),
            span,
        )
        .map_err(Control::into_error)
        .unwrap();
        let transposed = algebra::reorder(
            dense(&source, span).map_err(Control::into_error).unwrap(),
            &[1, 0],
            span,
        )
        .map_err(Control::into_error)
        .unwrap();
        let transposed = dense(&transposed, span)
            .map_err(Control::into_error)
            .unwrap();
        let budget = resources::available_memory();
        let frame = Frame::split(transposed, 1, span)
            .map_err(Control::into_error)
            .unwrap();
        assert_eq!(frame.shape(), &[3]);
        let cells = frame.cells(span).map_err(Control::into_error).unwrap();
        let second = cells.at(1, span).map_err(Control::into_error).unwrap();
        assert_eq!(repr(&second), "array [2] [2 5]");
        assert_eq!(resources::available_memory(), budget);
        let frame = Frame::split(transposed, 0, span)
            .map_err(Control::into_error)
            .unwrap();
        let cells = frame.cells(span).map_err(Control::into_error).unwrap();
        let second = cells.at(1, span).map_err(Control::into_error).unwrap();
        assert_eq!(repr(&second), "array [] [4]");
        assert!(Frame::split(transposed, 3, span).is_err());
    }

    #[test]
    fn coordinates_round_trip_in_row_major_order() {
        let shape = [3, 1, 4];
        let mut coords = [0; 3];
        for index in 0..12 {
            decode_coords(index, &shape, &mut coords);
            assert_eq!(coords, [index / 4, 0, index % 4]);
            assert_eq!(row_index(&shape, &coords), index);
        }
        decode_coords(0, &[], &mut []);
        assert_eq!(row_index(&[], &[]), 0);
    }
}
