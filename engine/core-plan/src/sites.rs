//! Static publications in the same mount order as the session.
use crate::catalog;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use crate::vocab::{NodeType, PropId};
use exact_core::layout_seam::LayoutKind;
use exact_plan::{BindingKind, EventKind, NodesId, Opcode, Plan, StrId};

/// A site's enclosing node: its parent, else the parent of its arm's region.
pub(super) fn enclosing(p: &Plan, n: NodesId) -> Option<NodesId> {
    let node = p.node(n);
    if node.parent.is_some() {
        return node.parent;
    }
    let mut arm = node.arm;
    while let Some(a) = arm {
        let region = p.region(p.arm(a).region);
        if region.parent.is_some() {
            return region.parent;
        }
        arm = region.arm;
    }
    None
}

#[derive(Copy, Clone, Default)]
pub struct Site {
    pub declaration: u32,
    pub node_type: u8,
    /// The literal control type, as the plan's string.
    pub control: Option<StrId>,
    pub root: bool,
    pub clips: bool,
    pub placeholder_colour: Option<[u32; 2]>,
    pub press: bool,
}
impl Site {
    /// The site with the product's style and clip links; admission through the same
    /// links has refused a plan that needs one the product lacks.
    pub fn with_styles(
        p: &Plan,
        id: exact_plan::NodesId,
        styles: Option<crate::StyleLink>,
        clips: Option<crate::ClipUnit>,
    ) -> Self {
        let node = p.node(id);
        Self {
            declaration: id.0,
            node_type: node.node_type,
            clips: axes(clips, p, &node)[0],
            placeholder_colour: node
                .bindings
                .iter()
                .map(|id| p.binding(id))
                .filter(|b| {
                    b.kind == BindingKind::Style
                        && b.id == crate::vocab::StyleId::PlaceholderColor as u16
                })
                .last()
                .and_then(|b| {
                    let id = crate::direct(p.code(b.expr), Opcode::Str)?;
                    match styles?(p, &b, &exact_plan::Value::str(p.str(StrId(id))))? {
                        crate::Declaration::PlaceholderColour(pair) => Some(pair),
                        _ => None,
                    }
                }),
            root: node.parent.is_none() && node.arm.is_none(),
            press: node
                .handlers
                .iter()
                .any(|id| p.handler(id).event == EventKind::Press),
            control: literal_prop(p, &node, PropId::Type),
        }
    }

    /// The literal control type, read from the plan the site was made from.
    pub fn control<'p>(&self, p: &'p Plan) -> Option<&'p str> {
        self.control.map(|id| p.str(id))
    }
}

pub(super) fn literal_prop(p: &Plan, node: &exact_plan::NodesRow, prop: PropId) -> Option<StrId> {
    node.bindings
        .iter()
        .map(|id| p.binding(id))
        .filter(|b| b.kind == BindingKind::Prop && b.id == prop as u16)
        .last()
        .and_then(|b| crate::direct(p.code(b.expr), Opcode::Str))
        .map(StrId)
}
/// A pressable that may lay out as a button box: any pressable without a literal
/// destination. One with a computed destination starts as a button box and switches to
/// `LayoutKind::Link` whenever `href` is set.
pub fn button_box(p: &Plan, n: &exact_plan::NodesRow) -> bool {
    n.node_type == NodeType::Pressable as u8 && literal_prop(p, n, PropId::Href).is_none()
}
pub(super) fn dialog_block(p: &Plan, n: &exact_plan::NodesRow) -> bool {
    n.node_type == NodeType::View as u8
        && literal_prop(p, n, PropId::SemanticTag).is_some_and(|id| p.str(id) == "dialog")
}
pub(super) fn popover_block(p: &Plan, n: &exact_plan::NodesRow) -> bool {
    if n.node_type != NodeType::View as u8 || literal_prop(p, n, PropId::Popover).is_none() {
        return false;
    }
    let sticky = n
        .bindings
        .iter()
        .map(|id| p.binding(id))
        .filter(|b| {
            b.written
                && b.kind == BindingKind::Style
                && b.id == crate::vocab::StyleId::PositionType as u16
        })
        .last()
        .and_then(|b| crate::direct(p.code(b.expr), Opcode::Str))
        .is_some_and(|s| p.str(StrId(s)) == "sticky");
    !sticky
}
pub(crate) fn table_part(p: &Plan, n: &exact_plan::NodesRow) -> Option<LayoutKind> {
    if n.node_type != NodeType::View as u8 {
        return None;
    }
    let tag = literal_prop(p, n, PropId::SemanticTag)?;
    Some(match p.str(tag) {
        "table" => LayoutKind::Table,
        "caption" => LayoutKind::TableCaption,
        "thead" => LayoutKind::TableHead,
        "tbody" => LayoutKind::TableBody,
        "tfoot" => LayoutKind::TableFoot,
        "tr" => LayoutKind::TableRow,
        "th" | "td" => LayoutKind::TableCell,
        _ => return None,
    })
}
pub(super) fn form_control(p: &Plan, n: &exact_plan::NodesRow) -> Option<LayoutKind> {
    if n.node_type != NodeType::Control as u8 {
        return None;
    }
    let ty = literal_prop(p, n, PropId::Type).map(|id| p.str(id));
    let role = literal_prop(p, n, PropId::AccessibilityRole).map(|id| p.str(id));
    Some(match ty {
        Some("button" | "progress") => return None,
        Some("file") => LayoutKind::File,
        Some("select") => LayoutKind::Select,
        Some("range") => LayoutKind::Range,
        Some("date") => LayoutKind::Date,
        Some("time") => LayoutKind::Time,
        Some("datetime-local") => LayoutKind::DateTimeLocal,
        Some("radio") => LayoutKind::Checkbox,
        _ if role == Some("switch") => LayoutKind::Switch,
        _ => LayoutKind::Checkbox,
    })
}

pub(super) fn button(p: &Plan, n: &exact_plan::NodesRow) -> bool {
    n.node_type == NodeType::Control as u8
        && literal_prop(p, n, PropId::Type).is_some_and(|id| p.str(id) == "button")
}
/// Whether a `Control` with `type="progress"` has a statically fixed progress kind:
/// `Progress` when neither `value` nor `start` is bound, `ProgressBar` when one is bound
/// without `Opcode::None` (so it cannot toggle between determinate and indeterminate at
/// runtime).
pub(super) fn progress(p: &Plan, n: &exact_plan::NodesRow) -> Option<LayoutKind> {
    if n.node_type != NodeType::Control as u8
        || !literal_prop(p, n, PropId::Type).is_some_and(|id| p.str(id) == "progress")
    {
        return None;
    }
    let mut determinate = false;
    for b in n.bindings.iter().map(|id| p.binding(id)) {
        if b.kind == BindingKind::Prop
            && (b.id == PropId::Value as u16 || b.id == PropId::Start as u16)
        {
            if may_emit_none(p.code(b.expr)) {
                return None;
            }
            determinate = true;
        }
    }
    Some(if determinate {
        LayoutKind::ProgressBar
    } else {
        LayoutKind::Progress
    })
}

/// A `progress` written with `start` or `end` is timed: the reference's clock shows the
/// live fraction of the interval while both instants make one, and clears both otherwise.
/// The core keeps no such clock, so each is refused by name.
pub(super) fn timed_progress(
    p: &Plan,
    n: &exact_plan::NodesRow,
    missing: &mut impl FnMut(String, usize),
) {
    if n.node_type != NodeType::Control as u8
        || !literal_prop(p, n, PropId::Type).is_some_and(|id| p.str(id) == "progress")
    {
        return;
    }
    for b in n.bindings.iter().map(|id| p.binding(id)) {
        for (prop, key) in [(PropId::Start, "start"), (PropId::End, "end")] {
            if b.kind == BindingKind::Prop && b.id == prop as u16 {
                missing(format!("value.prop.{key}"), 1);
            }
        }
    }
}

fn may_emit_none(mut code: &[u8]) -> bool {
    use exact_plan::Operand;
    while let Some((&tag, rest)) = code.split_first() {
        let Some(op) = Opcode::from_wire(tag) else {
            return true;
        };
        if op == Opcode::None {
            return true;
        }
        code = rest;
        for operand in op.operands() {
            let width = match operand {
                Operand::U8 | Operand::Enum(_) => 1,
                Operand::U16 => 2,
                Operand::U32 | Operand::Str | Operand::Idx(_) => 4,
                Operand::F64 => 8,
            };
            if code.len() < width {
                return true;
            }
            code = &code[width..];
        }
    }
    false
}

/// Whether the node's clipping needs the clip lowering: a scroll view, or an
/// overflow declaration on any node.
pub fn needs_clips(p: &Plan, n: &exact_plan::NodesRow) -> bool {
    use crate::vocab::{NodeType, StyleId};
    NodeType::ALL
        .iter()
        .any(|ty| *ty as u16 == u16::from(n.node_type) && ty.scrolls_by_default())
        || n.bindings.iter().map(|id| p.binding(id)).any(|b| {
            b.kind == BindingKind::Style
                && (b.id == StyleId::OverflowX as u16 || b.id == StyleId::OverflowY as u16)
        })
}

/// The clipped axes through the product's clip link; a node that needs none clips nothing.
pub(super) fn axes(
    clips: Option<crate::ClipUnit>,
    p: &Plan,
    n: &exact_plan::NodesRow,
) -> [bool; 2] {
    clips.map_or([false; 2], |unit| (unit.axes)(p, n))
}

// Scroll input takes the horizontal extent of a flex row. A literal hidden Y
// keeps the published clip on both axes for either scrolling X keyword.
pub(super) fn horizontal_port<const SELECT: u32>(p: &Plan, id: NodesId) -> bool {
    use crate::vocab::StyleId;
    let n = p.node(id);
    match NodeType::from_wire(n.node_type) {
        Some(NodeType::ScrollView) => {}
        Some(NodeType::List) if SELECT & crate::LISTS != 0 && !crate::lists::enabled(p, id) => {}
        _ => return false,
    }
    [
        (StyleId::Display, "flex"),
        (StyleId::FlexDirection, "row"),
        (StyleId::OverflowY, "hidden"),
    ]
    .into_iter()
    .all(|(key, word)| {
        let mut rows = n
            .bindings
            .iter()
            .map(|id| p.binding(id))
            .filter(|b| b.kind == BindingKind::Style && b.id == key as u16);
        rows.next()
            .and_then(|b| crate::direct(p.code(b.expr), Opcode::Str))
            .is_some_and(|id| p.str(StrId(id)) == word)
            && rows.next().is_none()
    })
}

/// Resolve the two authored axes with the kernel rule and the scroll node's default.
pub(super) fn clip_axes(p: &Plan, n: &exact_plan::NodesRow) -> [bool; 2] {
    use crate::vocab::{NodeType, Overflow, StyleId};
    let scroll = NodeType::from_wire(n.node_type).is_some_and(|ty| ty.scrolls_by_default());
    let mut axes = [
        Overflow::Visible,
        if scroll {
            Overflow::Auto
        } else {
            Overflow::Visible
        },
    ];
    for id in n.bindings.iter() {
        let b = p.binding(id);
        if b.kind != BindingKind::Style
            || !(b.id == StyleId::OverflowX as u16 || b.id == StyleId::OverflowY as u16)
        {
            continue;
        }
        if let Some(v) = crate::direct(p.code(b.expr), Opcode::Str)
            .and_then(|id| Overflow::from_name(p.str(StrId(id))))
        {
            axes[usize::from(b.id == StyleId::OverflowY as u16)] = v;
        }
    }
    let [x, y] = axes;
    [
        x.computed(y) != Overflow::Visible,
        y.computed(x) != Overflow::Visible,
    ]
}

/// The kind a node mounts as, before a text binding is read: a native button, a
/// button box, or the kind its node type lowers to.
pub(super) fn selected_layout_kind<const LISTS: bool, const ROWS: u32>(
    p: &Plan,
    n: &exact_plan::NodesRow,
) -> Option<LayoutKind> {
    if crate::sites::button(p, n) {
        return Some(LayoutKind::Button);
    }
    if let Some(kind) = crate::sites::progress(p, n) {
        return Some(kind);
    }
    if let Some(kind) = crate::sites::form_control(p, n) {
        return Some(kind);
    }
    if crate::sites::button_box(p, n) {
        return Some(LayoutKind::ButtonBox);
    }
    if crate::sites::dialog_block(p, n) {
        return Some(LayoutKind::Dialog);
    }
    if crate::sites::popover_block(p, n) {
        return Some(LayoutKind::Popover);
    }
    if let Some(kind) = crate::sites::table_part(p, n) {
        return Some(kind);
    }
    let key = super::ordinal("node", catalog::NODES, n.node_type.into());
    let rule = crate::support::lookup(&key)
        .or_else(|| {
            if p.surface == "terminal" && key == "node.Image" {
                Some(crate::support::Lower::Node(LayoutKind::Container))
            } else if (crate::IMAGE_NODES || ROWS & crate::IMAGES != 0) && key == "node.Image" {
                Some(crate::support::Lower::Node(LayoutKind::Image))
            } else {
                None
            }
        })
        .or_else(|| {
            if LISTS {
                crate::lists::lookup(&key)
            } else {
                None
            }
        });
    match rule {
        Some(crate::support::Lower::Node(kind)) => Some(kind),
        _ if ROWS & crate::CONTROLS != 0 => Some(LayoutKind::Container),
        _ => None,
    }
}
