//! `FirstParty` (`X3RS`) `RemoteRegion` applier mounting inside the single host `CoreSession`
//! via `SubArenaTable` (`SubArenaProfile::FirstParty`), projecting real `CoreSession` nodes
//! (`SemanticTag`/`Label`/`Value`/`Role`), preserving Client `ComponentDef` island state across
//! server refreshes, degrading unknown islands to primitive fallbacks, supporting sequenced
//! `actor_v2` credit/reorder/cancel push, and offline `keep` snapshot caching
//! (`LLP 1210.000` D1, D2, D4.1, S4).

use crate::scene_project::{build_remote_nodes, commit_projected_scene, ProjectedScene};
use exact_core::sub_arena::{SubArenaId, SubArenaProfile, SubArenaQuota, SubArenaTable};
use exact_core::{CoreSession, SlotId};
use exact_engine_wire::DecodeBudget;
use exact_sdui_wire::{
    decode_x3rs, Frame, NodeAction, NodeAttr, NodeKind, Profile, PushEvent, PushStreamDecoder,
    ScalarValue, StreamDecoder, StylePresetTable, WireError, WireNode, MAX_SLOT_DELTA_PATCHES,
    SPT1_MAGIC,
};
use std::collections::{BTreeMap, BTreeSet};

/// Live Client `ComponentDef` island mounted inside a `FirstParty` remote region.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientIslandInstance {
    pub component_id: String,
    pub slot_name: String,
    pub local_state: BTreeMap<String, ScalarValue>,
    pub remote_children_texts: Vec<String>,
}

/// Offline `keep` snapshot persisted on disk for instant cold paint + background revalidation.
#[derive(Clone, Debug, PartialEq)]
pub struct KeepSnapshot {
    pub envelope_digest: u64,
    pub canonical_url: Option<String>,
    pub skeleton_id: u64,
    pub skeleton_bytes: Vec<u8>,
    pub last_seq: u64,
    pub slot_values: BTreeMap<u16, ScalarValue>,
}

/// Signed Server Action request validated against session `envelope_digest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchedServerAction {
    pub action_name: String,
    pub envelope_digest: u64,
}

/// Host `FirstParty` remote screen applier (`X3RS` only; hard-isolated from `X3WD`).
pub struct RemoteRegion {
    pub arena_id: SubArenaId,
    pub local_envelope_digest: u64,
    pub canonical_url: Option<String>,
    pub registered_components: BTreeSet<String>,
    pub allowed_actions: BTreeSet<String>,
    pub has_skeleton: bool,
    pub skeleton_id: u64,
    pub skeleton_version: u32,
    pub revision: u32,
    pub skeleton_bytes: Vec<u8>,
    pub nodes: Vec<WireNode>,
    pub style_presets: StylePresetTable,
    pub slot_values: BTreeMap<u16, ScalarValue>,
    pub islands: BTreeMap<(String, String), ClientIslandInstance>,
    pub degraded_islands: Vec<String>,
    pub mounted_slots: BTreeMap<u16, SlotId>,
    pub projected: ProjectedScene,
    pub last_seq: u64,
    pub credit: u32,
    pub active_stream_id: u64,
    pub active_stream_gen: u64,
    rejected_stream_gen: Option<u64>,
    push_decoder: PushStreamDecoder,
}

impl RemoteRegion {
    pub fn new(
        arena_id: SubArenaId,
        local_envelope_digest: u64,
        registered_components: impl IntoIterator<Item = String>,
        allowed_actions: impl IntoIterator<Item = String>,
    ) -> Self {
        Self {
            arena_id,
            local_envelope_digest,
            canonical_url: None,
            registered_components: registered_components.into_iter().collect(),
            allowed_actions: allowed_actions.into_iter().collect(),
            has_skeleton: false,
            skeleton_id: 0,
            skeleton_version: 0,
            revision: 0,
            skeleton_bytes: Vec::new(),
            nodes: Vec::new(),
            style_presets: StylePresetTable::new(),
            slot_values: BTreeMap::new(),
            islands: BTreeMap::new(),
            degraded_islands: Vec::new(),
            mounted_slots: BTreeMap::new(),
            projected: ProjectedScene {
                arena_id,
                profile: "first_party",
                skeleton_id: 0,
                revision: 0,
                nodes: Vec::new(),
            },
            last_seq: 0,
            credit: 16,
            active_stream_id: 1,
            active_stream_gen: 0,
            rejected_stream_gen: None,
            push_decoder: PushStreamDecoder::new(),
        }
    }

    /// Resumable `(skeleton_id, last_seq)` cursor for persistent push reconnect headers
    /// (`X-Exact-Skeleton-Id`, `X-Exact-Last-Seq`, `LLP 1220.000` D2).
    pub fn resume_cursor(&self) -> (Option<u64>, u64) {
        (self.has_skeleton.then_some(self.skeleton_id), self.last_seq)
    }

    /// Reset the persistent push byte-framing decoder (e.g., on HTTP reconnect).
    pub fn reset_push_stream(&mut self) {
        self.push_decoder.reset();
    }

    pub fn with_canonical_url(mut self, url: impl Into<String>) -> Self {
        self.canonical_url = Some(url.into());
        self
    }

    pub fn grant_credit(&mut self, additional: u32) {
        self.credit = self.credit.saturating_add(additional);
    }

    /// Advance the monotonic stream generation fence (`P14`), dropping any future frames on
    /// `<= stream_id` in O(1) with zero unbounded set growth.
    pub fn cancel_stream(&mut self, stream_id: u64) {
        let next = stream_id.saturating_add(1);
        if next > self.active_stream_gen {
            self.active_stream_gen = next;
        }
        if self.active_stream_id <= stream_id {
            self.active_stream_id = next;
        }
    }

    /// Mutate local state inside a mounted Client `ComponentDef` island (must survive server refresh).
    pub fn set_island_local_state(
        &mut self,
        component_id: &str,
        slot_name: &str,
        key: impl Into<String>,
        value: ScalarValue,
    ) -> Result<(), WireError> {
        let island = self
            .islands
            .get_mut(&(component_id.to_owned(), slot_name.to_owned()))
            .ok_or(WireError::InvalidTag)?;
        island.local_state.insert(key.into(), value);
        Ok(())
    }

    /// Apply a single `FirstParty` (`X3RS`) frame inside one atomic `CoreSession::turn()`.
    /// Unconditionally refuses `X3WD` frames with `WireError::ProfileMismatch` before stale-stream checks.
    pub fn deliver_frame(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        stream_id: u64,
        frame_bytes: &[u8],
    ) -> Result<Vec<String>, WireError> {
        let mut budget = DecodeBudget::first_party_remote().track();
        let frame = decode_x3rs(frame_bytes, &mut budget)?;
        self.apply_decoded_frame(session, arenas, stream_id, frame, frame_bytes)
    }

    /// Decode and apply a bounded finite length-prefixed `[u32_le len][frame]` `X3RS` stream
    /// (`LLP 1219.001` D1). Verifies cumulative stream budgets, per-frame `X3RS` magic, and
    /// `Frame::Done` completion with zero trailing bytes.
    pub fn feed_stream_bytes(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        stream_id: u64,
        stream_bytes: &[u8],
    ) -> Result<Vec<String>, WireError> {
        let mut dec = StreamDecoder::new(Profile::FirstParty);
        let frames = dec.push(stream_bytes)?;
        dec.finish()?;
        let mut last = self.visible_texts();
        for (frame, raw) in frames {
            last = self.apply_decoded_frame(session, arenas, stream_id, frame, &raw)?;
        }
        Ok(last)
    }

    /// Feed an arbitrary chunk from a persistent binary `X3RS` push stream (`LLP 1220.000` D2).
    /// Handles 4-byte `0x0000_0000` keepalives without waking `CoreSession` and deduplicates
    /// replayed `SlotDelta` sequences (`seq <= last_seq`) idempotently. Returns `(frames_applied, keepalives)`.
    pub fn feed_push_chunk(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        stream_id: u64,
        chunk: &[u8],
    ) -> Result<(usize, usize), WireError> {
        let events = self.push_decoder.push(chunk)?;
        let mut applied = 0usize;
        let mut keepalives = 0usize;
        for ev in events {
            match ev {
                PushEvent::Keepalive => keepalives += 1,
                PushEvent::Frame(frame, raw) => {
                    self.apply_decoded_frame(session, arenas, stream_id, frame, &raw)?;
                    applied += 1;
                }
            }
        }
        Ok((applied, keepalives))
    }

    fn apply_decoded_frame(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        stream_id: u64,
        frame: Frame,
        frame_bytes: &[u8],
    ) -> Result<Vec<String>, WireError> {
        if self.rejected_stream_gen == Some(stream_id) {
            return Err(WireError::ProfileMismatch);
        }
        if stream_id < self.active_stream_gen {
            return Ok(self.visible_texts());
        }
        match frame {
            Frame::Init {
                envelope_digest, ..
            } => {
                if envelope_digest != self.local_envelope_digest {
                    self.rejected_stream_gen = Some(stream_id);
                    return Err(WireError::ProfileMismatch);
                }
                if self.rejected_stream_gen.is_some_and(|g| g < stream_id) {
                    self.rejected_stream_gen = None;
                }
                Ok(self.visible_texts())
            }
            Frame::Skeleton {
                skeleton_id,
                version,
                nodes,
                style_ir,
                ..
            } => {
                if self.has_skeleton
                    && skeleton_id == self.skeleton_id
                    && version < self.skeleton_version
                {
                    return Err(WireError::InvalidTag);
                }
                let style_presets = decode_optional_spt1(&style_ir)?;
                if !self.has_skeleton || skeleton_id != self.skeleton_id {
                    self.slot_values.clear();
                    self.last_seq = 0;
                }
                self.has_skeleton = true;
                self.skeleton_id = skeleton_id;
                self.skeleton_version = version;
                self.skeleton_bytes = frame_bytes.to_vec();
                self.nodes = nodes;
                self.style_presets = style_presets;
                self.revision = self.revision.wrapping_add(1);
                self.reconcile_islands();
                self.commit_projection(session, arenas)
            }
            Frame::SlotDelta {
                skeleton_id,
                seq,
                patches,
            } => {
                if !self.has_skeleton || skeleton_id != self.skeleton_id {
                    return Err(WireError::InvalidTag);
                }
                if patches.len() > MAX_SLOT_DELTA_PATCHES {
                    return Err(WireError::BudgetExceeded);
                }
                // Reordered/duplicate stale seq frames are idempotently dropped.
                if seq <= self.last_seq {
                    return Ok(self.visible_texts());
                }
                if self.credit == 0 {
                    return Err(WireError::BudgetExceeded);
                }
                for (slot_idx, _) in &patches {
                    validate_patchable_slot(&self.nodes, *slot_idx)?;
                }
                self.credit -= 1;
                self.last_seq = seq;
                for (slot_idx, val) in patches {
                    self.slot_values.insert(slot_idx, val);
                }
                self.revision = self.revision.wrapping_add(1);
                self.reconcile_islands();
                self.commit_projection(session, arenas)
            }
            Frame::Done { skeleton_id } => {
                if !self.has_skeleton || skeleton_id != self.skeleton_id {
                    return Err(WireError::InvalidTag);
                }
                Ok(self.visible_texts())
            }
            _ => Err(WireError::ProfileMismatch),
        }
    }

    /// Trigger a Server Action declared on `node_idx`, validating both `envelope_digest`
    /// and the declared action allow-list.
    pub fn invoke_server_action(
        &self,
        node_idx: usize,
    ) -> Result<DispatchedServerAction, WireError> {
        let node = self.nodes.get(node_idx).ok_or(WireError::InvalidTag)?;
        match &node.action {
            NodeAction::ServerAction {
                action_name,
                envelope_digest,
            } => {
                if *envelope_digest != self.local_envelope_digest
                    || !self.allowed_actions.contains(action_name)
                {
                    return Err(WireError::ProfileMismatch);
                }
                Ok(DispatchedServerAction {
                    action_name: action_name.clone(),
                    envelope_digest: *envelope_digest,
                })
            }
            _ => Err(WireError::InvalidTag),
        }
    }

    /// Save sealed `keep` snapshot for offline cold paint + background revalidation.
    pub fn save_keep_snapshot(&self) -> KeepSnapshot {
        KeepSnapshot {
            envelope_digest: self.local_envelope_digest,
            canonical_url: self.canonical_url.clone(),
            skeleton_id: self.skeleton_id,
            skeleton_bytes: self.skeleton_bytes.clone(),
            last_seq: self.last_seq,
            slot_values: self.slot_values.clone(),
        }
    }

    /// Restore an offline `keep` snapshot in **one** atomic `CoreSession::turn()` after
    /// verifying `envelope_digest` (and `canonical_url` when set) (`LLP 1219.001` D2).
    pub fn restore_keep_snapshot(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        snap: &KeepSnapshot,
    ) -> Result<Vec<String>, WireError> {
        if snap.envelope_digest != self.local_envelope_digest {
            return Err(WireError::ProfileMismatch);
        }
        if self.canonical_url.is_some() && snap.canonical_url != self.canonical_url {
            return Err(WireError::ProfileMismatch);
        }
        let mut budget = DecodeBudget::first_party_remote().track();
        let frame = decode_x3rs(&snap.skeleton_bytes, &mut budget)?;
        let Frame::Skeleton {
            skeleton_id,
            version,
            nodes,
            style_ir,
            ..
        } = frame
        else {
            return Err(WireError::InvalidTag);
        };
        if skeleton_id != snap.skeleton_id {
            return Err(WireError::InvalidTag);
        }
        for &slot_idx in snap.slot_values.keys() {
            validate_patchable_slot(&nodes, slot_idx)?;
        }
        let style_presets = decode_optional_spt1(&style_ir)?;
        self.has_skeleton = true;
        self.skeleton_id = skeleton_id;
        self.skeleton_version = version;
        self.skeleton_bytes = snap.skeleton_bytes.clone();
        self.nodes = nodes;
        self.style_presets = style_presets;
        self.last_seq = snap.last_seq;
        self.slot_values = snap.slot_values.clone();
        self.revision = self.revision.wrapping_add(1);
        self.reconcile_islands();
        self.commit_projection(session, arenas)
    }

    fn reconcile_islands(&mut self) {
        let mut next_islands = BTreeMap::new();
        self.degraded_islands.clear();
        for (idx, node) in self.nodes.iter().enumerate() {
            if node.kind != NodeKind::ComponentIsland {
                continue;
            }
            for attr in &node.attrs {
                if let NodeAttr::IslandRef {
                    component_id,
                    slot_name,
                    ..
                } = attr
                {
                    if self.registered_components.contains(component_id) {
                        let key = (component_id.clone(), slot_name.clone());
                        let mut inst =
                            self.islands
                                .remove(&key)
                                .unwrap_or_else(|| ClientIslandInstance {
                                    component_id: component_id.clone(),
                                    slot_name: slot_name.clone(),
                                    local_state: BTreeMap::new(),
                                    remote_children_texts: Vec::new(),
                                });
                        // Collect remote child text nodes projected into this island's slot.
                        inst.remote_children_texts = self
                            .nodes
                            .iter()
                            .enumerate()
                            .filter(|(_, child)| child.parent == idx as u16)
                            .filter_map(|(ci, child)| self.node_display_text(ci, child))
                            .collect();
                        next_islands.insert(key, inst);
                    } else {
                        self.degraded_islands.push(component_id.clone());
                    }
                }
            }
        }
        self.islands = next_islands;
    }

    pub fn visible_texts(&self) -> Vec<String> {
        let projected = build_remote_nodes(
            &self.nodes,
            &self.registered_components,
            &self.slot_values,
            &self.style_presets,
        );
        ProjectedScene {
            arena_id: self.arena_id,
            profile: "first_party",
            skeleton_id: self.skeleton_id,
            revision: self.revision,
            nodes: projected,
        }
        .visible_texts()
    }

    fn node_display_text(&self, idx: usize, node: &WireNode) -> Option<String> {
        if matches!(
            node.kind,
            NodeKind::DeferredSlot | NodeKind::Text | NodeKind::Kpi | NodeKind::Button
        ) {
            if let Some(val) = self.slot_values.get(&(idx as u16)) {
                return Some(val.to_display());
            }
        }
        for attr in &node.attrs {
            if let NodeAttr::TextSink { sink, expr } = attr {
                if *sink == 0 || *sink == 1 {
                    if let exact_sdui_wire::FormulaExpr::Lit(v) = expr {
                        return Some(v.to_display());
                    }
                }
            }
        }
        None
    }

    fn commit_projection(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
    ) -> Result<Vec<String>, WireError> {
        let projected_nodes = build_remote_nodes(
            &self.nodes,
            &self.registered_components,
            &self.slot_values,
            &self.style_presets,
        );
        let (slots, projected) = commit_projected_scene(
            session,
            arenas,
            self.arena_id,
            SubArenaProfile::FirstParty,
            SubArenaQuota::FIRST_PARTY_DEFAULT,
            self.skeleton_id,
            self.revision,
            &self.mounted_slots,
            projected_nodes,
        )?;
        let texts = projected.visible_texts();
        self.mounted_slots = slots;
        self.projected = projected;
        Ok(texts)
    }
}

fn validate_patchable_slot(nodes: &[WireNode], slot_idx: u16) -> Result<(), WireError> {
    let Some(node) = nodes.get(usize::from(slot_idx)) else {
        return Err(WireError::InvalidTag);
    };
    if !matches!(
        node.kind,
        NodeKind::DeferredSlot | NodeKind::Text | NodeKind::Kpi | NodeKind::Button
    ) {
        return Err(WireError::InvalidTag);
    }
    Ok(())
}

fn decode_optional_spt1(style_ir: &[u8]) -> Result<StylePresetTable, WireError> {
    if style_ir.starts_with(&SPT1_MAGIC) {
        StylePresetTable::decode(style_ir)
    } else {
        Ok(StylePresetTable::new())
    }
}
