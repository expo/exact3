//! Compile-time plan equivalence, OTA compatibility, and hot-edit classification
//! (`LLP 1217.000` D6, `LLP 1172.014`).
//!
//! - [`check_same_plan`]: proves that a refactor produces byte-identical [`Plan`] output.
//! - [`check_ota_compatibility`]: proves that persisted slots, routes, and exposed tools stay
//!   compatible across OTA update and rollback (`--against`).
//! - [`classify_hot_edit`]: computes the minimal restart class (`NoOp`, `StyleOnly`,
//!   `ViewReconcile`, `ActionReload`, or `FullSessionRestart`) and affected symbol names.

use exact_plan::bytes::Reader;
use exact_plan::{BindingKind, Code, Opcode, Operand, Plan, StrId, TypeKind, TypesId};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Machine-readable receipt produced by [`check_same_plan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SamePlanReceipt {
    /// True iff the canonical encoded plan bytes match bit-for-bit.
    pub same_plan: bool,
    /// SHA-256 hex digest of the baseline plan.
    pub before_sha256: String,
    /// SHA-256 hex digest of the candidate plan.
    pub after_sha256: String,
    /// Encoded byte length of the baseline plan.
    pub before_bytes: usize,
    /// Encoded byte length of the candidate plan.
    pub after_bytes: usize,
    /// Table-level differences when `same_plan` is false.
    pub differences: Vec<String>,
}

impl SamePlanReceipt {
    /// Serialize this receipt as JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "same_plan": self.same_plan,
            "before_sha256": self.before_sha256,
            "after_sha256": self.after_sha256,
            "before_bytes": self.before_bytes,
            "after_bytes": self.after_bytes,
            "differences": self.differences,
        })
    }
}

/// One breaking change detected across an OTA update or rollback boundary (`LLP 1172.014`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtaBreakingChange {
    /// Surface category (`"persisted-slot"`, `"route"`, or `"tool"`).
    pub category: &'static str,
    /// Symbol or route pattern affected.
    pub symbol: String,
    /// Explanation of why the change breaks OTA or rollback compatibility.
    pub detail: String,
}

impl OtaBreakingChange {
    /// Serialize this breaking change as JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "category": self.category,
            "symbol": self.symbol,
            "detail": self.detail,
        })
    }
}

/// Compatibility report returned by [`check_ota_compatibility`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtaReport {
    /// True iff zero breaking changes were detected across OTA + rollback.
    pub compatible: bool,
    /// SHA-256 hex digest of the shipped plan.
    pub shipped_sha256: String,
    /// SHA-256 hex digest of the candidate plan.
    pub candidate_sha256: String,
    /// Breaking changes that must be resolved before shipping an OTA update.
    pub breaking_changes: Vec<OtaBreakingChange>,
}

impl OtaReport {
    /// Serialize this report as JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "compatible": self.compatible,
            "shipped_sha256": self.shipped_sha256,
            "candidate_sha256": self.candidate_sha256,
            "breaking_changes": self.breaking_changes.iter().map(OtaBreakingChange::to_json).collect::<Vec<_>>(),
        })
    }
}

/// Minimal restart classification for a hot edit (`LLP 1217.000` D6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotEditClass {
    /// Byte-identical plan (comments/formatting/equivalent syntax refactor).
    NoOp,
    /// Only style bindings changed; apply without rebuilding view nodes or restarting state.
    StyleOnly,
    /// Only view nodes/bindings changed; reconcile tree while carrying all state live.
    ViewReconcile,
    /// Actions, handlers, or derives changed while state/effect schema stayed stable.
    ActionReload,
    /// State slot schema, persistence, routes, resources, or mutations changed.
    FullSessionRestart,
}

impl HotEditClass {
    /// Stable wire string for CLI envelopes.
    pub fn as_str(self) -> &'static str {
        match self {
            HotEditClass::NoOp => "no-op",
            HotEditClass::StyleOnly => "style-only",
            HotEditClass::ViewReconcile => "view-reconcile",
            HotEditClass::ActionReload => "action-reload",
            HotEditClass::FullSessionRestart => "full-session-restart",
        }
    }

    /// Whether this edit class can be applied without restarting the live session.
    pub fn zero_restart(self) -> bool {
        !matches!(self, HotEditClass::FullSessionRestart)
    }
}

/// Machine-readable receipt returned by [`classify_hot_edit`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotEditReceipt {
    /// Minimal restart class required for the edit.
    pub class: HotEditClass,
    /// True when the edit preserves the running session without restart.
    pub zero_restart: bool,
    /// SHA-256 hex digest of the baseline plan.
    pub before_sha256: String,
    /// SHA-256 hex digest of the candidate plan.
    pub after_sha256: String,
    /// Exact symbol names responsible for the classification.
    pub affected_symbols: Vec<String>,
}

impl HotEditReceipt {
    /// Serialize this receipt as JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "class": self.class.as_str(),
            "zero_restart": self.zero_restart,
            "before_sha256": self.before_sha256,
            "after_sha256": self.after_sha256,
            "affected_symbols": self.affected_symbols,
        })
    }
}

/// Load a [`Plan`] from either a compiled binary plan file or a `.contract` source file.
pub fn load_plan_or_contract(path: &Path) -> Result<Plan, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    if path.extension().and_then(|e| e.to_str()) == Some("contract") {
        return crate::compile_path(path).map_err(|e| e.to_string());
    }
    if let Ok(plan) = Plan::decode(&bytes) {
        return Ok(plan);
    }
    crate::compile_path(path).map_err(|e| e.to_string())
}

/// Compile two Contract source strings and verify whether they produce identical [`Plan`] bytes.
pub fn check_same_plan(before_src: &str, after_src: &str) -> Result<SamePlanReceipt, String> {
    let before = crate::compile(before_src).map_err(|e| format!("before: {e}"))?;
    let after = crate::compile(after_src).map_err(|e| format!("after: {e}"))?;
    Ok(check_same_plan_plans(&before, &after))
}

/// Load two files (`.contract` or binary `.plan`) and verify plan byte identity.
pub fn check_same_plan_paths(before: &Path, after: &Path) -> Result<SamePlanReceipt, String> {
    let before_plan = load_plan_or_contract(before)?;
    let after_plan = load_plan_or_contract(after)?;
    Ok(check_same_plan_plans(&before_plan, &after_plan))
}

/// Compare two compiled [`Plan`]s for canonical byte equality and summarize any table differences.
pub fn check_same_plan_plans(before: &Plan, after: &Plan) -> SamePlanReceipt {
    let before_bytes = before.encode();
    let after_bytes = after.encode();
    let before_sha256 = crate::plan_digest(&before_bytes);
    let after_sha256 = crate::plan_digest(&after_bytes);
    let same_plan = before_bytes == after_bytes;
    let differences = if same_plan {
        Vec::new()
    } else {
        summarize_plan_differences(before, after)
    };
    SamePlanReceipt {
        same_plan,
        before_sha256,
        after_sha256,
        before_bytes: before_bytes.len(),
        after_bytes: after_bytes.len(),
        differences,
    }
}

/// Check OTA update and rollback compatibility between a `shipped` plan and a `candidate` plan.
pub fn check_ota_compatibility(shipped: &Plan, candidate: &Plan) -> OtaReport {
    let shipped_sha256 = crate::plan_digest(&shipped.encode());
    let candidate_sha256 = crate::plan_digest(&candidate.encode());
    let mut breaking = Vec::new();

    // 1. Persisted state slots must survive with identical canonical types.
    let cand_slots: BTreeMap<&str, (bool, String)> = candidate
        .slots
        .iter()
        .map(|s| {
            (
                candidate.str(s.name),
                (s.persist, canonical_type_sig(candidate, s.ty)),
            )
        })
        .collect();
    for slot in shipped.slots.iter().filter(|s| s.persist) {
        let name = shipped.str(slot.name);
        let shipped_ty = canonical_type_sig(shipped, slot.ty);
        match cand_slots.get(name) {
            None => breaking.push(OtaBreakingChange {
                category: "persisted-slot",
                symbol: name.to_string(),
                detail: format!(
                    "persisted slot `{name}: {shipped_ty}` was removed; saved user state would be lost across OTA/rollback"
                ),
            }),
            Some((false, _)) => breaking.push(OtaBreakingChange {
                category: "persisted-slot",
                symbol: name.to_string(),
                detail: format!(
                    "persisted slot `{name}` dropped `persist`; saved user state would be discarded on OTA"
                ),
            }),
            Some((true, cand_ty)) if *cand_ty != shipped_ty => breaking.push(OtaBreakingChange {
                category: "persisted-slot",
                symbol: name.to_string(),
                detail: format!(
                    "persisted slot `{name}` changed type from `{shipped_ty}` to `{cand_ty}`; incompatible across OTA/rollback"
                ),
            }),
            Some((true, _)) => {}
        }
    }

    // 2. Every navigable non-notfound route pattern must remain addressable.
    let cand_routes: BTreeSet<&str> = candidate
        .routes
        .iter()
        .filter(|r| !r.notfound)
        .map(|r| candidate.str(r.pattern))
        .collect();
    for route in shipped.routes.iter().filter(|r| !r.notfound) {
        let pattern = shipped.str(route.pattern);
        if !cand_routes.contains(pattern) {
            breaking.push(OtaBreakingChange {
                category: "route",
                symbol: pattern.to_string(),
                detail: format!(
                    "navigable route `{}` (`{pattern}`) was removed or reshaped; deep links and rollback URLs would break",
                    shipped.str(route.name)
                ),
            });
        }
    }

    // 3. Exposed agent/platform tools must stay present without silent consequence escalation or
    //    parameter signature breakage.
    let cand_tools: BTreeMap<&str, (&str, Vec<(String, String)>)> = candidate
        .tools
        .iter()
        .map(|t| {
            let name = candidate.str(t.name);
            let consequence = candidate.str(t.consequence);
            let params = action_param_sigs(candidate, t.action.0 as usize);
            (name, (consequence, params))
        })
        .collect();
    for tool in &shipped.tools {
        let name = shipped.str(tool.name);
        let shipped_cons = shipped.str(tool.consequence);
        let shipped_params = action_param_sigs(shipped, tool.action.0 as usize);
        match cand_tools.get(name) {
            None => breaking.push(OtaBreakingChange {
                category: "tool",
                symbol: name.to_string(),
                detail: format!("exposed tool `{name}` was removed"),
            }),
            Some((cand_cons, cand_params)) => {
                if consequence_rank(cand_cons) > consequence_rank(shipped_cons) {
                    breaking.push(OtaBreakingChange {
                        category: "tool",
                        symbol: name.to_string(),
                        detail: format!(
                            "exposed tool `{name}` escalated consequence from `{shipped_cons}` to `{cand_cons}`"
                        ),
                    });
                }
                if *cand_params != shipped_params {
                    breaking.push(OtaBreakingChange {
                        category: "tool",
                        symbol: name.to_string(),
                        detail: format!(
                            "exposed tool `{name}` changed parameter signature from {:?} to {:?}",
                            shipped_params, cand_params
                        ),
                    });
                }
            }
        }
    }

    OtaReport {
        compatible: breaking.is_empty(),
        shipped_sha256,
        candidate_sha256,
        breaking_changes: breaking,
    }
}

/// Classify the minimal restart set required when moving from `before_src` to `after_src`.
pub fn classify_hot_edit(before_src: &str, after_src: &str) -> Result<HotEditReceipt, String> {
    let before = crate::compile(before_src).map_err(|e| format!("before: {e}"))?;
    let after = crate::compile(after_src).map_err(|e| format!("after: {e}"))?;
    Ok(classify_hot_edit_plans(&before, &after))
}

/// Load two files and classify the minimal restart set required between them.
pub fn classify_hot_edit_paths(before: &Path, after: &Path) -> Result<HotEditReceipt, String> {
    let before_plan = load_plan_or_contract(before)?;
    let after_plan = load_plan_or_contract(after)?;
    Ok(classify_hot_edit_plans(&before_plan, &after_plan))
}

/// Classify the minimal restart set between two compiled [`Plan`]s.
pub fn classify_hot_edit_plans(before: &Plan, after: &Plan) -> HotEditReceipt {
    let before_bytes = before.encode();
    let after_bytes = after.encode();
    let before_sha256 = crate::plan_digest(&before_bytes);
    let after_sha256 = crate::plan_digest(&after_bytes);

    if before_bytes == after_bytes {
        return HotEditReceipt {
            class: HotEditClass::NoOp,
            zero_restart: true,
            before_sha256,
            after_sha256,
            affected_symbols: Vec::new(),
        };
    }

    // Check session-structural tables: slots, routes, resources, mutations, timers.
    let mut restart_reasons = Vec::new();
    let before_slots = slot_signatures(before);
    let after_slots = slot_signatures(after);
    if before_slots != after_slots {
        for (name, sig) in &before_slots {
            if after_slots.get(name) != Some(sig) {
                restart_reasons.push(format!("state:{name}"));
            }
        }
        for name in after_slots.keys() {
            if !before_slots.contains_key(name) {
                restart_reasons.push(format!("state:{name}"));
            }
        }
    }

    let before_routes = route_signatures(before);
    let after_routes = route_signatures(after);
    if before_routes != after_routes {
        for r in before_routes.symmetric_difference(&after_routes) {
            restart_reasons.push(format!("route:{r}"));
        }
    }

    let before_resources: BTreeSet<&str> = before
        .resources
        .iter()
        .map(|r| before.str(r.name))
        .collect();
    let after_resources: BTreeSet<&str> =
        after.resources.iter().map(|r| after.str(r.name)).collect();
    if before_resources != after_resources {
        for r in before_resources.symmetric_difference(&after_resources) {
            restart_reasons.push(format!("resource:{r}"));
        }
    }

    let before_mutations: BTreeSet<&str> = before
        .mutations
        .iter()
        .map(|m| before.str(m.name))
        .collect();
    let after_mutations: BTreeSet<&str> =
        after.mutations.iter().map(|m| after.str(m.name)).collect();
    if before_mutations != after_mutations {
        for m in before_mutations.symmetric_difference(&after_mutations) {
            restart_reasons.push(format!("mutation:{m}"));
        }
    }

    let before_timers: BTreeSet<&str> = before.timers.iter().map(|t| before.str(t.name)).collect();
    let after_timers: BTreeSet<&str> = after.timers.iter().map(|t| after.str(t.name)).collect();
    if before_timers != after_timers {
        for t in before_timers.symmetric_difference(&after_timers) {
            restart_reasons.push(format!("timer:{t}"));
        }
    }

    if !restart_reasons.is_empty() {
        restart_reasons.sort();
        restart_reasons.dedup();
        return HotEditReceipt {
            class: HotEditClass::FullSessionRestart,
            zero_restart: false,
            before_sha256,
            after_sha256,
            affected_symbols: restart_reasons,
        };
    }

    // Check actions, handlers, and derives.
    let mut action_changes = Vec::new();
    let before_actions = action_signatures(before);
    let after_actions = action_signatures(after);
    if before_actions != after_actions {
        for (name, sig) in &before_actions {
            if after_actions.get(name) != Some(sig) {
                action_changes.push(format!("action:{name}"));
            }
        }
        for name in after_actions.keys() {
            if !before_actions.contains_key(name) {
                action_changes.push(format!("action:{name}"));
            }
        }
    }
    let before_derives = derive_signatures(before);
    let after_derives = derive_signatures(after);
    if before_derives != after_derives {
        for (name, sig) in &before_derives {
            if after_derives.get(name) != Some(sig) {
                action_changes.push(format!("derive:{name}"));
            }
        }
        for name in after_derives.keys() {
            if !before_derives.contains_key(name) {
                action_changes.push(format!("derive:{name}"));
            }
        }
    }
    if !action_changes.is_empty() || before.handlers.len() != after.handlers.len() {
        if action_changes.is_empty() {
            action_changes.push("handlers".to_string());
        }
        action_changes.sort();
        action_changes.dedup();
        return HotEditReceipt {
            class: HotEditClass::ActionReload,
            zero_restart: true,
            before_sha256,
            after_sha256,
            affected_symbols: action_changes,
        };
    }

    // Distinguish StyleOnly vs ViewReconcile by checking node topology + non-style bindings.
    let style_only = nodes_non_style_signature(before) == nodes_non_style_signature(after);
    let (class, affected_symbols) = if style_only {
        (HotEditClass::StyleOnly, vec!["styles".to_string()])
    } else {
        (HotEditClass::ViewReconcile, vec!["view".to_string()])
    };
    HotEditReceipt {
        class,
        zero_restart: class.zero_restart(),
        before_sha256,
        after_sha256,
        affected_symbols,
    }
}

fn consequence_rank(word: &str) -> u8 {
    match word {
        "reads" => 0,
        "writes" => 1,
        "destroys" => 2,
        _ => 3,
    }
}

fn canonical_type_sig(plan: &Plan, id: TypesId) -> String {
    let row = &plan.types[id.0 as usize];
    match row.kind {
        TypeKind::Number => "number".to_string(),
        TypeKind::Bool => "bool".to_string(),
        TypeKind::String => "string".to_string(),
        TypeKind::Unit => "unit".to_string(),
        TypeKind::Option => {
            let inner = row
                .elem
                .map(|e| canonical_type_sig(plan, e))
                .unwrap_or_else(|| "?".to_string());
            format!("option<{inner}>")
        }
        TypeKind::List => {
            let inner = row
                .elem
                .map(|e| canonical_type_sig(plan, e))
                .unwrap_or_else(|| "?".to_string());
            format!("{inner}[]")
        }
        TypeKind::Record => {
            let fields: Vec<String> = plan
                .fields
                .iter()
                .skip(row.fields.start as usize)
                .take(row.fields.len as usize)
                .map(|f| format!("{}:{}", plan.str(f.name), canonical_type_sig(plan, f.ty)))
                .collect();
            format!("{} {{{}}}", plan.str(row.name), fields.join(","))
        }
    }
}

fn action_param_sigs(plan: &Plan, action_idx: usize) -> Vec<(String, String)> {
    let row = &plan.actions[action_idx];
    plan.params
        .iter()
        .skip(row.params.start as usize)
        .take(row.params.len as usize)
        .map(|p| (plan.str(p.name).to_string(), canonical_type_sig(plan, p.ty)))
        .collect()
}

fn slot_signatures(plan: &Plan) -> BTreeMap<String, (bool, String)> {
    plan.slots
        .iter()
        .map(|s| {
            (
                plan.str(s.name).to_string(),
                (s.persist, canonical_type_sig(plan, s.ty)),
            )
        })
        .collect()
}

fn route_signatures(plan: &Plan) -> BTreeSet<String> {
    plan.routes
        .iter()
        .map(|r| format!("{}={}", plan.str(r.name), plan.str(r.pattern)))
        .collect()
}

fn action_signatures(plan: &Plan) -> BTreeMap<String, (Vec<(String, String)>, Vec<u8>)> {
    plan.actions
        .iter()
        .enumerate()
        .map(|(idx, a)| {
            let bytes = resolved_code_bytes(plan, a.body);
            (
                plan.str(a.name).to_string(),
                (action_param_sigs(plan, idx), bytes),
            )
        })
        .collect()
}

fn derive_signatures(plan: &Plan) -> BTreeMap<String, (String, Vec<u8>)> {
    plan.derives
        .iter()
        .map(|d| {
            let bytes = resolved_code_bytes(plan, d.body);
            (
                plan.str(d.name).to_string(),
                (canonical_type_sig(plan, d.ty), bytes),
            )
        })
        .collect()
}

fn nodes_non_style_signature(plan: &Plan) -> Vec<(u8, Option<u32>, u32, Vec<(u8, u16, Vec<u8>)>)> {
    plan.nodes
        .iter()
        .map(|n| {
            let non_style_bindings: Vec<(u8, u16, Vec<u8>)> = plan
                .bindings
                .iter()
                .skip(n.bindings.start as usize)
                .take(n.bindings.len as usize)
                .filter(|b| b.kind != BindingKind::Style)
                .map(|b| (b.kind as u8, b.id, resolved_code_bytes(plan, b.expr)))
                .collect();
            (
                n.node_type,
                n.parent.map(|p| p.0),
                n.order,
                non_style_bindings,
            )
        })
        .collect()
}

/// Normalize bytecode so `Operand::Str` encodes the resolved string bytes rather than raw
/// `StrId` indices (whose numeric slots can match even after a string literal edit).
fn resolved_code_bytes(plan: &Plan, code: Code) -> Vec<u8> {
    let raw = plan.code(code);
    let mut out = Vec::with_capacity(raw.len());
    let mut r = Reader::new(raw);
    while !r.is_empty() {
        let Ok(op_byte) = r.u8() else { break };
        out.push(op_byte);
        let Some(op) = Opcode::from_wire(op_byte) else {
            out.extend_from_slice(raw);
            break;
        };
        for operand in op.operands() {
            match operand {
                Operand::U8 | Operand::Enum(_) => {
                    if let Ok(v) = r.u8() {
                        out.push(v);
                    }
                }
                Operand::U16 => {
                    if let Ok(v) = r.u16() {
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                }
                Operand::Str => {
                    if let Ok(idx) = r.u32() {
                        let s = plan.str(StrId(idx));
                        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
                        out.extend_from_slice(s.as_bytes());
                    }
                }
                Operand::U32 | Operand::Idx(_) => {
                    if let Ok(v) = r.u32() {
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                }
                Operand::F64 => {
                    if let Ok(v) = r.f64() {
                        out.extend_from_slice(&v.to_bits().to_le_bytes());
                    }
                }
            }
        }
    }
    out
}

fn summarize_plan_differences(before: &Plan, after: &Plan) -> Vec<String> {
    let mut diffs = Vec::new();
    if slot_signatures(before) != slot_signatures(after) {
        diffs.push(format!(
            "slots differ ({} -> {})",
            before.slots.len(),
            after.slots.len()
        ));
    }
    if derive_signatures(before) != derive_signatures(after) {
        diffs.push(format!(
            "derives differ ({} -> {})",
            before.derives.len(),
            after.derives.len()
        ));
    }
    if action_signatures(before) != action_signatures(after) {
        diffs.push(format!(
            "actions differ ({} -> {})",
            before.actions.len(),
            after.actions.len()
        ));
    }
    if route_signatures(before) != route_signatures(after) {
        diffs.push(format!(
            "routes differ ({} -> {})",
            before.routes.len(),
            after.routes.len()
        ));
    }
    if before.nodes.len() != after.nodes.len()
        || nodes_non_style_signature(before) != nodes_non_style_signature(after)
    {
        diffs.push(format!(
            "nodes/bindings differ ({} -> {})",
            before.nodes.len(),
            after.nodes.len()
        ));
    }
    if before.tools.len() != after.tools.len() {
        diffs.push(format!(
            "tools differ ({} -> {})",
            before.tools.len(),
            after.tools.len()
        ));
    }
    if diffs.is_empty() {
        diffs.push("plan bytecode, styles, or string table bytes differ".to_string());
    }
    diffs
}
