//! Static style-tree projection for build-time baking (`LLP 1230` Wave 6A).
use super::{BakeEval, BakeFrame};
use exact_kernel_style::style_tree::StyleOp as Op;
use exact_kernel_style::{NodeType, StyleId, StyleProps};
use exact_plan::{
    ArmsId, BindingKind, ComponentUsesId, NodesId, Plan, RegionKind, RegionsId, SlotsId, Value,
};
use exact_plan_kernel_helpers::bridge;
use std::collections::HashMap;

type ViewId = u32;

/// Tree builder that evaluates bindings and constructs `StyleOp` batches.
pub(super) struct TreeBuilder<'a> {
    plan: &'a Plan,
    eval: &'a BakeEval,
    pub(super) ops: Vec<Op>,
    next_id: ViewId,
    pub(super) roots: Vec<ViewId>,
    pub(super) sites: HashMap<ViewId, NodesId>,
    pub(super) journal: Vec<String>,
    children_by_parent: HashMap<(Option<NodesId>, Option<ArmsId>), Vec<ChildItem>>,
    slots_by_owner: HashMap<ArmsId, Vec<SlotsId>>,
    each_by_parent: Vec<Option<RegionsId>>,
}

#[derive(Clone, Copy)]
enum ChildItem {
    Node(NodesId),
    Region(RegionsId),
    Use(ComponentUsesId),
    Slot(u32),
}

impl<'a> TreeBuilder<'a> {
    pub(super) fn new(plan: &'a Plan, eval: &'a BakeEval) -> Self {
        let mut items_by_parent: HashMap<(Option<NodesId>, Option<ArmsId>), Vec<(u32, ChildItem)>> =
            HashMap::new();
        let mut each_by_parent = vec![None; plan.nodes.len()];
        for (i, n) in plan.nodes.iter().enumerate() {
            items_by_parent
                .entry((n.parent, n.arm))
                .or_default()
                .push((n.order, ChildItem::Node(NodesId(i as u32))));
        }
        for (i, r) in plan.regions.iter().enumerate() {
            if r.kind == RegionKind::Each {
                if let Some(p) = r.parent {
                    if let Some(slot) = each_by_parent.get_mut(p.0 as usize) {
                        if slot.is_none() {
                            *slot = Some(RegionsId(i as u32));
                        }
                    }
                }
            }
            items_by_parent
                .entry((r.parent, r.arm))
                .or_default()
                .push((r.order, ChildItem::Region(RegionsId(i as u32))));
        }
        for (i, u) in plan.component_uses.iter().enumerate() {
            items_by_parent
                .entry((u.parent, u.arm))
                .or_default()
                .push((u.order, ChildItem::Use(ComponentUsesId(i as u32))));
        }
        for (i, sl) in plan.component_slots.iter().enumerate() {
            items_by_parent
                .entry((sl.parent, sl.arm))
                .or_default()
                .push((sl.order, ChildItem::Slot(i as u32)));
        }
        let mut children_by_parent = HashMap::with_capacity(items_by_parent.len());
        for (key, mut items) in items_by_parent {
            items.sort_by_key(|(order, _)| *order);
            children_by_parent.insert(key, items.into_iter().map(|(_, item)| item).collect());
        }
        let mut slots_by_owner: HashMap<ArmsId, Vec<SlotsId>> = HashMap::new();
        for (i, s) in plan.slots.iter().enumerate() {
            if let Some(owner) = s.owner {
                slots_by_owner
                    .entry(owner)
                    .or_default()
                    .push(SlotsId(i as u32));
            }
        }
        Self {
            plan,
            eval,
            ops: Vec::new(),
            next_id: 1,
            roots: Vec::new(),
            sites: HashMap::new(),
            journal: Vec::new(),
            children_by_parent,
            slots_by_owner,
            each_by_parent,
        }
    }

    fn alloc(&mut self) -> ViewId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub(super) fn build_roots(&mut self) {
        let mut frames = Vec::new();
        let children = self.collect_children(None, None, &mut frames, 0);
        for root in children {
            self.ops.push(Op::AttachRoot { id: root });
            self.roots.push(root);
        }
    }

    fn init_arm_slots(&self, arm: ArmsId, frames: &mut Vec<BakeFrame>) {
        if let Some(owned_slots) = self.slots_by_owner.get(&arm) {
            for &sid in owned_slots {
                let s = self.plan.slot(sid);
                if let Ok(v) = self.eval.eval_in(self.plan, s.init, frames) {
                    if let Some(top) = frames.last_mut() {
                        top.slots_mut().insert(sid.0, v);
                    }
                }
            }
        }
    }

    fn collect_children(
        &mut self,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        frames: &mut Vec<BakeFrame>,
        tuple: u32,
    ) -> Vec<ViewId> {
        let items = self
            .children_by_parent
            .get(&(parent, arm))
            .cloned()
            .unwrap_or_default();
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            match item {
                ChildItem::Node(node_id) => out.push(self.emit_node(node_id, frames, tuple)),
                ChildItem::Region(region_id) => {
                    self.emit_region(region_id, frames, tuple, &mut out);
                }
                ChildItem::Use(cid) => {
                    let u = self.plan.component_use(cid);
                    let def = self.plan.component_def(u.def);
                    let carrier_region = self.plan.arm(def.arm).region.0;
                    let mut args = HashMap::new();
                    let mut values = HashMap::new();
                    for (arg_idx, arg_id) in u.args.iter().enumerate() {
                        let arg = self.plan.arg(arg_id);
                        if let Some(prop_id) = def.props.iter().nth(arg_idx) {
                            args.insert(prop_id.0, arg.expr);
                            if let Ok(val) = self.eval.eval_in(self.plan, arg.expr, frames) {
                                values.insert(prop_id.0, val);
                            }
                        }
                    }
                    let slot_arm = self.plan.use_frame(cid).and_then(|uf| uf.slot_arm);
                    frames.push(BakeFrame::ComponentUse {
                        def_id: u.def.0,
                        carrier_region,
                        slot_arm,
                        args,
                        values,
                        slots: HashMap::new(),
                    });
                    self.init_arm_slots(def.arm, frames);
                    let children = self.collect_children(None, Some(def.arm), frames, tuple);
                    out.extend(children);
                    frames.pop();
                }
                ChildItem::Slot(slot_idx) => {
                    let sl = &self.plan.component_slots[slot_idx as usize];
                    let found = frames
                        .iter()
                        .enumerate()
                        .rev()
                        .find_map(|(idx, f)| match f {
                            BakeFrame::ComponentUse {
                                def_id, slot_arm, ..
                            } if *def_id == sl.def.0 => Some((idx, *slot_arm)),
                            _ => None,
                        });
                    if let Some((use_idx, Some(fill_arm))) = found {
                        let mut caller_frames = frames[..use_idx].to_vec();
                        let children =
                            self.collect_children(None, Some(fill_arm), &mut caller_frames, tuple);
                        out.extend(children);
                    }
                }
            }
        }
        out
    }

    fn emit_region(
        &mut self,
        region_id: RegionsId,
        frames: &mut Vec<BakeFrame>,
        tuple: u32,
        out: &mut Vec<ViewId>,
    ) {
        let r = self.plan.region(region_id);
        let subject = match self.eval.eval_in(self.plan, r.subject, frames) {
            Ok(v) => v,
            Err(trap) => {
                self.journal
                    .push(format!("region {} trapped Trap({trap:?})", region_id.0));
                return;
            }
        };
        match r.kind {
            RegionKind::When => {
                let idx = usize::from(!matches!(subject, Value::Bool(true)));
                if let Some(arm) = r.arms.iter().nth(idx) {
                    frames.push(BakeFrame::When {
                        region: region_id.0,
                        slots: HashMap::new(),
                    });
                    self.init_arm_slots(arm, frames);
                    let children = self.collect_children(None, Some(arm), frames, tuple);
                    frames.pop();
                    out.extend(children);
                }
            }
            RegionKind::Match => {
                let (idx, bound) = match subject {
                    Value::Option(Some(v)) => (0, Some((*v).clone())),
                    Value::Option(None) => (1, None),
                    _ => return,
                };
                if let Some(arm) = r.arms.iter().nth(idx) {
                    if let Some(val) = bound {
                        frames.push(BakeFrame::Bound {
                            region: region_id.0,
                            value: val,
                            slots: HashMap::new(),
                        });
                    } else {
                        frames.push(BakeFrame::When {
                            region: region_id.0,
                            slots: HashMap::new(),
                        });
                    }
                    self.init_arm_slots(arm, frames);
                    let children = self.collect_children(None, Some(arm), frames, tuple);
                    frames.pop();
                    out.extend(children);
                }
            }
            RegionKind::Each => {
                let Value::List(items) = subject else {
                    return;
                };
                let Some(arm) = r.arms.iter().next() else {
                    return;
                };
                for (index, item) in items.iter().enumerate() {
                    frames.push(BakeFrame::Row {
                        region: region_id.0,
                        item: item.clone(),
                        index,
                        slots: HashMap::new(),
                    });
                    self.init_arm_slots(arm, frames);
                    let children = self.collect_children(None, Some(arm), frames, tuple);
                    frames.pop();
                    out.extend(children);
                }
            }
        }
    }

    fn emit_node(
        &mut self,
        node_id: NodesId,
        frames: &mut Vec<BakeFrame>,
        parent_tuple: u32,
    ) -> ViewId {
        let id = self.alloc();
        let row = self.plan.node(node_id);
        let node_type = NodeType::from_wire(row.node_type).unwrap_or(NodeType::View);
        self.ops.push(Op::CreateView { id, node_type });

        let mut tuple = parent_tuple;
        for b_id in row.bindings.iter() {
            let b = self.plan.binding(b_id);
            if b.kind == BindingKind::Style && b.id == StyleId::Mode as u16 {
                if let Ok(val) = self.eval.eval_in(self.plan, b.expr, frames) {
                    if let Some(text) = val.as_str() {
                        if let Some(next) = bridge::pinned(self.plan, text, parent_tuple) {
                            tuple = next;
                        }
                    }
                }
            }
        }

        let prev_tuple = bridge::set_tuple(tuple);
        let theme_table =
            (!self.plan.theme.is_empty()).then(|| bridge::theme_table_at(self.plan, tuple));
        let _theme_scope = theme_table
            .as_ref()
            .map(exact_kernel_style::style::theme::bind);

        let mut style_patch = StyleProps::default();
        let mut has_style = false;

        for b_id in row.bindings.iter() {
            let b = self.plan.binding(b_id);
            let val = match self.eval.eval_in(self.plan, b.expr, frames) {
                Ok(val) => val,
                Err(trap) => {
                    let target = match b.kind {
                        BindingKind::Prop => {
                            exact_kernel_style::PropId::from_wire(b.id).map_or("prop", |p| p.name())
                        }
                        BindingKind::Style => {
                            StyleId::from_bit(u32::from(b.id)).map_or("style", |s| s.name())
                        }
                    };
                    self.journal.push(format!(
                        "binding (site {}): {target} trapped Trap({trap:?})",
                        node_id.0
                    ));
                    continue;
                }
            };
            match b.kind {
                BindingKind::Prop => {
                    if let Ok((prop, prop_val)) = bridge::prop_value(b.id, &val) {
                        let prop_val = bridge::icon_source(self.plan, prop, prop_val);
                        let mut refused = Vec::new();
                        let prop_val =
                            bridge::atom_face_paint(self.plan, prop, prop_val, &mut refused);
                        self.ops.push(Op::SetProp {
                            id,
                            prop,
                            value: prop_val,
                        });
                    }
                }
                BindingKind::Style => {
                    if bridge::set_binding_style(&mut style_patch, &b, &val, self.plan).is_ok() {
                        has_style = true;
                    }
                }
            }
        }

        if tuple != parent_tuple && !style_patch.written.has(StyleId::TextColor) {
            style_patch.mask.set(StyleId::TextColor);
            style_patch.written.clear(StyleId::TextColor);
            has_style = true;
        }
        if has_style {
            self.ops.push(Op::SetStyle {
                id,
                patch: Box::new(style_patch),
            });
        }
        bridge::set_tuple(prev_tuple);

        self.sites.insert(id, node_id);

        let children = if node_type == NodeType::List {
            self.emit_list_children(node_id, row.arm, frames, tuple)
        } else {
            self.collect_children(Some(node_id), row.arm, frames, tuple)
        };
        if !children.is_empty() {
            self.ops.push(Op::SetChildren { id, children });
        }
        id
    }

    fn emit_list_children(
        &mut self,
        node_id: NodesId,
        arm: Option<ArmsId>,
        frames: &mut Vec<BakeFrame>,
        tuple: u32,
    ) -> Vec<ViewId> {
        let Some(region_id) = self
            .each_by_parent
            .get(node_id.0 as usize)
            .copied()
            .flatten()
        else {
            return self.collect_children(Some(node_id), arm, frames, tuple);
        };
        let r = self.plan.region(region_id);
        let Ok(Value::List(items)) = self.eval.eval_in(self.plan, r.subject, frames) else {
            return Vec::new();
        };
        let Some(row_arm) = r.arms.iter().next() else {
            return Vec::new();
        };
        let cap = items.len().min(32);
        let mut children = Vec::with_capacity(cap);
        for (index, item) in items.iter().take(cap).enumerate() {
            frames.push(BakeFrame::Row {
                region: region_id.0,
                item: item.clone(),
                index,
                slots: HashMap::new(),
            });
            self.init_arm_slots(row_arm, frames);
            children.extend(self.collect_children(None, Some(row_arm), frames, tuple));
            frames.pop();
        }
        children
    }
}
