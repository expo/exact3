#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use crate::{
    binding_name, catalog,
    code::{self, Value},
    inspect,
    support::{Field, Lower},
};
use exact_core::style_ir::literal as styles;
use exact_core::{
    layout_seam::{Constraints, LayoutKind},
    style_ir::{StyleOperand, StylePropId, StyleRule, StyleValue},
    vm::LayoutProgram,
};
use exact_plan::{NodesId, Plan, StrId};

pub(super) enum Binding {
    Text(StrId),
    NoLayout,
    Paint(crate::paint::PaintField),
    Style(StylePropId, StyleValue),
    Linked(StylePropId, StyleValue),
    Clear(StylePropId),
}

pub(super) fn href(s: &str) -> bool {
    s.is_empty()
        || (!cfg!(exact_native) && s.starts_with('#'))
        || (s.starts_with('/') && !s.starts_with("//"))
        || s.split_once(':').is_some_and(|(scheme, _)| {
            !scheme.is_empty()
                && scheme.chars().enumerate().all(|(i, c)| {
                    c.is_ascii_alphabetic() || (i > 0 && (c.is_ascii_digit() || "+-.".contains(c)))
                })
        })
}

/// A named value that cannot produce the first revision in this catalogue.
#[inline(never)]
pub(super) fn first_word(rule: Lower, word: &str) -> bool {
    use exact_core::scene_delta::StringProperty;
    match rule {
        Lower::Property(Field::Role) => {
            word.trim().is_empty()
                || word.split_ascii_whitespace().any(|token| {
                    catalog::ROLES
                        .iter()
                        .any(|(name, _)| name.eq_ignore_ascii_case(token))
                })
        }
        Lower::Property(Field::String(StringProperty::NavigationBar)) if cfg!(exact_native) => {
            exact_core::scene_delta::Properties::navigation_mode(word).is_ok()
        }
        _ => true,
    }
}

pub(super) fn binding<const SELECT: u32>(
    plan: &Plan,
    binding: &exact_plan::BindingsRow,
    rule: Lower,
    v: Value,
    links: crate::Links,
) -> Option<Binding> {
    let names = links.styles.and_then(|s| s.named);
    binding_in::<SELECT>(plan, binding, rule, v, links, names)
}

/// A literal's binding where the literal parser holds `names`: a product's own named
/// styles' link, or every link where a plan is read to generate one.
fn binding_in<const SELECT: u32>(
    plan: &Plan,
    binding: &exact_plan::BindingsRow,
    rule: Lower,
    v: Value,
    links: crate::Links,
    names: Option<exact_core::style_ir::named::NamedStyles>,
) -> Option<Binding> {
    let styles = links.styles.map(|s| s.parse);
    match (rule, v) {
        (Lower::Property(Field::Heading), Value::Number(n)) if crate::field::valid_level(n) => {
            Some(Binding::NoLayout)
        }
        (
            Lower::Property(Field::String(exact_core::scene_delta::StringProperty::Href)),
            Value::Str(s),
        ) => href(plan.str(s)).then_some(Binding::NoLayout),
        (_, Value::Str(s))
            if SELECT & crate::PROPERTY_WORDS != 0 && !first_word(rule, plan.str(s)) =>
        {
            None
        }
        (Lower::ControlType, Value::Str(_)) => Some(Binding::NoLayout),
        (Lower::Property(Field::Role | Field::String(_)), Value::Str(_)) => Some(Binding::NoLayout),
        (Lower::Metadata, _) if SELECT & crate::LISTS != 0 => Some(Binding::NoLayout),
        // A style row another host honours: its literal is held by the plan and read by
        // nothing here.
        (Lower::Metadata, _) if binding.kind == exact_plan::BindingKind::Style => {
            Some(Binding::NoLayout)
        }
        (Lower::Property(Field::Text), Value::Str(s)) => Some(Binding::Text(s)),
        // A literal of the column's kind, as the current engine's rule for a property
        // value takes it: a number is also a string, and an integer has no fraction.
        (Lower::Column(_, kind), v) if SELECT & crate::CARRIED != 0 => {
            use exact_core::scene_delta::columns::Kind;
            match (kind, v) {
                (Kind::Str, Value::Str(_) | Value::Number(_))
                | (Kind::Bool, Value::Bool(_))
                | (Kind::Float, Value::Number(_)) => Some(Binding::NoLayout),
                (Kind::Int, Value::Number(n))
                    if crate::vocab::f64_fract_is_zero(n)
                        && n >= i64::MIN as f64
                        && n < -(i64::MIN as f64) =>
                {
                    Some(Binding::NoLayout)
                }
                _ => None,
            }
        }
        (Lower::PlaceholderColour, Value::Str(s)) if SELECT & crate::STYLED != 0 => {
            let decl = styles?(plan, binding, &exact_plan::Value::str(plan.str(s)))?;
            matches!(decl, crate::Declaration::PlaceholderColour(_)).then_some(Binding::NoLayout)
        }
        (Lower::Paint(_), _) if SELECT & crate::STYLED != 0 => {
            let value = crate::literal_value(plan, binding)?;
            let value = resolve_theme_literal(plan, links.theme, value);
            match styles?(plan, binding, &value)? {
                crate::Declaration::Shadows(_) => {
                    Some(Binding::Paint(crate::paint::PaintField::Shadows))
                }
                crate::Declaration::EmptyShadow | crate::Declaration::Clear => {
                    Some(Binding::NoLayout)
                }
                crate::Declaration::Paint(op) => Some(Binding::Paint(op.field)),
                _ => None,
            }
        }
        (Lower::Style(id), _)
            if id == StylePropId::GRID_COLUMNS && links.styles?.grid.is_none() =>
        {
            None
        }
        (Lower::Style(id), v) if SELECT & crate::STYLED != 0 => {
            let value = match v {
                Value::Bool(b) => styles::Literal::Bool(b),
                Value::Number(n) => styles::Literal::Number(n),
                Value::Str(s)
                    if id == StylePropId::COLOR || links.theme.is_some_and(|t| t.contextual) =>
                {
                    let named = links.theme.and_then(|t| (t.colour)(plan, plan.str(s)));
                    styles::Literal::Str(named.unwrap_or(plan.str(s)))
                }
                Value::Str(s) => styles::Literal::Str(plan.str(s)),
            };
            if let Some(v) = styles::value_in(id, value, names) {
                return Some(Binding::Style(id, v));
            }
            if id == StylePropId::FONT_FAMILY && links.theme.is_some_and(|t| t.contextual) {
                if let styles::Literal::Str(s) = value {
                    if let Some(idx) = crate::theme::font_family_stack(plan, s) {
                        return Some(Binding::Linked(id, StyleValue::Keyword(idx)));
                    }
                }
            }
            let original =
                resolve_theme_literal(plan, links.theme, crate::literal_value(plan, binding)?);
            // What the session's metric column decides: a metric the compiler named, or
            // a base length an author did.
            if let Some(value) = links
                .styles
                .and_then(|s| s.metric?(plan, binding, &original, links.style_column?))
            {
                return Some(Binding::Linked(id, value));
            }
            match styles?(plan, binding, &original)? {
                crate::Declaration::Set(StyleValue::Inset(_)) if links.styles?.insets.is_none() => {
                    None
                }
                crate::Declaration::Set(v) => Some(Binding::Linked(id, v)),
                crate::Declaration::Clear => Some(Binding::Clear(id)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// A literal beyond the scalar parser is compiled into the node's style program,
/// including on an otherwise stateful mount. Settlement has no parser to run for it.
pub fn linked_literal(
    p: &Plan,
    b: &exact_plan::BindingsRow,
    links: crate::Links,
) -> Option<StyleValue> {
    if b.kind != exact_plan::BindingKind::Style {
        return None;
    }
    let key = binding_name(b);
    let rule @ Lower::Style(_) =
        crate::support::lookup(&key).or_else(|| crate::terminal_style(&key))?
    else {
        return None;
    };
    let v = code::Scan::default().literal(p.code(b.expr)).ok()?;
    match binding::<{ crate::STYLED }>(p, b, rule, v, links)? {
        Binding::Linked(_, v) => Some(v),
        _ => None,
    }
}

/// Whether a style literal resolves to clearing the property in `links`' column (e.g. a
/// platform metric whose value is `unset`).
pub(crate) fn clears_literal(p: &Plan, b: &exact_plan::BindingsRow, links: crate::Links) -> bool {
    if b.kind != exact_plan::BindingKind::Style {
        return false;
    }
    let key = binding_name(b);
    let Some(rule @ Lower::Style(_)) =
        crate::support::lookup(&key).or_else(|| crate::terminal_style(&key))
    else {
        return false;
    };
    let Ok(v) = code::Scan::default().literal(p.code(b.expr)) else {
        return false;
    };
    matches!(
        binding::<{ crate::STYLED }>(p, b, rule, v, links),
        Some(Binding::Clear(_))
    )
}

/// Whether a style declaration can name a text style: a literal that is one, as a mount
/// reads it, or a closed alternative of a computed one. A product whose plan has such a
/// declaration links the named styles' reader, and no other product does.
pub fn names_text_style(p: &Plan, b: &exact_plan::BindingsRow, links: crate::Links) -> bool {
    let named = |v| matches!(v, StyleValue::NamedFont(_));
    if b.kind != exact_plan::BindingKind::Style {
        return false;
    }
    let key = binding_name(b);
    let Some(rule @ Lower::Style(_)) =
        crate::support::lookup(&key).or_else(|| crate::terminal_style(&key))
    else {
        return false;
    };
    match code::Scan::default().literal(p.code(b.expr)) {
        Ok(v) => {
            // Every link is held here: this decides whether the product links the names.
            let names = Some(exact_core::style_ir::named::NAMED_STYLES);
            match binding_in::<{ crate::STYLED }>(p, b, rule, v, links, names) {
                Some(Binding::Style(_, v) | Binding::Linked(_, v)) => named(v),
                _ => false,
            }
        }
        Err(_) => links
            .styles
            .is_some_and(|s| crate::computed::names_style(p, b, s.parse)),
    }
}

/// Whether a declaration changes how text measures: spacing, clamping, wrapping or
/// overflow, which only a session's typography rows carry.
fn measures_text(b: &exact_plan::BindingsRow) -> bool {
    use StylePropId as P;
    b.kind == exact_plan::BindingKind::Style
        && matches!(
            crate::support::lookup(&binding_name(b)).and_then(|rule| rule.style()),
            Some(
                P::LETTER_SPACING
                    | P::LINE_CLAMP
                    | P::WHITE_SPACE
                    | P::TEXT_OVERFLOW
                    | P::OVERFLOW_WRAP
                    | P::HYPHENS
            )
        )
}

pub(super) fn with_support(
    p: &Plan,
    space: Constraints,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
    links: crate::Links,
) -> Result<Vec<u8>, String> {
    let report = inspect(p, &lookup, scan, links)?;
    crate::require_supported::<{ u32::MAX }>(&report)?;
    if links
        .styles
        .and_then(|s| (s.paint?.prepare)(p, s.parse))
        .is_some()
    {
        return Err("host style rows require a Contract session; use boot".into());
    }
    // Translation without a session is the dynamic reader's, and the evaluator's own
    // names say whether a plan needs one, whatever a caller's links claim.
    if crate::needs_session(p, &report.used, exact_core_eval::supports) {
        return Err("stateful plan requires a Contract session; use boot".into());
    }
    for b in p.bindings.iter() {
        let resource = match linked_literal(p, &b, links) {
            Some(StyleValue::GridColumns(_)) => "a grid template",
            Some(StyleValue::Inset(_)) => "a safe-area inset",
            Some(StyleValue::Math(_)) => "a calculated length",
            // The program below measures text with no typography rows.
            _ if measures_text(&b) => "measurement typography",
            _ => continue,
        };
        return Err(format!("{resource} requires a Contract session; use boot"));
    }
    scene::<{ u32::MAX }>(
        p,
        space,
        lookup,
        scan,
        links,
        false,
        &mount_order(p, links.regions),
    )
}

pub(super) fn scene<const SELECT: u32>(
    p: &Plan,
    space: Constraints,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
    links: crate::Links,
    defer_properties: bool,
    nodes: &[NodesId],
) -> Result<Vec<u8>, String> {
    let placements = node_placements(p);
    let mut indices = vec![0; p.nodes.len()];
    let mut program = LayoutProgram::new(space);
    for (index, &id) in nodes.iter().enumerate() {
        let n = p.node(id);
        let key = super::ordinal("node", catalog::NODES, n.node_type.into());
        let Some(Lower::Node(kind)) = lookup(&key) else {
            return Err(key);
        };
        indices[id.0 as usize] = index as u32;
        let parent = placements[id.0 as usize].0.map(|p| indices[p.0 as usize]);
        let mut text = None;
        let mut rules = vec![StyleRule::initial_content_box()];
        if SELECT & crate::PROPERTY_WORDS != 0 {
            crate::tags::defaults(p, id, &n, &mut rules);
        }
        for binding_id in n.bindings.iter() {
            let b = p.binding(binding_id);
            if defer_properties {
                continue;
            }
            let key = binding_name(&b);
            let v = scan.literal(p.code(b.expr)).map_err(|e| match e {
                code::ExpressionError::Opcode(op) => format!("translation lacks opcode.{op:?}"),
                code::ExpressionError::Shape => format!("invalid literal expression for {key}"),
            })?;
            match lookup(&key)
                .and_then(|rule| binding::<SELECT>(p, &b, rule, v, links))
                .ok_or(key)?
            {
                Binding::NoLayout | Binding::Paint(_) => {}
                Binding::Clear(property) => rules.retain(|r| r.property != property),
                Binding::Text(s) => text = Some(s),
                Binding::Style(property, value) | Binding::Linked(property, value) => {
                    rules.push(StyleRule {
                        selector: Default::default(),
                        specificity: 0,
                        order: rules.len() as u32,
                        property,
                        operand: StyleOperand::binding(value, b.written),
                    })
                }
            }
        }
        if SELECT & crate::LISTS != 0 && links.property_mask & crate::LISTS != 0 {
            crate::lists::cells::rules(
                p,
                id,
                links.style_column.unwrap_or(crate::StyleColumn::Web),
                &mut rules,
            );
        }
        let kind = if let Some(progress) = crate::sites::progress(p, &n) {
            progress
        } else if let Some(part) = crate::sites::table_part(p, &n) {
            part
        } else {
            match kind {
                LayoutKind::Text if text.is_none() => LayoutKind::AbsentText,
                _ if crate::sites::button(p, &n) => LayoutKind::Button,
                _ if crate::sites::button_box(p, &n) => LayoutKind::ButtonBox,
                _ if crate::sites::dialog_block(p, &n) => LayoutKind::Dialog,
                _ if crate::sites::popover_block(p, &n) => LayoutKind::Popover,
                _ => kind,
            }
        };
        program
            .push(kind, parent, text.map_or("", |id| p.str(id)), &rules)
            .map_err(|e| format!("style: {e:?}"))?;
    }
    program
        .compile()
        .map_err(|e| format!("core descriptor: {e:?}"))
}

/// Lightweight zero-`BTreeMap` view index derived in one linear pass over `p.view`.
pub(crate) struct StaticView {
    pub(crate) node_parent: Vec<Option<NodesId>>,
    pub(crate) node_arm: Vec<Option<exact_plan::ArmsId>>,
    pub(crate) node_order: Vec<u32>,
    pub(crate) region_parent: Vec<Option<NodesId>>,
    pub(crate) region_arm: Vec<Option<exact_plan::ArmsId>>,
}

impl StaticView {
    pub(crate) fn new(p: &Plan) -> Self {
        let root_slices = exact_plan::pic::DefSlices::of(p, 0);
        let n_nodes =
            root_slices.map_or(p.nodes.len(), |s| exact_plan::pic::DefSlices::len(s.nodes));
        let n_regions = root_slices.map_or(p.regions.len(), |s| {
            exact_plan::pic::DefSlices::len(s.regions)
        });
        let view_range = root_slices.map_or(0..p.view.len(), |s| {
            exact_plan::pic::DefSlices::range(s.view)
        });
        let mut node_parent = vec![None; n_nodes];
        let mut node_arm = vec![None; n_nodes];
        let mut node_order = vec![0u32; n_nodes];
        let mut region_parent = vec![None; n_regions];
        let mut region_arm = vec![None; n_regions];
        let mut stack: Vec<(
            exact_plan::ViewKind,
            u32,
            u32,
            Option<exact_plan::ArmsId>,
            u32,
        )> = Vec::new();
        let mut root_order: u32 = 0;
        for (idx, view_global) in view_range.enumerate() {
            let Some(row) = p.view.get(view_global) else {
                break;
            };
            let i = idx as u32;
            while stack.last().is_some_and(|&(_, _, end, _, _)| end <= i) {
                stack.pop();
            }
            let inside_isolated = stack.iter().any(|&(k, _, _, _, _)| {
                matches!(
                    k,
                    exact_plan::ViewKind::SlotFill
                        | exact_plan::ViewKind::SlotOutlet
                        | exact_plan::ViewKind::ChromeFill
                )
            });
            let (parent, arm, order) = match stack.last_mut() {
                None => {
                    let ord = root_order;
                    root_order += 1;
                    (None, None, ord)
                }
                Some(top) => {
                    let ord = top.4;
                    top.4 += 1;
                    match top.0 {
                        exact_plan::ViewKind::Node => (Some(NodesId(top.1)), top.3, ord),
                        exact_plan::ViewKind::Arm => (None, Some(exact_plan::ArmsId(top.1)), ord),
                        _ => (None, top.3, ord),
                    }
                }
            };
            if !inside_isolated {
                match row.kind {
                    exact_plan::ViewKind::Node if (row.payload as usize) < node_parent.len() => {
                        let id = row.payload as usize;
                        node_parent[id] = parent;
                        node_arm[id] = arm;
                        node_order[id] = order;
                    }
                    exact_plan::ViewKind::Region
                        if (row.payload as usize) < region_parent.len() =>
                    {
                        let id = row.payload as usize;
                        region_parent[id] = parent;
                        region_arm[id] = arm;
                    }
                    _ => {}
                }
            }
            let next_arm = if row.kind == exact_plan::ViewKind::Arm {
                Some(exact_plan::ArmsId(row.payload))
            } else {
                arm
            };
            stack.push((row.kind, row.payload, row.subtree_end, next_arm, 0));
        }
        Self {
            node_parent,
            node_arm,
            node_order,
            region_parent,
            region_arm,
        }
    }

    pub(crate) fn layout_parent(&self, p: &Plan, node: NodesId) -> Option<NodesId> {
        let mut parent = self.node_parent.get(node.0 as usize).copied().flatten();
        let mut arm = self.node_arm.get(node.0 as usize).copied().flatten();
        while parent.is_none() {
            let rid = p.arm(arm?).region.0 as usize;
            parent = self.region_parent.get(rid).copied().flatten();
            arm = self.region_arm.get(rid).copied().flatten();
        }
        parent
    }
}

/// Extract `(direct_parent_node, in_arm, sibling_order)` for every node directly
/// from `p.view` in one linear stack scan (zero `BTreeMap` in `hello_core`).
pub(crate) fn node_placements(p: &Plan) -> Vec<(Option<NodesId>, bool, u32)> {
    let view = StaticView::new(p);
    (0..p.nodes.len())
        .map(|i| {
            (
                view.node_parent[i],
                view.node_arm[i].is_some(),
                view.node_order[i],
            )
        })
        .collect()
}

fn resolve_theme_literal(
    plan: &Plan,
    theme: Option<crate::ThemeLink>,
    value: exact_plan::Value,
) -> exact_plan::Value {
    if let Some(theme) = theme.filter(|t| t.contextual) {
        if let Some(resolved) = value.as_str().and_then(|name| (theme.colour)(plan, name)) {
            return exact_plan::Value::str(resolved);
        }
    }
    value
}

/// Parents precede children, with siblings in declared order on the validated plan.
pub fn mount_order(p: &Plan, regions: Option<crate::RegionLinks>) -> Vec<NodesId> {
    schedule(p, regions).0
}
/// The marker follows the first `cut` static mounts, before any trailing sibling.
/// Only the region link computes an interval; admission has refused a plan with a
/// region and none.
pub(super) fn schedule(
    p: &Plan,
    regions: Option<crate::RegionLinks>,
) -> (Vec<NodesId>, Option<(NodesId, usize)>) {
    let span = regions.and_then(|r| (r.interval)(p));
    let placements = node_placements(p);
    let nodes = placements
        .into_iter()
        .enumerate()
        .filter(|(_, (_, in_arm, _))| !*in_arm)
        .map(|(i, (parent, _, order))| (NodesId(i as u32), parent, order));
    exact_core::keyed::schedule::schedule(nodes, span)
}
