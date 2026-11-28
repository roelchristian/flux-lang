//! Allocation-free proof shape and root-relative packed leaf readers.
use super::kernel::{Domain, Lane};
use crate::hir_eval::{
    array::{self, Dense},
    resources::RANK_CEILING as RANK,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shape {
    extents: [usize; RANK],
    rank: usize,
    pub(super) len: usize,
}

impl Shape {
    pub(super) fn new(dims: &[usize]) -> Option<Self> {
        let len = array::checked_volume(dims).ok()?;
        let mut extents = [0; RANK];
        extents.get_mut(..dims.len())?.copy_from_slice(dims);
        Some(Self {
            extents,
            rank: dims.len(),
            len,
        })
    }

    pub(super) fn dims(&self) -> &[usize] {
        &self.extents[..self.rank]
    }

    pub(super) fn broadcast(a: Self, b: Self) -> Option<Self> {
        let mut dims = [0; RANK];
        let rank = array::broadcast_shape(a.dims(), b.dims(), &mut dims).ok()?;
        Self::new(&dims[..rank])
    }

    pub(super) fn remove_last(self) -> Option<(Self, usize)> {
        let (&width, prefix) = self.dims().split_last()?;
        Some((Self::new(prefix)?, width))
    }
}

enum Buffer<'a> {
    Real(&'a [f64]),
    Bool(&'a [bool]),
    Integer(&'a [i64]),
    Natural(&'a [u64]),
}

impl Buffer<'_> {
    fn real(&self, slot: usize) -> Option<f64> {
        Some(match self {
            Self::Real(xs) => *xs.get(slot)?,
            Self::Integer(xs) => *xs.get(slot)? as f64,
            Self::Natural(xs) => *xs.get(slot)? as f64,
            Self::Bool(_) => return None,
        })
    }

    fn fill_real(&self, range: std::ops::Range<usize>, out: &mut [f64]) -> Option<()> {
        match self {
            Self::Real(xs) => out.copy_from_slice(xs.get(range)?),
            Self::Integer(xs) => {
                for (dst, &src) in out.iter_mut().zip(xs.get(range)?) {
                    *dst = src as f64;
                }
            }
            Self::Natural(xs) => {
                for (dst, &src) in out.iter_mut().zip(xs.get(range)?) {
                    *dst = src as f64;
                }
            }
            Self::Bool(_) => return None,
        }
        Some(())
    }

    fn len(&self) -> usize {
        match self {
            Self::Real(xs) => xs.len(),
            Self::Bool(xs) => xs.len(),
            Self::Integer(xs) => xs.len(),
            Self::Natural(xs) => xs.len(),
        }
    }
}

enum Access<'a> {
    Empty,
    Scalar(Lane),
    Contiguous(Buffer<'a>),
    Strided(Buffer<'a>, usize, [usize; RANK], usize),
}

pub(super) struct Reader<'a>(Access<'a>);

impl<'a> Reader<'a> {
    pub(super) fn scalar(value: Lane) -> Self {
        Self(Access::Scalar(value))
    }

    pub(super) fn has_dense_storage(input: &Dense, domain: Domain) -> bool {
        input.len() == 0
            || match domain {
                Domain::Real => input.real_view().is_some(),
                Domain::Bool => input.bool_view().is_some(),
                Domain::Integer => input.int_view().is_some(),
                Domain::Natural => input.nat_view().is_some(),
            }
    }

    pub(super) fn dense(input: &'a Dense, domain: Domain, output: Shape) -> Option<Self> {
        let own = input.shape();
        let out = output.dims();
        let pad = out.len().checked_sub(own.len())?;
        if own
            .iter()
            .zip(&out[pad..])
            .any(|(width, out)| *width != 1 && width != out)
        {
            return None;
        }
        if output.len == 0 {
            return Some(Self(Access::Empty));
        }
        let linear = if own != out {
            None
        } else {
            match domain {
                Domain::Real => input.real_slice().map(Buffer::Real),
                Domain::Bool => input.bool_slice().map(Buffer::Bool),
                Domain::Integer => input.int_slice().map(Buffer::Integer),
                Domain::Natural => input.nat_slice().map(Buffer::Natural),
            }
        };
        if let Some(buffer) = linear {
            if buffer.len() != output.len {
                return None;
            }
            return Some(Self(Access::Contiguous(buffer)));
        }
        let (buffer, physical, base) = match domain {
            Domain::Real => {
                let (values, physical, base) = input.real_view()?;
                (Buffer::Real(values), physical, base)
            }
            Domain::Bool => {
                let (values, physical, base) = input.bool_view()?;
                (Buffer::Bool(values), physical, base)
            }
            Domain::Integer => {
                let (values, physical, base) = input.int_view()?;
                (Buffer::Integer(values), physical, base)
            }
            Domain::Natural => {
                let (values, physical, base) = input.nat_view()?;
                (Buffer::Natural(values), physical, base)
            }
        };
        if physical.len() != own.len() {
            return None;
        }
        let mut strides = [0; RANK];
        for (i, (&dim, &step)) in own.iter().zip(physical).enumerate() {
            if dim != 1 {
                strides[pad + i] = step;
            }
        }
        // This also validates the overflow assumptions in the hot index
        // traversal. No coordinates or products are formed for zero volume.
        let max = out
            .iter()
            .zip(strides)
            .try_fold(base, |last, (&dim, step)| {
                last.checked_add((dim - 1).checked_mul(step)?)
            })?;
        if max >= buffer.len() {
            return None;
        }
        Some(Self(Access::Strided(buffer, base, strides, out.len())))
    }

    pub(super) fn needs_coords(&self) -> bool {
        matches!(self.0, Access::Strided(..))
    }

    pub(super) fn fill_real(
        &self,
        start: usize,
        coords: &[[usize; RANK]],
        out: &mut [f64],
    ) -> Option<()> {
        match &self.0 {
            Access::Scalar(Lane::Real(value)) => out.fill(f64::from_bits(*value)),
            Access::Contiguous(buffer) => buffer.fill_real(start..start + out.len(), out)?,
            Access::Strided(buffer, base, strides, rank) => {
                for (dst, coord) in out.iter_mut().zip(coords) {
                    *dst = buffer.real(offset(&coord[..*rank], *base, &strides[..*rank]))?;
                }
            }
            _ => return None,
        }
        // Defensive even if all current checked real producers are finite.
        out.iter().all(|v| v.is_finite()).then_some(())
    }

    pub(super) fn fill_bool(
        &self,
        start: usize,
        coords: &[[usize; RANK]],
        out: &mut [bool],
    ) -> Option<()> {
        match &self.0 {
            Access::Scalar(Lane::Bool(value)) => out.fill(*value),
            Access::Contiguous(Buffer::Bool(xs)) => {
                out.copy_from_slice(xs.get(start..start + out.len())?)
            }
            Access::Strided(Buffer::Bool(xs), base, strides, rank) => {
                for (dst, coord) in out.iter_mut().zip(coords) {
                    *dst = *xs.get(offset(&coord[..*rank], *base, &strides[..*rank]))?;
                }
            }
            _ => return None,
        }
        Some(())
    }
}

fn offset(coords: &[usize], base: usize, strides: &[usize]) -> usize {
    // Reader admission checked the furthest reachable physical offset.
    coords
        .iter()
        .zip(strides)
        .fold(base, |at, (&coord, &stride)| at + coord * stride)
}
