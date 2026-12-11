//! Declarative nested `X3RS` `ScreenTemplate` and sparse auto-diffing `ScreenSession`
//! (`LLP 1219.000` D2, `P1`, `P17`).
//!
//! Eliminates manual `u16` parent-index threading and full-skeleton re-sends:
//! - One nested `ScreenNode` AST supporting both `serde::Deserialize` JSON and scoped Rust builders.
//! - Automatic `SPT1` style preset deduplication (`<= 64` presets).
//! - Deterministic pre-order lowering into `(CompiledScreen, NamedSlotMap)`.
//! - `ScreenSession::diff` emitting minimal `Frame::SlotDelta` frames only when slot values change.

use crate::diagnostics::{format_did_you_mean, suggest_closest};
use exact_sdui_wire::{
    compute_skeleton_id, encode_stream, try_encode_frame, FormulaExpr, Frame, NodeAction, NodeAttr,
    NodeKind, Profile, ScalarValue, StylePreset, StylePresetTable, WireError, WireNode,
    ALIGN_NAMES, EMPHASIS_NAMES, MAX_DEPTH_FIRST_PARTY, MAX_SLOT_DELTA_PATCHES, MAX_STRING_BYTES,
    SPACING_NAMES, SURFACE_NAMES, TONE_NAMES,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

const MAX_FIRST_PARTY_NODES: usize = 4_096;

/// Maps each unique human-readable slot name to its pre-order `u16` wire `node_idx`.
pub type NamedSlotMap = BTreeMap<String, u16>;

/// Structured error produced while compiling a `ScreenTemplate` or diffing a `ScreenSession`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateError {
    pub code: &'static str,
    pub message: String,
    pub fix: Option<String>,
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)?;
        if let Some(fix) = &self.fix {
            write!(f, " ({fix})")?;
        }
        Ok(())
    }
}

impl std::error::Error for TemplateError {}

/// JSON-friendly semantic Forma style specification lowered into a closed `SPT1` `StylePreset`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emphasis: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
}

impl From<StylePreset> for StyleSpec {
    fn from(p: StylePreset) -> Self {
        Self {
            surface: (p.surface != 0)
                .then(|| SURFACE_NAMES.get(usize::from(p.surface)).copied())
                .flatten()
                .map(str::to_owned),
            tone: (p.tone != 0)
                .then(|| TONE_NAMES.get(usize::from(p.tone)).copied())
                .flatten()
                .map(str::to_owned),
            emphasis: (p.emphasis != 0)
                .then(|| EMPHASIS_NAMES.get(usize::from(p.emphasis)).copied())
                .flatten()
                .map(str::to_owned),
            padding: (p.padding != 0)
                .then(|| SPACING_NAMES.get(usize::from(p.padding)).copied())
                .flatten()
                .map(str::to_owned),
            gap: (p.gap != 0)
                .then(|| SPACING_NAMES.get(usize::from(p.gap)).copied())
                .flatten()
                .map(str::to_owned),
            align: (p.align != 0)
                .then(|| ALIGN_NAMES.get(usize::from(p.align)).copied())
                .flatten()
                .map(str::to_owned),
        }
    }
}

impl StyleSpec {
    pub fn to_preset(&self) -> Result<StylePreset, TemplateError> {
        let mut p = StylePreset::default();
        if let Some(s) = &self.surface {
            p.surface = StylePreset::surface_from_name(s).ok_or_else(|| TemplateError {
                code: "UNKNOWN_STYLE",
                message: format!("unknown style.surface '{s}'"),
                fix: format_did_you_mean(suggest_closest(s, SURFACE_NAMES.iter().copied())),
            })?;
        }
        if let Some(s) = &self.tone {
            p.tone = StylePreset::tone_from_name(s).ok_or_else(|| TemplateError {
                code: "UNKNOWN_STYLE",
                message: format!("unknown style.tone '{s}'"),
                fix: format_did_you_mean(suggest_closest(s, TONE_NAMES.iter().copied())),
            })?;
        }
        if let Some(s) = &self.emphasis {
            p.emphasis = StylePreset::emphasis_from_name(s).ok_or_else(|| TemplateError {
                code: "UNKNOWN_STYLE",
                message: format!("unknown style.emphasis '{s}'"),
                fix: format_did_you_mean(suggest_closest(s, EMPHASIS_NAMES.iter().copied())),
            })?;
        }
        if let Some(s) = &self.padding {
            p.padding = StylePreset::spacing_from_name(s).ok_or_else(|| TemplateError {
                code: "UNKNOWN_STYLE",
                message: format!("unknown style.padding '{s}'"),
                fix: format_did_you_mean(suggest_closest(s, SPACING_NAMES.iter().copied())),
            })?;
        }
        if let Some(s) = &self.gap {
            p.gap = StylePreset::spacing_from_name(s).ok_or_else(|| TemplateError {
                code: "UNKNOWN_STYLE",
                message: format!("unknown style.gap '{s}'"),
                fix: format_did_you_mean(suggest_closest(s, SPACING_NAMES.iter().copied())),
            })?;
        }
        if let Some(s) = &self.align {
            p.align = StylePreset::align_from_name(s).ok_or_else(|| TemplateError {
                code: "UNKNOWN_STYLE",
                message: format!("unknown style.align '{s}'"),
                fix: format_did_you_mean(suggest_closest(s, ALIGN_NAMES.iter().copied())),
            })?;
        }
        Ok(p)
    }
}

/// Nested declarative AST for `FirstParty` (`X3RS`) screens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ScreenNode {
    Column {
        #[serde(default)]
        style: StyleSpec,
        #[serde(default)]
        children: Vec<ScreenNode>,
    },
    Row {
        #[serde(default)]
        style: StyleSpec,
        #[serde(default)]
        children: Vec<ScreenNode>,
    },
    Card {
        #[serde(default)]
        style: StyleSpec,
        #[serde(default)]
        children: Vec<ScreenNode>,
    },
    Text {
        #[serde(default)]
        slot: Option<String>,
        #[serde(default)]
        style: StyleSpec,
        text: String,
    },
    Kpi {
        #[serde(default)]
        slot: Option<String>,
        #[serde(default)]
        style: StyleSpec,
        label: String,
        value: String,
    },
    Button {
        #[serde(default)]
        slot: Option<String>,
        #[serde(default)]
        style: StyleSpec,
        label: String,
        action: String,
    },
    Island {
        component: String,
        slot: String,
        #[serde(default)]
        fallback: Option<Box<ScreenNode>>,
        #[serde(default)]
        children: Vec<ScreenNode>,
    },
    DeferredSlot {
        slot: String,
        #[serde(default)]
        style: StyleSpec,
        fallback: String,
    },
}

/// Scoped ergonomic Rust builder for child subtrees inside `ScreenTemplate`.
pub struct NodeScope<'a> {
    children: &'a mut Vec<ScreenNode>,
}

impl NodeScope<'_> {
    pub fn push(&mut self, node: ScreenNode) {
        self.children.push(node);
    }

    pub fn column(&mut self, style: impl Into<StyleSpec>, build: impl FnOnce(&mut NodeScope<'_>)) {
        let mut kids = Vec::new();
        build(&mut NodeScope {
            children: &mut kids,
        });
        self.children.push(ScreenNode::Column {
            style: style.into(),
            children: kids,
        });
    }

    pub fn row(&mut self, style: impl Into<StyleSpec>, build: impl FnOnce(&mut NodeScope<'_>)) {
        let mut kids = Vec::new();
        build(&mut NodeScope {
            children: &mut kids,
        });
        self.children.push(ScreenNode::Row {
            style: style.into(),
            children: kids,
        });
    }

    pub fn card(&mut self, style: impl Into<StyleSpec>, build: impl FnOnce(&mut NodeScope<'_>)) {
        let mut kids = Vec::new();
        build(&mut NodeScope {
            children: &mut kids,
        });
        self.children.push(ScreenNode::Card {
            style: style.into(),
            children: kids,
        });
    }

    pub fn text(&mut self, style: impl Into<StyleSpec>, text: impl Into<String>) {
        self.children.push(ScreenNode::Text {
            slot: None,
            style: style.into(),
            text: text.into(),
        });
    }

    pub fn slot_text(
        &mut self,
        slot_name: impl Into<String>,
        style: impl Into<StyleSpec>,
        default: impl Into<String>,
    ) {
        self.children.push(ScreenNode::Text {
            slot: Some(slot_name.into()),
            style: style.into(),
            text: default.into(),
        });
    }

    pub fn slot_kpi(
        &mut self,
        slot_name: impl Into<String>,
        style: impl Into<StyleSpec>,
        label: impl Into<String>,
        default: impl Into<String>,
    ) {
        self.children.push(ScreenNode::Kpi {
            slot: Some(slot_name.into()),
            style: style.into(),
            label: label.into(),
            value: default.into(),
        });
    }

    pub fn button(
        &mut self,
        style: impl Into<StyleSpec>,
        label: impl Into<String>,
        action_name: impl Into<String>,
    ) {
        self.children.push(ScreenNode::Button {
            slot: None,
            style: style.into(),
            label: label.into(),
            action: action_name.into(),
        });
    }

    pub fn slot_button(
        &mut self,
        slot_name: impl Into<String>,
        style: impl Into<StyleSpec>,
        label: impl Into<String>,
        action_name: impl Into<String>,
    ) {
        self.children.push(ScreenNode::Button {
            slot: Some(slot_name.into()),
            style: style.into(),
            label: label.into(),
            action: action_name.into(),
        });
    }

    /// Mount a Client `ComponentDef` island. `fallback_opt` lowers as a single sibling node
    /// referenced by `IslandRef.fallback_node`, while `build` populates children inside the island.
    pub fn island(
        &mut self,
        component_id: impl Into<String>,
        slot_name: impl Into<String>,
        fallback_opt: Option<ScreenNode>,
        build: impl FnOnce(&mut NodeScope<'_>),
    ) {
        let mut kids = Vec::new();
        build(&mut NodeScope {
            children: &mut kids,
        });
        self.children.push(ScreenNode::Island {
            component: component_id.into(),
            slot: slot_name.into(),
            fallback: fallback_opt.map(Box::new),
            children: kids,
        });
    }

    pub fn deferred_slot(
        &mut self,
        slot_name: impl Into<String>,
        style: impl Into<StyleSpec>,
        fallback_text: impl Into<String>,
    ) {
        self.children.push(ScreenNode::DeferredSlot {
            slot: slot_name.into(),
            style: style.into(),
            fallback: fallback_text.into(),
        });
    }
}

/// Top-level declarative `FirstParty` (`X3RS`) screen template.
#[derive(Clone, Debug)]
pub struct ScreenTemplate {
    pub screen_id: String,
    pub title: String,
    pub envelope_digest: u64,
    roots: Vec<ScreenNode>,
}

impl ScreenTemplate {
    pub fn new(
        screen_id: impl Into<String>,
        title: impl Into<String>,
        envelope_digest: u64,
    ) -> Self {
        Self {
            screen_id: screen_id.into(),
            title: title.into(),
            envelope_digest,
            roots: Vec::new(),
        }
    }

    pub fn from_root(
        screen_id: impl Into<String>,
        title: impl Into<String>,
        envelope_digest: u64,
        root: ScreenNode,
    ) -> Self {
        Self {
            screen_id: screen_id.into(),
            title: title.into(),
            envelope_digest,
            roots: vec![root],
        }
    }

    pub fn column(
        &mut self,
        style: impl Into<StyleSpec>,
        build: impl FnOnce(&mut NodeScope<'_>),
    ) -> &mut Self {
        let mut scope = NodeScope {
            children: &mut self.roots,
        };
        scope.column(style, build);
        self
    }

    pub fn row(
        &mut self,
        style: impl Into<StyleSpec>,
        build: impl FnOnce(&mut NodeScope<'_>),
    ) -> &mut Self {
        let mut scope = NodeScope {
            children: &mut self.roots,
        };
        scope.row(style, build);
        self
    }

    pub fn card(
        &mut self,
        style: impl Into<StyleSpec>,
        build: impl FnOnce(&mut NodeScope<'_>),
    ) -> &mut Self {
        let mut scope = NodeScope {
            children: &mut self.roots,
        };
        scope.card(style, build);
        self
    }

    /// Lower the nested tree once in deterministic pre-order into sealed `X3RS` frames,
    /// compact `SPT1` style presets, and `NamedSlotMap`.
    pub fn compile(&self, version: u32) -> Result<CompiledScreen, TemplateError> {
        let mut nodes = Vec::new();
        let mut presets = StylePresetTable::new();
        let mut slots = NamedSlotMap::new();
        let mut initial_values = BTreeMap::new();

        for root in &self.roots {
            lower_node(
                root,
                u16::MAX,
                0,
                self.envelope_digest,
                &mut nodes,
                &mut presets,
                &mut slots,
                &mut initial_values,
            )?;
        }

        let style_ir = presets.encode();
        let map_wire_err = |e: WireError| TemplateError {
            code: "WIRE_LIMIT",
            message: format!("screen '{}' exceeded wire limits: {e:?}", self.screen_id),
            fix: Some(
                "reduce node count, string length, or style presets within wire ceilings".into(),
            ),
        };
        let provisional = try_encode_frame(
            Profile::FirstParty,
            &Frame::Skeleton {
                skeleton_id: 0,
                version,
                cells: Vec::new(),
                tables: Vec::new(),
                calcs: Vec::new(),
                series: Vec::new(),
                nodes: nodes.clone(),
                style_ir: style_ir.clone(),
            },
        )
        .map_err(map_wire_err)?;
        let skeleton_id = compute_skeleton_id(&provisional);
        let init_bytes = try_encode_frame(
            Profile::FirstParty,
            &Frame::Init {
                id: self.screen_id.clone(),
                title: self.title.clone(),
                envelope_digest: self.envelope_digest,
            },
        )
        .map_err(map_wire_err)?;
        let skeleton_bytes = try_encode_frame(
            Profile::FirstParty,
            &Frame::Skeleton {
                skeleton_id,
                version,
                cells: Vec::new(),
                tables: Vec::new(),
                calcs: Vec::new(),
                series: Vec::new(),
                nodes: nodes.clone(),
                style_ir,
            },
        )
        .map_err(map_wire_err)?;
        let done_bytes = try_encode_frame(Profile::FirstParty, &Frame::Done { skeleton_id })
            .map_err(map_wire_err)?;
        // Self-validate emitted skeleton bytes through the canonical X3RS decoder so
        // `ScreenTemplate::compile` never returns bytes a client would refuse (`LLP 1222.002` D2).
        let mut decode_budget = exact_engine_wire::DecodeBudget::first_party_remote().track();
        exact_sdui_wire::decode_x3rs(&skeleton_bytes, &mut decode_budget).map_err(map_wire_err)?;
        let stream_bytes = encode_stream([
            init_bytes.as_slice(),
            skeleton_bytes.as_slice(),
            done_bytes.as_slice(),
        ]);

        Ok(CompiledScreen {
            screen_id: self.screen_id.clone(),
            title: self.title.clone(),
            envelope_digest: self.envelope_digest,
            skeleton_id,
            version,
            init_bytes,
            skeleton_bytes,
            done_bytes,
            stream_bytes,
            nodes,
            slots,
            initial_values,
        })
    }
}

fn intern_style(spec: &StyleSpec, presets: &mut StylePresetTable) -> Result<u16, TemplateError> {
    let preset = spec.to_preset()?;
    presets.intern(preset).map_err(|e| match e {
        WireError::BudgetExceeded => TemplateError {
            code: "BUDGET_EXCEEDED",
            message: "exceeded 64 distinct SPT1 style presets".into(),
            fix: Some("reuse existing style presets across nodes".into()),
        },
        _ => TemplateError {
            code: "UNKNOWN_STYLE",
            message: format!("invalid SPT1 style preset: {e:?}"),
            fix: None,
        },
    })
}

fn register_slot(
    slots: &mut NamedSlotMap,
    name: &str,
    idx: u16,
    initial: ScalarValue,
    initial_values: &mut BTreeMap<u16, ScalarValue>,
) -> Result<(), TemplateError> {
    if slots.contains_key(name) {
        return Err(TemplateError {
            code: "DUPLICATE_SLOT",
            message: format!("duplicate named slot '{name}' in ScreenTemplate"),
            fix: Some("give every patchable slot a unique name".into()),
        });
    }
    slots.insert(name.to_owned(), idx);
    initial_values.insert(idx, initial);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn lower_node(
    node: &ScreenNode,
    parent: u16,
    depth: usize,
    envelope_digest: u64,
    nodes: &mut Vec<WireNode>,
    presets: &mut StylePresetTable,
    slots: &mut NamedSlotMap,
    initial_values: &mut BTreeMap<u16, ScalarValue>,
) -> Result<u16, TemplateError> {
    if depth > MAX_DEPTH_FIRST_PARTY {
        return Err(TemplateError {
            code: "DEPTH_EXCEEDED",
            message: format!(
                "ScreenTemplate nesting depth {depth} exceeds MAX_DEPTH_FIRST_PARTY ({MAX_DEPTH_FIRST_PARTY})"
            ),
            fix: Some(format!("keep tree nesting <= {MAX_DEPTH_FIRST_PARTY} levels")),
        });
    }
    match node {
        ScreenNode::Column { style, children } => {
            let style_rule = intern_style(style, presets)?;
            let idx = push_wire(
                nodes,
                parent,
                NodeKind::Column,
                style_rule,
                Vec::new(),
                NodeAction::None,
            )?;
            for child in children {
                lower_node(
                    child,
                    idx,
                    depth + 1,
                    envelope_digest,
                    nodes,
                    presets,
                    slots,
                    initial_values,
                )?;
            }
            Ok(idx)
        }
        ScreenNode::Row { style, children } => {
            let style_rule = intern_style(style, presets)?;
            let idx = push_wire(
                nodes,
                parent,
                NodeKind::Row,
                style_rule,
                Vec::new(),
                NodeAction::None,
            )?;
            for child in children {
                lower_node(
                    child,
                    idx,
                    depth + 1,
                    envelope_digest,
                    nodes,
                    presets,
                    slots,
                    initial_values,
                )?;
            }
            Ok(idx)
        }
        ScreenNode::Card { style, children } => {
            let style_rule = intern_style(style, presets)?;
            let idx = push_wire(
                nodes,
                parent,
                NodeKind::Card,
                style_rule,
                Vec::new(),
                NodeAction::None,
            )?;
            for child in children {
                lower_node(
                    child,
                    idx,
                    depth + 1,
                    envelope_digest,
                    nodes,
                    presets,
                    slots,
                    initial_values,
                )?;
            }
            Ok(idx)
        }
        ScreenNode::Text { slot, style, text } => {
            let style_rule = intern_style(style, presets)?;
            let idx = push_wire(
                nodes,
                parent,
                NodeKind::Text,
                style_rule,
                vec![NodeAttr::TextSink {
                    sink: 0,
                    expr: FormulaExpr::Lit(ScalarValue::Str(text.clone())),
                }],
                NodeAction::None,
            )?;
            if let Some(name) = slot {
                register_slot(
                    slots,
                    name,
                    idx,
                    ScalarValue::Str(text.clone()),
                    initial_values,
                )?;
            }
            Ok(idx)
        }
        ScreenNode::Kpi {
            slot,
            style,
            label,
            value,
        } => {
            let style_rule = intern_style(style, presets)?;
            let idx = push_wire(
                nodes,
                parent,
                NodeKind::Kpi,
                style_rule,
                vec![
                    NodeAttr::TextSink {
                        sink: 1,
                        expr: FormulaExpr::Lit(ScalarValue::Str(label.clone())),
                    },
                    NodeAttr::TextSink {
                        sink: 0,
                        expr: FormulaExpr::Lit(ScalarValue::Str(value.clone())),
                    },
                ],
                NodeAction::None,
            )?;
            if let Some(name) = slot {
                register_slot(
                    slots,
                    name,
                    idx,
                    ScalarValue::Str(value.clone()),
                    initial_values,
                )?;
            }
            Ok(idx)
        }
        ScreenNode::Button {
            slot,
            style,
            label,
            action,
        } => {
            let style_rule = intern_style(style, presets)?;
            let idx = push_wire(
                nodes,
                parent,
                NodeKind::Button,
                style_rule,
                vec![NodeAttr::TextSink {
                    sink: 1,
                    expr: FormulaExpr::Lit(ScalarValue::Str(label.clone())),
                }],
                NodeAction::ServerAction {
                    action_name: action.clone(),
                    envelope_digest,
                },
            )?;
            if let Some(name) = slot {
                register_slot(
                    slots,
                    name,
                    idx,
                    ScalarValue::Str(label.clone()),
                    initial_values,
                )?;
            }
            Ok(idx)
        }
        ScreenNode::Island {
            component,
            slot,
            fallback,
            children,
        } => {
            let fallback_idx = match fallback {
                Some(fb) => Some(lower_node(
                    fb,
                    parent,
                    depth + 1,
                    envelope_digest,
                    nodes,
                    presets,
                    slots,
                    initial_values,
                )?),
                None => None,
            };
            let idx = push_wire(
                nodes,
                parent,
                NodeKind::ComponentIsland,
                0,
                vec![NodeAttr::IslandRef {
                    component_id: component.clone(),
                    slot_name: slot.clone(),
                    fallback_node: fallback_idx,
                }],
                NodeAction::None,
            )?;
            for child in children {
                lower_node(
                    child,
                    idx,
                    depth + 1,
                    envelope_digest,
                    nodes,
                    presets,
                    slots,
                    initial_values,
                )?;
            }
            Ok(idx)
        }
        ScreenNode::DeferredSlot {
            slot,
            style,
            fallback,
        } => {
            let style_rule = intern_style(style, presets)?;
            let idx = push_wire(
                nodes,
                parent,
                NodeKind::DeferredSlot,
                style_rule,
                vec![
                    NodeAttr::TextSink {
                        sink: 4,
                        expr: FormulaExpr::Lit(ScalarValue::Str(slot.clone())),
                    },
                    NodeAttr::TextSink {
                        sink: 0,
                        expr: FormulaExpr::Lit(ScalarValue::Str(fallback.clone())),
                    },
                ],
                NodeAction::None,
            )?;
            register_slot(
                slots,
                slot,
                idx,
                ScalarValue::Str(fallback.clone()),
                initial_values,
            )?;
            Ok(idx)
        }
    }
}

fn push_wire(
    nodes: &mut Vec<WireNode>,
    parent: u16,
    kind: NodeKind,
    style_rule: u16,
    attrs: Vec<NodeAttr>,
    action: NodeAction,
) -> Result<u16, TemplateError> {
    if nodes.len() >= MAX_FIRST_PARTY_NODES {
        return Err(TemplateError {
            code: "BUDGET_EXCEEDED",
            message: format!(
                "ScreenTemplate node count exceeds MAX_FIRST_PARTY_NODES ({MAX_FIRST_PARTY_NODES})"
            ),
            fix: Some(format!("keep at most {MAX_FIRST_PARTY_NODES} nodes")),
        });
    }
    let idx = nodes.len() as u16;
    nodes.push(WireNode {
        parent,
        kind,
        template_id: 0,
        style_rule,
        attrs,
        action,
    });
    Ok(idx)
}

/// Sealed, fingerprinted `X3RS` screen compiled once from a `ScreenTemplate`.
#[derive(Clone, Debug)]
pub struct CompiledScreen {
    pub screen_id: String,
    pub title: String,
    pub envelope_digest: u64,
    pub skeleton_id: u64,
    pub version: u32,
    pub init_bytes: Vec<u8>,
    pub skeleton_bytes: Vec<u8>,
    pub done_bytes: Vec<u8>,
    pub stream_bytes: Vec<u8>,
    pub nodes: Vec<WireNode>,
    pub slots: NamedSlotMap,
    initial_values: BTreeMap<u16, ScalarValue>,
}

impl CompiledScreen {
    /// Emit Rust string constants for every named slot so server handlers catch typos at compile time.
    pub fn generate_rust_slot_constants(&self) -> String {
        let mut out = String::from("// Generated slot constants from ScreenTemplate.\n");
        let mut used_idents = BTreeSet::new();
        for name in self.slots.keys() {
            let base: String = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_uppercase()
                    } else {
                        '_'
                    }
                })
                .collect();
            let ident = if used_idents.insert(base.clone()) {
                base
            } else {
                let mut suffix = 2usize;
                loop {
                    let candidate = format!("{base}_{suffix}");
                    if used_idents.insert(candidate.clone()) {
                        break candidate;
                    }
                    suffix += 1;
                }
            };
            out.push_str(&format!("pub const SLOT_{ident}: &str = {name:?};\n"));
        }
        out
    }

    /// Encode a length-prefixed `[u32_le len][frame]` binary stream: `[Init, Skeleton, deltas..., Done]`.
    pub fn encode_stream_with_deltas(&self, deltas: &[Vec<u8>]) -> Vec<u8> {
        let mut frames: Vec<&[u8]> = Vec::with_capacity(3 + deltas.len());
        frames.push(self.init_bytes.as_slice());
        frames.push(self.skeleton_bytes.as_slice());
        for d in deltas {
            frames.push(d.as_slice());
        }
        frames.push(self.done_bytes.as_slice());
        encode_stream(frames)
    }

    /// Encode a length-prefixed `[u32_le len][frame]` binary stream: `[Init, Skeleton, SlotDelta?, Done]`.
    pub fn encode_stream_with_delta(&self, delta_bytes: Option<&[u8]>) -> Vec<u8> {
        match delta_bytes {
            Some(delta) => encode_stream([
                self.init_bytes.as_slice(),
                self.skeleton_bytes.as_slice(),
                delta,
                self.done_bytes.as_slice(),
            ]),
            None => self.stream_bytes.clone(),
        }
    }

    /// Encode a delta-only length-prefixed stream `[Init, SlotDelta, Done]` when the client
    /// already holds `self.skeleton_id` (`X-Exact-Skeleton-Id`).
    pub fn encode_delta_stream(&self, delta_bytes: &[u8]) -> Vec<u8> {
        encode_stream([
            self.init_bytes.as_slice(),
            delta_bytes,
            self.done_bytes.as_slice(),
        ])
    }
}

/// Server-side session tracking live slot values for one `CompiledScreen` and emitting
/// minimal `Frame::SlotDelta` frames only when values actually change (`P1`).
#[derive(Clone, Debug)]
pub struct ScreenSession {
    compiled: CompiledScreen,
    last_values: BTreeMap<u16, ScalarValue>,
    seq: u64,
}

impl ScreenSession {
    pub fn new(compiled: CompiledScreen) -> Self {
        let last_values = compiled.initial_values.clone();
        Self {
            compiled,
            last_values,
            seq: 0,
        }
    }

    pub fn compiled(&self) -> &CompiledScreen {
        &self.compiled
    }

    pub fn skeleton_id(&self) -> u64 {
        self.compiled.skeleton_id
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Diff `updates` against current slot values with pre-commit wire validation (`P1`, `P13`).
    pub fn diff(
        &mut self,
        updates: &[(&str, ScalarValue)],
    ) -> Result<Option<Vec<u8>>, TemplateError> {
        let mut coalesced: BTreeMap<u16, ScalarValue> = BTreeMap::new();
        for (name, val) in updates {
            let Some(&slot_idx) = self.compiled.slots.get(*name) else {
                let suggestion =
                    suggest_closest(name, self.compiled.slots.keys().map(String::as_str));
                return Err(TemplateError {
                    code: "UNKNOWN_SLOT",
                    message: format!(
                        "unknown slot '{name}' on screen '{}'",
                        self.compiled.screen_id
                    ),
                    fix: format_did_you_mean(suggestion),
                });
            };
            if let ScalarValue::Str(s) = val {
                if s.len() > MAX_STRING_BYTES {
                    return Err(TemplateError {
                        code: "STRING_TOO_LONG",
                        message: format!(
                            "slot '{name}' value length {} exceeds MAX_STRING_BYTES ({MAX_STRING_BYTES})",
                            s.len()
                        ),
                        fix: Some(format!("truncate UTF-8 value to <= {MAX_STRING_BYTES} bytes")),
                    });
                }
            }
            coalesced.insert(slot_idx, val.clone());
        }

        let mut patches = Vec::new();
        for (slot_idx, val) in coalesced {
            if self.last_values.get(&slot_idx) != Some(&val) {
                patches.push((slot_idx, val));
            }
        }
        if patches.is_empty() {
            return Ok(None);
        }
        if patches.len() > MAX_SLOT_DELTA_PATCHES {
            return Err(TemplateError {
                code: "TOO_MANY_PATCHES",
                message: format!(
                    "update touches {} distinct slots, exceeding MAX_SLOT_DELTA_PATCHES ({MAX_SLOT_DELTA_PATCHES})",
                    patches.len()
                ),
                fix: Some(format!(
                    "split updates into batches of at most {MAX_SLOT_DELTA_PATCHES} distinct slots"
                )),
            });
        }
        let Some(next_seq) = self.seq.checked_add(1) else {
            return Err(TemplateError {
                code: "SEQ_OVERFLOW",
                message: "screen session sequence reached u64::MAX".into(),
                fix: Some("mint a fresh ScreenSession / channel epoch".into()),
            });
        };
        let bytes = try_encode_frame(
            Profile::FirstParty,
            &Frame::SlotDelta {
                skeleton_id: self.compiled.skeleton_id,
                seq: next_seq,
                patches: patches.clone(),
            },
        )
        .map_err(|e| TemplateError {
            code: "WIRE_LIMIT",
            message: format!("SlotDelta failed checked wire encoding: {e:?}"),
            fix: Some("ensure all slot patches obey wire byte and patch ceilings".into()),
        })?;
        for (slot_idx, val) in patches {
            self.last_values.insert(slot_idx, val);
        }
        self.seq = next_seq;
        Ok(Some(bytes))
    }

    /// Emit deterministic checkpoint `SlotDelta` frames representing every slot whose current
    /// value differs from the compiled skeleton's initial literal (`LLP 1222.001` D2).
    pub fn checkpoint_deltas(&self) -> Result<Vec<Vec<u8>>, TemplateError> {
        let mut diffs: Vec<(u16, ScalarValue)> = Vec::new();
        for (&slot_idx, val) in &self.last_values {
            if self.compiled.initial_values.get(&slot_idx) != Some(val) {
                diffs.push((slot_idx, val.clone()));
            }
        }
        if diffs.is_empty() {
            if self.seq == 0 {
                return Ok(Vec::new());
            }
            let empty = try_encode_frame(
                Profile::FirstParty,
                &Frame::SlotDelta {
                    skeleton_id: self.compiled.skeleton_id,
                    seq: self.seq,
                    patches: Vec::new(),
                },
            )
            .map_err(|e| TemplateError {
                code: "WIRE_LIMIT",
                message: format!("checkpoint frame failed encoding: {e:?}"),
                fix: None,
            })?;
            return Ok(vec![empty]);
        }
        let chunks: Vec<&[(u16, ScalarValue)]> = diffs.chunks(MAX_SLOT_DELTA_PATCHES).collect();
        let k = chunks.len() as u64;
        let base_seq = self.seq.saturating_sub(k).saturating_add(1);
        let mut out = Vec::with_capacity(chunks.len());
        for (idx, chunk) in chunks.into_iter().enumerate() {
            let chunk_seq = base_seq.saturating_add(idx as u64).min(self.seq);
            let bytes = try_encode_frame(
                Profile::FirstParty,
                &Frame::SlotDelta {
                    skeleton_id: self.compiled.skeleton_id,
                    seq: chunk_seq,
                    patches: chunk.to_vec(),
                },
            )
            .map_err(|e| TemplateError {
                code: "WIRE_LIMIT",
                message: format!("checkpoint chunk failed encoding: {e:?}"),
                fix: None,
            })?;
            out.push(bytes);
        }
        Ok(out)
    }
}
