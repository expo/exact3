//! Session-owned bounded LRU cache for immutable plain single-style
//! `Rc<PreparedCore>` paragraphs (`LLP 1186.004` D3).
//!
//! Linked only through `layout/block/src/inline.rs` (`P9`: 0 B in
//! `block_factory_without_inline`), stored on `FragmentArena` (`P12`: zero
//! global state), and retired incrementally through `FragmentArena`.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::{rc::Rc, vec::Vec};
use core::hash::BuildHasherDefault;
use exact_layout::no_std_collections::{DefaultHasher, HashMap};
use exact_layout::{Direction, Epoch, InlineCacheTable, NodeKey};
use exact_text::lines::PreparedCore;

/// Default session byte cap for cached `Rc<PreparedCore>` entries (8 MiB).
pub(crate) const DEFAULT_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Hard entry cap preventing unbounded hash-table growth on tiny paragraphs.
const MAX_ENTRIES: usize = 1024;

type Unseeded = BuildHasherDefault<DefaultHasher>;

/// Sound O(1) cache key for strictly plain single-style text runs
/// (`LLP 1186.004` D3, `1186/bounded-runs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PreparedCacheKey {
    pub(crate) block_node: NodeKey,
    pub(crate) run_index: u32,
    pub(crate) block_epoch: Epoch,
    pub(crate) text_digest: u64,
    pub(crate) source_len: usize,
    pub(crate) env_revision: u64,
    pub(crate) direction: Direction,
    pub(crate) tab_size_bits: u64,
}

struct LruSlot {
    key: PreparedCacheKey,
    core: Rc<PreparedCore>,
    bytes: usize,
    prev: Option<usize>,
    next: Option<usize>,
}

pub(crate) struct PreparedCoreCache {
    index: HashMap<PreparedCacheKey, usize, Unseeded>,
    slots: Vec<LruSlot>,
    head: Option<usize>,
    tail: Option<usize>,
    bytes: usize,
    max_bytes: usize,
}

impl Default for PreparedCoreCache {
    fn default() -> Self {
        Self::with_max_bytes(DEFAULT_MAX_BYTES)
    }
}

impl PreparedCoreCache {
    pub(crate) fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            index: HashMap::default(),
            slots: Vec::new(),
            head: None,
            tail: None,
            bytes: 0,
            max_bytes,
        }
    }

    fn unlink(&mut self, slot: usize) {
        let prev = self.slots[slot].prev;
        let next = self.slots[slot].next;
        match prev {
            Some(p) => self.slots[p].next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.slots[n].prev = prev,
            None => self.tail = prev,
        }
        self.slots[slot].prev = None;
        self.slots[slot].next = None;
    }

    fn push_back(&mut self, slot: usize) {
        let old_tail = self.tail;
        self.slots[slot].prev = old_tail;
        self.slots[slot].next = None;
        match old_tail {
            Some(t) => self.slots[t].next = Some(slot),
            None => self.head = Some(slot),
        }
        self.tail = Some(slot);
    }

    fn move_to_back(&mut self, slot: usize) {
        if self.tail == Some(slot) {
            return;
        }
        self.unlink(slot);
        self.push_back(slot);
    }

    fn pop_front(&mut self) -> Option<Rc<PreparedCore>> {
        let slot = self.head?;
        self.unlink(slot);
        let removed = self.slots.swap_remove(slot);
        self.index.remove(&removed.key);
        self.bytes = self.bytes.saturating_sub(removed.bytes);
        let moved_from = self.slots.len();
        if slot < moved_from {
            let moved = &self.slots[slot];
            let moved_key = moved.key;
            let prev = moved.prev;
            let next = moved.next;
            self.index.insert(moved_key, slot);
            match prev {
                Some(p) => self.slots[p].next = Some(slot),
                None => self.head = Some(slot),
            }
            match next {
                Some(n) => self.slots[n].prev = Some(slot),
                None => self.tail = Some(slot),
            }
        }
        Some(removed.core)
    }

    pub(crate) fn get(&mut self, key: PreparedCacheKey) -> Option<Rc<PreparedCore>> {
        let slot = *self.index.get(&key)?;
        self.move_to_back(slot);
        Some(self.slots[slot].core.clone())
    }

    /// Inserts `core` under `key`, returning any replaced or LRU-evicted cores
    /// so the caller can retire them via `FragmentArena::retire_values` outside
    /// the arena borrow.
    pub(crate) fn insert(
        &mut self,
        key: PreparedCacheKey,
        core: Rc<PreparedCore>,
    ) -> Vec<Rc<PreparedCore>> {
        let mut evicted = Vec::new();
        let cost = core.estimated_bytes().max(64);
        if cost > self.max_bytes {
            return evicted;
        }
        if let Some(&slot) = self.index.get(&key) {
            let prev_core = core::mem::replace(&mut self.slots[slot].core, core);
            let prev_bytes = core::mem::replace(&mut self.slots[slot].bytes, cost);
            self.bytes = self.bytes.saturating_sub(prev_bytes).saturating_add(cost);
            self.move_to_back(slot);
            evicted.push(prev_core);
        } else {
            let slot = self.slots.len();
            self.slots.push(LruSlot {
                key,
                core,
                bytes: cost,
                prev: None,
                next: None,
            });
            self.index.insert(key, slot);
            self.bytes = self.bytes.saturating_add(cost);
            self.push_back(slot);
        }
        while self.bytes > self.max_bytes || self.slots.len() > MAX_ENTRIES {
            let Some(removed) = self.pop_front() else {
                break;
            };
            evicted.push(removed);
        }
        evicted
    }
}

impl InlineCacheTable for PreparedCoreCache {
    fn as_any_mut(&mut self) -> &mut dyn core::any::Any {
        self
    }

    fn close(self: alloc::boxed::Box<Self>, arena: &exact_layout::FragmentArena) {
        let Self { index, slots, .. } = *self;
        arena.retire_values(index);
        arena.retire_values(slots);
    }
}

/// Mixes one text node's identity, epoch, and optional `TextVersion` into the
/// run's O(1) incremental digest (`1186/bounded-runs`).
#[inline]
pub(crate) fn mix_text_node(
    digest: u64,
    node: NodeKey,
    epoch: Epoch,
    version: Option<exact_layout::TextVersion>,
) -> u64 {
    const K: u64 = 0x517cc1b727220a95;
    let mut h = digest;
    h = (h.rotate_left(7) ^ u64::from(node.index)).wrapping_mul(K);
    h = (h.rotate_left(7) ^ u64::from(node.generation)).wrapping_mul(K);
    h = (h.rotate_left(7) ^ epoch.0).wrapping_mul(K);
    h = (h.rotate_left(7) ^ version.map_or(0, |v| v.0.wrapping_add(1))).wrapping_mul(K);
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_layout::{DeterministicShaper, TextStyle};
    use exact_text::{
        items::Items,
        lines::{Prepared, Settings},
    };

    fn prepare_core(text: &str) -> Rc<PreparedCore> {
        let mut shaper = DeterministicShaper::default();
        Prepared::new(
            &Items::plain(text),
            &[TextStyle::default()],
            Settings::default(),
            &mut shaper,
        )
        .unwrap()
        .core
    }

    fn key(index: u32, text: &str) -> PreparedCacheKey {
        PreparedCacheKey {
            block_node: NodeKey {
                index,
                generation: 1,
            },
            run_index: 0,
            block_epoch: Epoch(1),
            text_digest: u64::from(index),
            source_len: text.len(),
            env_revision: 1,
            direction: Direction::Ltr,
            tab_size_bits: 8.0_f64.to_bits(),
        }
    }

    fn lru_keys(cache: &PreparedCoreCache) -> Vec<PreparedCacheKey> {
        let mut keys = Vec::new();
        let mut cur = cache.head;
        while let Some(slot) = cur {
            keys.push(cache.slots[slot].key);
            cur = cache.slots[slot].next;
        }
        keys
    }

    #[test]
    fn cold_oldest_entry_does_not_grow_recency_storage_under_hot_hits() {
        let core_a = prepare_core("Cold paragraph A stays idle in cache.");
        let core_b = prepare_core("Hot paragraph B is laid out at changing widths.");
        let core_c = prepare_core("Third paragraph C forces one LRU eviction.");
        let cost_a = core_a.estimated_bytes().max(64);
        let cost_b = core_b.estimated_bytes().max(64);
        let cost_c = core_c.estimated_bytes().max(64);

        let key_a = key(1, "A");
        let key_b = key(2, "B");
        let key_c = key(3, "C");

        // Fit A and B together, but evict one entry when C is inserted.
        let max_bytes = (cost_a + cost_b).max(cost_b + cost_c);
        assert!(cost_a + cost_b + cost_c > max_bytes);

        let mut cache = PreparedCoreCache::with_max_bytes(max_bytes);
        assert!(cache.insert(key_a, core_a.clone()).is_empty());
        assert!(cache.insert(key_b, core_b.clone()).is_empty());

        for _ in 0..10_000 {
            let hit = cache.get(key_b).expect("B must stay resident");
            assert!(Rc::ptr_eq(&hit, &core_b));
        }

        // Recency storage is strictly bound to resident entries (never 10,002 stamps).
        assert_eq!(cache.index.len(), 2);
        assert_eq!(cache.slots.len(), 2);
        assert_eq!(lru_keys(&cache), alloc::vec![key_a, key_b]);

        // Inserting C must evict cold A before hot B and preserve link integrity.
        let evicted = cache.insert(key_c, core_c.clone());
        assert_eq!(evicted.len(), 1);
        assert!(Rc::ptr_eq(&evicted[0], &core_a));
        assert!(cache.get(key_a).is_none());
        assert!(Rc::ptr_eq(&cache.get(key_b).unwrap(), &core_b));
        assert!(Rc::ptr_eq(&cache.get(key_c).unwrap(), &core_c));
        assert_eq!(cache.index.len(), 2);
        assert_eq!(cache.slots.len(), 2);
        assert_eq!(lru_keys(&cache), alloc::vec![key_b, key_c]);

        // Replacing an existing entry refreshes recency without duplicating slots.
        let core_b2 = prepare_core("Replacement core for B.");
        let replaced = cache.insert(key_b, core_b2.clone());
        assert_eq!(replaced.len(), 1);
        assert!(Rc::ptr_eq(&replaced[0], &core_b));
        assert_eq!(cache.index.len(), 2);
        assert_eq!(cache.slots.len(), 2);
        assert_eq!(lru_keys(&cache), alloc::vec![key_c, key_b]);
    }
}
