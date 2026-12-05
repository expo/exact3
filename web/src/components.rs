//! Compiled-once `component_defs`/`component_uses`/`component_slot_fills` web execution
//! (LLP 1210.002 D1 item 3, LLP 1191/compiled-once-components, LLP 1191/sibling-closure-hoisting).
//!
//! Each `ComponentDef` emits one sibling top-level JS helper `$cmp<id>(k, $p, $slots)` with
//! per-instance isolated local state frames `$cf(k, init)`, pre-evaluated local derives,
//! static parent-scoped `slot_fill_refs` (zero runtime closures), and bounded literal
//! specialization (`<= 512 B`, strictly smaller than the call stub, deduplicated by
//! `(component_id, literal_prop_tuple)`).

use crate::{
    census::Census,
    chunk_api::{HOIST_THRESHOLD_BYTES, MAX_SPECIALIZED_BODY_BYTES},
    expr::{constant, lower, Scope},
    plan::Plan,
    resource,
};
use exact_plan::{ComponentDefsId, NodesId, Value};
use std::rc::Rc;

/// Per-instance local-state frame map emitted only when at least one `ComponentDef`
/// declares local state slots (P9).
pub(crate) const FRAME_RUNTIME: &str =
    "const $cmps=new Map();function $cf(k,init){let f=$cmps.get(k);if(!f)$cmps.set(k,f=init());return f;}";

/// Whether any compiled `ComponentDef` declares frame-local state slots.
pub(crate) fn has_stateful(plan: &Plan) -> bool {
    plan.component_defs
        .iter()
        .any(|d| d.local_state_slots.len > 0)
}

/// Whether `plan` carries compiled components that require live JS execution
/// (local state, actions/handlers, owned resources, or static slot fills).
pub(crate) fn needs_live(plan: &Plan) -> bool {
    !plan.component_defs.is_empty()
        && (has_stateful(plan)
            || !plan.component_slot_fills.is_empty()
            || !plan.handlers.is_empty()
            || !plan.slots.is_empty()
            || plan
                .component_defs
                .iter()
                .any(|d| d.action_indices.len > 0 || d.resource_indices.len > 0))
}

/// Whether `def_id` has any use site carrying static `slot_fill_refs`.
pub(crate) fn accepts_slots(plan: &Plan, def_id: ComponentDefsId) -> bool {
    plan.component_uses
        .iter()
        .any(|u| u.def == def_id && u.slot_fill_refs.len > 0)
}

pub(crate) fn is_any_slot_placeholder(plan: &Plan, node_id: NodesId) -> bool {
    !plan.component_slot_fills.is_empty()
        && (0..plan.component_defs.len())
            .any(|i| is_slot_placeholder(plan, ComponentDefsId(i as u32), node_id))
}

/// Whether `node_id` is a `Node::Children` static slot placeholder inside `def_id`.
/// `contract/lower/src/components.rs::lower_component_slot_site` lowers `children` as a bare
/// `NodeType::View` leaf with no bindings, no handlers, and no child nodes/regions/uses.
pub(crate) fn is_slot_placeholder(plan: &Plan, def_id: ComponentDefsId, node_id: NodesId) -> bool {
    if !accepts_slots(plan, def_id) {
        return false;
    }
    let def = plan.component_def(def_id);
    let node = plan.node(node_id);
    node.arm == Some(def.arm)
        && node.node_type == exact_scene_schema::NodeType::View as u8
        && node.bindings.len == 0
        && node.handlers.len == 0
        && plan.children(Some(node_id), Some(def.arm)) == (&[][..], &[][..])
        && plan
            .component_uses_at(Some(node_id), Some(def.arm))
            .is_empty()
}

/// Whether `def_id` is a pure literal-only leaf eligible for bounded literal specialization
/// (`<= 512 B` and strictly smaller than the unspecialized call stub).
fn is_pure_literal_leaf(plan: &Plan, def_id: ComponentDefsId) -> bool {
    let def = plan.component_def(def_id);
    if def.local_state_slots.len > 0
        || def.action_indices.len > 0
        || def.resource_indices.len > 0
        || accepts_slots(plan, def_id)
    {
        return false;
    }
    let arm = Some(def.arm);
    // Reject defs with any handlers or nested control-flow regions.
    !plan
        .nodes
        .iter()
        .any(|n| n.arm == arm && !n.handlers.is_empty())
        && !plan.regions.iter().any(|r| r.arm == arm)
        && !plan.component_uses.iter().any(|u| u.arm == arm)
}

fn component_scope(plan: &Plan, def_id: ComponentDefsId, turns: bool) -> Scope {
    let def = plan.component_def(def_id);
    let region = plan.arm(def.arm).region.0;
    let mut scope = Scope::default().with(None, None, false).in_region(region);
    scope.turns = turns;
    scope.component_def = Some(def_id);
    scope.component_derive_locals = true;
    scope
}

/// Emit sibling top-level compiled-once helper functions `$cmp<id>(k, $p, $slots)` for every
/// `ComponentDef` in `plan`. Called once per monolithic script or shared continuation chunk
/// (never duplicated inside per-route cold templates).
pub(crate) fn emit_definitions(
    plan: &Plan,
    census: &mut Census,
    split: bool,
    turns: bool,
) -> Result<String, String> {
    if plan.component_defs.is_empty() {
        return Ok(String::new());
    }
    let mut out = String::new();
    if has_stateful(plan) {
        out.push_str(FRAME_RUNTIME);
    }
    for (idx, def) in plan.component_defs.iter().enumerate() {
        let def_id = ComponentDefsId(idx as u32);
        let has_props = def.props.len > 0;
        let has_slots = accepts_slots(plan, def_id);
        let params = match (has_props, has_slots) {
            (true, true) => "k,$p,$slots",
            (true, false) => "k,$p",
            (false, true) => "k,$slots",
            (false, false) => "k",
        };
        let comp_scope = component_scope(plan, def_id, turns);
        let mut body = String::new();
        if def.local_state_slots.len > 0 {
            let mut inits = Vec::with_capacity(def.local_state_slots.len as usize);
            let mut init_scope = comp_scope.clone();
            init_scope.component_derive_locals = false;
            for slot_id in def.local_state_slots.iter() {
                let slot = plan.slot(slot_id);
                let init_js = lower(plan, slot.init, &init_scope)?;
                inits.push(init_js);
            }
            body.push_str(&format!("const $f=$cf(k,()=>[{}]);", inits.join(",")));
        }
        // Local derives in `def.derive_indices` are emitted in topological order once per call.
        for (local_i, derive_id) in def.derive_indices.iter().enumerate() {
            let d = plan.derive(derive_id);
            let expr_js = lower(plan, d.body, &comp_scope)?;
            body.push_str(&format!("const $d{local_i}={expr_js};"));
        }
        let view_js =
            resource::nested_in_component(plan, None, Some(def.arm), census, &comp_scope, split)?;
        body.push_str(&format!("return {view_js};"));
        out.push_str(&format!("function $cmp{idx}({params}){{{body}}}"));
    }
    Ok(out)
}

/// Canonical deduplication key for a literal prop tuple `(def_id, literal_values)`.
fn literal_tuple_key(def_id: ComponentDefsId, values: &[Option<Value>]) -> Option<String> {
    let mut key = format!("{}:", def_id.0);
    for v in values {
        let val = v.as_ref()?;
        let s = match val {
            Value::Number(n) => format!("N:{:x}", n.to_bits()),
            Value::Bool(b) => format!("B:{b}"),
            Value::Unit => "U".into(),
            other => {
                let s = other.as_str()?;
                format!("S:{}:{s}", s.len())
            }
        };
        key.push_str(&s);
        key.push('|');
    }
    Some(key)
}

/// Emit one `component_uses` call site inside `resource::nested`, applying bounded literal
/// specialization (`<= 512 B` and strictly smaller than the unspecialized call stub,
/// deduplicated by `(def_id, literal_prop_tuple)`) and rendering static parent-scoped
/// `slot_fill_refs` without runtime closures.
pub(crate) fn emit_use(
    plan: &Plan,
    use_idx: usize,
    scope: &Scope,
    census: &mut Census,
    split: bool,
) -> Result<String, String> {
    let u = &plan.component_uses[use_idx];
    let def_id = u.def;
    let def = plan.component_def(def_id);
    let has_props = def.props.len > 0;
    let has_slots = accepts_slots(plan, def_id);

    let mut arg_exprs = Vec::with_capacity(u.args.len as usize);
    let mut literal_vals = Vec::with_capacity(u.args.len as usize);
    for arg_id in u.args.iter() {
        let code = plan.arg(arg_id).expr;
        arg_exprs.push(census.expression(plan, code, scope, &format!("component_use:{use_idx}")));
        literal_vals.push(constant(plan, code, scope));
    }

    let key_expr = format!("'u{use_idx}'+k");
    let unspecialized_call = if has_slots {
        let slots_js = if u.slot_fill_refs.len > 0 {
            let first_fill = plan.component_slot_fill(u.slot_fill_refs.iter().next().unwrap());
            // Static parent-scoped fill rendering: evaluates directly in the caller's `scope`
            // with zero runtime closure or thunk allocation.
            resource::nested_in_component(plan, None, first_fill.arm, census, scope, split)?
        } else {
            "[]".to_owned()
        };
        if has_props {
            format!(
                "...$cmp{}({key_expr},[{}],{slots_js})",
                def_id.0,
                arg_exprs.join(",")
            )
        } else {
            format!("...$cmp{}({key_expr},{slots_js})", def_id.0)
        }
    } else if has_props {
        format!("...$cmp{}({key_expr},[{}])", def_id.0, arg_exprs.join(","))
    } else {
        format!("...$cmp{}({key_expr})", def_id.0)
    };

    // Bounded literal specialization (LLP 1210.002 D1, LLP 1191 D1):
    // Specialize pure literal-only leaves ONLY when the folded body is <= 512 raw UTF-8 JS bytes
    // AND strictly smaller than the unspecialized call stub, deduplicated by `(def_id, tuple)`.
    if has_props && is_pure_literal_leaf(plan, def_id) {
        if let Some(tuple_key) = literal_tuple_key(def_id, &literal_vals) {
            if let Some(spec_name) = census.component_specializations.get(&tuple_key) {
                let spec_call = format!("...{spec_name}({key_expr})");
                if spec_call.len() < unspecialized_call.len() {
                    return Ok(spec_call);
                }
            } else {
                let mut spec_scope = component_scope(plan, def_id, scope.turns);
                spec_scope.component_derive_locals = false;
                spec_scope.component_literals = Some(Rc::new(literal_vals));
                let mut scratch = Census::default();
                scratch.development = census.development;
                scratch.fragment = census.fragment.clone();
                if let Ok(folded) = resource::nested_in_component(
                    plan,
                    None,
                    Some(def.arm),
                    &mut scratch,
                    &spec_scope,
                    split,
                ) {
                    if scratch.refusals.is_empty() && folded.len() <= MAX_SPECIALIZED_BODY_BYTES {
                        let helper_name = format!("$cs{}", census.component_specializations.len());
                        let spec_call = format!("...{helper_name}({key_expr})");
                        // Only specialize when call site is strictly smaller than unspecialized stub
                        // and the helper itself stays within the 512 B specialization ceiling.
                        let decl = format!("function {helper_name}(k){{return {folded};}}");
                        if decl.len() <= MAX_SPECIALIZED_BODY_BYTES
                            && spec_call.len() < unspecialized_call.len()
                        {
                            census.view_functions.push_raw(decl);
                            census
                                .component_specializations
                                .insert(tuple_key, helper_name);
                            return Ok(spec_call);
                        }
                    }
                }
            }
        }
    }

    Ok(unspecialized_call)
}

/// Hoist a large view arm or body (`>= 4,096 B`) into a sibling top-level function inside
/// `census.view_functions` so zero nested closures >= 4,096 B exist in any emitted chunk
/// (`1191/sibling-closure-hoisting`).
pub(crate) fn hoist_arm_if_large(
    plan: &Plan,
    census: &mut Census,
    scope: &Scope,
    body: String,
) -> String {
    if body.len() < HOIST_THRESHOLD_BYTES {
        return body;
    }
    let env = crate::shapes::environment(plan, scope);
    let mut params = vec!["k".to_owned()];
    params.extend(env);
    let param_list = params.join(",");
    let name = census
        .view_functions
        .declare(&param_list, &format!("return {body}"));
    format!("{name}({param_list})")
}

/// Resolution of a `LoadDerive` inside a compiled component frame.
pub(crate) enum ComponentDerive {
    Literal(Value),
    Expr {
        js: String,
        scalar: bool,
        option: bool,
    },
}

fn is_scalar_type(plan: &Plan, ty: exact_plan::TypesId) -> bool {
    matches!(
        plan.type_(ty).kind,
        exact_plan::TypeKind::Number | exact_plan::TypeKind::Bool | exact_plan::TypeKind::String
    )
}

fn is_option_type(plan: &Plan, ty: exact_plan::TypesId) -> bool {
    plan.type_(ty).kind == exact_plan::TypeKind::Option
}

/// Lower `LoadSlot` targeting a component def's local state slot into `$f[i]`.
pub(crate) fn load_slot(plan: &Plan, scope: &Scope, id: u32) -> Option<(String, bool, bool)> {
    let def = plan.component_def(scope.component_def?);
    let local = id.checked_sub(def.local_state_slots.start)?;
    if local >= def.local_state_slots.len {
        return None;
    }
    let ty = plan.slots.get(id as usize).map(|s| s.ty);
    Some((
        format!("$f[{local}]"),
        ty.is_some_and(|t| is_scalar_type(plan, t)),
        ty.is_some_and(|t| is_option_type(plan, t)),
    ))
}

/// Lower `StoreSlot` targeting a component def's local state slot into `$f[i]=val;`.
pub(crate) fn store_slot(plan: &Plan, scope: &Scope, id: u32, value: &str) -> Option<String> {
    let def = plan.component_def(scope.component_def?);
    let local = id.checked_sub(def.local_state_slots.start)?;
    (local < def.local_state_slots.len).then(|| format!("$f[{local}]={value};"))
}

/// Lower `LoadDerive` targeting either a component prop placeholder (`$p[i]` or folded literal)
/// or a component-local derive (`$d{i}`).
pub(crate) fn load_derive(plan: &Plan, scope: &Scope, id: u32) -> Option<ComponentDerive> {
    let def_id = scope.component_def?;
    if let Some((d, prop_idx)) = plan.component_prop(id) {
        if d == def_id {
            if let Some(val) = scope
                .component_literals
                .as_deref()
                .and_then(|lits| lits.get(prop_idx as usize))
                .and_then(|v| v.as_ref())
            {
                return Some(ComponentDerive::Literal(val.clone()));
            }
            let ty = plan.derives[id as usize].ty;
            return Some(ComponentDerive::Expr {
                js: format!("$p[{prop_idx}]"),
                scalar: is_scalar_type(plan, ty),
                option: is_option_type(plan, ty),
            });
        }
    }
    if scope.component_derive_locals {
        let r = plan.component_def(def_id).derive_indices;
        if let Some(local) = id.checked_sub(r.start).filter(|&i| i < r.len) {
            let ty = plan.derives[id as usize].ty;
            return Some(ComponentDerive::Expr {
                js: format!("$d{local}"),
                scalar: is_scalar_type(plan, ty),
                option: is_option_type(plan, ty),
            });
        }
    }
    None
}

/// Compile `entry` for web publication preserving compiled-once
/// `component_defs`/`component_uses`/`component_slot_fills`, exact release/dev
/// omission provenance capture, and `web` module-target validation.
pub(crate) fn compile_publication(
    entry: &std::path::Path,
    development: bool,
) -> Result<(exact_plan::Plan, contract::SourceMap), contract::CompileError> {
    let capture = contract_lower::CaptureSites::Publication {
        omissions: development,
    };
    let (plan, map) = contract::SourceMap::compile_path_capturing(entry, capture)?;
    let map = map.expect("publication capture returns a SourceMap");
    contract::check_plan_target(&plan, "web", Some(&map), entry)
        .map_err(|mut errs| errs.swap_remove(0))?;
    Ok((plan, map))
}

#[cfg(test)]
#[path = "components_tests.rs"]
mod tests;
