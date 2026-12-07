//! One descriptor, absolute O(W) targets, existing interaction pin lifetime.
use super::*;
use exact_kernel::{Kernel, NodeKey};

#[derive(Debug, Clone)]
pub(super) struct Preview {
    pub(super) binding: ReorderBinding,
    pub(super) token: ReorderToken,
    pub(super) source: String,
    pub(super) before: Option<String>,
    pub(super) height: f64,
    pub(super) terminal: bool,
    pub(super) pin_owned: bool,
    pub(super) handle: ViewId,
    pub(super) certified: Option<ReorderGeometry>,
    /// The session's target is another list (LLP 1094 D4, `Outgoing`): the
    /// source row keeps its slot and the rows after it close the gap.
    pub(super) outgoing: bool,
    /// Dropped, and the move has not shown yet (LLP 1094 D8): the offsets
    /// stay and the pin is kept, but the action is spent.
    pub(super) holding: bool,
    /// A key or a custom action placed the gap (LLP 1094 D9): the drop
    /// needs no measured sample.
    pub(super) stepped: bool,
    /// Its list shares a `reorderGroup` (LLP 1094 D1).
    pub(super) grouped: bool,
}
impl Collection {
    pub(crate) fn reorder_geometry(&self, list: NodeKey) -> Option<ReorderGeometry> {
        let g = self.geometry.as_ref()?;
        Some(ReorderGeometry {
            list,
            revision: self.revision,
            scroll_sequence: g.scroll_sequence,
            scroll_top: g.offset,
            port_width: g.port_cross,
            port_height: g.port_main,
            row_width: g.cross,
            total_extent: self.index.total_height(),
        })
    }
    pub(crate) fn reorder_binding(
        &self,
        kernel: &Kernel,
        handle: NodeKey,
    ) -> Option<ReorderBinding> {
        if !self.string_keys {
            return None;
        }
        let id = kernel.node_by_key(handle)?.id;
        let source = self.pin(Some(id))?;
        let row = self
            .mounted
            .iter()
            .find(|r| self.index.key(r.position) == Some(source.as_str()))?;
        self.keys[row.position].as_str()?;
        if !self.index.is_measured(&source) || self.index.height(row.position)? <= 0.0 {
            return None;
        }
        Some(ReorderBinding {
            handle,
            list: kernel.node(self.view)?.key,
            wrapper: kernel.node(row.wrapper)?.key,
            root: kernel
                .node(first_root(&row.row.roots).expect("a row has a root"))?
                .key,
            row_epoch: row.epoch,
        })
    }
    pub(crate) fn preview_binding(&self) -> Option<ReorderBinding> {
        self.preview.as_ref().map(|p| p.binding)
    }
    pub(crate) fn preview_token(&self) -> Option<ReorderToken> {
        self.preview.as_ref().map(|p| p.token)
    }
    pub(crate) fn preview_active(&self, token: ReorderToken) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|p| p.token == token && !p.terminal && !p.holding && p.pin_owned)
    }

    pub(crate) fn begin_preview(
        &mut self,
        u: &mut Update<'_>,
        binding: ReorderBinding,
        token: ReorderToken,
        handle: ViewId,
    ) -> Result<bool, InstanceError> {
        if self.preview.is_some()
            || self.geometry.as_ref().is_none_or(|g| {
                g.interaction_view != Some(handle)
                    || g.port_cross <= 0.0
                    || g.port_main <= 0.0
                    || g.cross <= 0.0
            })
        {
            return Ok(false);
        }
        let Some(source) = self.pin(Some(handle)) else {
            return Ok(false);
        };
        let position = self.index.position(&source).unwrap();
        let before = self.index.key(position + 1).map(str::to_owned);
        let certified = None;
        self.preview = Some(Preview {
            binding,
            token,
            source,
            before,
            height: self.index.height(position).unwrap(),
            terminal: false,
            pin_owned: true,
            handle,
            certified,
            outgoing: false,
            holding: false,
            stepped: false,
            grouped: false,
        });
        self.emit_preview(u)?;
        Ok(true)
    }
    pub(crate) fn move_preview(
        &mut self,
        u: &mut Update<'_>,
        geometry: ReorderGeometry,
        y: f64,
    ) -> Result<bool, InstanceError> {
        let p = self.preview.as_mut().unwrap();
        // A live unproved final sample preserves presentation, but cannot leave
        // an older destination eligible for terminal action.
        p.certified = None;
        p.stepped = false;
        let source = self.index.position(&p.source).unwrap();
        let Some(gap) = self
            .index
            .certified_gap_excluding(y, source)
            .map_err(index_error)?
        else {
            return Ok(false);
        };
        let top = self.index.prefix(gap).unwrap();
        if top < geometry.scroll_top || top > geometry.scroll_top + geometry.port_height {
            return Ok(false);
        }
        if gap < self.keys.len() && self.keys[gap].as_str().is_none() {
            return Ok(false);
        }
        let before = self.index.key(gap).map(str::to_owned);
        let p = self.preview.as_mut().unwrap();
        p.before = before;
        p.certified = Some(geometry);
        self.emit_preview(u)?;
        Ok(true)
    }
    pub(crate) fn preview_drop(
        &mut self,
        u: &mut Update<'_>,
        g: &ReorderGeometry,
    ) -> Result<Option<(String, Option<String>)>, InstanceError> {
        let Some(p) = &self.preview else {
            return Ok(None);
        };
        if p.terminal || p.holding || !(p.stepped || p.certified.as_ref() == Some(g)) {
            return Ok(None);
        }
        let Some(source) = self.index.position(&p.source) else {
            return Ok(None);
        };
        let before = match &p.before {
            Some(key) => {
                let Some(i) = self.index.position(key) else {
                    return Ok(None);
                };
                Some(self.keys[i].as_str().unwrap().to_owned())
            }
            None => None,
        };
        let item = self.keys[source].as_str().unwrap().to_owned();
        self.remember_drop(u.env.now_ms);
        self.end_preview(u)?;
        Ok(Some((item, before)))
    }
    // Terminal does not release the pin. Own dispatch may rebuild the row index;
    // source-key pin resolution still occurs before old mounted rows are taken.
    // A hold is ended only by its own endings (LLP 1094 D8, `end_hold`).
    pub(crate) fn end_preview(&mut self, u: &mut Update<'_>) -> Result<(), InstanceError> {
        if let Some(p) = &mut self.preview {
            if p.holding {
                return self.emit_preview(u);
            }
            p.terminal = true;
            p.certified = None;
        }
        self.emit_preview(u)
    }
    pub(crate) fn finish_preview(
        &mut self,
        u: &mut Update<'_>,
        frames: &[Frame],
        token: ReorderToken,
    ) -> Result<bool, InstanceError> {
        let Some(p) = &self.preview else {
            return Ok(false);
        };
        if p.token != token || !p.terminal {
            return Ok(false);
        }
        let release = p.pin_owned
            && self
                .geometry
                .as_ref()
                .is_some_and(|g| g.interaction_view == Some(p.handle));
        self.preview = None;
        if release {
            self.release_pins(u, frames, [false, true])?;
        }
        Ok(true)
    }
    /// A source row whose height changes ends the preview. A remeasure of
    /// the translated row a few float32 ulps off (76 as 75.99998, measured
    /// through its transform mid-drag; habits F10) is not a change: layout
    /// moves in 1/64 (Chrome, WebKit) or 1/60 (Firefox) pixels.
    pub(super) fn check_preview_height(&mut self, u: &mut Update<'_>) -> Result<(), InstanceError> {
        const HEIGHT_NOISE: f64 = 0.01;
        if self.preview.as_ref().is_some_and(|p| {
            !p.terminal
                && !p.holding
                && !self
                    .index
                    .position(&p.source)
                    .and_then(|i| self.index.height(i))
                    .is_some_and(|h| (h - p.height).abs() <= HEIGHT_NOISE)
        }) {
            self.end_preview(u)?;
        }
        Ok(())
    }
    pub(crate) fn preview_frame(
        &self,
        kernel: &Kernel,
        token: ReorderToken,
    ) -> Option<ReorderFrame> {
        let p = self.preview.as_ref()?;
        if p.token != token {
            return None;
        }
        Some(ReorderFrame {
            terminal: p.terminal,
            wrappers: self.reorder_wrappers(kernel),
            ..ReorderFrame::default()
        })
    }
    /// The mounted wrappers and the offsets the preview gives them.
    pub(crate) fn reorder_wrappers(&self, kernel: &Kernel) -> Vec<ReorderWrapper> {
        let offsets = self.offsets();
        self.mounted
            .iter()
            .filter_map(|r| {
                Some(ReorderWrapper {
                    wrapper: kernel.node(r.wrapper)?.key,
                    root: kernel
                        .node(first_root(&r.row.roots).expect("a row has a root"))?
                        .key,
                    top: self.index.prefix(r.position)?,
                    offset: offsets.as_ref().map_or(0.0, |o| o.at(r.position)),
                })
            })
            .collect()
    }
    /// The source's own preview: today's within one list, or `Outgoing`
    /// when the target is another (LLP 1094 D4); else a target's `Incoming`.
    fn offsets(&self) -> Option<Offsets> {
        if let Some(p) = self.preview.as_ref().filter(|p| !p.terminal) {
            let source = self.index.position(&p.source)?;
            if p.outgoing {
                // The row keeps its slot (hidden); the rows after it close
                // the gap: as if it went before the end, its own offset 0.
                return Some(Offsets {
                    source,
                    before: self.index.len(),
                    height: p.height,
                    source_offset: 0.0,
                });
            }
            let before = match &p.before {
                Some(key) => self.index.position(key)?,
                None => self.index.len(),
            };
            return Some(Offsets {
                source,
                before,
                height: p.height,
                source_offset: self.index.prefix(before)?
                    - if before > source { p.height } else { 0.0 }
                    - self.index.prefix(source)?,
            });
        }
        self.incoming_offsets()
    }
    pub(super) fn emit_preview(&mut self, u: &mut Update<'_>) -> Result<(), InstanceError> {
        if self.preview.is_none()
            && self.incoming.is_none()
            && self.hidden.is_none()
            && !self.mounted.iter().any(|r| r.preview_hidden)
        {
            return Ok(());
        }
        let offsets = self.offsets();
        let hidden = self.hidden.as_deref().and_then(|k| self.index.position(k));
        // Offsets that change with the rows' own move in one commit apply at
        // once: the layout moved by what the offset gave (LLP 1094 D8).
        let transition = if self.instant {
            "none"
        } else {
            "translate -exact-spring(300,30,1)"
        };
        for i in 0..self.mounted.len() {
            let position = self.mounted[i].position;
            let offset = offsets.as_ref().map_or(0.0, |o| o.at(position));
            let row = &mut self.mounted[i];
            if row.preview_target != Some(offset) {
                views::style(
                    u,
                    row.wrapper,
                    &[
                        (
                            "translate",
                            Value::str(&format!("0px {}px", exact_num::Shortest(offset))),
                        ),
                        ("transition", Value::str(transition)),
                    ],
                )?;
                row.preview_target = Some(offset);
            }
            let hide = hidden == Some(position);
            if row.preview_hidden != hide {
                let shown = if hide { "hidden" } else { "visible" };
                views::style(u, row.wrapper, &[("visibility", Value::str(shown))])?;
                row.preview_hidden = hide;
            }
        }
        Ok(())
    }
    pub(super) fn lose_preview_pin(&mut self, u: &mut Update<'_>) -> Result<(), InstanceError> {
        if let Some(p) = &mut self.preview {
            p.pin_owned = false;
        }
        self.end_preview(u)
    }
}

// Resolve keyed boundaries/prefixes once, then emit O(W) arithmetic targets.
pub(super) struct Offsets {
    pub(super) source: usize,
    pub(super) before: usize,
    pub(super) height: f64,
    pub(super) source_offset: f64,
}
impl Offsets {
    pub(super) fn at(&self, row: usize) -> f64 {
        if row == self.source {
            self.source_offset
        } else if self.before <= row && row < self.source {
            self.height
        } else if self.source < row && row < self.before {
            -self.height
        } else {
            0.0
        }
    }
}

pub(super) struct DropAnchor {
    drops: Vec<(String, Option<String>)>,
    anchors: Vec<index::Anchor>,
}

/// Anchor eligibility outlives the visual preview, without keeping its row pinned.
#[derive(Debug, Clone)]
pub(super) struct PendingDrop {
    token: ReorderToken,
    source: String,
    before: Option<String>,
    deadline_ms: f64,
}

impl Collection {
    pub(super) fn remember_drop(&mut self, now_ms: f64) {
        let p = self.preview.as_ref().unwrap();
        let drop = PendingDrop {
            token: p.token,
            source: p.source.clone(),
            before: p.before.clone(),
            deadline_ms: now_ms + HOLD_MS,
        };
        self.expire_drop_anchors(now_ms);
        self.pending_drops.push(drop);
        self.settle_drop_anchors(None);
    }

    /// Records a scroll-anchor exclusion for a native `ReorderDrop` (`LLP 1215.004`).
    pub(crate) fn remember_native_drop(
        &mut self,
        list: NodeKey,
        source: String,
        before: Option<String>,
        now_ms: f64,
    ) {
        let drop = PendingDrop {
            token: ReorderToken { list, serial: 0 },
            source,
            before,
            deadline_ms: now_ms + HOLD_MS,
        };
        self.expire_drop_anchors(now_ms);
        self.pending_drops.push(drop);
        self.settle_drop_anchors(None);
    }

    pub(crate) fn cancel_drop_anchor(&mut self, token: ReorderToken) {
        if !self
            .preview
            .as_ref()
            .is_some_and(|p| p.token == token && p.holding)
        {
            self.end_drop_anchor(token);
        }
    }

    pub(super) fn end_drop_anchor(&mut self, token: ReorderToken) {
        self.pending_drops.retain(|p| p.token != token);
    }

    /// A same-slot drop can finish without changing the collection's data.
    pub(crate) fn settle_drop_anchors(&mut self, refused: Option<ReorderToken>) {
        self.pending_drops.retain(|p| {
            let at = self.index.position(&p.source);
            !(Some(p.token) == refused
                || at.is_none_or(|i| self.index.key(i + 1) == p.before.as_deref())
                || p.before
                    .as_ref()
                    .is_some_and(|k| self.index.position(k).is_none()))
        });
    }

    fn expire_drop_anchors(&mut self, now_ms: f64) {
        // No pin or presentation needs a timer for expiry.
        self.pending_drops.retain(|p| now_ms < p.deadline_ms);
    }

    pub(super) fn drop_anchor(&mut self, now_ms: f64) -> Result<Option<DropAnchor>, InstanceError> {
        self.expire_drop_anchors(now_ms);
        let Some(g) = self
            .geometry
            .as_ref()
            .filter(|_| !self.pending_drops.is_empty())
        else {
            return Ok(None);
        };
        let dropped: Vec<&str> = self
            .pending_drops
            .iter()
            .map(|p| p.source.as_str())
            .collect();
        let anchors = self
            .index
            .capture_drop_anchors(
                self.anchor_offset(g.offset, g.port_main),
                g.port_main,
                self.follows(),
                &dropped,
            )
            .map_err(index_error)?;
        let drops = self
            .pending_drops
            .iter()
            .map(|p| (p.source.clone(), p.before.clone()));
        Ok(Some(DropAnchor {
            drops: drops.collect(),
            anchors,
        }))
    }

    /// Drops that land in the same update all move, so the anchor is a row
    /// none of them moved.
    pub(super) fn committed_anchor(
        &mut self,
        ordinary: Option<index::Anchor>,
        drop: Option<DropAnchor>,
    ) -> Option<index::Anchor> {
        self.settle_drop_anchors(None);
        let Some(DropAnchor { drops, mut anchors }) = drop else {
            return ordinary;
        };
        let landed: Vec<&str> = drops
            .iter()
            .filter(|(source, before)| {
                let at = self.index.position(source);
                at.is_some_and(|i| self.index.key(i + 1) == before.as_deref())
                    && self.index.moved_since(&anchors[0], source)
            })
            .map(|(source, _)| source.as_str())
            .collect();
        if landed.is_empty() {
            // An update that does not move a surviving source keeps the ordinary anchor.
            return ordinary;
        }
        let at = anchors
            .iter()
            .position(|a| SizeIndex::anchor_key(a).is_none_or(|k| !landed.contains(&k)));
        Some(anchors.swap_remove(at.unwrap_or(anchors.len() - 1)))
    }
}

#[cfg(test)]
include!("../../../tests/txn_refusal/collection_reorder.rs");
