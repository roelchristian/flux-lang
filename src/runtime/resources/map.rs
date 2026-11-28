//! Lexical hash storage and its allocation lease.
use super::{MemoryReservation, TRACKED_MEMORY_LIMIT};
use crate::hir_eval::NumericResult;
use std::{collections::HashMap, hash::Hash, mem::align_of};

/// Hash buckets belong to this map's original evaluation even if a nested
/// runtime temporarily installs a different resource policy.
pub(in crate::hir_eval) struct TrackedMap<K, V> {
    items: HashMap<K, V>,
    memory: MemoryReservation,
}

impl<K, V> Default for TrackedMap<K, V> {
    fn default() -> Self {
        Self {
            items: HashMap::new(),
            memory: MemoryReservation::empty(),
        }
    }
}

impl<K: Eq + Hash, V> TrackedMap<K, V> {
    pub(in crate::hir_eval) fn get(&self, key: &K) -> Option<&V> {
        self.items.get(key)
    }

    pub(in crate::hir_eval) fn prepare(&mut self, key: &K) -> NumericResult<()> {
        if self.items.len() < self.items.capacity() || self.items.contains_key(key) {
            return Ok(());
        }
        let want = self
            .items
            .len()
            .checked_add(1)
            .ok_or(TRACKED_MEMORY_LIMIT)?;

        // Model the Rust 1.85 hash table's 7/8 usable load factor, rounded
        // bucket capacity, and a control byte per bucket. Conservatively
        // leave two groups for alignment and the mirrored control suffix.
        // This accounts backing capacity, not process RSS or allocator
        // bookkeeping. We never require an implementation-private API.
        let for_load = want
            .checked_add(want.div_ceil(7))
            .ok_or(TRACKED_MEMORY_LIMIT)?;
        let buckets = for_load
            .checked_next_power_of_two()
            .ok_or(TRACKED_MEMORY_LIMIT)?
            .max(4);
        let overhead = 2 * align_of::<(K, V)>().max(16);
        let bytes = size_of::<(K, V)>()
            .checked_add(1)
            .and_then(|stride| stride.checked_mul(buckets))
            .and_then(|n| n.checked_add(overhead))
            .ok_or(TRACKED_MEMORY_LIMIT)?;

        // Old and new buckets may coexist during rehashing. On a failed
        // grow the old capacity and its owner stay unchanged.
        let memory = self.memory.additional(bytes)?;
        self.items
            .try_reserve(1)
            .map_err(|_| TRACKED_MEMORY_LIMIT)?;
        self.memory = memory;
        Ok(())
    }

    pub(in crate::hir_eval) fn try_insert(&mut self, key: K, value: V) -> NumericResult<()> {
        self.prepare(&key)?;
        self.items.insert(key, value);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::resources::{
        available_memory, enter_measured, ResourcePolicy, RuntimeOptions,
    };

    #[test]
    fn map_replacement_reuses_capacity_and_drop_releases_last_lease() {
        let cap = 4096;
        let _scope = enter_measured(
            RuntimeOptions {
                resources: ResourcePolicy {
                    max_memory: cap,
                    ..Default::default()
                },
                ..Default::default()
            },
            true,
        )
        .unwrap();
        let mut map = TrackedMap::default();
        map.try_insert(1u32, 2u32).unwrap();
        let after_first = available_memory();
        assert!(after_first < cap);
        map.try_insert(1, 3).unwrap();
        assert_eq!(available_memory(), after_first);
        for i in 2..24 {
            map.try_insert(i, i).unwrap();
        }
        assert!(available_memory() < after_first);
        assert_eq!(map.get(&1), Some(&3));
        drop(map);
        assert_eq!(available_memory(), cap);
    }

    #[test]
    fn rejected_growth_leaves_old_entries_and_replacement_usable() {
        let cap = 120;
        let _scope = enter_measured(
            RuntimeOptions {
                resources: ResourcePolicy {
                    max_memory: cap,
                    ..Default::default()
                },
                ..Default::default()
            },
            false,
        )
        .unwrap();
        let mut map = TrackedMap::default();
        for i in 0..3 {
            map.try_insert(i, 10u64).unwrap();
        }
        let admitted = available_memory();
        assert!(map.try_insert(3, 23).is_err());
        assert_eq!(available_memory(), admitted);
        assert_eq!(map.get(&3), None);
        assert_eq!(map.get(&1), Some(&10));
        map.try_insert(1, 99).unwrap();
        assert_eq!(map.get(&1), Some(&99));
        assert_eq!(available_memory(), admitted);
    }
}
