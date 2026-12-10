use super::index::{ChildItem, PlanIndex};
use super::*;

pub(super) struct Builder<'a> {
    pub(super) plan: &'a Plan,
    pub(super) index: &'a PlanIndex,
    pub(super) eval: &'a EvalState,
    pub(super) ops: Vec<Op>,
    pub(super) next_id: ViewId,
    pub(super) sites: HashMap<ViewId, (NodesId, Vec<DevFrame>)>,
    pub(super) tokens: HashMap<(ViewId, StyleId), (Vec<String>, String)>,
    pub(super) tuples: HashMap<ViewId, u32>,
    pub(super) collections: HashMap<ViewId, SsrCollection>,
    pub(super) active_regions: BTreeSet<(RegionsId, usize, Option<ComponentUsesId>)>,
    pub(super) row_keys: HashMap<ViewId, Vec<String>>,
    pub(super) roots: Vec<ViewId>,
    pub(super) journal: Vec<String>,
    keyframes: bridge::KeyframesTable,
}

struct DevSlotLink {
    def: exact_plan::ComponentDefsId,
    slot_arm: Option<ArmsId>,
    caller_frames: Vec<DevFrame>,
    caller_use: Option<ComponentUsesId>,
}

impl<'a> Builder<'a> {
    pub(super) fn new(plan: &'a Plan, index: &'a PlanIndex, eval: &'a EvalState) -> Self {
        Self {
            plan,
            index,
            eval,
            ops: Vec::new(),
            next_id: 1,
            sites: HashMap::new(),
            tokens: HashMap::new(),
            tuples: HashMap::new(),
            collections: HashMap::new(),
            active_regions: BTreeSet::new(),
            row_keys: HashMap::new(),
            roots: Vec::new(),
            journal: Vec::new(),
            keyframes: bridge::keyframes(plan),
        }
    }

    fn alloc(&mut self) -> ViewId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub(super) fn build_roots(&mut self) {
        let mut frames = Vec::new();
        let mut slot_links = Vec::new();
        let children = self.collect_children(None, None, &mut frames, &mut slot_links, 0, None);
        for root in children {
            self.ops.push(Op::AttachRoot { id: root });
            self.roots.push(root);
        }
    }

    fn collect_children(
        &mut self,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        frames: &mut Vec<DevFrame>,
        slot_links: &mut Vec<DevSlotLink>,
        tuple: u32,
        use_id: Option<ComponentUsesId>,
    ) -> Vec<ViewId> {
        let items = self.index.children(parent, arm);
        let mut out = Vec::with_capacity(items.len());
        for &item in items {
            match item {
                ChildItem::Node(node_id) => {
                    out.push(self.emit_node(node_id, frames, slot_links, tuple, use_id));
                }
                ChildItem::Region(region_id) => {
                    self.emit_region(region_id, frames, slot_links, tuple, use_id, &mut out);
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
                    let caller_frames = slot_arm.map(|_| frames.clone()).unwrap_or_default();
                    let mut local_slots = HashMap::new();
                    if let Some(owned_slots) = self.index.slots_by_owner.get(&def.arm) {
                        frames.push(DevFrame::ComponentUse {
                            carrier_region,
                            args: args.clone(),
                            values: values.clone(),
                            slots: HashMap::new(),
                        });
                        for &sid in owned_slots {
                            let s = self.plan.slot(sid);
                            if let Ok(v) = self.eval.eval_in(self.plan, s.init, frames) {
                                local_slots.insert(sid.0, v);
                            }
                        }
                        frames.pop();
                    }
                    frames.push(DevFrame::ComponentUse {
                        carrier_region,
                        args,
                        values,
                        slots: local_slots,
                    });
                    slot_links.push(DevSlotLink {
                        def: u.def,
                        slot_arm,
                        caller_frames,
                        caller_use: use_id,
                    });
                    let children = self.collect_children(
                        None,
                        Some(def.arm),
                        frames,
                        slot_links,
                        tuple,
                        Some(cid),
                    );
                    out.extend(children);
                    slot_links.pop();
                    frames.pop();
                }
                ChildItem::Slot(slot_id) => {
                    let sl = &self.plan.component_slots[slot_id.0 as usize];
                    if let Some(pos) = slot_links.iter().rposition(|l| l.def == sl.def) {
                        if let Some(slot_arm) = slot_links[pos].slot_arm {
                            let mut caller_frames = slot_links[pos].caller_frames.clone();
                            let caller_use = slot_links[pos].caller_use;
                            let tail = slot_links.split_off(pos);
                            let children = self.collect_children(
                                None,
                                Some(slot_arm),
                                &mut caller_frames,
                                slot_links,
                                tuple,
                                caller_use,
                            );
                            slot_links.extend(tail);
                            out.extend(children);
                        }
                    }
                }
            }
        }
        out
    }

    fn emit_region(
        &mut self,
        region_id: RegionsId,
        frames: &mut Vec<DevFrame>,
        slot_links: &mut Vec<DevSlotLink>,
        tuple: u32,
        use_id: Option<ComponentUsesId>,
        out: &mut Vec<ViewId>,
    ) {
        let r = self.plan.region(region_id);
        let Ok(subject) = self.eval.eval_in(self.plan, r.subject, frames) else {
            return;
        };
        match r.kind {
            RegionKind::When => {
                let idx = if matches!(subject, Value::Bool(true)) {
                    0
                } else {
                    1
                };
                if let Some(arm) = r.arms.iter().nth(idx) {
                    self.active_regions.insert((region_id, idx, use_id));
                    frames.push(DevFrame::When {
                        region: region_id.0,
                        arm: idx,
                    });
                    let children =
                        self.collect_children(None, Some(arm), frames, slot_links, tuple, use_id);
                    frames.pop();
                    out.extend(children);
                }
            }
            RegionKind::Match => {
                // Arm 0 = `some(v)`, Arm 1 = `none` (matches `exact-core-regions` and `contract-lower`).
                let (idx, bound) = match subject {
                    Value::Option(Some(v)) => (0, Some((*v).clone())),
                    Value::Option(None) => (1, None),
                    _ => return,
                };
                if let Some(arm) = r.arms.iter().nth(idx) {
                    self.active_regions.insert((region_id, idx, use_id));
                    if let Some(val) = bound {
                        frames.push(DevFrame::Bound {
                            region: region_id.0,
                            arm: idx,
                            value: val,
                        });
                        let children = self.collect_children(
                            None,
                            Some(arm),
                            frames,
                            slot_links,
                            tuple,
                            use_id,
                        );
                        frames.pop();
                        out.extend(children);
                    } else {
                        frames.push(DevFrame::When {
                            region: region_id.0,
                            arm: idx,
                        });
                        let children = self.collect_children(
                            None,
                            Some(arm),
                            frames,
                            slot_links,
                            tuple,
                            use_id,
                        );
                        frames.pop();
                        out.extend(children);
                    }
                }
            }
            RegionKind::Each => {
                let Value::List(items) = subject else {
                    return;
                };
                let Some(arm) = r.arms.iter().next() else {
                    return;
                };
                if !items.is_empty() {
                    self.active_regions.insert((region_id, 0, use_id));
                }
                for (index, item) in items.iter().enumerate() {
                    let (key, key_value) = self.eval_row_key(region_id, r.key, item, index, frames);
                    frames.push(DevFrame::Row {
                        region: region_id.0,
                        item: item.clone(),
                        index,
                        key,
                        key_value,
                    });
                    let children =
                        self.collect_children(None, Some(arm), frames, slot_links, tuple, use_id);
                    frames.pop();
                    out.extend(children);
                }
            }
        }
    }

    fn eval_row_key(
        &self,
        region_id: RegionsId,
        key_code: Code,
        item: &Value,
        index: usize,
        frames: &mut Vec<DevFrame>,
    ) -> (String, Value) {
        if key_code.len == 0 {
            return (index.to_string(), Value::Number(index as f64));
        }
        frames.push(DevFrame::Row {
            region: region_id.0,
            item: item.clone(),
            index,
            key: String::new(),
            key_value: Value::Unit,
        });
        let val = self.eval.eval_in(self.plan, key_code, frames).ok();
        frames.pop();
        match val {
            Some(v) => {
                let mut s = String::new();
                exact_core_plan::untyped(&v, &mut s);
                (s, v)
            }
            None => (index.to_string(), Value::Number(index as f64)),
        }
    }

    fn emit_node(
        &mut self,
        node_id: NodesId,
        frames: &mut Vec<DevFrame>,
        slot_links: &mut Vec<DevSlotLink>,
        parent_tuple: u32,
        use_id: Option<ComponentUsesId>,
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
                Err(err) => {
                    self.journal
                        .push(format!("binding {} trapped: {err}", b_id.0));
                    continue;
                }
            };
            match b.kind {
                BindingKind::Prop => match bridge::prop_value(b.id, &val) {
                    Ok((prop, prop_val)) => {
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
                    Err(reason) => {
                        let name = exact_kernel_style::PropId::from_wire(b.id)
                            .map_or("prop", |p| p.name());
                        self.journal
                            .push(format!("binding {} ({name}) invalid: {reason:?}", b_id.0));
                    }
                },
                BindingKind::Style => {
                    let Some(style_id) = StyleId::from_bit(u32::from(b.id)) else {
                        continue;
                    };
                    let authored_text = val.as_str().map(str::to_owned);
                    let (res, names) = exact_kernel_style::style::theme::recorded(|| {
                        bridge::set_binding_style(&mut style_patch, &b, &val, self.plan)
                    });
                    if res.is_ok() {
                        has_style = true;
                        if !names.is_empty() {
                            let names_vec: Vec<String> =
                                names.into_iter().map(|s| s.into_string()).collect();
                            let text = authored_text
                                .unwrap_or_else(|| names_vec.first().cloned().unwrap_or_default());
                            self.tokens.insert((id, style_id), (names_vec, text));
                        }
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
            if style_patch.mask.has(StyleId::Animation) {
                for msg in self.keyframes.resolve(&mut style_patch.animation) {
                    self.journal.push(msg);
                }
            }
            if style_patch.mask.has(StyleId::ExitAnimation) {
                for msg in self.keyframes.resolve(&mut style_patch.rare.exit_animation) {
                    self.journal.push(msg);
                }
            }
            self.ops.push(Op::SetStyle {
                id,
                patch: Box::new(style_patch),
            });
        }

        bridge::set_tuple(prev_tuple);

        self.tuples.insert(id, tuple);
        let keys: Vec<String> = frames
            .iter()
            .filter_map(|f| match f {
                DevFrame::Row { key, .. } => Some(key.clone()),
                _ => None,
            })
            .collect();
        self.row_keys.insert(id, keys);
        self.sites.insert(id, (node_id, frames.clone()));

        let children = if node_type == NodeType::List {
            self.emit_list_children(node_id, id, row.arm, frames, slot_links, tuple, use_id)
        } else {
            self.collect_children(Some(node_id), row.arm, frames, slot_links, tuple, use_id)
        };
        if !children.is_empty() {
            self.ops.push(Op::SetChildren { id, children });
        }
        id
    }

    fn emit_list_children(
        &mut self,
        node_id: NodesId,
        list_view: ViewId,
        arm: Option<ArmsId>,
        frames: &mut Vec<DevFrame>,
        slot_links: &mut Vec<DevSlotLink>,
        tuple: u32,
        use_id: Option<ComponentUsesId>,
    ) -> Vec<ViewId> {
        let each_region = self
            .index
            .each_by_parent
            .get(node_id.0 as usize)
            .copied()
            .flatten();
        let Some(region_id) = each_region else {
            return self.collect_children(Some(node_id), arm, frames, slot_links, tuple, use_id);
        };
        let r = self.plan.region(region_id);
        let Ok(Value::List(items)) = self.eval.eval_in(self.plan, r.subject, frames) else {
            self.collections.insert(
                list_view,
                SsrCollection {
                    count: 0,
                    rows: Vec::new(),
                },
            );
            return Vec::new();
        };
        let Some(row_arm) = r.arms.iter().next() else {
            self.collections.insert(
                list_view,
                SsrCollection {
                    count: items.len(),
                    rows: Vec::new(),
                },
            );
            return Vec::new();
        };
        if !items.is_empty() {
            self.active_regions.insert((region_id, 0, use_id));
        }
        let cap = items.len().min(32);
        let mut rows = Vec::with_capacity(cap);
        let mut children = Vec::with_capacity(cap);
        for (index, item) in items.iter().take(cap).enumerate() {
            let (key, key_value) = self.eval_row_key(region_id, r.key, item, index, frames);
            frames.push(DevFrame::Row {
                region: region_id.0,
                item: item.clone(),
                index,
                key,
                key_value,
            });
            let row_children =
                self.collect_children(None, Some(row_arm), frames, slot_links, tuple, use_id);
            frames.pop();
            if let Some(&root) = row_children.first() {
                rows.push(SsrCollectionRow { index, root });
            }
            children.extend(row_children);
        }
        self.collections.insert(
            list_view,
            SsrCollection {
                count: items.len(),
                rows,
            },
        );
        children
    }
}
