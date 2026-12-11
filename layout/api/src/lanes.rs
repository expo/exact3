//! Persistent incremental placement records for CSS Grid Lanes (`display: grid-lanes`).
//! Stored behind a P9 trait object on `FragmentArena` so sessions without Grid Lanes
//! link no table code and pay zero per-arena overhead.
use crate::no_std_collections::HashMap;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{
    AlignItems, FragmentArena, FragmentId, GridAlignment, LayoutPoint, LayoutSides, LayoutUnit,
    NodeKey, SpaceId,
};
use alloc::{boxed::Box, rc::Rc, vec::Vec};

/// Stride (in in-flow items) between saved Grid Lanes checkpoints.
pub const LANE_CHECKPOINT_STRIDE: usize = 32;
/// Chunk size for persistent `LaneItemList` storage (O(1) tail append & point update).
pub const LANE_CHUNK_SIZE: usize = 64;

/// Compact per-item placement metadata recorded for incremental Grid Lanes updates (12 B).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaneItemRecord {
    pub start_lane: u16,
    pub span: u16,
    /// Outer stacking-axis start relative to content-box start (in 1/64 px).
    pub stack_start: i32,
    /// Outer stacking-axis extent (margin_before + border_box + margin_after, in 1/64 px).
    pub outer_stack: i32,
}

/// Persistent chunked list of `LaneItemRecord`s (64 items/chunk).
/// Cloning copies only the `Rc` chunk directory (`N / 64` pointers), so appending 1 item
/// or updating 1 item copies at most one 64-item chunk (`768 B`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaneItemList {
    chunks: Vec<Rc<Vec<LaneItemRecord>>>,
    len: usize,
}

impl LaneItemList {
    #[inline]
    pub fn with_capacity(cap: usize) -> Self {
        let chunks = Vec::with_capacity(cap.div_ceil(LANE_CHUNK_SIZE));
        Self { chunks, len: 0 }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn get(&self, index: usize) -> Option<LaneItemRecord> {
        let chunk = self.chunks.get(index / LANE_CHUNK_SIZE)?;
        chunk.get(index % LANE_CHUNK_SIZE).copied()
    }

    #[inline]
    pub fn push(&mut self, item: LaneItemRecord) {
        let needs_chunk = self
            .chunks
            .last()
            .is_none_or(|c| c.len() >= LANE_CHUNK_SIZE);
        if needs_chunk {
            let mut v = Vec::with_capacity(LANE_CHUNK_SIZE);
            v.push(item);
            self.chunks.push(Rc::new(v));
        } else {
            let last = self.chunks.last_mut().unwrap();
            Rc::make_mut(last).push(item);
        }
        self.len += 1;
    }

    #[inline]
    pub fn set(&mut self, index: usize, item: LaneItemRecord) {
        let ci = index / LANE_CHUNK_SIZE;
        let oi = index % LANE_CHUNK_SIZE;
        if let Some(chunk) = self.chunks.get_mut(ci) {
            if chunk.get(oi).copied() != Some(item) {
                Rc::make_mut(chunk)[oi] = item;
            }
        }
    }

    pub fn truncate(&mut self, new_len: usize) {
        if new_len >= self.len {
            return;
        }
        let full_chunks = new_len / LANE_CHUNK_SIZE;
        let rem = new_len % LANE_CHUNK_SIZE;
        if rem == 0 {
            self.chunks.truncate(full_chunks);
        } else {
            self.chunks.truncate(full_chunks + 1);
            if let Some(last) = self.chunks.last_mut() {
                Rc::make_mut(last).truncate(rem);
            }
        }
        self.len = new_len;
    }
}

/// Sparse checkpoint of Grid Lanes running state right before `item_idx`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneCheckpoint {
    pub item_idx: usize,
    pub cursor: u32,
    pub running_pos: Vec<i64>,
    pub has_item: u64,
}

/// Saved incremental state for a Grid Lanes container's last completed layout.
/// Holds no retained `FragmentId` references (matched against `prev_frag` by ID).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanesRecord {
    pub fragment: FragmentId,
    pub space: SpaceId,
    pub run_serial: u64,
    /// Track axis: `0` for column lanes (stacking vertically), `1` for row lanes.
    pub grid_axis: u8,
    pub track_starts: Vec<i64>,
    pub track_sizes: Vec<LayoutUnit>,
    pub equal_tracks: bool,
    pub grid_gap: LayoutUnit,
    pub stack_gap: LayoutUnit,
    pub tolerance: i64,
    pub tolerance_infinite: bool,
    pub content_start: LayoutPoint,
    pub padding: LayoutSides,
    pub border: LayoutSides,
    pub justify_items: GridAlignment,
    pub align_items: AlignItems,
    /// Sparse checkpoints every `LANE_CHECKPOINT_STRIDE` items (shared via `Rc` for O(1) clone).
    pub checkpoints: Vec<Rc<LaneCheckpoint>>,
    /// True when every placed item's overflow lies strictly inside the container border-box
    /// and the container has auto stacking-axis size (so `overflow == border_box(size)` in O(1)).
    pub overflow_contained: bool,
    /// Running state right after `items.len()` items, for O(1) tail append.
    pub tail_cursor: u32,
    pub tail_running_pos: Vec<i64>,
    pub tail_has_item: u64,
    /// Per-in-flow-item placement records (1:1 with `fragment.children`).
    pub items: LaneItemList,
}

pub(crate) trait LanesTable {
    fn get(&self, node: NodeKey) -> Option<Rc<LanesRecord>>;
    fn put(&mut self, node: NodeKey, record: Option<Rc<LanesRecord>>);
    fn containers(&self) -> Vec<NodeKey>;
    fn pop_one(&mut self) -> bool;
}

impl LanesTable for HashMap<NodeKey, Rc<LanesRecord>> {
    fn get(&self, node: NodeKey) -> Option<Rc<LanesRecord>> {
        HashMap::get(self, &node).cloned()
    }
    fn put(&mut self, node: NodeKey, record: Option<Rc<LanesRecord>>) {
        match record {
            Some(r) => {
                self.insert(node, r);
            }
            None => {
                self.remove(&node);
            }
        }
    }
    fn containers(&self) -> Vec<NodeKey> {
        self.keys().copied().collect()
    }
    fn pop_one(&mut self) -> bool {
        let Some(&k) = self.keys().next() else {
            return false;
        };
        self.remove(&k);
        true
    }
}

impl FragmentArena {
    /// Saved incremental Grid Lanes placement record for `node`, if any.
    pub fn lanes_record(&self, node: NodeKey) -> Option<Rc<LanesRecord>> {
        self.store.borrow().lanes.as_ref()?.get(node)
    }

    /// Replaces or removes `node`'s incremental Grid Lanes record.
    pub fn set_lanes_record(&self, node: NodeKey, record: Option<Rc<LanesRecord>>) {
        let mut store = self.store.borrow_mut();
        match record {
            Some(r) => store
                .lanes
                .get_or_insert_with(|| Box::new(HashMap::<NodeKey, Rc<LanesRecord>>::new()))
                .put(node, Some(r)),
            None => {
                if let Some(table) = store.lanes.as_mut() {
                    table.put(node, None);
                }
            }
        }
    }

    pub(crate) fn evict_lanes_records(&self, keep: &impl Fn(NodeKey) -> bool) {
        let gone: Vec<NodeKey> = self
            .store
            .borrow()
            .lanes
            .as_ref()
            .map(|t| t.containers().into_iter().filter(|&n| !keep(n)).collect())
            .unwrap_or_default();
        if !gone.is_empty() {
            let mut store = self.store.borrow_mut();
            if let Some(t) = store.lanes.as_mut() {
                for n in gone {
                    t.put(n, None);
                }
            }
        }
    }
}
