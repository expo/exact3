//! Bottom-up scrollable overflow computation for `Tree::run_exact_layout`.
use super::geometry::{MaybeResolve, Rect, ResolveOrZero, Size};
use super::leaf::is_scroll_overflow;
use super::style::{Direction, Display, Overflow, Position};
use super::tree::{NodeData, NodeId};
use exact_layout as el;
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub(super) struct FragResult {
    pub(super) abs_x: f32,
    pub(super) abs_y: f32,
    pub(super) size: Size<f32>,
    pub(super) padding: Rect<f32>,
    pub(super) border: Rect<f32>,
    pub(super) overflow: Rect<f32>,
    pub(super) parent_width: Option<f32>,
    pub(super) parent_height: Option<f32>,
    pub(super) proof: el::HeightProof,
    pub(super) baseline: Option<f32>,
    pub(super) order: u32,
}

/// Populate `FragResult::overflow` bottom-up so scroll containers include
/// in-flow end padding (excluding relative offsets), non-scrolling containers
/// report children's actual extent, and empty non-scrolling boxes report zero.
pub(super) fn populate_overflow<'a, C: 'a>(
    root: NodeId,
    get_node: impl Fn(NodeId) -> Option<&'a NodeData<C>>,
    results: &mut HashMap<NodeId, FragResult>,
    calc_resolver: fn(*const (), f32) -> f32,
) {
    let mut post_order: Vec<NodeId> = Vec::new();
    {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if results.contains_key(&id) {
                post_order.push(id);
                if let Some(n) = get_node(id) {
                    for &c in &n.children {
                        stack.push(c);
                    }
                }
            }
        }
    }
    let mut computed: HashMap<NodeId, Rect<f32>> = HashMap::new();
    for id in post_order.into_iter().rev() {
        let Some(data) = get_node(id) else {
            continue;
        };
        let Some(res) = results.get(&id).copied() else {
            continue;
        };
        let is_leaf = data.children.is_empty() && data.context.is_some();
        if is_leaf || data.style.rare.multicol.and_then(|m| m.overflow).is_some() {
            computed.insert(id, res.overflow);
            continue;
        }
        if data.children.is_empty() {
            let is_scroll = is_scroll_overflow(data.style.overflow.x)
                || is_scroll_overflow(data.style.overflow.y);
            let ov = if is_scroll {
                Rect {
                    left: 0.0,
                    top: 0.0,
                    right: res.padding.horizontal_axis_sum(),
                    bottom: res.padding.vertical_axis_sum(),
                }
            } else {
                Rect::ZERO
            };
            computed.insert(id, ov);
            continue;
        }
        let is_scroll =
            is_scroll_overflow(data.style.overflow.x) || is_scroll_overflow(data.style.overflow.y);
        let is_rtl = data.style.direction == Direction::Rtl;
        let parent_area_w = (res.size.width - res.border.horizontal_axis_sum()).max(0.0);
        let mut acc = Rect::ZERO;
        let mut in_flow_boxes = Rect::ZERO;
        let mut has_in_flow = false;
        for &child in &data.children {
            let Some(cdata) = get_node(child) else {
                continue;
            };
            let Some(cres) = results.get(&child).copied() else {
                continue;
            };
            if cdata.style.display == Display::None {
                continue;
            }
            let child_ov = computed.get(&child).copied().unwrap_or(cres.overflow);
            let cx = cres.abs_x - res.abs_x;
            let cy = cres.abs_y - res.abs_y;
            let from_border_x = cx - res.border.left;
            let from_border_y = cy - res.border.top;
            let lx = if is_rtl {
                parent_area_w - from_border_x - cres.size.width
            } else {
                from_border_x
            };
            let ly = from_border_y;
            let child_scroll = is_scroll_overflow(cdata.style.overflow.x)
                || is_scroll_overflow(cdata.style.overflow.y);
            let prop_x = !child_scroll && cdata.style.overflow.x == Overflow::Visible;
            let prop_y = !child_scroll && cdata.style.overflow.y == Overflow::Visible;
            let end_w = if prop_x {
                cres.size.width.max(child_ov.right)
            } else {
                cres.size.width
            };
            let end_h = if prop_y {
                cres.size.height.max(child_ov.bottom)
            } else {
                cres.size.height
            };
            if end_w > 0.0 && end_h > 0.0 {
                let start_x = if prop_x { child_ov.left.min(0.0) } else { 0.0 };
                let start_y = if prop_y { child_ov.top.min(0.0) } else { 0.0 };
                let contrib = Rect {
                    left: lx + start_x,
                    right: lx + end_w,
                    top: ly + start_y,
                    bottom: ly + end_h,
                };
                if !(is_scroll && (contrib.right <= 0.0 || contrib.bottom <= 0.0)) {
                    acc = Rect {
                        left: acc.left.min(contrib.left),
                        top: acc.top.min(contrib.top),
                        right: acc.right.max(contrib.right),
                        bottom: acc.bottom.max(contrib.bottom),
                    };
                }
            }
            if is_scroll && cdata.style.position != Position::Absolute {
                let cm = cdata
                    .style
                    .margin
                    .resolve_or_zero(cres.parent_width, calc_resolver);
                let (m_start, m_end) = if is_rtl {
                    (cm.right, cm.left)
                } else {
                    (cm.left, cm.right)
                };
                let (ux, uy) = if cdata.style.position == Position::Relative {
                    let left = cdata
                        .style
                        .inset
                        .left
                        .maybe_resolve(cres.parent_width, calc_resolver);
                    let right = cdata
                        .style
                        .inset
                        .right
                        .maybe_resolve(cres.parent_width, calc_resolver);
                    let top = cdata
                        .style
                        .inset
                        .top
                        .maybe_resolve(cres.parent_height, calc_resolver);
                    let bottom = cdata
                        .style
                        .inset
                        .bottom
                        .maybe_resolve(cres.parent_height, calc_resolver);
                    let dx = match (data.style.direction, left, right) {
                        (Direction::Ltr, Some(l), _) => l,
                        (Direction::Ltr, None, Some(r)) => -r,
                        (Direction::Rtl, _, Some(r)) => -r,
                        (Direction::Rtl, Some(l), None) => l,
                        _ => 0.0,
                    };
                    let dy = match (top, bottom) {
                        (Some(t), _) => t,
                        (None, Some(b)) => -b,
                        _ => 0.0,
                    };
                    let raw_x = cx - dx - res.border.left;
                    let raw_y = cy - dy - res.border.top;
                    (
                        if is_rtl {
                            parent_area_w - raw_x - cres.size.width
                        } else {
                            raw_x
                        },
                        raw_y,
                    )
                } else {
                    (lx, ly)
                };
                let mb = Rect {
                    left: ux - m_start,
                    right: ux + cres.size.width + m_end,
                    top: uy - cm.top,
                    bottom: uy + cres.size.height + cm.bottom,
                };
                if has_in_flow {
                    in_flow_boxes = Rect {
                        left: in_flow_boxes.left.min(mb.left),
                        top: in_flow_boxes.top.min(mb.top),
                        right: in_flow_boxes.right.max(mb.right),
                        bottom: in_flow_boxes.bottom.max(mb.bottom),
                    };
                } else {
                    in_flow_boxes = mb;
                    has_in_flow = true;
                }
            }
        }
        if is_scroll {
            let end_pad_w = if is_rtl {
                res.padding.left
            } else {
                res.padding.right
            };
            let end_pad_h = res.padding.bottom;
            if has_in_flow {
                acc = Rect {
                    left: acc.left.min(in_flow_boxes.left),
                    top: acc.top.min(in_flow_boxes.top),
                    right: acc.right.max(in_flow_boxes.right + end_pad_w),
                    bottom: acc.bottom.max(in_flow_boxes.bottom + end_pad_h),
                };
            } else {
                acc = Rect {
                    left: acc.left.min(0.0),
                    top: acc.top.min(0.0),
                    right: acc.right.max(res.padding.horizontal_axis_sum()),
                    bottom: acc.bottom.max(res.padding.vertical_axis_sum()),
                };
            }
        }
        computed.insert(id, acc);
    }
    for (id, ov) in computed {
        if let Some(r) = results.get_mut(&id) {
            r.overflow = ov;
        }
    }
}
