//! Shared diagonal geometry. Public operations keep their own rank checks,
//! diagnostics and allocation policies.
use super::{error, Dense, Rc, Span, R, V};

#[derive(Clone, Copy)]
pub(in crate::hir_eval) struct Diagonal {
    rows: usize,
    cols: usize,
}

impl Diagonal {
    pub(in crate::hir_eval) fn square(order: usize) -> Self {
        Self {
            rows: order,
            cols: order,
        }
    }

    pub(in crate::hir_eval) fn from_matrix(shape: &[usize]) -> Option<Self> {
        let &[rows, cols] = shape else {
            return None;
        };
        Some(Self { rows, cols })
    }

    pub(in crate::hir_eval) fn shape(self) -> [usize; 2] {
        [self.rows, self.cols]
    }

    pub(in crate::hir_eval) fn len(self) -> usize {
        self.rows.min(self.cols)
    }

    /// Logical positions in an admitted matrix, independent of its storage
    /// strides. Callers constructing a matrix first check its full volume.
    pub(in crate::hir_eval) fn indices(self) -> impl ExactSizeIterator<Item = usize> {
        (0..self.len()).map(move |i| i * self.cols + i)
    }

    pub(in crate::hir_eval) fn write<T>(self, cells: &mut [T], diagonal: impl Iterator<Item = T>) {
        for (index, value) in self.indices().zip(diagonal) {
            cells[index] = value;
        }
    }
}

pub(super) fn view(input: &Dense, span: Span) -> R<V> {
    let diagonal = Diagonal::from_matrix(input.shape())
        .ok_or_else(|| error(span, "arr.diag requires a rank-two array"))?;
    let len = diagonal.len();
    let stride = if len <= 1 {
        0
    } else {
        input.strides[0]
            .checked_add(input.strides[1])
            .ok_or_else(|| error(span, "array diagonal stride exceeds the resource limit"))?
    };
    input.view(Rc::from([len]), Rc::from([stride]), input.offset, span)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_diagonal_uses_width_and_does_not_index_empty_axes() {
        assert_eq!(
            Diagonal::from_matrix(&[2, 3])
                .unwrap()
                .indices()
                .collect::<Vec<_>>(),
            [0, 4]
        );
        assert_eq!(
            Diagonal::from_matrix(&[3, 2])
                .unwrap()
                .indices()
                .collect::<Vec<_>>(),
            [0, 3]
        );
        assert_eq!(
            Diagonal::from_matrix(&[0, usize::MAX])
                .unwrap()
                .indices()
                .len(),
            0
        );
        assert!(Diagonal::from_matrix(&[4]).is_none());
    }
}
