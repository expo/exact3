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
    decode_x3rs, Frame, NodeAction, NodeAttr, NodeKind, ScalarValue, WireError, WireNode,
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
    pub registered_components: BTreeSet<String>,
    pub allowed_actions: BTreeSet<String>,
    pub skeleton_id: u64,
    pub skeleton_bytes: Vec<u8>,
    pub nodes: Vec<WireNode>,
    pub slot_values: BTreeMap<u16, ScalarValue>,
    pub islands: BTreeMap<(String, String), ClientIslandInstance>,
    pub degraded_islands: Vec<String>,
    pub mounted_slots: Vec<SlotId>,
    pub projected: ProjectedScene,
    pub last_seq: u64,
    pub credit: u32,
    pub active_stream_id: u64,
    pub cancelled_streams: BTreeSet<u64>,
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
            registered_components: registered_components.into_iter().collect(),
            allowed_actions: allowed_actions.into_iter().collect(),
            skeleton_id: 0,
            skeleton_bytes: Vec::new(),
            nodes: Vec::new(),
            slot_values: BTreeMap::new(),
            islands: BTreeMap::new(),
            degraded_islands: Vec::new(),
            mounted_slots: Vec::new(),
            projected: ProjectedScene {
                arena_id,
                nodes: Vec::new(),
            },
            last_seq: 0,
            credit: 16,
            active_stream_id: 1,
            cancelled_streams: BTreeSet::new(),
        }
    }

    pub fn grant_credit(&mut self, additional: u32) {
        self.credit = self.credit.saturating_add(additional);
    }

    pub fn cancel_stream(&mut self, stream_id: u64) {
        self.cancelled_streams.insert(stream_id);
        if self.active_stream_id == stream_id {
            self.active_stream_id = stream_id.saturating_add(1);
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

    /// Apply a `FirstParty` (`X3RS`) skeleton or slot-delta frame inside one atomic `CoreSession::turn()`.
    /// Unconditionally refuses `X3WD` frames with `WireError::ProfileMismatch`.
    pub fn deliver_frame(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        stream_id: u64,
        frame_bytes: &[u8],
    ) -> Result<Vec<String>, WireError> {
        if self.cancelled_streams.contains(&stream_id) {
            return Ok(self.visible_texts());
        }
        let mut budget = DecodeBudget::first_party_remote().track();
        let frame = decode_x3rs(frame_bytes, &mut budget)?;
        match frame {
            Frame::Skeleton {
                skeleton_id, nodes, ..
            } => {
                self.skeleton_id = skeleton_id;
                self.skeleton_bytes = frame_bytes.to_vec();
                self.nodes = nodes;
                self.reconcile_islands();
                self.commit_projection(session, arenas)
            }
            Frame::SlotDelta {
                skeleton_id,
                seq,
                patches,
            } => {
                if skeleton_id != self.skeleton_id {
                    return Err(WireError::InvalidTag);
                }
                // Reordered/duplicate stale seq frames are idempotently dropped.
                if seq <= self.last_seq {
                    return Ok(self.visible_texts());
                }
                if self.credit == 0 {
                    return Err(WireError::BudgetExceeded);
                }
                self.credit -= 1;
                self.last_seq = seq;
                for (slot_idx, val) in patches {
                    self.slot_values.insert(slot_idx, val);
                }
                self.reconcile_islands();
                self.commit_projection(session, arenas)
            }
            Frame::Init { .. } | Frame::Done { .. } => Ok(self.visible_texts()),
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
            skeleton_id: self.skeleton_id,
            skeleton_bytes: self.skeleton_bytes.clone(),
            last_seq: self.last_seq,
            slot_values: self.slot_values.clone(),
        }
    }

    /// Restore an offline `keep` snapshot immediately before network revalidation completes.
    pub fn restore_keep_snapshot(
        &mut self,
        session: &mut CoreSession,
        arenas: &mut SubArenaTable,
        snap: &KeepSnapshot,
    ) -> Result<Vec<String>, WireError> {
        self.deliver_frame(session, arenas, self.active_stream_id, &snap.skeleton_bytes)?;
        self.last_seq = snap.last_seq;
        self.slot_values = snap.slot_values.clone();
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
        let projected =
            build_remote_nodes(&self.nodes, &self.registered_components, &self.slot_values);
        ProjectedScene {
            arena_id: self.arena_id,
            nodes: projected,
        }
        .visible_texts()
    }

    fn node_display_text(&self, idx: usize, node: &WireNode) -> Option<String> {
        if node.kind == NodeKind::DeferredSlot {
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
        let projected_nodes =
            build_remote_nodes(&self.nodes, &self.registered_components, &self.slot_values);
        let (slots, projected) = commit_projected_scene(
            session,
            arenas,
            self.arena_id,
            SubArenaProfile::FirstParty,
            SubArenaQuota::FIRST_PARTY_DEFAULT,
            &self.mounted_slots,
            projected_nodes,
        )?;
        let texts = projected.visible_texts();
        self.mounted_slots = slots;
        self.projected = projected;
        Ok(texts)
    }
}
