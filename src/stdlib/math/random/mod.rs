//! Explicit, reproducible, non-cryptographic random streams. Neither generator
//! nor samplers consult the host, a clock, or global mutable state.
mod sampling;
#[cfg(test)]
mod tests;

pub(crate) use sampling::{Limits, RandomError, Sampler};

/// The full recipe, including stream derivation and sample ordering.
pub(crate) const VERSION: u64 = 1;
const STEP: u64 = 0x9e37_79b9_7f4a_7c15;
const DERIVE_DOMAIN: u64 = 0xd2b7_4407_b1ce_6e93;

/// Version 1 uses the fixed-step SplitMix64 generator. The application stores
/// the algorithm version separately from the state word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct State(u64);

impl State {
    pub(crate) const fn from_seed(seed: u64) -> Self {
        Self(seed)
    }

    pub(crate) const fn word(self) -> u64 {
        self.0
    }

    const fn uint(self) -> (Self, u64) {
        let next = self.0.wrapping_add(STEP);
        (Self(next), mix(next))
    }

    /// Uniform on a binary grid with 53 fractional bits, in [0, 1).
    pub(crate) fn real(self) -> (Self, f64) {
        let (next, bits) = self.uint();
        (next, unit_half_open(bits))
    }

    /// Uniform on 52-bit bin midpoints, strictly in (0, 1).
    /// The half-integer is exactly representable, including the largest bin.
    pub(crate) fn open_real(self) -> (Self, f64) {
        let (next, bits) = self.uint();
        (next, unit_open(bits))
    }

    /// Derive a repeatable, labelled starting point without consuming the
    /// parent stream. This does not promise disjoint streams.
    pub(crate) const fn derive(self, label: u64) -> Self {
        Self(mix(self.0 ^ mix(label ^ DERIVE_DOMAIN)))
    }
}

// Steele, Lea and Flood, OOPSLA 2014 (DOI 10.1145/2660193.2660195).
// Fixed-step variant published by Vigna: https://prng.di.unimi.it/splitmix.c
const fn mix(word: u64) -> u64 {
    let high = (word ^ (word >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let low = (high ^ (high >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    low ^ (low >> 31)
}

fn unit_half_open(bits: u64) -> f64 {
    (bits >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
}

fn unit_open(bits: u64) -> f64 {
    ((bits >> 12) as f64 + 0.5) * (1.0 / (1u64 << 52) as f64)
}
