//! Runner-free development style, token, mode, region, and frame-evaluation snapshot
//! over a live [`CoreEngine`] session's committed state (LLP 1230 Wave 4B).
//!
//! Projects the authored plan against `CoreEngine`'s committed root slots, resources,
//! router, and clock using `exact-core-eval` + `exact-kernel` (`NodeArena`) so all 254
//! `StyleId` properties, logical-ancestor inheritance, platform control starts, `-exact-mode`
//! pins, per-row token provenance, active regions, and `SelectionTable::selection_program()`
//! evaluation work with zero `exact-runner` dependency and 0 B in release/product builds.

use super::*;
use exact_core_eval::{run, ResourcePart, Scope, Step, Trap};
use exact_core_route::Routes;
use exact_kernel::{Kernel, NodeType, Op, StyleId, StyleProps, ViewId};
use exact_plan::{
    ArmsId, BindingKind, Code, ComponentUsesId, NodesId, Plan, RegionKind, RegionsId, SlotsId,
    Value,
};
use exact_plan_kernel_helpers::bridge;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

/// One lexical frame active while evaluating bindings/selections for a mounted node.
#[derive(Clone, Debug)]
pub(crate) enum DevFrame {
    When {
        region: u32,
    },
    Row {
        region: u32,
        item: Value,
        index: usize,
        key: String,
    },
    Bound {
        region: u32,
        value: Value,
    },
    ComponentUse {
        args: HashMap<u32, Code>,
        values: HashMap<u32, Value>,
        slots: HashMap<u32, Value>,
    },
}

/// Snapshot of committed session values used by [`DevScope`] during projection and `eval_at`.
struct EvalState {
    slots: Vec<Value>,
    resources: Vec<Option<Value>>,
    failed_resources: Vec<Option<String>>,
    routes: Option<Routes>,
    now_ms: f64,
    derives: Vec<Option<Rc<[Step]>>>,
    cached_derives: Vec<Option<Value>>,
}

impl EvalState {
    fn eval_in(&self, plan: &Plan, code: Code, frames: &[DevFrame]) -> Result<Value, String> {
        let steps = exact_core_eval::lower(plan.code(code))?;
        let mut scope = DevScope {
            plan,
            state: self,
            frames,
            extra_derives: HashMap::new(),
        };
        run(&steps, plan, &mut scope).map_err(|e| format!("{e:?}"))
    }
}

struct DevScope<'a> {
    plan: &'a Plan,
    state: &'a EvalState,
    frames: &'a [DevFrame],
    extra_derives: HashMap<u32, Rc<[Step]>>,
}

impl DevScope<'_> {
    fn row_or_bound_frames(&self) -> impl Iterator<Item = &DevFrame> {
        self.frames.iter().rev().filter(|f| {
            matches!(
                f,
                DevFrame::Row { .. } | DevFrame::Bound { .. } | DevFrame::When { .. }
            )
        })
    }

    fn component_arg(&self, derive_id: u32) -> Option<&exact_plan::Code> {
        for frame in self.frames.iter().rev() {
            if let DevFrame::ComponentUse { args, .. } = frame {
                if let Some(code) = args.get(&derive_id) {
                    return Some(code);
                }
            }
        }
        None
    }

    fn component_arg_val(&self, derive_id: u32) -> Option<&Value> {
        for frame in self.frames.iter().rev() {
            if let DevFrame::ComponentUse { values, .. } = frame {
                if let Some(v) = values.get(&derive_id) {
                    return Some(v);
                }
            }
        }
        None
    }
    fn component_slot_val(&self, slot_id: u32) -> Option<&Value> {
        for frame in self.frames.iter().rev() {
            if let DevFrame::ComponentUse { slots, .. } = frame {
                if let Some(v) = slots.get(&slot_id) {
                    return Some(v);
                }
            }
        }
        None
    }
}

impl Scope for DevScope<'_> {
    fn routes(&self) -> Option<&Routes> {
        self.state.routes.as_ref()
    }

    fn clock(&mut self) -> Option<f64> {
        Some(self.state.now_ms)
    }

    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        if let Some(v) = self.component_slot_val(slot.0) {
            return Ok(v.clone());
        }
        self.state
            .slots
            .get(slot.0 as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }

    fn derive(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        if let Some(v) = self.component_arg_val(index) {
            return Ok(v.clone());
        }
        if let Some(Some(v)) = self.state.cached_derives.get(index as usize) {
            return Ok(v.clone());
        }
        let body = self
            .plan
            .derives
            .get(index as usize)
            .ok_or(Trap::Malformed { pc })?
            .body;
        let steps = if let Some(s) = self.extra_derives.get(&index) {
            s.clone()
        } else {
            let lowered: Rc<[Step]> = exact_core_eval::lower(self.plan.code(body))
                .map_err(|_| Trap::Malformed { pc })?
                .into();
            self.extra_derives.insert(index, lowered.clone());
            lowered
        };
        run(&steps, self.plan, self)
    }

    fn resource(&mut self, index: u32, part: ResourcePart, _pc: usize) -> Result<Value, Trap> {
        let i = index as usize;
        match part {
            ResourcePart::Value | ResourcePart::Current => Ok(self
                .state
                .resources
                .get(i)
                .and_then(|v| v.clone())
                .unwrap_or(Value::Unit)),
            ResourcePart::Pending => Ok(Value::Bool(
                self.state.resources.get(i).is_some_and(Option::is_none)
                    && self
                        .state
                        .failed_resources
                        .get(i)
                        .is_none_or(Option::is_none),
            )),
            ResourcePart::Failed => Ok(Value::Bool(
                self.state
                    .failed_resources
                    .get(i)
                    .is_some_and(Option::is_some),
            )),
        }
    }

    fn resource_failure(&mut self, index: usize, _pc: usize) -> Result<Value, Trap> {
        Ok(
            match self
                .state
                .failed_resources
                .get(index)
                .and_then(|v| v.as_deref())
            {
                Some(msg) => Value::some(Value::record(vec![
                    Value::str("error"),
                    Value::str(msg),
                    Value::str(""),
                ])),
                None => Value::NONE,
            },
        )
    }

    fn mutation(&mut self, _index: usize, _failed: bool, _pc: usize) -> Result<Value, Trap> {
        Ok(Value::Bool(false))
    }

    fn mutation_failure(&mut self, _index: usize, _pc: usize) -> Result<Value, Trap> {
        Ok(Value::NONE)
    }

    fn executable(&self, id: u32) -> Option<Rc<[Step]>> {
        if let Some(code) = self.component_arg(id) {
            if let Ok(steps) = exact_core_eval::lower(self.plan.code(*code)) {
                return Some(steps.into());
            }
        }
        if let Some(row) = self.plan.derives.get(id as usize) {
            if let Ok(steps) = exact_core_eval::lower(self.plan.code(row.body)) {
                return Some(steps.into());
            }
        }
        self.state.derives.get(id as usize).and_then(|s| s.clone())
    }

    fn cut(&self, region: Option<u32>) -> Option<u16> {
        let mut depth = 0u16;
        for f in self.row_or_bound_frames() {
            let f_reg = match f {
                DevFrame::When { region }
                | DevFrame::Row { region, .. }
                | DevFrame::Bound { region, .. } => Some(*region),
                DevFrame::ComponentUse { .. } => None,
            };
            if region.is_some() && region == f_reg {
                return Some(depth);
            }
            depth = depth.checked_add(1)?;
        }
        region.is_none().then_some(depth)
    }

    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.row_or_bound_frames()
            .nth(depth as usize)
            .and_then(|f| match f {
                DevFrame::Row { item, .. } => Some(item.clone()),
                _ => None,
            })
            .ok_or(Trap::BadScope { pc, depth })
    }

    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.row_or_bound_frames()
            .nth(depth as usize)
            .and_then(|f| match f {
                DevFrame::Row { index, .. } => Some(Value::Number(*index as f64)),
                _ => None,
            })
            .ok_or(Trap::BadScope { pc, depth })
    }

    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.row_or_bound_frames()
            .nth(depth as usize)
            .and_then(|f| match f {
                DevFrame::Bound { value, .. } => Some(value.clone()),
                _ => None,
            })
            .ok_or(Trap::BadScope { pc, depth })
    }
}

/// Read-only development inspection snapshot over a live [`CoreEngine`] session.
pub struct DevStyleSnapshot {
    plan: Plan,
    kernel: Kernel,
    core_to_kernel: HashMap<Node, ViewId>,
    kernel_to_core: HashMap<ViewId, Node>,
    sites: HashMap<ViewId, (NodesId, Vec<DevFrame>)>,
    tokens: HashMap<(ViewId, StyleId), (Vec<String>, String)>,
    tuples: HashMap<ViewId, u32>,
    active_regions: BTreeSet<(RegionsId, usize, Option<ComponentUsesId>)>,
    viewport_dark: bool,
    eval: EvalState,
}

impl DevStyleSnapshot {
    /// Authored plan backing this snapshot.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Whether the viewport preference is dark mode.
    pub fn viewport_dark(&self) -> bool {
        self.viewport_dark
    }

    /// Underlying `exact_kernel::Kernel` for snapshot geometry/SVG inspection.
    pub fn kernel(&self) -> &Kernel {
        &self.kernel
    }

    /// Consume this snapshot and return its owned `exact_kernel::Kernel`.
    pub fn into_kernel(self) -> Kernel {
        self.kernel
    }

    /// Authored plan `NodesId` for a snapshot `ViewId`.
    pub fn view_site(&self, view: ViewId) -> Option<NodesId> {
        self.sites.get(&view).map(|(site, _)| *site)
    }

    /// Map a `CoreEngine` `Node` to its snapshot `exact_kernel::NodeRef`.
    pub fn node(&self, node: Node) -> Option<exact_kernel::NodeRef<'_>> {
        let view = *self.core_to_kernel.get(&node)?;
        self.kernel.node(view)
    }

    /// Map a snapshot `ViewId` (e.g. returned by `NodeRef::source_of`) back to `CoreEngine` `Node`.
    pub fn map_back(&self, view: ViewId) -> Node {
        self.kernel_to_core.get(&view).copied().unwrap_or(view)
    }

    /// Authored plan `NodesId` for a mounted `CoreEngine` node.
    pub fn site_of(&self, node: Node) -> Option<NodesId> {
        let view = *self.core_to_kernel.get(&node)?;
        self.sites.get(&view).map(|(site, _)| *site)
    }

    /// Every mounted `(CoreEngine Node, authored NodesId)` pair in the snapshot.
    pub fn sites_all(&self) -> Vec<(Node, NodesId)> {
        self.core_to_kernel
            .iter()
            .filter_map(|(&core_node, &view)| {
                self.sites.get(&view).map(|(site, _)| (core_node, *site))
            })
            .collect()
    }

    /// Resolved token names and authored text for `(node, row)`, if a token was read.
    pub fn row_token(&self, node: Node, row: StyleId) -> Option<(Vec<String>, String)> {
        let view = *self.core_to_kernel.get(&node)?;
        self.tokens.get(&(view, row)).cloned()
    }

    /// Every `(property_name, token_text)` pair written on `node` via a design token.
    pub fn node_tokens(&self, node: Node) -> Vec<(String, String)> {
        let Some(&view) = self.core_to_kernel.get(&node) else {
            return Vec::new();
        };
        let mut out: Vec<(String, String)> = self
            .tokens
            .iter()
            .filter(|((v, _), _)| *v == view)
            .map(|((_, row), (_, text))| (row.name().to_owned(), text.clone()))
            .collect();
        out.sort();
        out
    }

    /// Effective mode tuple index at `node`.
    pub fn tuple_at(&self, node: Node) -> u32 {
        self.core_to_kernel
            .get(&node)
            .and_then(|view| self.tuples.get(view).copied())
            .unwrap_or(0)
    }

    /// Effective `(axis_name, value_name)` mode assignments at `node`.
    pub fn modes_of_view(&self, node: Node) -> Option<Vec<(String, String)>> {
        let tuple = self.tuple_at(node);
        Some(decode_tuple_modes(&self.plan, tuple))
    }

    /// Active `(RegionsId, arm_index, Option<ComponentUsesId>)` regions in this snapshot.
    pub fn active_regions(&self) -> &BTreeSet<(RegionsId, usize, Option<ComponentUsesId>)> {
        &self.active_regions
    }

    /// Evaluate `program.code(code)` in `node`'s committed lexical frame using `exact-core-eval`.
    pub fn eval_at(&self, node: Node, program: &Plan, code: Code) -> Result<Value, String> {
        let view = *self
            .core_to_kernel
            .get(&node)
            .ok_or_else(|| format!("no node {node} is mounted"))?;
        let frames = self
            .sites
            .get(&view)
            .map(|(_, f)| f.as_slice())
            .unwrap_or(&[]);
        self.eval.eval_in(program, code, frames)
    }

    /// Find the first mounted `CoreEngine` node whose `testId` prop equals `test_id`.
    pub fn find_by_test_id(&self, test_id: &str) -> Option<Node> {
        self.kernel
            .find_by_test_id(test_id)
            .into_iter()
            .filter_map(|k| self.kernel.node_by_key(k))
            .find_map(|n| self.kernel_to_core.get(&n.id).copied())
    }
}

fn decode_tuple_modes(plan: &Plan, mut tuple: u32) -> Vec<(String, String)> {
    let mut out = Vec::with_capacity(plan.axes.len());
    for axis in plan.axes.iter().rev() {
        let vals: Vec<&str> = plan.str(axis.values).split('|').collect();
        let count = (vals.len() as u32).max(1);
        let idx = (tuple % count) as usize;
        tuple /= count;
        let axis_name = plan.str(axis.name).to_owned();
        let val_name = vals.get(idx).copied().unwrap_or_default().to_owned();
        out.push((axis_name, val_name));
    }
    out.reverse();
    out
}

struct Builder<'a> {
    plan: &'a Plan,
    eval: &'a EvalState,
    ops: Vec<Op>,
    next_id: ViewId,
    sites: HashMap<ViewId, (NodesId, Vec<DevFrame>)>,
    tokens: HashMap<(ViewId, StyleId), (Vec<String>, String)>,
    tuples: HashMap<ViewId, u32>,
    active_regions: BTreeSet<(RegionsId, usize, Option<ComponentUsesId>)>,
    row_keys: HashMap<ViewId, Vec<String>>,
    roots: Vec<ViewId>,
}

impl<'a> Builder<'a> {
    fn alloc(&mut self) -> ViewId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn build_roots(&mut self) {
        let mut frames = Vec::new();
        let children = self.collect_children(None, None, &mut frames, 0, None);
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
        tuple: u32,
        use_id: Option<ComponentUsesId>,
    ) -> Vec<ViewId> {
        // Collect nodes, regions, and component_uses attached to (parent, arm) ordered by `order`.
        enum Item {
            Node(NodesId),
            Region(RegionsId),
            Use(ComponentUsesId),
        }
        let mut items: Vec<(u32, Item)> = Vec::new();
        for (i, n) in self.plan.nodes.iter().enumerate() {
            if n.parent == parent && (parent.is_some() || n.arm == arm) {
                items.push((n.order, Item::Node(NodesId(i as u32))));
            }
        }
        for (i, r) in self.plan.regions.iter().enumerate() {
            if r.parent == parent
                && (parent.is_some() || r.arm == arm)
                && !self.plan.is_component_region(RegionsId(i as u32))
            {
                items.push((r.order, Item::Region(RegionsId(i as u32))));
            }
        }
        for (i, u) in self.plan.component_uses.iter().enumerate() {
            if u.parent == parent && (parent.is_some() || u.arm == arm) {
                items.push((u.order, Item::Use(ComponentUsesId(i as u32))));
            }
        }
        items.sort_by_key(|(order, _)| *order);

        let mut out = Vec::new();
        for (_, item) in items {
            match item {
                Item::Node(node_id) => {
                    out.push(self.emit_node(node_id, frames, tuple, use_id));
                }
                Item::Region(region_id) => {
                    self.emit_region(region_id, frames, tuple, use_id, &mut out);
                }
                Item::Use(cid) => {
                    let u = self.plan.component_use(cid);
                    let def = self.plan.component_def(u.def);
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
                    let mut local_slots = HashMap::new();
                    frames.push(DevFrame::ComponentUse {
                        args: args.clone(),
                        values: values.clone(),
                        slots: HashMap::new(),
                    });
                    for (si, s) in self.plan.slots.iter().enumerate() {
                        if s.owner == Some(def.arm) && s.init.len > 0 {
                            if let Ok(v) = self.eval.eval_in(self.plan, s.init, frames) {
                                local_slots.insert(si as u32, v);
                            }
                        }
                    }
                    frames.pop();
                    frames.push(DevFrame::ComponentUse {
                        args,
                        values,
                        slots: local_slots,
                    });
                    let children =
                        self.collect_children(None, Some(def.arm), frames, tuple, Some(cid));
                    out.extend(children);
                    frames.pop();
                }
            }
        }
        out
    }

    fn emit_region(
        &mut self,
        region_id: RegionsId,
        frames: &mut Vec<DevFrame>,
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
                    });
                    let children = self.collect_children(None, Some(arm), frames, tuple, use_id);
                    frames.pop();
                    out.extend(children);
                }
            }
            RegionKind::Match => {
                let (idx, bound) = match subject {
                    Value::Option(None) => (0, None),
                    Value::Option(Some(v)) => (1, Some((*v).clone())),
                    _ => return,
                };
                if let Some(arm) = r.arms.iter().nth(idx) {
                    self.active_regions.insert((region_id, idx, use_id));
                    if let Some(val) = bound {
                        frames.push(DevFrame::Bound {
                            region: region_id.0,
                            value: val,
                        });
                        let children =
                            self.collect_children(None, Some(arm), frames, tuple, use_id);
                        frames.pop();
                        out.extend(children);
                    } else {
                        frames.push(DevFrame::When {
                            region: region_id.0,
                        });
                        let children =
                            self.collect_children(None, Some(arm), frames, tuple, use_id);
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
                    let key = if r.key.len > 0 {
                        frames.push(DevFrame::Row {
                            region: region_id.0,
                            item: item.clone(),
                            index,
                            key: String::new(),
                        });
                        let k = self
                            .eval
                            .eval_in(self.plan, r.key, frames)
                            .ok()
                            .map(|v| {
                                let mut s = String::new();
                                exact_core_plan::untyped(&v, &mut s);
                                s
                            })
                            .unwrap_or_else(|| index.to_string());
                        frames.pop();
                        k
                    } else {
                        index.to_string()
                    };
                    frames.push(DevFrame::Row {
                        region: region_id.0,
                        item: item.clone(),
                        index,
                        key,
                    });
                    let children = self.collect_children(None, Some(arm), frames, tuple, use_id);
                    frames.pop();
                    out.extend(children);
                }
            }
        }
    }

    fn emit_node(
        &mut self,
        node_id: NodesId,
        frames: &mut Vec<DevFrame>,
        parent_tuple: u32,
        use_id: Option<ComponentUsesId>,
    ) -> ViewId {
        let id = self.alloc();
        let row = self.plan.node(node_id);
        let node_type = NodeType::from_wire(row.node_type).unwrap_or(NodeType::View);
        self.ops.push(Op::CreateView { id, node_type });

        // Resolve `-exact-mode` pin on this node first so all style bindings on this node
        // and its descendants see the pinned tuple.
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
        let _theme_scope = theme_table.as_ref().map(exact_kernel::style::theme::bind);

        let mut style_patch = StyleProps::default();
        let mut has_style = false;

        for b_id in row.bindings.iter() {
            let b = self.plan.binding(b_id);
            let Ok(val) = self.eval.eval_in(self.plan, b.expr, frames) else {
                continue;
            };
            match b.kind {
                BindingKind::Prop => {
                    if let Ok((prop, prop_val)) = bridge::prop_value(b.id, &val) {
                        self.ops.push(Op::SetProp {
                            id,
                            prop,
                            value: prop_val,
                        });
                    }
                }
                BindingKind::Style => {
                    let Some(style_id) = StyleId::from_bit(u32::from(b.id)) else {
                        continue;
                    };
                    let authored_text = val.as_str().map(str::to_owned);
                    let (res, names) = exact_kernel::style::theme::recorded(|| {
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

        // A mode boundary that does not itself author `color` implies a non-written
        // `TextColor` row for its pinned tuple (LLP 1121 D7) so descendants stop
        // inheriting the outer authored ink bit (`NodeRef::symbol_color_said`).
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

        let children = self.collect_children(Some(node_id), row.arm, frames, tuple, use_id);
        if !children.is_empty() {
            self.ops.push(Op::SetChildren { id, children });
        }
        id
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Build a runner-free [`DevStyleSnapshot`] synced to this engine's committed state.
    pub fn style_snapshot(&self) -> Result<DevStyleSnapshot, String> {
        let session = self
            .session
            .as_ref()
            .ok_or("open a URL before reading development facts")?;
        let authored = self.plan().clone();

        // Map committed root slots by name from the runtime session into authored slot indices.
        let mut runtime_slots: HashMap<&str, Value> = HashMap::new();
        for (i, slot) in self.plan.slots.iter().enumerate() {
            if slot.owner.is_none() {
                if let Some(v) = session.slot(SlotsId(i as u32)) {
                    runtime_slots.insert(self.plan.str(slot.name), v.clone());
                }
            }
        }
        let slots: Vec<Value> = authored
            .slots
            .iter()
            .map(|s| {
                if s.owner.is_none() {
                    runtime_slots
                        .get(authored.str(s.name))
                        .cloned()
                        .unwrap_or(Value::Unit)
                } else {
                    Value::Unit
                }
            })
            .collect();

        let failures: HashMap<String, String> = session.failed_resources().into_iter().collect();
        let mut resources = Vec::with_capacity(authored.resources.len());
        let mut failed_resources = Vec::with_capacity(authored.resources.len());
        for r in &authored.resources {
            let name = authored.str(r.name);
            if let Some(msg) = failures.get(name) {
                resources.push(None);
                failed_resources.push(Some(msg.clone()));
            } else if let Some(val) = session.resource_settled_value(name) {
                resources.push(Some(val.clone()));
                failed_resources.push(None);
            } else if r.initial.len != 0 {
                resources.push(Value::from_bytes(authored.bytes(r.initial)).ok());
                failed_resources.push(None);
            } else if let Some(val) = self.resource_by_name(name) {
                resources.push(Some(val.clone()));
                failed_resources.push(None);
            } else {
                resources.push(None);
                failed_resources.push(None);
            }
        }

        let routes = authored
            .router
            .is_some()
            .then(|| Routes::new(&authored))
            .transpose()?;
        let derives: Vec<Option<Rc<[Step]>>> = authored
            .derives
            .iter()
            .map(|row| {
                exact_core_eval::lower(authored.code(row.body))
                    .ok()
                    .map(Rc::from)
            })
            .collect();
        let mut eval = EvalState {
            slots,
            resources,
            failed_resources,
            routes,
            now_ms: session.now(),
            derives,
            cached_derives: vec![None; authored.derives.len()],
        };
        // Initialize owned (scoped/arm) slots from their plan initializers so expressions
        // inside mounted regions/component uses evaluate against real values.
        for (i, s) in authored.slots.iter().enumerate() {
            if s.owner.is_some() && s.init.len > 0 {
                if let Ok(val) = eval.eval_in(&authored, s.init, &[]) {
                    eval.slots[i] = val;
                }
            }
        }
        // Also populate local slots inside expanded component uses or regions from
        // their live session slots if available by name.
        for (i, slot) in self.plan.slots.iter().enumerate() {
            if slot.owner.is_some() {
                if let Some(v) = session.slot(SlotsId(i as u32)) {
                    let name = self.plan.str(slot.name);
                    for (ai, aslot) in authored.slots.iter().enumerate() {
                        if aslot.owner.is_some() && authored.str(aslot.name) == name {
                            eval.slots[ai] = v.clone();
                        }
                    }
                }
            }
        }

        let mut builder = Builder {
            plan: &authored,
            eval: &eval,
            ops: Vec::new(),
            next_id: 1,
            sites: HashMap::new(),
            tokens: HashMap::new(),
            tuples: HashMap::new(),
            active_regions: BTreeSet::new(),
            row_keys: HashMap::new(),
            roots: Vec::new(),
        };
        builder.build_roots();

        let mut kernel = Kernel::new(Box::new(exact_kernel::MonospaceMeasurer::default()));
        if !builder.ops.is_empty() {
            let root = builder.roots.first().copied().unwrap_or(1);
            kernel
                .apply(root, 1, &builder.ops)
                .map_err(|e| format!("dev style snapshot kernel apply failed: {e:?}"))?;
        }

        // Pair CoreEngine Node IDs with snapshot Kernel ViewIds by (authored NodesId, row_keys) in tree order.
        let core = session.core();
        let reader = session.reader();
        let mut core_entries: HashMap<(u32, Vec<String>), Vec<Node>> = HashMap::new();
        let mut stack: Vec<exact_core::SlotId> =
            self.view.sites.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            if let Some((_, site)) = self.view.sites.site(core, id) {
                if site.declaration != exact_core_plan::lists::VIEW {
                    if let Some(node) = self.view.numbers.held(id).or_else(|| reader.number(id)) {
                        let keys = row_keys_for(core, id);
                        let orig = self
                            .inspect
                            .origin
                            .as_ref()
                            .map_or(site.declaration, |o| o.node(site.declaration).0 .0);
                        core_entries.entry((orig, keys)).or_default().push(node);
                    }
                }
            }
            let order = reader.child_order(id);
            for i in (0..order.len()).rev() {
                if let Some(child) = order.get(i) {
                    stack.push(child);
                }
            }
        }

        let mut snap_entries: HashMap<(u32, Vec<String>), Vec<ViewId>> = HashMap::new();
        let mut rstack = kernel.roots();
        rstack.reverse();
        while let Some(view) = rstack.pop() {
            let Some(shown) = kernel.node(view) else {
                continue;
            };
            if let Some((site, _)) = builder.sites.get(&view) {
                let keys = builder.row_keys.get(&view).cloned().unwrap_or_default();
                snap_entries.entry((site.0, keys)).or_default().push(view);
            }
            rstack.extend(shown.children().into_iter().rev());
        }

        let mut core_to_kernel = HashMap::new();
        let mut kernel_to_core = HashMap::new();
        for (key, core_nodes) in core_entries {
            if let Some(snap_nodes) = snap_entries.get(&key) {
                for (c, r) in core_nodes.into_iter().zip(snap_nodes.iter().copied()) {
                    core_to_kernel.insert(c, r);
                    kernel_to_core.insert(r, c);
                }
            }
        }

        let Builder {
            sites,
            tokens,
            tuples,
            active_regions,
            ..
        } = builder;

        Ok(DevStyleSnapshot {
            plan: authored,
            kernel,
            core_to_kernel,
            kernel_to_core,
            sites,
            tokens,
            tuples,
            active_regions,
            viewport_dark: false,
            eval,
        })
    }
}

/// Project a static [`Plan`] (at its initial state, or with explicit root slot overrides) into a
/// [`DevStyleSnapshot`] without booting `CoreEngine`.
pub fn project_static_snapshot(
    plan: &Plan,
    slot_overrides: &[(&str, Value)],
) -> Result<DevStyleSnapshot, String> {
    let routes = plan
        .router
        .is_some()
        .then(|| Routes::new(plan))
        .transpose()?;
    let derives: Vec<Option<Rc<[Step]>>> = plan
        .derives
        .iter()
        .map(|row| {
            exact_core_eval::lower(plan.code(row.body))
                .ok()
                .map(Rc::from)
        })
        .collect();
    let resources: Vec<Option<Value>> = plan
        .resources
        .iter()
        .map(|r| {
            if r.initial.len != 0 {
                Value::from_bytes(plan.bytes(r.initial)).ok()
            } else {
                None
            }
        })
        .collect();
    let mut eval = EvalState {
        slots: vec![Value::Unit; plan.slots.len()],
        resources,
        failed_resources: vec![None; plan.resources.len()],
        routes,
        now_ms: 0.0,
        derives,
        cached_derives: vec![None; plan.derives.len()],
    };
    if let (Some(router_slot), Some(r)) = (plan.router, eval.routes.as_ref()) {
        if let Ok(v) = r.launch("/") {
            eval.slots[router_slot.0 as usize] = v;
        }
    }
    for (i, s) in plan.slots.iter().enumerate() {
        if Some(SlotsId(i as u32)) != plan.router && s.init.len > 0 {
            if let Ok(val) = eval.eval_in(plan, s.init, &[]) {
                eval.slots[i] = val;
            }
        }
    }
    for &(name, ref val) in slot_overrides {
        for (i, s) in plan.slots.iter().enumerate() {
            if s.owner.is_none() && plan.str(s.name) == name {
                eval.slots[i] = val.clone();
            }
        }
    }
    let mut builder = Builder {
        plan,
        eval: &eval,
        ops: Vec::new(),
        next_id: 1,
        sites: HashMap::new(),
        tokens: HashMap::new(),
        tuples: HashMap::new(),
        active_regions: BTreeSet::new(),
        row_keys: HashMap::new(),
        roots: Vec::new(),
    };
    builder.build_roots();
    let mut kernel = Kernel::new(Box::new(exact_kernel::MonospaceMeasurer::default()));
    if !builder.ops.is_empty() {
        let root = builder.roots.first().copied().unwrap_or(1);
        kernel
            .apply(root, 1, &builder.ops)
            .map_err(|e| format!("static kernel apply failed: {e:?}"))?;
    }
    let mut core_to_kernel = HashMap::new();
    let mut kernel_to_core = HashMap::new();
    for &view in builder.sites.keys() {
        core_to_kernel.insert(view, view);
        kernel_to_core.insert(view, view);
    }
    let Builder {
        sites,
        tokens,
        tuples,
        active_regions,
        ..
    } = builder;
    Ok(DevStyleSnapshot {
        plan: plan.clone(),
        kernel,
        core_to_kernel,
        kernel_to_core,
        sites,
        tokens,
        tuples,
        active_regions,
        viewport_dark: false,
        eval,
    })
}

/// Project a static [`Plan`] (at its initial state, with no running `CoreEngine`) into an
/// `exact_kernel::Kernel` using `exact-core-eval` + `exact-plan-kernel-helpers`.
pub fn project_static_kernel(plan: &Plan) -> Result<Kernel, String> {
    project_static_snapshot(plan, &[]).map(DevStyleSnapshot::into_kernel)
}
