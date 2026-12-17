//! Sharded positive resolution cache.
//!
//! Parallel relation resolution reads and writes this cache from worker
//! threads. Sharding by caller file keeps the per-lookup lock scope small
//! while preserving the bounded LRU behavior of the single-cache design.

use lru::LruCache;
use parking_lot::Mutex;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::num::NonZeroUsize;

use crate::symbol::SymbolRef;

type CacheKey = (String, String, bool);

/// Positive resolution cache split into independently locked LRU shards.
#[derive(Debug)]
pub(crate) struct ResolutionCacheShards {
    shards: Vec<Mutex<LruCache<CacheKey, Option<SymbolRef>>>>,
}

impl ResolutionCacheShards {
    pub(crate) fn new(total_capacity: usize) -> Self {
        let total = if total_capacity == 0 {
            4096
        } else {
            total_capacity
        };
        const MAX_SHARDS: usize = 16;
        let shard_count = total.clamp(1, MAX_SHARDS);
        let base = total / shard_count;
        let remainder = total % shard_count;
        let shards = (0..shard_count)
            .map(|index| {
                let capacity = base + usize::from(index < remainder);
                let capacity = NonZeroUsize::new(capacity.max(1)).expect("capacity is non-zero");
                Mutex::new(LruCache::new(capacity))
            })
            .collect();
        Self { shards }
    }

    fn shard_index(&self, caller_file: &str) -> usize {
        let mut hasher = DefaultHasher::new();
        caller_file.hash(&mut hasher);
        (hasher.finish() as usize) % self.shards.len()
    }

    pub(crate) fn get(&self, key: &CacheKey) -> Option<Option<SymbolRef>> {
        let shard = &self.shards[self.shard_index(&key.0)];
        shard.try_lock()?.get(key).cloned()
    }

    pub(crate) fn put(&self, key: CacheKey, value: Option<SymbolRef>) {
        let shard = &self.shards[self.shard_index(&key.0)];
        if let Some(mut cache) = shard.try_lock() {
            cache.put(key, value);
        }
    }

    pub(crate) fn clear(&self) {
        for shard in &self.shards {
            shard.lock().clear();
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.shards.iter().map(|shard| shard.lock().len()).sum()
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Remove every entry for which `matches` returns true.
    pub(crate) fn remove_matching(&self, mut matches: impl FnMut(&CacheKey) -> bool) {
        for shard in &self.shards {
            let mut cache = shard.lock();
            let keys_to_remove: Vec<CacheKey> = cache
                .iter()
                .filter(|(key, _)| matches(key))
                .map(|(key, _)| key.clone())
                .collect();
            for key in keys_to_remove {
                cache.pop(&key);
            }
        }
    }
}
