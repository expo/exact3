//! Opt-in per-producer clip rectangles (`LLP 1232.005 D2`).
//!
//! Linked only when a producer calls [`crate::Registrar::clipping`]; producers
//! that do not opt in carry no clip table and keep `E0235` for non-zero clips.

use crate::poses::{Scope, ScopeKey};
use crate::records::{Store, Users};
use exact_game_core::data::KeySet;
use exact_gpu_device::Rect;

/// Maximum number of concurrent live clip rectangles per producer.
pub const MAX_CLIPS: usize = 64;

/// A producer-owned, generational clip rectangle handle (`1..=64` active slots).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClipId {
    pub(crate) slot: u16,
    pub(crate) generation: u32,
    pub(crate) owner: u32,
    pub(crate) renderer: u64,
}

impl ClipId {
    /// The active 1-based slot index encoded in [`crate::Record::clip`].
    pub fn slot(self) -> u16 {
        self.slot
    }
}

struct ClipSlot {
    rect: [f32; 4],
    generation: u32,
    live: bool,
    users: Users,
}

/// Producer-owned clip table with generational handles and per-scope refcounts.
#[derive(Default)]
pub(crate) struct ClipTable {
    slots: Vec<ClipSlot>,
    live: usize,
    active_refs: u32,
}

fn valid_rect(rect: [f32; 4]) -> bool {
    rect.iter().all(|v| v.is_finite()) && rect[2] >= 0.0 && rect[3] >= 0.0
}

impl ClipTable {
    pub(crate) fn has_active_refs(&self) -> bool {
        self.active_refs > 0
    }

    pub(crate) fn alloc(
        &mut self,
        rect: [f32; 4],
        producer: &'static str,
        owner: u32,
        renderer: u64,
    ) -> ClipId {
        if !valid_rect(rect) {
            crate::refusal::clip_invalid(producer);
        }
        let idx = if let Some(at) = self.slots.iter().position(|s| !s.live) {
            let slot = &mut self.slots[at];
            slot.rect = rect;
            slot.live = true;
            slot.users = Users::new();
            at
        } else if self.slots.len() < MAX_CLIPS {
            self.slots.push(ClipSlot {
                rect,
                generation: 0,
                live: true,
                users: Users::new(),
            });
            self.slots.len() - 1
        } else {
            crate::refusal::clip_limit(producer, MAX_CLIPS);
        };
        self.live += 1;
        ClipId {
            slot: (idx + 1) as u16,
            generation: self.slots[idx].generation,
            owner,
            renderer,
        }
    }

    pub(crate) fn validate(&self, id: ClipId, producer: &'static str, owner: u32, renderer: u64) {
        let ok = id.renderer == renderer
            && id.owner == owner
            && id.slot >= 1
            && self
                .slots
                .get((id.slot - 1) as usize)
                .is_some_and(|slot| slot.live && slot.generation == id.generation);
        if !ok {
            crate::refusal::clip_invalid(producer);
        }
    }

    fn slot_mut(
        &mut self,
        id: ClipId,
        producer: &'static str,
        owner: u32,
        renderer: u64,
    ) -> &mut ClipSlot {
        if id.renderer != renderer || id.owner != owner || id.slot == 0 {
            crate::refusal::clip_invalid(producer);
        }
        let Some(slot) = self.slots.get_mut((id.slot - 1) as usize) else {
            crate::refusal::clip_invalid(producer);
        };
        if !slot.live || slot.generation != id.generation {
            crate::refusal::clip_invalid(producer);
        }
        slot
    }

    pub(crate) fn update(
        &mut self,
        id: ClipId,
        rect: [f32; 4],
        producer: &'static str,
        owner: u32,
        renderer: u64,
        shared: &mut KeySet<ScopeKey>,
    ) {
        if !valid_rect(rect) {
            crate::refusal::clip_invalid(producer);
        }
        let slot = self.slot_mut(id, producer, owner, renderer);
        slot.rect = rect;
        shared.extend(slot.users.keys());
    }

    pub(crate) fn free(&mut self, id: ClipId, producer: &'static str, owner: u32, renderer: u64) {
        let slot = self.slot_mut(id, producer, owner, renderer);
        let refs: u32 = slot.users.values().copied().sum();
        if refs != 0 {
            crate::refusal::clip_invalid(producer);
        }
        slot.generation = match slot.generation.checked_add(1) {
            Some(next) => next,
            None => crate::refusal::clip_invalid(producer),
        };
        slot.live = false;
        slot.users = Users::new();
        self.live -= 1;
    }

    fn ref_change(&mut self, scope: Scope, old_clip: u32, new_clip: u32) {
        if old_clip == new_clip {
            return;
        }
        let sk = ScopeKey(scope);
        if old_clip != 0 {
            if let Some(slot) = self.slots.get_mut((old_clip - 1) as usize) {
                if let Some(count) = slot.users.get_mut(sk) {
                    *count -= 1;
                    if *count == 0 {
                        slot.users.erase(sk);
                    }
                    self.active_refs -= 1;
                }
            }
        }
        if new_clip != 0 {
            let slot = &mut self.slots[(new_clip - 1) as usize];
            if slot.users.get(sk).is_none() {
                slot.users.set(sk, 0);
            }
            *slot.users.get_mut(sk).expect("clip scope count") += 1;
            self.active_refs += 1;
        }
    }

    fn scissor(&self, clip: u16, [bx, by, bw, bh]: [u32; 4], scale: f32) -> Option<Rect> {
        let slot = self.slots.get((clip - 1) as usize)?;
        if !slot.live {
            return None;
        }
        let [x, y, w, h] = slot.rect;
        // Pixel bounds are ordered. A runtime f32::clamp links panic formatting into Wasm.
        let edge = |point: f32, start: u32, extent: u32| {
            let px = (point * scale).round();
            px.max(start as f32).min((start + extent) as f32) as u32
        };
        let (x0, x1) = (edge(x, bx, bw), edge(x + w, bx, bw));
        let (y0, y1) = (edge(y, by, bh), edge(y + h, by, bh));
        (x1 > x0 && y1 > y0).then_some(Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }
}

pub(crate) type SpanList = Vec<(u32, u32)>;
pub(crate) type SplitClips = fn(&Store, SpanList) -> (SpanList, Vec<u16>);
pub(crate) type DrawClipped = fn(
    &mut crate::gpu::Emit<'_>,
    &Store,
    &crate::batch::CheckedBatch,
    [u32; 4],
    f32,
    &Rect,
    &mut u16,
    bool,
) -> u64;

pub(crate) struct ClipHooks {
    pub(crate) split: SplitClips,
    pub(crate) draw_fixed: DrawClipped,
    pub(crate) draw_dynamic: DrawClipped,
    pub(crate) reset_scissor: fn(&mut crate::gpu::Emit<'_>, &Rect),
    pub(crate) on_change: fn(&mut Store, Scope, u32, u32),
}

#[allow(clippy::too_many_arguments)]
fn draw_clipped<const FIXED: bool>(
    emit: &mut crate::gpu::Emit<'_>,
    store: &Store,
    batch: &crate::batch::CheckedBatch,
    bounds: [u32; 4],
    scale: f32,
    full: &Rect,
    current_clip: &mut u16,
    ignore_clip: bool,
) -> u64 {
    emit.batch_clipped::<FIXED>(
        batch.pipeline,
        batch.geometry,
        batch.indexed,
        batch.range,
        &batch.spans,
        &batch.clips,
        |clip| {
            store
                .clips
                .as_deref()
                .and_then(|table| table.scissor(clip, bounds, scale))
        },
        full,
        current_clip,
        ignore_clip,
    )
}

pub(crate) const HOOKS: ClipHooks = ClipHooks {
    split: split_spans,
    draw_fixed: draw_clipped::<true>,
    draw_dynamic: draw_clipped::<false>,
    reset_scissor: |emit, full| emit.set_scissor(full),
    on_change: |store, scope, old_clip, new_clip| {
        if let Some(table) = store.clips.as_deref_mut() {
            table.ref_change(scope, old_clip, new_clip);
        }
    },
};

fn split_spans(store: &Store, spans: Vec<(u32, u32)>) -> (Vec<(u32, u32)>, Vec<u16>) {
    if spans.is_empty()
        || !store
            .clips
            .as_deref()
            .is_some_and(ClipTable::has_active_refs)
    {
        return (spans, Vec::new());
    }
    let mut out_spans = Vec::with_capacity(spans.len());
    let mut out_clips = Vec::with_capacity(spans.len());
    let mut any_clipped = false;
    for &(start, end) in &spans {
        let mut at = start;
        while at < end {
            let clip = store.order_clip(at) as u16;
            any_clipped |= clip != 0;
            let run_start = at;
            at += 1;
            while at < end && store.order_clip(at) as u16 == clip {
                at += 1;
            }
            out_spans.push((run_start, at));
            out_clips.push(clip);
        }
    }
    if !any_clipped {
        return (spans, Vec::new());
    }
    (out_spans, out_clips)
}

impl crate::Records<'_> {
    /// Allocates a producer-owned clip rectangle `[x, y, width, height]` in logical points.
    pub fn alloc_clip(&mut self, rect: [f32; 4]) -> ClipId {
        let Some(clips) = self.store.clips.as_deref_mut() else {
            crate::refusal::clip_unsupported(self.producer);
        };
        clips.alloc(rect, self.producer, self.owner, self.renderer)
    }

    /// Updates a live clip rectangle and wakes views whose records reference it.
    pub fn update_clip(&mut self, clip: ClipId, rect: [f32; 4]) {
        let Some(clips) = self.store.clips.as_deref_mut() else {
            crate::refusal::clip_unsupported(self.producer);
        };
        clips.update(
            clip,
            rect,
            self.producer,
            self.owner,
            self.renderer,
            self.shared,
        );
    }

    /// Frees an unreferenced clip rectangle.
    pub fn free_clip(&mut self, clip: ClipId) {
        let Some(clips) = self.store.clips.as_deref_mut() else {
            crate::refusal::clip_unsupported(self.producer);
        };
        clips.free(clip, self.producer, self.owner, self.renderer);
    }
}
