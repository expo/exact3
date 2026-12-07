//! Cell-space tree layout over `ProjectedScene` (`LLP 1210.000`, `LLP 1211`).
//!
//! Lays out `column`, `row`, `card`, `grid`, Client Islands, and all SDUI leaf controls into
//! content-space `CellRect`s using `exact_terminal::measure::wrap_text`.

use crate::leaves::{
    chart_preferred_height, diagram_preferred_height, display_cols, math_preferred_height,
};
use crate::session::TuiSduiSession;
use crate::surface::TerminalIsland;
use crate::theme::TuiSduiTheme;
use exact_sdui_host::{ChartMark, ProjectedNode, ProjectedScene};
use exact_sdui_wire::NodeKind;
use exact_terminal::measure::wrap_text;
use exact_terminal::CellRect;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub(crate) struct LayoutNode {
    pub(crate) node_idx: u16,
    /// Content-space rectangle (relative to top-left `(0, 0)` of the scrollable document).
    pub(crate) rect: CellRect,
    pub(crate) children: Vec<LayoutNode>,
}

pub(crate) fn index_nodes(scene: &ProjectedScene) -> BTreeMap<u16, &ProjectedNode> {
    scene.nodes.iter().map(|n| (n.node_idx, n)).collect()
}

pub(crate) fn build_children_map(scene: &ProjectedScene) -> BTreeMap<u16, Vec<u16>> {
    let mut map: BTreeMap<u16, Vec<u16>> = BTreeMap::new();
    for n in &scene.nodes {
        if let Some(p) = n.parent_idx {
            map.entry(p).or_default().push(n.node_idx);
        }
    }
    map
}

pub(crate) fn root_nodes(scene: &ProjectedScene) -> Vec<u16> {
    let valid: BTreeSet<u16> = scene.nodes.iter().map(|n| n.node_idx).collect();
    scene
        .nodes
        .iter()
        .filter(|n| n.parent_idx.is_none_or(|p| !valid.contains(&p)))
        .map(|n| n.node_idx)
        .collect()
}

pub(crate) fn collect_subtree_texts(
    node_idx: u16,
    by_idx: &BTreeMap<u16, &ProjectedNode>,
    children_map: &BTreeMap<u16, Vec<u16>>,
    out: &mut Vec<String>,
) {
    if let Some(kids) = children_map.get(&node_idx) {
        for &cidx in kids {
            if let Some(n) = by_idx.get(&cidx) {
                let t = display_text(n);
                if !t.is_empty() {
                    out.push(t);
                }
            }
            collect_subtree_texts(cidx, by_idx, children_map, out);
        }
    }
}

pub(crate) fn display_text(node: &ProjectedNode) -> String {
    if !node.text.is_empty() {
        node.text.clone()
    } else if let Some(l) = &node.label {
        l.clone()
    } else if let Some(v) = &node.value {
        v.clone()
    } else {
        String::new()
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_subtree(
    arena_id: u32,
    session: &TuiSduiSession,
    mounted_islands: &BTreeMap<(u16, String, String), Box<dyn TerminalIsland>>,
    by_idx: &BTreeMap<u16, &ProjectedNode>,
    children_map: &BTreeMap<u16, Vec<u16>>,
    node_idx: u16,
    x: i32,
    y: i32,
    avail_w: i32,
) -> LayoutNode {
    let Some(&node) = by_idx.get(&node_idx) else {
        return LayoutNode {
            node_idx,
            rect: CellRect { x, y, w: 0, h: 0 },
            children: Vec::new(),
        };
    };
    let avail_w = avail_w.max(4);
    let preset = TuiSduiTheme::unpack_preset(node.style);
    let kids = children_map
        .get(&node_idx)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    match node.kind {
        NodeKind::Column | NodeKind::Card => {
            let is_card =
                node.kind == NodeKind::Card || TuiSduiTheme::surface_has_border(preset.surface);
            let border = if is_card { 1 } else { 0 };
            let pad_x = TuiSduiTheme::pad_x(preset.padding).max(if is_card { 1 } else { 0 });
            let gap = TuiSduiTheme::gap_y(preset.gap);
            let inner_w = (avail_w - 2 * (border + pad_x)).max(4);
            let mut cy = y + border;
            let mut child_nodes = Vec::with_capacity(kids.len());
            for (i, &cidx) in kids.iter().enumerate() {
                if i > 0 {
                    cy += gap;
                }
                let child = layout_subtree(
                    arena_id,
                    session,
                    mounted_islands,
                    by_idx,
                    children_map,
                    cidx,
                    x + border + pad_x,
                    cy,
                    inner_w,
                );
                cy += child.rect.h;
                child_nodes.push(child);
            }
            let h = (cy - y + border).max(if is_card { 3 } else { 1 });
            LayoutNode {
                node_idx,
                rect: CellRect {
                    x,
                    y,
                    w: avail_w,
                    h,
                },
                children: child_nodes,
            }
        }
        NodeKind::Row => {
            let bordered = TuiSduiTheme::surface_has_border(preset.surface);
            let border = if bordered { 1 } else { 0 };
            let inner_w = (avail_w - 2 * border).max(4);
            if kids.is_empty() {
                return LayoutNode {
                    node_idx,
                    rect: CellRect {
                        x,
                        y,
                        w: avail_w,
                        h: if bordered { 3 } else { 1 },
                    },
                    children: Vec::new(),
                };
            }
            let n = kids.len() as i32;
            let gap = 2i32;
            // Size leaf buttons by their intrinsic display width so long button labels never clip
            // when sibling buttons are shorter and the row still fits horizontally.
            let all_buttons = kids
                .iter()
                .all(|k| by_idx.get(k).is_some_and(|nd| nd.kind == NodeKind::Button));
            if all_buttons {
                let intrinsic: Vec<i32> = kids
                    .iter()
                    .map(|k| {
                        let nd = by_idx[k];
                        let lbl = nd
                            .label
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| {
                                if !nd.text.is_empty() {
                                    nd.text.as_str()
                                } else {
                                    "Action"
                                }
                            });
                        (display_cols(lbl) as i32 + 6).max(8)
                    })
                    .collect();
                let sum_w: i32 = intrinsic.iter().sum::<i32>() + (n - 1) * gap;
                if sum_w <= inner_w {
                    let mut cx = x + border;
                    let mut child_nodes = Vec::with_capacity(kids.len());
                    for (&cidx, w_here) in kids.iter().zip(intrinsic) {
                        let ch = layout_subtree(
                            arena_id,
                            session,
                            mounted_islands,
                            by_idx,
                            children_map,
                            cidx,
                            cx,
                            y + border,
                            w_here,
                        );
                        cx += w_here + gap;
                        child_nodes.push(ch);
                    }
                    return LayoutNode {
                        node_idx,
                        rect: CellRect {
                            x,
                            y,
                            w: avail_w,
                            h: 1 + 2 * border,
                        },
                        children: child_nodes,
                    };
                }
            }
            let gap = 1i32;
            if inner_w < n * 10 + (n - 1) * gap {
                let mut cy = y + border;
                let mut child_nodes = Vec::with_capacity(kids.len());
                for (i, &cidx) in kids.iter().enumerate() {
                    if i > 0 {
                        cy += 1;
                    }
                    let ch = layout_subtree(
                        arena_id,
                        session,
                        mounted_islands,
                        by_idx,
                        children_map,
                        cidx,
                        x + border,
                        cy,
                        inner_w,
                    );
                    cy += ch.rect.h;
                    child_nodes.push(ch);
                }
                return LayoutNode {
                    node_idx,
                    rect: CellRect {
                        x,
                        y,
                        w: avail_w,
                        h: (cy - y + border).max(1),
                    },
                    children: child_nodes,
                };
            }
            let col_w = ((inner_w - (n - 1) * gap) / n).max(4);
            let mut cx = x + border;
            let mut max_h = 1i32;
            let mut child_nodes = Vec::with_capacity(kids.len());
            for (i, &cidx) in kids.iter().enumerate() {
                let w_here = if i + 1 == kids.len() {
                    (x + border + inner_w - cx).max(col_w)
                } else {
                    col_w
                };
                let ch = layout_subtree(
                    arena_id,
                    session,
                    mounted_islands,
                    by_idx,
                    children_map,
                    cidx,
                    cx,
                    y + border,
                    w_here,
                );
                max_h = max_h.max(ch.rect.h);
                cx += w_here + gap;
                child_nodes.push(ch);
            }
            LayoutNode {
                node_idx,
                rect: CellRect {
                    x,
                    y,
                    w: avail_w,
                    h: max_h + 2 * border,
                },
                children: child_nodes,
            }
        }
        NodeKind::Grid => {
            let cols_n = if avail_w >= 48 && kids.len() >= 2 {
                2
            } else {
                1
            };
            let gap = 1i32;
            let col_w = ((avail_w - (cols_n - 1) * gap) / cols_n).max(8);
            let mut cy = y;
            let mut child_nodes = Vec::with_capacity(kids.len());
            for chunk in kids.chunks(cols_n as usize) {
                let mut row_h = 1i32;
                for (ci, &cidx) in chunk.iter().enumerate() {
                    let cx = x + ci as i32 * (col_w + gap);
                    let ch = layout_subtree(
                        arena_id,
                        session,
                        mounted_islands,
                        by_idx,
                        children_map,
                        cidx,
                        cx,
                        cy,
                        col_w,
                    );
                    row_h = row_h.max(ch.rect.h);
                    child_nodes.push(ch);
                }
                cy += row_h + 1;
            }
            let h = (cy - y).saturating_sub(1).max(1);
            LayoutNode {
                node_idx,
                rect: CellRect {
                    x,
                    y,
                    w: avail_w,
                    h,
                },
                children: child_nodes,
            }
        }
        NodeKind::ComponentIsland => {
            if let Some((comp, slot)) = &node.island {
                if let Some(inst) =
                    mounted_islands.get(&(node.node_idx, comp.clone(), slot.clone()))
                {
                    return LayoutNode {
                        node_idx,
                        rect: CellRect {
                            x,
                            y,
                            w: avail_w,
                            h: inst.min_height().max(3),
                        },
                        children: Vec::new(),
                    };
                }
            }
            // When an unregistered island degraded cleanly to an explicit server fallback sibling,
            // its own shell has `island == None`, no children, and empty text: collapse to 0 rows.
            if node.island.is_none() && kids.is_empty() && node.text.is_empty() {
                return LayoutNode {
                    node_idx,
                    rect: CellRect {
                        x,
                        y,
                        w: avail_w,
                        h: 0,
                    },
                    children: Vec::new(),
                };
            }
            let inner_w = (avail_w - 4).max(4);
            let mut cy = y + 2;
            let mut child_nodes = Vec::with_capacity(kids.len());
            for &cidx in kids {
                let ch = layout_subtree(
                    arena_id,
                    session,
                    mounted_islands,
                    by_idx,
                    children_map,
                    cidx,
                    x + 2,
                    cy,
                    inner_w,
                );
                cy += ch.rect.h;
                child_nodes.push(ch);
            }
            LayoutNode {
                node_idx,
                rect: CellRect {
                    x,
                    y,
                    w: avail_w,
                    h: (cy - y + 1).max(3),
                },
                children: child_nodes,
            }
        }
        NodeKind::Text => {
            let text = display_text(node);
            let pad = TuiSduiTheme::pad_x(preset.padding);
            let wrap_w = (avail_w - 2 * pad).max(4) as usize;
            let lines = wrap_text(&text, Some(wrap_w), false);
            LayoutNode {
                node_idx,
                rect: CellRect {
                    x,
                    y,
                    w: avail_w,
                    h: (lines.len() as i32).max(1),
                },
                children: Vec::new(),
            }
        }
        NodeKind::Kpi => LayoutNode {
            node_idx,
            rect: CellRect {
                x,
                y,
                w: avail_w,
                h: if node.label.is_some() && node.value.is_some() {
                    4
                } else {
                    3
                },
            },
            children: Vec::new(),
        },
        NodeKind::Chart => {
            let mark = node
                .chart
                .and_then(|c| ChartMark::from_u8(c.mark))
                .unwrap_or(ChartMark::Line);
            LayoutNode {
                node_idx,
                rect: CellRect {
                    x,
                    y,
                    w: avail_w,
                    h: chart_preferred_height(mark),
                },
                children: Vec::new(),
            }
        }
        NodeKind::Math => {
            let ast = session.raw_math_ast(arena_id, node.node_idx);
            LayoutNode {
                node_idx,
                rect: CellRect {
                    x,
                    y,
                    w: avail_w,
                    h: math_preferred_height(ast.as_ref()),
                },
                children: Vec::new(),
            }
        }
        NodeKind::Diagram => {
            let scene = session.lower_leaf_scene(arena_id, node.node_idx, 12.0).ok();
            LayoutNode {
                node_idx,
                rect: CellRect {
                    x,
                    y,
                    w: avail_w,
                    h: diagram_preferred_height(scene.as_ref()),
                },
                children: Vec::new(),
            }
        }
        NodeKind::PreviewCard => LayoutNode {
            node_idx,
            rect: CellRect {
                x,
                y,
                w: avail_w,
                h: 4,
            },
            children: Vec::new(),
        },
        NodeKind::Button
        | NodeKind::Slider
        | NodeKind::Switch
        | NodeKind::Input
        | NodeKind::DeferredSlot
        | NodeKind::Select
        | NodeKind::Tabs
        | NodeKind::TableView
        | NodeKind::Each => LayoutNode {
            node_idx,
            rect: CellRect {
                x,
                y,
                w: avail_w,
                h: 1,
            },
            children: Vec::new(),
        },
    }
}
