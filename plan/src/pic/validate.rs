//! Per-def row, view stream, and Kahn longest-path DAG validators for Format-7 PIC plans.

use super::{
    check_code_field, check_data_ref, check_local_idx, check_local_range, check_str_ref,
    check_type_ref, DefImportsTable, DefSlices, MAX_DEF_DEPTH,
};
use crate::bytes::Reader;
use crate::semantics::{validate_looks_sorted_in_slice, validate_timer_row};
use crate::{
    BindingKind, DeriveKind, EventBindingKind, ImportKind, Opcode, Operand, Plan, PlanError,
    RegionKind, TypesId, ViewKind, KERNEL_PROP_ID, MAX_SITE_DEPTH,
};
use alloc::collections::BTreeSet;
use alloc::{vec, vec::Vec};

pub(super) fn validate_def_rows(
    plan: &Plan,
    def_id: u32,
    s: &DefSlices,
    imp: &DefImportsTable,
) -> Result<(), PlanError> {
    let n_arms = DefSlices::len(s.arms);
    let n_regions = DefSlices::len(s.regions);
    let n_slots = DefSlices::len(s.slots);
    let n_derives = DefSlices::len(s.derives);
    let n_args = DefSlices::len(s.args);
    let n_actions = DefSlices::len(s.actions);
    let n_params = DefSlices::len(s.params);
    let n_writes = DefSlices::len(s.writes);
    let n_resources = DefSlices::len(s.resources);
    let n_refreshes = DefSlices::len(s.mutation_refreshes);
    let n_nodes = DefSlices::len(s.nodes);
    let n_bindings = DefSlices::len(s.bindings);
    let n_handlers = DefSlices::len(s.handlers);
    let n_ev_bindings = DefSlices::len(s.component_event_bindings);
    let n_ev_maps = DefSlices::len(s.event_param_maps);
    let n_slot_fills = DefSlices::len(s.slot_fills);
    let n_set_fields = DefSlices::len(s.collection_set_fields);
    let def_row = &plan.pic_defs[def_id as usize];

    let resolve_ty = |ty: TypesId| -> TypesId {
        if def_id == 0 {
            ty
        } else {
            TypesId(
                imp.resolve(plan, ImportKind::Type, ty.0)
                    .expect("validated type import"),
            )
        }
    };

    for (li, r) in plan.slots[DefSlices::range(s.slots)].iter().enumerate() {
        let abs = s.slots.0 + li;
        check_str_ref(plan, def_id, imp, r.name.0, "slots", abs, "name")?;
        check_type_ref(plan, def_id, imp, r.ty.0, "slots", abs, "ty")?;
        check_code_field(plan, def_id, s, imp, r.init, "slots", abs, "init")?;
        if let Some(a) = r.owner {
            check_local_idx(a.0, n_arms, "slots", abs, "owner")?;
        }
        plan.validate_slot_row_in_def(def_id, li, abs, r, resolve_ty(r.ty))?;
    }
    for (li, r) in plan.derives[DefSlices::range(s.derives)].iter().enumerate() {
        let abs = s.derives.0 + li;
        check_str_ref(plan, def_id, imp, r.name.0, "derives", abs, "name")?;
        check_type_ref(plan, def_id, imp, r.ty.0, "derives", abs, "ty")?;
        check_code_field(plan, def_id, s, imp, r.body, "derives", abs, "body")?;
        if let Some(a) = r.owner {
            check_local_idx(a.0, n_arms, "derives", abs, "owner")?;
        }
        // Topological derive ordering inside ordinary_derives (LLP 1228.002 D1.2).
        if (li as u32) >= def_row.slot_params_end && (li as u32) < def_row.ordinary_derives_end {
            check_derive_topological(plan.code_in_def(def_id, r.body), li as u32, abs as u32)?;
        }
    }
    for (li, r) in plan.resources[DefSlices::range(s.resources)]
        .iter()
        .enumerate()
    {
        let abs = s.resources.0 + li;
        check_str_ref(plan, def_id, imp, r.name.0, "resources", abs, "name")?;
        check_str_ref(plan, def_id, imp, r.source.0, "resources", abs, "source")?;
        check_local_range(r.args.start, r.args.len, n_args, "resources", abs, "args")?;
        check_type_ref(plan, def_id, imp, r.ty.0, "resources", abs, "ty")?;
        check_data_ref(plan, def_id, imp, r.initial, "resources", abs, "initial")?;
        check_data_ref(
            plan,
            def_id,
            imp,
            r.initial_args,
            "resources",
            abs,
            "initial_args",
        )?;
        if let Some(p) = r.placeholder {
            check_local_idx(p.0, n_resources, "resources", abs, "placeholder")?;
        }
        check_data_ref(
            plan,
            def_id,
            imp,
            r.placeholder_value,
            "resources",
            abs,
            "placeholder_value",
        )?;
        check_local_range(r.each.start, r.each.len, n_args, "resources", abs, "each")?;
        check_local_range(r.gate.start, r.gate.len, n_args, "resources", abs, "gate")?;
    }
    plan.validate_resources_in_def(def_id, s, imp)?;
    for (li, r) in plan.mutations[DefSlices::range(s.mutations)]
        .iter()
        .enumerate()
    {
        let abs = s.mutations.0 + li;
        check_str_ref(plan, def_id, imp, r.name.0, "mutations", abs, "name")?;
        check_local_idx(r.slot.0, n_slots, "mutations", abs, "slot")?;
        check_type_ref(plan, def_id, imp, r.ty.0, "mutations", abs, "ty")?;
        let slot_row = &plan.slots[s.slots.0 + r.slot.0 as usize];
        plan.validate_mutation_slot_resolved(
            abs as u32,
            r,
            slot_row,
            resolve_ty(slot_row.ty),
            resolve_ty(r.ty),
        )?;
        check_local_range(
            r.refreshes.start,
            r.refreshes.len,
            n_refreshes,
            "mutations",
            abs,
            "refreshes",
        )?;
        if let Some(act) = r.then {
            check_local_idx(act.0, n_actions, "mutations", abs, "then")?;
        }
    }
    for (li, r) in plan.mutation_refreshes[DefSlices::range(s.mutation_refreshes)]
        .iter()
        .enumerate()
    {
        check_local_idx(
            r.resource.0,
            n_resources,
            "mutation_refreshes",
            s.mutation_refreshes.0 + li,
            "resource",
        )?;
    }
    for (li, r) in plan.args[DefSlices::range(s.args)].iter().enumerate() {
        check_code_field(plan, def_id, s, imp, r.expr, "args", s.args.0 + li, "expr")?;
    }
    for (li, r) in plan.actions[DefSlices::range(s.actions)].iter().enumerate() {
        let abs = s.actions.0 + li;
        check_str_ref(plan, def_id, imp, r.name.0, "actions", abs, "name")?;
        check_local_range(
            r.params.start,
            r.params.len,
            n_params,
            "actions",
            abs,
            "params",
        )?;
        check_local_range(
            r.writes.start,
            r.writes.len,
            n_writes,
            "actions",
            abs,
            "writes",
        )?;
        check_code_field(plan, def_id, s, imp, r.body, "actions", abs, "body")?;
    }
    for (li, r) in plan.params[DefSlices::range(s.params)].iter().enumerate() {
        let abs = s.params.0 + li;
        check_str_ref(plan, def_id, imp, r.name.0, "params", abs, "name")?;
        check_type_ref(plan, def_id, imp, r.ty.0, "params", abs, "ty")?;
    }
    for (li, r) in plan.writes[DefSlices::range(s.writes)].iter().enumerate() {
        check_local_idx(r.slot.0, n_slots, "writes", s.writes.0 + li, "slot")?;
    }
    for (li, r) in plan.timers[DefSlices::range(s.timers)].iter().enumerate() {
        let abs = s.timers.0 + li;
        check_local_idx(r.action.0, n_actions, "timers", abs, "action")?;
        check_str_ref(plan, def_id, imp, r.name.0, "timers", abs, "name")?;
        check_code_field(plan, def_id, s, imp, r.gate, "timers", abs, "gate")?;
        check_code_field(plan, def_id, s, imp, r.key, "timers", abs, "key")?;
        validate_timer_row(r, abs as u32)?;
    }
    for (li, r) in plan.regions[DefSlices::range(s.regions)].iter().enumerate() {
        let abs = s.regions.0 + li;
        check_code_field(plan, def_id, s, imp, r.subject, "regions", abs, "subject")?;
        check_code_field(plan, def_id, s, imp, r.key, "regions", abs, "key")?;
    }
    for (li, r) in plan.arms[DefSlices::range(s.arms)].iter().enumerate() {
        check_local_idx(r.region.0, n_regions, "arms", s.arms.0 + li, "region")?;
    }
    for li in 0..n_nodes {
        let abs = s.nodes.0 + li;
        let r = plan.nodes.get(abs).expect("in bounds");
        check_local_range(
            r.bindings.start,
            r.bindings.len,
            n_bindings,
            "nodes",
            abs,
            "bindings",
        )?;
        check_local_range(
            r.handlers.start,
            r.handlers.len,
            n_handlers,
            "nodes",
            abs,
            "handlers",
        )?;
        if let Some(surf) = r.surface {
            if def_id != 0 || (surf.0 as usize) >= plan.surfaces.len() {
                return Err(PlanError::BadReference {
                    table: "nodes",
                    row: abs as u32,
                    field: "surface",
                });
            }
        }
    }
    for li in 0..n_bindings {
        let abs = s.bindings.0 + li;
        let r = plan.bindings.get(abs).expect("in bounds");
        check_code_field(plan, def_id, s, imp, r.expr, "bindings", abs, "expr")?;
    }
    for (li, r) in plan.looks[DefSlices::range(s.looks)].iter().enumerate() {
        let abs = s.looks.0 + li;
        check_local_idx(r.node.0, n_nodes, "looks", abs, "node")?;
        if !(1..=2).contains(&r.state) {
            return Err(PlanError::BadReference {
                table: "looks",
                row: abs as u32,
                field: "state",
            });
        }
        check_local_range(
            r.bindings.start,
            r.bindings.len,
            n_bindings,
            "looks",
            abs,
            "bindings",
        )?;
    }
    validate_looks_sorted_in_slice(&plan.looks[DefSlices::range(s.looks)], s.looks.0)?;
    for (li, r) in plan.handlers[DefSlices::range(s.handlers)]
        .iter()
        .enumerate()
    {
        let abs = s.handlers.0 + li;
        check_local_idx(r.action.0, n_actions, "handlers", abs, "action")?;
        check_local_range(r.args.start, r.args.len, n_args, "handlers", abs, "args")?;
    }
    for (li, r) in plan.component_uses[DefSlices::range(s.component_uses)]
        .iter()
        .enumerate()
    {
        let abs = s.component_uses.0 + li;
        if def_id == 0 {
            if r.def.0 == 0 || (r.def.0 as usize) >= plan.pic_defs.len() {
                return Err(PlanError::BadReference {
                    table: "component_uses",
                    row: abs as u32,
                    field: "def",
                });
            }
        } else {
            check_local_idx(
                r.def.0,
                imp.count(ImportKind::Def),
                "component_uses",
                abs,
                "def",
            )?;
        }
        check_local_range(
            r.capture_layout.start,
            r.capture_layout.len,
            n_args,
            "component_uses",
            abs,
            "capture_layout",
        )?;
        check_local_range(
            r.args.start,
            r.args.len,
            n_args,
            "component_uses",
            abs,
            "args",
        )?;
        check_local_range(
            r.event_bindings.start,
            r.event_bindings.len,
            n_ev_bindings,
            "component_uses",
            abs,
            "event_bindings",
        )?;
        check_local_range(
            r.slot_fills.start,
            r.slot_fills.len,
            n_slot_fills,
            "component_uses",
            abs,
            "slot_fills",
        )?;
    }
    for (li, r) in plan.collection_writes[DefSlices::range(s.collection_writes)]
        .iter()
        .enumerate()
    {
        let abs = s.collection_writes.0 + li;
        let col_cap = if def_id == 0 {
            plan.collections.len()
        } else {
            imp.count(ImportKind::Collection)
        };
        check_local_idx(
            r.collection.0,
            col_cap,
            "collection_writes",
            abs,
            "collection",
        )?;
        check_type_ref(
            plan,
            def_id,
            imp,
            r.arg_type.0,
            "collection_writes",
            abs,
            "arg_type",
        )?;
        check_local_range(
            r.set_fields.start,
            r.set_fields.len,
            n_set_fields,
            "collection_writes",
            abs,
            "set_fields",
        )?;
    }
    let mut seen_outlets: BTreeSet<u16> = BTreeSet::new();
    for (li, r) in plan.slot_outlets[DefSlices::range(s.slot_outlets)]
        .iter()
        .enumerate()
    {
        let abs = s.slot_outlets.0 + li;
        if !seen_outlets.insert(r.outlet_ordinal) {
            return Err(PlanError::BadReference {
                table: "slot_outlets",
                row: abs as u32,
                field: "outlet_ordinal",
            });
        }
        check_local_range(
            r.param_args.start,
            r.param_args.len,
            n_args,
            "slot_outlets",
            abs,
            "param_args",
        )?;
    }
    for (li, r) in plan.slot_fills[DefSlices::range(s.slot_fills)]
        .iter()
        .enumerate()
    {
        let abs = s.slot_fills.0 + li;
        check_local_range(
            r.param_binders.start,
            r.param_binders.len,
            n_derives,
            "slot_fills",
            abs,
            "param_binders",
        )?;
        for b in r.param_binders.iter() {
            if plan.derives[s.derives.0 + b.0 as usize].kind != DeriveKind::SlotParam {
                return Err(PlanError::BadReference {
                    table: "slot_fills",
                    row: abs as u32,
                    field: "param_binders",
                });
            }
        }
    }
    for (li, r) in plan.component_event_bindings[DefSlices::range(s.component_event_bindings)]
        .iter()
        .enumerate()
    {
        let abs = s.component_event_bindings.0 + li;
        match r.kind {
            EventBindingKind::None => {
                if r.target_id != 0 {
                    return Err(PlanError::BadReference {
                        table: "component_event_bindings",
                        row: abs as u32,
                        field: "target_id",
                    });
                }
            }
            EventBindingKind::Action => {
                check_local_idx(
                    r.target_id,
                    n_actions,
                    "component_event_bindings",
                    abs,
                    "target_id",
                )?;
            }
            EventBindingKind::ForwardEvent => {
                if r.target_id >= def_row.events_end {
                    return Err(PlanError::BadReference {
                        table: "component_event_bindings",
                        row: abs as u32,
                        field: "target_id",
                    });
                }
            }
        }
        check_local_range(
            r.bound_args.start,
            r.bound_args.len,
            n_args,
            "component_event_bindings",
            abs,
            "bound_args",
        )?;
        check_local_range(
            r.param_map.start,
            r.param_map.len,
            n_ev_maps,
            "component_event_bindings",
            abs,
            "param_map",
        )?;
        if r.has_guard {
            check_code_field(
                plan,
                def_id,
                s,
                imp,
                r.guard_expr,
                "component_event_bindings",
                abs,
                "guard_expr",
            )?;
        } else if r.guard_expr.offset != 0 || r.guard_expr.len != 0 {
            return Err(PlanError::BadReference {
                table: "component_event_bindings",
                row: abs as u32,
                field: "guard_expr",
            });
        }
    }
    for (li, r) in plan.context_providers[DefSlices::range(s.context_providers)]
        .iter()
        .enumerate()
    {
        let abs = s.context_providers.0 + li;
        check_local_idx(r.region.0, n_regions, "context_providers", abs, "region")?;
        check_local_idx(
            r.value_derive.0,
            n_derives,
            "context_providers",
            abs,
            "value_derive",
        )?;
        if plan.regions[s.regions.0 + r.region.0 as usize].kind != RegionKind::WithContext {
            return Err(PlanError::BadReference {
                table: "context_providers",
                row: abs as u32,
                field: "region",
            });
        }
    }
    Ok(())
}

fn check_derive_topological(
    bytes: &[u8],
    local_derive: u32,
    abs_row: u32,
) -> Result<(), PlanError> {
    let mut r = Reader::new(bytes);
    while !r.is_empty() {
        let Ok(b) = r.u8() else { break };
        let Some(op) = Opcode::from_wire(b) else {
            break;
        };
        for operand in op.operands() {
            match operand {
                Operand::U8 | Operand::Enum(_) => {
                    let _ = r.u8();
                }
                Operand::U16 => {
                    let _ = r.u16();
                }
                Operand::U32 | Operand::Str => {
                    let _ = r.u32();
                }
                Operand::F64 => {
                    let _ = r.f64();
                }
                Operand::Idx(table) => {
                    if let Ok(v) = r.u32() {
                        if op == Opcode::LoadDerive && *table == "derives" && v >= local_derive {
                            return Err(PlanError::DeriveOrder {
                                row: abs_row,
                                dependency: v,
                            });
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

struct Bitmap {
    words: Vec<u64>,
    len: usize,
    seen: usize,
}

impl Bitmap {
    fn new(len: usize) -> Self {
        Self {
            words: vec![0u64; len.div_ceil(64)],
            len,
            seen: 0,
        }
    }

    fn mark(&mut self, idx: u32) -> bool {
        let i = idx as usize;
        if i >= self.len {
            return false;
        }
        let w = &mut self.words[i / 64];
        let b = 1u64 << (i % 64);
        if (*w & b) != 0 {
            return false;
        }
        *w |= b;
        self.seen += 1;
        true
    }

    fn all_seen(&self) -> bool {
        self.seen == self.len
    }

    fn first_missing(&self) -> u32 {
        for i in 0..self.len {
            if (self.words[i / 64] & (1u64 << (i % 64))) == 0 {
                return i as u32;
            }
        }
        0
    }
}

struct ViewFrame {
    kind: ViewKind,
    payload: u32,
    subtree_end: u32,
    child_count: u32,
}

/// Validate one def's 0-based def-relative pre-order `view` stream in `O(|def.view|)`.
pub fn validate_view_in_def(plan: &Plan, def_id: u32, s: &DefSlices) -> Result<(), PlanError> {
    let n_view = DefSlices::len(s.view) as u32;
    let bad = |local_idx: usize, field: &'static str| PlanError::BadReference {
        table: "view",
        row: (s.view.0 + local_idx) as u32,
        field,
    };
    let mut seen_nodes = Bitmap::new(DefSlices::len(s.nodes));
    let mut seen_regions = Bitmap::new(DefSlices::len(s.regions));
    let mut seen_arms = Bitmap::new(DefSlices::len(s.arms));
    let mut seen_uses = Bitmap::new(DefSlices::len(s.component_uses));
    let mut seen_fills = Bitmap::new(DefSlices::len(s.slot_fills));
    let mut seen_chrome = Bitmap::new(DefSlices::len(s.chrome_fills));
    let n_outlets = DefSlices::len(s.slot_outlets);

    let mut stack: Vec<ViewFrame> = Vec::new();
    let mut site_depth = 0usize;

    let check_pop = |frame: &ViewFrame| -> Result<(), PlanError> {
        if frame.kind != ViewKind::Region {
            return Ok(());
        }
        let reg = &plan.regions[s.regions.0 + frame.payload as usize];
        let ok = match reg.kind {
            RegionKind::When => (1..=2).contains(&frame.child_count),
            RegionKind::Each | RegionKind::CollectionEach | RegionKind::WithContext => {
                frame.child_count == 1
            }
            RegionKind::Match => frame.child_count >= 1,
        };
        if !ok {
            return Err(PlanError::RegionArms {
                region: (s.regions.0 as u32) + frame.payload,
                kind: reg.kind,
                arms: frame.child_count,
            });
        }
        Ok(())
    };

    for li in 0..(n_view as usize) {
        let i = li as u32;
        let row = plan.view.get(s.view.0 + li).expect("in bounds");
        while stack.last().is_some_and(|f| f.subtree_end <= i) {
            let popped = stack.pop().expect("non-empty");
            if matches!(popped.kind, ViewKind::Node | ViewKind::Region) {
                site_depth -= 1;
            }
            check_pop(&popped)?;
        }

        if row.subtree_end <= i || row.subtree_end > n_view {
            return Err(bad(li, "subtree_end"));
        }
        if let Some(top) = stack.last() {
            if row.subtree_end > top.subtree_end {
                return Err(bad(li, "subtree_end"));
            }
        }

        let allowed = match stack.last().map(|f| f.kind) {
            None => matches!(
                row.kind,
                ViewKind::Node
                    | ViewKind::Region
                    | ViewKind::ComponentUse
                    | ViewKind::SlotOutlet
                    | ViewKind::ChromeFill
            ),
            Some(ViewKind::Node | ViewKind::Arm | ViewKind::SlotFill | ViewKind::ChromeFill) => {
                matches!(
                    row.kind,
                    ViewKind::Node
                        | ViewKind::Region
                        | ViewKind::ComponentUse
                        | ViewKind::SlotOutlet
                )
            }
            Some(ViewKind::Region) => row.kind == ViewKind::Arm,
            Some(ViewKind::ComponentUse) => row.kind == ViewKind::SlotFill,
            Some(ViewKind::SlotOutlet) => matches!(
                row.kind,
                ViewKind::Node | ViewKind::Region | ViewKind::ComponentUse
            ),
        };
        if !allowed {
            return Err(bad(li, "kind"));
        }
        if let Some(top) = stack.last_mut() {
            top.child_count += 1;
        }

        match row.kind {
            ViewKind::Node => {
                if !seen_nodes.mark(row.payload) {
                    return Err(bad(li, "payload"));
                }
                if site_depth >= MAX_SITE_DEPTH {
                    return Err(PlanError::SiteTooDeep {
                        table: "nodes",
                        row: (s.nodes.0 as u32) + row.payload,
                    });
                }
                site_depth += 1;
            }
            ViewKind::Region => {
                if !seen_regions.mark(row.payload) {
                    return Err(bad(li, "payload"));
                }
                if site_depth >= MAX_SITE_DEPTH {
                    return Err(PlanError::SiteTooDeep {
                        table: "regions",
                        row: (s.regions.0 as u32) + row.payload,
                    });
                }
                site_depth += 1;
            }
            ViewKind::Arm => {
                if !seen_arms.mark(row.payload) {
                    return Err(bad(li, "payload"));
                }
                let parent_region = stack
                    .last()
                    .filter(|f| f.kind == ViewKind::Region)
                    .map(|f| f.payload)
                    .ok_or_else(|| bad(li, "kind"))?;
                let arm_row = &plan.arms[s.arms.0 + row.payload as usize];
                if arm_row.region.0 != parent_region {
                    return Err(PlanError::ArmOwner {
                        arm: (s.arms.0 as u32) + row.payload,
                    });
                }
            }
            ViewKind::ComponentUse => {
                if !seen_uses.mark(row.payload) {
                    return Err(bad(li, "payload"));
                }
            }
            ViewKind::SlotOutlet => {
                if (row.payload as usize) >= n_outlets {
                    return Err(bad(li, "payload"));
                }
            }
            ViewKind::SlotFill => {
                if !seen_fills.mark(row.payload) {
                    return Err(bad(li, "payload"));
                }
                // Verify the enclosing ComponentUse owns this SlotFill inside its slot_fills range.
                let parent_use = stack
                    .last()
                    .filter(|f| f.kind == ViewKind::ComponentUse)
                    .map(|f| f.payload)
                    .ok_or_else(|| bad(li, "kind"))?;
                let u = &plan.component_uses[s.component_uses.0 + parent_use as usize];
                if row.payload < u.slot_fills.start
                    || row.payload >= u.slot_fills.start + u.slot_fills.len
                {
                    return Err(bad(li, "payload"));
                }
            }
            ViewKind::ChromeFill => {
                if !seen_chrome.mark(row.payload) {
                    return Err(bad(li, "payload"));
                }
            }
        }

        if stack.len() >= MAX_SITE_DEPTH {
            return Err(PlanError::SiteTooDeep {
                table: "view",
                row: (s.view.0 + li) as u32,
            });
        }

        stack.push(ViewFrame {
            kind: row.kind,
            payload: row.payload,
            subtree_end: row.subtree_end,
            child_count: 0,
        });
    }

    while let Some(popped) = stack.pop() {
        check_pop(&popped)?;
    }

    if !seen_nodes.all_seen() {
        return Err(PlanError::BadReference {
            table: "nodes",
            row: (s.nodes.0 as u32) + seen_nodes.first_missing(),
            field: "view",
        });
    }
    if !seen_regions.all_seen() {
        return Err(PlanError::BadReference {
            table: "regions",
            row: (s.regions.0 as u32) + seen_regions.first_missing(),
            field: "view",
        });
    }
    if !seen_arms.all_seen() {
        return Err(PlanError::BadReference {
            table: "arms",
            row: (s.arms.0 as u32) + seen_arms.first_missing(),
            field: "view",
        });
    }
    if !seen_uses.all_seen() {
        return Err(PlanError::BadReference {
            table: "component_uses",
            row: (s.component_uses.0 as u32) + seen_uses.first_missing(),
            field: "view",
        });
    }
    if !seen_fills.all_seen() {
        return Err(PlanError::BadReference {
            table: "slot_fills",
            row: (s.slot_fills.0 as u32) + seen_fills.first_missing(),
            field: "view",
        });
    }
    if !seen_chrome.all_seen() {
        return Err(PlanError::BadReference {
            table: "chrome_fills",
            row: (s.chrome_fills.0 as u32) + seen_chrome.first_missing(),
            field: "view",
        });
    }
    let _ = def_id;
    Ok(())
}

/// Validate cross-def use arities, slot-fill outlet matching, and Kahn
/// topological longest-path DAG depth (`<= MAX_DEF_DEPTH = 16`).
pub(super) fn validate_pic_uses_and_dag(
    plan: &Plan,
    imports: &[DefImportsTable],
) -> Result<(), PlanError> {
    let n = plan.pic_defs.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indegree: Vec<usize> = vec![0; n];

    for caller in 0..n {
        let cs = DefSlices::of(plan, caller as u32).expect("valid def");
        let cimp = &imports[caller];
        for (li, u) in plan.component_uses[DefSlices::range(cs.component_uses)]
            .iter()
            .enumerate()
        {
            let abs_use = (cs.component_uses.0 + li) as u32;
            let callee = if caller == 0 {
                u.def.0 as usize
            } else {
                cimp.resolve(plan, ImportKind::Def, u.def.0)
                    .ok_or(PlanError::BadReference {
                        table: "component_uses",
                        row: abs_use,
                        field: "def",
                    })? as usize
            };
            if callee == 0 || callee >= n {
                return Err(PlanError::BadReference {
                    table: "component_uses",
                    row: abs_use,
                    field: "def",
                });
            }
            let callee_def = &plan.pic_defs[callee];
            let callee_slices = DefSlices::of(plan, callee as u32).expect("valid callee");
            if u.args.len != callee_def.props_end {
                return Err(PlanError::BadReference {
                    table: "component_uses",
                    row: abs_use,
                    field: "args",
                });
            }
            if u.event_bindings.len != callee_def.events_end {
                return Err(PlanError::BadReference {
                    table: "component_uses",
                    row: abs_use,
                    field: "event_bindings",
                });
            }
            // Validate every slot fill matches an outlet on `callee` with identical param count.
            let callee_outlets = &plan.slot_outlets[DefSlices::range(callee_slices.slot_outlets)];
            for fill_local in u.slot_fills.iter() {
                let abs_fill = cs.slot_fills.0 + fill_local.0 as usize;
                let fill = &plan.slot_fills[abs_fill];
                let Some(outlet) = callee_outlets
                    .iter()
                    .find(|o| o.outlet_ordinal == fill.callee_outlet_ordinal)
                else {
                    return Err(PlanError::BadReference {
                        table: "slot_fills",
                        row: abs_fill as u32,
                        field: "callee_outlet_ordinal",
                    });
                };
                if fill.param_binders.len != outlet.param_args.len {
                    return Err(PlanError::BadReference {
                        table: "slot_fills",
                        row: abs_fill as u32,
                        field: "param_binders",
                    });
                }
                if outlet.outlet_multi_mount {
                    check_fill_has_no_bare_id(plan, &cs, fill_local.0, abs_fill as u32)?;
                }
            }

            if !adj[caller].contains(&callee) {
                adj[caller].push(callee);
                indegree[callee] += 1;
            }
        }
    }

    // Kahn topological sort + longest-path DP from Root (0) and every exported def.
    let mut queue: Vec<usize> = (0..n).filter(|&d| indegree[d] == 0).collect();
    let mut topo: Vec<usize> = Vec::with_capacity(n);
    let mut head = 0usize;
    while head < queue.len() {
        let u = queue[head];
        head += 1;
        topo.push(u);
        for &v in &adj[u] {
            indegree[v] -= 1;
            if indegree[v] == 0 {
                queue.push(v);
            }
        }
    }
    if topo.len() != n {
        let cyclic = (0..n).find(|&d| indegree[d] > 0).unwrap_or(0) as u32;
        return Err(PlanError::ComponentCycle { def: cyclic });
    }

    // Longest-path DP seeded at Root (0) and every `exported == true` SDUI entry.
    let mut longest: Vec<Option<usize>> = vec![None; n];
    longest[0] = Some(0);
    for (di, d) in plan.pic_defs.iter().enumerate() {
        if d.exported {
            longest[di] = Some(0);
        }
    }
    for &u in &topo {
        let Some(du) = longest[u] else {
            continue;
        };
        for &v in &adj[u] {
            let cand = du + 1;
            if cand > MAX_DEF_DEPTH {
                return Err(PlanError::ComponentDepthExceeded {
                    def: v as u32,
                    depth: cand as u32,
                });
            }
            if longest[v].is_none_or(|cur| cand > cur) {
                longest[v] = Some(cand);
            }
        }
    }
    Ok(())
}

pub(super) fn validate_sdui_exports(plan: &Plan) -> Result<(), PlanError> {
    for (i, ex) in plan.sdui_exports.iter().enumerate() {
        let d = ex.def.0 as usize;
        if d == 0 || d >= plan.pic_defs.len() || !plan.pic_defs[d].exported {
            return Err(PlanError::BadReference {
                table: "sdui_exports",
                row: i as u32,
                field: "def",
            });
        }
        if ex.prop_names.len != plan.pic_defs[d].props_end {
            return Err(PlanError::BadReference {
                table: "sdui_exports",
                row: i as u32,
                field: "prop_names",
            });
        }
    }
    Ok(())
}

/// Reject bare `#id` (`PropId::Id = 44`) anchors inside any `SlotFill` targeting a
/// callee outlet marked `outlet_multi_mount == true` (`LLP 1229.003` D3.3 / S2(f)).
fn check_fill_has_no_bare_id(
    plan: &Plan,
    cs: &DefSlices,
    fill_local: u32,
    abs_fill: u32,
) -> Result<(), PlanError> {
    let n_view = DefSlices::len(cs.view);
    for li in 0..n_view {
        let row = plan.view.get(cs.view.0 + li).expect("in bounds");
        if row.kind == ViewKind::SlotFill && row.payload == fill_local {
            let end = row.subtree_end as usize;
            for child_li in (li + 1)..end {
                let child = plan.view.get(cs.view.0 + child_li).expect("in bounds");
                if child.kind == ViewKind::Node {
                    let node = plan
                        .nodes
                        .get(cs.nodes.0 + child.payload as usize)
                        .expect("in bounds");
                    for bi in 0..(node.bindings.len as usize) {
                        let b = plan
                            .bindings
                            .get(cs.bindings.0 + node.bindings.start as usize + bi)
                            .expect("in bounds");
                        if b.kind == BindingKind::Prop && b.id == KERNEL_PROP_ID {
                            return Err(PlanError::BadReference {
                                table: "slot_fills",
                                row: abs_fill,
                                field: "outlet_multi_mount",
                            });
                        }
                    }
                }
            }
            break;
        }
    }
    Ok(())
}
