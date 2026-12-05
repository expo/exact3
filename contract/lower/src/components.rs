//! Compiled-once component lowering (LLP 1191 S4a, LLP 1210.002 D1/D2).
//!
//! Pure display, stateful, interactive (own actions & handlers), slot-bearing, and
//! route-screen resource-owning components compile once into `component_defs` /
//! `component_uses` / `component_slot_fills` with frame layouts (`prop_slots`,
//! `local_state_slots`, `derive_indices`, `action_indices`, `resource_indices`,
//! `view_root`), `resources[].owner`, and per-use `call_site_span` provenance.

use crate::{err, operand, root_names, LowerError, Lowerer};
use contract_syntax::{Attr, Component, Expr, Node, Span};
use contract_types::{Checked, Ref, Types};
use exact_plan::asm::Asm;
use exact_plan::{
    ActionsId, ActionsRange, ArgsRange, ArmsId, ComponentDefsId, ComponentSlotFillsRange,
    ComponentSlotFillsRow, ComponentUsesRow, DerivesId, DerivesRange, NodesId, Plan, RegionKind,
    ResourcesId, ResourcesRange, SlotsId, SlotsRange, TypesId, Value,
};
use exact_scene_schema::NodeType;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Ancestors under which a use stays inline: each sets a flag a body's lowering reads
/// (`svg_depth`, `row_depth`, `in_dl_group`, a paragraph or a `select` parent).
const BAD_TAGS: &[&str] = &[
    "button", "canvas", "dialog", "dl", "g", "list", "ol", "option", "p", "select", "svg", "table",
    "text", "time", "tr", "ul",
];
/// The element tags a compiled body may hold. Their lowering reads `parent_tag` only for
/// a paragraph, `select`, table or SVG parent, which [`PLAIN`] and [`BAD_TAGS`] exclude.
const BODY_TAGS: &[&str] = &[
    "view", "column", "row", "text", "image", "hr", "button", "input", "header", "main", "section",
    "footer", "nav", "span",
];
/// What each use's nearest enclosing element must be.
const PLAIN: &[&str] = &["view", "column", "row", "main", "section", "header"];
/// What a body's root may be: its own lowering then reads `parent_tag` only to ask
/// whether it is a paragraph, which no use under a [`PLAIN`] container is in.
const ROOTS: &[&str] = &[
    "view", "column", "row", "text", "button", "header", "main", "section",
];
/// Attributes whose lowering reads an ancestor, a sibling or the document root.
const PLACED_ATTRS: &[&str] = &[
    "-exact-menu-keys",
    "-exact-menu-remove",
    "contextTarget",
    "delete",
    "historyswipe",
    "listStyle",
    "navigate",
    "popover",
    "role",
    "surface",
    "swipeLeading",
    "swipeTrailing",
    "wrap-flow",
];
/// Nested unsettled derive reads a compiled body may add: the VM nests 64,
/// and a caller's argument may already be [`crate::sharing::MAX_SHARED_DEPTH`] deep.
const DERIVE_DEPTH: usize = 64 - crate::sharing::MAX_SHARED_DEPTH - 1;

#[derive(Debug, Clone)]
pub(crate) struct CompiledDef<'a> {
    pub(crate) id: ComponentDefsId,
    pub(crate) ci: usize,
    pub(crate) arm: ArmsId,
    pub(crate) instance: u32,
    pub(crate) popover_child: bool,
    props: DerivesRange,
    component: &'a Component,
}

/// The name tables an expression or action of one declaration compiles against.
pub(crate) struct Mappings<'a> {
    root: &'a Component,
    slots: Vec<SlotsId>,
    slot_names: HashMap<&'a str, Result<usize, usize>>,
    derives: Vec<DerivesId>,
    resources: Vec<ResourcesId>,
    actions: Vec<ActionsId>,
    action_names: HashMap<&'a str, usize>,
    active: (usize, DerivesRange, Option<u32>),
}

impl<'a> Mappings<'a> {
    fn new(root: &'a Component) -> Self {
        let active = (0, DerivesRange::default(), None);
        Self {
            root,
            slots: Vec::new(),
            slot_names: HashMap::new(),
            derives: Vec::new(),
            resources: Vec::new(),
            actions: Vec::new(),
            action_names: HashMap::new(),
            active,
        }
    }
}

#[derive(Default)]
pub(crate) struct Compiled<'a> {
    pub(crate) defs: BTreeMap<String, CompiledDef<'a>>,
    pub(crate) active_component: usize,
    pub(crate) active_props: DerivesRange,
    pub(crate) active_instance: Option<u32>,
    /// The declaration being lowered, `None` for the root: a queued choice compiles in it.
    pub(crate) active_def: Option<ComponentDefsId>,
    /// Next static `slot_site_id` for `Node::Children` within the active component def.
    pub(crate) next_slot_site: u32,
    /// Each lowered declaration's name tables, for choices compiled after it.
    mappings: BTreeMap<u32, Mappings<'a>>,
}

/// Whether an attribute's lowering reads its place, or binds a non-own handler.
fn placed(a: &Attr) -> bool {
    PLACED_ATTRS.contains(&a.name.as_str())
        || a.name.starts_with("navigation")
        || contract_analyze::is_handler(&a.name, &a.value)
}

/// Whether an attribute on a node inside component `c` is placed (allowing handlers
/// targeting `c`'s own declared actions).
fn placed_in_component(c: &Component, a: &Attr) -> bool {
    if PLACED_ATTRS.contains(&a.name.as_str()) || a.name.starts_with("navigation") {
        return true;
    }
    if contract_analyze::is_handler(&a.name, &a.value) {
        let target = match &a.value {
            Expr::Ident(n, _) | Expr::Call(n, _, _) => Some(n.as_str()),
            _ => None,
        };
        // Only own declared actions compile inside the component def; action-prop
        // handlers stay inline until static action-prop dispatch is lowered.
        return !target.is_some_and(|n| c.actions.iter().any(|act| act.name == n));
    }
    false
}

/// Whether every action of `c` only writes `c`'s own local states (no sends, no
/// cross-component action-prop tail calls).
fn own_actions_compilable(c: &Component) -> bool {
    let state_names: BTreeSet<&str> = c.states.iter().map(|s| s.name.as_str()).collect();
    c.actions.iter().all(|a| {
        a.effects()
            .iter()
            .all(|e| !e.send && state_names.contains(e.target))
            && !action_has_prop_call(&a.body, c)
    })
}

fn action_has_prop_call(stmts: &[contract_syntax::Stmt], c: &Component) -> bool {
    use contract_syntax::Stmt;
    stmts.iter().any(|st| match st {
        Stmt::Command { name, .. } => {
            c.props.iter().any(|p| p.name == *name) || c.injects.iter().any(|p| p.name == *name)
        }
        Stmt::Send { .. } | Stmt::Refresh { .. } => true,
        Stmt::If {
            then, otherwise, ..
        } => action_has_prop_call(then, c) || action_has_prop_call(otherwise, c),
        Stmt::Match { some, none, .. } => {
            action_has_prop_call(&some.1, c) || action_has_prop_call(none, c)
        }
        _ => false,
    })
}

/// Whether a declaration's own view can be lowered once, away from its uses. `classes`:
/// whether a `class` may appear, which holds when no style brings a [`placed`] row.
fn compilable_view(c: &Component, classes: bool) -> bool {
    if !c.view.first().is_some_and(|root| {
        c.view.len() == 1
            && matches!(root, Node::Element { tag, .. } if ROOTS.contains(&tag.as_str()))
    }) {
        return false;
    }
    Node::walk(&c.view).all(|n| match n {
        Node::Element { tag, attrs, .. } => {
            BODY_TAGS.contains(&tag.as_str())
                && attrs
                    .iter()
                    .all(|a| !placed_in_component(c, a) && (classes || a.name != "class"))
        }
        Node::Children { .. } => c.slot,
        Node::Use { .. } => false,
        _ => true,
    })
}

fn reads_prop(expr: &Expr, prop: &dyn Fn(&str) -> bool) -> bool {
    matches!(expr, Expr::Ident(name, _) | Expr::Call(name, _, _) if prop(name))
        || expr
            .scoped_operands()
            .any(|(child, binds)| reads_prop(child, &|name| !binds.contains(name) && prop(name)))
}

fn static_edit_attr<'a>(nodes: &'a [Node], prop: &dyn Fn(&str) -> bool) -> Option<&'a Attr> {
    nodes.iter().find_map(|node| {
        if let Node::Element { attrs, .. } = node {
            if let Some(attr) = attrs
                .iter()
                .find(|attr| attr.written && attr.name == "testId" && reads_prop(&attr.value, prop))
            {
                return Some(attr);
            }
        }
        let bound_reads_prop = match node {
            Node::Each { list, .. } => reads_prop(list, prop),
            Node::Match { subject, .. } => reads_prop(subject, prop),
            _ => false,
        };
        node.scoped_child_lists()
            .into_iter()
            .find_map(|(children, binds)| {
                static_edit_attr(children, &|name| {
                    if binds.contains(name) {
                        bound_reads_prop
                    } else {
                        prop(name)
                    }
                })
            })
    })
}

fn prop_edit(c: &Component) -> Option<&Attr> {
    if c.props.is_empty() {
        return None;
    }
    let mut names: BTreeSet<&str> = c.props.iter().map(|p| p.name.as_str()).collect();
    for i in derive_order(c) {
        let derive = &c.derives[i];
        if reads_prop(&derive.expr, &|name| names.contains(name)) {
            names.insert(&derive.name);
        }
    }
    static_edit_attr(&c.view, &|name| names.contains(name))
}

/// The deepest chain of unsettled derive reads a use of `c` starts, a prop read one more.
fn derive_depth(c: &Component) -> usize {
    let index: BTreeMap<_, _> = (c.derives.iter().enumerate())
        .map(|(i, d)| (d.name.as_str(), i))
        .collect();
    let props: BTreeSet<_> = c.props.iter().map(|p| p.name.as_str()).collect();
    let mut depth = vec![0usize; c.derives.len()];
    for i in derive_order(c) {
        let (mut most, mut operands) = (0, vec![&c.derives[i].expr]);
        while let Some(e) = operands.pop() {
            if let Expr::Ident(n, _) | Expr::Call(n, _, _) = e {
                match index.get(n.as_str()) {
                    Some(&d) if d != i => most = most.max(depth[d]),
                    _ if props.contains(n.as_str()) => most = most.max(1),
                    _ => {}
                }
            }
            operands.extend(e.operands());
        }
        depth[i] = most + 1;
    }
    depth.into_iter().max().unwrap_or(0).max(1)
}

/// Each retained use's context in an expanded view: `Some((popover child, under popover))`
/// when its nearest element is a [`PLAIN`] container with no [`BAD_TAGS`] or role-scoped
/// ancestor, else `None`.
fn use_contexts(view: &[Node]) -> BTreeMap<&str, Vec<Option<(bool, bool)>>> {
    let scoped = |v: &Expr| matches!(v, Expr::Str(r, _) if r == "tabpanel" || r == "alertdialog");
    let mut out = BTreeMap::<&str, Vec<Option<(bool, bool)>>>::new();
    // (node, nearest element plain, nearest element a popover, any ancestor a popover, a bad ancestor)
    let mut stack: Vec<_> = (view.iter().rev())
        .map(|n| (n, false, false, false, false))
        .collect();
    while let Some((n, plain, pop, in_pop, bad)) = stack.pop() {
        let (plain, pop, in_pop, bad) = match n {
            Node::Use { name, children, .. } => {
                let context = (plain && !bad).then_some((pop, in_pop));
                out.entry(name).or_default().push(context);
                for c in children.iter().rev() {
                    stack.push((c, plain, pop, in_pop, bad));
                }
                continue;
            }
            Node::Element { tag, attrs, .. } => {
                let is_pop = attrs.iter().any(|a| a.name == "popover");
                (
                    PLAIN.contains(&tag.as_str()),
                    is_pop,
                    in_pop || is_pop,
                    bad || BAD_TAGS.contains(&tag.as_str())
                        || attrs.iter().any(|a| a.name == "role" && scoped(&a.value)),
                )
            }
            _ => (plain, pop, in_pop, bad),
        };
        for kids in n.child_lists().into_iter().rev() {
            stack.extend(kids.iter().rev().map(|c| (c, plain, pop, in_pop, bad)));
        }
    }
    out
}

pub(crate) struct Prepared {
    pub(crate) expanded: contract_types::Expanded,
    pub(crate) components: Vec<Component>,
    pub(crate) eligible: BTreeMap<String, bool>,
    pub(crate) types: Types,
}

/// Select components eligible for compiled-once `component_defs` lowering:
/// - Display, stateful, interactive (own actions/handlers), and slot-bearing components
///   with >= 2 uses under a plain container in one popover context;
/// - Route-screen components owning local `resource`s (even with 1 use; LLP 1210.002 D2).
/// `None` keeps the whole file on inline expansion.
pub(crate) fn prepare(
    checked: &Checked<'_>,
    mut warnings: Option<&mut Vec<LowerError>>,
) -> Option<Prepared> {
    let file = checked.file;
    let anchored = |c: &Component| {
        Node::walk(&c.view).any(|n| {
            matches!(n, Node::Element { attrs, .. } if attrs.iter().any(|a| a.name == "contextTarget"))
        })
    };
    if file.components.len() <= 1 || file.components.iter().any(anchored) {
        return None;
    }
    let classes = !file.styles.iter().any(|s| s.attrs.iter().any(placed));
    let mut keep = BTreeSet::new();
    let mut route_resource_comps = BTreeSet::new();
    let mut edit_attrs = BTreeMap::new();
    for (ci, c) in file.components.iter().enumerate().skip(1) {
        let Some(ct) = checked.types.components.get(ci) else {
            continue;
        };
        let has_owned_resources = c
            .resources
            .iter()
            .any(|r| !crate::device_facts::reads_device(r));
        let route_screen =
            has_owned_resources && contract_types::is_route_screen_component(file, &c.name);
        if has_owned_resources && !route_screen {
            continue;
        }
        let own = c.mutations.is_empty()
            && c.tasks.is_empty()
            && c.sequences.is_empty()
            && c.tools.is_empty()
            && c.provides.is_empty()
            && c.injects.is_empty()
            && c.params.list.is_empty()
            && c.anatomy.is_empty()
            && c.resources
                .iter()
                .all(|r| crate::device_facts::reads_device(r) || route_screen)
            && own_actions_compilable(c);
        let typed = (ct.props.iter())
            .all(|t| !matches!(t, contract_types::Ty::Action(_)) && t.is_complete())
            && ct.slots.iter().all(contract_types::Ty::is_complete)
            && ct.derives.iter().all(contract_types::Ty::is_complete)
            && ct.resources.iter().all(contract_types::Ty::is_complete)
            && ct
                .actions
                .iter()
                .all(|ps| ps.iter().all(contract_types::Ty::is_complete));
        if own && typed && compilable_view(c, classes) && derive_depth(c) <= DERIVE_DEPTH {
            keep.insert(c.name.clone());
            if route_screen {
                route_resource_comps.insert(c.name.clone());
            }
            if let Some(attr) = prop_edit(c) {
                edit_attrs.insert(c.name.as_str(), attr);
            }
        }
    }
    let views = file.components.iter().flat_map(|c| Node::walk(&c.view));
    let mut used_comps: BTreeSet<&str> = views
        .filter_map(|n| match n {
            Node::Use { name, children, .. } => {
                let target_is_slot = file
                    .components
                    .iter()
                    .find(|c| c.name == *name)
                    .is_some_and(|c| c.slot);
                (children.is_empty() || target_is_slot).then_some(name.as_str())
            }
            _ => None,
        })
        .collect();
    if let Some(routes) = &file.routes {
        for row in &routes.rows {
            if let Some(name) = &row.component {
                used_comps.insert(name.as_str());
            }
        }
    }
    keep.retain(|name| used_comps.contains(name.as_str()));
    loop {
        if keep.is_empty() {
            return None;
        }
        let (ex, called, errors) = contract_types::expand::expand_selective(file, &keep);
        let contexts = use_contexts(&ex.root.view);
        let mut kept = BTreeMap::new();
        let before = keep.len();
        keep.retain(|name| {
            let all = contexts.get(name.as_str()).map_or(&[][..], Vec::as_slice);
            let min_uses = if route_resource_comps.contains(name) {
                1
            } else {
                2
            };
            let first = all.first().copied().flatten();
            let common = first.filter(|_| all.len() >= min_uses && all.iter().all(|c| *c == first));
            if let Some((popover_child, in_popover)) = common {
                if in_popover
                    && file
                        .components
                        .iter()
                        .find(|c| c.name == *name)
                        .is_some_and(|c| {
                            Node::walk(&c.view)
                                .any(|n| matches!(n, Node::Element { tag, .. } if tag == "button"))
                        })
                {
                    return false;
                }
                if !route_resource_comps.contains(name) {
                    if let Some(attr) = edit_attrs.get(name.as_str()) {
                        if let Some(out) = warnings.as_deref_mut() {
                            out.push(LowerError {
                                id: "lower-component-inline",
                                message: format!("`{name}` expands inline because its `{}` reads a prop and the edit tool resolves that attribute statically", attr.name),
                                span: attr.span,
                            });
                        }
                        return false;
                    }
                }
                kept.insert(name.clone(), popover_child);
            }
            common.is_some()
        });
        if keep.len() == before {
            if !errors.is_empty() {
                return None;
            }
            let full = &checked.expanded.root;
            let mut types = checked.types.clone();
            if ex.root.states.len() != full.states.len()
                || ex.root.actions.len() != full.actions.len()
            {
                types.components[0] =
                    contract_types::check_expanded_root(file, &checked.types, &ex);
            }
            return Some(Prepared {
                expanded: ex,
                components: called,
                eligible: kept,
                types,
            });
        }
    }
}

fn derive_order(c: &Component) -> Vec<usize> {
    let names: BTreeMap<_, _> = c
        .derives
        .iter()
        .enumerate()
        .map(|(i, d)| (d.name.as_str(), i))
        .collect();
    let (mut vis, mut order) = (
        vec![false; c.derives.len()],
        Vec::with_capacity(c.derives.len()),
    );
    fn visit(
        i: usize,
        c: &Component,
        names: &BTreeMap<&str, usize>,
        vis: &mut [bool],
        out: &mut Vec<usize>,
    ) {
        if std::mem::replace(&mut vis[i], true) {
            return;
        }
        let mut operands = vec![&c.derives[i].expr];
        while let Some(e) = operands.pop() {
            if let Expr::Ident(n, _) | Expr::Call(n, _, _) = e {
                if let Some(&d) = names.get(n.as_str()).filter(|&&d| d != i) {
                    visit(d, c, names, vis, out);
                }
            }
            operands.extend(e.operands());
        }
        out.push(i);
    }
    for i in 0..c.derives.len() {
        visit(i, c, &names, &mut vis, &mut order);
    }
    order
}

impl<'a> Lowerer<'a> {
    /// Pass 1: declare `component_defs` rows, synthetic arms, and value-prop derives.
    pub(crate) fn declare_component_defs(
        &mut self,
        called_comps: &'a [Component],
        eligible: &BTreeMap<String, bool>,
        instances: &[contract_types::Instance],
    ) -> Result<(), LowerError> {
        let unit = self.b.constant(&Value::Unit);
        for (ci, c) in called_comps.iter().enumerate().skip(1) {
            let Some(&popover_child) = eligible.get(&c.name) else {
                continue;
            };
            let arm = self
                .b
                .region(RegionKind::When, None, None, 0, unit, unit, 2)
                .1[0];
            let instance = instances
                .iter()
                .position(|i| i.component == c.name)
                .unwrap_or(0) as u32;
            if let Some(sites) = &mut self.sites {
                sites.region(0, c.span, Some(instance));
            }
            let start = self.b.plan().derives.len() as u32;
            for (pi, p) in c.props.iter().enumerate() {
                let ty = self.ty_id(&self.types.components[ci].props[pi])?;
                let id = self.b.derive(&format!("{}::{}", c.name, p.name), ty, unit);
                self.b.set_derive_unsettled(id, Some(arm));
            }
            let props = DerivesRange {
                start,
                len: c.props.len() as u32,
            };
            let id = self.b.component_def(&c.name, arm, props);
            self.components.defs.insert(
                c.name.clone(),
                CompiledDef {
                    id,
                    ci,
                    arm,
                    instance,
                    popover_child,
                    props,
                    component: c,
                },
            );
        }
        Ok(())
    }

    /// Pass 2: lower each declared component's state, derives, owned resources, actions,
    /// and view under its own name tables, then restore the root's.
    pub(crate) fn lower_component_bodies(&mut self) -> Result<(), LowerError> {
        let mut root = Mappings::new(self.root);
        let root_resources: BTreeMap<String, ResourcesId> = self
            .root
            .resources
            .iter()
            .enumerate()
            .map(|(i, r)| (r.name.clone(), self.resources[i]))
            .collect();
        self.swap_mappings(&mut root);
        let flags = (self.popover_child, self.button_context);
        let lowered = self.lower_bodies(&root_resources);
        (self.popover_child, self.button_context) = flags;
        self.components.active_def = None;
        self.swap_mappings(&mut root);
        lowered
    }

    fn lower_bodies(
        &mut self,
        root_resources: &BTreeMap<String, ResourcesId>,
    ) -> Result<(), LowerError> {
        let unit = self.b.constant(&Value::Unit);
        for def in self.components.defs.values().cloned().collect::<Vec<_>>() {
            let (c, ct) = (def.component, &self.types.components[def.ci]);
            let scope = self.types.component_scope(c, ct);
            let mut tables = Mappings::new(c);
            tables.active = (def.ci, def.props, Some(def.instance));
            tables.slot_names = root_names::slots(c);
            tables.action_names = root_names::first(c.actions.iter().map(|a| a.name.as_str()));
            self.swap_mappings(&mut tables);
            self.components.active_def = Some(def.id);
            self.components.next_slot_site = 0;
            (self.popover_child, self.button_context) = (def.popover_child, None);

            // 1. Local state slots (owned by `def.arm`).
            let slot_start = self.b.plan().slots.len() as u32;
            self.slots = Vec::with_capacity(c.states.len());
            for (si, s) in c.states.iter().enumerate() {
                let ty = self.ty_id(&ct.slots[si])?;
                let id = self.b.slot(&s.name, ty, unit);
                self.b.set_slot_owner(id, def.arm);
                self.slots.push(id);
            }
            let local_state_slots = SlotsRange {
                start: slot_start,
                len: c.states.len() as u32,
            };

            // 2. Local derives (unsettled, owned by `def.arm`).
            let order = derive_order(c);
            let derive_start = self.b.plan().derives.len() as u32;
            self.derives = vec![DerivesId(0); c.derives.len()];
            for &di in &order {
                let ty = self.ty_id(&ct.derives[di])?;
                let id = self.b.derive(&c.derives[di].name, ty, unit);
                self.b.set_derive_unsettled(id, Some(def.arm));
                self.derives[di] = id;
            }
            let derive_indices = DerivesRange {
                start: derive_start,
                len: c.derives.len() as u32,
            };

            // 3. Component-owned resources (`resources[].owner = Some(def.arm)`), or hoisted device facts.
            let res_start = self.b.plan().resources.len() as u32;
            let mut owned_res_count = 0u32;
            self.resources = Vec::with_capacity(c.resources.len());
            for (ri, r) in c.resources.iter().enumerate() {
                if crate::device_facts::reads_device(r) {
                    let hoisted = crate::device_facts::hoisted_name(&c.name, &r.name);
                    if let Some(&id) = root_resources.get(&hoisted) {
                        self.resources.push(id);
                        continue;
                    }
                }
                let ty = self.ty_id(&ct.resources[ri])?;
                let id = self.b.resource(&r.name, &r.source, &[], ty, None);
                if r.transient {
                    self.b.set_resource_transient(id);
                }
                self.b.set_resource_owner(id, def.arm);
                self.resources.push(id);
                owned_res_count += 1;
            }
            let resource_indices = ResourcesRange {
                start: res_start,
                len: owned_res_count,
            };

            // 4. Component actions (writing component-owned local slots).
            let action_start = self.b.plan().actions.len() as u32;
            self.actions = Vec::with_capacity(c.actions.len());
            for (ai, a) in c.actions.iter().enumerate() {
                let params: Vec<(String, TypesId)> = a
                    .params
                    .iter()
                    .enumerate()
                    .map(|(pi, p)| Ok((p.name.clone(), self.ty_id(&ct.actions[ai][pi])?)))
                    .collect::<Result<_, LowerError>>()?;
                let params_ref: Vec<(&str, TypesId)> =
                    params.iter().map(|(n, t)| (n.as_str(), *t)).collect();
                let mut writes: Vec<_> = a
                    .effects()
                    .iter()
                    .map(|e| self.slot_named(e.target))
                    .collect();
                writes.sort_unstable_by_key(|slot| slot.0);
                writes.dedup();
                let id = self.b.action(&a.name, &params_ref, &writes, unit);
                self.actions.push(id);
            }
            let action_indices = ActionsRange {
                start: action_start,
                len: c.actions.len() as u32,
            };

            // 5. Lower initializers, derive bodies, resource arguments, and action bodies.
            for (si, s) in c.states.iter().enumerate() {
                let code = self.expr_code(&s.expr, &scope, 0)?;
                self.b.set_slot_init(self.slots[si], code);
            }
            for &di in &order {
                let code = self.expr_code(&c.derives[di].expr, &scope, 0)?;
                self.b.set_derive_body(self.derives[di], code);
            }
            if owned_res_count > 0 {
                self.resource_args(c, &scope)?;
                for (ri, r) in c.resources.iter().enumerate() {
                    if crate::device_facts::reads_device(r) {
                        continue;
                    }
                    let Some(p) = &r.placeholder else { continue };
                    if p.source == contract_types::placeholder::EMPTY {
                        let value = contract_types::placeholder::materialize(
                            &ct.resources[ri],
                            &p.args,
                            &self.types.shapes,
                            &r.name,
                            p.span,
                        )
                        .map_err(|errors| LowerError {
                            id: errors[0].id,
                            message: errors[0].message.clone(),
                            span: errors[0].span,
                        })?;
                        self.b
                            .set_resource_placeholder_value(self.resources[ri], &value);
                    }
                }
            }
            for (ai, a) in c.actions.iter().enumerate() {
                let mut inner = scope.clone();
                let mut params = Vec::with_capacity(a.params.len());
                for (pi, p) in a.params.iter().enumerate() {
                    let at: u16 = operand(pi, p.span, |most| {
                        format!(
                            "parameter `{}` is number {pi} of action `{}`, past {most}",
                            p.name, a.name
                        )
                    })?;
                    params.push((
                        p.name.clone(),
                        Ref::Param(u32::from(at)),
                        ct.actions[ai][pi].clone(),
                    ));
                }
                inner.push(params);
                let mut asm = Asm::new();
                let mut locals = 0u16;
                self.block(&mut asm, &a.body, &inner, &mut locals)?;
                let code = self.b.code(asm);
                self.b.set_action_body(self.actions[ai], code);
            }

            // 6. Lower the component's view and record frame layout metadata.
            let first_node = self.b.plan().nodes.len();
            self.nodes(&c.view, None, Some(def.arm), &scope, 0, None)?;
            let view_root = (self.b.plan().nodes.len() > first_node)
                .then_some(NodesId(first_node as u32))
                .filter(|&id| self.b.plan().node(id).arm == Some(def.arm));
            self.b.set_component_def_layout(
                def.id,
                c.props.len() as u32,
                local_state_slots,
                derive_indices,
                action_indices,
                resource_indices,
                view_root,
                Plan::pack_span(c.span.line, c.span.col),
            );
            self.swap_mappings(&mut tables);
            self.components.mappings.insert(def.id.0, tables);
        }
        Ok(())
    }

    /// Lower a `Node::Children` slot site inside a compiled `component_defs` body into
    /// a static placeholder node (zero runtime closures; fills bind via `slot_fill_refs`).
    pub(crate) fn lower_component_slot_site(
        &mut self,
        _span: Span,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
    ) -> Result<(), LowerError> {
        let _site_id = self.components.next_slot_site;
        self.components.next_slot_site += 1;
        let _node = self
            .b
            .node(NodeType::View as u8, parent, arm, order, &[], &[], None);
        Ok(())
    }

    fn swap_mappings(&mut self, m: &mut Mappings<'a>) {
        use std::mem::swap;
        swap(&mut self.root, &mut m.root);
        swap(&mut self.slots, &mut m.slots);
        swap(&mut self.slot_names, &mut m.slot_names);
        swap(&mut self.derives, &mut m.derives);
        swap(&mut self.resources, &mut m.resources);
        swap(&mut self.actions, &mut m.actions);
        swap(&mut self.action_names, &mut m.action_names);
        let c = &mut self.components;
        let mut active = (c.active_component, c.active_props, c.active_instance);
        swap(&mut active, &mut m.active);
        (c.active_component, c.active_props, c.active_instance) = active;
    }

    /// Run `f` under the name tables of the declaration `def` (the root's when `None`).
    pub(crate) fn in_declaration<T>(
        &mut self,
        def: Option<ComponentDefsId>,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let Some((id, mut tables)) = def.and_then(|d| self.components.mappings.remove_entry(&d.0))
        else {
            return f(self);
        };
        self.swap_mappings(&mut tables);
        let out = f(self);
        self.swap_mappings(&mut tables);
        self.components.mappings.insert(id, tables);
        out
    }

    /// Lower one `Node::Use` targeting a compiled `ComponentDef`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn lower_component_use(
        &mut self,
        name: &str,
        args: &[Attr],
        children: &[Node],
        span: Span,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
        scope: &contract_types::Scope,
        locals: u16,
    ) -> Result<(), LowerError> {
        let Some(def) = self.components.defs.get(name).cloned() else {
            return err(
                "lower-uninlined-use",
                format!("component `{name}` was not inlined"),
                span,
            );
        };
        let mut codes = Vec::with_capacity(def.component.props.len());
        for prop in &def.component.props {
            let Some(arg) = args.iter().find(|a| a.name == prop.name) else {
                return err(
                    "lower-missing-prop",
                    format!("missing prop `{}` on `{name}`", prop.name),
                    span,
                );
            };
            codes.push(self.expr_code(&arg.value, scope, locals)?);
        }
        // Static slot fill lowering: emit parent-scoped nodes under a fill arm and
        // point `slot_fill_refs` at them (zero runtime closures/thunks).
        let slot_fill_refs = if children.is_empty() {
            ComponentSlotFillsRange::default()
        } else {
            let unit = self.b.constant(&Value::Unit);
            let fill_arm = self
                .b
                .region(RegionKind::When, None, None, 0, unit, unit, 2)
                .1[0];
            let before = self.b.plan().nodes.len();
            self.nodes(children, None, Some(fill_arm), scope, locals, None)?;
            let mut fills = Vec::new();
            for (fill_order, idx) in (before..self.b.plan().nodes.len()).enumerate() {
                let nid = NodesId(idx as u32);
                if self.b.plan().node(nid).parent.is_none()
                    && self.b.plan().node(nid).arm == Some(fill_arm)
                {
                    fills.push(ComponentSlotFillsRow {
                        slot_site_id: 0,
                        node: nid,
                        arm: Some(fill_arm),
                        order: fill_order as u32,
                    });
                }
            }
            self.b.component_slot_fills(&fills)
        };
        self.b.component_use(
            ComponentUsesRow {
                def: def.id,
                parent,
                arm,
                order,
                args: ArgsRange::default(),
                slot_fill_refs,
                call_site_span: Plan::pack_span(span.line, span.col),
            },
            &codes,
        );
        Ok(())
    }
}
