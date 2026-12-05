//! Shared trailing-cell traversal for rank and window maps.
use super::*;

pub(in crate::hir_eval) struct RankCells {
    frame: Rc<[usize]>,
    layout: Option<CellLayout>,
    len: usize,
    next: usize,
    output: Vec<V>,
    reservation: resources::MemoryReservation,
}

struct CellLayout {
    shape: Rc<[usize]>,
    strides: Rc<[usize]>,
    len: usize,
}

impl RankCells {
    pub(in crate::hir_eval) fn new(rank: usize, input: &Dense, span: Span) -> R<Self> {
        let split = input
            .shape
            .len()
            .checked_sub(rank)
            .ok_or_else(|| error(span, "requested cell rank exceeds array rank"))?;
        let frame: Rc<[usize]> = Rc::from(&input.shape[..split]);
        let len = volume(&frame, span)?;
        let reservation = resources::reserve_for::<V>(len).map_err(|why| error(span, why))?;
        let output = Vec::with_capacity(len);
        // An empty frame does not validate or construct inaccessible cells.
        let layout = if len == 0 {
            None
        } else {
            let shape: Rc<[usize]> = Rc::from(&input.shape[split..]);
            let len = volume(&shape, span)?;
            Some(CellLayout {
                shape,
                strides: Rc::from(&input.strides[split..]),
                len,
            })
        };
        Ok(Self {
            frame,
            layout,
            len,
            next: 0,
            output,
            reservation,
        })
    }

    pub(in crate::hir_eval) fn next(&mut self, input: &Dense, span: Span) -> R<Option<V>> {
        if self.next == self.len {
            return Ok(None);
        }
        let Some(layout) = &self.layout else {
            return Err(invariant(span, "nonempty rank frame lost its cell layout"));
        };
        let offset = if layout.len == 0 {
            0
        } else {
            input.logical_offset(self.next * layout.len)
        };
        self.next += 1;
        input
            .view(layout.shape.clone(), layout.strides.clone(), offset, span)
            .map(Some)
    }

    pub(in crate::hir_eval) fn push(&mut self, value: V) {
        self.output.push(value);
    }

    pub(in crate::hir_eval) fn finish(self, span: Span) -> R<V> {
        Dense::pack_values_reserved(self.frame, self.output, self.reservation, span)
    }
}
