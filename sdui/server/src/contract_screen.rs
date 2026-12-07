//! Direct `.contract` `Plan` -> `ScreenTemplate` + `NamedSlotMap` + `EnvelopeManifest` lowering
//! (`LLP 1220.000` D3, `P15`).
//!
//! Compiles a pure `.contract` view hierarchy directly into a fingerprinted `FirstParty` (`X3RS`)
//! [`CompiledScreen`], [`NamedSlotMap`], and [`EnvelopeManifest`] without adding server-side I/O
//! syntax to `.contract`.

use crate::sdk::EnvelopeManifest;
use crate::template::{
    CompiledScreen, ScreenNode, ScreenSession, ScreenTemplate, StyleSpec, TemplateError,
};
use exact_kernel::{NodeType, PropId, StyleId};
use exact_plan::{BindingKind, Code, DerivesId, NodesId, Opcode, Plan, SlotsId, StrId};
use std::collections::{BTreeMap, BTreeSet};

/// Compiled `.contract`-derived `X3RS` server screen bundle (`LLP 1220.000` D3).
#[derive(Clone, Debug)]
pub struct ContractScreenBundle {
    pub screen: CompiledScreen,
    pub manifest: EnvelopeManifest,
}

impl ContractScreenBundle {
    /// Start a sparse auto-diffing [`ScreenSession`] bound to this compiled screen.
    pub fn session(&self) -> ScreenSession {
        ScreenSession::new(self.screen.clone())
    }

    /// Generate Rust `pub const SLOT_*: &str` constants for every named slot.
    pub fn rust_slot_constants(&self) -> String {
        self.screen.generate_rust_slot_constants()
    }

    /// Generate a typed TypeScript SDK including `ENVELOPE_DIGEST`, `SlotName`, `StylePreset`,
    /// `ServerActionName`, and Client Island constructors.
    pub fn typescript_sdk(&self) -> String {
        self.manifest
            .generate_typescript_sdk_with_slots(Some(&self.screen.slots))
    }
}

/// Lower a compiled `.contract` [`Plan`] directly into a `FirstParty` (`X3RS`)
/// [`ContractScreenBundle`] carrying `(CompiledScreen, NamedSlotMap, EnvelopeManifest)`.
pub fn compile_plan_to_screen(
    plan: &Plan,
    screen_id: impl Into<String>,
    title: impl Into<String>,
    version: u32,
) -> Result<ContractScreenBundle, TemplateError> {
    let manifest = EnvelopeManifest::from_plan(plan);
    let digest = manifest.envelope_digest();

    // Arms belonging to `ComponentDef` declarations are Client Islands, not top-level view nodes.
    let comp_arms: BTreeSet<u32> = plan.component_defs.iter().map(|d| d.arm.0).collect();

    // Index non-component-def nodes and component_uses by parent node index (`None` = root).
    // Refuse conditional view arms cleanly instead of flattening simultaneous branches (`LLP 1222.002` D2).
    let mut child_nodes: BTreeMap<Option<u32>, Vec<(u32, ChildRef)>> = BTreeMap::new();
    for (idx, node) in plan.nodes.iter().enumerate() {
        if let Some(arm) = node.arm {
            if comp_arms.contains(&arm.0) {
                continue;
            }
            return Err(TemplateError {
                code: "UNSUPPORTED_CONDITIONAL_ARM",
                message: format!(
                    "node #{idx} belongs to conditional arm #{}, which cannot be lowered losslessly into a static X3RS skeleton",
                    arm.0
                ),
                fix: Some("extract conditional state into a named server slot or Client ComponentDef island".into()),
            });
        }
        if NodeType::from_wire(node.node_type) == Some(NodeType::Head) {
            continue;
        }
        let parent_key = node.parent.map(|p| p.0);
        child_nodes
            .entry(parent_key)
            .or_default()
            .push((node.order, ChildRef::Node(idx as u32)));
    }
    for (use_idx, cu) in plan.component_uses.iter().enumerate() {
        if let Some(arm) = cu.arm {
            if comp_arms.contains(&arm.0) {
                continue;
            }
            return Err(TemplateError {
                code: "UNSUPPORTED_CONDITIONAL_ARM",
                message: format!(
                    "component use #{use_idx} belongs to conditional arm #{}, which cannot be lowered losslessly into a static X3RS skeleton",
                    arm.0
                ),
                fix: Some("move conditional rendering inside the Client ComponentDef island".into()),
            });
        }
        let parent_key = cu.parent.map(|p| p.0);
        child_nodes
            .entry(parent_key)
            .or_default()
            .push((cu.order, ChildRef::ComponentUse(use_idx)));
    }
    for kids in child_nodes.values_mut() {
        kids.sort_by_key(|(order, _)| *order);
    }

    let mut used_slots = BTreeSet::new();
    let mut ctx = LowerCtx {
        plan,
        child_nodes: &child_nodes,
        used_slots: &mut used_slots,
    };

    let root_entries = child_nodes.get(&None).cloned().unwrap_or_default();
    let mut roots = Vec::new();
    for (_, entry) in root_entries {
        if let Some(n) = lower_entry(&mut ctx, entry)? {
            roots.push(n);
        }
    }

    let root_node = match roots.len() {
        0 => {
            return Err(TemplateError {
                code: "EMPTY_PLAN",
                message: "compiled .contract plan produced zero visible view nodes".into(),
                fix: Some("declare at least one view element in the root component".into()),
            });
        }
        1 => roots.into_iter().next().unwrap(),
        _ => ScreenNode::Column {
            style: StyleSpec::default(),
            children: roots,
        },
    };

    let tpl = ScreenTemplate::from_root(screen_id, title, digest, root_node);
    let screen = tpl.compile(version)?;
    Ok(ContractScreenBundle { screen, manifest })
}

#[derive(Clone, Copy)]
enum ChildRef {
    Node(u32),
    ComponentUse(usize),
}

struct LowerCtx<'a> {
    plan: &'a Plan,
    child_nodes: &'a BTreeMap<Option<u32>, Vec<(u32, ChildRef)>>,
    used_slots: &'a mut BTreeSet<String>,
}

impl LowerCtx<'_> {
    fn claim_slot(&mut self, base: String) -> String {
        let clean: String = base
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let base = if clean.is_empty() {
            "slot".to_owned()
        } else {
            clean
        };
        if self.used_slots.insert(base.clone()) {
            return base;
        }
        for n in 2usize.. {
            let cand = format!("{base}_{n}");
            if self.used_slots.insert(cand.clone()) {
                return cand;
            }
        }
        unreachable!()
    }
}

fn lower_entry(
    ctx: &mut LowerCtx<'_>,
    entry: ChildRef,
) -> Result<Option<ScreenNode>, TemplateError> {
    match entry {
        ChildRef::ComponentUse(use_idx) => {
            let Some(cu) = ctx.plan.component_uses.iter().nth(use_idx) else {
                return Ok(None);
            };
            let def = ctx.plan.component_def(cu.def);
            let comp_name = ctx.plan.str(def.name).to_owned();
            if !cu.args.is_empty() {
                return Err(TemplateError {
                    code: "UNSUPPORTED_COMPONENT_ARGS",
                    message: format!(
                        "component island '{comp_name}' call passes {} argument(s), which X3RS island refs cannot carry without dropping props",
                        cu.args.len
                    ),
                    fix: Some(format!(
                        "declare zero-argument Client Island '{comp_name}' or pass dynamic values through named X3RS child slots"
                    )),
                });
            }
            let slot_name = ctx.claim_slot(format!("{}_slot", comp_name.to_ascii_lowercase()));
            Ok(Some(ScreenNode::Island {
                component: comp_name,
                slot: slot_name,
                fallback: None,
                children: Vec::new(),
            }))
        }
        ChildRef::Node(node_idx) => lower_node(ctx, node_idx),
    }
}

fn lower_node(ctx: &mut LowerCtx<'_>, node_idx: u32) -> Result<Option<ScreenNode>, TemplateError> {
    let node = ctx.plan.node(NodesId(node_idx));
    let ntype = NodeType::from_wire(node.node_type).unwrap_or(NodeType::View);
    let semantic = prop_str_literal(ctx.plan, node_idx, PropId::SemanticTag);
    let explicit_slot = prop_str_literal(ctx.plan, node_idx, PropId::TestId)
        .or_else(|| prop_str_literal(ctx.plan, node_idx, PropId::Id));
    let style = extract_style_spec(ctx.plan, node_idx);

    // Check for semantic Client Island or DeferredSlot markers first.
    if semantic.as_deref() == Some("component-island") {
        let comp = explicit_slot
            .clone()
            .unwrap_or_else(|| format!("Island_{node_idx}"));
        let slot = ctx.claim_slot(format!("{comp}_slot"));
        let children = lower_children(ctx, node_idx)?;
        return Ok(Some(ScreenNode::Island {
            component: comp,
            slot,
            fallback: None,
            children,
        }));
    }
    if semantic.as_deref() == Some("deferred-slot") {
        let slot = ctx.claim_slot(explicit_slot.unwrap_or_else(|| format!("deferred_{node_idx}")));
        let fallback = prop_str_literal(ctx.plan, node_idx, PropId::Text)
            .unwrap_or_else(|| "Loading...".into());
        return Ok(Some(ScreenNode::DeferredSlot {
            slot,
            style,
            fallback,
        }));
    }

    // Check if node is a button (Pressable/Control or declares a handler invoking an Action).
    let action_name = single_handler_action(ctx.plan, node_idx)?;
    if matches!(ntype, NodeType::Pressable | NodeType::Control)
        || (action_name.is_some() && !matches!(ntype, NodeType::Text))
    {
        let Some(resolved_action) = action_name else {
            return Err(TemplateError {
                code: "MISSING_BUTTON_ACTION",
                message: format!(
                    "interactive node #{node_idx} has no declared action handler and cannot be lowered without synthesizing a fake action name"
                ),
                fix: Some("bind on-press to a declared Contract action".into()),
            });
        };
        let label = prop_str_literal(ctx.plan, node_idx, PropId::Text)
            .or_else(|| prop_str_literal(ctx.plan, node_idx, PropId::AccessibilityLabel))
            .or_else(|| first_child_text_literal(ctx.plan, ctx.child_nodes, node_idx))
            .unwrap_or_else(|| resolved_action.clone());
        let slot = explicit_slot.map(|s| ctx.claim_slot(s));
        return Ok(Some(ScreenNode::Button {
            slot,
            style,
            label,
            action: resolved_action,
        }));
    }

    if ntype == NodeType::Text {
        let (text, dynamic_hint) = eval_text_prop(ctx.plan, node_idx)?;
        let slot = match (explicit_slot, dynamic_hint) {
            (Some(s), _) => Some(ctx.claim_slot(s)),
            (None, Some(hint)) => Some(ctx.claim_slot(hint)),
            (None, None) => None,
        };
        if semantic.as_deref() == Some("kpi") {
            let label = prop_str_literal(ctx.plan, node_idx, PropId::AccessibilityLabel)
                .unwrap_or_else(|| slot.clone().unwrap_or_else(|| "Metric".into()));
            return Ok(Some(ScreenNode::Kpi {
                slot,
                style,
                label,
                value: text,
            }));
        }
        return Ok(Some(ScreenNode::Text { slot, style, text }));
    }

    // Container primitive: Card vs Row vs Column.
    let children = lower_children(ctx, node_idx)?;
    if semantic.as_deref() == Some("card") {
        return Ok(Some(ScreenNode::Card { style, children }));
    }
    if is_horizontal_container(ctx.plan, node_idx) {
        return Ok(Some(ScreenNode::Row { style, children }));
    }
    Ok(Some(ScreenNode::Column { style, children }))
}

fn lower_children(
    ctx: &mut LowerCtx<'_>,
    parent_idx: u32,
) -> Result<Vec<ScreenNode>, TemplateError> {
    let entries = ctx
        .child_nodes
        .get(&Some(parent_idx))
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::with_capacity(entries.len());
    for (_, entry) in entries {
        if let Some(child) = lower_entry(ctx, entry)? {
            out.push(child);
        }
    }
    Ok(out)
}

fn single_handler_action(plan: &Plan, node_idx: u32) -> Result<Option<String>, TemplateError> {
    let node = plan.node(NodesId(node_idx));
    let mut found: Option<String> = None;
    for hid in node.handlers.iter() {
        let h = plan.handler(hid);
        let name = plan.str(plan.action(h.action).name);
        if name.is_empty() {
            continue;
        }
        if let Some(prev) = &found {
            if prev != name {
                return Err(TemplateError {
                    code: "UNSUPPORTED_MULTI_HANDLER",
                    message: format!(
                        "node #{node_idx} declares multiple distinct action handlers ('{prev}' and '{name}') which cannot be lowered losslessly to a single X3RS ServerAction"
                    ),
                    fix: Some("bind a single action handler per interactive element".into()),
                });
            }
        } else {
            found = Some(name.to_owned());
        }
    }
    Ok(found)
}

fn first_child_text_literal(
    plan: &Plan,
    child_nodes: &BTreeMap<Option<u32>, Vec<(u32, ChildRef)>>,
    parent_idx: u32,
) -> Option<String> {
    let entries = child_nodes.get(&Some(parent_idx))?;
    for (_, entry) in entries {
        if let ChildRef::Node(cid) = *entry {
            if let Some(s) = prop_str_literal(plan, cid, PropId::Text) {
                return Some(s);
            }
        }
    }
    None
}

fn prop_binding_code(plan: &Plan, node_idx: u32, prop: PropId) -> Option<Code> {
    let node = plan.node(NodesId(node_idx));
    node.bindings
        .iter()
        .map(|id| plan.binding(id))
        .find(|b| b.kind == BindingKind::Prop && b.id == prop as u16)
        .map(|b| b.expr)
}

fn prop_str_literal(plan: &Plan, node_idx: u32, prop: PropId) -> Option<String> {
    let code = prop_binding_code(plan, node_idx, prop)?;
    decode_literal_string(plan, code)
}

fn eval_text_prop(plan: &Plan, node_idx: u32) -> Result<(String, Option<String>), TemplateError> {
    let Some(code) = prop_binding_code(plan, node_idx, PropId::Text) else {
        return Ok((String::new(), None));
    };
    if let Some(lit) = decode_literal_string(plan, code) {
        return Ok((lit, None));
    }
    if let Some(slot_name) = decode_single_dynamic_symbol(plan, code) {
        return Ok((format!("{{{slot_name}}}"), Some(slot_name)));
    }
    Err(TemplateError {
        code: "UNSUPPORTED_TEXT_EXPR",
        message: format!(
            "text node #{node_idx} uses a compound expression that cannot be lowered losslessly to a single literal or named X3RS slot"
        ),
        fix: Some("bind text to a string literal or a single state/derive slot".into()),
    })
}

fn decode_literal_string(plan: &Plan, code: Code) -> Option<String> {
    let bytes = plan.code(code);
    if bytes.len() == 6 && bytes[0] == Opcode::Str as u8 && bytes[5] == Opcode::Return as u8 {
        let idx = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        return Some(plan.str(StrId(idx)).to_owned());
    }
    None
}

fn decode_single_dynamic_symbol(plan: &Plan, code: Code) -> Option<String> {
    let bytes = plan.code(code);
    if bytes.len() == 6 && bytes[5] == Opcode::Return as u8 {
        let idx = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        if bytes[0] == Opcode::LoadSlot as u8 {
            let name = plan.str(plan.slot(SlotsId(idx)).name);
            return (!name.is_empty()).then(|| name.to_owned());
        }
        if bytes[0] == Opcode::LoadDerive as u8 {
            let name = plan.str(plan.derive(DerivesId(idx)).name);
            return (!name.is_empty()).then(|| name.to_owned());
        }
    }
    None
}

fn is_horizontal_container(plan: &Plan, node_idx: u32) -> bool {
    let node = plan.node(NodesId(node_idx));
    for bid in node.bindings.iter() {
        let b = plan.binding(bid);
        if b.kind == BindingKind::Style && b.id == StyleId::FlexDirection as u16 {
            if let Some(s) = decode_literal_string(plan, b.expr) {
                return s.eq_ignore_ascii_case("row") || s.eq_ignore_ascii_case("row-reverse");
            }
        }
    }
    false
}

fn extract_style_spec(plan: &Plan, node_idx: u32) -> StyleSpec {
    let node = plan.node(NodesId(node_idx));
    let mut spec = StyleSpec::default();
    for bid in node.bindings.iter() {
        let b = plan.binding(bid);
        if b.kind != BindingKind::Style {
            continue;
        }
        let lit_str = decode_literal_string(plan, b.expr);
        let lit_num = decode_literal_number(plan, b.expr);
        if b.id == StyleId::RowGap as u16 || b.id == StyleId::ColumnGap as u16 {
            if let Some(px) = lit_num {
                spec.gap = Some(spacing_token(px).to_owned());
            }
        } else if b.id == StyleId::PaddingTop as u16 {
            if let Some(px) = lit_num {
                spec.padding = Some(spacing_token(px).to_owned());
            }
        } else if b.id == StyleId::FontSize as u16 {
            if let Some(px) = lit_num {
                if px >= 20.0 {
                    spec.emphasis = Some("title".into());
                } else if px <= 12.0 {
                    spec.emphasis = Some("caption".into());
                }
            }
        } else if b.id == StyleId::FontWeight as u16 {
            if lit_num.is_some_and(|w| w >= 600.0)
                || lit_str
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case("bold"))
            {
                if spec.emphasis.is_none() {
                    spec.emphasis = Some("strong".into());
                }
            }
        } else if b.id == StyleId::BackgroundColor as u16 {
            if lit_str.is_some() {
                spec.surface = Some("card".into());
            }
        }
    }
    spec
}

fn decode_literal_number(plan: &Plan, code: Code) -> Option<f64> {
    let bytes = plan.code(code);
    if bytes.len() == 10 && bytes[0] == Opcode::Number as u8 && bytes[9] == Opcode::Return as u8 {
        return Some(f64::from_le_bytes(bytes[1..9].try_into().ok()?));
    }
    None
}

fn spacing_token(px: f64) -> &'static str {
    if px <= 0.0 {
        "none"
    } else if px <= 4.0 {
        "xs"
    } else if px <= 8.0 {
        "sm"
    } else if px <= 12.0 {
        "md"
    } else if px <= 16.0 {
        "lg"
    } else {
        "xl"
    }
}
