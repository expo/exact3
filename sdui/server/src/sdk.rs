//! Typed Rust + generated TypeScript Server SDK for `FirstParty` (`X3RS`) screens
//! (`LLP 1210.000` D1, D4.1, S4).
//!
//! Keeps `.contract` pure (zero `server component` syntax or server I/O); server handlers
//! compose screens from `.contract` `ComponentDef` signatures, Forma tokens, and Server Actions,
//! negotiating capabilities via `envelope_digest` (`Accept-Exact-Envelope`).

use crate::template::NamedSlotMap;
use exact_kernel::NodeType;
use exact_plan::pic::{build_imports_index, DefSlices};
use exact_plan::{ImportKind, Plan, TypeKind, TypesId};
use exact_sdui_wire::{
    compute_skeleton_id, try_encode_frame, FormulaExpr, Frame, NodeAction, NodeAttr, NodeKind,
    Profile, ScalarValue, WireError, WireNode, ALIGN_NAMES, EMPHASIS_NAMES, SPACING_NAMES,
    SURFACE_NAMES, TONE_NAMES,
};
use std::collections::{BTreeMap, BTreeSet};

/// Capability header token required when an SDUI screen mounts nested PIC component frames
/// (`LLP 1227.003` D4.2, `LLP 1228.002` S3).
pub const CAPABILITY_COMPONENT_FRAMES: &str = "COMPONENT_FRAMES";

/// Parsed client capabilities negotiated alongside `Accept-Exact-Envelope`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClientCapabilities {
    pub component_frames: bool,
}

impl ClientCapabilities {
    /// Parse a comma- or whitespace-separated client capability header.
    pub fn from_header(header: &str) -> Self {
        let component_frames = header
            .split(|c: char| c == ',' || c.is_ascii_whitespace())
            .any(|tok| tok == CAPABILITY_COMPONENT_FRAMES);
        Self { component_frames }
    }
}

/// Signature of a pre-compiled `.contract` Client `ComponentDef` island.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentSignature {
    pub name: String,
    pub props: Vec<(String, String)>,
    pub slots: Vec<String>,
    pub schema_hash: u64,
}

/// Client capability manifest hashed into `envelope_digest` (`LLP 1210.000` D1.4, `LLP 1219.000` D3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnvelopeManifest {
    pub linked_primitives: Vec<String>,
    pub forma_tokens: Vec<String>,
    pub components: Vec<ComponentSignature>,
    pub server_actions: Vec<String>,
    pub server_action_params: BTreeMap<String, Vec<(String, String)>>,
}

impl EnvelopeManifest {
    /// Derive a deterministic `EnvelopeManifest` directly from a compiled `.contract` `Plan` (`P15`).
    pub fn from_plan(plan: &Plan) -> Self {
        let mut prim_set = BTreeSet::new();
        for node in plan.nodes.iter() {
            if let Some(nt) = NodeType::from_wire(node.node_type) {
                prim_set.insert(nt.name().to_ascii_lowercase());
            }
        }
        let linked_primitives: Vec<String> = prim_set.into_iter().collect();

        let mut token_set = BTreeSet::new();
        for entry in plan.theme.iter() {
            let name = plan.str(entry.name);
            if !name.is_empty() {
                token_set.insert(name.to_owned());
            }
        }
        let forma_tokens: Vec<String> = token_set.into_iter().collect();

        let mut components = Vec::new();
        let mut action_set = BTreeSet::new();
        let mut server_action_params = BTreeMap::new();

        if !plan.pic_defs.is_empty() {
            let all_imports = build_imports_index(plan).ok();
            for exp in &plan.sdui_exports {
                let def_id = exp.def.0;
                let Some(def_row) = plan.pic_defs.get(def_id as usize) else {
                    continue;
                };
                if !def_row.exported {
                    continue;
                }
                let name = plan.str(exp.name).to_owned();
                let slices = DefSlices::of(plan, def_id);
                let imports = all_imports.as_ref().and_then(|v| v.get(def_id as usize));
                let mut props = Vec::new();
                for (pi, name_id) in exp.prop_names.iter().enumerate() {
                    let pname = plan
                        .str(plan.sdui_export_names[name_id.0 as usize].name)
                        .to_owned();
                    let pty = slices
                        .and_then(|s| {
                            let idx = s.derives.0 + pi;
                            (idx < s.derives.1).then(|| plan.derives[idx].ty.0)
                        })
                        .and_then(|local_ty| {
                            imports.and_then(|im| im.resolve(plan, ImportKind::Type, local_ty))
                        })
                        .map(|gty| plan_type_name(plan, TypesId(gty)))
                        .unwrap_or_else(|| "unknown".into());
                    props.push((pname, pty));
                }
                let mut slots = Vec::new();
                if let Some(s) = slices {
                    for outlet in &plan.slot_outlets[DefSlices::range(s.slot_outlets)] {
                        slots.push(format!("slot_{}", outlet.outlet_ordinal));
                    }
                }
                for act_id in exp.action_names.iter() {
                    let aname = plan.str(plan.sdui_export_names[act_id.0 as usize].name);
                    if !aname.is_empty() {
                        action_set.insert(aname.to_owned());
                    }
                }
                let closure =
                    exact_plan::digests::closure_sha256(plan, def_id).unwrap_or([0xffu8; 32]);
                let mut hash_buf = Vec::new();
                hash_buf.extend_from_slice(b"PIC_COMP:");
                hash_buf.extend_from_slice(name.as_bytes());
                hash_buf.push(0);
                hash_buf.extend_from_slice(&closure);
                for (pn, pt) in &props {
                    hash_buf.extend_from_slice(pn.as_bytes());
                    hash_buf.push(b':');
                    hash_buf.extend_from_slice(pt.as_bytes());
                    hash_buf.push(b';');
                }
                for sl in &slots {
                    hash_buf.extend_from_slice(b"S:");
                    hash_buf.extend_from_slice(sl.as_bytes());
                    hash_buf.push(0);
                }
                let schema_hash = compute_skeleton_id(&hash_buf);
                components.push(ComponentSignature {
                    name,
                    props,
                    slots,
                    schema_hash,
                });
            }
        } else {
            for def in plan.component_defs.iter() {
                let name = plan.str(def.name).to_owned();
                let mut props = Vec::new();
                for prop_id in def.props.iter() {
                    let drv = plan.derive(prop_id);
                    let pname = plan.str(drv.name).to_owned();
                    let pty = plan_type_name(plan, drv.ty);
                    props.push((pname, pty));
                }
                let mut hash_buf = Vec::new();
                hash_buf.extend_from_slice(b"COMP:");
                hash_buf.extend_from_slice(name.as_bytes());
                hash_buf.push(0);
                for (pn, pt) in &props {
                    hash_buf.extend_from_slice(pn.as_bytes());
                    hash_buf.push(b':');
                    hash_buf.extend_from_slice(pt.as_bytes());
                    hash_buf.push(b';');
                }
                let schema_hash = compute_skeleton_id(&hash_buf);
                components.push(ComponentSignature {
                    name,
                    props,
                    slots: Vec::new(),
                    schema_hash,
                });
            }
        }
        components.sort_by(|a, b| a.name.cmp(&b.name));

        let root_actions = DefSlices::of(plan, 0)
            .map(|s| DefSlices::range(s.actions))
            .unwrap_or(0..plan.actions.len());
        for action in &plan.actions[root_actions] {
            let name = plan.str(action.name).to_owned();
            if name.is_empty() {
                continue;
            }
            action_set.insert(name.clone());
            let mut params = Vec::new();
            for param_id in action.params.iter() {
                let param = plan.param(param_id);
                params.push((
                    plan.str(param.name).to_owned(),
                    plan_type_name(plan, param.ty),
                ));
            }
            if !params.is_empty() {
                server_action_params.insert(name, params);
            }
        }
        let server_actions: Vec<String> = action_set.into_iter().collect();

        Self {
            linked_primitives,
            forma_tokens,
            components,
            server_actions,
            server_action_params,
        }
    }

    /// Deterministic 64-bit capability envelope digest sent via `Accept-Exact-Envelope`.
    pub fn envelope_digest(&self) -> u64 {
        let mut buf = Vec::new();
        for p in &self.linked_primitives {
            buf.extend_from_slice(b"P:");
            buf.extend_from_slice(p.as_bytes());
            buf.push(0);
        }
        for t in &self.forma_tokens {
            buf.extend_from_slice(b"T:");
            buf.extend_from_slice(t.as_bytes());
            buf.push(0);
        }
        for c in &self.components {
            buf.extend_from_slice(b"C:");
            buf.extend_from_slice(c.name.as_bytes());
            buf.extend_from_slice(&c.schema_hash.to_le_bytes());
            for (pn, pt) in &c.props {
                buf.extend_from_slice(pn.as_bytes());
                buf.push(b':');
                buf.extend_from_slice(pt.as_bytes());
                buf.push(b';');
            }
            for s in &c.slots {
                buf.extend_from_slice(b"S:");
                buf.extend_from_slice(s.as_bytes());
                buf.push(0);
            }
        }
        for a in &self.server_actions {
            buf.extend_from_slice(b"A:");
            buf.extend_from_slice(a.as_bytes());
            buf.push(0);
        }
        for (a, params) in &self.server_action_params {
            buf.extend_from_slice(b"AP:");
            buf.extend_from_slice(a.as_bytes());
            buf.push(b':');
            for (pn, pt) in params {
                buf.extend_from_slice(pn.as_bytes());
                buf.push(b'=');
                buf.extend_from_slice(pt.as_bytes());
                buf.push(b';');
            }
            buf.push(0);
        }
        compute_skeleton_id(&buf)
    }

    /// Generate typed TypeScript constructors referencing `.contract` islands, Forma tokens,
    /// `SPT1` `StylePreset`, and typed Server Actions (`P15`).
    pub fn generate_typescript_sdk(&self) -> String {
        self.generate_typescript_sdk_with_slots(None)
    }

    /// Generate typed TypeScript SDK definitions optionally including a compiled screen's
    /// `SlotName` union (`LLP 1219.000` D3).
    pub fn generate_typescript_sdk_with_slots(&self, slots: Option<&NamedSlotMap>) -> String {
        let digest = self.envelope_digest();
        let mut out = String::new();
        out.push_str("// Generated by exact-sdui-server from .contract EnvelopeManifest.\n");
        out.push_str(&format!("export const ENVELOPE_DIGEST = {digest}n;\n"));
        if !self.forma_tokens.is_empty() {
            let union = self
                .forma_tokens
                .iter()
                .map(|t| format!("\"{t}\""))
                .collect::<Vec<_>>()
                .join(" | ");
            out.push_str(&format!("export type FormaToken = {union};\n"));
        }
        let ts_union = |names: &[&str]| {
            names
                .iter()
                .map(|n| format!("\"{n}\""))
                .collect::<Vec<_>>()
                .join(" | ")
        };
        out.push_str(&format!(
            "export interface StylePreset {{ surface?: {}; tone?: {}; emphasis?: {}; padding?: {}; gap?: {}; align?: {}; }}\n",
            ts_union(SURFACE_NAMES),
            ts_union(TONE_NAMES),
            ts_union(EMPHASIS_NAMES),
            ts_union(SPACING_NAMES),
            ts_union(SPACING_NAMES),
            ts_union(ALIGN_NAMES),
        ));
        if !self.server_actions.is_empty() {
            let union = self
                .server_actions
                .iter()
                .map(|a| format!("\"{a}\""))
                .collect::<Vec<_>>()
                .join(" | ");
            out.push_str(&format!("export type ServerActionName = {union};\n"));
            out.push_str("export interface ActionPayloads {\n");
            for action in &self.server_actions {
                if let Some(params) = self.server_action_params.get(action) {
                    let fields = params
                        .iter()
                        .map(|(k, ty)| format!("{k}: {}", map_ts_type(ty)))
                        .collect::<Vec<_>>()
                        .join("; ");
                    out.push_str(&format!("  \"{action}\": {{ {fields} }};\n"));
                } else {
                    out.push_str(&format!("  \"{action}\": Record<string, never>;\n"));
                }
            }
            out.push_str("}\n");
        }
        if let Some(slot_map) = slots {
            if !slot_map.is_empty() {
                let union = slot_map
                    .keys()
                    .map(|k| format!("\"{k}\""))
                    .collect::<Vec<_>>()
                    .join(" | ");
                out.push_str(&format!("export type SlotName = {union};\n"));
            }
        }
        for c in &self.components {
            let fields = c
                .props
                .iter()
                .map(|(k, ty)| format!("{k}: {}", map_ts_type(ty)))
                .collect::<Vec<_>>()
                .join("; ");
            let slot_field = if c.slots.is_empty() {
                String::new()
            } else {
                let s_union = c
                    .slots
                    .iter()
                    .map(|s| format!("\"{s}\""))
                    .collect::<Vec<_>>()
                    .join(" | ");
                format!("; slot?: {s_union}")
            };
            out.push_str(&format!(
                "export interface {}Props {{ {}{} }}\n",
                c.name, fields, slot_field
            ));
            out.push_str(&format!(
                "export function island{}(props: {}Props, fallbackId?: number) {{\n  return {{ kind: \"ComponentIsland\" as const, componentId: \"{}\", schemaHash: {}n, props, fallbackId }};\n}}\n",
                c.name, c.name, c.name, c.schema_hash
            ));
        }
        out
    }
}

fn plan_type_name(plan: &Plan, ty: TypesId) -> String {
    let row = plan.type_(ty);
    match row.kind {
        TypeKind::Number | TypeKind::Float => "number".into(),
        TypeKind::Int => "int".into(),
        TypeKind::Bool => "bool".into(),
        TypeKind::String => "string".into(),
        TypeKind::Unit => "unit".into(),
        TypeKind::Option => row
            .elem
            .map(|e| format!("option<{}>", plan_type_name(plan, e)))
            .unwrap_or_else(|| "option".into()),
        TypeKind::List => row
            .elem
            .map(|e| format!("list<{}>", plan_type_name(plan, e)))
            .unwrap_or_else(|| "list".into()),
        TypeKind::Record => {
            let name = plan.str(row.name);
            if name.is_empty() {
                "record".into()
            } else {
                name.to_owned()
            }
        }
    }
}

fn map_ts_type(ty: &str) -> &'static str {
    match ty {
        "number" | "i64" | "f64" | "u32" => "number",
        "bool" | "boolean" => "boolean",
        _ => "string",
    }
}

/// Enforce `LLP 1193` D2 / `LLP 1210.000` D1.1 transport security on `FirstParty` URLs:
/// HTTPS/WSS only in production; literal loopback HTTP/WS allowed strictly in dev/test.
pub fn validate_first_party_url(url: &str, allow_dev_loopback: bool) -> Result<(), &'static str> {
    if url.starts_with("https://") || url.starts_with("wss://") {
        let rest = url.split_once("://").map(|(_, r)| r).unwrap_or("");
        if rest.is_empty() || rest.starts_with('/') {
            return Err("missing host");
        }
        return Ok(());
    }
    if allow_dev_loopback
        && (url.starts_with("http://127.0.0.1")
            || url.starts_with("http://[::1]")
            || url.starts_with("http://localhost")
            || url.starts_with("ws://127.0.0.1")
            || url.starts_with("ws://[::1]")
            || url.starts_with("ws://localhost"))
    {
        return Ok(());
    }
    Err("FirstParty X3RS requires https:// or wss:// in production")
}

/// Typed Rust builder for composing `FirstParty` (`X3RS`) screens with Client Islands,
/// deferred async slots, and Server Actions.
pub struct ScreenBuilder {
    pub screen_id: String,
    pub title: String,
    pub envelope_digest: u64,
    pub nodes: Vec<WireNode>,
    pub deferred_slots: Vec<(String, u16)>,
}

impl ScreenBuilder {
    pub fn new(
        screen_id: impl Into<String>,
        title: impl Into<String>,
        envelope_digest: u64,
    ) -> Self {
        Self {
            screen_id: screen_id.into(),
            title: title.into(),
            envelope_digest,
            nodes: Vec::new(),
            deferred_slots: Vec::new(),
        }
    }

    pub fn column(&mut self, parent: u16) -> u16 {
        self.push_node(parent, NodeKind::Column, Vec::new(), NodeAction::None)
    }

    pub fn row(&mut self, parent: u16) -> u16 {
        self.push_node(parent, NodeKind::Row, Vec::new(), NodeAction::None)
    }

    pub fn text(&mut self, parent: u16, content: impl Into<String>) -> u16 {
        self.push_node(
            parent,
            NodeKind::Text,
            vec![NodeAttr::TextSink {
                sink: 0,
                expr: FormulaExpr::Lit(ScalarValue::Str(content.into())),
            }],
            NodeAction::None,
        )
    }

    pub fn button_server_action(
        &mut self,
        parent: u16,
        label: impl Into<String>,
        action_name: impl Into<String>,
    ) -> u16 {
        self.push_node(
            parent,
            NodeKind::Button,
            vec![NodeAttr::TextSink {
                sink: 1,
                expr: FormulaExpr::Lit(ScalarValue::Str(label.into())),
            }],
            NodeAction::ServerAction {
                action_name: action_name.into(),
                envelope_digest: self.envelope_digest,
            },
        )
    }

    /// Mount a pre-compiled `.contract` Client `ComponentDef` island with an optional
    /// primitive `fallback_node` subtree for older installed client binaries.
    pub fn island(
        &mut self,
        parent: u16,
        component_id: impl Into<String>,
        slot_name: impl Into<String>,
        fallback_node: Option<u16>,
    ) -> u16 {
        self.push_node(
            parent,
            NodeKind::ComponentIsland,
            vec![NodeAttr::IslandRef {
                component_id: component_id.into(),
                slot_name: slot_name.into(),
                fallback_node,
            }],
            NodeAction::None,
        )
    }

    /// Declare a deferred async slot whose resolved content streams out-of-band.
    pub fn deferred_slot(
        &mut self,
        parent: u16,
        slot_id: impl Into<String>,
        fallback_text: impl Into<String>,
    ) -> u16 {
        let slot_id = slot_id.into();
        let idx = self.push_node(
            parent,
            NodeKind::DeferredSlot,
            vec![
                NodeAttr::TextSink {
                    sink: 4,
                    expr: FormulaExpr::Lit(ScalarValue::Str(slot_id.clone())),
                },
                NodeAttr::TextSink {
                    sink: 0,
                    expr: FormulaExpr::Lit(ScalarValue::Str(fallback_text.into())),
                },
            ],
            NodeAction::None,
        );
        self.deferred_slots.push((slot_id, idx));
        idx
    }

    fn push_node(
        &mut self,
        parent: u16,
        kind: NodeKind,
        attrs: Vec<NodeAttr>,
        action: NodeAction,
    ) -> u16 {
        let idx = self.nodes.len() as u16;
        self.nodes.push(WireNode {
            parent,
            kind,
            template_id: 0,
            style_rule: 0,
            attrs,
            action,
        });
        idx
    }

    /// Fallibly encode the `X3RS` `Init` handshake frame carrying `envelope_digest`.
    pub fn try_encode_init(&self) -> Result<Vec<u8>, WireError> {
        try_encode_frame(
            Profile::FirstParty,
            &Frame::Init {
                id: self.screen_id.clone(),
                title: self.title.clone(),
                envelope_digest: self.envelope_digest,
            },
        )
    }

    /// Encode the `X3RS` `Init` handshake frame carrying `envelope_digest`.
    pub fn encode_init(&self) -> Vec<u8> {
        self.try_encode_init()
            .expect("ScreenBuilder Init frame exceeds wire limits")
    }

    /// Fallibly seal and encode the `X3RS` `Skeleton` frame (`FirstParty` profile magic).
    pub fn try_encode_skeleton(&self, version: u32) -> Result<(u64, Vec<u8>), WireError> {
        let provisional = try_encode_frame(
            Profile::FirstParty,
            &Frame::Skeleton {
                skeleton_id: 0,
                version,
                cells: Vec::new(),
                tables: Vec::new(),
                calcs: Vec::new(),
                series: Vec::new(),
                nodes: self.nodes.clone(),
                style_ir: Vec::new(),
            },
        )?;
        let skeleton_id = compute_skeleton_id(&provisional);
        let bytes = try_encode_frame(
            Profile::FirstParty,
            &Frame::Skeleton {
                skeleton_id,
                version,
                cells: Vec::new(),
                tables: Vec::new(),
                calcs: Vec::new(),
                series: Vec::new(),
                nodes: self.nodes.clone(),
                style_ir: Vec::new(),
            },
        )?;
        let mut budget = exact_engine_wire::DecodeBudget::first_party_remote().track();
        exact_sdui_wire::decode_x3rs(&bytes, &mut budget)?;
        Ok((skeleton_id, bytes))
    }

    /// Seal and encode the `X3RS` `Skeleton` frame (`FirstParty` profile magic).
    pub fn encode_skeleton(&self, version: u32) -> (u64, Vec<u8>) {
        self.try_encode_skeleton(version)
            .expect("ScreenBuilder Skeleton frame exceeds wire limits")
    }

    /// Fallibly encode a sparse tens-of-bytes `X3RS` `SlotDelta` update (`actor_v2` `seq`).
    pub fn try_encode_slot_delta(
        skeleton_id: u64,
        seq: u64,
        patches: Vec<(u16, ScalarValue)>,
    ) -> Result<Vec<u8>, WireError> {
        try_encode_frame(
            Profile::FirstParty,
            &Frame::SlotDelta {
                skeleton_id,
                seq,
                patches,
            },
        )
    }

    /// Encode a sparse tens-of-bytes `X3RS` `SlotDelta` update (`actor_v2` `seq`).
    pub fn encode_slot_delta(
        skeleton_id: u64,
        seq: u64,
        patches: Vec<(u16, ScalarValue)>,
    ) -> Vec<u8> {
        Self::try_encode_slot_delta(skeleton_id, seq, patches)
            .expect("ScreenBuilder SlotDelta frame exceeds wire limits")
    }
}
