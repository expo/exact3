//! Single-pass terminal painter over `(exact_scene::Snapshot, TerminalCompanion)`
//! (LLP 1211 D3/D4/D6).
//!
//! Reads solely from the acknowledged revision pair — zero mirror tree, zero live
//! engine queries (P12).

use crate::color::ColorDepth;
use crate::grid::{CellRect, Grid, Rgb, Style};
use crate::image::Images;
use crate::measure::{cluster_cols, columns, glyphs, rows};
use crate::raster::blit_surface_with_override;
#[cfg(feature = "kernel-override")]
use crate::raster::PixelRasterOverride;
use crate::surface::SurfaceStore;
use crate::{COLUMN, ROW};
use exact_core_engine::{TerminalCompanion, TerminalNodeMeta};
use exact_scene::{Kind, Paint, Snapshot, Text, TextColour, TextStyle};
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;

/// A painted frame together with its presented hit/scroll/image/run maps.
#[derive(Clone)]
pub struct Painted {
    pub grid: Grid,
    /// Interactive nodes and their visible cell boxes in paint order (topmost last).
    pub hits: Vec<(u32, CellRect)>,
    /// Editable field caret stops in the same frame as the hit boxes.
    pub fields: Vec<FieldHits>,
    /// Scrollable containers: `(node, visible_rect, content_height_px)`.
    pub scrollers: Vec<(u32, CellRect, f32)>,
    /// Image nodes and their cell rects for kitty/iTerm2 emission.
    pub images: Vec<(u32, CellRect)>,
    /// Bounds of the active top modal layer, if any.
    pub layer: Option<CellRect>,
    /// Clickable inline runs (Markdown/text links): `(node, rect, href)`.
    pub runs: Vec<(u32, CellRect, String)>,
    /// Every node with visible cells on screen.
    pub shown: Vec<u32>,
}

/// Inputs to [`paint`] — all derived from one acknowledged revision pair plus
/// host presentation state (focus, caret, scroll offsets, palette, images).
pub struct PaintContext<'a> {
    pub snapshot: &'a Snapshot,
    pub companion: &'a TerminalCompanion,
    pub focus: Option<u32>,
    pub scroll: &'a HashMap<u32, f32>,
    pub caret: usize,
    pub dark: bool,
    pub colors: ColorDepth,
    pub images: &'a Images,
    pub surfaces: Option<&'a SurfaceStore>,
    pub cell_px: (u16, u16),
    pub center_modals: bool,
    pub override_text: &'a HashMap<u32, String>,
    /// Optional active terminal cursor override (e.g. `apps/vim` active buffer cell).
    pub cursor_override: Option<(usize, usize)>,
    /// Optional dev-only VM override for the compiled-in `raster.ibx.ts` kernel (`LLP 1211.004`).
    #[cfg(feature = "kernel-override")]
    pub raster_override: Option<&'a dyn PixelRasterOverride>,
}

/// Inner content rectangle after subtracting drawn 1-cell borders.
pub(crate) fn inner_content_rect(rect: CellRect, paint_row: Option<Paint>) -> CellRect {
    let border_inset = paint_row.map_or((0, 0, 0, 0), |p| {
        (
            i32::from(p.top > 0.0),
            i32::from(p.right > 0.0),
            i32::from(p.bottom > 0.0),
            i32::from(p.left > 0.0),
        )
    });
    if border_inset == (0, 0, 0, 0) {
        rect
    } else {
        CellRect {
            x: rect.x + border_inset.3,
            y: rect.y + border_inset.0,
            w: (rect.w - border_inset.3 - border_inset.1).max(0),
            h: (rect.h - border_inset.0 - border_inset.2).max(0),
        }
    }
}

fn rgba_to_rgb(rgba: u32) -> Option<Rgb> {
    let a = (rgba & 0xff) as u8;
    if a == 0 {
        return None;
    }
    Some(Rgb(
        ((rgba >> 24) & 0xff) as u8,
        ((rgba >> 16) & 0xff) as u8,
        ((rgba >> 8) & 0xff) as u8,
    ))
}

fn pick_color(light: u32, dark: u32, is_dark: bool) -> Option<Rgb> {
    let chosen = if is_dark && dark != 0 { dark } else { light };
    rgba_to_rgb(chosen)
}

/// Snap a layout-pixel rectangle `(x, y, w, h)` to whole cell coordinates.
pub fn snap_rect(x: f32, y: f32, w: f32, h: f32) -> CellRect {
    let x0 = (x / COLUMN).round() as i32;
    let y0 = (y / ROW).round() as i32;
    let x1 = ((x + w) / COLUMN).round() as i32;
    let y1 = ((y + h) / ROW).round() as i32;
    CellRect {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0),
        h: (y1 - y0).max(0),
    }
}

/// Paint document rows `top..top + rows` into a `cols × rows` cell grid.
pub fn paint(
    ctx: &PaintContext<'_>,
    roots: &[u32],
    cols: usize,
    rows: usize,
    top: usize,
    include_modals: bool,
) -> Painted {
    let mut out = Painted {
        grid: Grid::new(cols, rows),
        hits: Vec::new(),
        fields: Vec::new(),
        scrollers: Vec::new(),
        images: Vec::new(),
        layer: None,
        runs: Vec::new(),
        shown: Vec::new(),
    };
    let clip = out.grid.bounds();
    let dy = top as f32 * ROW;

    // Collect open modal node IDs in the exact opening order recorded by CoreEngine.
    let mut modal_nodes: Vec<u32> = Vec::new();
    for modal_id in &ctx.companion.open_modals {
        if let Some((&node_id, _)) = ctx
            .companion
            .nodes
            .iter()
            .find(|(_, m)| m.id.as_deref() == Some(modal_id.as_str()))
        {
            modal_nodes.push(node_id);
        }
    }

    for &root in roots {
        paint_node(
            ctx,
            &mut out,
            root,
            clip,
            0.0,
            dy,
            false,
            false,
            None,
            &modal_nodes,
        );
    }

    if include_modals {
        for &layer in &modal_nodes {
            let Some(item) = ctx.snapshot.item(layer) else {
                continue;
            };
            out.grid.dim();
            out.hits.clear();
            out.fields.clear();
            out.scrollers.clear();
            out.runs.clear();
            out.shown.clear();
            let (fx, fy, fw, fh) = ctx.snapshot.window_frame(layer).unwrap_or((
                item.node.x,
                item.node.y,
                item.node.width,
                item.node.height,
            ));
            let layer_h_rows = (fh / ROW).round().max(1.0).min(rows as f32);
            let layer_w_cols = (fw / COLUMN).round().max(1.0).min(cols as f32);
            let (dx, ldy) = if ctx.center_modals {
                let gx = ((cols as f32 - layer_w_cols) * 0.5).floor().max(0.0);
                let gy = ((rows as f32 - layer_h_rows) * 0.5).floor().max(0.0);
                (fx - gx * COLUMN, fy - gy * ROW)
            } else {
                let gx = (fx / COLUMN)
                    .round()
                    .min((cols as f32 - layer_w_cols).max(0.0))
                    .max(0.0);
                let gy = (rows as f32 - layer_h_rows).max(0.0);
                (fx - gx * COLUMN, fy - gy * ROW)
            };
            let rect = snap_rect(
                fx - dx,
                fy - ldy,
                fw.min(cols as f32 * COLUMN),
                fh.min(rows as f32 * ROW),
            );
            out.layer = Some(rect);
            paint_node(
                ctx,
                &mut out,
                layer,
                rect.intersect(clip),
                dx,
                ldy,
                true,
                false,
                None,
                &[],
            );
        }
    }

    if let Some(pos) = ctx.cursor_override {
        out.grid.cursor = Some(pos);
    }
    out.grid.limit_colors(ctx.colors);
    out
}

#[allow(clippy::too_many_arguments)]
fn paint_node(
    ctx: &PaintContext<'_>,
    out: &mut Painted,
    node_id: u32,
    clip: CellRect,
    dx: f32,
    dy: f32,
    in_modal: bool,
    ancestor_focused: bool,
    inherited_fg: Option<Rgb>,
    skip_modals: &[u32],
) {
    let Some(item) = ctx.snapshot.item(node_id) else {
        return;
    };
    // Skip inactive/covered route entries and closed dialogs.
    if ctx.snapshot.navigation_covered(node_id) {
        return;
    }
    let meta = ctx.companion.nodes.get(&node_id);
    if !in_modal {
        let is_dialog = meta.is_some_and(|m| m.semantic_tag.as_deref() == Some("dialog"));
        if is_dialog || skip_modals.contains(&node_id) {
            return;
        }
    }

    let (wx, wy, ww, wh) = ctx.snapshot.window_frame(node_id).unwrap_or((
        item.node.x,
        item.node.y,
        item.node.width,
        item.node.height,
    ));
    let rect = snap_rect(wx - dx, wy - dy, ww, wh);
    let visible = rect.intersect(clip);
    if visible.w <= 0 || visible.h <= 0 {
        return;
    }

    out.shown.push(node_id);

    let kind = Kind::of(item.node.kind).unwrap_or(Kind::Box);
    let flags = item.node.flags;
    let focused = ctx.focus == Some(node_id);
    let highlight = (focused || ancestor_focused) && kind != Kind::Field;
    let disabled = flags & exact_scene::flag::DISABLED != 0;
    let faint = disabled || meta.is_some_and(|m| m.opacity < 0.75);

    let paint_row = ctx.snapshot.row::<Paint>(node_id).map(|(p, _)| *p);
    let bg = paint_row.and_then(|p| pick_color(p.background_light, p.background_dark, ctx.dark));
    let own_fg = ctx
        .snapshot
        .row::<TextColour>(node_id)
        .and_then(|(c, _)| pick_color(c.light, c.dark, ctx.dark));
    let fg = own_fg.or(inherited_fg);

    // Fill background (or opaque backdrop for modal dialogs / subtle fill for bare fields).
    let field_bg = if kind == Kind::Field && bg.is_none() {
        Some(if ctx.dark {
            Rgb(42, 42, 46)
        } else {
            Rgb(236, 236, 240)
        })
    } else if in_modal
        && bg.is_none()
        && meta.is_some_and(|m| m.semantic_tag.as_deref() == Some("dialog"))
    {
        Some(if ctx.dark {
            Rgb(26, 28, 34)
        } else {
            Rgb(246, 246, 250)
        })
    } else {
        bg
    };
    if let Some(fill_bg) = field_bg {
        out.grid.fill(visible, visible, fill_bg);
    }
    if focused && kind != Kind::Field {
        let style = Style {
            fg,
            bg: field_bg,
            faint,
            reverse: true,
            ..Style::default()
        };
        for cy in visible.y..(visible.y + visible.h) {
            for cx in visible.x..(visible.x + visible.w) {
                out.grid.put(cx, cy, " ", 1, style, visible);
            }
        }
    }

    // Draw box borders if present.
    if let Some(p) = paint_row {
        draw_border(&mut out.grid, rect, visible, p, meta, ctx.dark, faint, bg);
    }

    let inner_rect = inner_content_rect(rect, paint_row);
    let inner_visible = inner_rect.intersect(visible);

    // Retained terminal surfaces (`LLP 1211.002`): paint-only fill inside the inner content box
    // before any child overlays so fallback text/HUDs and modals compose cleanly on top.
    if let (Some(surfaces), Some(id)) = (ctx.surfaces, meta.and_then(|m| m.id.as_deref())) {
        if let Some(frame) = surfaces.get_frame(id) {
            #[cfg(feature = "kernel-override")]
            blit_surface_with_override(
                &mut out.grid,
                inner_rect,
                inner_visible,
                &frame,
                ctx.cell_px,
                ctx.raster_override,
            );
            #[cfg(not(feature = "kernel-override"))]
            blit_surface_with_override(
                &mut out.grid,
                inner_rect,
                inner_visible,
                &frame,
                ctx.cell_px,
            );
        }
    }

    // Register hit targets for interactive nodes.
    let is_interactive = flags
        & (exact_scene::flag::PRESSABLE
            | exact_scene::flag::EDITABLE
            | exact_scene::flag::FOCUSABLE)
        != 0
        || meta.is_some_and(|m| m.has_press || m.href.is_some());
    if is_interactive && !disabled && !ctx.snapshot.inert(node_id) {
        out.hits.push((node_id, visible));
    }

    // Images (half-blocks in grid + record for kitty/iTerm2 protocol emission).
    if meta.is_some_and(|m| m.image_source.is_some()) {
        if let Some(decoded) = ctx.images.get(node_id) {
            if visible.w > 0 && visible.h > 0 {
                out.images.push((node_id, visible));
                let blocks = decoded.half_blocks(rect.w.max(1) as usize, rect.h.max(1) as usize);
                for (r_idx, row_cells) in blocks.iter().enumerate() {
                    let cy = rect.y + r_idx as i32;
                    if cy < visible.y || cy >= visible.y + visible.h {
                        continue;
                    }
                    for (c_idx, &(top_rgb, bot_rgb)) in row_cells.iter().enumerate() {
                        let cx = rect.x + c_idx as i32;
                        out.grid.put(
                            cx,
                            cy,
                            "▀",
                            1,
                            Style {
                                fg: Some(top_rgb),
                                bg: Some(bot_rgb),
                                ..Style::default()
                            },
                            visible,
                        );
                    }
                }
            }
        }
    }

    // Text leaves and editable fields.
    match kind {
        Kind::Text => {
            if let Some((_, text)) = ctx.snapshot.row::<Text>(node_id) {
                paint_text(
                    ctx, out, node_id, text, rect, visible, fg, field_bg, faint, highlight, meta,
                );
            }
        }
        Kind::Field => {
            paint_field(
                ctx, out, node_id, rect, visible, fg, field_bg, faint, focused, meta,
            );
        }
        _ => {}
    }

    // Scroller clip & offset for children (defense-in-depth clamp to content bounds).
    let is_scroll = flags & exact_scene::flag::SCROLLS != 0;
    let (child_clip, child_dy) = if is_scroll {
        let content_h = meta.and_then(|m| m.content_bottom).unwrap_or(wh);
        out.scrollers.push((node_id, visible, content_h));
        let max_off = (content_h - wh).max(0.0);
        let scroll_off = ctx
            .scroll
            .get(&node_id)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, max_off);
        (visible, dy + scroll_off)
    } else {
        let border_inset = paint_row.map_or((0, 0, 0, 0), |p| {
            (
                i32::from(p.top > 0.0),
                i32::from(p.right > 0.0),
                i32::from(p.bottom > 0.0),
                i32::from(p.left > 0.0),
            )
        });
        let inner = if border_inset != (0, 0, 0, 0) {
            CellRect {
                x: rect.x + border_inset.3,
                y: rect.y + border_inset.0,
                w: (rect.w - border_inset.3 - border_inset.1).max(0),
                h: (rect.h - border_inset.0 - border_inset.2).max(0),
            }
            .intersect(visible)
        } else {
            visible
        };
        (inner, dy)
    };

    for &child in &item.children {
        paint_node(
            ctx,
            out,
            child,
            child_clip,
            dx,
            child_dy,
            in_modal,
            highlight,
            fg,
            skip_modals,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_border(
    grid: &mut Grid,
    rect: CellRect,
    clip: CellRect,
    p: Paint,
    meta: Option<&TerminalNodeMeta>,
    dark: bool,
    faint: bool,
    bg: Option<Rgb>,
) {
    let has_t = p.top > 0.0;
    let has_r = p.right > 0.0;
    let has_b = p.bottom > 0.0;
    let has_l = p.left > 0.0;
    if !(has_t || has_r || has_b || has_l) || rect.w <= 0 || rect.h <= 0 {
        return;
    }
    let styles = meta.map_or([2; 4], |m| m.border_style);
    let side_chars = |s: u8| -> (&'static str, &'static str) {
        match s {
            4 => ("┈", "┊"),
            5 => ("┄", "┆"),
            _ => ("─", "│"),
        }
    };
    let make_style = |l: u32, d: u32| Style {
        fg: pick_color(l, d, dark),
        bg,
        faint,
        ..Style::default()
    };
    let (h_t, _) = side_chars(styles[0]);
    let (_, v_r) = side_chars(styles[1]);
    let (h_b, _) = side_chars(styles[2]);
    let (_, v_l) = side_chars(styles[3]);

    let st_t = make_style(p.top_light, p.top_dark);
    let st_r = make_style(p.right_light, p.right_dark);
    let st_b = make_style(p.bottom_light, p.bottom_dark);
    let st_l = make_style(p.left_light, p.left_dark);

    let x0 = rect.x;
    let x1 = rect.x + rect.w - 1;
    let y0 = rect.y;
    let y1 = rect.y + rect.h - 1;

    if has_t {
        for x in x0..=x1 {
            grid.put(x, y0, h_t, 1, st_t, clip);
        }
    }
    if has_b {
        for x in x0..=x1 {
            grid.put(x, y1, h_b, 1, st_b, clip);
        }
    }
    if has_l {
        for y in y0..=y1 {
            grid.put(x0, y, v_l, 1, st_l, clip);
        }
    }
    if has_r {
        for y in y0..=y1 {
            grid.put(x1, y, v_r, 1, st_r, clip);
        }
    }
    if has_t && has_l {
        grid.put(x0, y0, "┌", 1, st_t, clip);
    }
    if has_t && has_r {
        grid.put(x1, y0, "┐", 1, st_t, clip);
    }
    if has_b && has_l {
        grid.put(x0, y1, "└", 1, st_b, clip);
    }
    if has_b && has_r {
        grid.put(x1, y1, "┘", 1, st_b, clip);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_text(
    ctx: &PaintContext<'_>,
    out: &mut Painted,
    node_id: u32,
    text: &str,
    rect: CellRect,
    clip: CellRect,
    fg: Option<Rgb>,
    bg: Option<Rgb>,
    faint: bool,
    focused: bool,
    meta: Option<&TerminalNodeMeta>,
) {
    let ts = ctx.snapshot.row::<TextStyle>(node_id).map(|(s, _)| *s);
    let bold = ts.is_some_and(|s| s.weight >= 600);
    let light_faint = faint || ts.is_some_and(|s| s.weight > 0 && s.weight <= 300);
    let italic = meta.is_some_and(|m| m.font_slant != 0);
    let dec = meta.map_or(0, |m| m.text_decoration_line);
    let underline = dec & 1 != 0 || meta.is_some_and(|m| m.href.is_some());
    let strike = dec & 2 != 0;
    let align = ts.map_or(0, |s| s.alignment);
    let ws = meta.map_or(0, |m| m.white_space);
    let preserve_ws = ws == 2 || ws == 3;
    let no_wrap = ws == 2 || ws == 1;
    let ellipsis = meta.is_some_and(|m| m.text_overflow == 1);

    let link_id = meta
        .and_then(|m| m.href.as_deref())
        .map(|url| out.grid.link(url))
        .unwrap_or(0);

    let base_style = Style {
        fg,
        bg,
        bold,
        faint: light_faint,
        italic,
        underline,
        strike,
        reverse: focused,
        link: link_id,
    };

    // If `markup="markdown"`, style via exact3/markdown::pieces (LLP 1211 D4).
    #[cfg(feature = "markdown")]
    if meta.is_some_and(|m| m.markup_markdown) {
        paint_markdown_text(ctx, out, node_id, text, rect, clip, base_style, no_wrap);
        return;
    }

    let limit = if no_wrap {
        None
    } else {
        Some(columns(rect.w as f32 * COLUMN).max(1))
    };
    let lines = rows(text, limit, preserve_ws);
    for (cy, (start, row, cols)) in (rect.y..clip.y + clip.h).zip(lines) {
        if cy < clip.y {
            continue;
        }
        let line_cols = cols as i32;
        let x_off = match align {
            1 => ((rect.w - line_cols) / 2).max(0),
            2 => (rect.w - line_cols).max(0),
            _ => 0,
        };
        let mut cx = rect.x + x_off;
        let mut glyphs = glyphs(start, row).peekable();
        while let Some(glyph) = glyphs.next() {
            if ellipsis
                && no_wrap
                && cx + glyph.cols as i32 >= rect.x + rect.w
                && glyphs.peek().is_some()
            {
                out.grid.put(cx, cy, "…", 1, base_style, clip);
                break;
            }
            if cx >= rect.x + rect.w {
                break;
            }
            out.grid
                .put(cx, cy, &glyph.text, glyph.cols, base_style, clip);
            cx += glyph.cols as i32;
        }
    }
}

#[cfg(feature = "markdown")]
#[allow(clippy::too_many_arguments)]
fn paint_markdown_text(
    ctx: &PaintContext<'_>,
    out: &mut Painted,
    node_id: u32,
    source: &str,
    rect: CellRect,
    clip: CellRect,
    base: Style,
    no_wrap: bool,
) {
    let code_rgb = if ctx.dark {
        Rgb(229, 192, 123)
    } else {
        Rgb(152, 104, 1)
    };
    let link_rgb = if ctx.dark {
        Rgb(97, 175, 239)
    } else {
        Rgb(0, 95, 175)
    };
    // Use exact3/markdown's read-only `pieces(source)` (one parser, P11).
    let pieces = exact_markdown::pieces(source);
    // Flatten visible text and per-byte style table.
    let mut flat = String::new();
    let mut byte_styles: Vec<(usize, usize, Style, Option<String>)> = Vec::new();
    for piece in pieces {
        let start = flat.len();
        flat.push_str(&piece.text);
        let end = flat.len();
        let mut st = base;
        if piece.weight >= 600 || piece.scale > 1.05 {
            st.bold = true;
        }
        if piece.italic {
            st.italic = true;
        }
        if piece.strike {
            st.strike = true;
        }
        match piece.role {
            exact_markdown::Role::Code => {
                st.fg = Some(code_rgb);
            }
            exact_markdown::Role::Link => {
                st.fg = Some(link_rgb);
                st.underline = true;
            }
            exact_markdown::Role::Marker => {
                st.faint = true;
            }
            exact_markdown::Role::Quote => {
                st.italic = true;
            }
            exact_markdown::Role::Ink => {}
        }
        let href = (!piece.href.is_empty()).then_some(piece.href);
        if let Some(url) = href.as_deref() {
            st.fg = Some(link_rgb);
            st.underline = true;
            st.link = out.grid.link(url);
        }
        byte_styles.push((start, end, st, href));
    }

    let limit = if no_wrap {
        None
    } else {
        Some(rect.w.max(1) as usize)
    };
    let lines = rows(&flat, limit, false);
    let mut style_idx = 0usize;
    for (cy, (start, row, _)) in (rect.y..clip.y + clip.h).zip(lines) {
        if cy < clip.y {
            continue;
        }
        let mut cx = rect.x;
        let mut active_link: Option<(i32, i32, String)> = None;
        for glyph in glyphs(start, row) {
            if cx >= rect.x + rect.w {
                break;
            }
            while style_idx < byte_styles.len() && byte_styles[style_idx].1 <= glyph.byte_start {
                style_idx += 1;
            }
            let (st, href) = byte_styles
                .get(style_idx)
                .filter(|(s, e, _, _)| glyph.byte_start >= *s && glyph.byte_start < *e)
                .map(|(_, _, st, href)| (*st, href.as_deref()))
                .unwrap_or((base, None));
            out.grid.put(cx, cy, &glyph.text, glyph.cols, st, clip);
            match (&mut active_link, href) {
                (Some((_, end_x, url)), Some(h)) if url == h => {
                    *end_x = cx + glyph.cols as i32;
                }
                (prev, Some(h)) => {
                    if let Some((sx, ex, u)) = prev.take() {
                        out.runs.push((
                            node_id,
                            CellRect {
                                x: sx,
                                y: cy,
                                w: ex - sx,
                                h: 1,
                            },
                            u,
                        ));
                    }
                    active_link = Some((cx, cx + glyph.cols as i32, h.to_string()));
                }
                (prev, None) => {
                    if let Some((sx, ex, u)) = prev.take() {
                        out.runs.push((
                            node_id,
                            CellRect {
                                x: sx,
                                y: cy,
                                w: ex - sx,
                                h: 1,
                            },
                            u,
                        ));
                    }
                }
            }
            cx += glyph.cols as i32;
        }
        if let Some((sx, ex, u)) = active_link {
            out.runs.push((
                node_id,
                CellRect {
                    x: sx,
                    y: cy,
                    w: ex - sx,
                    h: 1,
                },
                u,
            ));
        }
    }
}

/// The pointer map retains only geometry and grapheme indices, never the field value.
#[derive(Clone)]
pub struct FieldHits {
    pub(crate) node: u32,
    pub(crate) width: usize,
    stops: Vec<((i32, i32), usize)>,
}

impl FieldHits {
    pub(crate) fn caret_at(&self, row: i32, col: i32) -> usize {
        let end = self.stops.partition_point(|&(at, _)| at <= (row, col));
        self.stops[..end].last().map_or(0, |&(_, pos)| pos)
    }
}

struct FieldCell<'a> {
    at: (usize, usize),
    glyph: &'a str,
    width: usize,
}

/// Every grapheme starts at a caret stop. A hard break has its own stop at
/// line end, while a soft break puts the shared stop on the following row.
pub(crate) struct FieldLayout<'a>(Vec<FieldCell<'a>>);

impl<'a> FieldLayout<'a> {
    pub(crate) fn new(value: &'a str, width: usize, multiline: bool, secure: bool) -> Self {
        let mut cells = Vec::new();
        let (mut row, mut col) = (0, 0);
        for g in value.graphemes(true) {
            let (glyph, w) = if secure {
                ("•", 1)
            } else if multiline && matches!(g, "\n" | "\r" | "\r\n") {
                ("", 0)
            } else if g.chars().any(char::is_control) {
                (" ", 1)
            } else {
                (g, cluster_cols(g).clamp(1, 2))
            };
            if multiline && w > 0 && col > 0 && col + w > width {
                row += 1;
                col = 0;
            }
            cells.push(FieldCell {
                at: (row, col),
                glyph,
                width: w,
            });
            if w == 0 {
                row += 1;
                col = 0;
            } else {
                col += w;
            }
        }
        cells.push(FieldCell {
            at: (row, col),
            glyph: "",
            width: 0,
        });
        Self(cells)
    }

    pub(crate) fn vertical(&self, pos: usize, up: bool) -> usize {
        let (row, col) = self.0[pos].at;
        let last = self.0.last().unwrap().at.0;
        let target = if up {
            row.saturating_sub(1)
        } else {
            (row + 1).min(last)
        };
        self.0.partition_point(|cell| cell.at <= (target, col)) - 1
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_field(
    ctx: &PaintContext<'_>,
    out: &mut Painted,
    node_id: u32,
    rect: CellRect,
    clip: CellRect,
    fg: Option<Rgb>,
    bg: Option<Rgb>,
    faint: bool,
    focused: bool,
    meta: Option<&TerminalNodeMeta>,
) {
    let secure = meta.is_some_and(|m| m.secure);
    let multiline = meta.is_some_and(|m| m.semantic_tag.as_deref() == Some("textarea"));
    let raw_val = ctx
        .override_text
        .get(&node_id)
        .map(String::as_str)
        .or_else(|| meta.and_then(|m| m.value.as_deref()))
        .or_else(|| ctx.snapshot.row::<Text>(node_id).map(|(_, t)| t.as_str()))
        .unwrap_or("");
    let placeholder = meta.and_then(|m| m.placeholder.as_deref()).unwrap_or("");
    let showing_placeholder = raw_val.is_empty() && !placeholder.is_empty();
    let display = if showing_placeholder {
        placeholder
    } else {
        raw_val
    };
    let style = Style {
        fg,
        bg,
        faint: faint || showing_placeholder,
        ..Style::default()
    };

    let width = rect.w.max(1) as usize;
    let FieldLayout(cells) =
        FieldLayout::new(display, width, multiline, secure && !showing_placeholder);
    let pos = if focused && !showing_placeholder {
        ctx.caret.min(cells.len() - 1)
    } else {
        0
    };
    let (row, col) = cells[pos].at;
    let top = (row + 1).saturating_sub(rect.h.max(1) as usize);
    let first = if multiline {
        cells.partition_point(|cell| cell.at.0 < top)
    } else {
        // Scroll by whole graphemes, keeping one column for the caret.
        cells.partition_point(|cell| cell.at.1 + width <= col)
    };
    let left = cells[first].at.1;
    let mut hits = FieldHits {
        node: node_id,
        width,
        stops: Vec::new(),
    };
    for (index, cell) in cells.iter().enumerate().skip(first) {
        let x = rect.x + (cell.at.1 - left) as i32;
        let y = rect.y + (cell.at.0 - top) as i32;
        if (!multiline && x >= rect.x + rect.w) || y >= clip.y + clip.h {
            break;
        }
        if !showing_placeholder && y >= clip.y && x < clip.x + clip.w {
            hits.stops.push(((y, x), index));
        }
        if cell.width > 0 && x + cell.width as i32 <= rect.x + rect.w {
            out.grid.put(x, y, cell.glyph, cell.width, style, clip);
        }
    }
    out.fields.push(hits);
    if focused {
        let x = rect.x + (col - left).min(width - 1) as i32;
        let y = rect.y + (row - top) as i32;
        if clip.contains(x, y) {
            out.grid.cursor = Some((x as usize, y as usize));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_scene::Snapshot;

    #[test]
    fn paint_text_preserves_breaking_space_cell_in_pre_wrap_mode() {
        let mut out = Painted {
            grid: Grid::new(4, 2),
            hits: Vec::new(),
            fields: Vec::new(),
            scrollers: Vec::new(),
            images: Vec::new(),
            layer: None,
            runs: Vec::new(),
            shown: Vec::new(),
        };
        let snapshot = Snapshot::default();
        let companion = TerminalCompanion::default();
        let scroll = HashMap::new();
        let images = Images::default();
        let override_text = HashMap::new();
        let ctx = PaintContext {
            snapshot: &snapshot,
            companion: &companion,
            focus: None,
            scroll: &scroll,
            caret: 0,
            dark: true,
            colors: ColorDepth::TrueColor,
            images: &images,
            surfaces: None,
            cell_px: (8, 16),
            center_modals: true,
            override_text: &override_text,
            cursor_override: None,
            #[cfg(feature = "kernel-override")]
            raster_override: None,
        };
        let rect = CellRect {
            x: 0,
            y: 0,
            w: 4,
            h: 2,
        };
        let highlight = Rgb(10, 20, 30);
        let pre_wrap_meta = TerminalNodeMeta {
            white_space: 3,
            ..TerminalNodeMeta::default()
        };

        paint_text(
            &ctx,
            &mut out,
            1,
            "ab cd",
            rect,
            rect,
            None,
            Some(highlight),
            false,
            false,
            Some(&pre_wrap_meta),
        );

        assert_eq!(out.grid.cell(0, 0).text, "a");
        assert_eq!(out.grid.cell(1, 0).text, "b");
        assert_eq!(out.grid.cell(2, 0).text, " ");
        assert_eq!(
            out.grid.cell(2, 0).style.bg,
            Some(highlight),
            "breaking space cell must be painted in pre-wrap mode"
        );
        assert_eq!(
            out.grid.cell(3, 0).style.bg,
            None,
            "trailing unused column after breaking space must remain unpainted"
        );
        assert_eq!(out.grid.cell(0, 1).text, "c");
        assert_eq!(out.grid.cell(1, 1).text, "d");
        assert_eq!(out.grid.cell(0, 1).style.bg, Some(highlight));
        assert_eq!(out.grid.cell(1, 1).style.bg, Some(highlight));

        // Contrast with normal wrapping: breaking space is dropped and cell (2, 0) is not painted.
        let mut normal_out = Painted {
            grid: Grid::new(4, 2),
            hits: Vec::new(),
            fields: Vec::new(),
            scrollers: Vec::new(),
            images: Vec::new(),
            layer: None,
            runs: Vec::new(),
            shown: Vec::new(),
        };
        paint_text(
            &ctx,
            &mut normal_out,
            1,
            "ab cd",
            rect,
            rect,
            None,
            Some(highlight),
            false,
            false,
            None,
        );
        assert_eq!(normal_out.grid.cell(0, 0).text, "a");
        assert_eq!(normal_out.grid.cell(1, 0).text, "b");
        assert_eq!(
            normal_out.grid.cell(2, 0).style.bg,
            None,
            "normal wrap drops the breaking space"
        );
        assert_eq!(normal_out.grid.cell(0, 1).text, "c");
        assert_eq!(normal_out.grid.cell(1, 1).text, "d");
    }

    #[test]
    fn paint_text_white_space_pre_preserves_and_nowrap_collapses_and_field_strips_controls() {
        let snapshot = Snapshot::default();
        let companion = TerminalCompanion::default();
        let scroll = HashMap::new();
        let images = Images::default();
        let mut override_text = HashMap::new();
        override_text.insert(1, "a\x1b]52;c;\x07b".to_string());
        let ctx = PaintContext {
            snapshot: &snapshot,
            companion: &companion,
            focus: Some(1),
            scroll: &scroll,
            caret: 0,
            dark: true,
            colors: ColorDepth::TrueColor,
            images: &images,
            surfaces: None,
            cell_px: (8, 16),
            center_modals: true,
            override_text: &override_text,
            cursor_override: None,
            #[cfg(feature = "kernel-override")]
            raster_override: None,
        };
        let rect = CellRect {
            x: 0,
            y: 0,
            w: 12,
            h: 1,
        };

        // `white-space: pre` (wire code 2) preserves spaces and does not wrap.
        let mut pre_out = Painted {
            grid: Grid::new(12, 1),
            hits: Vec::new(),
            fields: Vec::new(),
            scrollers: Vec::new(),
            images: Vec::new(),
            layer: None,
            runs: Vec::new(),
            shown: Vec::new(),
        };
        let pre_meta = TerminalNodeMeta {
            white_space: 2,
            ..TerminalNodeMeta::default()
        };
        paint_text(
            &ctx,
            &mut pre_out,
            1,
            "  a  b",
            rect,
            rect,
            None,
            None,
            false,
            false,
            Some(&pre_meta),
        );
        assert_eq!(pre_out.grid.cell(0, 0).text, " ");
        assert_eq!(pre_out.grid.cell(1, 0).text, " ");
        assert_eq!(pre_out.grid.cell(2, 0).text, "a");
        assert_eq!(pre_out.grid.cell(3, 0).text, " ");
        assert_eq!(pre_out.grid.cell(4, 0).text, " ");
        assert_eq!(pre_out.grid.cell(5, 0).text, "b");

        // `paint_field` strips C0/C1 control characters from values and placeholders.
        let mut field_out = Painted {
            grid: Grid::new(12, 1),
            hits: Vec::new(),
            fields: Vec::new(),
            scrollers: Vec::new(),
            images: Vec::new(),
            layer: None,
            runs: Vec::new(),
            shown: Vec::new(),
        };
        paint_field(
            &ctx,
            &mut field_out,
            1,
            rect,
            rect,
            None,
            None,
            false,
            true,
            None,
        );
        let row = field_out.grid.row_sgr(0);
        assert!(
            !row.contains("\x1b]52;") && !row.contains('\x07'),
            "raw control bytes leaked into field output: {row:?}"
        );
        assert_eq!(field_out.grid.cell(0, 0).text, "a");
        assert_eq!(field_out.grid.cell(1, 0).text, " ");
    }
}
