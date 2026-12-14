//! Pure-Rust session-scoped drag-to-reorder engine (`LLP 1215.004`, P11, P12, P13).
//!
//! Shared across Apple, Android, and Web hosts inside [`super::GestureRuntime`]:
//! - Single-list vertical reorder and cross-list `reorderGroup` transfers.
//! - Additive sibling displacement springs on synthetic `Engine` keys so sibling
//!   `gesture="swipe(...)"` transforms are never clobbered.
//! - Virtualization-safe tracking across off-screen source unmounts with partial-window
//!   `before_key = None` guards and in-window external-deletion detection.
//! - Clamped edge auto-scroll velocity hints and separated `Holding` / `Settling`
//!   reconciliation with instant zero-transition commit snaps.
//! - Interactive keyboard lift/step/drop/cancel sessions and atomic screen-reader actions.

mod a11y;
mod helpers;
use helpers::*;

use std::collections::{BTreeMap, BTreeSet};

use super::commit::{GestureCommit, GestureCommitKind, ReorderDropCommit};
use super::program::{GestureProgramEvent, HapticCue, HapticKind};
use super::types::PointerPhase;
use crate::{
    Change, Engine, Property, SpringConfig, TimingFunction, Transition, TransitionProperty,
    Transitions, Value,
};

/// Bit OR'd with `row_node` to store sibling reorder Y displacement in `Engine`
/// without colliding with authored/gesture `Translate` on `row_node`.
pub const REORDER_OFFSET_NODE_BIT: u64 = 1u64 << 63;
/// Dedicated synthetic `Engine` node for the lifted overlay's drop-settle spring.
pub const REORDER_OVERLAY_NODE: u64 = (1u64 << 63) | (1u64 << 62);
/// Minimum grip activation slop in logical px/pt (`group-glue.js` `SLOP = 8`).
pub const REORDER_SLOP_MIN: f64 = 8.0;
/// Visual lift scale while dragging (1.0 when `engine.is_still()`).
pub const REORDER_LIFT_SCALE: f64 = 1.03;
/// Edge auto-scroll hot-zone band in logical px/pt (`group-glue.js` `BAND = 32`).
pub const REORDER_AUTOSCROLL_BAND: f64 = 32.0;
/// Maximum edge auto-scroll speed in logical px/pt per second (`group-glue.js` `SPEED = 720`).
pub const REORDER_AUTOSCROLL_SPEED: f64 = 720.0;
/// Maximum auto-scroll frame delta in seconds (`group-glue.js` 32 ms clamp).
pub const REORDER_AUTOSCROLL_MAX_DT: f64 = 0.032;
/// Maximum duration a committed drop stays in `Holding` awaiting data reconciliation.
pub const REORDER_HOLD_TIMEOUT_S: f64 = 1.0;
/// Float32 remeasure tolerance before treating a source row height change as genuine.
pub const REORDER_HEIGHT_NOISE: f64 = 0.01;

const SIBLING_SPRING: SpringConfig = SpringConfig {
    stiffness: 300.0,
    damping: 30.0,
    mass: 1.0,
};
const OVERLAY_SETTLE_SPRING: SpringConfig = SpringConfig {
    stiffness: 380.0,
    damping: 39.0,
    mass: 1.0,
};

/// Live geometry of a mounted list, in the coordinate space used by pointer samples.
#[derive(Default)]
pub struct ReorderViewport {
    /// Root-space horizontal origin of the scrolled document.
    pub document_x: f64,
    /// Distance from the adjusted list top to the visible top after clipping.
    pub top_clip: f64,
    /// Top left of the usable viewport after platform insets.
    pub origin: [f64; 2],
    /// Usable width and height.
    pub size: [f64; 2],
    /// Distance from the adjusted top, including any elastic displacement.
    pub offset: f64,
    /// Greatest resting offset.
    pub maximum: f64,
    /// Document height.
    pub extent: f64,
}

/// Mounted layout and scroll snapshot for one reorderable virtualized list.
#[derive(Debug, Clone, PartialEq)]
pub struct ReorderListDesc {
    /// Scene node ID of the list container.
    pub list_node: u64,
    /// Authored `id` attribute (carried in `ReorderEvent.{from, to}`).
    pub list_id: String,
    /// Authored `reorderGroup` name (`None` for single-list reorder).
    pub group: Option<String>,
    /// Root-space horizontal origin of the scrolled document.
    pub document_x: f64,
    /// Distance from the adjusted list top to the visible top after clipping.
    pub top_clip: f64,
    /// Root/window-space top-left origin `[x, y]` of the scroll viewport.
    pub viewport_origin: [f64; 2],
    /// Scroll viewport `[width, height]` in logical px/pt.
    pub viewport_size: [f64; 2],
    /// Current vertical scroll offset including any elastic displacement.
    pub scroll_y: f64,
    /// Maximum vertical scroll offset (`>= 0`).
    pub max_scroll_y: f64,
    /// Total unpreviewed list content height.
    pub content_extent: f64,
    /// Total logical row count in the list (including off-screen virtual rows).
    pub total_count: usize,
    /// Top of the first insertion slot in document coordinates when the list is empty.
    pub first_y: f64,
    /// Mounted unique string-keyed rows in ascending logical order.
    pub slots: Vec<ReorderSlot>,
}

#[derive(Debug, Clone, PartialEq)]
enum Neighbor {
    Unmounted,
    Edge,
    Key(String),
}

impl ReorderListDesc {
    /// Clipping moves the hit edge without scrolling the document.
    fn document_y(&self) -> f64 {
        self.viewport_origin[1] - self.top_clip - self.scroll_y
    }

    fn neighbors(&self, key: &str) -> [Neighbor; 2] {
        let Some(pos) = self.slots.iter().position(|s| s.key == key) else {
            return [Neighbor::Unmounted, Neighbor::Unmounted];
        };
        let index = self.slots[pos].logical_index;
        let neighbor = |i: Option<usize>, logical: Option<usize>| {
            let Some(expected) = logical.filter(|v| *v < self.total_count) else {
                return Neighbor::Edge;
            };
            i.and_then(|i| self.slots.get(i))
                .filter(|s| s.logical_index == expected)
                .map_or(Neighbor::Unmounted, |s| Neighbor::Key(s.key.clone()))
        };
        [
            neighbor(pos.checked_sub(1), index.checked_sub(1)),
            neighbor(Some(pos + 1), Some(index + 1)),
        ]
    }

    fn end_mounted(&self) -> bool {
        self.total_count == 0
            || self
                .slots
                .last()
                .is_some_and(|s| s.logical_index + 1 == self.total_count)
    }

    fn has_gap(&self, before: Option<&str>) -> bool {
        match before {
            Some(key) => self.slots.iter().any(|s| s.key == key),
            None => self.end_mounted(),
        }
    }
}

/// One mounted row inside a [`ReorderListDesc`].
#[derive(Debug, Clone, PartialEq)]
pub struct ReorderSlot {
    /// Scene node ID of the row wrapper.
    pub row_node: u64,
    /// 0-based logical index in the full list (`0..total_count`).
    pub logical_index: usize,
    /// Decoded raw string key (stripped of `"s:"` prefix).
    pub key: String,
    /// Unpreviewed content-space top offset (`>= 0`).
    pub y: f64,
    /// Measured positive row height (`> 0`).
    pub height: f64,
}

/// One mounted `reorderFor` drag grip handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReorderHandleDesc {
    /// Scene node ID of the handle element.
    pub handle_node: u64,
    /// Scene node ID of the owning row wrapper.
    pub row_node: u64,
    /// Scene node ID of the owning reorderable list.
    pub list_node: u64,
    /// Whether the handle (or an ancestor) is currently disabled.
    pub disabled: bool,
}

/// High-level lifecycle phase of [`ReorderSession`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReorderPhase {
    /// No active reorder interaction.
    Idle,
    /// Pointer down on a handle, waiting for slop activation.
    Armed,
    /// Actively dragging a lifted overlay across slots/lists.
    Dragging,
    /// Drop commit emitted; siblings frozen awaiting committed revision or timeout.
    Holding,
    /// Data committed or cancelled; overlay finishing critically-damped settle spring.
    Settling,
    /// Interactive keyboard lift session (`Space` / `Arrows` / `Enter` / `Escape`).
    KeyActive,
}

/// Visual state for the host's elevated drag overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct LiftedVisual {
    /// Source row node ID at drag start.
    pub origin_row_node: u64,
    /// Source list node ID at drag start.
    pub origin_list_node: u64,
    /// Raw string key of the dragged item.
    pub item_key: String,
    /// Initial root/window-space `[x, y, width, height]` of the source row.
    pub origin_rect: [f64; 4],
    /// Current root/window-space X translation from `origin_rect[0]`.
    pub dx: f64,
    /// Current root/window-space Y translation from `origin_rect[1]`.
    pub dy: f64,
    /// Current visual scale (`1.03` while lifted, `1.0` when still or settled).
    pub scale: f64,
    /// Normalized elevation (`1.0` while lifted, `0.0` when settled).
    pub elevation: f64,
    /// Current opacity (`1.0` normally, fading to `0.0` if landing row vanished).
    pub opacity: f64,
    /// Currently mounted row node ID to visually hide (`opacity = 0`) beneath the overlay.
    pub hidden_row_node: Option<u64>,
    /// Active target list node ID.
    pub target_list_node: u64,
    /// Active insertion-before raw string key (`None` = logical end).
    pub target_before_key: Option<String>,
    /// True during `Holding` or `Settling` while overlay springs to destination.
    pub settling: bool,
}

/// Pure-Rust edge auto-scroll command emitted while dragging near a viewport edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoScrollHint {
    /// List node to scroll.
    pub list_node: u64,
    /// Axis (`0` = horizontal, `1` = vertical).
    pub axis: u8,
    /// Signed scroll velocity in logical px/pt per second.
    pub velocity_dp_s: f64,
}

/// Direction step for interactive keyboard reorder (`Space` -> `Arrows` -> `Enter`/`Escape`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReorderKeyDir {
    /// Move one slot earlier in the current list.
    Up,
    /// Move one slot later in the current list.
    Down,
    /// Move to the previous list sharing the same `reorderGroup`.
    PrevList,
    /// Move to the next list sharing the same `reorderGroup`.
    NextList,
}

/// Atomic screen-reader action (VoiceOver / TalkBack custom actions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReorderStepAction {
    /// Swap one slot earlier in the owning list.
    MoveUp,
    /// Swap one slot later in the owning list.
    MoveDown,
    /// Transfer within a group to the mounted end or before the first mounted row.
    MoveToList(u64),
}

/// Available atomic screen-reader actions for a handle (omitting impossible boundary moves).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReorderAvailableActions {
    /// True when the preceding logical row is mounted.
    pub can_move_up: bool,
    /// True when the next row and the insertion point after it are known.
    pub can_move_down: bool,
    /// Eligible destination `(list_node, list_id)` pairs in the same `reorderGroup`.
    pub target_lists: Vec<(u64, String)>,
}

#[derive(Debug, Clone)]
struct ArmedState {
    row_x: f64,
    handle_node: u64,
    pointer_id: u32,
    grab: [f64; 2],
    origin_list_node: u64,
    origin_list_id: String,
    origin_row_node: u64,
    origin_key: String,
    origin_index: usize,
    origin_height: f64,
    origin_rect: [f64; 4],
    group: Option<String>,
    next_key: Option<String>,
}

#[derive(Debug, Clone)]
struct ActiveDrag {
    pointer_id: Option<u32>,
    grab: [f64; 2],
    pointer: [f64; 2],
    origin_list_node: u64,
    origin_list_id: String,
    origin_row_node: u64,
    origin_key: String,
    origin_index: usize,
    origin_height: f64,
    origin_rect: [f64; 4],
    group: Option<String>,
    before_drop: [Neighbor; 2],
    row_x: f64,
    target_list_node: u64,
    // The hovered list can scroll before enough rows mount to identify an insertion gap.
    gap_resolved: bool,
    target_before_key: Option<String>,
    dx: f64,
    dy: f64,
    samples: Vec<(f64, f64, f64)>,
    hold_deadline_s: Option<f64>,
    settling: bool,
    key_mode: bool,
    fading_out: bool,
}

impl ActiveDrag {
    fn landing_x(&self, list: &ReorderListDesc) -> f64 {
        list.document_x
            + if list.list_node == self.origin_list_node {
                self.row_x
            } else {
                0.
            }
    }

    fn accepts(&self, list: &ReorderListDesc) -> bool {
        self.group == list.group
            && (list.list_node == self.origin_list_node
                || (self.group.is_some() && !list.slots.iter().any(|s| s.key == self.origin_key)))
    }
}

/// Session-scoped pure-Rust drag-to-reorder state machine (`LLP 1215.004`, P12).
#[derive(Debug, Clone, Default)]
pub struct ReorderSession {
    lists: BTreeMap<u64, ReorderListDesc>,
    list_order: Vec<u64>,
    handles: BTreeMap<u64, ReorderHandleDesc>,
    armed: Option<ArmedState>,
    active: Option<ActiveDrag>,
    /// Mounted sibling row nodes currently holding non-zero displacement in `Engine`.
    displaced_targets: BTreeMap<u64, f64>,
    /// Synthetic `Engine` sibling keys created during the current session (cleaned on idle/unmount).
    seeded_siblings: BTreeSet<u64>,
}

impl ReorderSession {
    /// Creates an empty session-scoped reorder state machine.
    pub fn new() -> Self {
        Self::default()
    }

    /// Current lifecycle phase.
    pub fn phase(&self) -> ReorderPhase {
        if let Some(a) = &self.active {
            if a.key_mode {
                ReorderPhase::KeyActive
            } else if a.hold_deadline_s.is_some() {
                ReorderPhase::Holding
            } else if a.settling {
                ReorderPhase::Settling
            } else {
                ReorderPhase::Dragging
            }
        } else if self.armed.is_some() {
            ReorderPhase::Armed
        } else {
            ReorderPhase::Idle
        }
    }

    /// Returns `true` when any reorder interaction is armed, dragging, holding, settling, or keyboard-active.
    pub fn is_active(&self) -> bool {
        self.phase() != ReorderPhase::Idle
    }

    /// Returns `true` when any reorderable list is registered.
    pub fn has_lists(&self) -> bool {
        !self.lists.is_empty()
    }

    /// Returns the earliest active reorder deadline (`Holding` timeout) in seconds.
    pub fn next_deadline(&self) -> Option<f64> {
        self.active.as_ref().and_then(|a| a.hold_deadline_s)
    }

    /// Synchronizes mounted list geometry and handles after a scene/layout revision.
    pub fn sync_lists(
        &mut self,
        lists: Vec<ReorderListDesc>,
        handles: Vec<ReorderHandleDesc>,
        engine: &mut Engine,
        now_s: f64,
    ) -> Vec<GestureProgramEvent> {
        let mut out = Vec::new();
        let previous = core::mem::take(&mut self.lists);
        self.list_order.clear();
        for list in lists {
            if has_duplicate_keys(&list.slots) {
                continue;
            }
            self.list_order.push(list.list_node);
            self.lists.insert(list.list_node, list);
        }
        self.handles.clear();
        for h in handles {
            if self.lists.contains_key(&h.list_node) {
                self.handles.insert(h.handle_node, h);
            }
        }

        // Clean synthetic Engine entries for rows that are no longer mounted anywhere.
        let mut mounted_rows: BTreeSet<u64> = self
            .lists
            .values()
            .flat_map(|l| l.slots.iter().map(|s| s.row_node))
            .collect();
        let gone: Vec<u64> = self
            .seeded_siblings
            .iter()
            .copied()
            .filter(|row| !mounted_rows.contains(row))
            .collect();
        for row in gone {
            self.seeded_siblings.remove(&row);
            self.displaced_targets.remove(&row);
            engine.remove(REORDER_OFFSET_NODE_BIT | row);
        }

        // Reuse the membership set to identify rows first mounted during this drag.
        if self.active.is_some() {
            for list in previous.values() {
                for slot in &list.slots {
                    mounted_rows.remove(&slot.row_node);
                }
            }
        }
        let newly_mounted = &mounted_rows;

        // Until activation the original grip must still point to the same item.
        if let Some(armed) = &mut self.armed {
            let current = self
                .handles
                .get(&armed.handle_node)
                .filter(|h| !h.disabled && h.list_node == armed.origin_list_node)
                .and_then(|h| {
                    let list = self.lists.get(&h.list_node)?;
                    let pos = list
                        .slots
                        .iter()
                        .position(|s| s.row_node == h.row_node && s.key == armed.origin_key)?;
                    let slot = &list.slots[pos];
                    (list.group == armed.group
                        && list.list_id == armed.origin_list_id
                        && !list.viewport_size.contains(&0.)
                        && (slot.height - armed.origin_height).abs() <= REORDER_HEIGHT_NOISE)
                        .then_some((slot, list.slots.get(pos + 1)))
                });
            if let Some((slot, next)) = current {
                armed.origin_index = slot.logical_index;
                armed.origin_row_node = slot.row_node;
                armed.next_key = next.map(|s| s.key.clone());
            } else {
                self.armed = None;
            }
        }

        // Reconcile active drag / hold / settle against updated mounted lists.
        let phase = self.phase();
        match phase {
            ReorderPhase::Dragging | ReorderPhase::KeyActive => {
                if let Some(mut drag) = self.active.take() {
                    if [drag.target_list_node, drag.origin_list_node]
                        .iter()
                        .any(|id| {
                            self.lists
                                .get(id)
                                .is_none_or(|l| l.viewport_size.contains(&0.) || !drag.accepts(l))
                        })
                    {
                        self.active = Some(drag);
                        out.extend(self.cancel(now_s, engine));
                        return out;
                    }
                    // Check origin list: update origin_index if mounted; detect genuine height change
                    // or in-window external deletion (distinguishing virtualization unmount!).
                    if let Some(origin_list) = self.lists.get(&drag.origin_list_node) {
                        if let Some(slot) =
                            origin_list.slots.iter().find(|s| s.key == drag.origin_key)
                        {
                            if (slot.height - drag.origin_height).abs() > REORDER_HEIGHT_NOISE {
                                self.active = Some(drag);
                                out.extend(self.cancel(now_s, engine));
                                return out;
                            }
                            drag.origin_index = slot.logical_index;
                            drag.origin_row_node = slot.row_node;
                            // Offscreen indices can shift. Retain the last observed adjacency.
                            for (known, current) in drag
                                .before_drop
                                .iter_mut()
                                .zip(origin_list.neighbors(&drag.origin_key))
                            {
                                // An unmounted neighbor still proves this is no longer an edge.
                                if current != Neighbor::Unmounted || *known == Neighbor::Edge {
                                    *known = current;
                                }
                            }
                        } else if origin_list.slots.len() == origin_list.total_count
                            || index_in_mounted_span(drag.origin_index, &origin_list.slots)
                        {
                            // A complete list or a mounted span covering the missing key proves deletion.
                            self.active = Some(drag);
                            out.extend(self.cancel(now_s, engine));
                            return out;
                        }
                        // Even when the source is offscreen, a mounted end or an
                        // observed predecessor can disprove its old insertion point.
                        let contradicted = match &drag.before_drop[1] {
                            Neighbor::Edge => {
                                origin_list.end_mounted()
                                    && origin_list
                                        .slots
                                        .last()
                                        .is_some_and(|s| s.key != drag.origin_key)
                            }
                            Neighbor::Key(key) => match &origin_list.neighbors(key)[0] {
                                Neighbor::Key(prev) => *prev != drag.origin_key,
                                Neighbor::Edge => true,
                                Neighbor::Unmounted => false,
                            },
                            Neighbor::Unmounted => false,
                        };
                        if contradicted {
                            drag.before_drop[1] = Neighbor::Unmounted;
                        }
                    }
                    self.active = Some(drag);
                    if phase == ReorderPhase::Dragging {
                        let _ = self.resolve_target(&mut out);
                    }
                    // Apply preview displacements (newly mounted rows enter settled without pop-in).
                    self.apply_preview_displacements(engine, now_s, Some(newly_mounted));
                }
            }
            ReorderPhase::Holding => {
                if let Some(outcome) = self.check_hold_outcome() {
                    match outcome {
                        HoldOutcome::Landed(landed_rect) => {
                            self.snap_all_siblings_zero(engine);
                            if let Some(drag) = self.active.as_mut() {
                                drag.hold_deadline_s = None;
                                drag.settling = true;
                                if let Some(rect) = landed_rect {
                                    start_overlay_settle(
                                        engine,
                                        drag,
                                        [
                                            rect[0] - drag.origin_rect[0],
                                            rect[1] - drag.origin_rect[1],
                                        ],
                                        1.0,
                                        now_s,
                                        [0.0, 0.0],
                                    );
                                } else {
                                    drag.fading_out = true;
                                    start_overlay_fade(engine, drag, now_s);
                                }
                            }
                            if engine.is_still() {
                                self.finish_to_idle(engine);
                            }
                        }
                        HoldOutcome::Gone => {
                            self.snap_all_siblings_zero(engine);
                            if let Some(drag) = self.active.as_mut() {
                                drag.hold_deadline_s = None;
                                drag.settling = true;
                                drag.fading_out = true;
                                start_overlay_fade(engine, drag, now_s);
                            }
                            if engine.is_still() {
                                self.finish_to_idle(engine);
                            }
                        }
                    }
                } else {
                    // Still holding — ensure newly mounted rows respect frozen preview offsets.
                    self.apply_preview_displacements(engine, now_s, Some(newly_mounted));
                }
            }
            ReorderPhase::Settling => {
                if let Some(drag) = self.active.as_mut() {
                    if let Some(slot_rect) = find_row_root_rect(&self.lists, drag) {
                        drag.fading_out = false;
                        retarget_overlay_settle(
                            engine,
                            drag,
                            [
                                slot_rect[0] - drag.origin_rect[0],
                                slot_rect[1] - drag.origin_rect[1],
                            ],
                            now_s,
                        );
                    }
                }
            }
            ReorderPhase::Idle | ReorderPhase::Armed => {}
        }
        out
    }

    /// Steps one pointer sample in root/window coordinates. Returns `(claimed, events)`.
    #[allow(clippy::too_many_arguments)]
    pub fn step_pointer_root(
        &mut self,
        pointer_id: u32,
        phase: PointerPhase,
        root_x: f64,
        root_y: f64,
        time_s: f64,
        hit_chain: &[u64],
        platform_slop: f64,
        engine: &mut Engine,
    ) -> (bool, Vec<GestureProgramEvent>) {
        if !root_x.is_finite() || !root_y.is_finite() || !time_s.is_finite() {
            return (false, Vec::new());
        }
        let slop = platform_slop.max(REORDER_SLOP_MIN);
        let mut out = Vec::new();

        match phase {
            PointerPhase::Down => {
                // Fast-finish a purely visual Settling phase so consecutive drags never stall.
                if self.phase() == ReorderPhase::Settling {
                    self.finish_to_idle(engine);
                }
                if self.phase() != ReorderPhase::Idle {
                    return (false, out);
                }
                let Some(handle) = hit_chain
                    .iter()
                    .find_map(|nid| self.handles.get(nid))
                    .filter(|h| !h.disabled)
                    .cloned()
                else {
                    return (false, out);
                };
                let Some(list) = self.lists.get(&handle.list_node) else {
                    return (false, out);
                };
                if list.viewport_size.contains(&0.) {
                    return (false, out);
                }
                let Some(pos) = list
                    .slots
                    .iter()
                    .position(|s| s.row_node == handle.row_node)
                else {
                    return (false, out);
                };
                let slot = &list.slots[pos];
                if !slot.height.is_finite() || slot.height <= 0.0 {
                    return (false, out);
                }
                let origin_rect = [
                    list.document_x,
                    list.document_y() + slot.y,
                    list.viewport_size[0],
                    slot.height,
                ];
                let next_key = list.slots.get(pos + 1).map(|s| s.key.clone());
                self.armed = Some(ArmedState {
                    row_x: 0.,
                    pointer_id,
                    grab: [root_x, root_y],
                    origin_list_node: list.list_node,
                    origin_list_id: list.list_id.clone(),
                    origin_row_node: slot.row_node,
                    origin_key: slot.key.clone(),
                    origin_index: slot.logical_index,
                    origin_height: slot.height,
                    origin_rect,
                    group: list.group.clone(),
                    handle_node: handle.handle_node,
                    next_key,
                });
                (false, out)
            }

            PointerPhase::Move | PointerPhase::Up => {
                if let Some(armed) = self.armed.clone() {
                    if armed.pointer_id != pointer_id {
                        return (false, out);
                    }
                    if phase == PointerPhase::Up {
                        self.armed = None;
                        return (false, out);
                    }
                    let dx = root_x - armed.grab[0];
                    let dy = root_y - armed.grab[1];
                    let activate = if armed.group.is_some() {
                        dx.hypot(dy) >= slop
                    } else {
                        // Single-list vertical dominance so horizontal swipe-to-delete wins cleanly.
                        if dx.abs() >= slop && dx.abs() > dy.abs() {
                            self.armed = None;
                            return (false, out);
                        }
                        dy.abs() >= slop && dy.abs() >= dx.abs()
                    };
                    if !activate {
                        return (false, out);
                    }
                    self.armed = None;
                    let init_dx = if armed.group.is_some() { dx } else { 0.0 };
                    let before_drop =
                        self.lists[&armed.origin_list_node].neighbors(&armed.origin_key);
                    let drag = ActiveDrag {
                        pointer_id: Some(pointer_id),
                        grab: armed.grab,
                        pointer: [root_x, root_y],
                        origin_list_node: armed.origin_list_node,
                        origin_list_id: armed.origin_list_id,
                        origin_row_node: armed.origin_row_node,
                        origin_key: armed.origin_key,
                        origin_index: armed.origin_index,
                        origin_height: armed.origin_height,
                        origin_rect: armed.origin_rect,
                        group: armed.group,
                        row_x: armed.row_x,
                        before_drop,
                        target_list_node: armed.origin_list_node,
                        gap_resolved: true,
                        target_before_key: armed.next_key,
                        dx: init_dx,
                        dy,
                        samples: vec![(time_s, root_x, root_y)],
                        hold_deadline_s: None,
                        settling: false,
                        key_mode: false,
                        fading_out: false,
                    };
                    let origin_row = drag.origin_row_node;
                    self.active = Some(drag);
                    out.push(GestureProgramEvent::Haptic(HapticCue {
                        node: origin_row,
                        kind: HapticKind::ImpactMedium,
                    }));
                    self.update_target_and_siblings(engine, time_s, &mut out);
                    return (true, out);
                }

                if let Some(drag) = self.active.as_mut() {
                    if drag.pointer_id != Some(pointer_id)
                        || drag.settling
                        || drag.hold_deadline_s.is_some()
                    {
                        return (false, out);
                    }
                    drag.pointer = [root_x, root_y];
                    drag.dx = if drag.group.is_some() {
                        root_x - drag.grab[0]
                    } else {
                        0.0
                    };
                    drag.dy = root_y - drag.grab[1];
                    if phase == PointerPhase::Move {
                        push_velocity_sample(&mut drag.samples, time_s, root_x, root_y);
                    }
                    let resolved = self.update_target_and_siblings(engine, time_s, &mut out);
                    if phase == PointerPhase::Up {
                        if resolved {
                            out.extend(self.commit_or_settle_drop(time_s, engine));
                        } else {
                            out.extend(self.cancel(time_s, engine));
                        }
                    }
                    return (true, out);
                }
                (false, out)
            }

            PointerPhase::Cancel | PointerPhase::LostCapture => {
                if self
                    .armed
                    .as_ref()
                    .is_some_and(|a| a.pointer_id == pointer_id)
                {
                    self.armed = None;
                    return (false, out);
                }
                if self.active.as_ref().is_some_and(|d| {
                    d.pointer_id == Some(pointer_id) && !d.settling && d.hold_deadline_s.is_none()
                }) {
                    out.extend(self.cancel(time_s, engine));
                    return (true, out);
                }
                (false, out)
            }
        }
    }

    /// Advances active deadlines (`Holding` timeout) and retires finished `Settling` overlays.
    pub fn advance(&mut self, now_s: f64, engine: &mut Engine) -> Vec<GestureProgramEvent> {
        let out = Vec::new();
        let _ = engine.advance(now_s.max(engine.now()));
        let _ = engine.frame();

        if let Some(deadline) = self.active.as_ref().and_then(|d| d.hold_deadline_s) {
            if now_s >= deadline {
                return self.reject_hold(now_s, engine);
            }
        }

        if self.phase() == ReorderPhase::Settling {
            let overlay_busy = engine.settle_time().is_some()
                && [Property::Translate, Property::Scale, Property::Opacity]
                    .iter()
                    .any(|p| {
                        engine
                            .value(REORDER_OVERLAY_NODE, *p)
                            .zip(engine.target(REORDER_OVERLAY_NODE, *p))
                            .is_some_and(|(v, t)| {
                                (v.x - t.x).abs() > 0.25 || (v.y - t.y).abs() > 0.25
                            })
                    });
            if !overlay_busy {
                self.finish_to_idle(engine);
            }
        }
        out
    }

    /// Computes clamped edge auto-scroll velocity while actively dragging.
    pub fn autoscroll_hint(&self) -> Option<AutoScrollHint> {
        let drag = self.active.as_ref()?;
        if drag.settling || drag.hold_deadline_s.is_some() || drag.key_mode {
            return None;
        }
        let target = self.lists.get(&drag.target_list_node)?;
        let h = target.viewport_size[1];
        if !h.is_finite() || h <= 0.0 || target.max_scroll_y <= 0.0 {
            return None;
        }
        let band = REORDER_AUTOSCROLL_BAND.min(h * 0.4);
        if band <= 0.0 {
            return None;
        }
        let top = target.viewport_origin[1];
        let bottom = top + h;
        let probe_y = drag.pointer[1];
        if probe_y < top + band && target.scroll_y > 0.0 {
            let dist = probe_y - top;
            let t = ((band - dist) / band).clamp(0.0, 1.0);
            let speed = REORDER_AUTOSCROLL_SPEED * (0.25 + 0.75 * t * t);
            return Some(AutoScrollHint {
                list_node: target.list_node,
                axis: 1,
                velocity_dp_s: -speed,
            });
        }
        if probe_y > bottom - band && target.scroll_y < target.max_scroll_y {
            let dist = bottom - probe_y;
            let t = ((band - dist) / band).clamp(0.0, 1.0);
            let speed = REORDER_AUTOSCROLL_SPEED * (0.25 + 0.75 * t * t);
            return Some(AutoScrollHint {
                list_node: target.list_node,
                axis: 1,
                velocity_dp_s: speed,
            });
        }
        None
    }

    /// Sample the source and its group before resolving the gap. A parent may have
    /// moved several of them together without a new list or pointer event.
    /// If a pointer sample follows, resolve once at its new location so that
    /// the old contact cannot move the gap or trigger intermediate feedback.
    pub fn refresh_viewports(
        &mut self,
        mut measure: impl FnMut(u64) -> Option<ReorderViewport>,
        input_handle: Option<u64>,
        now_s: f64,
        engine: &mut Engine,
    ) -> Option<Vec<GestureProgramEvent>> {
        let initial_group;
        let (source, group) = match self.phase() {
            ReorderPhase::Dragging => {
                let drag = self.active.as_ref()?;
                (drag.origin_list_node, drag.group.as_deref())
            }
            ReorderPhase::Armed => {
                let armed = self.armed.as_ref()?;
                (armed.origin_list_node, armed.group.as_deref())
            }
            _ => {
                let Some(handle) = input_handle else {
                    return Some(Vec::new());
                };
                let source = self.handles.get(&handle)?.list_node;
                initial_group = self.lists.get(&source)?.group.clone();
                (source, initial_group.as_deref())
            }
        };
        let target = self
            .active
            .as_ref()
            .filter(|d| !d.settling)
            .map(|d| d.target_list_node);
        let mut changed = false;
        let mut valid = true;
        for list in self.lists.values_mut() {
            if list.list_node != source && (group.is_none() || list.group.as_deref() != group) {
                continue;
            }
            // Cancellation needs the latest source geometry even when the target failed first.
            let port = measure(list.list_node).unwrap_or_default();
            if (list.list_node == source || Some(list.list_node) == target)
                && port.size.contains(&0.)
            {
                valid = false;
            }
            if list.document_x != port.document_x
                || list.top_clip != port.top_clip
                || list.viewport_origin != port.origin
                || list.viewport_size != port.size
                || list.scroll_y != port.offset
                || list.max_scroll_y != port.maximum
                || list.content_extent != port.extent
            {
                list.document_x = port.document_x;
                list.top_clip = port.top_clip;
                list.viewport_origin = port.origin;
                list.viewport_size = port.size;
                list.scroll_y = port.offset;
                list.max_scroll_y = port.maximum;
                list.content_extent = port.extent;
                changed = true;
            }
        }
        if !valid {
            return None;
        }
        let mut out = Vec::new();
        if changed && input_handle.is_none() && self.phase() == ReorderPhase::Dragging {
            self.update_target_and_siblings(engine, now_s, &mut out);
        }
        Some(out)
    }

    /// Use the native row bounds for the lift, independently of the list hit interval.
    pub fn measure_armed_row(
        &mut self,
        measure: impl FnOnce(u64) -> Option<ReorderViewport>,
    ) -> bool {
        let Some(armed) = &mut self.armed else {
            return true;
        };
        let Some(row) = measure(armed.origin_row_node) else {
            self.armed = None;
            return false;
        };
        armed.row_x = row.origin[0] - self.lists[&armed.origin_list_node].document_x;
        armed.origin_rect = [row.origin[0], row.origin[1], row.size[0], row.size[1]];
        true
    }

    /// Updates `scroll_y` on `list_node` during edge auto-scroll and re-evaluates target gap
    /// continuously even while the pointer stays stationary.
    pub fn step_scroll(
        &mut self,
        list_node: u64,
        new_scroll_y: f64,
        now_s: f64,
        engine: &mut Engine,
    ) -> Vec<GestureProgramEvent> {
        let mut out = Vec::new();
        if !new_scroll_y.is_finite() {
            return out;
        }
        if let Some(list) = self.lists.get_mut(&list_node) {
            list.scroll_y = new_scroll_y.clamp(0.0, list.max_scroll_y.max(0.0));
        }
        if self.phase() == ReorderPhase::Dragging {
            self.update_target_and_siblings(engine, now_s, &mut out);
        }
        out
    }

    /// Immediately ends `Holding` when the host's `native_event` call refused/dropped the commit.
    pub fn reject_hold(&mut self, now_s: f64, engine: &mut Engine) -> Vec<GestureProgramEvent> {
        if self.phase() != ReorderPhase::Holding {
            return Vec::new();
        }
        self.cancel(now_s, engine)
    }

    /// Cancels any active drag, resetting all sibling offsets with zero `ReorderDrop` commit.
    pub fn cancel(&mut self, now_s: f64, engine: &mut Engine) -> Vec<GestureProgramEvent> {
        self.return_to_source(now_s, engine, [0.0, 0.0])
    }

    fn return_to_source(
        &mut self,
        now_s: f64,
        engine: &mut Engine,
        velocity: [f64; 2],
    ) -> Vec<GestureProgramEvent> {
        self.armed = None;
        let Some(mut drag) = self.active.take() else {
            return Vec::new();
        };
        if drag.key_mode {
            self.spring_all_siblings_zero(engine, now_s);
            self.finish_to_idle(engine);
            return Vec::new();
        }
        self.spring_all_siblings_zero(engine, now_s);
        drag.hold_deadline_s = None;
        drag.settling = true;
        drag.target_list_node = drag.origin_list_node;
        drag.target_before_key = None;
        if let Some(row) = find_row_root_rect(&self.lists, &drag) {
            let delta = [row[0] - drag.origin_rect[0], row[1] - drag.origin_rect[1]];
            start_overlay_settle(engine, &drag, delta, 1.0, now_s, velocity);
        } else {
            drag.fading_out = true;
            start_overlay_fade(engine, &drag, now_s);
        }
        self.active = Some(drag);
        if engine.is_still() {
            self.finish_to_idle(engine);
        }
        Vec::new()
    }

    /// Returns the lifted overlay visual state for host rendering (`None` when `Idle`, `Armed`, or `KeyActive`).
    pub fn lifted_visual(&self, engine: &Engine) -> Option<LiftedVisual> {
        let drag = self.active.as_ref()?;
        if drag.key_mode {
            return None;
        }
        let still = engine.is_still();
        let (dx, dy, scale, opacity, elevation) = if drag.settling || drag.hold_deadline_s.is_some()
        {
            let tr = engine
                .value(REORDER_OVERLAY_NODE, Property::Translate)
                .unwrap_or(Value::new(drag.dx, drag.dy));
            let sc = engine
                .value(REORDER_OVERLAY_NODE, Property::Scale)
                .map_or(1.0, |v| v.x);
            let op = engine
                .value(REORDER_OVERLAY_NODE, Property::Opacity)
                .map_or(1.0, |v| v.x);
            let elev = ((sc - 1.0) / (REORDER_LIFT_SCALE - 1.0)).clamp(0.0, 1.0);
            (tr.x, tr.y, sc, op, elev)
        } else {
            (
                drag.dx,
                drag.dy,
                if still { 1.0 } else { REORDER_LIFT_SCALE },
                1.0,
                1.0,
            )
        };
        let hidden_row_node = find_mounted_row_node(
            &self.lists,
            if drag.settling && drag.hold_deadline_s.is_none() {
                drag.target_list_node
            } else {
                drag.origin_list_node
            },
            &drag.origin_key,
        );
        Some(LiftedVisual {
            origin_row_node: drag.origin_row_node,
            origin_list_node: drag.origin_list_node,
            item_key: drag.origin_key.clone(),
            origin_rect: drag.origin_rect,
            dx,
            dy,
            scale,
            elevation,
            opacity,
            hidden_row_node,
            target_list_node: drag.target_list_node,
            target_before_key: drag.target_before_key.clone(),
            settling: drag.settling || drag.hold_deadline_s.is_some(),
        })
    }

    /// Samples the additive Y displacement offset for `row_node` (`0.0` when idle).
    pub fn sibling_offset(&self, row_node: u64, engine: &Engine) -> f64 {
        if !self.seeded_siblings.contains(&row_node) {
            return 0.0;
        }
        engine
            .value(REORDER_OFFSET_NODE_BIT | row_node, Property::Translate)
            .map_or(0.0, |v| v.y)
    }

    /// Returns all row node IDs currently tracked for sibling reorder displacement.
    pub fn active_sibling_nodes(&self) -> Vec<u64> {
        self.seeded_siblings.iter().copied().collect()
    }

    /// Returns `true` when `row_node` should be hidden (`opacity = 0`) beneath the lifted overlay.
    pub fn is_row_hidden(&self, row_node: u64, engine: &Engine) -> bool {
        self.lifted_visual(engine).and_then(|v| v.hidden_row_node) == Some(row_node)
    }
}
