//! Bounded unbiased indexing and ordered sampling, all on a local stream.
use super::{mix, State};
use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    mem::size_of,
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// Maximum number of raw words, including words rejected by index draws.
    pub(crate) max_words: usize,
    /// Maximum cells in a result, including outer replicate slots.
    pub(crate) max_elements: usize,
    /// Logical output and scratch bytes for one request.
    pub(crate) max_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RandomError {
    EmptyPopulation,
    SampleTooLarge,
    Budget,
    Allocation,
}

type Result<T> = std::result::Result<T, RandomError>;

/// Temporary state for a single request. Only a successful result exports
/// its next state; callers can account for words consumed on either outcome.
pub(crate) struct Sampler {
    state: State,
    limits: Limits,
    words: usize,
}

impl Sampler {
    pub(crate) const fn new(state: State, limits: Limits) -> Self {
        Self {
            state,
            limits,
            words: 0,
        }
    }

    pub(crate) const fn state(&self) -> State {
        self.state
    }

    pub(crate) const fn words_used(&self) -> usize {
        self.words
    }

    fn next_word(&mut self) -> Result<u64> {
        if self.words == self.limits.max_words {
            return Err(RandomError::Budget);
        }
        let (next, word) = self.state.uint();
        self.state = next;
        self.words += 1;
        Ok(word)
    }

    /// One-based uniform draw, avoiding modulo bias even at u64::MAX.
    /// A deterministic singleton draw does not consume a word.
    pub(crate) fn index(&mut self, population: u64) -> Result<u64> {
        match population {
            0 => Err(RandomError::EmptyPopulation),
            1 => Ok(1),
            n => {
                // Of all 2^64 words, keep only a multiple of n in the
                // upper range. Each residue then has the same multiplicity.
                let threshold = n.wrapping_neg() % n;
                loop {
                    let word = self.next_word()?;
                    if word >= threshold {
                        return Ok(word % n + 1);
                    }
                }
            }
        }
    }

    fn check(&self, elements: usize, bytes: Option<usize>, min_words: usize) -> Result<()> {
        if elements > self.limits.max_elements
            || bytes.is_none_or(|bytes| bytes > self.limits.max_bytes)
            || min_words > self.limits.max_words - self.words
        {
            Err(RandomError::Budget)
        } else {
            Ok(())
        }
    }

    pub(crate) fn sample_indices(
        &mut self,
        population: u64,
        count: usize,
        replace: bool,
    ) -> Result<Vec<u64>> {
        if count == 0 {
            return Ok(Vec::new());
        }
        if population == 0 {
            return Err(RandomError::EmptyPopulation);
        }
        if !replace {
            let requested = u64::try_from(count).map_err(|_| RandomError::SampleTooLarge)?;
            if requested > population {
                return Err(RandomError::SampleTooLarge);
            }
            if requested == population {
                return self.permutation(count);
            }
        }
        let direct = replace || count == 1;
        let bytes = count.checked_mul(size_of::<u64>());
        // Reserve a conservative amount for hash buckets, controls and
        // load-factor slack. Scratch scales with draws, not population.
        let bytes = if direct {
            bytes
        } else {
            bytes.and_then(|bytes| {
                bytes
                    .checked_add(count.checked_mul(4 * (size_of::<(u64, u64)>() + 1))?)?
                    .checked_add(32)
            })
        };
        self.check(count, bytes, if population == 1 { 0 } else { count })?;
        let mut result = vector(count)?;
        if direct {
            for _ in 0..count {
                result.push(self.index(population)?);
            }
        } else {
            let mut swapped = Positions::default();
            swapped
                .try_reserve(count)
                .map_err(|_| RandomError::Allocation)?;
            // Partial forward Fisher-Yates over a virtual array [1..n].
            // Only displaced positions are stored; iteration order of this
            // map never affects any draw or observable order.
            for i in 0..count as u64 {
                let j = i + (self.index(population - i)? - 1);
                let selected = swapped.remove(&j).unwrap_or(j);
                if j != i {
                    let first = swapped.remove(&i).unwrap_or(i);
                    swapped.insert(j, first);
                }
                result.push(selected + 1);
            }
        }
        Ok(result)
    }

    pub(crate) fn permutation(&mut self, len: usize) -> Result<Vec<u64>> {
        let end = u64::try_from(len).map_err(|_| RandomError::Budget)?;
        self.check(
            len,
            len.checked_mul(size_of::<u64>()),
            len.saturating_sub(1),
        )?;
        let mut values = vector(len)?;
        values.extend(1..=end);
        self.shuffle_in_place(&mut values)?;
        Ok(values)
    }

    pub(crate) fn shuffle<T: Clone>(&mut self, items: &[T]) -> Result<Vec<T>> {
        let len = items.len();
        self.check(len, len.checked_mul(size_of::<T>()), len.saturating_sub(1))?;
        let mut values = vector(items.len())?;
        values.extend_from_slice(items);
        self.shuffle_in_place(&mut values)?;
        Ok(values)
    }

    fn shuffle_in_place<T>(&mut self, values: &mut [T]) -> Result<()> {
        let end = values.len();
        let len = u64::try_from(end).map_err(|_| RandomError::Budget)?;
        for i in 0..end.saturating_sub(1) {
            let offset = self.index(len - i as u64)? - 1;
            values.swap(i, i + offset as usize);
        }
        Ok(())
    }

    /// Independent resamples in replicate order, each using replacement.
    pub(crate) fn bootstrap_indices(
        &mut self,
        population: u64,
        draws: usize,
        replicates: usize,
    ) -> Result<Vec<Vec<u64>>> {
        if population == 0 && draws != 0 && replicates != 0 {
            return Err(RandomError::EmptyPopulation);
        }
        let cells = draws.checked_mul(replicates).ok_or(RandomError::Budget)?;
        let elements = cells.checked_add(replicates).ok_or(RandomError::Budget)?;
        let bytes = cells
            .checked_mul(size_of::<u64>())
            .and_then(|cells| cells.checked_add(replicates.checked_mul(size_of::<Vec<u64>>())?));
        self.check(elements, bytes, if population <= 1 { 0 } else { cells })?;
        let mut result = vector(replicates)?;
        for _ in 0..replicates {
            let mut row = vector(draws)?;
            for _ in 0..draws {
                row.push(self.index(population)?);
            }
            result.push(row);
        }
        Ok(result)
    }
}

fn vector<T>(capacity: usize) -> Result<Vec<T>> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(capacity)
        .map_err(|_| RandomError::Allocation)?;
    Ok(result)
}

// Unlike a default RandomState, this map never requires ambient entropy.
type Positions = HashMap<u64, u64, BuildHasherDefault<PositionHasher>>;

#[derive(Default)]
struct PositionHasher(u64);

impl Hasher for PositionHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = mix(self.0 ^ u64::from(*byte));
        }
    }

    fn write_u64(&mut self, position: u64) {
        self.0 = mix(position);
    }
}
