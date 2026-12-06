//! Compiled-once component lowering (LLP 1191 S4a).
//!
//! Only a pure display component is compiled once: it has no state, action, handler,
//! task or resource of its own, uses no other component, and holds nothing whose
//! lowering reads its place (an ancestor's tag or flag, or the document root). A prop
//! that supplies a `testId` keeps the body inline so the editor can see the use's value.

use crate::{err, LowerError, Lowerer};
use contract_syntax::{Attr, Component, Expr, Node, Span};
use contract_types::Checked;
use exact_plan::{ArgsRange, ArmsId, ComponentDefsId, ComponentUsesRow, DerivesId, DerivesRange};
use exact_plan::{NodesId, RegionKind, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Ancestors under which a use stays inline: each sets a flag a body's lowering reads
/// (`svg_depth`, `row_depth`, `in_dl_group`, a paragraph or a `select` parent).
const BAD_TAGS: &[&str] = &[
    "button", "canvas", "dialog", "dl", "g", "list", "ol", "option", "p", "select", "svg", "table",
    "text", "time", "tr", "ul",
];
/// The element tags a compiled body may hold. Their lowering reads `parent_tag` only for
/// a paragraph, `select`, table or SVG parent, which [`PLAIN`] and [`BAD_TAGS`] exclude.
const BODY_TAGS: &[&str] = &["view", "column", "row", "text", "image", "hr"];
/// What each use's nearest enclosing element must be.
const PLAIN: &[&str] = &["view", "column", "row"];
/// What a body's root may be: its own lowering then reads `parent_tag` only to ask
/// whether it is a paragraph, which no use under a [`PLAIN`] container is in.
const ROOTS: &[&str] = &["view", "column", "row", "text"];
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
/// Nested unsettled derive reads a compiled body may add: the VM nests 64
/// (`runner/src/vm.rs`), and a caller's argument may already be
/// [`crate::sharing::MAX_SHARED_DEPTH`] deep.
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

/// The name tables an expression of one declaration compiles against. A body's scope
/// names only its props and derives (it has no state, action, resource or mutation), so
/// the root's other tables stay in place and are never read there.
pub(crate) struct Mappings<'a> {
    root: &'a Component,
    derives: Vec<DerivesId>,
    active: (usize, DerivesRange, Option<u32>),
}

impl<'a> Mappings<'a> {
    fn new(root: &'a Component) -> Self {
        let active = (0, DerivesRange::default(), None);
        Self {
            root,
            derives: Vec::new(),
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
    /// Each lowered declaration's name tables, for choices compiled after it.
    mappings: BTreeMap<u32, Mappings<'a>>,
}

/// Whether an attribute's lowering reads its place, or binds an event.
fn placed(a: &Attr) -> bool {
    PLACED_ATTRS.contains(&a.name.as_str())
        || a.name.starts_with("navigation")
        || contract_analyze::is_handler(&a.name, &a.value)
}

/// Whether a declaration's own view can be lowered once, away from its uses. `classes`:
/// whether a `class` may appear, which holds when no style brings a [`placed`] row.
fn display_only(c: &Component, classes: bool) -> bool {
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
                    .all(|a| !placed(a) && (classes || a.name != "class"))
        }
        Node::Use { .. } | Node::Children { .. } => false,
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

/// Each retained use's context in an expanded view: `Some(popover child)` when its
/// nearest element is a [`PLAIN`] container with no [`BAD_TAGS`] or role-scoped
/// ancestor, else `None`.
fn use_contexts(view: &[Node]) -> BTreeMap<&str, Vec<Option<bool>>> {
    let scoped = |v: &Expr| matches!(v, Expr::Str(r, _) if r == "tabpanel" || r == "alertdialog");
    let mut out = BTreeMap::<&str, Vec<Option<bool>>>::new();
    // (node, nearest element plain, nearest element a popover, a bad ancestor)
    let mut stack: Vec<_> = (view.iter().rev())
        .map(|n| (n, false, false, false))
        .collect();
    while let Some((n, plain, pop, bad)) = stack.pop() {
        let (plain, pop, bad) = match n {
            Node::Use { name, .. } => {
                let context = (plain && !bad).then_some(pop);
                out.entry(name).or_default().push(context);
                continue;
            }
            Node::Element { tag, attrs, .. } => (
                PLAIN.contains(&tag.as_str()),
                attrs.iter().any(|a| a.name == "popover"),
                bad || BAD_TAGS.contains(&tag.as_str())
                    || attrs.iter().any(|a| a.name == "role" && scoped(&a.value)),
            ),
            _ => (plain, pop, bad),
        };
        for kids in n.child_lists().into_iter().rev() {
            stack.extend(kids.iter().rev().map(|c| (c, plain, pop, bad)));
        }
    }
    out
}

pub(crate) type Prepared = (
    contract_syntax::Expanded,
    Vec<Component>,
    BTreeMap<String, bool>,
);

/// Select pure display components with two or more uses reachable from the entry,
/// every use under a plain container in one popover context, and expand the rest of the
/// file inline. `None` keeps the whole file on inline expansion.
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
    let mut edit_attrs = BTreeMap::new();
    for (ci, c) in file.components.iter().enumerate().skip(1) {
        let Some(ct) = checked.types.components.get(ci) else {
            continue;
        };
        let own = c.states.is_empty()
            && c.actions.is_empty()
            && c.resources.is_empty()
            && c.mutations.is_empty()
            && c.tasks.is_empty()
            && c.sequences.is_empty()
            && c.tools.is_empty()
            && c.provides.is_empty()
            && c.injects.is_empty()
            && c.params.list.is_empty()
            && c.anatomy.is_empty();
        let typed = (ct.props.iter())
            .all(|t| !matches!(t, contract_types::Ty::Action(_)) && t.is_complete())
            && ct.derives.iter().all(contract_types::Ty::is_complete);
        if own && typed && display_only(c, classes) && derive_depth(c) <= DERIVE_DEPTH {
            keep.insert(c.name.clone());
            if let Some(attr) = prop_edit(c) {
                edit_attrs.insert(c.name.as_str(), attr);
            }
        }
    }
    // A use with a slot fill is always expanded: a candidate with no other use is
    // dropped before the file is expanded again.
    let views = file.components.iter().flat_map(|c| Node::walk(&c.view));
    let bare: BTreeSet<&str> = (views.filter_map(|n| match n {
        Node::Use { name, children, .. } if children.is_empty() => Some(name.as_str()),
        _ => None,
    }))
    .collect();
    keep.retain(|name| bare.contains(name.as_str()));
    // Dropping a component inlines its uses, which hold no use: one more pass settles.
    loop {
        if keep.is_empty() {
            return None;
        }
        let (ex, called, errors) = contract_syntax::inline::expand_selective(file, &keep);
        let contexts = use_contexts(&ex.root.view);
        let mut kept = BTreeMap::new();
        let before = keep.len();
        keep.retain(|name| {
            let all = contexts.get(name.as_str()).map_or(&[][..], Vec::as_slice);
            let first = all.first().copied().flatten();
            let common = first.filter(|_| all.len() >= 2 && all.iter().all(|c| *c == first));
            if let Some(popover_child) = common {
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
                kept.insert(name.clone(), popover_child);
            }
            common.is_some()
        });
        if keep.len() == before {
            let full = &checked.expanded.root;
            let same = errors.is_empty()
                && ex.root.states.len() == full.states.len()
                && ex.root.actions.len() == full.actions.len();
            return same.then_some((ex, called, kept));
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
        instances: &[contract_syntax::inline::Instance],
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

    /// Pass 2: lower each declared component's derives and view under its own name
    /// tables, then restore the root's.
    pub(crate) fn lower_component_bodies(&mut self) -> Result<(), LowerError> {
        let mut root = Mappings::new(self.root);
        self.swap_mappings(&mut root);
        let flags = (self.popover_child, self.button_context);
        let lowered = self.lower_bodies();
        (self.popover_child, self.button_context) = flags;
        self.components.active_def = None;
        self.swap_mappings(&mut root);
        lowered
    }

    fn lower_bodies(&mut self) -> Result<(), LowerError> {
        let unit = self.b.constant(&Value::Unit);
        for def in self.components.defs.values().cloned().collect::<Vec<_>>() {
            let (c, ct) = (def.component, &self.types.components[def.ci]);
            let scope = self.types.component_scope(c, ct);
            let mut tables = Mappings::new(c);
            tables.active = (def.ci, def.props, Some(def.instance));
            self.swap_mappings(&mut tables);
            let order = derive_order(c);
            self.derives = vec![DerivesId(0); c.derives.len()];
            for &di in &order {
                let ty = self.ty_id(&ct.derives[di])?;
                let id = self.b.derive(&c.derives[di].name, ty, unit);
                self.b.set_derive_unsettled(id, Some(def.arm));
                self.derives[di] = id;
            }
            self.components.active_def = Some(def.id);
            (self.popover_child, self.button_context) = (def.popover_child, None);
            for &di in &order {
                let code = self.expr_code(&c.derives[di].expr, &scope, 0)?;
                self.b.set_derive_body(self.derives[di], code);
            }
            self.nodes(&c.view, None, Some(def.arm), &scope, 0, None)?;
            self.swap_mappings(&mut tables);
            self.components.mappings.insert(def.id.0, tables);
        }
        Ok(())
    }

    fn swap_mappings(&mut self, m: &mut Mappings<'a>) {
        use std::mem::swap;
        swap(&mut self.root, &mut m.root);
        swap(&mut self.derives, &mut m.derives);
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
        for (pi, prop) in def.component.props.iter().enumerate() {
            let value = match args.iter().find(|a| a.name == prop.name) {
                Some(arg) => &arg.value,
                None => match &prop.default {
                    Some(default_expr) => default_expr,
                    None => {
                        return err(
                            "lower-missing-prop",
                            format!("missing prop `{}` on `{name}`", prop.name),
                            span,
                        );
                    }
                },
            };
            let want = self.types.components[def.ci].props.get(pi).cloned();
            let mut asm = exact_plan::asm::Asm::new();
            let mut local_count = locals;
            let have = crate::expr::compile(self, &mut asm, value, scope, &mut local_count)?;
            if let Some(w) = &want {
                crate::tagged_enums::coerce_id(&mut asm, &have, w);
            }
            codes.push(self.b.code(asm));
        }
        self.b.component_use(
            ComponentUsesRow {
                def: def.id,
                parent,
                arm,
                order,
                args: ArgsRange::default(),
            },
            &codes,
        );
        Ok(())
    }
}
