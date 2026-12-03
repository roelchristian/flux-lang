//! Workspace and bit schedule shared by the real and exact square powers.
use super::{Ctx, Result};
use crate::hir_eval::resources::MemoryReservation;
use num_bigint::BigUint;

pub(super) struct PowerBuffer<T> {
    pub(super) cells: Vec<T>,
    pub(super) reservation: MemoryReservation,
}

impl<T> PowerBuffer<T> {
    pub(super) fn new(ctx: &Ctx<'_, '_>, len: usize) -> Result<Self> {
        Self::allocate(ctx, len, &mut None)
    }

    pub(super) fn allocate(
        ctx: &Ctx<'_, '_>,
        len: usize,
        admission: &mut Option<MemoryReservation>,
    ) -> Result<Self> {
        let reservation = match admission {
            Some(admission) => admission
                .split_for::<T>(len)
                .map_err(|message| ctx.host(message))?,
            None => ctx.reserve::<T>(len)?,
        };
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(len)
            .map_err(|_| ctx.host("linear algebra allocation exceeded host resources"))?;
        Ok(Self { cells, reservation })
    }
}

fn product<T>(
    ctx: &mut Ctx<'_, '_>,
    spare: &mut Option<PowerBuffer<T>>,
    admission: &mut Option<MemoryReservation>,
    a: &PowerBuffer<T>,
    b: &PowerBuffer<T>,
    multiply: &mut impl FnMut(&[T], &[T], &mut Vec<T>, &mut Ctx<'_, '_>) -> Result<()>,
) -> Result<PowerBuffer<T>> {
    let mut output = match spare.take() {
        Some(buffer) => buffer,
        None => PowerBuffer::allocate(ctx, a.cells.len(), admission)?,
    };
    multiply(&a.cells, &b.cells, &mut output.cells, ctx)?;
    Ok(output)
}

fn release<T>(mut buffer: PowerBuffer<T>) -> PowerBuffer<T> {
    // Keep its admitted capacity but drop any old exact payloads.
    buffer.cells.clear();
    buffer
}

/// The low-bit order matches the original powers. In particular do not
/// multiply by identity at the first set bit, or rearrange squaring and an
/// accumulator multiplication. A one-bit exponent can move its last base.
pub(super) fn positive_power<T: Clone>(
    ctx: &mut Ctx<'_, '_>,
    mut base: PowerBuffer<T>,
    exponent: &BigUint,
    mut admission: Option<MemoryReservation>,
    mut before_bit: impl FnMut(&mut Ctx<'_, '_>) -> Result<()>,
    mut multiply: impl FnMut(&[T], &[T], &mut Vec<T>, &mut Ctx<'_, '_>) -> Result<()>,
) -> Result<PowerBuffer<T>> {
    let bits = exponent.bits();
    let mut accumulated = None;
    let mut spare = None;
    for bit in 0..bits {
        before_bit(ctx)?;
        let last = bit + 1 == bits;
        if exponent.bit(bit) {
            accumulated = Some(if let Some(previous) = accumulated {
                let next = product(
                    ctx,
                    &mut spare,
                    &mut admission,
                    &previous,
                    &base,
                    &mut multiply,
                )?;
                spare = Some(release(previous));
                next
            } else if last {
                return Ok(base);
            } else {
                let mut first = match spare.take() {
                    Some(buffer) => buffer,
                    None => PowerBuffer::allocate(ctx, base.cells.len(), &mut admission)?,
                };
                first.cells.extend_from_slice(&base.cells);
                first
            });
        }
        if !last {
            let next = product(ctx, &mut spare, &mut admission, &base, &base, &mut multiply)?;
            spare = Some(release(std::mem::replace(&mut base, next)));
        }
    }
    accumulated.ok_or_else(|| ctx.invariant("positive matrix power has no set exponent bit"))
}
