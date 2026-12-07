//! Real `CoreSession` / `SubArena` node projection for `X3WD` (`Sandboxed`) and `X3RS`
//! (`FirstParty`) trees (`LLP 1210.000` D1–D6).
//!
//! Instead of reducing widgets or remote screens to bare string arrays, every visible
//! `WireNode` owns one real `CoreSession` `SlotId` carrying its `SemanticTag`, `Id`,
//! `Label`, `Value`, `Placeholder`, accessibility `Role`, and display `Text`, alongside
//! structured `ProjectedNode` metadata for native UIKit/HWUI/Web host binding.

use exact_core::scene_delta::StringProperty;
use exact_core::sub_arena::{SubArenaId, SubArenaProfile, SubArenaQuota, SubArenaTable};
use exact_core::{CoreSession, SlotId};
use exact_sdui_wire::{
    FormulaExpr, NodeAction, NodeAttr, NodeKind, NumFmt, ScalarValue, WidgetCellGraph, WireError,
    WireNode,
};
use std::collections::{BTreeMap, BTreeSet};

/// Accessibility role ordinals written into `CoreSession` (`Turn::set_role`).
pub const ROLE_REGION: u32 = 1;
pub const ROLE_TEXT: u32 = 2;
pub const ROLE_BUTTON: u32 = 3;
pub const ROLE_SLIDER: u32 = 4;
pub const ROLE_SWITCH: u32 = 5;
pub const ROLE_TEXTBOX: u32 = 6;
pub const ROLE_COMBOBOX: u32 = 7;
pub const ROLE_TABLIST: u32 = 8;
pub const ROLE_TABLE: u32 = 9;
pub const ROLE_IMG: u32 = 10;

pub fn semantic_tag(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Column => "column",
        NodeKind::Row => "row",
        NodeKind::Card => "card",
        NodeKind::Grid => "grid",
        NodeKind::Text => "text",
        NodeKind::Kpi => "kpi",
        NodeKind::Button => "button",
        NodeKind::Slider => "slider",
        NodeKind::Switch => "switch",
        NodeKind::Input => "input",
        NodeKind::Select => "select",
        NodeKind::Tabs => "tabs",
        NodeKind::TableView => "table",
        NodeKind::Each => "each",
        NodeKind::Chart => "chart",
        NodeKind::Math => "math",
        NodeKind::Diagram => "diagram",
        NodeKind::PreviewCard => "preview-card",
        NodeKind::ComponentIsland => "component-island",
        NodeKind::DeferredSlot => "deferred-slot",
    }
}

pub fn role_for_kind(kind: NodeKind) -> Option<u32> {
    match kind {
        NodeKind::Column
        | NodeKind::Row
        | NodeKind::Card
        | NodeKind::Grid
        | NodeKind::PreviewCard => Some(ROLE_REGION),
        NodeKind::Text | NodeKind::Kpi => Some(ROLE_TEXT),
        NodeKind::Button => Some(ROLE_BUTTON),
        NodeKind::Slider => Some(ROLE_SLIDER),
        NodeKind::Switch => Some(ROLE_SWITCH),
        NodeKind::Input => Some(ROLE_TEXTBOX),
        NodeKind::Select => Some(ROLE_COMBOBOX),
        NodeKind::Tabs => Some(ROLE_TABLIST),
        NodeKind::TableView => Some(ROLE_TABLE),
        NodeKind::Chart | NodeKind::Math | NodeKind::Diagram => Some(ROLE_IMG),
        NodeKind::Each | NodeKind::ComponentIsland | NodeKind::DeferredSlot => Some(ROLE_REGION),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectedAction {
    None,
    Local {
        assignment_count: usize,
        emit_action: Option<String>,
    },
    ServerAction {
        action_name: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectedChartSpec {
    pub mark: u8,
    pub series_idx: u16,
    pub fmt: NumFmt,
}

/// One live projected UI node anchored to a real `CoreSession` `SlotId`.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectedNode {
    pub node_idx: u16,
    pub parent_idx: Option<u16>,
    pub slot_id: SlotId,
    pub kind: NodeKind,
    pub semantic_tag: &'static str,
    pub text: String,
    pub label: Option<String>,
    pub value: Option<String>,
    pub placeholder: Option<String>,
    pub aria_label: Option<String>,
    pub bound_cell: Option<u16>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub action: ProjectedAction,
    pub island: Option<(String, String)>,
    pub chart: Option<ProjectedChartSpec>,
}

/// Structured live UI tree committed into a single `SubArenaId`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectedScene {
    pub arena_id: SubArenaId,
    pub nodes: Vec<ProjectedNode>,
}

impl ProjectedScene {
    /// Collect all non-empty visible display strings in tree order.
    pub fn visible_texts(&self) -> Vec<String> {
        let mut out = Vec::new();
        for n in &self.nodes {
            if !n.text.is_empty() {
                out.push(n.text.clone());
            }
            if let Some(l) = &n.label {
                if !l.is_empty() && l != &n.text {
                    out.push(l.clone());
                }
            }
            if let Some(v) = &n.value {
                if !v.is_empty() && v != &n.text && n.label.as_deref() != Some(v.as_str()) {
                    out.push(v.clone());
                }
            }
        }
        out
    }

    /// Serialize the full typed projected node tree to UTF-8 JSON for C-ABI / Swift / Kotlin / Web.
    pub fn to_json_bytes(&self) -> Vec<u8> {
        let arr: Vec<serde_json::Value> = self
            .nodes
            .iter()
            .map(|n| {
                let mut obj = serde_json::Map::new();
                obj.insert("nodeIdx".into(), serde_json::Value::from(n.node_idx));
                obj.insert(
                    "parentIdx".into(),
                    n.parent_idx
                        .map(serde_json::Value::from)
                        .unwrap_or(serde_json::Value::Null),
                );
                obj.insert("slot".into(), serde_json::Value::from(n.slot_id.slot));
                obj.insert("tag".into(), serde_json::Value::from(n.semantic_tag));
                if !n.text.is_empty() {
                    obj.insert("text".into(), serde_json::Value::from(n.text.as_str()));
                }
                if let Some(label) = &n.label {
                    obj.insert("label".into(), serde_json::Value::from(label.as_str()));
                }
                if let Some(value) = &n.value {
                    obj.insert("value".into(), serde_json::Value::from(value.as_str()));
                }
                if let Some(ph) = &n.placeholder {
                    obj.insert("placeholder".into(), serde_json::Value::from(ph.as_str()));
                }
                if let Some(aria) = &n.aria_label {
                    obj.insert("ariaLabel".into(), serde_json::Value::from(aria.as_str()));
                }
                if let Some(cell) = n.bound_cell {
                    obj.insert("boundCell".into(), serde_json::Value::from(cell));
                }
                if let Some(min) = n.min {
                    obj.insert("min".into(), serde_json::Value::from(min));
                }
                if let Some(max) = n.max {
                    obj.insert("max".into(), serde_json::Value::from(max));
                }
                if let Some(step) = n.step {
                    obj.insert("step".into(), serde_json::Value::from(step));
                }
                if let Some((comp, slot)) = &n.island {
                    obj.insert(
                        "island".into(),
                        serde_json::json!({ "component": comp, "slot": slot }),
                    );
                }
                if let Some(chart) = n.chart {
                    obj.insert(
                        "chart".into(),
                        serde_json::json!({ "mark": chart.mark, "seriesIdx": chart.series_idx }),
                    );
                }
                match &n.action {
                    ProjectedAction::None => {}
                    ProjectedAction::Local {
                        assignment_count,
                        emit_action,
                    } => {
                        obj.insert(
                            "action".into(),
                            serde_json::json!({
                                "kind": "local",
                                "assignments": assignment_count,
                                "emit": emit_action,
                            }),
                        );
                    }
                    ProjectedAction::ServerAction { action_name } => {
                        obj.insert(
                            "action".into(),
                            serde_json::json!({
                                "kind": "server",
                                "name": action_name,
                            }),
                        );
                    }
                }
                serde_json::Value::Object(obj)
            })
            .collect();
        serde_json::to_vec(&serde_json::json!({
            "arenaId": self.arena_id.0,
            "nodes": arr,
        }))
        .unwrap_or_else(|_| b"{}".to_vec())
    }
}

fn project_action(action: &NodeAction) -> ProjectedAction {
    match action {
        NodeAction::None => ProjectedAction::None,
        NodeAction::Local { assignments, emit } => ProjectedAction::Local {
            assignment_count: assignments.len(),
            emit_action: emit.as_ref().map(|(name, _)| name.clone()),
        },
        NodeAction::ServerAction { action_name, .. } => ProjectedAction::ServerAction {
            action_name: action_name.clone(),
        },
    }
}

/// Evaluate visible `X3WD` nodes against `graph` into structured `ProjectedNode` descriptors.
pub fn build_widget_nodes(
    nodes: &[WireNode],
    graph: &WidgetCellGraph,
) -> Result<Vec<ProjectedNode>, WireError> {
    let mut out = Vec::with_capacity(nodes.len());
    for (idx, node) in nodes.iter().enumerate() {
        let mut visible = true;
        for attr in &node.attrs {
            if let NodeAttr::Visibility(expr) = attr {
                visible = graph.eval(expr)?.as_bool();
            }
        }
        if !visible {
            continue;
        }
        let mut text = String::new();
        let mut label = None;
        let mut value = None;
        let mut placeholder = None;
        let mut aria_label = None;
        let mut bound_cell = None;
        let mut min = None;
        let mut max = None;
        let mut step = None;
        let mut chart_raw = None;
        let mut fmt = NumFmt::Plain;
        for attr in &node.attrs {
            match attr {
                NodeAttr::TextSink { sink, expr } => {
                    let s = graph.eval(expr)?.to_display();
                    match *sink {
                        0 => text = s,
                        1 => label = Some(s),
                        2 => value = Some(s),
                        3 => placeholder = Some(s),
                        4 => aria_label = Some(s),
                        5 => {
                            if text.is_empty() {
                                text = s;
                            }
                        }
                        _ => {}
                    }
                }
                NodeAttr::NumericProp { prop, value: v } => match *prop {
                    0 => min = Some(*v),
                    1 => max = Some(*v),
                    2 => step = Some(*v),
                    _ => {}
                },
                NodeAttr::BindingCell(c) => {
                    bound_cell = Some(*c);
                    if value.is_none() {
                        if let Some(sv) = graph.cell_value(*c) {
                            value = Some(sv.to_display());
                        }
                    }
                }
                NodeAttr::FormatHint(f) => fmt = *f,
                NodeAttr::ChartSpec { mark, series_idx } => chart_raw = Some((*mark, *series_idx)),
                _ => {}
            }
        }
        let chart = chart_raw.map(|(mark, series_idx)| ProjectedChartSpec {
            mark,
            series_idx,
            fmt,
        });
        out.push(ProjectedNode {
            node_idx: idx as u16,
            parent_idx: (node.parent != u16::MAX).then_some(node.parent),
            slot_id: SlotId {
                slot: 0,
                generation: 0,
            },
            kind: node.kind,
            semantic_tag: semantic_tag(node.kind),
            text,
            label,
            value,
            placeholder,
            aria_label,
            bound_cell,
            min,
            max,
            step,
            action: project_action(&node.action),
            island: None,
            chart,
        });
    }
    Ok(out)
}

/// Evaluate visible `X3RS` nodes into structured `ProjectedNode` descriptors, honoring
/// registered Client `ComponentDef` islands and active fallback subtrees.
pub fn build_remote_nodes(
    nodes: &[WireNode],
    registered_components: &BTreeSet<String>,
    slot_values: &BTreeMap<u16, ScalarValue>,
) -> Vec<ProjectedNode> {
    let mut fallback_owned: BTreeSet<u16> = BTreeSet::new();
    let mut active_fallbacks: BTreeSet<u16> = BTreeSet::new();
    for node in nodes {
        if node.kind == NodeKind::ComponentIsland {
            for attr in &node.attrs {
                if let NodeAttr::IslandRef {
                    component_id,
                    fallback_node: Some(fb),
                    ..
                } = attr
                {
                    fallback_owned.insert(*fb);
                    if !registered_components.contains(component_id) {
                        active_fallbacks.insert(*fb);
                    }
                }
            }
        }
    }
    let mut out = Vec::with_capacity(nodes.len());
    for (idx, node) in nodes.iter().enumerate() {
        let idx16 = idx as u16;
        if fallback_owned.contains(&idx16) && !active_fallbacks.contains(&idx16) {
            continue;
        }
        let mut text = String::new();
        let mut label = None;
        let mut value = None;
        let mut placeholder = None;
        let mut aria_label = None;
        let mut island = None;
        if node.kind == NodeKind::DeferredSlot {
            if let Some(val) = slot_values.get(&idx16) {
                text = val.to_display();
            }
        }
        for attr in &node.attrs {
            match attr {
                NodeAttr::TextSink { sink, expr } => {
                    if let FormulaExpr::Lit(v) = expr {
                        let s = v.to_display();
                        match *sink {
                            0 if text.is_empty() => text = s,
                            1 => label = Some(s),
                            2 => value = Some(s),
                            3 => placeholder = Some(s),
                            4 => aria_label = Some(s),
                            _ => {}
                        }
                    }
                }
                NodeAttr::IslandRef {
                    component_id,
                    slot_name,
                    ..
                } if registered_components.contains(component_id) => {
                    island = Some((component_id.clone(), slot_name.clone()));
                }
                _ => {}
            }
        }
        out.push(ProjectedNode {
            node_idx: idx16,
            parent_idx: (node.parent != u16::MAX).then_some(node.parent),
            slot_id: SlotId {
                slot: 0,
                generation: 0,
            },
            kind: node.kind,
            semantic_tag: semantic_tag(node.kind),
            text,
            label,
            value,
            placeholder,
            aria_label,
            bound_cell: None,
            min: None,
            max: None,
            step: None,
            action: project_action(&node.action),
            island,
            chart: None,
        });
    }
    out
}

/// Atomically commit `nodes` into `CoreSession` via `SubArenaTable::run_turn`, writing
/// real `Text`, `SemanticTag`, `Id`, `Label`, `Value`, `Placeholder`, and `Role` on every slot.
pub fn commit_projected_scene(
    session: &mut CoreSession,
    arenas: &mut SubArenaTable,
    arena_id: SubArenaId,
    profile: SubArenaProfile,
    quota: SubArenaQuota,
    old_slots: &[SlotId],
    mut nodes: Vec<ProjectedNode>,
) -> Result<(Vec<SlotId>, ProjectedScene), WireError> {
    let _ = arenas.register(arena_id, profile, quota);
    let slots = arenas
        .run_turn(session, arena_id, profile, |turn| {
            let mut next = Vec::with_capacity(nodes.len());
            for (i, node) in nodes.iter().enumerate() {
                let primary_text = if !node.text.is_empty() {
                    node.text.as_str()
                } else if let Some(l) = &node.label {
                    l.as_str()
                } else if let Some(v) = &node.value {
                    v.as_str()
                } else {
                    ""
                };
                let slot = if let Some(&existing) = old_slots.get(i) {
                    turn.set_text(existing, primary_text)?;
                    existing
                } else {
                    turn.create_text(primary_text)?
                };
                turn.set_string_property(slot, StringProperty::SemanticTag, node.semantic_tag)?;
                let id_str = format!("x3n-{}", node.node_idx);
                turn.set_string_property(slot, StringProperty::Id, &id_str)?;
                if let Some(label) = &node.label {
                    turn.set_string_property(slot, StringProperty::Label, label)?;
                } else if let Some(aria) = &node.aria_label {
                    turn.set_string_property(slot, StringProperty::Label, aria)?;
                } else {
                    turn.clear_string_property(slot, StringProperty::Label)?;
                }
                if let Some(val) = &node.value {
                    turn.set_string_property(slot, StringProperty::Value, val)?;
                } else {
                    turn.clear_string_property(slot, StringProperty::Value)?;
                }
                if let Some(ph) = &node.placeholder {
                    turn.set_string_property(slot, StringProperty::Placeholder, ph)?;
                } else {
                    turn.clear_string_property(slot, StringProperty::Placeholder)?;
                }
                turn.set_role(slot, role_for_kind(node.kind))?;
                next.push(slot);
            }
            for &extra in old_slots.iter().skip(nodes.len()) {
                turn.remove(extra)?;
            }
            Ok(next)
        })
        .map_err(|_| WireError::BudgetExceeded)?;
    for (node, &slot) in nodes.iter_mut().zip(slots.iter()) {
        node.slot_id = slot;
    }
    Ok((slots, ProjectedScene { arena_id, nodes }))
}
