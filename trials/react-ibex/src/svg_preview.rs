//! Renders `exact_painted::Read` frames (computed by `CoreLayoutDriver` and published by
//! `exact-scene`) into SVG and a self-contained HTML comparison report.

use exact_painted::Read;
use std::fmt::Write;

fn rgba_css(rgba: u32) -> String {
    let [r, g, b, a] = rgba.to_be_bytes();
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("rgba({r},{g},{b},{:.3})", f32::from(a) / 255.0)
    }
}

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Renders one `exact_painted::Read` frame at `width`×`height` into a fluid `<svg>` string.
pub fn render_svg(read: &Read, width: f32, min_height: f32) -> String {
    let content_h = read
        .display
        .iter()
        .map(|d| d.rectangle.1 + d.rectangle.3)
        .fold(min_height, f32::max);
    let height = content_h.ceil();
    let mut svg = String::new();
    writeln!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" style="width:100%;height:auto;display:block;background:#f6f7fb;border-radius:12px;border:1px solid #cbd5e1;font-family:-apple-system,BlinkMacSystemFont,'SF Pro Text',sans-serif">"##
    )
    .unwrap();

    for d in &read.display {
        let (x, y, w, h) = d.rectangle;
        if let Some(p) = d.paint {
            let fill = if (p.background_light & 0xff) != 0 {
                rgba_css(p.background_light)
            } else {
                "none".to_string()
            };
            let stroke = if p.top > 0.0 && (p.top_light & 0xff) != 0 {
                rgba_css(p.top_light)
            } else {
                "none".to_string()
            };
            let rx = p.top_left_x.min(w * 0.5).min(h * 0.5);
            writeln!(
                svg,
                r#"  <rect x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" rx="{rx:.2}" fill="{fill}" stroke="{stroke}" stroke-width="{:.2}" />"#,
                p.top
            )
            .unwrap();
        } else if d.drawn_by_role.is_some() {
            writeln!(
                svg,
                r##"  <rect x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" rx="6" fill="#e2e8f0" stroke="#94a3b8" stroke-width="1" />"##
            )
            .unwrap();
        }

        if let Some(text) = &d.text {
            let font_size = d
                .font
                .map(|f| f.size)
                .or_else(|| d.heading.map(|hd| hd.size))
                .unwrap_or(14.0);
            let weight = d.heading.map(|hd| hd.weight).unwrap_or(500);
            let fill = if let Some(c) = d.colour {
                rgba_css(c.light)
            } else if d.drawn_by_role.is_some()
                && d.paint.is_some_and(|p| p.background_light == 0x2563ebff)
            {
                "#ffffff".to_string()
            } else {
                "#111827".to_string()
            };
            let (tx, ty, anchor) = if d.drawn_by_role.is_some() {
                (x + w * 0.5, y + h * 0.5 + font_size * 0.35, "middle")
            } else {
                (x + 2.0, y + font_size * 0.95, "start")
            };
            writeln!(
                svg,
                r#"  <text x="{tx:.2}" y="{ty:.2}" font-size="{font_size:.1}" font-weight="{weight}" fill="{fill}" text-anchor="{anchor}">{}</text>"#,
                escape_xml(text)
            )
            .unwrap();
        }
    }

    svg.push_str("</svg>\n");
    svg
}

/// Captures one labeled frame snapshot for the HTML report.
pub struct FrameCard {
    pub title: String,
    pub subtitle: String,
    pub svg: String,
    pub revision: u64,
    pub whole: bool,
    pub nodes_in_delta: usize,
    pub host_ops: usize,
    pub layout_deltas: usize,
    pub duration_us: f64,
}

/// Builds a self-contained HTML report showing the live rendered frames and metrics.
pub fn render_report_html(cards: &[FrameCard], bench_summary: &str) -> String {
    let mut html = String::new();
    html.push_str(
        r#"<!doctype html>
<html lang="pl">
<head>
<meta charset="utf-8" />
<title>React on Exact3 (ibex3 + CoreLayoutDriver + exact-scene)</title>
<style>
  * { box-sizing: border-box; }
  body { margin: 0; font-family: var(--font-sans, -apple-system, BlinkMacSystemFont, "SF Pro Display", sans-serif); color: var(--foreground, #111827); }
  .grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; align-items: start; }
  .card { background: var(--card, #ffffff); border: 1px solid var(--border, #e2e8f0); border-radius: var(--radius, 12px); padding: 12px; }
  .card h2 { margin: 0 0 2px; font-size: 13px; font-weight: 600; color: var(--foreground, #0f172a); }
  .sub { margin: 0 0 8px; font-size: 11px; color: var(--muted-foreground, #64748b); }
  .stats { display: flex; flex-wrap: wrap; gap: 5px; margin-top: 8px; }
  .pill { background: var(--secondary, #f1f5f9); border: 1px solid var(--border, #e2e8f0); border-radius: 999px; padding: 2px 7px; font-size: 10.5px; color: var(--foreground, #334155); font-family: var(--font-mono, ui-monospace, monospace); }
  .pill.delta { border-color: var(--success, #10b981); color: var(--success, #059669); font-weight: 600; }
  .bench { margin-top: 12px; background: var(--card, #ffffff); border: 1px solid var(--border, #e2e8f0); border-radius: var(--radius, 12px); padding: 12px 14px; }
  .bench h3 { margin: 0 0 6px; font-size: 12.5px; font-weight: 600; }
  pre { margin: 0; font-size: 11px; line-height: 1.5; color: var(--muted-foreground, #475569); font-family: var(--font-mono, ui-monospace, monospace); white-space: pre-wrap; }
</style>
</head>
<body>
<div class="grid">
"#,
    );

    for card in cards {
        let rev_kind = if card.whole { "WHOLE" } else { "DELTA" };
        writeln!(
            html,
            r#"  <div class="card">
    <h2>{}</h2>
    <p class="sub">{}</p>
    {}
    <div class="stats">
      <span class="pill delta">rev {} ({})</span>
      <span class="pill">nodes Δ: {}</span>
      <span class="pill">JS ops: {}</span>
      <span class="pill">layout Δ: {}</span>
      <span class="pill">{:.1} µs</span>
    </div>
  </div>"#,
            escape_xml(&card.title),
            escape_xml(&card.subtitle),
            card.svg,
            card.revision,
            rev_kind,
            card.nodes_in_delta,
            card.host_ops,
            card.layout_deltas,
            card.duration_us
        )
        .unwrap();
    }

    writeln!(
        html,
        "</div>\n<div class=\"bench\"><h3>Benchmark (--release, ibex3 + CoreLayoutDriver + exact-scene)</h3><pre>{}</pre></div>\n</body>\n</html>",
        escape_xml(bench_summary)
    )
    .unwrap();
    html
}
