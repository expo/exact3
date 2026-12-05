//! List constructs selected by the product mask.
pub(crate) mod cells;
use super::support::{Lower, LIST_SUPPORT};
use crate::prelude::*;

#[inline(never)]
pub(super) fn lookup(key: &str) -> Option<Lower> {
    LIST_SUPPORT
        .iter()
        .find(|row| row.0 == key)
        .map(|row| row.1)
}

use exact_plan::{BindingKind, BindingsRow, EventKind, NodesId, Plan, RegionKind, Value};
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::StyleId;
mod margin {
    include!(concat!(env!("OUT_DIR"), "/runner_margin.rs"));
}
use margin::Margin;

/// Both engines maintain the same keyed geometry. Only a selected window links it.
#[allow(dead_code)]
pub(crate) mod index {
    #[allow(unused_imports)]
    use crate::prelude::*;
    #[cfg(not(feature = "std"))]
    #[allow(dead_code, unused_imports)]
    mod std {
        pub use alloc::rc;
        pub use core::{cell, error, fmt, mem, ops};
        pub mod collections {
            pub use alloc::collections::{BTreeMap, BTreeSet};
            #[derive(Clone, Debug, Default, PartialEq)]
            pub struct HashMap<K, V>(BTreeMap<K, V>);
            impl<K: Ord, V> HashMap<K, V> {
                pub fn new() -> Self {
                    Self(BTreeMap::new())
                }
                pub fn with_capacity(_: usize) -> Self {
                    Self(BTreeMap::new())
                }
            }
            impl<K, V> core::ops::Deref for HashMap<K, V> {
                type Target = BTreeMap<K, V>;
                fn deref(&self) -> &Self::Target {
                    &self.0
                }
            }
            impl<K, V> core::ops::DerefMut for HashMap<K, V> {
                fn deref_mut(&mut self) -> &mut Self::Target {
                    &mut self.0
                }
            }
        }
    }
    include!("../../../runner/src/instance/collection/index/geometry.rs");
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
pub(crate) fn owned_option(b: &BindingsRow) -> bool {
    [
        PropId::Virtualized,
        PropId::InitialItemCount,
        PropId::ReachMargin,
    ]
    .into_iter()
    .any(|id| option(b, id))
}

fn bindings(p: &Plan, id: NodesId) -> impl Iterator<Item = BindingsRow> + '_ {
    p.node(id).bindings.iter().map(|b| p.binding(b))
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
}

impl Options {
    pub fn read(p: &Plan, id: NodesId) -> Result<Self, &'static str> {
        let mut estimate = 32.0;
        let mut initial = None;
        let mut margin = Margin::default();
        for b in bindings(p, id) {
            let value = || crate::literal_value(p, &b);
            if option(&b, PropId::EstimatedItemHeight) {
                estimate = value()
                    .and_then(|v| v.as_number())
                    .filter(|n| n.is_finite() && *n > 0.0)
                    .ok_or("list.estimate")?;
                let units = estimate * 64.;
                if !is_whole(units) || units > f64::from(i32::MAX) {
                    return Err("list.estimate-precision");
                }
            } else if option(&b, PropId::InitialItemCount) {
                initial = Some(
                    value()
                        .and_then(|v| v.as_number())
                        .filter(|n| is_whole(*n) && (1.0..=64.0).contains(n))
                        .ok_or("list.initial-count")? as usize,
                );
            } else if option(&b, PropId::ReachMargin) {
                margin = value()
                    .and_then(|v| Margin::parse(v.as_str()?))
                    .ok_or("list.reach-margin")?;
            }
        }
        Ok(Self {
            estimate,
            initial: initial
                .unwrap_or_else(|| ceil_f64(512.0 / estimate).clamp(1.0, 16.0) as usize),
            margin,
        })
    }
}

/// A text measure between layout units must never change which row meets an
/// edge. A definite height between the measured leaf and the row bounds it.
fn text_sets_row_height(p: &Plan, arm: exact_plan::ArmsId) -> bool {
    let length = |v: Value| {
        let points = v
            .as_number()
            .or_else(|| v.as_str()?.strip_suffix("px")?.parse().ok())?;
        (points.is_finite() && points >= 0.).then_some(())
    };
    let definite = |id| {
        bindings(p, id).any(|b| {
            b.kind == BindingKind::Style
                && b.id == StyleId::Height as u16
                && match crate::literal_value(p, &b) {
                    Some(v) => length(v).is_some(),
                    None => crate::code::closed_values(p, &b, length).is_some(),
                }
        })
    };
    p.nodes.iter().enumerate().any(|(i, n)| {
        n.arm == Some(arm)
            && [NodeType::Text, NodeType::TextInput, NodeType::Control]
                .iter()
                .any(|&ty| n.node_type == ty as u8)
            && !core::iter::successors(Some(NodesId(i as u32)), |&id| p.node(id).parent)
                .any(definite)
    })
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
        let root_list = parent.is_none();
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
            "flex_basis" if flex && !every_value(p, &b, |v| zero(v) || absolute(v)) => {
                "list.percentage-box"
            }
            "padding_left" | "padding_right" if horizontal && !every_value(p, &b, absolute) => {
                "list.percentage-box"
            }
            n if n.starts_with("border_radius_") && !every_value(p, &b, absolute) => {
                "list.percentage-box"
            }
            _ => continue,
        };
        count(refusal.into(), 1);
    }
}

/// Both the flow of eager siblings and the measured index add each row's extent.
/// Resolve authored nodes through region arms so conditional descendants count too.
fn row_geometry(p: &Plan, port: NodesId, window: bool, count: &mut impl FnMut(String, usize)) {
    for i in 0..p.nodes.len() {
        let id = NodesId(i as u32);
        let parent = crate::sites::enclosing(p, id);
        if !core::iter::successors(parent, |&n| crate::sites::enclosing(p, n)).any(|n| n == port) {
            continue;
        }
        let root = parent == Some(port);
        for b in bindings(p, id).filter(|b| b.written && b.kind == BindingKind::Style) {
            let Some(key) = StyleId::from_bit(b.id.into()) else {
                continue;
            };
            let absolute = |v: &Value| v.as_str().is_none_or(|s| !s.contains('%'));
            let nonnegative = |v: &Value| {
                v.as_number()
                    .or_else(|| v.as_str()?.strip_suffix("px")?.parse().ok())
                    .is_some_and(|n| n >= 0.)
            };
            let reason = match key.name() {
                "padding_top" | "padding_bottom" | "margin_top" | "margin_bottom"
                    if !every_value(p, &b, absolute) =>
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

pub(super) fn inspect(
    p: &Plan,
    id: NodesId,
    links: crate::Links,
    count: &mut impl FnMut(String, usize),
) {
    let n = p.node(id);
    let list = n.node_type == NodeType::List as u8;
    let virtualized = list && enabled(p, id);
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
    if n.handlers
        .iter()
        .any(|h| p.handler(h).event == EventKind::Reachend)
        && !virtualized
    {
        count("list.edge-without-window".into(), 1);
    }
    if list && bindings(p, id).any(|b| option(&b, PropId::ListStyle)) {
        count("list.grouped-cells".into(), 1);
    }
    if list {
        box_shape(p, id, virtualized, count);
        row_geometry(p, id, virtualized, count);
    }
    if !virtualized {
        return;
    }
    if let Err(reason) = Options::read(p, id) {
        count(reason.into(), 1);
    }
    let mut outer = p.regions.iter().filter(|r| r.arm.is_none());
    let row = outer
        .next()
        .filter(|r| r.parent == Some(id) && r.kind == RegionKind::Each && r.arms.len == 1);
    let nested_arm_list = n.arm.is_some()
        && links.regions.is_some()
        && p.regions
            .iter()
            .any(|r| r.parent == Some(id) && r.kind == RegionKind::Each && r.arms.len == 1);
    if !nested_arm_list
        && (links.regions.is_none_or(|r| r.kept.is_none())
            || n.arm.is_some()
            || row.is_none()
            || outer.next().is_some()
            || p.nodes.iter().any(|c| c.parent == Some(id)))
    {
        count("list.window-template".into(), 1);
    } else if !nested_arm_list {
        if let Some(arm) = row.and_then(|r| r.arms.iter().next()) {
            if p.nodes
                .iter()
                .filter(|n| n.arm == Some(arm) && n.parent.is_none())
                .count()
                != 1
                || p.regions.iter().any(|r| r.arm == Some(arm))
            {
                count("list.row-regions".into(), 1);
            } else if text_sets_row_height(p, arm) {
                count("list.intrinsic-row-height".into(), 1);
            }
        }
    }
    for b in bindings(p, id) {
        if b.kind == BindingKind::Style
            && b.id == StyleId::Display as u16
            && crate::literal_value(p, &b).is_none_or(|v| v.as_str() != Some("block"))
        {
            count("list.window-axis".into(), 1);
        }
        if b.kind == BindingKind::Style && b.written {
            let style = StyleId::from_bit(u32::from(b.id))
                .map(|id| id.name())
                .unwrap_or("");
            if (style.starts_with("padding_") || matches!(style, "row_gap" | "column_gap"))
                && !crate::literal_value(p, &b).is_some_and(|v| {
                    v.as_number() == Some(0.) || matches!(v.as_str(), Some("0" | "0px" | "normal"))
                })
            {
                count("list.window-insets".into(), 1);
            }
        }
        if [
            PropId::ScrollStart,
            PropId::ScrollRestoration,
            PropId::ScrollFollowEnd,
            PropId::KeepMounted,
            PropId::EstimatedItemWidth,
        ]
        .iter()
        .any(|&id| option(&b, id))
        {
            count("list.window-policy".into(), 1);
        }
    }
}

pub(super) fn repair(missing: &crate::Counts, reason: &mut String) {
    for (key, repair) in [
        (
            "list.window-template",
            "Give the virtualized list one outer keyed loop as its only content. Place the list outside arms and move other outer regions to a separate plan",
        ),
        (
            "list.row-regions",
            "Give each windowed row one stable flow root and move conditional regions outside it",
        ),
        (
            "list.intrinsic-row-height",
            "Give the measured text or its enclosing row a definite row height",
        ),
        (
            "list.grouped-cells",
            "Use an ungrouped list or select the grouped-cell host",
        ),
        ("list.scroll-overflow", "Use auto, scroll or hidden vertical overflow on the eager list so the layout supplies its scroll extent"),
        ("list.eager-cross-size", "Give the eager list or its children a definite positive width when a flex row or a zero width can collapse its scrollable area"),
        ("list.content-alignment", "Start the list content at its block start instead of aligning overflowing rows to the center or end"),
        ("list.collapsing-margin", "Put the vertical spacing inside the row or use a flex parent to contain the list margin"),
        ("list.window-flex-percentage-height", "Give the flex row a fixed height or its descendants fixed height bounds"),
        ("list.row-percentage-height", "Give eager row content fixed height bounds so the row extents add exactly"),
        ("list.row-percentage-inset", "Give vertical padding and margins inside the row fixed point lengths"),
        ("list.row-image", "Use a row with supported content until image layout and publication are available"),
        ("list.row-margin", "Give the outer row nonnegative fixed vertical margins"),
        ("list.row-flex-basis", "Give the outer row a fixed height and leave its flex basis automatic"),
        ("list.row-position", "Keep the outer row in normal flow and position content inside it"),
        ("list.root-inset", "Place the list inside a positioned container and move that container"),
        ("list.root-direction", "Put the right-to-left list inside a full-width container"),
        ("list.percentage-box", "Give the list fixed lengths for percentage flex basis, horizontal flex padding and rounded corners"),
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
