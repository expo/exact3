//! `FirstParty` (`X3RS`) `RemoteRegion` applier mounting inside the single host `CoreSession`
//! via `SubArenaTable` (`SubArenaProfile::FirstParty`), projecting real `CoreSession` nodes
//! (`SemanticTag`/`Label`/`Value`/`Role`), preserving Client `ComponentDef` island state across
//! server refreshes, degrading unknown islands to primitive fallbacks, supporting epoch-fenced
//! `Done`-delimited cold checkpoints, stage-then-commit atomicity, and offline `keep` snapshot
//! caching (`LLP 1210.000`, `LLP 1219.001`, `LLP 1222.000`, `LLP 1222.001`).

use crate::scene_project::{build_remote_nodes, commit_projected_scene, ProjectedScene};
use exact_core::sub_arena::{SubArenaId, SubArenaProfile, SubArenaQuota, SubArenaTable};
use exact_core::{CoreSession, SlotId};
use exact_engine_wire::DecodeBudget;
use exact_sdui_wire::{
    decode_x3rs, Frame, NodeAction, NodeAttr, NodeKind, Profile, PushStreamDecoder, ScalarValue,
    StreamDecoder, StylePresetTable, WireError, WireNode, MAX_SLOT_DELTA_PATCHES, SPT1_MAGIC,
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
/// Restored snapshots always cold-sync on their next push connection (`push_epoch == 0`).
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

#[derive(Clone, Debug)]
struct StagedColdSync {
    skeleton_id: u64,
    skeleton_version: u32,
    skeleton_bytes: Vec<u8>,
    nodes: Vec<WireNode>,
    style_presets: StylePresetTable,
    slot_values: BTreeMap<u16, ScalarValue>,
    last_seq: u64,
}

/// Host `FirstParty` remote screen applier (`X3RS` only; hard-isolated from `X3WD`).
pub struct RemoteRegion {
    pub arena_id: SubArenaId,
    pub local_envelope_digest: u64,
    /// Whether this client host advertises and admits `COMPONENT_FRAMES` (`LLP 1229.004` D2.1).
    pub component_frames_enabled: bool,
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
    pub push_epoch: u64,
    pub active_stream_id: u64,
    pub active_stream_gen: u64,
    rejected_stream_gen: Option<u64>,
    pending_push_epoch: u64,
    pending_cold_sync: Option<StagedColdSync>,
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
            component_frames_enabled: true,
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
            push_epoch: 0,
            active_stream_id: 1,
            active_stream_gen: 0,
            rejected_stream_gen: None,
            pending_push_epoch: 0,
            pending_cold_sync: None,
            push_decoder: PushStreamDecoder::new(),
        }
    }

    /// Configure whether this client host supports `COMPONENT_FRAMES` (`LLP 1229.004` D2.1).
    pub fn with_component_frames(mut self, enabled: bool) -> Self {
        self.component_frames_enabled = enabled;
        self
    }

    /// Enforce client-side `COMPONENT_FRAMES` admission before applying a remote screen or reconnect.
    pub fn admit_component_frames(
        &self,
        requires_component_frames: bool,
    ) -> Result<(), &'static str> {
        if requires_component_frames && !self.component_frames_enabled {
            return Err("MISSING_COMPONENT_FRAMES");
        }
        Ok(())
    }

    /// Committed resumable `(has_skeleton, epoch, skeleton_id, last_seq)` cursor for persistent
    /// push reconnect headers (`X-Exact-Push-Epoch`, `X-Exact-Skeleton-Id`, `X-Exact-Last-Seq`).
    pub fn resume_cursor(&self) -> (bool, u64, u64, u64) {
        (
            self.has_skeleton,
            self.push_epoch,
            self.skeleton_id,
            self.last_seq,
        )
    }

    /// Begin a new persistent push connection on `stream_id` with server incarnation `epoch`
    /// (`LLP 1222.001` D3). Refuses non-monotonic `stream_id <= active_stream_gen`, resets
    /// `PushStreamDecoder`, discards any incomplete cold-sync transaction, and stages `epoch`
    /// without overwriting the committed `push_epoch` until state commits.
    pub fn begin_push_connection(&mut self, stream_id: u64, epoch: u64) -> Result<(), WireError> {
        if stream_id == 0 || stream_id <= self.active_stream_gen {
            return Err(WireError::InvalidTag);
        }
        self.active_stream_gen = stream_id;
        self.active_stream_id = stream_id;
        if self.rejected_stream_gen.is_some_and(|g| g < stream_id) {
            self.rejected_stream_gen = None;
        }
        self.push_decoder.reset();
        self.pending_cold_sync = None;
        self.pending_push_epoch = epoch;
        Ok(())
    }

    /// Reset the persistent push byte-framing decoder (e.g., on HTTP reconnect).
    pub fn reset_push_stream(&mut self) {
        self.push_decoder.reset();
        self.pending_cold_sync = None;
    }

    pub fn with_canonical_url(mut self, url: impl Into<String>) -> Self {
        self.canonical_url = Some(url.into());
        self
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
        self.pending_cold_sync = None;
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

    fn next_local_revision(&self) -> u32 {
        let next = self.revision.wrapping_add(1);
        if next == 0 {
            1
        } else {
            next
        }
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
        let rev = self.next_local_revision();
        self.deliver_frame_with_rev(session, arenas, stream_id, frame_bytes, || rev)
    }

    pub fn deliver_frame_with_rev(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        stream_id: u64,
        frame_bytes: &[u8],
        mut next_rev: impl FnMut() -> u32,
    ) -> Result<Vec<String>, WireError> {
        let mut budget = DecodeBudget::first_party_remote().track();
        let frame = decode_x3rs(frame_bytes, &mut budget)?;
        let (texts, _) = self.apply_decoded_frame(
            session,
            arenas,
            stream_id,
            frame,
            frame_bytes,
            &mut next_rev,
        )?;
        Ok(texts)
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
        let mut local_rev = self.revision;
        self.feed_stream_bytes_with_rev(session, arenas, stream_id, stream_bytes, || {
            local_rev = local_rev.wrapping_add(1);
            if local_rev == 0 {
                local_rev = 1;
            }
            local_rev
        })
    }

    pub fn feed_stream_bytes_with_rev(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        stream_id: u64,
        stream_bytes: &[u8],
        mut next_rev: impl FnMut() -> u32,
    ) -> Result<Vec<String>, WireError> {
        if self.rejected_stream_gen == Some(stream_id) {
            return Err(WireError::ProfileMismatch);
        }
        if stream_id < self.active_stream_gen {
            return Ok(self.visible_texts());
        }
        let mut dec = StreamDecoder::new(Profile::FirstParty);
        let frames = dec.push(stream_bytes)?;
        dec.finish()?;

        // Stage the entire finite stream before mutating `self` or committing `CoreSession`,
        // so a bad `Done` or later frame never partially commits a replacement skeleton (`P13`).
        let mut has_skeleton = self.has_skeleton;
        let mut skeleton_id = self.skeleton_id;
        let mut skeleton_version = self.skeleton_version;
        let mut skeleton_bytes = self.skeleton_bytes.clone();
        let mut nodes = self.nodes.clone();
        let mut style_presets = self.style_presets.clone();
        let mut slot_values = self.slot_values.clone();
        let mut last_seq = self.last_seq;
        let mut scene_dirty = false;

        for (frame, raw) in frames {
            match frame {
                Frame::Init {
                    envelope_digest, ..
                } => {
                    if envelope_digest != self.local_envelope_digest {
                        self.rejected_stream_gen = Some(stream_id);
                        return Err(WireError::ProfileMismatch);
                    }
                }
                Frame::Skeleton {
                    skeleton_id: skel_id,
                    version,
                    nodes: next_nodes,
                    style_ir,
                    ..
                } => {
                    if has_skeleton && skel_id == skeleton_id && version < skeleton_version {
                        return Err(WireError::InvalidTag);
                    }
                    let next_presets = decode_optional_spt1(&style_ir)?;
                    // A full Skeleton ALWAYS replaces prior slot overrides and sequence state so
                    // server-reverted default slots and server restarts never retain stale values.
                    has_skeleton = true;
                    skeleton_id = skel_id;
                    skeleton_version = version;
                    skeleton_bytes = raw;
                    nodes = next_nodes;
                    style_presets = next_presets;
                    slot_values.clear();
                    last_seq = 0;
                    scene_dirty = true;
                }
                Frame::SlotDelta {
                    skeleton_id: skel_id,
                    seq,
                    patches,
                } => {
                    if !has_skeleton || skel_id != skeleton_id {
                        return Err(WireError::InvalidTag);
                    }
                    if patches.len() > MAX_SLOT_DELTA_PATCHES {
                        return Err(WireError::BudgetExceeded);
                    }
                    if seq <= last_seq {
                        continue;
                    }
                    for (slot_idx, _) in &patches {
                        validate_patchable_slot(&nodes, *slot_idx)?;
                    }
                    let mut changed = false;
                    for (slot_idx, val) in patches {
                        if slot_values.get(&slot_idx) != Some(&val) {
                            changed = true;
                        }
                        slot_values.insert(slot_idx, val);
                    }
                    last_seq = seq;
                    if changed {
                        scene_dirty = true;
                    }
                }
                Frame::Done {
                    skeleton_id: skel_id,
                } => {
                    if !has_skeleton || skel_id != skeleton_id {
                        return Err(WireError::InvalidTag);
                    }
                }
                _ => return Err(WireError::ProfileMismatch),
            }
        }

        if self.rejected_stream_gen.is_some_and(|g| g < stream_id) {
            self.rejected_stream_gen = None;
        }
        if !scene_dirty {
            self.last_seq = last_seq;
            return Ok(self.visible_texts());
        }
        let rev = next_rev();
        let (next_islands, next_degraded) = reconcile_islands_pure(
            &self.islands,
            &self.registered_components,
            &nodes,
            &slot_values,
        );
        let (slots, projected) = self.stage_commit_projection(
            session,
            arenas,
            skeleton_id,
            rev,
            &nodes,
            &slot_values,
            &style_presets,
        )?;
        let texts = projected.visible_texts();
        self.has_skeleton = has_skeleton;
        self.skeleton_id = skeleton_id;
        self.skeleton_version = skeleton_version;
        self.skeleton_bytes = skeleton_bytes;
        self.nodes = nodes;
        self.style_presets = style_presets;
        self.slot_values = slot_values;
        self.last_seq = last_seq;
        self.islands = next_islands;
        self.degraded_islands = next_degraded;
        self.revision = rev;
        self.mounted_slots = slots;
        self.projected = projected;
        Ok(texts)
    }

    /// Feed an arbitrary chunk from a persistent binary `X3RS` push stream (`LLP 1222.001` D3).
    /// Checks `stream_id` fencing BEFORE touching `PushStreamDecoder`, stages cold checkpoints
    /// until `Frame::Done(skeleton_id)`, and counts ONLY state-advancing commits in `applied`.
    pub fn feed_push_chunk(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        stream_id: u64,
        chunk: &[u8],
    ) -> Result<(usize, usize), WireError> {
        let mut local_rev = self.revision;
        let mut applied = 0usize;
        let mut keepalives = 0usize;
        self.feed_push_chunk_detailed(
            session,
            arenas,
            stream_id,
            chunk,
            &mut applied,
            &mut keepalives,
            || {
                local_rev = local_rev.wrapping_add(1);
                if local_rev == 0 {
                    local_rev = 1;
                }
                local_rev
            },
        )?;
        Ok((applied, keepalives))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn feed_push_chunk_detailed(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        stream_id: u64,
        chunk: &[u8],
        out_applied: &mut usize,
        out_keepalives: &mut usize,
        mut next_rev: impl FnMut() -> u32,
    ) -> Result<(), WireError> {
        *out_applied = 0;
        *out_keepalives = 0;
        if self.rejected_stream_gen == Some(stream_id) {
            return Err(WireError::ProfileMismatch);
        }
        if self.active_stream_gen == 0 && stream_id > 0 {
            self.active_stream_gen = stream_id;
            self.active_stream_id = stream_id;
        }
        if stream_id < self.active_stream_gen {
            return Ok(());
        }
        if stream_id != self.active_stream_gen {
            return Err(WireError::InvalidTag);
        }

        let decoded = self.push_decoder.push(chunk)?;
        *out_keepalives = decoded.keepalives;
        for (frame, raw) in decoded.frames {
            match frame {
                Frame::Init {
                    envelope_digest, ..
                } => {
                    if envelope_digest != self.local_envelope_digest {
                        self.rejected_stream_gen = Some(stream_id);
                        self.pending_cold_sync = None;
                        return Err(WireError::ProfileMismatch);
                    }
                }
                Frame::Skeleton {
                    skeleton_id,
                    version,
                    nodes,
                    style_ir,
                    ..
                } => {
                    let same_incarnation =
                        self.pending_push_epoch != 0 && self.pending_push_epoch == self.push_epoch;
                    if same_incarnation
                        && self.has_skeleton
                        && skeleton_id == self.skeleton_id
                        && version < self.skeleton_version
                    {
                        self.pending_cold_sync = None;
                        return Err(WireError::InvalidTag);
                    }
                    let style_presets = decode_optional_spt1(&style_ir)?;
                    self.pending_cold_sync = Some(StagedColdSync {
                        skeleton_id,
                        skeleton_version: version,
                        skeleton_bytes: raw,
                        nodes,
                        style_presets,
                        slot_values: BTreeMap::new(),
                        last_seq: 0,
                    });
                }
                Frame::SlotDelta {
                    skeleton_id,
                    seq,
                    patches,
                } => {
                    if let Some(staged) = self.pending_cold_sync.as_mut() {
                        if skeleton_id != staged.skeleton_id {
                            self.pending_cold_sync = None;
                            return Err(WireError::InvalidTag);
                        }
                        if patches.len() > MAX_SLOT_DELTA_PATCHES {
                            self.pending_cold_sync = None;
                            return Err(WireError::BudgetExceeded);
                        }
                        if seq > staged.last_seq {
                            for (slot_idx, _) in &patches {
                                validate_patchable_slot(&staged.nodes, *slot_idx)?;
                            }
                            staged.last_seq = seq;
                            for (slot_idx, val) in patches {
                                staged.slot_values.insert(slot_idx, val);
                            }
                        }
                    } else {
                        let (_, advanced) = self.apply_live_slot_delta(
                            session,
                            arenas,
                            skeleton_id,
                            seq,
                            patches,
                            &mut next_rev,
                        )?;
                        if advanced {
                            if self.pending_push_epoch != 0 {
                                self.push_epoch = self.pending_push_epoch;
                            }
                            *out_applied += 1;
                        }
                    }
                }
                Frame::Done { skeleton_id } => {
                    if let Some(staged) = self.pending_cold_sync.take() {
                        if staged.skeleton_id != skeleton_id {
                            return Err(WireError::InvalidTag);
                        }
                        let rev = next_rev();
                        let (next_islands, next_degraded) = reconcile_islands_pure(
                            &self.islands,
                            &self.registered_components,
                            &staged.nodes,
                            &staged.slot_values,
                        );
                        let (slots, projected) = self.stage_commit_projection(
                            session,
                            arenas,
                            staged.skeleton_id,
                            rev,
                            &staged.nodes,
                            &staged.slot_values,
                            &staged.style_presets,
                        )?;
                        self.has_skeleton = true;
                        self.skeleton_id = staged.skeleton_id;
                        self.skeleton_version = staged.skeleton_version;
                        self.skeleton_bytes = staged.skeleton_bytes;
                        self.nodes = staged.nodes;
                        self.style_presets = staged.style_presets;
                        self.slot_values = staged.slot_values;
                        self.last_seq = staged.last_seq;
                        if self.pending_push_epoch != 0 {
                            self.push_epoch = self.pending_push_epoch;
                        }
                        self.islands = next_islands;
                        self.degraded_islands = next_degraded;
                        self.revision = rev;
                        self.mounted_slots = slots;
                        self.projected = projected;
                        *out_applied += 1;
                    } else if !self.has_skeleton || skeleton_id != self.skeleton_id {
                        return Err(WireError::InvalidTag);
                    }
                }
                _ => return Err(WireError::ProfileMismatch),
            }
        }
        Ok(())
    }

    fn apply_live_slot_delta(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        skeleton_id: u64,
        seq: u64,
        patches: Vec<(u16, ScalarValue)>,
        next_rev: &mut impl FnMut() -> u32,
    ) -> Result<(Vec<String>, bool), WireError> {
        if !self.has_skeleton || skeleton_id != self.skeleton_id {
            return Err(WireError::InvalidTag);
        }
        if patches.len() > MAX_SLOT_DELTA_PATCHES {
            return Err(WireError::BudgetExceeded);
        }
        if seq <= self.last_seq {
            return Ok((self.visible_texts(), false));
        }
        for (slot_idx, _) in &patches {
            validate_patchable_slot(&self.nodes, *slot_idx)?;
        }
        let mut next_slot_values = self.slot_values.clone();
        let mut changed = false;
        for (slot_idx, val) in patches {
            if next_slot_values.get(&slot_idx) != Some(&val) {
                changed = true;
            }
            next_slot_values.insert(slot_idx, val);
        }
        if !changed {
            self.last_seq = seq;
            return Ok((self.visible_texts(), true));
        }
        let rev = next_rev();
        let (next_islands, next_degraded) = reconcile_islands_pure(
            &self.islands,
            &self.registered_components,
            &self.nodes,
            &next_slot_values,
        );
        let (slots, projected) = self.stage_commit_projection(
            session,
            arenas,
            self.skeleton_id,
            rev,
            &self.nodes,
            &next_slot_values,
            &self.style_presets,
        )?;
        let texts = projected.visible_texts();
        self.last_seq = seq;
        self.slot_values = next_slot_values;
        self.islands = next_islands;
        self.degraded_islands = next_degraded;
        self.revision = rev;
        self.mounted_slots = slots;
        self.projected = projected;
        Ok((texts, true))
    }

    fn apply_decoded_frame(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        stream_id: u64,
        frame: Frame,
        frame_bytes: &[u8],
        next_rev: &mut impl FnMut() -> u32,
    ) -> Result<(Vec<String>, bool), WireError> {
        if self.rejected_stream_gen == Some(stream_id) {
            return Err(WireError::ProfileMismatch);
        }
        if stream_id < self.active_stream_gen {
            return Ok((self.visible_texts(), false));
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
                Ok((self.visible_texts(), false))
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
                let (next_slot_values, next_last_seq) = (BTreeMap::new(), 0);
                let rev = next_rev();
                let (next_islands, next_degraded) = reconcile_islands_pure(
                    &self.islands,
                    &self.registered_components,
                    &nodes,
                    &next_slot_values,
                );
                let (slots, projected) = self.stage_commit_projection(
                    session,
                    arenas,
                    skeleton_id,
                    rev,
                    &nodes,
                    &next_slot_values,
                    &style_presets,
                )?;
                let texts = projected.visible_texts();
                self.has_skeleton = true;
                self.skeleton_id = skeleton_id;
                self.skeleton_version = version;
                self.skeleton_bytes = frame_bytes.to_vec();
                self.nodes = nodes;
                self.style_presets = style_presets;
                self.slot_values = next_slot_values;
                self.last_seq = next_last_seq;
                self.islands = next_islands;
                self.degraded_islands = next_degraded;
                self.revision = rev;
                self.mounted_slots = slots;
                self.projected = projected;
                Ok((texts, true))
            }
            Frame::SlotDelta {
                skeleton_id,
                seq,
                patches,
            } => self.apply_live_slot_delta(session, arenas, skeleton_id, seq, patches, next_rev),
            Frame::Done { skeleton_id } => {
                if !self.has_skeleton || skeleton_id != self.skeleton_id {
                    return Err(WireError::InvalidTag);
                }
                Ok((self.visible_texts(), false))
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
    /// verifying `envelope_digest` (and `canonical_url` when set) (`LLP 1219.001` D2, `LLP 1222.000` D2).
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
        let rev = self.next_local_revision();
        let (next_islands, next_degraded) = reconcile_islands_pure(
            &self.islands,
            &self.registered_components,
            &nodes,
            &snap.slot_values,
        );
        let (slots, projected) = self.stage_commit_projection(
            session,
            arenas,
            skeleton_id,
            rev,
            &nodes,
            &snap.slot_values,
            &style_presets,
        )?;
        let texts = projected.visible_texts();
        self.has_skeleton = true;
        self.skeleton_id = skeleton_id;
        self.skeleton_version = version;
        self.skeleton_bytes = snap.skeleton_bytes.clone();
        self.nodes = nodes;
        self.style_presets = style_presets;
        self.last_seq = snap.last_seq;
        self.push_epoch = 0;
        self.pending_push_epoch = 0;
        self.pending_cold_sync = None;
        self.slot_values = snap.slot_values.clone();
        self.islands = next_islands;
        self.degraded_islands = next_degraded;
        self.revision = rev;
        self.mounted_slots = slots;
        self.projected = projected;
        Ok(texts)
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

    #[allow(clippy::too_many_arguments)]
    fn stage_commit_projection(
        &self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        skeleton_id: u64,
        revision: u32,
        nodes: &[WireNode],
        slot_values: &BTreeMap<u16, ScalarValue>,
        style_presets: &StylePresetTable,
    ) -> Result<(BTreeMap<u16, SlotId>, ProjectedScene), WireError> {
        let projected_nodes = build_remote_nodes(
            nodes,
            &self.registered_components,
            slot_values,
            style_presets,
        );
        let prev_scene = (!self.mounted_slots.is_empty()).then_some(&self.projected);
        commit_projected_scene(
            session,
            arenas,
            self.arena_id,
            SubArenaProfile::FirstParty,
            SubArenaQuota::FIRST_PARTY_DEFAULT,
            skeleton_id,
            revision,
            &self.mounted_slots,
            prev_scene,
            projected_nodes,
        )
    }
}

fn node_display_text(
    idx: usize,
    node: &WireNode,
    slot_values: &BTreeMap<u16, ScalarValue>,
) -> Option<String> {
    if matches!(
        node.kind,
        NodeKind::DeferredSlot | NodeKind::Text | NodeKind::Kpi | NodeKind::Button
    ) {
        if let Some(val) = slot_values.get(&(idx as u16)) {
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

fn reconcile_islands_pure(
    existing: &BTreeMap<(String, String), ClientIslandInstance>,
    registered_components: &BTreeSet<String>,
    nodes: &[WireNode],
    slot_values: &BTreeMap<u16, ScalarValue>,
) -> (
    BTreeMap<(String, String), ClientIslandInstance>,
    Vec<String>,
) {
    let mut next_islands = BTreeMap::new();
    let mut degraded_islands = Vec::new();
    for (idx, node) in nodes.iter().enumerate() {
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
                if registered_components.contains(component_id) {
                    let key = (component_id.clone(), slot_name.clone());
                    let mut inst =
                        existing
                            .get(&key)
                            .cloned()
                            .unwrap_or_else(|| ClientIslandInstance {
                                component_id: component_id.clone(),
                                slot_name: slot_name.clone(),
                                local_state: BTreeMap::new(),
                                remote_children_texts: Vec::new(),
                            });
                    inst.remote_children_texts = nodes
                        .iter()
                        .enumerate()
                        .filter(|(_, child)| child.parent == idx as u16)
                        .filter_map(|(ci, child)| node_display_text(ci, child, slot_values))
                        .collect();
                    next_islands.insert(key, inst);
                } else {
                    degraded_islands.push(component_id.clone());
                }
            }
        }
    }
    (next_islands, degraded_islands)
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
