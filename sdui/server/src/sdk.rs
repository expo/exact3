//! Typed Rust + generated TypeScript Server SDK for `FirstParty` (`X3RS`) screens
//! (`LLP 1210.000` D1, D4.1, S4).
//!
//! Keeps `.contract` pure (zero `server component` syntax or server I/O); server handlers
//! compose screens from `.contract` `ComponentDef` signatures, Forma tokens, and Server Actions,
//! negotiating capabilities via `envelope_digest` (`Accept-Exact-Envelope`).

use crate::template::NamedSlotMap;
use exact_plan::{Plan, TypeKind, TypesId};
use exact_schema::NodeType;
use exact_sdui_wire::{
    compute_skeleton_id, try_encode_frame, FormulaExpr, Frame, NodeAction, NodeAttr, NodeKind,
    Profile, ScalarValue, WireError, WireNode, ALIGN_NAMES, EMPHASIS_NAMES, SPACING_NAMES,
    SURFACE_NAMES, TONE_NAMES,
};
use std::collections::{BTreeMap, BTreeSet};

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

        let mut components = Vec::with_capacity(plan.component_defs.len());
        for def in plan.component_defs.iter() {
            let name = plan.str(def.name).to_owned();
            let prefix = format!("{name}::");
            let mut props = Vec::new();
            for prop_id in def.props.iter() {
                let drv = plan.derive(prop_id);
                let raw_name = plan.str(drv.name);
                let pname = raw_name
                    .strip_prefix(&prefix)
                    .unwrap_or(raw_name)
                    .to_owned();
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
        components.sort_by(|a, b| a.name.cmp(&b.name));

        let mut action_set = BTreeSet::new();
        let mut server_action_params = BTreeMap::new();
        for action in plan.actions.iter() {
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
        let quote_ts = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
        if !self.forma_tokens.is_empty() {
            let union = self
                .forma_tokens
                .iter()
                .map(|t| quote_ts(t))
                .collect::<Vec<_>>()
                .join(" | ");
            out.push_str(&format!("export type FormaToken = {union};\n"));
        }
        let ts_union = |names: &[&str]| {
            names
                .iter()
                .map(|n| quote_ts(n))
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
                .map(|a| quote_ts(a))
                .collect::<Vec<_>>()
                .join(" | ");
            out.push_str(&format!("export type ServerActionName = {union};\n"));
            out.push_str("export interface ActionPayloads {\n");
            for action in &self.server_actions {
                let action_lit = quote_ts(action);
                if let Some(params) = self.server_action_params.get(action) {
                    let fields = params
                        .iter()
                        .map(|(k, ty)| format!("{}: {}", ts_prop_key(k), map_ts_type(ty)))
                        .collect::<Vec<_>>()
                        .join("; ");
                    out.push_str(&format!("  {action_lit}: {{ {fields} }};\n"));
                } else {
                    out.push_str(&format!("  {action_lit}: Record<string, never>;\n"));
                }
            }
            out.push_str("}\n");
        }
        if let Some(slot_map) = slots {
            if !slot_map.is_empty() {
                let union = slot_map
                    .keys()
                    .map(|k| quote_ts(k))
                    .collect::<Vec<_>>()
                    .join(" | ");
                out.push_str(&format!("export type SlotName = {union};\n"));
            }
        }
        let mut used_comp_idents = BTreeSet::new();
        for c in &self.components {
            let comp_ident = unique_ts_ident(&c.name, &mut used_comp_idents);
            let comp_lit = quote_ts(&c.name);
            let fields = c
                .props
                .iter()
                .map(|(k, ty)| format!("{}: {}", ts_prop_key(k), map_ts_type(ty)))
                .collect::<Vec<_>>()
                .join("; ");
            let slot_field = if c.slots.is_empty() {
                String::new()
            } else {
                let s_union = c
                    .slots
                    .iter()
                    .map(|s| quote_ts(s))
                    .collect::<Vec<_>>()
                    .join(" | ");
                format!("; slot?: {s_union}")
            };
            out.push_str(&format!(
                "export interface {comp_ident}Props {{ {fields}{slot_field} }}\n",
            ));
            out.push_str(&format!(
                "export function island{comp_ident}(props: {comp_ident}Props, fallbackId?: number) {{\n  return {{ kind: \"ComponentIsland\" as const, componentId: {comp_lit}, schemaHash: {}n, props, fallbackId }};\n}}\n",
                c.schema_hash
            ));
        }
        out
    }
}

fn plan_type_name(plan: &Plan, ty: TypesId) -> String {
    let row = plan.type_(ty);
    match row.kind {
        TypeKind::Number => "number".into(),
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

fn is_ts_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn ts_prop_key(name: &str) -> String {
    if is_ts_ident(name) {
        name.to_owned()
    } else {
        serde_json::to_string(name).unwrap_or_else(|_| "\"\"".into())
    }
}

fn unique_ts_ident(raw: &str, used: &mut BTreeSet<String>) -> String {
    let mut base: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if base.is_empty() || base.as_bytes()[0].is_ascii_digit() {
        base.insert(0, '_');
    }
    if used.insert(base.clone()) {
        return base;
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base}_{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn map_ts_type(ty: &str) -> &'static str {
    match ty {
        "number" | "i64" | "f64" | "u32" => "number",
        "bool" | "boolean" => "boolean",
        _ => "string",
    }
}

fn parse_authority_host(authority: &str) -> Option<&str> {
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        let (ip, rest) = after_open.split_once(']')?;
        if ip.is_empty() {
            return None;
        }
        if !rest.is_empty() {
            let port = rest.strip_prefix(':')?;
            if port.is_empty() || port.parse::<u16>().is_err() {
                return None;
            }
        }
        return Some(&authority[..ip.len() + 2]);
    }
    if authority.contains('[') || authority.contains(']') {
        return None;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if host.is_empty() {
        return None;
    }
    if let Some(p) = port {
        if p.is_empty() || p.parse::<u16>().is_err() {
            return None;
        }
    }
    Some(host)
}

fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Some(v6) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return v6
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(|ip| ip.is_loopback());
    }
    host.parse::<std::net::Ipv4Addr>()
        .is_ok_and(|ip| ip.is_loopback())
}

/// Enforce `LLP 1193` D2 / `LLP 1210.000` D1.1 transport security on `FirstParty` URLs:
/// HTTPS/WSS only in production; exact loopback HTTP/WS allowed strictly in dev/test.
pub fn validate_first_party_url(url: &str, allow_dev_loopback: bool) -> Result<(), &'static str> {
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) || url.contains('\\') {
        return Err("invalid URL characters");
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err("FirstParty X3RS requires https:// or wss:// in production");
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let Some(host) = parse_authority_host(authority) else {
        return Err("invalid or missing host");
    };
    match scheme {
        "https" | "wss" => Ok(()),
        "http" | "ws" if allow_dev_loopback && is_loopback_host(host) => Ok(()),
        _ => Err("FirstParty X3RS requires https:// or wss:// in production"),
    }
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
