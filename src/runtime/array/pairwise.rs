//! Row-major traversal and output storage shared by both execution backends.
use super::*;

pub(in crate::hir_eval) struct Pairwise {
    shape: Rc<[usize]>,
    len: usize,
    next: usize,
    broadcast_axes: Option<([usize; MAX_RANK], [usize; MAX_RANK])>,
    cells: Vec<V>,
    reservation: resources::MemoryReservation,
}

impl Pairwise {
    pub(in crate::hir_eval) fn new(outer: bool, a: &Dense, b: &Dense, span: Span) -> R<Self> {
        let shape = if outer {
            a.shape.iter().chain(b.shape.iter()).copied().collect()
        } else {
            broadcast(&a.shape, &b.shape).map_err(|message| error(span, message))?
        };
        let len = volume(&shape, span)?;
        let reservation = resources::reserve_for::<V>(len).map_err(|why| error(span, why))?;
        let broadcast_axes = (!outer && len != 0).then(|| {
            (
                broadcast_strides(&a.shape, shape.len()),
                broadcast_strides(&b.shape, shape.len()),
            )
        });
        Ok(Self {
            shape,
            len,
            next: 0,
            broadcast_axes,
            cells: Vec::with_capacity(len),
            reservation,
        })
    }

    pub(in crate::hir_eval) fn next(&mut self, a: &Dense, b: &Dense) -> Option<(V, V)> {
        if self.next == self.len {
            return None;
        }
        let (left, right) = match &self.broadcast_axes {
            Some(axes) => broadcast_pair(&self.shape, axes, self.next),
            None => (self.next / b.len(), self.next % b.len()),
        };
        self.next += 1;
        Some((a.value(left), b.value(right)))
    }

    pub(in crate::hir_eval) fn push(&mut self, value: V) {
        self.cells.push(value);
    }

    pub(in crate::hir_eval) fn finish(self, span: Span) -> R<V> {
        Dense::pack_values_reserved(self.shape, self.cells, self.reservation, span)
    }
}
