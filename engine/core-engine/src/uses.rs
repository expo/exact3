//! Expand compiled-once `component_defs` / `component_uses` into a flat runtime [`Plan`]
//! while keeping the authored plan and node/region origin mapping for development queries
//! (`Mounted.use_id`, `DevelopmentLocations`, `style_trace`, `excluded`). Non-`no_std` only.
#![cfg(not(exact_core_no_std))]

use exact_core_plan::PlanRef;
use exact_plan::{
    build_view_from_upward, ActionsId, ActionsRow, ArgsId, ArgsRange, ArgsRow, ArmsId, ArmsRow,
    BindingsRange, BindingsRow, Code, ComponentUsesId, DerivesId, DerivesRow, HandlersRange,
    HandlersRow, LooksRow, NodesId, Opcode, Operand, Plan, PlanView, RegionsId, Rows,
    SitePlacement, SlotsId, SlotsRow, SurfaceArgsRange, SurfaceArgsRow, SurfacesId, SurfacesRow,
    WritesRange, WritesRow,
};
use std::collections::HashMap;

/// Maps expanded runtime plan indices back to the authored unexpanded plan and call sites.
pub(super) struct PlanOrigin {
    pub(super) authored: PlanRef,
    pub(super) nodes: Vec<(NodesId, Option<u32>)>,
    #[cfg_attr(not(feature = "development"), allow(dead_code))]
    pub(super) actions: Vec<ActionsId>,
}

impl PlanOrigin {
    pub(super) fn node(&self, expanded: u32) -> (NodesId, Option<u32>) {
        self.nodes
            .get(expanded as usize)
            .copied()
            .unwrap_or((NodesId(expanded), None))
    }

    #[cfg_attr(not(feature = "development"), allow(dead_code))]
    pub(super) fn action(&self, expanded: u32) -> u32 {
        self.actions
            .get(expanded as usize)
            .map_or(expanded, |id| id.0)
    }
}

/// If `authored` declares `component_defs` or `component_uses`, expand them into a flat
/// runtime plan and return `(expanded, Some(origin))`; otherwise return `(authored, None)`.
pub(super) fn expand(authored: PlanRef) -> (PlanRef, Option<PlanOrigin>) {
    if !authored.pic_defs.is_empty()
        || (authored.component_defs.is_empty() && authored.component_uses.is_empty())
    {
        return (authored, None);
    }
    let p = &*authored;
    let view = PlanView::new(p);
    let (node_def, region_def, _arm_def, slot_def, derive_def) = classify_defs(p, &view);

    let mut out = p.clone();
    out.router = None;
    out.locale = None;
    out.format = None;
    out.slots.clear();
    out.derives.clear();
    out.args.clear();
    out.actions.clear();
    out.writes.clear();
    out.regions.clear();
    out.arms.clear();
    out.surface_args.clear();
    out.surfaces.clear();
    out.nodes.to_mut().clear();
    out.view = Rows::default();
    out.bindings.to_mut().clear();
    out.looks.clear();
    out.handlers.clear();
    out.component_defs.clear();
    out.component_uses.clear();

    let mut region_placements: Vec<(SitePlacement, Vec<ArmsId>)> = Vec::new();
    let mut node_placements: Vec<SitePlacement> = Vec::new();
    let mut origin_nodes: Vec<(NodesId, Option<u32>)> = Vec::with_capacity(p.nodes.len());
    let mut origin_actions: Vec<ActionsId> =
        (0..p.actions.len()).map(|i| ActionsId(i as u32)).collect();

    // 1. Dense maps for non-def (main-tree) rows.
    let mut main_slot = vec![None; p.slots.len()];
    for (i, _) in p.slots.iter().enumerate() {
        if slot_def[i].is_none() {
            main_slot[i] = Some(SlotsId(out.slots.len() as u32));
            out.slots.push(p.slots[i].clone());
        }
    }
    let mut main_derive = vec![None; p.derives.len()];
    for (i, _) in p.derives.iter().enumerate() {
        if derive_def[i].is_none() {
            main_derive[i] = Some(DerivesId(out.derives.len() as u32));
            out.derives.push(p.derives[i].clone());
        }
    }
    let mut main_region = vec![None; p.regions.len()];
    let mut main_arm = vec![None; p.arms.len()];
    for (i, row) in p.regions.iter().enumerate() {
        if region_def[i].is_none() {
            let old_r = RegionsId(i as u32);
            let new_r = RegionsId(out.regions.len() as u32);
            main_region[i] = Some(new_r);
            let mut new_arms = Vec::new();
            for &old_a in view.region_arms(old_r) {
                let new_a = ArmsId(out.arms.len() as u32);
                main_arm[old_a.0 as usize] = Some(new_a);
                out.arms.push(ArmsRow { region: new_r });
                new_arms.push(new_a);
            }
            out.regions.push(row.clone());
            region_placements.push((
                SitePlacement {
                    parent: None,
                    arm: None,
                    order: view.region_order(old_r),
                },
                new_arms,
            ));
        }
    }
    let mut main_node = vec![None; p.nodes.len()];
    for (i, row) in p.nodes.iter().enumerate() {
        if node_def[i].is_none() {
            let old_n = NodesId(i as u32);
            let new_n = NodesId(out.nodes.len() as u32);
            main_node[i] = Some(new_n);
            origin_nodes.push((old_n, None));
            out.nodes.to_mut().push(row.clone());
            node_placements.push(SitePlacement {
                parent: None,
                arm: None,
                order: view.node_order(old_n),
            });
        }
    }

    // Remap header & top-level table slot/derive/node references.
    let map_main_slot = |s: SlotsId| main_slot[s.0 as usize].unwrap_or(s);
    let map_main_derive = |d: DerivesId| main_derive[d.0 as usize].unwrap_or(d);
    let map_main_arm = |a: ArmsId| main_arm[a.0 as usize].unwrap_or(a);
    let map_main_node = |n: NodesId| main_node[n.0 as usize].unwrap_or(n);

    out.router = p.router.map(map_main_slot);
    out.locale = p.locale.map(map_main_slot);
    out.format = p.format.map(map_main_slot);
    for m in &mut out.mutations {
        m.slot = map_main_slot(m.slot);
    }
    for g in &mut out.route_guards {
        g.hold_slot = g.hold_slot.map(map_main_slot);
        g.predicate = rewrite_code(
            p,
            &mut out.code,
            g.predicate,
            &|s| map_main_slot(s),
            &|d| map_main_derive(d),
            &|_| None,
        );
    }
    for t in &mut out.tools {
        t.returns = t.returns.map(map_main_derive);
        t.fails = t.fails.map(map_main_derive);
        t.available = t.available.map(map_main_derive);
    }
    for a in &mut out.activity_slots {
        a.root = map_main_node(a.root);
    }
    for s in &mut out.slots {
        s.owner = s.owner.map(map_main_arm);
        s.init = rewrite_code(
            p,
            &mut out.code,
            s.init,
            &|s| map_main_slot(s),
            &|d| map_main_derive(d),
            &|_| None,
        );
    }
    for d in &mut out.derives {
        d.owner = d.owner.map(map_main_arm);
        d.body = rewrite_code(
            p,
            &mut out.code,
            d.body,
            &|s| map_main_slot(s),
            &|d| map_main_derive(d),
            &|_| None,
        );
    }
    for i in 0..p.resources.len() {
        let args = copy_args(
            p,
            &mut out,
            p.resources[i].args,
            &|s| map_main_slot(s),
            &|d| map_main_derive(d),
            &|_| None,
        );
        let each = copy_args(
            p,
            &mut out,
            p.resources[i].each,
            &|s| map_main_slot(s),
            &|d| map_main_derive(d),
            &|_| None,
        );
        let gate = copy_args(
            p,
            &mut out,
            p.resources[i].gate,
            &|s| map_main_slot(s),
            &|d| map_main_derive(d),
            &|_| None,
        );
        out.resources[i].args = args;
        out.resources[i].each = each;
        out.resources[i].gate = gate;
    }
    for t in &mut out.timers {
        t.gate = rewrite_code(
            p,
            &mut out.code,
            t.gate,
            &|s| map_main_slot(s),
            &|d| map_main_derive(d),
            &|_| None,
        );
        t.key = rewrite_code(
            p,
            &mut out.code,
            t.key,
            &|s| map_main_slot(s),
            &|d| map_main_derive(d),
            &|_| None,
        );
    }
    for s in &mut out.sequences {
        for field in [
            &mut s.gate,
            &mut s.key,
            &mut s.tracks,
            &mut s.bpm,
            &mut s.from,
            &mut s.count_in,
            &mut s.clock,
            &mut s.clock_out,
        ] {
            *field = rewrite_code(
                p,
                &mut out.code,
                *field,
                &|s| map_main_slot(s),
                &|d| map_main_derive(d),
                &|_| None,
            );
        }
    }

    // Keep all actions at their original indices (actions touching def slots/derives will also be
    // cloned per use when referenced by a def handler).
    for action in &p.actions {
        let start = out.writes.len() as u32;
        for w in action.writes.iter() {
            let slot = p.write(w).slot;
            if let Some(mapped) = main_slot[slot.0 as usize] {
                out.writes.push(WritesRow { slot: mapped });
            }
        }
        let len = out.writes.len() as u32 - start;
        let body = if action_uses_def(p, action, &slot_def, &derive_def) {
            // Template action owned by a component def; only its per-use clones execute.
            let off = out.code.len() as u32;
            out.code.to_mut().push(Opcode::Return as u8);
            Code {
                offset: off,
                len: 1,
            }
        } else {
            rewrite_code(
                p,
                &mut out.code,
                action.body,
                &|s| map_main_slot(s),
                &|d| map_main_derive(d),
                &|_| None,
            )
        };
        out.actions.push(ActionsRow {
            name: action.name,
            params: action.params,
            writes: WritesRange { start, len },
            body,
        });
    }

    // Remap main-tree regions and nodes.
    for (i, row) in p.regions.iter().enumerate() {
        if let Some(new_r) = main_region[i] {
            let subject = rewrite_code(
                p,
                &mut out.code,
                row.subject,
                &|s| map_main_slot(s),
                &|d| map_main_derive(d),
                &|_| None,
            );
            let key = rewrite_code(
                p,
                &mut out.code,
                row.key,
                &|s| map_main_slot(s),
                &|d| map_main_derive(d),
                &|_| None,
            );
            let old_r = RegionsId(i as u32);
            let dst = &mut out.regions[new_r.0 as usize];
            dst.subject = subject;
            dst.key = key;
            region_placements[new_r.0 as usize].0.parent =
                view.region_parent(old_r).map(map_main_node);
            region_placements[new_r.0 as usize].0.arm = view.region_arm(old_r).map(map_main_arm);
        }
    }
    let mut looks_by_node: HashMap<u32, Vec<&LooksRow>> = HashMap::new();
    for look in &p.looks {
        looks_by_node.entry(look.node.0).or_default().push(look);
    }
    for (i, row) in p.nodes.iter().enumerate() {
        if let Some(new_n) = main_node[i] {
            let bindings = copy_bindings(
                p,
                &mut out,
                row.bindings,
                &|s| map_main_slot(s),
                &|d| map_main_derive(d),
                &|_| None,
            );
            let handlers = copy_handlers(
                p,
                &mut out,
                row.handlers,
                &|a| a,
                &|s| map_main_slot(s),
                &|d| map_main_derive(d),
                &|_| None,
            );
            let surface = row.surface.map(|sid| {
                copy_surface(
                    p,
                    &mut out,
                    sid,
                    &|s| map_main_slot(s),
                    &|d| map_main_derive(d),
                    &|_| None,
                )
            });
            let old_n = NodesId(i as u32);
            let dst = &mut out.nodes.to_mut()[new_n.0 as usize];
            dst.bindings = bindings;
            dst.handlers = handlers;
            dst.surface = surface;
            node_placements[new_n.0 as usize].parent = view.node_parent(old_n).map(map_main_node);
            node_placements[new_n.0 as usize].arm = view.node_arm(old_n).map(map_main_arm);
            if let Some(looks) = looks_by_node.get(&(i as u32)) {
                for look in looks {
                    let lb = copy_bindings(
                        p,
                        &mut out,
                        look.bindings,
                        &|s| map_main_slot(s),
                        &|d| map_main_derive(d),
                        &|_| None,
                    );
                    out.looks.push(LooksRow {
                        node: new_n,
                        state: look.state,
                        bindings: lb,
                    });
                }
            }
        }
    }

    // Pre-group def rows once so expanding N uses is O(sum(use_size)).
    let num_defs = p.component_defs.len();
    let mut def_regions_list = vec![Vec::<RegionsId>::new(); num_defs];
    let mut def_nodes_list = vec![Vec::<NodesId>::new(); num_defs];
    let mut def_slots_list = vec![Vec::<SlotsId>::new(); num_defs];
    let mut def_other_derives = vec![Vec::<DerivesId>::new(); num_defs];
    for (i, d) in region_def.iter().enumerate() {
        if let Some(di) = *d {
            let carrier = p.arm(p.component_defs[di].arm).region;
            if RegionsId(i as u32) != carrier {
                def_regions_list[di].push(RegionsId(i as u32));
            }
        }
    }
    for (i, d) in node_def.iter().enumerate() {
        if let Some(di) = *d {
            def_nodes_list[di].push(NodesId(i as u32));
        }
    }
    for (i, d) in slot_def.iter().enumerate() {
        if let Some(di) = *d {
            def_slots_list[di].push(SlotsId(i as u32));
        }
    }
    for (i, d) in derive_def.iter().enumerate() {
        if let Some(di) = *d {
            let props = p.component_defs[di].props;
            let id = i as u32;
            if !(id >= props.start && id < props.start + props.len) {
                def_other_derives[di].push(DerivesId(id));
            }
        }
    }

    // 2. Expand each component use into the main tree.
    for (use_idx, u_row) in p.component_uses.iter().enumerate() {
        let old_u = ComponentUsesId(use_idx as u32);
        let di = u_row.def.0 as usize;
        let def = &p.component_defs[di];
        let def_arm = def.arm;
        let attach_parent = view.component_use_parent(old_u).map(map_main_node);
        let attach_arm = view.component_use_arm(old_u).map(map_main_arm);
        let attach_order = view.component_use_order(old_u);

        let mut use_region: HashMap<u32, RegionsId> = HashMap::new();
        let mut use_arm: HashMap<u32, ArmsId> = HashMap::new();
        let mut use_node: HashMap<u32, NodesId> = HashMap::new();
        let mut use_slot: HashMap<u32, SlotsId> = HashMap::new();
        let mut use_derive: HashMap<u32, DerivesId> = HashMap::new();
        let mut prop_literal: HashMap<u32, Code> = HashMap::new();
        let mut use_action: HashMap<u32, ActionsId> = HashMap::new();

        // Allocate inner regions & their arms.
        for &old_r in &def_regions_list[di] {
            let row = p.region(old_r);
            let new_r = RegionsId(out.regions.len() as u32);
            use_region.insert(old_r.0, new_r);
            let mut new_arms = Vec::new();
            for &old_a in view.region_arms(old_r) {
                let new_a = ArmsId(out.arms.len() as u32);
                use_arm.insert(old_a.0, new_a);
                out.arms.push(ArmsRow { region: new_r });
                new_arms.push(new_a);
            }
            out.regions.push(row.clone());
            region_placements.push((
                SitePlacement {
                    parent: None,
                    arm: None,
                    order: 0,
                },
                new_arms,
            ));
        }
        // Allocate nodes.
        for &old_n in &def_nodes_list[di] {
            let new_n = NodesId(out.nodes.len() as u32);
            use_node.insert(old_n.0, new_n);
            origin_nodes.push((old_n, Some(ComponentUsesId(use_idx as u32).0)));
            out.nodes.to_mut().push(p.node(old_n).clone());
            node_placements.push(SitePlacement {
                parent: None,
                arm: None,
                order: 0,
            });
        }
        // Allocate local slots.
        for &old_s in &def_slots_list[di] {
            let row = p.slot(old_s);
            let new_s = SlotsId(out.slots.len() as u32);
            use_slot.insert(old_s.0, new_s);
            let owner = if row.owner == Some(def_arm) {
                attach_arm
            } else {
                row.owner.and_then(|a| use_arm.get(&a.0).copied())
            };
            let mut cloned = row.clone();
            cloned.owner = owner;
            if owner.is_some() {
                cloned.late = false;
            }
            out.slots.push(cloned);
        }
        // Allocate prop derives from this use's args.
        for k in 0..def.props.len {
            let old_d = DerivesId(def.props.start + k);
            let arg_expr = p.arg(ArgsId(u_row.args.start + k)).expr;
            let rewritten = rewrite_code(
                p,
                &mut out.code,
                arg_expr,
                &|s| map_main_slot(s),
                &|d| map_main_derive(d),
                &|_| None,
            );
            if is_pure_literal(&out.code, rewritten) {
                prop_literal.insert(old_d.0, rewritten);
            }
            let new_d = DerivesId(out.derives.len() as u32);
            use_derive.insert(old_d.0, new_d);
            let old_row = p.derive(old_d);
            let scoped = attach_arm.is_some()
                && code_uses_scope(&out.code, rewritten, &out.slots, &out.derives);
            out.derives.push(DerivesRow {
                name: old_row.name,
                ty: old_row.ty,
                body: rewritten,
                owner: if scoped { attach_arm } else { None },
                unsettled: scoped,
                kind: old_row.kind,
            });
        }
        // Allocate non-prop def derives.
        for &old_d in &def_other_derives[di] {
            let old_row = p.derive(old_d);
            let new_d = DerivesId(out.derives.len() as u32);
            use_derive.insert(old_d.0, new_d);
            let owner = if old_row.owner == Some(def_arm) {
                attach_arm
            } else {
                old_row.owner.and_then(|a| use_arm.get(&a.0).copied())
            };
            let mut cloned = old_row.clone();
            cloned.owner = owner;
            cloned.unsettled = owner.is_some() || old_row.unsettled;
            out.derives.push(cloned);
        }

        let map_slot = |s: SlotsId| {
            use_slot
                .get(&s.0)
                .copied()
                .unwrap_or_else(|| map_main_slot(s))
        };
        let map_derive = |d: DerivesId| {
            use_derive
                .get(&d.0)
                .copied()
                .unwrap_or_else(|| map_main_derive(d))
        };
        let inline_lit = |d: DerivesId| prop_literal.get(&d.0).copied();

        // Populate rewritten bodies for slots, non-prop derives, regions, and nodes.
        for &old_s in &def_slots_list[di] {
            let new_s = use_slot[&old_s.0];
            let init = rewrite_code(
                p,
                &mut out.code,
                p.slot(old_s).init,
                &map_slot,
                &map_derive,
                &inline_lit,
            );
            out.slots[new_s.0 as usize].init = init;
        }
        for &old_d in &def_other_derives[di] {
            let new_d = use_derive[&old_d.0];
            let body = rewrite_code(
                p,
                &mut out.code,
                p.derive(old_d).body,
                &map_slot,
                &map_derive,
                &inline_lit,
            );
            out.derives[new_d.0 as usize].body = body;
        }
        for &old_r in &def_regions_list[di] {
            let row = p.region(old_r);
            let new_r = use_region[&old_r.0];
            let old_parent = view.region_parent(old_r);
            let old_arm = view.region_arm(old_r);
            let old_order = view.region_order(old_r);
            let (parent, arm, order) = if old_parent.is_none() && old_arm == Some(def_arm) {
                (attach_parent, attach_arm, attach_order)
            } else {
                (
                    old_parent.and_then(|n| use_node.get(&n.0).copied()),
                    old_arm.and_then(|a| {
                        if a == def_arm {
                            attach_arm
                        } else {
                            use_arm.get(&a.0).copied()
                        }
                    }),
                    old_order,
                )
            };
            let subject = rewrite_code(
                p,
                &mut out.code,
                row.subject,
                &map_slot,
                &map_derive,
                &inline_lit,
            );
            let key = rewrite_code(
                p,
                &mut out.code,
                row.key,
                &map_slot,
                &map_derive,
                &inline_lit,
            );
            let dst = &mut out.regions[new_r.0 as usize];
            dst.subject = subject;
            dst.key = key;
            region_placements[new_r.0 as usize].0 = SitePlacement { parent, arm, order };
        }
        for &old_n in &def_nodes_list[di] {
            let row = p.node(old_n);
            let new_n = use_node[&old_n.0];
            let old_parent = view.node_parent(old_n);
            let old_arm = view.node_arm(old_n);
            let old_order = view.node_order(old_n);
            let (parent, arm, order) = if old_parent.is_none() && old_arm == Some(def_arm) {
                (attach_parent, attach_arm, attach_order)
            } else {
                (
                    old_parent.and_then(|n| use_node.get(&n.0).copied()),
                    old_arm.and_then(|a| {
                        if a == def_arm {
                            attach_arm
                        } else {
                            use_arm.get(&a.0).copied()
                        }
                    }),
                    old_order,
                )
            };
            let bindings = copy_bindings(
                p,
                &mut out,
                row.bindings,
                &map_slot,
                &map_derive,
                &inline_lit,
            );
            // Clone any def-local action referenced by this node's handlers.
            for h_id in row.handlers.iter() {
                let act_id = p.handler(h_id).action;
                if !use_action.contains_key(&act_id.0)
                    && action_uses_def(p, p.action(act_id), &slot_def, &derive_def)
                {
                    let act = p.action(act_id);
                    let w_start = out.writes.len() as u32;
                    for w in act.writes.iter() {
                        out.writes.push(WritesRow {
                            slot: map_slot(p.write(w).slot),
                        });
                    }
                    let w_len = out.writes.len() as u32 - w_start;
                    let body = rewrite_code(
                        p,
                        &mut out.code,
                        act.body,
                        &map_slot,
                        &map_derive,
                        &inline_lit,
                    );
                    let new_a = ActionsId(out.actions.len() as u32);
                    origin_actions.push(act_id);
                    out.actions.push(ActionsRow {
                        name: act.name,
                        params: act.params,
                        writes: WritesRange {
                            start: w_start,
                            len: w_len,
                        },
                        body,
                    });
                    use_action.insert(act_id.0, new_a);
                }
            }
            let handlers = copy_handlers(
                p,
                &mut out,
                row.handlers,
                &|a| use_action.get(&a.0).copied().unwrap_or(a),
                &map_slot,
                &map_derive,
                &inline_lit,
            );
            let surface = row
                .surface
                .map(|sid| copy_surface(p, &mut out, sid, &map_slot, &map_derive, &inline_lit));
            let dst = &mut out.nodes.to_mut()[new_n.0 as usize];
            dst.bindings = bindings;
            dst.handlers = handlers;
            dst.surface = surface;
            node_placements[new_n.0 as usize] = SitePlacement { parent, arm, order };
            if let Some(looks) = looks_by_node.get(&old_n.0) {
                for look in looks {
                    let lb = copy_bindings(
                        p,
                        &mut out,
                        look.bindings,
                        &map_slot,
                        &map_derive,
                        &inline_lit,
                    );
                    out.looks.push(LooksRow {
                        node: new_n,
                        state: look.state,
                        bindings: lb,
                    });
                }
            }
        }
    }

    out.view = Rows::from(build_view_from_upward(
        &node_placements,
        &region_placements,
        &[],
    ));
    out.looks.sort_by_key(|l| (l.node.0, l.state));
    (
        PlanRef::new(out),
        Some(PlanOrigin {
            authored,
            nodes: origin_nodes,
            actions: origin_actions,
        }),
    )
}

#[allow(clippy::type_complexity)]
fn classify_defs(
    p: &Plan,
    view: &PlanView,
) -> (
    Vec<Option<usize>>,
    Vec<Option<usize>>,
    Vec<Option<usize>>,
    Vec<Option<usize>>,
    Vec<Option<usize>>,
) {
    let mut carrier_def: HashMap<u32, usize> = HashMap::new();
    for (di, d) in p.component_defs.iter().enumerate() {
        carrier_def.insert(p.arm(d.arm).region.0, di);
    }
    let owner_of = |mut node: Option<NodesId>, mut arm: Option<ArmsId>| -> Option<usize> {
        loop {
            if let Some(n) = node {
                (node, arm) = (view.node_parent(n), view.node_arm(n));
            } else if let Some(a) = arm {
                let r = p.arm(a).region;
                if let Some(&di) = carrier_def.get(&r.0) {
                    return Some(di);
                }
                (node, arm) = (view.region_parent(r), view.region_arm(r));
            } else {
                return None;
            }
        }
    };
    let region_def: Vec<Option<usize>> = (0..p.regions.len())
        .map(|i| {
            let rid = RegionsId(i as u32);
            carrier_def
                .get(&(i as u32))
                .copied()
                .or_else(|| owner_of(view.region_parent(rid), view.region_arm(rid)))
        })
        .collect();
    let arm_def: Vec<Option<usize>> = p
        .arms
        .iter()
        .map(|a| region_def[a.region.0 as usize])
        .collect();
    let node_def: Vec<Option<usize>> = (0..p.nodes.len())
        .map(|i| {
            let nid = NodesId(i as u32);
            owner_of(view.node_parent(nid), view.node_arm(nid))
        })
        .collect();
    let slot_def: Vec<Option<usize>> = p
        .slots
        .iter()
        .map(|s| s.owner.and_then(|a| arm_def[a.0 as usize]))
        .collect();
    let derive_def: Vec<Option<usize>> = p
        .derives
        .iter()
        .map(|d| d.owner.and_then(|a| arm_def[a.0 as usize]))
        .collect();
    (node_def, region_def, arm_def, slot_def, derive_def)
}

fn action_uses_def(
    p: &Plan,
    action: &ActionsRow,
    slot_def: &[Option<usize>],
    derive_def: &[Option<usize>],
) -> bool {
    if action
        .writes
        .iter()
        .any(|w| slot_def[p.write(w).slot.0 as usize].is_some())
    {
        return true;
    }
    let bytes = p.code(action.body);
    let mut pos = 0;
    while pos < bytes.len() {
        let Some(op) = Opcode::from_wire(bytes[pos]) else {
            break;
        };
        pos += 1;
        let ops = op.operands();
        if matches!(op, Opcode::LoadSlot | Opcode::StoreSlot) && pos + 4 <= bytes.len() {
            let idx = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            if slot_def.get(idx).copied().flatten().is_some() {
                return true;
            }
        } else if op == Opcode::LoadDerive && pos + 4 <= bytes.len() {
            let idx = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            if derive_def.get(idx).copied().flatten().is_some() {
                return true;
            }
        }
        pos += operands_width(ops);
    }
    false
}

fn operands_width(ops: &[Operand]) -> usize {
    ops.iter()
        .map(|o| match o {
            Operand::U8 | Operand::Enum(_) => 1,
            Operand::U16 => 2,
            Operand::U32 | Operand::Str | Operand::Idx(_) => 4,
            Operand::F64 => 8,
        })
        .sum()
}

fn is_pure_literal(pool: &[u8], code: Code) -> bool {
    let bytes = &pool[code.offset as usize..(code.offset + code.len) as usize];
    let Some(&first) = bytes.first() else {
        return false;
    };
    let Some(op) = Opcode::from_wire(first) else {
        return false;
    };
    let expected = match op {
        Opcode::Str | Opcode::Number | Opcode::Bool | Opcode::Unit | Opcode::None => {
            1 + operands_width(op.operands())
        }
        _ => return false,
    };
    bytes.len() == expected + 1 && bytes[expected] == Opcode::Return as u8
}

fn code_uses_scope(pool: &[u8], code: Code, slots: &[SlotsRow], derives: &[DerivesRow]) -> bool {
    let bytes = &pool[code.offset as usize..(code.offset + code.len) as usize];
    let mut pos = 0;
    while pos < bytes.len() {
        let Some(op) = Opcode::from_wire(bytes[pos]) else {
            break;
        };
        let arg_pos = pos + 1;
        let width = operands_width(op.operands());
        match op {
            Opcode::LoadItem | Opcode::LoadIndex | Opcode::LoadBound => return true,
            Opcode::LoadSlot | Opcode::StoreSlot if arg_pos + 4 <= bytes.len() => {
                let idx =
                    u32::from_le_bytes(bytes[arg_pos..arg_pos + 4].try_into().unwrap()) as usize;
                if slots.get(idx).is_some_and(|s| s.owner.is_some()) {
                    return true;
                }
            }
            Opcode::LoadDerive if arg_pos + 4 <= bytes.len() => {
                let idx =
                    u32::from_le_bytes(bytes[arg_pos..arg_pos + 4].try_into().unwrap()) as usize;
                if derives.get(idx).is_some_and(|d| d.owner.is_some()) {
                    return true;
                }
            }
            _ => {}
        }
        pos = arg_pos + width;
    }
    false
}

fn rewrite_code(
    p: &Plan,
    pool: &mut std::borrow::Cow<'static, [u8]>,
    code: Code,
    map_slot: &dyn Fn(SlotsId) -> SlotsId,
    map_derive: &dyn Fn(DerivesId) -> DerivesId,
    inline_lit: &dyn Fn(DerivesId) -> Option<Code>,
) -> Code {
    let bytes = p.code(code);
    // Single `LoadDerive(d); Return` where `d` is bound to a literal argument -> inline directly.
    if bytes.len() == 6 && bytes[0] == Opcode::LoadDerive as u8 && bytes[5] == Opcode::Return as u8
    {
        let idx = u32::from_le_bytes(bytes[1..5].try_into().unwrap());
        if let Some(lit) = inline_lit(DerivesId(idx)) {
            return lit;
        }
    }
    let mut patched: Option<Vec<u8>> = None;
    let mut pos = 0;
    while pos < bytes.len() {
        let Some(op) = Opcode::from_wire(bytes[pos]) else {
            break;
        };
        let arg_pos = pos + 1;
        let ops = op.operands();
        let width = operands_width(ops);
        if matches!(op, Opcode::LoadSlot | Opcode::StoreSlot) && arg_pos + 4 <= bytes.len() {
            let old = u32::from_le_bytes(bytes[arg_pos..arg_pos + 4].try_into().unwrap());
            let new = map_slot(SlotsId(old)).0;
            if new != old {
                let buf = patched.get_or_insert_with(|| bytes.to_vec());
                buf[arg_pos..arg_pos + 4].copy_from_slice(&new.to_le_bytes());
            }
        } else if op == Opcode::LoadDerive && arg_pos + 4 <= bytes.len() {
            let old = u32::from_le_bytes(bytes[arg_pos..arg_pos + 4].try_into().unwrap());
            let new = map_derive(DerivesId(old)).0;
            if new != old {
                let buf = patched.get_or_insert_with(|| bytes.to_vec());
                buf[arg_pos..arg_pos + 4].copy_from_slice(&new.to_le_bytes());
            }
        }
        pos = arg_pos + width;
    }
    match patched {
        None => code,
        Some(buf) => {
            let pool = pool.to_mut();
            let offset = pool.len() as u32;
            let len = buf.len() as u32;
            pool.extend_from_slice(&buf);
            Code { offset, len }
        }
    }
}

fn copy_args(
    p: &Plan,
    out: &mut Plan,
    range: ArgsRange,
    map_slot: &dyn Fn(SlotsId) -> SlotsId,
    map_derive: &dyn Fn(DerivesId) -> DerivesId,
    inline_lit: &dyn Fn(DerivesId) -> Option<Code>,
) -> ArgsRange {
    let start = out.args.len() as u32;
    for a in range.iter() {
        let expr = rewrite_code(
            p,
            &mut out.code,
            p.arg(a).expr,
            map_slot,
            map_derive,
            inline_lit,
        );
        out.args.push(ArgsRow { expr });
    }
    ArgsRange {
        start,
        len: out.args.len() as u32 - start,
    }
}

fn copy_bindings(
    p: &Plan,
    out: &mut Plan,
    range: BindingsRange,
    map_slot: &dyn Fn(SlotsId) -> SlotsId,
    map_derive: &dyn Fn(DerivesId) -> DerivesId,
    inline_lit: &dyn Fn(DerivesId) -> Option<Code>,
) -> BindingsRange {
    let start = out.bindings.len() as u32;
    for b_id in range.iter() {
        let b = p.binding(b_id);
        let expr = rewrite_code(p, &mut out.code, b.expr, map_slot, map_derive, inline_lit);
        out.bindings.to_mut().push(BindingsRow {
            kind: b.kind,
            id: b.id,
            expr,
            written: b.written,
        });
    }
    BindingsRange {
        start,
        len: out.bindings.len() as u32 - start,
    }
}

fn copy_handlers(
    p: &Plan,
    out: &mut Plan,
    range: HandlersRange,
    map_action: &dyn Fn(ActionsId) -> ActionsId,
    map_slot: &dyn Fn(SlotsId) -> SlotsId,
    map_derive: &dyn Fn(DerivesId) -> DerivesId,
    inline_lit: &dyn Fn(DerivesId) -> Option<Code>,
) -> HandlersRange {
    let start = out.handlers.len() as u32;
    for h_id in range.iter() {
        let h = p.handler(h_id);
        let args = copy_args(p, out, h.args, map_slot, map_derive, inline_lit);
        out.handlers.push(HandlersRow {
            event: h.event,
            action: map_action(h.action),
            args,
        });
    }
    HandlersRange {
        start,
        len: out.handlers.len() as u32 - start,
    }
}

fn copy_surface(
    p: &Plan,
    out: &mut Plan,
    sid: SurfacesId,
    map_slot: &dyn Fn(SlotsId) -> SlotsId,
    map_derive: &dyn Fn(DerivesId) -> DerivesId,
    inline_lit: &dyn Fn(DerivesId) -> Option<Code>,
) -> SurfacesId {
    let s = p.surface(sid);
    let start = out.surface_args.len() as u32;
    for a_id in s.args.iter() {
        let a = p.surface_arg(a_id);
        let expr = rewrite_code(p, &mut out.code, a.expr, map_slot, map_derive, inline_lit);
        out.surface_args.push(SurfaceArgsRow { name: a.name, expr });
    }
    let id = SurfacesId(out.surfaces.len() as u32);
    out.surfaces.push(SurfacesRow {
        mode: s.mode,
        name: s.name,
        args: SurfaceArgsRange {
            start,
            len: out.surface_args.len() as u32 - start,
        },
    });
    id
}
