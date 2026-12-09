//! Session-owned bounded LRU cache for immutable plain single-style
//! `Rc<PreparedCore>` paragraphs (`LLP 1186.004` D3).
//!
//! Linked only through `layout/block/src/inline.rs` (`P9`: 0 B in
//! `block_factory_without_inline`), stored on `FragmentArena` (`P12`: zero
//! global state), and retired incrementally through `FragmentArena`.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::{collections::VecDeque, rc::Rc, vec::Vec};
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

struct CacheEntry {
    core: Rc<PreparedCore>,
    bytes: usize,
    stamp: u64,
}

pub(crate) struct PreparedCoreCache {
    entries: HashMap<PreparedCacheKey, CacheEntry, Unseeded>,
    order: VecDeque<(PreparedCacheKey, u64)>,
    bytes: usize,
    max_bytes: usize,
    seq: u64,
}

impl Default for PreparedCoreCache {
    fn default() -> Self {
        Self::with_max_bytes(DEFAULT_MAX_BYTES)
    }
}

impl PreparedCoreCache {
    pub(crate) fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            entries: HashMap::default(),
            order: VecDeque::new(),
            bytes: 0,
            max_bytes,
            seq: 0,
        }
    }

    #[inline]
    fn next_stamp(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    /// Trims up to a small constant number of stale LRU queue heads per call
    /// so `order` stays bounded without linear scans (`1186/bounded-runs`).
    fn trim_stale_heads(&mut self) {
        if self.order.len() <= self.entries.len().saturating_mul(4) + 64 {
            return;
        }
        for _ in 0..4 {
            let Some(&(key, stamp)) = self.order.front() else {
                break;
            };
            if self.entries.get(&key).is_some_and(|e| e.stamp == stamp) {
                break;
            }
            self.order.pop_front();
        }
    }

    pub(crate) fn get(&mut self, key: PreparedCacheKey) -> Option<Rc<PreparedCore>> {
        let stamp = self.next_stamp();
        let core = {
            let entry = self.entries.get_mut(&key)?;
            entry.stamp = stamp;
            entry.core.clone()
        };
        self.order.push_back((key, stamp));
        self.trim_stale_heads();
        Some(core)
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
        let stamp = self.next_stamp();
        if let Some(prev) = self.entries.insert(
            key,
            CacheEntry {
                core,
                bytes: cost,
                stamp,
            },
        ) {
            self.bytes = self.bytes.saturating_sub(prev.bytes);
            evicted.push(prev.core);
        }
        self.bytes = self.bytes.saturating_add(cost);
        self.order.push_back((key, stamp));
        while (self.bytes > self.max_bytes || self.entries.len() > MAX_ENTRIES)
            && !self.order.is_empty()
        {
            let Some((old_key, old_stamp)) = self.order.pop_front() else {
                break;
            };
            let live = self
                .entries
                .get(&old_key)
                .is_some_and(|e| e.stamp == old_stamp);
            if live {
                if let Some(removed) = self.entries.remove(&old_key) {
                    self.bytes = self.bytes.saturating_sub(removed.bytes);
                    evicted.push(removed.core);
                }
            }
        }
        self.trim_stale_heads();
        evicted
    }
}

impl InlineCacheTable for PreparedCoreCache {
    fn as_any_mut(&mut self) -> &mut dyn core::any::Any {
        self
    }

    fn close(self: alloc::boxed::Box<Self>, arena: &exact_layout::FragmentArena) {
        let Self { entries, order, .. } = *self;
        arena.retire_values(entries);
        arena.retire_values(order);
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
