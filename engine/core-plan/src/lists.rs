//! List constructs selected by the product mask.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
pub(crate) mod cells;
use super::support::{Lower, LIST_SUPPORT};

#[inline(never)]
pub(super) fn lookup(key: &str) -> Option<Lower> {
    LIST_SUPPORT
        .iter()
        .find(|row| row.0 == key)
        .map(|row| row.1)
}

use crate::code::{Scan, Value as Literal};
use crate::vocab::{NodeType, PropId, StyleId};
use exact_plan::{BindingKind, BindingsRow, EventKind, NodesId, Plan, RegionKind, Value};
mod margin;
use margin::Margin;

/// Keyed collection geometry. Only a selected window links it.
#[allow(dead_code)]
pub(crate) mod index {
    include!("lists/index/geometry.rs");
}

pub const EXTENT: &str = "list.extent-range. Reduce the number or height of list rows so their total fits the signed 1/64-point layout range.";

/// Synthetic view declaration shared by the row wrappers and unmounted spacers.
pub const VIEW: u32 = u32::MAX;

pub fn uses_window(p: &Plan) -> bool {
    p.bindings.iter().any(|b| {
        option(&b, PropId::Virtualized) && crate::literal_value(p, &b) == Some(Value::Bool(true))
    })
}

fn option(b: &BindingsRow, id: PropId) -> bool {
    b.kind == BindingKind::Prop && b.id == id as u16
}

#[inline(always)]
fn window_policy_gap(p: &Plan, b: &BindingsRow) -> Option<&'static str> {
    let (expected, gap) = if b.kind == BindingKind::Style && b.id == StyleId::Display as u16 {
        ("block", "list.window-axis")
    } else if option(b, PropId::ScrollStart) {
        ("start", "list.window-policy")
    } else if option(b, PropId::ScrollRestoration)
        || option(b, PropId::KeepMounted)
        || option(b, PropId::EstimatedItemWidth)
    {
        return Some("list.window-policy");
    } else {
        return None;
    };
    match Scan::default().literal(p.code(b.expr)) {
        Ok(Literal::Str(id)) if p.str(id) == expected => None,
        _ => Some(gap),
    }
}

pub(crate) fn owned_option(b: &BindingsRow) -> bool {
    [
        PropId::Virtualized,
        PropId::InitialItemCount,
        PropId::ReachMargin,
        PropId::ScrollFollowEnd,
    ]
    .into_iter()
    .any(|id| option(b, id))
}

fn bindings(p: &Plan, id: NodesId) -> impl Iterator<Item = BindingsRow> + '_ {
    p.node(id).bindings.iter().map(|b| p.binding(b))
}

// Keep the inset test inside the selected list paths in release products.
#[inline(always)]
fn unsupported_window_inset(p: &Plan, b: &BindingsRow) -> bool {
    use StyleId::{ColumnGap, PaddingBottom, PaddingLeft, PaddingRight, PaddingTop, RowGap};
    if b.kind != BindingKind::Style || !b.written {
        return false;
    }
    let horizontal_padding = match StyleId::from_bit(u32::from(b.id)) {
        Some(PaddingLeft | PaddingRight) => true,
        Some(PaddingTop | PaddingBottom | RowGap | ColumnGap) => false,
        _ => return false,
    };
    match Scan::default().literal(p.code(b.expr)) {
        Ok(Literal::Number(n)) => n != 0.,
        Ok(Literal::Str(id)) => match p.str(id) {
            "0" | "0px" | "normal" => false,
            "0%" => !horizontal_padding,
            _ => true,
        },
        _ => true,
    }
}

/// Whether a virtualized list uses container insets, a non-block axis, or a window policy
/// outside the windowed fast path (rendered eagerly on contextual hosts).
pub(crate) fn fallback_eager(p: &Plan, id: NodesId) -> bool {
    bindings(p, id).any(|b| {
        if window_policy_gap(p, &b).is_some() {
            return true;
        }
        if unsupported_window_inset(p, &b) {
            return true;
        }
        false
    })
}

pub(crate) fn enabled(p: &Plan, id: NodesId) -> bool {
    p.node(id).node_type == NodeType::List as u8
        && bindings(p, id).any(|b| {
            option(&b, PropId::Virtualized)
                && crate::literal_value(p, &b) == Some(Value::Bool(true))
        })
}

#[derive(Clone)]
pub(crate) struct Options {
    pub estimate: f64,
    pub initial: usize,
    pub margin: Margin,
    pub follow_end: bool,
}

fn estimate_expr(p: &Plan, expr: exact_plan::Code) -> Result<exact_plan::Code, &'static str> {
    let Some(id) = crate::direct(p.code(expr), exact_plan::Opcode::LoadDerive) else {
        return Ok(expr);
    };
    let row = p.derives.get(id as usize).ok_or("list.estimate")?;
    // A component argument can override the body of an at-read derive.
    if row.unsettled || p.type_(row.ty).kind != exact_plan::TypeKind::Number {
        return Err("list.estimate");
    }
    Ok(row.body)
}

impl Options {
    pub fn read(p: &Plan, id: NodesId) -> Result<Self, &'static str> {
        use PropId::{EstimatedItemHeight, InitialItemCount, ReachMargin, ScrollFollowEnd};

        let mut estimate = 32.0;
        let mut initial = None;
        let mut margin = Margin::default();
        let mut follow_end = false;
        for b in bindings(p, id).filter(|b| b.kind == BindingKind::Prop) {
            let Some(prop) = PropId::from_wire(b.id) else {
                continue;
            };
            let expr = match prop {
                EstimatedItemHeight => estimate_expr(p, b.expr)?,
                InitialItemCount | ReachMargin | ScrollFollowEnd => b.expr,
                _ => continue,
            };
            match (prop, Scan::default().literal(p.code(expr))) {
                (EstimatedItemHeight, Ok(Literal::Number(n))) if n.is_finite() && n > 0.0 => {
                    let units = n * 64.;
                    if !crate::vocab::f64_fract_is_zero(units) || units > f64::from(i32::MAX) {
                        return Err("list.estimate-precision");
                    }
                    estimate = n;
                }
                (EstimatedItemHeight, _) => return Err("list.estimate"),
                (InitialItemCount, Ok(Literal::Number(n)))
                    if crate::vocab::f64_fract_is_zero(n) && (1.0..=64.0).contains(&n) =>
                {
                    initial = Some(n as usize);
                }
                (InitialItemCount, _) => return Err("list.initial-count"),
                (ReachMargin, Ok(Literal::Str(s))) => {
                    margin = Margin::parse(p.str(s)).ok_or("list.reach-margin")?;
                }
                (ReachMargin, _) => return Err("list.reach-margin"),
                (ScrollFollowEnd, Ok(Literal::Bool(flag))) => follow_end = flag,
                (ScrollFollowEnd, _) => return Err("list.follow-end"),
                _ => continue,
            }
        }
        Ok(Self {
            estimate,
            initial: initial.unwrap_or_else(|| {
                crate::vocab::f64_ceil(512.0 / estimate).clamp(1.0, 16.0) as usize
            }),
            margin,
            follow_end,
        })
    }
}

pub(crate) fn every_value(p: &Plan, b: &BindingsRow, allows: impl Fn(&Value) -> bool) -> bool {
    match crate::literal_value(p, b) {
        Some(v) => allows(&v),
        None => crate::code::closed_values(p, b, |v| allows(&v).then_some(())).is_some(),
    }
}

fn style(p: &Plan, id: NodesId, key: StyleId) -> Option<BindingsRow> {
    bindings(p, id).find(|b| b.kind == BindingKind::Style && b.id == key as u16)
}

fn fixed(v: &Value) -> Option<f64> {
    v.as_number()
        .or_else(|| v.as_str()?.strip_suffix("px")?.parse().ok())
}

fn horizontal_direction(p: &Plan, id: NodesId) -> bool {
    !style(p, id, StyleId::FlexDirection).is_some_and(|b| {
        every_value(p, &b, |v| {
            matches!(v.as_str(), Some("column" | "column-reverse"))
        })
    })
}

fn fixed_height(p: &Plan, id: NodesId) -> bool {
    style(p, id, StyleId::Height).is_some_and(|b| every_value(p, &b, |v| fixed(v).is_some()))
}

fn indefinite_flex_row(p: &Plan, id: NodesId) -> bool {
    style(p, id, StyleId::Display)
        .is_some_and(|b| !every_value(p, &b, |v| v.as_str() != Some("flex")))
        && horizontal_direction(p, id)
        && !fixed_height(p, id)
}

fn box_shape(p: &Plan, id: NodesId, window: bool, count: &mut impl FnMut(String, usize)) {
    let parent = exact_core_regions::template::layout_parent(p, &p.node(id));
    let display = parent.and_then(|id| style(p, id, StyleId::Display));
    let flex = display.is_some_and(|b| !every_value(p, &b, |v| v.as_str() != Some("flex")));
    let horizontal = flex && parent.is_some_and(|id| horizontal_direction(p, id));
    let block = !flex
        && !display.is_some_and(|b| every_value(p, &b, |v| v.as_str() == Some("grid")))
        && !parent.is_some_and(|id| {
            matches!(
                NodeType::from_wire(p.node(id).node_type),
                Some(NodeType::ScrollView | NodeType::List)
            )
        });
    let positive_width = |id| {
        [StyleId::Width, StyleId::MinWidth].into_iter().any(|key| {
            style(p, id, key)
                .is_some_and(|b| every_value(p, &b, |v| fixed(v).is_some_and(|n| n > 0.)))
        })
    };
    let possibly_zero =
        style(p, id, StyleId::Width).is_some_and(|b| !every_value(p, &b, |v| fixed(v) != Some(0.)));
    if !window && (horizontal || possibly_zero) && !positive_width(id) {
        // A zero-area child cannot supply a scrollable overflow rectangle. Its
        // height still contributes to the current engine's eager content size.
        if p.regions.iter().any(|r| r.parent == Some(id))
            || p.nodes
                .iter()
                .enumerate()
                .any(|(i, n)| n.parent == Some(id) && !positive_width(NodesId(i as u32)))
        {
            count("list.eager-cross-size".into(), 1);
        }
    }
    for b in bindings(p, id).filter(|b| b.kind == BindingKind::Style && b.written) {
        let Some(key) = StyleId::from_bit(u32::from(b.id)) else {
            continue;
        };
        let name = key.name();
        let zero =
            |v: &Value| fixed(v) == Some(0.) || matches!(v.as_str(), Some("auto" | "0" | "0%"));
        let absolute = |v: &Value| v.as_str().is_none_or(|s| !s.contains('%'));
        let corner = |v: &Value| fixed(v).is_some() || v.as_str() == Some("0%");
        let root_list = parent.is_none();
        let flex_basis = |v: &Value| absolute(v) || zero(v);
        let flex_padding = |v: &Value| absolute(v) || !window && zero(v);
        let refusal = match name {
            "top" | "right" | "bottom" | "left" if root_list && !every_value(p, &b, zero) => {
                "list.root-inset"
            }
            "direction" if root_list && !every_value(p, &b, |v| v.as_str() != Some("rtl")) => {
                "list.root-direction"
            }
            "overflow_y"
                if !window
                    && !every_value(p, &b, |v| {
                        matches!(v.as_str(), Some("auto" | "scroll" | "hidden"))
                    }) =>
            {
                "list.scroll-overflow"
            }
            "align_content"
                if !every_value(p, &b, |v| {
                    !matches!(v.as_str(), Some("center" | "end" | "flex-end"))
                }) =>
            {
                "list.content-alignment"
            }
            "margin_top" | "margin_bottom" if block && !every_value(p, &b, zero) => {
                "list.collapsing-margin"
            }
            "flex_basis" if flex && !every_value(p, &b, flex_basis) => "list.percentage-box",
            "padding_left" | "padding_right" if horizontal && !every_value(p, &b, flex_padding) => {
                "list.percentage-box"
            }
            n if n.starts_with("border_radius_")
                && !every_value(p, &b, absolute)
                && (window || !every_value(p, &b, corner)) =>
            {
                "list.percentage-box"
            }
            _ => continue,
        };
        count(refusal.into(), 1);
    }
}

/// Both the flow of eager siblings and the measured index add each row's extent.
/// Resolve authored nodes through region arms so conditional descendants count too.
fn row_geometry(
    p: &Plan,
    port: NodesId,
    window: bool,
    images: bool,
    count: &mut impl FnMut(String, usize),
) {
    for i in 0..p.nodes.len() {
        let id = NodesId(i as u32);
        let parent = crate::sites::enclosing(p, id);
        if !core::iter::successors(parent, |&n| crate::sites::enclosing(p, n)).any(|n| n == port) {
            continue;
        }
        if !images && p.node(id).node_type == NodeType::Image as u8 {
            count("list.row-image".into(), 1);
        }
        let root = parent == Some(port);
        for b in bindings(p, id).filter(|b| b.written && b.kind == BindingKind::Style) {
            let Some(key) = StyleId::from_bit(b.id.into()) else {
                continue;
            };
            let absolute = |v: &Value| v.as_str().is_none_or(|s| !s.contains('%'));
            let inset = |v: &Value| {
                if v.as_str() != Some("0%") {
                    return absolute(v);
                }
                !window
                    || matches!(key, StyleId::PaddingTop | StyleId::PaddingBottom)
                        && crate::direct(p.code(b.expr), exact_plan::Opcode::Str).is_some()
                        && crate::theme::any_token(p, "0%").is_none()
            };
            let nonnegative = |v: &Value| {
                v.as_number()
                    .or_else(|| v.as_str()?.strip_suffix("px")?.parse().ok())
                    .is_some_and(|n| n >= 0.)
            };
            let reason = match key.name() {
                "padding_top" | "padding_bottom" | "margin_top" | "margin_bottom"
                    if !every_value(p, &b, inset) =>
                {
                    "list.row-percentage-inset"
                }
                // The percentage resolves against the nearest fixed height; an
                // automatic flex row before it gives the engines two answers.
                "height" | "min_height" | "max_height"
                    if window
                        && !every_value(p, &b, absolute)
                        && core::iter::successors(parent, |&n| crate::sites::enclosing(p, n))
                            .take_while(|&n| n != port)
                            .find(|&n| fixed_height(p, n) || indefinite_flex_row(p, n))
                            .is_some_and(|n| indefinite_flex_row(p, n)) =>
                {
                    "list.window-flex-percentage-height"
                }
                "height" | "min_height" | "max_height"
                    if !window && !every_value(p, &b, absolute) =>
                {
                    "list.row-percentage-height"
                }
                "margin_top" | "margin_bottom"
                    if root && window && !every_value(p, &b, nonnegative) =>
                {
                    "list.row-margin"
                }
                "flex_basis"
                    if root && window && !every_value(p, &b, |v| v.as_str() == Some("auto")) =>
                {
                    "list.row-flex-basis"
                }
                "position_type"
                    if root && window && !every_value(p, &b, |v| v.as_str() == Some("static")) =>
                {
                    "list.row-position"
                }
                _ => continue,
            };
            count(reason.into(), 1);
        }
    }
}

pub(super) fn inspect<const SELECT: u32>(
    p: &Plan,
    id: NodesId,
    links: crate::Links,
    count: &mut impl FnMut(String, usize),
) {
    let n = p.node(id);
    let list = n.node_type == NodeType::List as u8;
    let virtualized = list && enabled(p, id);
    if virtualized && SELECT & links.property_mask & crate::WINDOWS == 0 {
        count("list.window-unlinked".into(), 1);
        return;
    }
    for b in bindings(p, id) {
        let name = if option(&b, PropId::Virtualized) {
            "virtualized"
        } else if option(&b, PropId::InitialItemCount) {
            "initialItemCount"
        } else if option(&b, PropId::ReachMargin) {
            "reachMargin"
        } else {
            continue;
        };
        if !virtualized
            && !(list
                && name == "virtualized"
                && crate::literal_value(p, &b) == Some(Value::Bool(false)))
        {
            count(format!("value.prop.{name}"), 1);
        }
    }
    if n.handlers.iter().any(|h| {
        matches!(
            p.handler(h).event,
            EventKind::Reachstart | EventKind::Reachend
        )
    }) && !virtualized
    {
        count("list.edge-without-window".into(), 1);
    }
    if list {
        let images = crate::IMAGE_NODES || (SELECT & links.property_mask & crate::IMAGES != 0);
        box_shape(p, id, virtualized, count);
        row_geometry(p, id, virtualized, images, count);
    }
    if !virtualized {
        return;
    }
    if let Err(reason) = Options::read(p, id) {
        count(reason.into(), 1);
    }
    let mut content = p.regions.iter().filter(|r| r.parent == Some(id));
    let row = content
        .next()
        .filter(|r| r.kind == RegionKind::Each && r.arms.len == 1);
    if links.regions.is_none_or(|r| r.kept.is_none())
        || row.is_none()
        || content.next().is_some()
        || p.nodes.iter().any(|c| c.parent == Some(id))
    {
        count("list.window-content".into(), 1);
    } else if let Some(arm) = row.and_then(|r| r.arms.iter().next()) {
        if p.nodes
            .iter()
            .filter(|n| n.arm == Some(arm) && n.parent.is_none())
            .count()
            != 1
            || p.regions
                .iter()
                .any(|r| r.arm == Some(arm) && r.parent.is_none())
        {
            count("list.row-root".into(), 1);
        }
    }
    if core::iter::successors(crate::sites::enclosing(p, id), |&n| {
        crate::sites::enclosing(p, n)
    })
    .any(|n| enabled(p, n))
    {
        count("list.nested-window".into(), 1);
    }
    if !crate::theme::contextual(links) {
        for b in bindings(p, id) {
            if unsupported_window_inset(p, &b) {
                count("list.window-insets".into(), 1);
            }
            if let Some(reason) = window_policy_gap(p, &b) {
                count(reason.into(), 1);
            }
        }
    }
}

pub(super) fn repair(missing: &crate::Counts, reason: &mut String) {
    for (key, repair) in [
        ("list.window-unlinked", "Regenerate the product links with the virtual-window entry"),
        (
            "list.window-content",
            "Give the virtualized list one keyed loop as its only content",
        ),
        (
            "list.row-root",
            "Give each windowed row one flow root and put its conditional content inside it",
        ),
        (
            "list.nested-window",
            "Use an eager list inside a windowed row",
        ),
        (
            "list.intrinsic-row-height",
            "Give the measured text or its enclosing row a definite row height",
        ),
        (
            "list.grouped-cells",
            "Use an ungrouped list or select the grouped-cell host",
        ),
        (
            "list.scroll-overflow",
            "Use auto, scroll or hidden vertical overflow on the eager list so the layout supplies its scroll extent",
        ),
        (
            "list.eager-cross-size",
            "Give the eager list or its children a definite positive width when a flex row or a zero width can collapse its scrollable area",
        ),
        (
            "list.content-alignment",
            "Start the list content at its block start instead of aligning overflowing rows to the center or end",
        ),
        (
            "list.collapsing-margin",
            "Put the vertical spacing inside the row or use a flex parent to contain the list margin",
        ),
        (
            "list.window-flex-percentage-height",
            "Give the flex row a fixed height or its descendants fixed height bounds",
        ),
        (
            "list.row-percentage-height",
            "Give eager row content fixed height bounds so the row extents add exactly",
        ),
        (
            "list.row-percentage-inset",
            "Give vertical padding and margins inside the row fixed point lengths",
        ),
        (
            "list.row-image",
            "Use a row with supported content until image layout and publication are available",
        ),
        (
            "list.row-margin",
            "Give the outer row nonnegative fixed vertical margins",
        ),
        (
            "list.row-flex-basis",
            "Give the outer row a fixed height and leave its flex basis automatic",
        ),
        (
            "list.row-position",
            "Keep the outer row in normal flow and position content inside it",
        ),
        (
            "list.root-inset",
            "Place the list inside a positioned container and move that container",
        ),
        (
            "list.root-direction",
            "Put the right-to-left list inside a full-width container",
        ),
        (
            "list.percentage-box",
            "Give the list fixed lengths for percentage flex basis, horizontal flex padding and rounded corners",
        ),
        ("list.window-axis", "Use a vertical block list"),
        (
            "list.window-insets",
            "Put padding and spacing inside each row",
        ),
        (
            "list.window-policy",
            "Use the default scroll origin, end-follow and retained-row policies with a vertical estimate",
        ),
        (
            "list.edge-without-window",
            "Attach reachend to a virtualized list",
        ),
        (
            "list.estimate",
            "Give the row estimate a positive literal height",
        ),
        (
            "list.estimate-precision",
            "Give the estimate in 1/64-point steps within the signed layout range",
        ),
        (
            "list.initial-count",
            "Use a literal initial row count from 1 through 64",
        ),
        (
            "list.reach-margin",
            "Use one or two nonnegative px or percent lengths",
        ),
        (
            "list.follow-end",
            "Set scrollFollowEnd to a literal boolean on a virtualized list",
        ),
        (
            "value.prop.virtualized",
            "Set virtualized to a literal boolean on a list",
        ),
        (
            "value.prop.initialItemCount",
            "Set initialItemCount on a virtualized list",
        ),
        (
            "value.prop.reachMargin",
            "Set reachMargin on a virtualized list",
        ),
    ] {
        if missing.contains_key(key) {
            reason.push_str(". ");
            reason.push_str(repair);
        }
    }
}
