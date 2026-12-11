//! Slice-B closed-interface framed component admission and helpers (`LLP 1243.002` D1/D4).
//!
//! Extends compiled-once components beyond pure display when `ComponentTier::Frames` is active:
//! - local `state` slots owned by `def.arm` (`component_def_frames.slots`)
//! - local `action` bodies writing local slots
//! - typed `action(...)` props (`component_def_frames.action_props` + `component_use_actions`)
//! - nested `Node::Use` DAGs up to depth 16
//! - `slot` / `Node::Children` (`component_slots` + `component_use_frames.slot_arm`)
//! - interactive controls (`button`, `link`, `input`, `scroll`) and inline `Node::WithStyle`

use contract_syntax::{Attr, Component, Expr, Node, Stmt};
use contract_types::{ComponentTypes, Ty};
use std::collections::{BTreeMap, BTreeSet};

/// Tags allowed inside a Slice-B framed component body.
/// Note: `scroll` is excluded because `scroll_bounds::check` inspects the caller's enclosing
/// layout (`parent_stacks`, `parent_bounded_column`), so a `scroll`-bearing component must stay
/// inline to match inline expansion (`scroll-root-under-row`).
const FRAMED_BODY_TAGS: &[&str] = &[
    "view", "column", "row", "text", "image", "hr", "progress", "button", "link", "input", "svg",
    "g", "path", "circle", "rect", "line", "polyline", "polygon",
];

/// Root tags allowed for a Slice-B framed component.
const FRAMED_ROOTS: &[&str] = &[
    "view", "column", "row", "text", "svg", "progress", "button", "link",
];

const SVG_INNER_TAGS: &[&str] = &["g", "path", "circle", "rect", "line", "polyline", "polygon"];

/// Attributes whose lowering depends on enclosing placement or document-root rules.
const FRAMED_PLACED_ATTRS: &[&str] = &[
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

fn framed_placed(a: &Attr) -> bool {
    FRAMED_PLACED_ATTRS.contains(&a.name.as_str()) || a.name.starts_with("navigation")
}

/// Whether `c` has a closed interface eligible for Slice-B framed lowering (`ComponentTier::Frames`),
/// ignoring nested `Node::Use` targets (which are validated for DAG + membership in a fixpoint).
pub(crate) fn framed_candidate(
    c: &Component,
    ct: &ComponentTypes,
    classes: bool,
    has_action_prop_or_state_or_slot: &mut bool,
) -> bool {
    // Disallow constructs that require root-lifted host infrastructure or ambient context.
    let own = c.resources.is_empty()
        && c.mutations.is_empty()
        && c.tasks.is_empty()
        && c.sequences.is_empty()
        && c.tools.is_empty()
        && c.provides.is_empty()
        && c.injects.is_empty()
        && c.params.list.is_empty()
        && c.anatomy.is_empty();
    if !own {
        return false;
    }
    // Check that all value props, action prop parameters, local states, derives, and local
    // action parameters have complete types.
    let props_ok = ct.props.iter().all(|t| match t {
        Ty::Action(Some(params)) => params.iter().all(Ty::is_complete),
        Ty::Action(None) => false,
        other => other.is_complete(),
    });
    let states_ok =
        ct.slots.iter().all(Ty::is_complete) && c.states.iter().all(|s| !c.persists(&s.name));
    let derives_ok = ct.derives.iter().all(Ty::is_complete);
    let actions_ok = ct
        .actions
        .iter()
        .all(|params| params.iter().all(Ty::is_complete))
        && c.actions.iter().all(|a| {
            a.effects()
                .iter()
                .all(|e| c.states.iter().any(|s| s.name == e.target))
                && stmts_pure_local(&a.body)
        });
    if !(props_ok && states_ok && derives_ok && actions_ok) {
        return false;
    }
    // If a component has local actions, inline expansion captures every value prop in the
    // lifted root action's call expression (evaluated at dispatch), so a prop that is never
    // read by the component body would still be evaluated on tap if the caller passed a
    // trapping expression (`handler-capture-evaluated-at-dispatch`). Keep components with
    // unread value props alongside local actions inline so dispatch-time trap parity holds.
    if !c.actions.is_empty() && !all_value_props_read(c, ct) {
        return false;
    }
    // View root check (single element, optionally wrapped in `Node::WithStyle`).
    let Some(root_tag) = root_element_tag(&c.view) else {
        return false;
    };
    let in_svg = root_tag == "svg";
    let mut saw_framed_feature = !c.states.is_empty()
        || !c.actions.is_empty()
        || ct.props.iter().any(|t| matches!(t, Ty::Action(_)));

    let view_ok = Node::walk(&c.view).all(|n| match n {
        Node::Element { tag, attrs, .. } => {
            if matches!(tag.as_str(), "button" | "link" | "input") {
                saw_framed_feature = true;
            }
            // Native buttons (`appearance="auto"`) check ancestor `button_context` (e.g.
            // `popover`, `dialog`, `form`), which differs across call sites
            // (`native-button-under-popover-child`). Keep native-button components inline.
            let native_button = tag == "button"
                && attrs
                    .iter()
                    .any(|a| a.name == "appearance" && matches!(&a.value, Expr::Str(s, _) if s == "auto"));
            !native_button
                && FRAMED_BODY_TAGS.contains(&tag.as_str())
                && (in_svg || !SVG_INNER_TAGS.contains(&tag.as_str()))
                && (!in_svg || tag == "svg" || SVG_INNER_TAGS.contains(&tag.as_str()))
                && attrs.iter().all(|a| {
                    !framed_placed(a)
                        && (classes || a.name != "class")
                        && !a.value.walk().any(|e| {
                            matches!(e, Expr::Ident(id, _) if id == contract_syntax::EXACT_RM_RESOURCE)
                        })
                })
        }
        Node::Use { .. } => {
            saw_framed_feature = true;
            true
        }
        Node::Children { .. } => {
            saw_framed_feature = true;
            true
        }
        Node::WithStyle { .. } => {
            saw_framed_feature = true;
            true
        }
        // Build-time SVG vector baking (`exact-vector`) requires constant geometry and branch
        // selection; keep `<svg>` components with conditional children inlined so literal call
        // arguments fold before vector lowering.
        Node::When { .. } | Node::Match { .. } | Node::Each { .. } if in_svg => false,
        Node::MatchArms { .. }
        | Node::Empty(_)
        | Node::Section { .. }
        | Node::Slot { .. }
        | Node::Hole(_) => false,
        _ => true,
    });
    if !view_ok {
        return false;
    }
    *has_action_prop_or_state_or_slot = saw_framed_feature;
    true
}

fn root_element_tag(view: &[Node]) -> Option<&str> {
    if view.len() != 1 {
        return None;
    }
    match &view[0] {
        Node::Element { tag, .. } if FRAMED_ROOTS.contains(&tag.as_str()) => Some(tag.as_str()),
        Node::WithStyle { body, .. } => root_element_tag(body),
        _ => None,
    }
}

/// Restrict local actions in Slice B to pure local state writes/control flow (no host commands,
/// sends, navigation, origin writes, or timers).
fn stmts_pure_local(stmts: &[Stmt]) -> bool {
    stmts.iter().all(|s| match s {
        Stmt::Assign { .. } | Stmt::Let { .. } => true,
        Stmt::If {
            then, otherwise, ..
        } => stmts_pure_local(then) && stmts_pure_local(otherwise),
        Stmt::Match { some, none, .. } => stmts_pure_local(&some.1) && stmts_pure_local(none),
        Stmt::MatchArms { arms, .. } => arms.iter().all(|a| stmts_pure_local(&a.body)),
        _ => false,
    })
}

/// Whether every non-action prop of `c` is actually read somewhere in `c`'s states, derives,
/// actions, or view.
fn all_value_props_read(c: &Component, ct: &ComponentTypes) -> bool {
    let mut names = BTreeSet::new();
    extra_framed_reads(c, &mut names);
    for d in &c.derives {
        collect_expr_idents(&d.expr, &mut names);
    }
    for n in Node::walk(&c.view) {
        if let Node::Element { positional, .. } = n {
            for e in positional {
                collect_expr_idents(e, &mut names);
            }
        } else {
            for e in n.exprs() {
                collect_expr_idents(e, &mut names);
            }
        }
    }
    c.props
        .iter()
        .zip(&ct.props)
        .filter(|(_, ty)| !matches!(ty, Ty::Action(_)))
        .all(|(p, _)| names.contains(p.name.as_str()))
}

/// Whether `c` has any `Node::Children` slot yield site.
pub(crate) fn has_children_slot(c: &Component) -> bool {
    Node::walk(&c.view).any(|n| matches!(n, Node::Children { .. }))
}

/// Collect all `Node::Use` target component names referenced directly inside `c`'s view.
pub(crate) fn direct_use_targets(c: &Component) -> Vec<&str> {
    let mut out = Vec::new();
    for n in Node::walk(&c.view) {
        if let Node::Use { name, .. } = n {
            out.push(name.as_str());
        }
    }
    out
}

/// Filter `keep` to a valid acyclic DAG of depth <= 16.
///
/// A kept component may reference either:
/// - another component in `keep` (compiled as a nested `component_use`), or
/// - a stateless, pure-display, slot-free component NOT in `keep` (e.g., a conditional `<svg>`
///   icon like `Icon`), which `expand_selective_sites` selectively inlines into the kept
///   component's body before lowering.
pub(crate) fn prune_nested_dag(file: &contract_syntax::File, keep: &mut BTreeSet<String>) {
    let by_name: BTreeMap<&str, &Component> = file
        .components
        .iter()
        .skip(1)
        .map(|c| (c.name.as_str(), c))
        .collect();
    let inlineable_pure_child = |name: &str| -> bool {
        let Some(&c) = by_name.get(name) else {
            return false;
        };
        c.states.is_empty()
            && c.actions.is_empty()
            && c.resources.is_empty()
            && c.mutations.is_empty()
            && c.tasks.is_empty()
            && c.sequences.is_empty()
            && c.tools.is_empty()
            && c.provides.is_empty()
            && c.injects.is_empty()
            && c.params.list.is_empty()
            && c.anatomy.is_empty()
            && direct_use_targets(c).is_empty()
            && !has_children_slot(c)
    };
    // 1. Fixpoint: drop any component whose body contains a `Node::Use` that is neither in `keep`
    //    nor a self-contained stateless helper safe to inline into the def body.
    loop {
        let mut drop_list = Vec::new();
        for name in keep.iter() {
            let Some(&c) = by_name.get(name.as_str()) else {
                drop_list.push(name.clone());
                continue;
            };
            if direct_use_targets(c).into_iter().any(|target| {
                !keep.contains(target) && (has_children_slot(c) || !inlineable_pure_child(target))
            }) {
                drop_list.push(name.clone());
            }
        }
        if drop_list.is_empty() {
            break;
        }
        for name in drop_list {
            keep.remove(&name);
        }
    }
    // 2. Drop cycles or DAG chains deeper than 16.
    let names: Vec<String> = keep.iter().cloned().collect();
    let mut color: BTreeMap<&str, u8> = BTreeMap::new();
    let mut depth: BTreeMap<&str, usize> = BTreeMap::new();
    let mut bad = BTreeSet::new();
    fn visit<'a>(
        u: &'a str,
        by_name: &BTreeMap<&'a str, &'a Component>,
        keep: &BTreeSet<String>,
        color: &mut BTreeMap<&'a str, u8>,
        depth: &mut BTreeMap<&'a str, usize>,
        bad: &mut BTreeSet<String>,
    ) -> Option<usize> {
        match color.get(u).copied().unwrap_or(0) {
            1 => {
                bad.insert(u.to_owned());
                return None;
            }
            2 => return depth.get(u).copied(),
            _ => {}
        }
        color.insert(u, 1);
        let mut best = 1usize;
        if let Some(&c) = by_name.get(u) {
            for v in direct_use_targets(c) {
                if !keep.contains(v) {
                    continue;
                }
                match visit(v, by_name, keep, color, depth, bad) {
                    Some(d) if d + 1 <= 16 => best = best.max(d + 1),
                    _ => {
                        bad.insert(u.to_owned());
                        color.insert(u, 2);
                        return None;
                    }
                }
            }
        }
        color.insert(u, 2);
        depth.insert(u, best);
        Some(best)
    }
    for name in &names {
        let _ = visit(
            name.as_str(),
            &by_name,
            keep,
            &mut color,
            &mut depth,
            &mut bad,
        );
    }
    if !bad.is_empty() {
        for name in bad {
            keep.remove(&name);
        }
        // Re-prune dependents of dropped nodes.
        prune_nested_dag(file, keep);
    }
}

/// Resolve an action-prop argument expression (`actionName` or `actionName(arg0, arg1, ...)`)
/// into `(action_name, curried_arg_exprs)`.
pub(crate) fn split_action_arg(expr: &Expr) -> Option<(&str, &[Expr])> {
    match expr {
        Expr::Ident(name, _) => Some((name.as_str(), &[])),
        Expr::Call(name, args, _) => Some((name.as_str(), args.as_slice())),
        _ => None,
    }
}

/// Collect identifiers read by `c`'s states, derives, actions, and view (including action-prop
/// references inside handler attributes) so `component_reads` retains every needed prop and derive.
pub(crate) fn extra_framed_reads<'a>(c: &'a Component, names: &mut BTreeSet<&'a str>) {
    for s in &c.states {
        collect_expr_idents(&s.expr, names);
    }
    for a in &c.actions {
        collect_stmt_idents(&a.body, names);
    }
    // Handler attributes on elements (e.g. `press=open(card.handle)`) and `Node::Use` args.
    // Use `attribute_values` so style-name references like `class=unused` are never misread
    // as value-prop reads (`a_class_name_is_not_a_read_of_the_same_named_prop`).
    for n in Node::walk(&c.view) {
        match n {
            Node::Element { attrs, .. } => {
                for a in attrs {
                    for value in contract_syntax::inline::attribute_values(a) {
                        collect_expr_idents(value, names);
                    }
                    if contract_analyze::is_handler(&a.name, &a.value) {
                        collect_expr_idents(&a.value, names);
                    }
                }
            }
            Node::Use { args, .. } => {
                for a in args {
                    collect_expr_idents(&a.value, names);
                }
            }
            Node::WithStyle { attrs, .. } => {
                for a in attrs {
                    for value in contract_syntax::inline::attribute_values(a) {
                        collect_expr_idents(value, names);
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_expr_idents<'a>(e: &'a Expr, names: &mut BTreeSet<&'a str>) {
    for node in e.walk() {
        match node {
            Expr::Ident(n, _) => {
                names.insert(n.as_str());
            }
            Expr::Call(n, _, _) => {
                names.insert(n.as_str());
            }
            _ => {}
        }
    }
}

fn collect_stmt_idents<'a>(stmts: &'a [Stmt], names: &mut BTreeSet<&'a str>) {
    for s in stmts {
        match s {
            Stmt::Assign { expr, .. } | Stmt::Let { expr, .. } => {
                collect_expr_idents(expr, names);
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                collect_expr_idents(cond, names);
                collect_stmt_idents(then, names);
                collect_stmt_idents(otherwise, names);
            }
            Stmt::Match {
                subject,
                some,
                none,
                ..
            } => {
                collect_expr_idents(subject, names);
                collect_stmt_idents(&some.1, names);
                collect_stmt_idents(none, names);
            }
            Stmt::MatchArms { subject, arms, .. } => {
                collect_expr_idents(subject, names);
                for arm in arms {
                    collect_stmt_idents(&arm.body, names);
                }
            }
            _ => {}
        }
    }
}

/// Count total static use occurrences of each component in `file` across the root and all
/// components reachable from it — without needing exponential full inlining first!
/// Used for `ComponentTier::Frames` so even a depth-12 binary-branch `slot` wrapper gets
/// admitted before full expansion blows up.
pub(crate) fn reachable_component_use_counts<'a>(
    file: &'a contract_syntax::File,
) -> BTreeMap<&'a str, usize> {
    let by_name: BTreeMap<&str, &Component> = file
        .components
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();
    let mut visited = BTreeSet::new();
    let mut stack: Vec<&str> = file
        .components
        .first()
        .map(|c| vec![c.name.as_str()])
        .unwrap_or_default();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    while let Some(name) = stack.pop() {
        if !visited.insert(name) {
            continue;
        }
        let Some(&c) = by_name.get(name) else {
            continue;
        };
        for target in direct_use_targets(c) {
            *counts.entry(target).or_default() += 1;
            stack.push(target);
        }
    }
    counts
}

/// Project `full_root`'s checked [`ComponentTypes`] onto selectively-expanded `root` by
/// declaration name when removing lifted states/derives/actions of Slice-B framed components
/// shifts positional indices in `ex.root`.
///
/// Lifted names carry a sequential `#N` suffix assigned during expansion; because retaining
/// compiled-once `Node::Use` sites skips incrementing that counter for compiled uses, an
/// inlined sibling later in the tree may receive a lower `#M` than in `full_root`. Fall back
/// from exact name lookup to `(span, base_name)` so lifted declarations keep their checked
/// types across counter shifts.
pub(crate) fn maybe_project_root_types(
    full_root: &Component,
    full_types: &ComponentTypes,
    root: &Component,
) -> Option<ComponentTypes> {
    if root.states.len() == full_root.states.len()
        && root.derives.len() == full_root.derives.len()
        && root.actions.len() == full_root.actions.len()
    {
        return None;
    }
    fn base_name(name: &str) -> &str {
        name.split('#').next().unwrap_or(name)
    }
    let slot_by_name: BTreeMap<&str, &Ty> = full_root
        .states
        .iter()
        .zip(&full_types.slots)
        .map(|(s, t)| (s.name.as_str(), t))
        .collect();
    let slot_by_span: BTreeMap<(contract_syntax::Span, &str), &Ty> = full_root
        .states
        .iter()
        .zip(&full_types.slots)
        .map(|(s, t)| ((s.span, base_name(&s.name)), t))
        .collect();
    let derive_by_name: BTreeMap<&str, &Ty> = full_root
        .derives
        .iter()
        .zip(&full_types.derives)
        .map(|(d, t)| (d.name.as_str(), t))
        .collect();
    let derive_by_span: BTreeMap<(contract_syntax::Span, &str), &Ty> = full_root
        .derives
        .iter()
        .zip(&full_types.derives)
        .map(|(d, t)| ((d.span, base_name(&d.name)), t))
        .collect();
    let action_by_name: BTreeMap<&str, &Vec<Ty>> = full_root
        .actions
        .iter()
        .zip(&full_types.actions)
        .map(|(a, ts)| (a.name.as_str(), ts))
        .collect();
    let action_by_span: BTreeMap<(contract_syntax::Span, &str), &Vec<Ty>> = full_root
        .actions
        .iter()
        .zip(&full_types.actions)
        .map(|(a, ts)| ((a.span, base_name(&a.name)), ts))
        .collect();
    let mut projected = full_types.clone();
    projected.slots = root
        .states
        .iter()
        .map(|s| {
            slot_by_name
                .get(s.name.as_str())
                .or_else(|| slot_by_span.get(&(s.span, base_name(&s.name))))
                .copied()
                .cloned()
                .unwrap_or(Ty::Unknown)
        })
        .collect();
    projected.derives = root
        .derives
        .iter()
        .map(|d| {
            derive_by_name
                .get(d.name.as_str())
                .or_else(|| derive_by_span.get(&(d.span, base_name(&d.name))))
                .copied()
                .cloned()
                .unwrap_or(Ty::Unknown)
        })
        .collect();
    projected.actions = root
        .actions
        .iter()
        .map(|a| {
            action_by_name
                .get(a.name.as_str())
                .or_else(|| action_by_span.get(&(a.span, base_name(&a.name))))
                .copied()
                .cloned()
                .unwrap_or_default()
        })
        .collect();
    Some(projected)
}

/// Whether `value` on a `PropSyntax::Symbol` prop (`image(src)` / `tipImage`) is guaranteed
/// to stay non-literal even after inlining (e.g., `card.image` from a shape prop), so
/// `symbols::roles` never rewrites it to a literal role alias (`"symbol:gear"` -> `"symbol:settings"`).
pub(crate) fn is_non_literal_symbol_expr(
    value: &Expr,
    props: &BTreeMap<&str, &Ty>,
    derives: &BTreeMap<&str, &Expr>,
) -> bool {
    match value {
        // Record field read (e.g. `card.image`) or indexed read on a prop/local is never a
        // literal `Expr::Str` or constant `Expr::Template` after substitution.
        Expr::Member(base, _, _) => {
            matches!(base.as_ref(), Expr::Ident(name, _) if props.contains_key(name.as_str()) && !derives.contains_key(name.as_str()))
        }
        _ => false,
    }
}

/// Whether every prop/derive referenced by a `StyleSyntax::Sides` attribute (`border-radius=radius`,
/// `padding=pad`) is strictly `Ty::Number` (no string/template multi-value splitting possible).
pub(crate) fn is_numeric_only_sides_expr(
    value: &Expr,
    props: &BTreeMap<&str, &Ty>,
    read_names: &BTreeSet<&str>,
) -> bool {
    let no_strings = !value
        .walk()
        .any(|e| matches!(e, Expr::Str(..) | Expr::Template(..)));
    no_strings
        && !read_names.is_empty()
        && read_names
            .iter()
            .all(|name| props.get(name).is_some_and(|ty| **ty == Ty::Number))
}

pub(crate) fn style_results(value: &Expr) -> impl Iterator<Item = &Expr> {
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

pub(crate) fn style_prop_reads<'a>(
    value: &'a Expr,
    derives: &BTreeMap<&str, &'a Expr>,
) -> BTreeSet<&'a str> {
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

pub(crate) fn bundled_family(
    file: &contract_syntax::File,
    family_tokens: &BTreeMap<String, Vec<String>>,
    attrs: &[Attr],
) -> bool {
    let class = if attrs.iter().any(|attr| attr.name == "font-family") {
        None
    } else {
        let style = |name: &str| {
            file.styles
                .iter()
                .rfind(|style| style.name == name)
                .map(|style| style.attrs.as_slice())
        };
        match crate::class::rows(attrs, &style, &[]) {
            Ok(class) => class,
            Err(_) => return true,
        }
    };
    let attrs = class.as_ref().map_or(attrs, |(_, rows)| rows.as_slice());
    if attrs
        .iter()
        .find(|attr| attr.name == "font-family")
        .is_some_and(|family| !crate::Lowerer::literal_family_arms(&family.value))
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
