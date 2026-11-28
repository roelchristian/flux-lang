//! Shared logical traversal for an ordered selection of dense axes.

use super::{
    super::{algebra, Dense, Span, R, V},
    layout::Axes,
};

/// Move the selected axes to the end as a shared-storage view. Each logical
/// lane is then contiguous in *iteration order*, regardless of its physical
/// strides. The last supplied axis runs fastest.
pub(super) fn view(input: &Dense, axes: &Axes, span: Span) -> R<V> {
    let permutation = axes
        .remaining()
        .iter()
        .chain(axes.selected())
        .copied()
        .collect::<Vec<_>>();
    algebra::reorder(input, &permutation, span)
}

pub(super) fn lane(input: &Dense, index: usize, width: usize) -> impl Iterator<Item = V> + '_ {
    // The admitted view volume bounds index * width; an empty lane is never
    // dereferenced. A rank-zero cell has width one, not zero.
    let start = index * width;
    (start..start + width).map(|flat| input.value(flat))
}
