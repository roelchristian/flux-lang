//! Checked admission for wide exact arithmetic, separate from result ownership.
use crate::hir_eval::{cancellation::Periodic, resources, NumericResult};

// Logical 64-bit words are independent of the machine's BigInt limb width.
fn words(bits: u128) -> u128 {
    bits.div_ceil(64)
}

/// Charge one additional unit per sixteen words of linear work, plus one per
/// 4096 word pairs for product/division/normalization work. This deterministic
/// model is an estimate, not native CPU instruction accounting. The scratch
/// bound is four copies of the rounded live input/intermediate estimates.
pub(super) fn admit(
    widths: &[u128],
    pairs: &[(u128, u128)],
) -> NumericResult<Option<resources::MemoryReservation>> {
    if widths.iter().all(|&bits| bits <= 128) {
        return Ok(None);
    }
    Periodic::new().step()?;
    let linear = widths
        .iter()
        .try_fold(0u128, |total, &bits| total.checked_add(words(bits)))
        .ok_or(resources::TRACKED_MEMORY_LIMIT)?;
    let bytes = linear
        .checked_mul(32)
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or(resources::TRACKED_MEMORY_LIMIT)?;
    let model = pairs
        .iter()
        .try_fold(0u128, |total, &(a, b)| {
            total.checked_add(words(a).checked_mul(words(b))?)
        })
        .ok_or(resources::WORK_LIMIT)?;
    let units = linear
        .div_ceil(16)
        .checked_add(model.div_ceil(4096))
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(resources::WORK_LIMIT)?;
    let memory = resources::reserve(bytes)?;
    resources::charge_native_work(units)?;
    Ok(Some(memory))
}

/// Upper bit count for multiplying nonnegative magnitudes. Zero/one are
/// exact fast paths. At most two u64-derived widths are summed here.
pub(super) fn product_bits(a: u128, b: u128) -> u128 {
    match (a, b) {
        (0, _) | (_, 0) => 0,
        (1, n) | (n, 1) => n,
        _ => a + b,
    }
}

/// 3322/1000 is just above log2(10), giving a portable upper bit bound.
pub(super) fn ten_bits(scale: u32) -> u128 {
    (u128::from(scale) * 3322).div_ceil(1000) + 1
}

pub(super) fn power_bits(bits: u128, exponent: u32) -> u128 {
    if bits < 2 {
        bits
    } else {
        bits * u128::from(exponent)
    }
}
