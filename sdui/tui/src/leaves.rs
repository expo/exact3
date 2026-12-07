//! Rich terminal leaf renderers for `<chart>`, `<math>`, and `<diagram>` (`LLP 1210.000` D6).
//!
//! - `<chart>`: High-resolution Unicode Braille (`⠀`–`⣿`, 2×4 sub-pixels/cell) renderer for all
//!   6 `ChartMark` types with Y/X axis ticks, legend, and live keyboard/mouse scrub reticle — plus
//!   optional 24-bit half-block vector rasterization via `exact_terminal::image::Decoded`.
//! - `<math>`: 2D Unicode mathematical typesetter directly from the structural `MathBox` AST
//!   (stacked fraction vincula, Unicode superscripts/subscripts, tall brackets, matrices, radicals).
//! - `<diagram>`: 2D Unicode box-drawing flowchart/diagram renderer from `SDV1` (`VectorRecord` +
//!   positioned `LeafTextRun`s) with narrow-terminal vertical fallback so labels stay legible.

use crate::theme::TuiSduiTheme;
use exact_sdui_host::{ChartMark, ChartVectorLowering, LeafVectorScene};
use exact_sdui_wire::math_layout::MathBox;
use exact_terminal::image::Decoded;
use exact_terminal::{CellRect, Grid, Rgb, Style};
use exact_vector::record::{decode_runtime, Paint, Seg};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Rendering backend preference for `<chart>` and `<diagram>` leaves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GraphicsMode {
    /// Universal Unicode Braille charts + 2D Unicode math + box-drawing diagrams.
    #[default]
    Unicode,
    /// Rasterize `VectorRecord` paths into 24-bit RGB Unicode half-blocks (`▀`).
    HalfBlocks,
}

// ---------------------------------------------------------------------------
// Unicode Braille 2×4 Sub-Pixel Canvas
// ---------------------------------------------------------------------------

struct BrailleCanvas {
    cols: usize,
    rows: usize,
    bits: Vec<u8>,
}

impl BrailleCanvas {
    fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            bits: vec![0u8; cols.saturating_mul(rows)],
        }
    }

    fn px_w(&self) -> usize {
        self.cols * 2
    }

    fn px_h(&self) -> usize {
        self.rows * 4
    }

    fn set(&mut self, px: i32, py: i32) {
        if px < 0 || py < 0 {
            return;
        }
        let (px, py) = (px as usize, py as usize);
        if px >= self.px_w() || py >= self.px_h() {
            return;
        }
        let cx = px / 2;
        let cy = py / 4;
        let bit = match (px % 2, py % 4) {
            (0, 0) => 0x01,
            (0, 1) => 0x02,
            (0, 2) => 0x04,
            (0, 3) => 0x40,
            (1, 0) => 0x08,
            (1, 1) => 0x10,
            (1, 2) => 0x20,
            (1, 3) => 0x80,
            _ => 0,
        };
        self.bits[cy * self.cols + cx] |= bit;
    }

    fn draw_line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32) {
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.set(x0, y0);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    fn fill_down(&mut self, px: i32, py_top: i32) {
        let bottom = self.px_h() as i32 - 1;
        for py in py_top.max(0)..=bottom {
            self.set(px, py);
        }
    }

    fn ch(&self, cx: usize, cy: usize) -> char {
        let b = self.bits[cy * self.cols + cx];
        if b == 0 {
            ' '
        } else {
            char::from_u32(0x2800 + u32::from(b)).unwrap_or(' ')
        }
    }
}

// ---------------------------------------------------------------------------
// Text Put Helper
// ---------------------------------------------------------------------------

pub(crate) fn put_str(grid: &mut Grid, x: i32, y: i32, s: &str, style: Style, clip: CellRect) {
    let mut cx = x;
    for g in s.graphemes(true) {
        if g.chars().all(|c| c.is_control()) {
            continue;
        }
        let w = UnicodeWidthStr::width(g).clamp(1, 2);
        if cx + w as i32 > clip.x + clip.w {
            break;
        }
        if cx >= clip.x {
            grid.put(cx, y, g, w, style, clip);
        }
        cx += w as i32;
    }
}

pub(crate) fn display_cols(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

// ---------------------------------------------------------------------------
// `<chart>` Leaf Renderer
// ---------------------------------------------------------------------------

/// Preferred cell height for a `<chart>` leaf.
pub const fn chart_preferred_height(mark: ChartMark) -> i32 {
    match mark {
        ChartMark::Sparkline => 3,
        _ => 10,
    }
}

/// Paint a lowered `<chart>` into `rect`, returning the plot inner `CellRect` for mouse scrub.
pub fn paint_chart_leaf(
    chart: &ChartVectorLowering,
    rect: CellRect,
    clip: CellRect,
    grid: &mut Grid,
    theme: &TuiSduiTheme,
    focused: bool,
    scrub_idx: Option<usize>,
    graphics: GraphicsMode,
) -> CellRect {
    let r = rect.intersect(clip);
    if r.w < 6 || r.h < 2 {
        return CellRect {
            x: r.x,
            y: r.y,
            w: 0,
            h: 0,
        };
    }

    // Optional card background fill.
    grid.fill(r, clip, theme.bg_subtle);

    // Header row: legend + live scrub readout.
    let legend = chart.legend.first().map(String::as_str).unwrap_or("series");
    let header_style = Style {
        fg: Some(if focused { theme.fg_accent } else { theme.fg }),
        bg: Some(theme.bg_subtle),
        bold: true,
        ..Style::default()
    };
    let scrub_target = scrub_idx
        .and_then(|i| chart.hit_targets.get(i))
        .or_else(|| focused.then(|| chart.hit_targets.last()).flatten());
    let prefix = if focused { "▸ ◆ " } else { "  ◆ " };
    let header_text = if let Some(t) = scrub_target {
        format!("{prefix}{legend}  [{}] ", t.label)
    } else {
        format!("{prefix}{legend}  ({} pts) ", chart.hit_targets.len())
    };
    put_str(grid, r.x, r.y, &header_text, header_style, r);

    if graphics == GraphicsMode::HalfBlocks && r.h >= 4 {
        let plot = CellRect {
            x: r.x + 1,
            y: r.y + 1,
            w: (r.w - 2).max(1),
            h: (r.h - 2).max(1),
        };
        if let Some(decoded) = rasterize_vector_record(
            &chart.wire,
            (plot.w as u32 * 2).max(16),
            (plot.h as u32 * 4).max(16),
            theme.bg_subtle,
            theme.chart_primary,
            theme.dark,
        ) {
            paint_half_blocks(&decoded, plot, r, grid);
            return plot;
        }
    }

    if chart.hit_targets.is_empty() {
        put_str(
            grid,
            r.x + 1,
            r.y + 1,
            "(no data)",
            Style {
                fg: Some(theme.fg_muted),
                faint: true,
                ..Style::default()
            },
            r,
        );
        return r;
    }

    let show_axes = chart.mark != ChartMark::Sparkline && r.h >= 5 && r.w >= 20;
    let y_label_w: i32 = if show_axes {
        chart
            .y_ticks
            .iter()
            .map(|t| display_cols(t) as i32)
            .max()
            .unwrap_or(4)
            .clamp(4, 11)
    } else {
        0
    };
    let plot_x = r.x + if show_axes { y_label_w + 1 } else { 1 };
    let plot_y = r.y + 1;
    let plot_w = (r.x + r.w - plot_x - 1).max(2);
    let plot_h = (r.h - if show_axes { 3 } else { 1 }).max(1);
    let plot_rect = CellRect {
        x: plot_x,
        y: plot_y,
        w: plot_w,
        h: plot_h,
    };

    let axis_style = Style {
        fg: Some(theme.chart_axis),
        bg: Some(theme.bg_subtle),
        ..Style::default()
    };
    let data_style = Style {
        fg: Some(theme.chart_primary),
        bg: Some(theme.bg_subtle),
        ..Style::default()
    };

    // Draw Y-axis ticks & vertical rule.
    if show_axes {
        for row in 0..plot_h {
            grid.put(plot_x - 1, plot_y + row, "│", 1, axis_style, r);
        }
        if let Some(top_tick) = chart.y_ticks.last() {
            let trimmed: String = top_tick.chars().take(y_label_w as usize).collect();
            let pad = (y_label_w - display_cols(&trimmed) as i32).max(0);
            put_str(grid, r.x + pad, plot_y, &trimmed, axis_style, r);
        }
        if let Some(bot_tick) = chart.y_ticks.first() {
            let trimmed: String = bot_tick.chars().take(y_label_w as usize).collect();
            let pad = (y_label_w - display_cols(&trimmed) as i32).max(0);
            put_str(
                grid,
                r.x + pad,
                plot_y + plot_h - 1,
                &trimmed,
                axis_style,
                r,
            );
        }
    }

    // Compute value bounds from hit targets.
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for t in &chart.hit_targets {
        if t.raw_y.is_finite() {
            min_y = min_y.min(t.raw_y);
            max_y = max_y.max(t.raw_y);
        }
    }
    if !min_y.is_finite() || !max_y.is_finite() {
        min_y = 0.0;
        max_y = 1.0;
    }
    if (max_y - min_y).abs() < f64::EPSILON {
        min_y -= 1.0;
        max_y += 1.0;
    }
    if matches!(chart.mark, ChartMark::Bar | ChartMark::Area) && min_y > 0.0 {
        min_y = 0.0;
    }

    let mut canvas = BrailleCanvas::new(plot_w as usize, plot_h as usize);
    let pw = (canvas.px_w() as i32 - 1).max(1);
    let ph = (canvas.px_h() as i32 - 1).max(1);
    let n = chart.hit_targets.len();

    let map_point = |idx: usize, val: f64| -> (i32, i32) {
        let tx = if n <= 1 {
            0.5
        } else {
            idx as f64 / (n - 1) as f64
        };
        let ty = ((val - min_y) / (max_y - min_y)).clamp(0.0, 1.0);
        let px = (tx * pw as f64).round() as i32;
        let py = ((1.0 - ty) * ph as f64).round() as i32;
        (px, py)
    };

    match chart.mark {
        ChartMark::Line | ChartMark::Sparkline => {
            let mut prev: Option<(i32, i32)> = None;
            for (i, t) in chart.hit_targets.iter().enumerate() {
                let pt = map_point(i, t.raw_y);
                if let Some((x0, y0)) = prev {
                    canvas.draw_line(x0, y0, pt.0, pt.1);
                } else {
                    canvas.set(pt.0, pt.1);
                }
                prev = Some(pt);
            }
        }
        ChartMark::Area => {
            let mut prev: Option<(i32, i32)> = None;
            for (i, t) in chart.hit_targets.iter().enumerate() {
                let pt = map_point(i, t.raw_y);
                if let Some((x0, y0)) = prev {
                    let steps = (pt.0 - x0).abs().max(1);
                    for s in 0..=steps {
                        let frac = s as f32 / steps as f32;
                        let ix = x0 + ((pt.0 - x0) as f32 * frac).round() as i32;
                        let iy = y0 + ((pt.1 - y0) as f32 * frac).round() as i32;
                        canvas.fill_down(ix, iy);
                    }
                } else {
                    canvas.fill_down(pt.0, pt.1);
                }
                prev = Some(pt);
            }
        }
        ChartMark::Bar => {
            let bar_w = (canvas.px_w() / n.max(1)).clamp(1, 6) as i32;
            for (i, t) in chart.hit_targets.iter().enumerate() {
                let (cx, py) = map_point(i, t.raw_y);
                let half = (bar_w / 2).max(0);
                for bx in (cx - half)..=(cx + half) {
                    canvas.fill_down(bx, py);
                }
            }
        }
        ChartMark::Scatter => {
            for (i, t) in chart.hit_targets.iter().enumerate() {
                let (px, py) = map_point(i, t.raw_y);
                canvas.set(px, py);
                canvas.set(px + 1, py);
                canvas.set(px, py + 1);
                canvas.set(px + 1, py + 1);
            }
        }
        ChartMark::Pie => {
            let cx = pw as f32 * 0.5;
            let cy = ph as f32 * 0.5;
            let rad = (cx.min(cy) - 1.0).max(2.0);
            let total: f64 = chart
                .hit_targets
                .iter()
                .map(|t| t.raw_y.abs())
                .sum::<f64>()
                .max(1e-9);
            for deg in 0..180 {
                let ang = (deg as f32) * std::f32::consts::TAU / 180.0;
                let px = (cx + rad * ang.cos()).round() as i32;
                let py = (cy + rad * ang.sin()).round() as i32;
                canvas.set(px, py);
            }
            let mut acc = 0.0f64;
            for t in &chart.hit_targets {
                let ang = (acc / total) as f32 * std::f32::consts::TAU;
                let ex = (cx + rad * ang.cos()).round() as i32;
                let ey = (cy + rad * ang.sin()).round() as i32;
                canvas.draw_line(cx.round() as i32, cy.round() as i32, ex, ey);
                acc += t.raw_y.abs();
            }
        }
    }

    // Paint Braille cells into the grid.
    let mut tmp = [0u8; 4];
    for cy in 0..canvas.rows {
        for cx in 0..canvas.cols {
            let ch = canvas.ch(cx, cy);
            if ch != ' ' {
                let s = ch.encode_utf8(&mut tmp);
                grid.put(plot_x + cx as i32, plot_y + cy as i32, s, 1, data_style, r);
            }
        }
    }

    // Paint active vertical scrub reticle.
    if let Some(sel) = scrub_idx.filter(|&i| i < n) {
        let (px, _) = map_point(sel, chart.hit_targets[sel].raw_y);
        let reticle_col = plot_x + (px / 2).clamp(0, plot_w - 1);
        let ret_style = Style {
            fg: Some(theme.chart_reticle),
            bg: Some(theme.bg_subtle),
            bold: true,
            ..Style::default()
        };
        for row in 0..plot_h {
            grid.put(reticle_col, plot_y + row, "│", 1, ret_style, r);
        }
    }

    // Draw X-axis rule and tick labels.
    if show_axes {
        let axis_y = plot_y + plot_h;
        grid.put(plot_x - 1, axis_y, "└", 1, axis_style, r);
        for col in 0..plot_w {
            grid.put(plot_x + col, axis_y, "─", 1, axis_style, r);
        }
        let tick_y = axis_y + 1;
        if tick_y < r.y + r.h && !chart.x_ticks.is_empty() {
            if let Some(first) = chart.x_ticks.first() {
                put_str(grid, plot_x, tick_y, first, axis_style, r);
            }
            if chart.x_ticks.len() >= 2 {
                if let Some(last) = chart.x_ticks.last() {
                    let lw = display_cols(last) as i32;
                    let lx = (plot_x + plot_w - lw).max(plot_x);
                    put_str(grid, lx, tick_y, last, axis_style, r);
                }
            }
        }
    }

    plot_rect
}

// ---------------------------------------------------------------------------
// `<math>` 2D Unicode Box Typesetter
// ---------------------------------------------------------------------------

/// 2D character-cell layout of a `MathBox` expression with baseline tracking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MathGrid2D {
    pub lines: Vec<String>,
    pub baseline: usize,
    pub width: usize,
}

impl MathGrid2D {
    fn single(s: String) -> Self {
        let width = display_cols(&s);
        Self {
            lines: vec![s],
            baseline: 0,
            width,
        }
    }

    fn hcat(parts: Vec<Self>) -> Self {
        if parts.is_empty() {
            return Self::single(String::new());
        }
        let max_above = parts.iter().map(|p| p.baseline).max().unwrap_or(0);
        let max_below = parts
            .iter()
            .map(|p| p.lines.len().saturating_sub(p.baseline + 1))
            .max()
            .unwrap_or(0);
        let total_h = max_above + 1 + max_below;
        let mut lines = vec![String::new(); total_h];
        let mut total_w = 0usize;
        for part in parts {
            let top_pad = max_above - part.baseline;
            for (row, line) in lines.iter_mut().enumerate() {
                if row >= top_pad && row < top_pad + part.lines.len() {
                    let seg = &part.lines[row - top_pad];
                    line.push_str(seg);
                    let used = display_cols(seg);
                    for _ in used..part.width {
                        line.push(' ');
                    }
                } else {
                    for _ in 0..part.width {
                        line.push(' ');
                    }
                }
            }
            total_w += part.width;
        }
        Self {
            lines,
            baseline: max_above,
            width: total_w,
        }
    }

    fn center_in(&self, target_w: usize) -> Vec<String> {
        let left = target_w.saturating_sub(self.width) / 2;
        let right = target_w.saturating_sub(self.width + left);
        self.lines
            .iter()
            .map(|l| {
                let mut s = String::with_capacity(target_w + 8);
                for _ in 0..left {
                    s.push(' ');
                }
                s.push_str(l);
                let pad = self.width.saturating_sub(display_cols(l)) + right;
                for _ in 0..pad {
                    s.push(' ');
                }
                s
            })
            .collect()
    }
}

fn to_superscript_str(s: &str) -> Option<String> {
    let mut out = String::new();
    for ch in s.chars() {
        let mapped = match ch {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            '+' => '⁺',
            '-' | '−' => '⁻',
            '=' => '⁼',
            '(' => '⁽',
            ')' => '⁾',
            'n' => 'ⁿ',
            'i' => 'ⁱ',
            'x' => 'ˣ',
            'y' => 'ʸ',
            'a' => 'ᵃ',
            'b' => 'ᵇ',
            'k' => 'ᵏ',
            'm' => 'ᵐ',
            't' => 'ᵗ',
            ' ' => ' ',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

fn to_subscript_str(s: &str) -> Option<String> {
    let mut out = String::new();
    for ch in s.chars() {
        let mapped = match ch {
            '0' => '₀',
            '1' => '₁',
            '2' => '₂',
            '3' => '₃',
            '4' => '₄',
            '5' => '₅',
            '6' => '₆',
            '7' => '₇',
            '8' => '₈',
            '9' => '₉',
            '+' => '₊',
            '-' | '−' => '₋',
            '=' => '₌',
            '(' => '₍',
            ')' => '₎',
            'a' => 'ₐ',
            'e' => 'ₑ',
            'i' => 'ᵢ',
            'j' => 'ⱼ',
            'k' => 'ₖ',
            'm' => 'ₘ',
            'n' => 'ₙ',
            'o' => 'ₒ',
            'p' => 'ₚ',
            'r' => 'ᵣ',
            's' => 'ₛ',
            't' => 'ₜ',
            'u' => 'ᵤ',
            'v' => 'ᵥ',
            'x' => 'ₓ',
            ' ' => ' ',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

/// Lay out a `MathBox` AST into a 2D Unicode character grid.
pub fn render_math_box_2d(node: &MathBox) -> MathGrid2D {
    match node {
        MathBox::Ident(s) | MathBox::Number(s) | MathBox::Text(s) => MathGrid2D::single(s.clone()),
        MathBox::Op(op) => {
            let spaced = match op.as_str() {
                "=" | "+" | "-" | "−" | "±" | "×" | "·" | "≤" | "≥" | "≠" | "→" => {
                    format!(" {op} ")
                }
                _ => op.clone(),
            };
            MathGrid2D::single(spaced)
        }
        MathBox::Row(items) => {
            let mut parts = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                if i > 0
                    && matches!(item, MathBox::Frac { .. })
                    && matches!(
                        items[i - 1],
                        MathBox::Ident(_) | MathBox::Number(_) | MathBox::Delimited { .. }
                    )
                {
                    parts.push(MathGrid2D::single(" ".into()));
                }
                parts.push(render_math_box_2d(item));
            }
            MathGrid2D::hcat(parts)
        }
        MathBox::Frac { num, den } => {
            let n = render_math_box_2d(num);
            let d = render_math_box_2d(den);
            let width = n.width.max(d.width) + 2;
            let mut lines = n.center_in(width);
            let baseline = lines.len();
            lines.push("─".repeat(width));
            lines.extend(d.center_in(width));
            MathGrid2D {
                lines,
                baseline,
                width,
            }
        }
        MathBox::Sqrt { body, index } => {
            let b = render_math_box_2d(body);
            let idx_prefix = index
                .as_deref()
                .map(|ix| {
                    let g = render_math_box_2d(ix);
                    let flat = g.lines.join("");
                    to_superscript_str(&flat).unwrap_or(flat)
                })
                .unwrap_or_default();
            if b.lines.len() == 1 {
                return MathGrid2D::single(format!("{idx_prefix}√({})", b.lines[0].trim()));
            }
            let prefix_w = display_cols(&idx_prefix) + 2;
            let width = prefix_w + b.width + 1;
            let mut lines = Vec::with_capacity(b.lines.len() + 1);
            lines.push(format!(
                "{}┌{}",
                " ".repeat(prefix_w.saturating_sub(1)),
                "─".repeat(b.width + 1)
            ));
            for (i, bl) in b.lines.iter().enumerate() {
                if i + 1 == b.lines.len() {
                    lines.push(format!("{idx_prefix}╲│{bl} "));
                } else {
                    lines.push(format!("{}│{bl} ", " ".repeat(prefix_w.saturating_sub(1))));
                }
            }
            MathGrid2D {
                lines,
                baseline: b.baseline + 1,
                width,
            }
        }
        MathBox::Sup { base, sup } => {
            let b = render_math_box_2d(base);
            let s = render_math_box_2d(sup);
            if s.lines.len() == 1 {
                if let Some(uni) = to_superscript_str(s.lines[0].trim()) {
                    return MathGrid2D::hcat(vec![b, MathGrid2D::single(uni)]);
                }
            }
            MathGrid2D::hcat(vec![
                b,
                MathGrid2D::single("^".into()),
                MathGrid2D::single(format!("({})", s.lines.join(" ").trim())),
            ])
        }
        MathBox::Sub { base, sub } => {
            let b = render_math_box_2d(base);
            let s = render_math_box_2d(sub);
            if s.lines.len() == 1 {
                if let Some(uni) = to_subscript_str(s.lines[0].trim()) {
                    return MathGrid2D::hcat(vec![b, MathGrid2D::single(uni)]);
                }
            }
            MathGrid2D::hcat(vec![
                b,
                MathGrid2D::single("_".into()),
                MathGrid2D::single(format!("({})", s.lines.join(" ").trim())),
            ])
        }
        MathBox::SubSup { base, sub, sup } => {
            let b = render_math_box_2d(base);
            let sb = render_math_box_2d(sub);
            let sp = render_math_box_2d(sup);
            let sb_str = if sb.lines.len() == 1 {
                to_subscript_str(sb.lines[0].trim())
                    .unwrap_or_else(|| format!("_{}", sb.lines[0].trim()))
            } else {
                format!("_({})", sb.lines.join(" ").trim())
            };
            let sp_str = if sp.lines.len() == 1 {
                to_superscript_str(sp.lines[0].trim())
                    .unwrap_or_else(|| format!("^{}", sp.lines[0].trim()))
            } else {
                format!("^({})", sp.lines.join(" ").trim())
            };
            MathGrid2D::hcat(vec![
                b,
                MathGrid2D::single(sb_str),
                MathGrid2D::single(sp_str),
            ])
        }
        MathBox::Delimited { open, body, close } => {
            let b = render_math_box_2d(body);
            if b.lines.len() == 1 {
                return MathGrid2D::hcat(vec![
                    MathGrid2D::single(open.clone()),
                    b,
                    MathGrid2D::single(close.clone()),
                ]);
            }
            let h = b.lines.len();
            let mut lines = Vec::with_capacity(h);
            for (i, bl) in b.lines.iter().enumerate() {
                let l = match (open.as_str(), i) {
                    ("(", 0) => "⎛",
                    ("(", r) if r + 1 == h => "⎝",
                    ("(", _) => "⎜",
                    ("[", 0) => "⎡",
                    ("[", r) if r + 1 == h => "⎣",
                    ("[", _) => "⎢",
                    _ => open.as_str(),
                };
                let r_ch = match (close.as_str(), i) {
                    (")", 0) => "⎞",
                    (")", r) if r + 1 == h => "⎠",
                    (")", _) => "⎟",
                    ("]", 0) => "⎤",
                    ("]", r) if r + 1 == h => "⎦",
                    ("]", _) => "⎥",
                    _ => close.as_str(),
                };
                lines.push(format!("{l}{bl}{r_ch}"));
            }
            let width = lines.iter().map(|l| display_cols(l)).max().unwrap_or(0);
            MathGrid2D {
                lines,
                baseline: b.baseline,
                width,
            }
        }
        MathBox::Matrix { rows } => {
            if rows.is_empty() {
                return MathGrid2D::single("[]".into());
            }
            let rendered: Vec<Vec<MathGrid2D>> = rows
                .iter()
                .map(|r| r.iter().map(render_math_box_2d).collect())
                .collect();
            let ncols = rendered.iter().map(Vec::len).max().unwrap_or(0);
            let mut col_w = vec![0usize; ncols];
            for row in &rendered {
                for (c, cell) in row.iter().enumerate() {
                    col_w[c] = col_w[c].max(cell.width);
                }
            }
            let mut out_lines = Vec::new();
            for row in rendered {
                let mut row_parts = Vec::new();
                for (c, cell) in row.into_iter().enumerate() {
                    if c > 0 {
                        row_parts.push(MathGrid2D::single("  ".into()));
                    }
                    let centered = cell.center_in(col_w[c]);
                    row_parts.push(MathGrid2D {
                        lines: centered,
                        baseline: cell.baseline,
                        width: col_w[c],
                    });
                }
                let joined = MathGrid2D::hcat(row_parts);
                out_lines.extend(joined.lines);
            }
            let h = out_lines.len();
            let wrapped: Vec<String> = out_lines
                .into_iter()
                .enumerate()
                .map(|(i, l)| {
                    let (lb, rb) = if h == 1 {
                        ("[ ", " ]")
                    } else if i == 0 {
                        ("⎡ ", " ⎤")
                    } else if i + 1 == h {
                        ("⎣ ", " ⎦")
                    } else {
                        ("⎢ ", " ⎥")
                    };
                    format!("{lb}{l}{rb}")
                })
                .collect();
            let width = wrapped.iter().map(|l| display_cols(l)).max().unwrap_or(0);
            MathGrid2D {
                baseline: h / 2,
                lines: wrapped,
                width,
            }
        }
    }
}

/// Measure how many rows a `<math>` leaf needs.
pub fn math_preferred_height(ast: Option<&MathBox>) -> i32 {
    match ast {
        Some(m) => (render_math_box_2d(m).lines.len() as i32 + 2).clamp(3, 12),
        None => 3,
    }
}

/// Paint a `<math>` leaf inside `rect`.
pub fn paint_math_leaf(
    ast: Option<&MathBox>,
    sdv1: Option<&LeafVectorScene>,
    fallback: &str,
    rect: CellRect,
    clip: CellRect,
    grid: &mut Grid,
    theme: &TuiSduiTheme,
) {
    let r = rect.intersect(clip);
    if r.w < 4 || r.h < 1 {
        return;
    }
    grid.fill(r, clip, theme.bg_subtle);
    let math_style = Style {
        fg: Some(theme.fg),
        bg: Some(theme.bg_subtle),
        bold: true,
        ..Style::default()
    };
    let lines: Vec<String> = if let Some(m) = ast {
        render_math_box_2d(m).lines
    } else if let Some(scene) = sdv1 {
        let joined = scene
            .runs
            .iter()
            .map(|run| run.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        vec![joined]
    } else {
        vec![fallback.to_owned()]
    };
    let start_y = r.y + ((r.h - lines.len() as i32) / 2).max(0);
    for (i, line) in lines.iter().enumerate() {
        let y = start_y + i as i32;
        if y >= r.y + r.h {
            break;
        }
        let lw = display_cols(line) as i32;
        let x = r.x + ((r.w - lw) / 2).max(1);
        put_str(grid, x, y, line, math_style, r);
    }
}

// ---------------------------------------------------------------------------
// `<diagram>` 2D Box-Drawing Renderer
// ---------------------------------------------------------------------------

/// Preferred cell height for a `<diagram>` leaf.
pub fn diagram_preferred_height(scene: Option<&LeafVectorScene>) -> i32 {
    match scene {
        Some(s) => {
            let count = s.runs.len().max(2) as i32;
            (count * 3).clamp(7, 16)
        }
        None => 5,
    }
}

/// Paint a `<diagram>` leaf from its validated `SDV1` `LeafVectorScene`.
pub fn paint_diagram_leaf(
    scene: Option<&LeafVectorScene>,
    fallback: &str,
    rect: CellRect,
    clip: CellRect,
    grid: &mut Grid,
    theme: &TuiSduiTheme,
    graphics: GraphicsMode,
) {
    let r = rect.intersect(clip);
    if r.w < 6 || r.h < 2 {
        return;
    }
    grid.fill(r, clip, theme.bg_subtle);

    let Some(scene) = scene else {
        put_str(
            grid,
            r.x + 1,
            r.y + 1,
            fallback,
            Style {
                fg: Some(theme.fg_muted),
                bg: Some(theme.bg_subtle),
                ..Style::default()
            },
            r,
        );
        return;
    };

    if graphics == GraphicsMode::HalfBlocks && r.h >= 5 {
        if let Some(decoded) = rasterize_vector_record(
            &scene.vector_wire,
            (r.w as u32 * 2).max(24),
            (r.h as u32 * 4).max(24),
            theme.bg_subtle,
            theme.fg_accent,
            theme.dark,
        ) {
            paint_half_blocks(&decoded, r, clip, grid);
            // Overlay crisp text labels on top of the half-block backdrop.
            let label_style = Style {
                fg: Some(theme.fg),
                bg: Some(theme.bg_card),
                bold: true,
                ..Style::default()
            };
            for run in &scene.runs {
                let cx =
                    r.x + ((run.x + run.width * 0.5) / scene.width * r.w as f32).round() as i32;
                let cy =
                    r.y + ((run.y + run.height * 0.5) / scene.height * r.h as f32).round() as i32;
                let lw = display_cols(&run.text) as i32;
                let tx = (cx - lw / 2).clamp(r.x, (r.x + r.w - lw).max(r.x));
                let ty = cy.clamp(r.y, r.y + r.h - 1);
                put_str(grid, tx, ty, &run.text, label_style, r);
            }
            return;
        }
    }

    let box_style = Style {
        fg: Some(theme.border_focus),
        bg: Some(theme.bg_card),
        ..Style::default()
    };
    let label_style = Style {
        fg: Some(theme.fg),
        bg: Some(theme.bg_card),
        bold: true,
        ..Style::default()
    };
    let edge_style = Style {
        fg: Some(theme.chart_axis),
        bg: Some(theme.bg_subtle),
        ..Style::default()
    };
    let edge_label_style = Style {
        fg: Some(theme.fg_muted),
        bg: Some(theme.bg_subtle),
        italic: true,
        ..Style::default()
    };

    // Collect node rectangles and connector polylines from the decoded `VectorRecord`.
    let mut node_rects: Vec<(f32, f32, f32, f32)> = Vec::new();
    let mut edges: Vec<Vec<(f32, f32)>> = Vec::new();
    if let Ok(record) = decode_runtime(&scene.vector_wire) {
        for node in &record.nodes {
            let Some(shape) = &node.shape else { continue };
            let segs = shape.geometry.segments();
            let mut pts = Vec::new();
            let mut closed = false;
            for seg in segs {
                match seg {
                    Seg::Move(x, y) | Seg::Line(x, y) | Seg::Cubic(_, _, _, _, x, y) => {
                        pts.push((x, y))
                    }
                    Seg::Close => closed = true,
                }
            }
            if pts.len() < 2 {
                continue;
            }
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            );
            for &(x, y) in &pts {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
            let bw = max_x - min_x;
            let bh = max_y - min_y;
            if (closed || !matches!(shape.fill, Paint::None)) && bw >= 24.0 && bh >= 16.0 {
                node_rects.push((min_x, min_y, bw, bh));
            } else if bw > 8.0 || bh > 8.0 {
                edges.push(pts);
            }
        }
    }

    let inner = CellRect {
        x: r.x + 1,
        y: r.y,
        w: (r.w - 2).max(4),
        h: r.h,
    };
    let map_x = |vx: f32| -> i32 {
        inner.x + ((vx / scene.width).clamp(0.0, 1.0) * (inner.w - 1) as f32).round() as i32
    };
    let map_y = |vy: f32| -> i32 {
        inner.y + ((vy / scene.height).clamp(0.0, 1.0) * (inner.h - 1) as f32).round() as i32
    };

    // Draw connectors first so node boxes paint cleanly on top.
    for poly in &edges {
        for pair in poly.windows(2) {
            let (x0, y0) = (map_x(pair[0].0), map_y(pair[0].1));
            let (x1, y1) = (map_x(pair[1].0), map_y(pair[1].1));
            draw_cell_connector(grid, x0, y0, x1, y1, edge_style, r);
        }
    }

    // Separate node labels from edge labels (a label inside a node rect belongs to that node).
    let mut node_box_cells: Vec<CellRect> = Vec::with_capacity(node_rects.len());
    for &(nx, ny, nw, nh) in &node_rects {
        let x0 = map_x(nx);
        let y0 = map_y(ny);
        let x1 = map_x(nx + nw).max(x0 + 4);
        let y1 = map_y(ny + nh).max(y0 + 2);
        let br = CellRect {
            x: x0,
            y: y0,
            w: (x1 - x0 + 1).min(r.x + r.w - x0),
            h: (y1 - y0 + 1).min(r.y + r.h - y0),
        };
        draw_box_border(grid, br, r, box_style, Some(theme.bg_card));
        node_box_cells.push(br);
    }

    // Paint every `LeafTextRun`, centering inside its containing box when matched.
    for run in &scene.runs {
        let rx_mid = run.x + run.width * 0.5;
        let ry_mid = run.y + run.height * 0.5;
        let matched_box = node_rects
            .iter()
            .enumerate()
            .find_map(|(i, &(nx, ny, nw, nh))| {
                if rx_mid >= nx - 4.0
                    && rx_mid <= nx + nw + 4.0
                    && ry_mid >= ny - 4.0
                    && ry_mid <= ny + nh + 4.0
                {
                    node_box_cells.get(i).copied()
                } else {
                    None
                }
            });
        let lw = display_cols(&run.text) as i32;
        if let Some(br) = matched_box {
            let ty = br.y + br.h / 2;
            let tx = (br.x + (br.w - lw) / 2).clamp(br.x + 1, (br.x + br.w - lw - 1).max(br.x + 1));
            let clip_box = CellRect {
                x: br.x + 1,
                y: br.y,
                w: (br.w - 2).max(1),
                h: br.h,
            }
            .intersect(r);
            put_str(grid, tx, ty, &run.text, label_style, clip_box);
        } else {
            let cx = map_x(rx_mid);
            let cy = map_y(ry_mid);
            let tx = (cx - lw / 2).clamp(r.x, (r.x + r.w - lw).max(r.x));
            put_str(grid, tx, cy, &run.text, edge_label_style, r);
        }
    }
}

fn draw_cell_connector(
    grid: &mut Grid,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    style: Style,
    clip: CellRect,
) {
    let mut x = x0;
    let mut y = y0;
    let step_x = (x1 - x0).signum();
    let step_y = (y1 - y0).signum();
    while x != x1 {
        let ch = if x + step_x == x1 && y == y1 {
            if step_x > 0 {
                "▶"
            } else {
                "◀"
            }
        } else {
            "─"
        };
        grid.put(x, y, ch, 1, style, clip);
        x += step_x;
    }
    while y != y1 {
        let ch = if y + step_y == y1 {
            if step_y > 0 {
                "▼"
            } else {
                "▲"
            }
        } else {
            "│"
        };
        grid.put(x, y, ch, 1, style, clip);
        y += step_y;
    }
}

pub(crate) fn draw_box_border(
    grid: &mut Grid,
    rect: CellRect,
    clip: CellRect,
    border_style: Style,
    fill_bg: Option<Rgb>,
) {
    if rect.w < 2 || rect.h < 2 {
        return;
    }
    if let Some(bg) = fill_bg {
        grid.fill(rect, clip, bg);
    }
    let x0 = rect.x;
    let y0 = rect.y;
    let x1 = rect.x + rect.w - 1;
    let y1 = rect.y + rect.h - 1;
    grid.put(x0, y0, "╭", 1, border_style, clip);
    grid.put(x1, y0, "╮", 1, border_style, clip);
    grid.put(x0, y1, "╰", 1, border_style, clip);
    grid.put(x1, y1, "╯", 1, border_style, clip);
    for x in (x0 + 1)..x1 {
        grid.put(x, y0, "─", 1, border_style, clip);
        grid.put(x, y1, "─", 1, border_style, clip);
    }
    for y in (y0 + 1)..y1 {
        grid.put(x0, y, "│", 1, border_style, clip);
        grid.put(x1, y, "│", 1, border_style, clip);
    }
}

// ---------------------------------------------------------------------------
// Bounded VectorRecord -> RGBA Rasterizer + Half-Block Painter
// ---------------------------------------------------------------------------

fn resolve_paint(paint: &Paint, fallback: Rgb, dark: bool) -> Option<Rgb> {
    match *paint {
        Paint::None => None,
        Paint::Current | Paint::Row(_) => Some(fallback),
        Paint::Color { light, dark: d } => {
            let rgba = if dark && d != 0 { d } else { light };
            if (rgba & 0xff) == 0 {
                None
            } else {
                Some(Rgb(
                    ((rgba >> 24) & 0xff) as u8,
                    ((rgba >> 16) & 0xff) as u8,
                    ((rgba >> 8) & 0xff) as u8,
                ))
            }
        }
    }
}

/// Rasterize a validated `exact_vector::record::Record` binary payload into an in-memory
/// [`Decoded`] RGBA image for half-block (`▀`) or Kitty/iTerm2 terminal graphics output.
pub fn rasterize_vector_record(
    wire: &[u8],
    px_w: u32,
    px_h: u32,
    bg: Rgb,
    fg_fallback: Rgb,
    dark: bool,
) -> Option<Decoded> {
    let w = px_w.clamp(1, 512);
    let h = px_h.clamp(1, 512);
    let record = decode_runtime(wire).ok()?;
    let [vx, vy, vw, vh] = record.view_box.unwrap_or([0.0, 0.0, w as f32, h as f32]);
    if vw <= 0.0 || vh <= 0.0 {
        return None;
    }

    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for chunk in rgba.chunks_exact_mut(4) {
        chunk[0] = bg.0;
        chunk[1] = bg.1;
        chunk[2] = bg.2;
        chunk[3] = 255;
    }

    let plot = |buf: &mut [u8], x: i32, y: i32, color: Rgb| {
        if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
            return;
        }
        let idx = ((y as u32 * w + x as u32) * 4) as usize;
        buf[idx] = color.0;
        buf[idx + 1] = color.1;
        buf[idx + 2] = color.2;
        buf[idx + 3] = 255;
    };

    let map_pt = |x: f32, y: f32| -> (i32, i32) {
        let sx = (((x - vx) / vw) * (w - 1) as f32).round() as i32;
        let sy = (((y - vy) / vh) * (h - 1) as f32).round() as i32;
        (sx, sy)
    };

    for node in &record.nodes {
        let Some(shape) = &node.shape else { continue };
        let segs = shape.geometry.segments();
        let mut pts: Vec<(i32, i32)> = Vec::new();
        let mut closed = false;
        for seg in segs {
            match seg {
                Seg::Move(x, y) | Seg::Line(x, y) | Seg::Cubic(_, _, _, _, x, y) => {
                    pts.push(map_pt(x, y))
                }
                Seg::Close => closed = true,
            }
        }
        if pts.len() < 2 {
            continue;
        }
        // Simple scanline fill for closed polygons.
        if closed {
            if let Some(fill) = resolve_paint(&shape.fill, fg_fallback, dark) {
                let min_y = pts.iter().map(|p| p.1).min().unwrap_or(0).max(0);
                let max_y = pts.iter().map(|p| p.1).max().unwrap_or(0).min(h as i32 - 1);
                let mut xs = Vec::new();
                for sy in min_y..=max_y {
                    xs.clear();
                    for i in 0..pts.len() {
                        let (x0, y0) = pts[i];
                        let (x1, y1) = pts[(i + 1) % pts.len()];
                        if (y0 <= sy && y1 > sy) || (y1 <= sy && y0 > sy) {
                            let ix = x0 + ((sy - y0) * (x1 - x0)) / (y1 - y0);
                            xs.push(ix);
                        }
                    }
                    xs.sort_unstable();
                    for span in xs.chunks_exact(2) {
                        for sx in span[0].max(0)..=span[1].min(w as i32 - 1) {
                            plot(&mut rgba, sx, sy, fill);
                        }
                    }
                }
            }
        }
        // Bresenham stroke over all segments.
        if let Some(stroke) = resolve_paint(&shape.stroke, fg_fallback, dark) {
            let count = if closed { pts.len() } else { pts.len() - 1 };
            for i in 0..count {
                let (mut x0, mut y0) = pts[i];
                let (x1, y1) = pts[(i + 1) % pts.len()];
                let dx = (x1 - x0).abs();
                let sx = if x0 < x1 { 1 } else { -1 };
                let dy = -(y1 - y0).abs();
                let sy = if y0 < y1 { 1 } else { -1 };
                let mut err = dx + dy;
                loop {
                    plot(&mut rgba, x0, y0, stroke);
                    if x0 == x1 && y0 == y1 {
                        break;
                    }
                    let e2 = 2 * err;
                    if e2 >= dy {
                        err += dy;
                        x0 += sx;
                    }
                    if e2 <= dx {
                        err += dx;
                        y0 += sy;
                    }
                }
            }
        }
    }

    Some(Decoded {
        width: w,
        height: h,
        rgba,
        png: Vec::new(),
    })
}

/// Paint a [`Decoded`] RGBA image into `rect` using Unicode upper half-blocks (`▀`).
pub fn paint_half_blocks(decoded: &Decoded, rect: CellRect, clip: CellRect, grid: &mut Grid) {
    let r = rect.intersect(clip);
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    let rows = decoded.half_blocks(r.w as usize, r.h as usize);
    for (cy, row) in rows.iter().enumerate() {
        for (cx, &(top, bot)) in row.iter().enumerate() {
            grid.put(
                r.x + cx as i32,
                r.y + cy as i32,
                "▀",
                1,
                Style {
                    fg: Some(top),
                    bg: Some(bot),
                    ..Style::default()
                },
                r,
            );
        }
    }
}
