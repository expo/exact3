//! Compiled-once component lowering (LLP 1191 S4a).
//!
//! Only a pure display component is compiled once: it has no state, action, handler,
//! task or resource of its own, uses no other component, and holds nothing whose
//! lowering reads its place (an ancestor's tag or flag, or the document root).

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
    props: Vec<Option<DerivesId>>,
    derives: Vec<usize>,
    component: &'a Component,
}

/// The name tables an expression of one declaration compiles against. A body's scope
/// names only its props and derives (it has no state, action, resource or mutation), so
/// the root's other tables stay in place and are never read there.
pub(crate) struct Mappings<'a> {
    root: &'a Component,
    derives: Vec<DerivesId>,
    active: (usize, Vec<Option<DerivesId>>, Option<u32>),
}

impl<'a> Mappings<'a> {
    fn new(root: &'a Component) -> Self {
        let active = (0, Vec::new(), None);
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
    pub(crate) active_props: Vec<Option<DerivesId>>,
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
    let mut root_slice = c.view.as_slice();
    while let [Node::Match {
        subject: Expr::Some(..),
        some: (_, body),
        none,
        ..
    }] = root_slice
    {
        if !none.is_empty() || body.len() != 1 {
            return false;
        }
        root_slice = body.as_slice();
    }
    if !root_slice.first().is_some_and(|root| {
        root_slice.len() == 1
            && matches!(root, Node::Element { tag, .. } if ROOTS.contains(&tag.as_str()))
    }) {
        return false;
    }
    Node::walk(&c.view).all(|n| match n {
        Node::Element { tag, attrs, .. } => {
            BODY_TAGS.contains(&tag.as_str())
                && attrs
                    .iter()
                    .all(|a| !placed(a) && (classes || !crate::class::is_style_or_class_attr(a)))
        }
        Node::Use { .. } | Node::Children { .. } => false,
        _ => true,
    })
}

fn expr_reads<'a>(value: &'a Expr, names: &mut BTreeSet<&'a str>, bound: &mut Vec<&'a str>) {
    if let Expr::Ident(name, _) = value {
        if !bound.contains(&name.as_str()) {
            names.insert(name);
        }
    }
    for (child, binds) in value.scoped_operands() {
        let start = bound.len();
        bound.extend(binds.iter());
        expr_reads(child, names, bound);
        bound.truncate(start);
    }
}

fn component_reads(component: &Component) -> (BTreeSet<&str>, Vec<usize>) {
    if component.props.is_empty() && component.derives.is_empty() {
        return Default::default();
    }
    fn view<'a>(nodes: &'a [Node], names: &mut BTreeSet<&'a str>, bound: &mut Vec<&'a str>) {
        for node in nodes {
            if let Node::Each { list, key, .. } = node {
                expr_reads(list, names, bound);
                let start = bound.len();
                let [(_, binds), _] = node.scoped_child_lists();
                bound.extend(binds.iter());
                expr_reads(key, names, bound);
                bound.truncate(start);
            } else if let Node::Element {
                positional, attrs, ..
            } = node
            {
                for value in positional.iter().chain(
                    attrs
                        .iter()
                        .flat_map(contract_syntax::inline::attribute_values),
                ) {
                    expr_reads(value, names, bound);
                }
            } else {
                for value in node.exprs() {
                    expr_reads(value, names, bound);
                }
            }
            for (children, binds) in node.scoped_child_lists() {
                let start = bound.len();
                bound.extend(binds.iter());
                view(children, names, bound);
                bound.truncate(start);
            }
        }
    }
    let (mut names, mut bound) = (BTreeSet::new(), Vec::new());
    view(&component.view, &mut names, &mut bound);
    let order = derive_order(component, &mut names);
    (names, order)
}

fn style_results(value: &Expr) -> impl Iterator<Item = &Expr> {
    let mut pending = vec![value];
    std::iter::from_fn(move || {
        while let Some(value) = pending.pop() {
            match value {
                Expr::Ternary(_, yes, no, _)
                | Expr::Match {
                    some: yes,
                    none: no,
                    ..
                } => {
                    pending.push(no);
                    pending.push(yes);
                }
                Expr::Let { body, .. } => pending.push(body),
                _ => return Some(value),
            }
        }
        None
    })
}

fn style_prop_reads<'a>(value: &'a Expr, derives: &BTreeMap<&str, &'a Expr>) -> BTreeSet<&'a str> {
    let mut names = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        for result in style_results(value) {
            for operand in result.walk() {
                let Expr::Ident(name, _) = operand else {
                    continue;
                };
                if let Some(&derive) = derives.get(name.as_str()) {
                    if seen.insert(name.as_str()) {
                        pending.push(derive);
                    }
                } else {
                    names.insert(name.as_str());
                }
            }
        }
    }
    names
}

/// Each candidate's style attribute: its component, its rows, and whether it is a shorthand,
/// whose only admission check is a colour chosen by the system's scheme.
type StyleRows<'a> =
    BTreeMap<contract_syntax::Span, (&'a str, &'static [exact_kernel::StyleId], bool)>;

/// The design's family tokens, folded only when a shared component's font needs them.
type FamilyTokens<'f> = dyn Fn() -> &'f BTreeMap<String, Vec<String>> + 'f;

fn literal_inputs<'a>(
    c: &'a Component,
    types: &contract_types::ComponentTypes,
    file: &contract_syntax::File,
    family_tokens: &FamilyTokens<'_>,
    style_rows: &mut StyleRows<'a>,
) -> bool {
    use crate::{
        tags::{self, AttrTarget},
        values,
    };
    use contract_types::Ty;
    let props: BTreeMap<_, _> = c
        .props
        .iter()
        .zip(&types.props)
        .map(|(p, ty)| (p.name.as_str(), ty))
        .collect();
    let mut derives: BTreeMap<_, _> = c
        .derives
        .iter()
        .map(|d| (d.name.as_str(), &d.expr))
        .collect();
    for node in Node::walk(&c.view) {
        if let Node::Match {
            subject: Expr::Some(rhs, _),
            some: (var, _),
            ..
        } = node
        {
            derives.entry(var.as_str()).or_insert(rhs.as_ref());
        }
    }

    for node in Node::walk(&c.view) {
        let Node::Element {
            tag,
            positional,
            attrs,
            ..
        } = node
        else {
            continue;
        };
        let reads_input = |value: &Expr| value.walk().any(|e| matches!(e, Expr::Ident(..)));
        if positional.first().is_some_and(|value| {
            tags::tag(tag)
                .and_then(|tag| tag.positional)
                .is_some_and(|prop| values::prop_syntax(tag, prop) != values::PropSyntax::Value)
                && reads_input(value)
        }) {
            return true;
        }
        for a in attrs {
            if matches!(
                a.value,
                Expr::Str(..) | Expr::Number(..) | Expr::Bool(..) | Expr::None(..)
            ) {
                continue;
            }
            let name = if let Some((state, row)) = contract_syntax::state::state_of(&a.name) {
                if crate::states::literal_rows(state) && reads_input(&a.value) {
                    return true;
                }
                row
            } else {
                &a.name
            };
            if tags::requires_authored_value(name) && reads_input(&a.value) {
                return true;
            }
            let Some(target) = tags::attr(name) else {
                continue;
            };
            let operands = || style_results(&a.value).flat_map(Expr::walk);
            match target {
                AttrTarget::Prop(prop) | AttrTarget::InvertedBoolProp(prop) => {
                    if values::prop_syntax(name, prop) != values::PropSyntax::Value
                        && operands().any(|e| matches!(e, Expr::Ident(..)))
                    {
                        return true;
                    }
                    continue;
                }
                AttrTarget::Styles(_) | AttrTarget::Flex | AttrTarget::Shorthand => {}
                _ => continue,
            }
            if values::style_syntax(&target) != values::StyleSyntax::Value
                && operands().any(|e| matches!(e, Expr::Ident(..)))
            {
                return true;
            }
            if !props.is_empty() && operands().any(|e| matches!(e, Expr::Ident(..))) {
                let read = style_prop_reads(&a.value, &derives);
                if read
                    .iter()
                    .filter_map(|name| props.get(name))
                    .any(|ty| **ty != Ty::Number)
                {
                    return true;
                }
            }
            if let AttrTarget::Styles(rows) = target {
                // Inline lowering resolves the element's family, including a class's
                // family, before validating literal weights and styles.
                use exact_kernel::StyleId;
                if !file.fonts.is_empty()
                    && rows
                        .iter()
                        .any(|row| matches!(row, StyleId::FontWeight | StyleId::FontStyle))
                    && bundled_family(file, family_tokens(), attrs)
                {
                    return true;
                }
                style_rows.insert(a.span, (&c.name, rows, false));
            }
            // Inline lowering checks each part of a shorthand chosen by a branch; a branch on
            // the system's scheme is refused there as it is for a longhand colour.
            if let (AttrTarget::Shorthand, Expr::Ternary(..)) = (target, &a.value) {
                let rows = crate::shorthands::rows(name);
                if values::scheme_colours(rows) {
                    style_rows.insert(a.span, (&c.name, rows, true));
                }
            }
        }
    }
    false
}

fn bundled_family(
    file: &contract_syntax::File,
    family_tokens: &BTreeMap<String, Vec<String>>,
    attrs: &[Attr],
) -> bool {
    let mut extra: Vec<Attr> = Vec::new();
    if !attrs.iter().any(|attr| attr.name == "font-family") {
        let mut queue: Vec<&str> = Vec::new();
        for a in attrs
            .iter()
            .filter(|a| crate::class::is_style_or_class_attr(a))
        {
            crate::class::style_ref_names(&a.value, &mut queue);
        }
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut i = 0;
        while i < queue.len() {
            let name = queue[i];
            i += 1;
            if !seen.insert(name) {
                continue;
            }
            if let Some(style) = file.styles.iter().rfind(|s| s.name == name) {
                for sa in &style.attrs {
                    if crate::class::is_style_ref_attr(sa) {
                        crate::class::style_ref_names(&sa.value, &mut queue);
                    } else if sa.name == "font-family" {
                        if !style.params.is_empty() {
                            return true;
                        }
                        extra.push(sa.clone());
                    }
                }
            }
        }
    }
    let attrs = if extra.is_empty() {
        attrs
    } else {
        extra.as_slice()
    };
    if attrs
        .iter()
        .find(|attr| attr.name == "font-family")
        .is_some_and(|family| !Lowerer::literal_family_arms(&family.value))
    {
        return true;
    }
    crate::fonts::font_uses(
        attrs,
        |name| {
            family_tokens
                .get(name.trim())
                .cloned()
                .map(|stacks| (exact_forma::Kind::Family, stacks))
        },
        |name| {
            file.fonts
                .iter()
                .any(|font| font.name.eq_ignore_ascii_case(name))
                .then_some(())
        },
    )
    .map_or(true, |fonts| !fonts.is_empty())
}

fn expanded_style_refusals<'a>(
    checked: &'a Checked<'_>,
    candidates: &StyleRows<'a>,
    folding: impl FnOnce() -> Option<&'a exact_forma::Folding>,
    #[cfg(test)] work: &mut AdmissionWork,
) -> BTreeSet<&'a str> {
    let mut refused = BTreeSet::new();
    if candidates.is_empty() {
        return refused;
    }
    #[cfg(test)]
    {
        work.walks += 1;
    }
    // Lowering declares these with the design, after admission: bind this file's own
    // profiles, axes and tokens, never what an earlier compile on this thread left.
    let file = checked.file;
    let _profiles =
        exact_kernel::style::profiled::declarations(file.color_profiles.iter().filter_map(|p| {
            let descriptor = |name: &str| {
                p.attrs
                    .iter()
                    .find_map(|a| match (&a.value, a.name == name) {
                        (Expr::Str(value, _), true) if !value.is_empty() => Some(value.as_str()),
                        _ => None,
                    })
            };
            let intent = descriptor("rendering-intent").unwrap_or("relative-colorimetric");
            Some((p.name.as_str(), descriptor("src")?, intent))
        }));
    crate::theme::bind_axes(file);
    let (_theme, _) = crate::theme::lint_scope_folded(file, folding());
    let root = &checked.expanded.root;
    let types = &checked.types;
    let scope = types.component_scope(root, &types.components[0]);
    for node in Node::walk(&root.view) {
        #[cfg(test)]
        {
            work.nodes += 1;
        }
        let Node::Element { attrs, .. } = node else {
            continue;
        };
        for a in attrs {
            let Some(&(name, rows, shorthand)) = candidates.get(&a.span) else {
                continue;
            };
            if refused.contains(name) {
                continue;
            }
            let fails = if shorthand {
                crate::values::scheme_colour(a, rows).is_err()
            } else {
                let ty = contract_types::infer(&a.value, &scope, &types.shapes)
                    .unwrap_or(contract_types::Ty::Unknown);
                crate::values::check_style_value(a, rows, &ty, &[], &scope, &types.shapes).is_err()
            };
            if fails {
                refused.insert(name);
            }
        }
    }
    refused
}

#[cfg(test)]
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct AdmissionWork {
    walks: usize,
    nodes: usize,
    /// Folds of the design admission made.
    foldings: usize,
}

/// The deepest chain of unsettled derive reads a use of `c` starts, a prop read one more.
fn derive_depth(c: &Component) -> usize {
    if c.derives.is_empty() {
        return 1;
    }
    let index: BTreeMap<_, _> = (c.derives.iter().enumerate())
        .map(|(i, d)| (d.name.as_str(), i))
        .collect();
    let props: BTreeSet<_> = c.props.iter().map(|p| p.name.as_str()).collect();
    let mut depth = vec![0usize; c.derives.len()];
    for i in component_reads(c).1 {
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
    capture_callers: bool,
    #[cfg(test)] work: &mut AdmissionWork,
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
    let mut use_counts = BTreeMap::<&str, usize>::new();
    for instance in checked.expanded.instances.iter().skip(1) {
        *use_counts.entry(&instance.component).or_default() += 1;
    }
    let classes = !file.styles.iter().any(|s| s.attrs.iter().any(placed));
    // Folded once, and only when a candidate's font or style rows need the design.
    let folded = std::cell::OnceCell::new();
    #[cfg(test)]
    let foldings = std::cell::Cell::new(0);
    let folding = || {
        folded
            .get_or_init(|| {
                #[cfg(test)]
                foldings.set(foldings.get() + 1);
                crate::theme::lint_folding(file)
            })
            .as_ref()
    };
    let families = std::cell::OnceCell::new();
    let family_tokens = || {
        families.get_or_init(|| {
            folding()
                .into_iter()
                .flat_map(|folding| &folding.tokens)
                .filter(|token| token.kind == exact_forma::Kind::Family)
                .map(|token| {
                    let stacks = token.values.iter().map(|value| value.css()).collect();
                    (token.name.clone(), stacks)
                })
                .collect()
        })
    };
    let mut keep = BTreeSet::new();
    let mut candidates = BTreeMap::new();
    for (ci, c) in file.components.iter().enumerate().skip(1) {
        if use_counts.get(c.name.as_str()).copied().unwrap_or(0) < 2 {
            continue;
        }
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
        let mut rows = BTreeMap::new();
        if own
            && typed
            && display_only(c, classes)
            && derive_depth(c) <= DERIVE_DEPTH
            && !literal_inputs(c, ct, file, &family_tokens, &mut rows)
        {
            keep.insert(c.name.clone());
            candidates.append(&mut rows);
        }
    }
    for refused in expanded_style_refusals(
        checked,
        &candidates,
        folding,
        #[cfg(test)]
        work,
    ) {
        keep.remove(refused);
    }
    #[cfg(test)]
    {
        work.foldings += foldings.get();
    }
    // Dropping a component inlines its uses, which hold no use: one more pass settles.
    loop {
        if keep.is_empty() {
            return None;
        }
        let (ex, called, errors) =
            contract_syntax::inline::expand_selective(file, &keep, capture_callers);
        let contexts = use_contexts(&ex.root.view);
        let mut kept = BTreeMap::new();
        let before = keep.len();
        keep.retain(|name| {
            let all = contexts.get(name.as_str()).map_or(&[][..], Vec::as_slice);
            let first = all.first().copied().flatten();
            let common = first.filter(|_| all.len() >= 2 && all.iter().all(|c| *c == first));
            if let Some(popover_child) = common {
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

fn derive_order<'a>(c: &'a Component, reads: &mut BTreeSet<&'a str>) -> Vec<usize> {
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
    fn visit<'a>(
        i: usize,
        c: &'a Component,
        names: &BTreeMap<&str, usize>,
        reads: &mut BTreeSet<&'a str>,
        vis: &mut [bool],
        out: &mut Vec<usize>,
    ) {
        if std::mem::replace(&mut vis[i], true) {
            return;
        }
        let mut dependencies = BTreeSet::new();
        expr_reads(&c.derives[i].expr, &mut dependencies, &mut Vec::new());
        for &name in &dependencies {
            if let Some(&dependency) = names.get(name) {
                visit(dependency, c, names, reads, vis, out);
            }
        }
        reads.extend(dependencies);
        out.push(i);
    }
    for (i, derive) in c.derives.iter().enumerate() {
        if reads.contains(derive.name.as_str()) {
            visit(i, c, &names, reads, &mut vis, &mut order);
        }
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
            let (read, derives) = component_reads(c);
            let mut props = Vec::with_capacity(c.props.len());
            for (pi, p) in c.props.iter().enumerate() {
                let id = if read.contains(p.name.as_str()) {
                    let ty = self.ty_id(&self.types.components[ci].props[pi])?;
                    let id = self.b.derive(&format!("{}::{}", c.name, p.name), ty, unit);
                    self.b.set_derive_unsettled(id, Some(arm));
                    Some(id)
                } else {
                    None
                };
                props.push(id);
            }
            let range = DerivesRange {
                start,
                len: self.b.plan().derives.len() as u32 - start,
            };
            let id = self.b.component_def(&c.name, arm, range);
            self.components.defs.insert(
                c.name.clone(),
                CompiledDef {
                    id,
                    ci,
                    arm,
                    instance,
                    popover_child,
                    props,
                    derives,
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
            self.derives = vec![DerivesId(0); c.derives.len()];
            for &di in &def.derives {
                let ty = self.ty_id(&ct.derives[di])?;
                let id = self.b.derive(&c.derives[di].name, ty, unit);
                self.b.set_derive_unsettled(id, Some(def.arm));
                self.derives[di] = id;
            }
            self.components.active_def = Some(def.id);
            (self.popover_child, self.button_context) = (def.popover_child, None);
            for &di in &def.derives {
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
        swap(&mut c.active_component, &mut m.active.0);
        swap(&mut c.active_props, &mut m.active.1);
        swap(&mut c.active_instance, &mut m.active.2);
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
        let Some(def) = self.components.defs.get(name) else {
            return err(
                "lower-uninlined-use",
                format!("component `{name}` was not inlined"),
                span,
            );
        };
        let (id, ci, component, props) = (def.id, def.ci, def.component, def.props.clone());
        let mut codes = Vec::new();
        for (pi, (prop, _)) in component
            .props
            .iter()
            .zip(&props)
            .enumerate()
            .filter(|(_, (_, row))| row.is_some())
        {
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
            let want = self.types.components[ci].props.get(pi).cloned();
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
                def: id,
                parent,
                arm,
                order,
                args: ArgsRange::default(),
            },
            &codes,
        );
        if let Some(sites) = self.sites.as_mut().filter(|sites| sites.capture_uses) {
            let end = sites.extents.get(&span).copied().unwrap_or(span);
            sites.component_uses.push((span, end));
        }
        Ok(())
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    use std::time::Instant;

    fn admission_work(components: usize, calls: usize, repetitions: usize) -> AdmissionWork {
        let mut source = String::from("component App\n  view\n    column\n");
        for i in 0..components {
            for gap in 1..=calls {
                source += &format!("      Badge{i}(gap={gap})\n");
            }
        }
        for i in 0..components {
            source += &format!(
                "component Badge{i}\n  props\n    gap: number\n  view\n    text \"Badge\" margin-top=gap\n"
            );
        }
        let file = contract_syntax::parse(&source).unwrap();
        let checked = contract_types::check(&file, crate::is_module_tag).unwrap();
        assert_eq!(checked.expanded.instances.len(), 1 + components * calls);
        let mut work = AdmissionWork::default();
        let start = Instant::now();
        for _ in 0..repetitions {
            let prepared = prepare(&checked, false, &mut work);
            assert_eq!(
                prepared.as_ref().map(|(_, _, kept)| kept.len()),
                (calls >= 2).then_some(components)
            );
        }
        println!(
            "{components} components with {calls} calls each: {work:?} in {:?}",
            start.elapsed()
        );
        work
    }

    fn bounded(work: &AdmissionWork, expanded_nodes: usize, has_candidates: bool) -> bool {
        work.walks == usize::from(has_candidates)
            && work.nodes == if has_candidates { expanded_nodes } else { 0 }
    }

    #[test]
    fn expanded_style_admission_walks_at_most_once() {
        for components in [8, 64] {
            for calls in [1, 2] {
                let expanded_nodes = 1 + components * calls;
                assert!(bounded(
                    &admission_work(components, calls, 1),
                    expanded_nodes,
                    calls == 2
                ));
            }
        }
    }

    fn designed(source: &str, design: Option<&str>) -> contract_syntax::File {
        let mut file = contract_syntax::parse(source).unwrap();
        file.design = design.map(|text| contract_syntax::DesignSource {
            path: "app.forma".into(),
            home: "app.forma".into(),
            text: text.into(),
            source_id: 1,
            bindable: false,
            package: None,
            root: None,
        });
        file
    }

    /// The components admission keeps compiled once, and its work.
    fn kept(file: &contract_syntax::File) -> (Vec<String>, AdmissionWork) {
        let checked = contract_types::check(file, crate::is_module_tag).unwrap();
        let mut work = AdmissionWork::default();
        let prepared = prepare(&checked, false, &mut work);
        let kept = prepared.map_or_else(Vec::new, |(_, _, kept)| kept.into_keys().collect());
        (kept, work)
    }

    const CHOOSING: &str = "component App\n  view\n    column\n      Badge(on=true)\n      Badge(on=false)\ncomponent Badge\n  props\n    on: bool\n  view\n    text \"Badge\" color=(on ? \"ink\" : \"accent\") margin-top=(on ? \"pad\" : \"4px\") -exact-mode=(on ? \"density=compact\" : \"density=roomy\")\n";
    const CHOOSING_DESIGN: &str = "forma app\n\naxes\n  density = compact | roomy\n\ntheme\n  ink = #112233\n  accent = #445566\n  pad = 8px\n";
    const OTHER_DESIGN: &str =
        "forma other\n\naxes\n  size = small | large\n\ntheme\n  gap.big = 24px\n";

    #[test]
    fn a_component_choosing_its_designs_tokens_and_modes_stays_compiled_once() {
        let file = designed(CHOOSING, Some(CHOOSING_DESIGN));
        assert_eq!(kept(&file).0, ["Badge"]);
        // Another design bound on this thread before admission changes nothing.
        let other = designed(
            "component App\n  view\n    text \"x\"\n",
            Some(OTHER_DESIGN),
        );
        crate::theme::bind_axes(&other);
        let _scope = crate::theme::lint_scope(&other);
        assert_eq!(kept(&file).0, ["Badge"]);
    }

    #[test]
    fn admission_reads_no_measures_an_earlier_design_left() {
        let source = "component App\n  view\n    column\n      Badge(on=true)\n      Badge(on=false)\ncomponent Badge\n  props\n    on: bool\n  view\n    text \"Badge\" margin-top=(on ? \"gap.big\" : \"4px\")\n";
        let file = designed(source, None);
        assert!(kept(&file).0.is_empty());
        let other = designed(
            "component App\n  view\n    text \"x\"\n",
            Some(OTHER_DESIGN),
        );
        let _scope = crate::theme::lint_scope(&other);
        assert!(crate::theme::measure_named("gap.big").is_some());
        assert!(kept(&file).0.is_empty());
        let _none = crate::theme::lint_scope(&file);
        assert!(crate::theme::measure_named("gap.big").is_none());
    }

    #[test]
    fn admission_folds_the_design_only_for_a_shared_component() {
        let fonts = "font \"Bundled\"\n  400 = \"assets/fixture.ttf\"\n";
        let once = format!("{fonts}component App\n  view\n    column\n      Badge(weight=400)\n      Other()\ncomponent Badge\n  props\n    weight: number\n  view\n    text \"Badge\" font-weight=weight\ncomponent Other\n  view\n    text \"Other\"\n");
        let (kept_once, work) = kept(&designed(&once, Some(CHOOSING_DESIGN)));
        assert!(kept_once.is_empty());
        assert_eq!(work.foldings, 0);
        let shared = once.replace("      Other()\n", "      Badge(weight=700)\n");
        let (_, work) = kept(&designed(&shared, Some(CHOOSING_DESIGN)));
        assert_eq!(work.foldings, 1);
    }

    #[test]
    fn a_repeated_expanded_style_admission_walk_exceeds_its_bound() {
        for components in [8, 64] {
            let work = admission_work(components, 2, 2);
            assert_eq!(work.walks, 2);
            assert!(!bounded(&work, 1 + components * 2, true));
        }
    }
}
