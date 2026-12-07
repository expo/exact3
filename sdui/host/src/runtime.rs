//! `WidgetRegion` runtime mounting decoded `X3WD` frames into a host `CoreSession` via
//! `SubArenaTable::run_turn`, write-ahead poison-pill quarantine, real `CoreSession` node
//! projection (`SemanticTag`/`Label`/`Value`/`Placeholder`/`Role`), and atomic rollback
//! (`LLP 1210.000` D2, D3, S2).

use crate::chart::{lower_chart, ChartMark, ChartVectorLowering};
use crate::scene_project::{build_widget_nodes, commit_projected_scene, ProjectedScene};
use exact_core::sub_arena::{SubArenaId, SubArenaProfile, SubArenaQuota, SubArenaTable};
use exact_core::{CoreSession, SlotId};
use exact_engine_wire::DecodeBudget;
use exact_sdui_wire::{
    decode_x3wd, Frame, NodeAction, NodeAttr, NumFmt, ScalarValue, StylePresetTable,
    WidgetCellGraph, WireError, WireNode, MAX_EVENT_PAYLOAD_BYTES, MAX_STRING_BYTES,
};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WidgetRenderState {
    Streaming,
    Mounted { skeleton_id: u64, slots: usize },
    FallbackQuarantined { reason: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetStepOutcome {
    pub rendered_texts: Vec<String>,
    pub projected: ProjectedScene,
    pub emitted_event: Option<(String, String)>,
}

/// Host container anchoring multiple isolated `WidgetRegion`s inside one `CoreSession`.
pub struct WidgetHost {
    pub session: CoreSession,
    pub arenas: SubArenaTable,
}

impl WidgetHost {
    pub fn new(session_id: u64) -> Self {
        Self {
            session: CoreSession::new(session_id),
            arenas: SubArenaTable::default(),
        }
    }

    pub fn acknowledge_and_bless(&mut self, message_id: u64, widget_hash: u64) -> Option<u64> {
        let rev = self.session.take_revision()?;
        let _ = self.session.acknowledge(rev.epoch);
        self.arenas.advance_ack(rev.epoch);
        self.arenas.bless_widget(message_id, widget_hash);
        Some(rev.epoch)
    }
}

/// One isolated `Sandboxed` widget instance mounted inside a chat-list row sub-arena.
pub struct WidgetRegion {
    pub arena_id: SubArenaId,
    pub message_id: u64,
    pub widget_hash: u64,
    pub fallback_summary: String,
    pub state: WidgetRenderState,
    pub skeleton_id: u64,
    pub revision: u32,
    pub graph: Option<WidgetCellGraph>,
    pub nodes: Vec<WireNode>,
    pub style_presets: StylePresetTable,
    pub mounted_slots: BTreeMap<u16, SlotId>,
    pub projected: ProjectedScene,
    pub quota: SubArenaQuota,
}

impl WidgetRegion {
    pub fn new(
        arena_id: SubArenaId,
        message_id: u64,
        widget_hash: u64,
        fallback_summary: impl Into<String>,
    ) -> Self {
        Self {
            arena_id,
            message_id,
            widget_hash,
            fallback_summary: fallback_summary.into(),
            state: WidgetRenderState::Streaming,
            skeleton_id: 0,
            revision: 0,
            graph: None,
            nodes: Vec::new(),
            style_presets: StylePresetTable::new(),
            mounted_slots: BTreeMap::new(),
            projected: ProjectedScene {
                arena_id,
                profile: "sandboxed",
                skeleton_id: 0,
                revision: 0,
                nodes: Vec::new(),
            },
            quota: SubArenaQuota::SANDBOXED_DEFAULT,
        }
    }

    /// Decode and mount a sealed `X3WD` skeleton frame inside one atomic `CoreSession::turn()`.
    /// Persists the write-ahead attempt mark BEFORE decode/mount; any decode, quota, or
    /// poison-pill fault rolls back cleanly to the static fallback summary card.
    pub fn mount_skeleton_frame(
        &mut self,
        host: &mut WidgetHost,
        frame_bytes: &[u8],
        quota: SubArenaQuota,
    ) -> Result<WidgetStepOutcome, WireError> {
        if host
            .arenas
            .is_quarantined(self.message_id, self.widget_hash)
        {
            return self.enter_fallback(host, "poison-pill quarantined");
        }
        if host
            .arenas
            .begin_widget_attempt(self.message_id, self.widget_hash)
            .is_err()
        {
            return self.enter_fallback(host, "poison-pill quarantined");
        }
        let mut budget = DecodeBudget::sandboxed_widget().track();
        let frame = match decode_x3wd(frame_bytes, &mut budget) {
            Ok(f) => f,
            Err(e) => {
                host.arenas
                    .quarantine_widget(self.message_id, self.widget_hash);
                let _ = self.enter_fallback(host, &format!("decode refused: {e:?}"));
                return Err(e);
            }
        };
        let Frame::Skeleton {
            skeleton_id,
            cells,
            tables,
            calcs,
            series,
            nodes,
            style_ir,
            ..
        } = frame
        else {
            return Err(WireError::InvalidTag);
        };
        let style_presets = StylePresetTable::decode(&style_ir)?;
        let graph = match WidgetCellGraph::build(cells, tables, calcs, series) {
            Ok(g) => g,
            Err(e) => {
                host.arenas
                    .quarantine_widget(self.message_id, self.widget_hash);
                let _ = self.enter_fallback(host, &format!("graph refused: {e:?}"));
                return Err(e);
            }
        };
        let projected_nodes = build_widget_nodes(&nodes, &graph, &style_presets)?;
        let next_rev = self.revision.wrapping_add(1);
        match commit_projected_scene(
            &mut host.session,
            &mut host.arenas,
            self.arena_id,
            SubArenaProfile::Sandboxed,
            quota,
            skeleton_id,
            next_rev,
            &self.mounted_slots,
            projected_nodes,
        ) {
            Ok((slots, projected)) => {
                let texts = projected.visible_texts();
                self.state = WidgetRenderState::Mounted {
                    skeleton_id,
                    slots: slots.len(),
                };
                self.skeleton_id = skeleton_id;
                self.revision = next_rev;
                self.graph = Some(graph);
                self.nodes = nodes;
                self.style_presets = style_presets;
                self.mounted_slots = slots;
                self.quota = quota;
                self.projected = projected.clone();
                Ok(WidgetStepOutcome {
                    rendered_texts: texts,
                    projected,
                    emitted_event: None,
                })
            }
            Err(_) => {
                host.arenas
                    .quarantine_widget(self.message_id, self.widget_hash);
                let _ = self.enter_fallback(host, "sub-arena quota exceeded");
                Err(WireError::BudgetExceeded)
            }
        }
    }

    /// Update a scalar control cell (e.g. slider drag, switch toggle, text input) and re-project into `CoreSession`.
    pub fn set_cell(
        &mut self,
        host: &mut WidgetHost,
        cell_idx: u16,
        value: ScalarValue,
    ) -> Result<WidgetStepOutcome, WireError> {
        if let ScalarValue::Str(s) = &value {
            if s.len() > MAX_STRING_BYTES {
                return Err(WireError::BudgetExceeded);
            }
        }
        let graph = self.graph.as_mut().ok_or(WireError::InvalidTag)?;
        graph.set_cell(cell_idx, value)?;
        let projected_nodes = build_widget_nodes(&self.nodes, graph, &self.style_presets)?;
        let next_rev = self.revision.wrapping_add(1);
        let (slots, projected) = commit_projected_scene(
            &mut host.session,
            &mut host.arenas,
            self.arena_id,
            SubArenaProfile::Sandboxed,
            self.quota,
            self.skeleton_id,
            next_rev,
            &self.mounted_slots,
            projected_nodes,
        )?;
        self.revision = next_rev;
        self.mounted_slots = slots;
        self.projected = projected.clone();
        Ok(WidgetStepOutcome {
            rendered_texts: projected.visible_texts(),
            projected,
            emitted_event: None,
        })
    }

    /// Update a boolean control cell (native `switch`).
    pub fn set_bool_cell(
        &mut self,
        host: &mut WidgetHost,
        cell_idx: u16,
        value: bool,
    ) -> Result<WidgetStepOutcome, WireError> {
        self.set_cell(host, cell_idx, ScalarValue::Bool(value))
    }

    /// Update a bounded (`<= 1,024 B` UTF-8) string control cell (native `input`).
    pub fn set_string_cell(
        &mut self,
        host: &mut WidgetHost,
        cell_idx: u16,
        value: &str,
    ) -> Result<WidgetStepOutcome, WireError> {
        if value.len() > MAX_STRING_BYTES {
            return Err(WireError::BudgetExceeded);
        }
        self.set_cell(host, cell_idx, ScalarValue::Str(value.to_owned()))
    }

    /// Press a button node with user-activation check; runs simultaneous pure cell assignments
    /// and optionally emits a bounded (<= 4 KiB) typed `WidgetEvent`.
    pub fn press_node(
        &mut self,
        host: &mut WidgetHost,
        node_idx: usize,
        user_gesture: bool,
    ) -> Result<WidgetStepOutcome, WireError> {
        let action = self
            .nodes
            .get(node_idx)
            .ok_or(WireError::InvalidTag)?
            .action
            .clone();
        let graph = self.graph.as_mut().ok_or(WireError::InvalidTag)?;
        let mut emitted = None;
        if let NodeAction::Local { assignments, emit } = action {
            if !assignments.is_empty() {
                graph.apply_assignments(&assignments)?;
            }
            if let Some((action_name, fields)) = emit {
                if !user_gesture {
                    return Err(WireError::ProfileMismatch);
                }
                let mut map = serde_json::Map::new();
                for (k, expr) in fields {
                    let v = graph.eval(&expr)?;
                    let jv = match v {
                        ScalarValue::Number(n) => serde_json::Value::from(n),
                        ScalarValue::Bool(b) => serde_json::Value::from(b),
                        ScalarValue::Str(s) => serde_json::Value::from(s),
                    };
                    map.insert(k, jv);
                }
                let payload = serde_json::Value::Object(map).to_string();
                if payload.len() > MAX_EVENT_PAYLOAD_BYTES {
                    return Err(WireError::BudgetExceeded);
                }
                emitted = Some((action_name, payload));
            }
        }
        let projected_nodes = build_widget_nodes(&self.nodes, graph, &self.style_presets)?;
        let next_rev = self.revision.wrapping_add(1);
        let (slots, projected) = commit_projected_scene(
            &mut host.session,
            &mut host.arenas,
            self.arena_id,
            SubArenaProfile::Sandboxed,
            self.quota,
            self.skeleton_id,
            next_rev,
            &self.mounted_slots,
            projected_nodes,
        )?;
        self.revision = next_rev;
        self.mounted_slots = slots;
        self.projected = projected.clone();
        Ok(WidgetStepOutcome {
            rendered_texts: projected.visible_texts(),
            projected,
            emitted_event: emitted,
        })
    }

    /// Lower every visible `<chart>` node in this widget into validated binary `VectorScene`
    /// records, sorted scrub hit-target tables, and native axis text labels (`LLP 1210.000` S3a).
    pub fn lower_charts(
        &self,
        viewport_w: f32,
        viewport_h: f32,
    ) -> Result<Vec<ChartVectorLowering>, WireError> {
        let graph = self.graph.as_ref().ok_or(WireError::InvalidTag)?;
        let mut out = Vec::new();
        for node in &self.nodes {
            let mut visible = true;
            let mut spec = None;
            let mut fmt = NumFmt::Plain;
            for attr in &node.attrs {
                match attr {
                    NodeAttr::Visibility(expr) => visible = graph.eval(expr)?.as_bool(),
                    NodeAttr::ChartSpec { mark, series_idx } => spec = Some((*mark, *series_idx)),
                    NodeAttr::FormatHint(f) => fmt = *f,
                    _ => {}
                }
            }
            if !visible {
                continue;
            }
            if let Some((mark_u8, series_idx)) = spec {
                let mark = ChartMark::from_u8(mark_u8).ok_or(WireError::InvalidTag)?;
                let pts = graph
                    .series_points(series_idx)
                    .ok_or(WireError::InvalidTag)?;
                let name = graph.series_name(series_idx).unwrap_or("series");
                let lowered = lower_chart(mark, series_idx, name, pts, fmt, viewport_w, viewport_h)
                    .map_err(|_| WireError::BudgetExceeded)?;
                out.push(lowered);
            }
        }
        Ok(out)
    }

    /// Evict offscreen widget slots and free `WidgetCellGraph` wholesale while keeping
    /// the tiny scalar snapshot (~100 B) for scroll-back restoration.
    pub fn evict_saving_snapshot(&mut self, host: &mut WidgetHost) -> Vec<(String, ScalarValue)> {
        let snap = self
            .graph
            .as_ref()
            .map(|g| g.snapshot())
            .unwrap_or_default();
        let _ = host.arenas.evict(&mut host.session, self.arena_id);
        self.mounted_slots.clear();
        self.projected.nodes.clear();
        self.graph = None;
        snap
    }

    fn enter_fallback(
        &mut self,
        host: &mut WidgetHost,
        reason: &str,
    ) -> Result<WidgetStepOutcome, WireError> {
        self.state = WidgetRenderState::FallbackQuarantined {
            reason: reason.to_owned(),
        };
        let _ = host.arenas.evict(&mut host.session, self.arena_id);
        self.mounted_slots.clear();
        self.projected.nodes.clear();
        self.graph = None;
        Ok(WidgetStepOutcome {
            rendered_texts: vec![self.fallback_summary.clone()],
            projected: ProjectedScene {
                arena_id: self.arena_id,
                profile: "sandboxed",
                skeleton_id: self.skeleton_id,
                revision: self.revision,
                nodes: Vec::new(),
            },
            emitted_event: None,
        })
    }
}
