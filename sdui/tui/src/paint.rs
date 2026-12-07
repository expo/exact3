//! Cell-grid painter for laid-out `ProjectedScene` nodes (`LLP 1210.000`, `LLP 1211`).
//!
//! Paints all 16 SDUI node kinds with `SPT1` Forma styling and records post-flush armed
//! interactive hit rects (`HitEntry`) for keyboard and mouse dispatch.

use crate::layout::{display_text, LayoutNode};
use crate::leaves::{
    display_cols, draw_box_border, paint_chart_leaf, paint_diagram_leaf, paint_math_leaf, put_str,
    GraphicsMode,
};
use crate::session::TuiSduiSession;
use crate::surface::TerminalIsland;
use crate::theme::TuiSduiTheme;
use exact_sdui_host::{ChartVectorLowering, ProjectedNode};
use exact_sdui_wire::NodeKind;
use exact_terminal::measure::wrap_text;
use exact_terminal::{CellRect, Grid, Style};
use std::collections::{BTreeMap, BTreeSet};

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Clone, Debug)]
pub(crate) struct HitEntry {
    pub(crate) node_idx: u16,
    pub(crate) kind: NodeKind,
    pub(crate) rect: CellRect,
    pub(crate) track_rect: CellRect,
    pub(crate) chart_point_count: usize,
}

pub(crate) struct PaintState<'a> {
    pub(crate) arena_id: u32,
    pub(crate) focused_node: Option<u16>,
    pub(crate) graphics: GraphicsMode,
    pub(crate) spinner_tick: usize,
    pub(crate) chart_scrub: &'a BTreeMap<u16, usize>,
    pub(crate) input_carets: &'a BTreeMap<u16, usize>,
    pub(crate) mounted_islands: &'a BTreeMap<(u16, String, String), Box<dyn TerminalIsland>>,
    pub(crate) armed_nodes: &'a mut BTreeSet<u16>,
    pub(crate) hits: &'a mut Vec<HitEntry>,
}

pub(crate) fn paint_refusal_banner(
    msg: &str,
    clip: CellRect,
    grid: &mut Grid,
    theme: &TuiSduiTheme,
) {
    let h = 3.min(clip.h);
    let br = CellRect {
        x: clip.x,
        y: clip.y,
        w: clip.w,
        h,
    };
    let bstyle = Style {
        fg: Some(theme.fg_danger),
        bg: Some(theme.bg_danger_soft),
        bold: true,
        ..Style::default()
    };
    draw_box_border(grid, br, clip, bstyle, Some(theme.bg_danger_soft));
    let ty = if h >= 3 { br.y + 1 } else { br.y };
    put_str(grid, br.x + 2, ty, msg, bstyle, clip);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_node(
    state: &mut PaintState<'_>,
    session: &TuiSduiSession,
    by_idx: &BTreeMap<u16, &ProjectedNode>,
    charts: &[ChartVectorLowering],
    ln: &LayoutNode,
    ox: i32,
    oy: i32,
    clip: CellRect,
    grid: &mut Grid,
    theme: &TuiSduiTheme,
) {
    let Some(&node) = by_idx.get(&ln.node_idx) else {
        return;
    };
    let screen_r = CellRect {
        x: ox + ln.rect.x,
        y: oy + ln.rect.y,
        w: ln.rect.w,
        h: ln.rect.h,
    };
    let visible = screen_r.intersect(clip);
    let focused = state.focused_node == Some(node.node_idx);
    let preset = TuiSduiTheme::unpack_preset(node.style);

    match node.kind {
        NodeKind::Column | NodeKind::Row | NodeKind::Card | NodeKind::Grid => {
            let is_card =
                node.kind == NodeKind::Card || TuiSduiTheme::surface_has_border(preset.surface);
            let bg = theme
                .surface_bg(preset.surface)
                .or_else(|| (node.kind == NodeKind::Card).then_some(theme.bg_card));
            if is_card {
                let bstyle = Style {
                    fg: Some(theme.border),
                    bg,
                    ..Style::default()
                };
                draw_box_border(grid, screen_r, clip, bstyle, bg);
            } else if let Some(fill) = bg {
                grid.fill(screen_r, clip, fill);
            }
            for ch in &ln.children {
                paint_node(
                    state, session, by_idx, charts, ch, ox, oy, clip, grid, theme,
                );
            }
        }
        NodeKind::ComponentIsland => {
            if let Some((comp, slot)) = &node.island {
                let key = (node.node_idx, comp.clone(), slot.clone());
                if let Some(inst) = state.mounted_islands.get(&key) {
                    if visible.w > 0 && visible.h > 0 {
                        inst.render(screen_r, clip, grid, focused, theme);
                        state.armed_nodes.insert(node.node_idx);
                        state.hits.push(HitEntry {
                            node_idx: node.node_idx,
                            kind: NodeKind::ComponentIsland,
                            rect: visible,
                            track_rect: visible,
                            chart_point_count: 0,
                        });
                    }
                    return;
                }
            }
            if node.island.is_none() && ln.children.is_empty() && node.text.is_empty() {
                return;
            }
            let bstyle = Style {
                fg: Some(theme.fg_warning),
                bg: Some(theme.bg_subtle),
                ..Style::default()
            };
            draw_box_border(grid, screen_r, clip, bstyle, Some(theme.bg_subtle));
            let title = if let Some((comp, _)) = &node.island {
                format!("Fallback ({comp})")
            } else if !node.text.is_empty() {
                node.text.clone()
            } else {
                "Component Fallback".into()
            };
            put_str(
                grid,
                screen_r.x + 2,
                screen_r.y + 1,
                &title,
                Style {
                    fg: Some(theme.fg_warning),
                    bg: Some(theme.bg_subtle),
                    bold: true,
                    ..Style::default()
                },
                clip,
            );
            for ch in &ln.children {
                paint_node(
                    state, session, by_idx, charts, ch, ox, oy, clip, grid, theme,
                );
            }
        }
        NodeKind::Text => {
            if visible.w <= 0 || visible.h <= 0 {
                return;
            }
            let style = theme.text_style(node.style);
            if let Some(bg) = style.bg {
                grid.fill(screen_r, clip, bg);
            }
            let pad = TuiSduiTheme::pad_x(preset.padding);
            let wrap_w = (screen_r.w - 2 * pad).max(4) as usize;
            let lines = wrap_text(&display_text(node), Some(wrap_w), false);
            for (i, line) in lines.iter().enumerate() {
                let y = screen_r.y + i as i32;
                if y < clip.y || y >= clip.y + clip.h {
                    continue;
                }
                let mut x = screen_r.x + pad;
                for g in &line.glyphs {
                    if x + g.cols as i32 > clip.x + clip.w {
                        break;
                    }
                    grid.put(x, y, &g.text, g.cols, style, clip);
                    x += g.cols as i32;
                }
            }
        }
        NodeKind::Kpi => {
            if visible.w <= 0 || visible.h <= 0 {
                return;
            }
            let bg = theme
                .surface_bg(preset.surface)
                .unwrap_or(theme.bg_accent_soft);
            let accent = if preset.tone != 0 {
                theme.tone_fg(preset.tone)
            } else {
                theme.fg_accent
            };
            let bstyle = Style {
                fg: Some(accent),
                bg: Some(bg),
                ..Style::default()
            };
            draw_box_border(grid, screen_r, clip, bstyle, Some(bg));
            let val = node
                .value
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(node.text.as_str());
            if let Some(lbl) = node.label.as_deref().filter(|s| !s.is_empty() && *s != val) {
                put_str(
                    grid,
                    screen_r.x + 2,
                    screen_r.y + 1,
                    lbl,
                    Style {
                        fg: Some(theme.fg_muted),
                        bg: Some(bg),
                        faint: true,
                        ..Style::default()
                    },
                    clip,
                );
                put_str(
                    grid,
                    screen_r.x + 2,
                    screen_r.y + 2,
                    val,
                    Style {
                        fg: Some(accent),
                        bg: Some(bg),
                        bold: true,
                        ..Style::default()
                    },
                    clip,
                );
            } else {
                put_str(
                    grid,
                    screen_r.x + 2,
                    screen_r.y + 1,
                    val,
                    Style {
                        fg: Some(accent),
                        bg: Some(bg),
                        bold: true,
                        ..Style::default()
                    },
                    clip,
                );
            }
        }
        NodeKind::Button => {
            if visible.w <= 0 || visible.h <= 0 {
                return;
            }
            let lbl = node
                .label
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if !node.text.is_empty() {
                        node.text.as_str()
                    } else {
                        "Action"
                    }
                });
            let pill = if focused {
                format!("▸ [ {lbl} ]")
            } else {
                format!("  [ {lbl} ]")
            };
            let mut style = theme.text_style(node.style);
            style.bold = true;
            if focused {
                style.fg = Some(theme.fg_inverse);
                style.bg = Some(theme.fg_accent);
            } else {
                style.bg = style.bg.or(Some(theme.bg_subtle));
            }
            let pill_w = (display_cols(&pill) as i32).min(screen_r.w);
            let hit_r = CellRect {
                x: screen_r.x,
                y: screen_r.y,
                w: pill_w,
                h: 1,
            }
            .intersect(clip);
            put_str(grid, screen_r.x, screen_r.y, &pill, style, clip);
            if hit_r.w > 0 && hit_r.h > 0 {
                state.armed_nodes.insert(node.node_idx);
                state.hits.push(HitEntry {
                    node_idx: node.node_idx,
                    kind: NodeKind::Button,
                    rect: hit_r,
                    track_rect: hit_r,
                    chart_point_count: 0,
                });
            }
        }
        NodeKind::Slider => {
            if visible.w <= 0 || visible.h <= 0 {
                return;
            }
            let min = node.min.unwrap_or(0.0);
            let max = node.max.unwrap_or(100.0);
            let val = node.number_value.unwrap_or(min).clamp(min, max);
            let frac = if (max - min).abs() > f64::EPSILON {
                ((val - min) / (max - min)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let val_str = node.value.clone().unwrap_or_else(|| format!("{val:.2}"));
            let prefix = if focused { "▸ [" } else { "  [" };
            let suffix = format!("] {val_str}");
            let overhead = display_cols(prefix) as i32 + display_cols(&suffix) as i32;
            let track_w = (screen_r.w - overhead).clamp(6, 40);
            let knob = ((frac * (track_w - 1) as f64).round() as i32).clamp(0, track_w - 1);

            let prefix_style = Style {
                fg: Some(if focused {
                    theme.border_focus
                } else {
                    theme.fg_muted
                }),
                bold: focused,
                ..Style::default()
            };
            put_str(grid, screen_r.x, screen_r.y, prefix, prefix_style, clip);
            let track_x = screen_r.x + display_cols(prefix) as i32;
            let fill_style = Style {
                fg: Some(theme.slider_fill),
                bold: focused,
                ..Style::default()
            };
            let empty_style = Style {
                fg: Some(theme.slider_track),
                ..Style::default()
            };
            let knob_style = Style {
                fg: Some(if focused {
                    theme.chart_reticle
                } else {
                    theme.fg_accent
                }),
                bold: true,
                ..Style::default()
            };
            for i in 0..track_w {
                if i == knob {
                    grid.put(track_x + i, screen_r.y, "●", 1, knob_style, clip);
                } else if i < knob {
                    grid.put(track_x + i, screen_r.y, "━", 1, fill_style, clip);
                } else {
                    grid.put(track_x + i, screen_r.y, "─", 1, empty_style, clip);
                }
            }
            let val_style = Style {
                fg: Some(if focused { theme.fg_accent } else { theme.fg }),
                bold: focused,
                ..Style::default()
            };
            put_str(
                grid,
                track_x + track_w,
                screen_r.y,
                &suffix,
                val_style,
                clip,
            );

            let track_rect = CellRect {
                x: track_x,
                y: screen_r.y,
                w: track_w,
                h: 1,
            }
            .intersect(clip);
            state.armed_nodes.insert(node.node_idx);
            state.hits.push(HitEntry {
                node_idx: node.node_idx,
                kind: NodeKind::Slider,
                rect: visible,
                track_rect,
                chart_point_count: 0,
            });
        }
        NodeKind::Switch => {
            if visible.w <= 0 || visible.h <= 0 {
                return;
            }
            let on = node.bool_value.unwrap_or(false);
            let lbl = node
                .label
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(node.text.as_str());
            let box_str = if on { "[●]" } else { "[ ]" };
            let line = if focused {
                format!("▸ {box_str} {lbl}")
            } else {
                format!("  {box_str} {lbl}")
            };
            let style = Style {
                fg: Some(if focused {
                    theme.fg_accent
                } else if on {
                    theme.fg_success
                } else {
                    theme.fg
                }),
                bold: focused || on,
                reverse: focused,
                ..Style::default()
            };
            put_str(grid, screen_r.x, screen_r.y, &line, style, clip);
            state.armed_nodes.insert(node.node_idx);
            state.hits.push(HitEntry {
                node_idx: node.node_idx,
                kind: NodeKind::Switch,
                rect: visible,
                track_rect: visible,
                chart_point_count: 0,
            });
        }
        NodeKind::Input => {
            if visible.w <= 0 || visible.h <= 0 {
                return;
            }
            let val = node.value.as_deref().unwrap_or("");
            let ph = node.placeholder.as_deref().unwrap_or("");
            let prefix = if focused { "▸ [" } else { "  [" };
            let px = screen_r.x;
            let inner_x = px + display_cols(prefix) as i32;
            let inner_w = (screen_r.w - display_cols(prefix) as i32 - 1).max(4);
            let frame_style = Style {
                fg: Some(if focused {
                    theme.border_focus
                } else {
                    theme.border
                }),
                bold: focused,
                ..Style::default()
            };
            put_str(grid, px, screen_r.y, prefix, frame_style, clip);
            let field_rect = CellRect {
                x: inner_x,
                y: screen_r.y,
                w: inner_w,
                h: 1,
            };
            grid.fill(field_rect, clip, theme.bg_subtle);
            if val.is_empty() && !ph.is_empty() {
                put_str(
                    grid,
                    inner_x,
                    screen_r.y,
                    ph,
                    Style {
                        fg: Some(theme.fg_muted),
                        bg: Some(theme.bg_subtle),
                        faint: true,
                        ..Style::default()
                    },
                    field_rect.intersect(clip),
                );
            } else {
                put_str(
                    grid,
                    inner_x,
                    screen_r.y,
                    val,
                    Style {
                        fg: Some(theme.fg),
                        bg: Some(theme.bg_subtle),
                        ..Style::default()
                    },
                    field_rect.intersect(clip),
                );
            }
            grid.put(inner_x + inner_w, screen_r.y, "]", 1, frame_style, clip);
            if focused {
                let char_len = val.chars().count();
                let caret = state
                    .input_carets
                    .get(&node.node_idx)
                    .copied()
                    .unwrap_or(char_len)
                    .min(char_len);
                let prefix_str: String = val.chars().take(caret).collect();
                let caret_col = (inner_x + display_cols(&prefix_str) as i32)
                    .clamp(inner_x, inner_x + inner_w - 1);
                if caret_col >= 0 && screen_r.y >= 0 {
                    grid.cursor = Some((caret_col as usize, screen_r.y as usize));
                }
            }
            state.armed_nodes.insert(node.node_idx);
            state.hits.push(HitEntry {
                node_idx: node.node_idx,
                kind: NodeKind::Input,
                rect: visible,
                track_rect: field_rect.intersect(clip),
                chart_point_count: 0,
            });
        }
        NodeKind::Chart => {
            if visible.w <= 0 || visible.h <= 0 {
                return;
            }
            let chart_opt = node
                .chart_index
                .and_then(|i| charts.get(i as usize))
                .or_else(|| charts.first());
            if let Some(chart) = chart_opt {
                let scrub = state.chart_scrub.get(&node.node_idx).copied();
                let plot_r = paint_chart_leaf(
                    chart,
                    screen_r,
                    clip,
                    grid,
                    theme,
                    focused,
                    scrub,
                    state.graphics,
                );
                state.armed_nodes.insert(node.node_idx);
                state.hits.push(HitEntry {
                    node_idx: node.node_idx,
                    kind: NodeKind::Chart,
                    rect: visible,
                    track_rect: plot_r,
                    chart_point_count: chart.hit_targets.len(),
                });
            } else {
                put_str(
                    grid,
                    screen_r.x + 1,
                    screen_r.y,
                    "[chart unavailable]",
                    Style {
                        fg: Some(theme.fg_muted),
                        ..Style::default()
                    },
                    clip,
                );
            }
        }
        NodeKind::Math => {
            if visible.w <= 0 || visible.h <= 0 {
                return;
            }
            let ast = session.raw_math_ast(state.arena_id, node.node_idx);
            let sdv1 = session
                .lower_leaf_scene(state.arena_id, node.node_idx, 16.0)
                .ok();
            let fb = display_text(node);
            paint_math_leaf(
                ast.as_ref(),
                sdv1.as_ref(),
                &fb,
                screen_r,
                clip,
                grid,
                theme,
            );
        }
        NodeKind::Diagram => {
            if visible.w <= 0 || visible.h <= 0 {
                return;
            }
            let sdv1 = session
                .lower_leaf_scene(state.arena_id, node.node_idx, 12.0)
                .ok();
            let fb = display_text(node);
            paint_diagram_leaf(
                sdv1.as_ref(),
                &fb,
                screen_r,
                clip,
                grid,
                theme,
                state.graphics,
            );
        }
        NodeKind::PreviewCard => {
            if visible.w <= 0 || visible.h <= 0 {
                return;
            }
            let bstyle = Style {
                fg: Some(if focused {
                    theme.border_focus
                } else {
                    theme.border
                }),
                bg: Some(theme.bg_card),
                bold: focused,
                ..Style::default()
            };
            draw_box_border(grid, screen_r, clip, bstyle, Some(theme.bg_card));
            let title = node
                .label
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if !node.text.is_empty() {
                        node.text.as_str()
                    } else {
                        "Interactive Artifact Preview"
                    }
                });
            let prefix = if focused { "▸ " } else { "  " };
            put_str(
                grid,
                screen_r.x + 2,
                screen_r.y + 1,
                &format!("{prefix}{title}"),
                Style {
                    fg: Some(if focused { theme.fg_accent } else { theme.fg }),
                    bg: Some(theme.bg_card),
                    bold: true,
                    ..Style::default()
                },
                clip,
            );
            put_str(
                grid,
                screen_r.x + 2,
                screen_r.y + 2,
                "↗ Terminal safe fallback (0 WebViews — press Enter to open externally)",
                Style {
                    fg: Some(theme.fg_muted),
                    bg: Some(theme.bg_card),
                    faint: true,
                    ..Style::default()
                },
                clip,
            );
            state.armed_nodes.insert(node.node_idx);
            state.hits.push(HitEntry {
                node_idx: node.node_idx,
                kind: NodeKind::PreviewCard,
                rect: visible,
                track_rect: visible,
                chart_point_count: 0,
            });
        }
        NodeKind::DeferredSlot => {
            if visible.w <= 0 || visible.h <= 0 {
                return;
            }
            let spin = SPINNER[state.spinner_tick % SPINNER.len()];
            let msg = if !node.text.is_empty() {
                format!("{spin} {}", node.text)
            } else {
                format!("{spin} Loading streaming slot...")
            };
            put_str(
                grid,
                screen_r.x + 1,
                screen_r.y,
                &msg,
                Style {
                    fg: Some(theme.fg_accent),
                    faint: true,
                    ..Style::default()
                },
                clip,
            );
        }
        NodeKind::Select | NodeKind::Tabs | NodeKind::TableView | NodeKind::Each => {}
    }
}
