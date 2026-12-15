//! A style row formatted as JSON text, matching the CSS text the web writes.

use crate::{Color, ColorValue, Dimension, Edge, RowValue, StyleId};
use std::fmt::Write as _;

fn num(n: f64) -> String {
    if !n.is_finite() {
        return "0".into();
    }
    let n = if n == 0.0 { 0.0 } else { n };
    format!("{}", exact_num::Shortest(n))
}

fn quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Row `row`'s value `v`, as JSON text, onto `out`.
pub fn row_json(row: StyleId, v: RowValue<'_>, out: &mut String) {
    if matches!(row, StyleId::MaxWidth | StyleId::MaxHeight)
        && matches!(v, RowValue::Dimension(Dimension::Auto))
    {
        return out.push_str("\"none\"");
    }
    let hex = |c: Color| -> String {
        if c.a() == 255 {
            format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", c.r(), c.g(), c.b(), c.a())
        }
    };
    match v {
        RowValue::Dimension(Dimension::Viewport(unit, n)) => {
            quote(&format!("{}{}", num(n as f64), unit.name()), out)
        }
        RowValue::Dimension(Dimension::Auto) => out.push_str("\"auto\""),
        RowValue::Dimension(Dimension::Intrinsic(size)) => quote(size.name(), out),
        RowValue::Dimension(Dimension::Points(p)) => {
            let _ = write!(out, "{}", num(p as f64));
        }
        RowValue::Dimension(Dimension::Percent(p)) => quote(&format!("{}%", num(p as f64)), out),
        RowValue::Dimension(Dimension::Calc(p, plus)) => quote(
            &format!(
                "calc({}% {} {}px)",
                num(p as f64),
                if plus < 0.0 { "-" } else { "+" },
                num(plus.abs() as f64)
            ),
            out,
        ),
        RowValue::Dimension(Dimension::Env(edge, offset)) => {
            let edge = match edge {
                Edge::Top => "top",
                Edge::Right => "right",
                Edge::Bottom => "bottom",
                Edge::Left => "left",
            };
            let text = if offset == 0.0 {
                format!("env(safe-area-inset-{edge})")
            } else {
                format!(
                    "calc(env(safe-area-inset-{edge}) + {}px)",
                    num(offset as f64)
                )
            };
            quote(&text, out)
        }
        RowValue::Dimension(Dimension::Region(region, edge, offset)) => {
            let name = format!("{}{}", region.prefix(), edge.name());
            let text = if offset == 0.0 {
                format!("env({name})")
            } else {
                format!(
                    "calc(env({name}) {} {}px)",
                    if offset < 0.0 { "-" } else { "+" },
                    num(offset.abs() as f64)
                )
            };
            quote(&text, out)
        }
        RowValue::Dimension(Dimension::Segment(var, x, y, offset)) => {
            let var = var.name();
            let text = if offset == 0.0 {
                format!("env(viewport-segment-{var} {x} {y})")
            } else {
                format!(
                    "calc(env(viewport-segment-{var} {x} {y}) {} {}px)",
                    if offset < 0.0 { "-" } else { "+" },
                    num(offset.abs() as f64)
                )
            };
            quote(&text, out)
        }
        RowValue::Dimension(Dimension::Compare(c)) => {
            let mut text = String::new();
            c.css(&mut text);
            quote(&text, out)
        }
        RowValue::LineHeight(v) => match v {
            crate::LineHeight::Number(n) => {
                let _ = write!(out, "{}", num(n as f64));
            }
            _ => quote(&v.css(), out),
        },
        RowValue::Number(n) => {
            let _ = write!(out, "{}", num(n));
        }
        RowValue::ColorValue(ColorValue::Fixed(c)) => quote(&hex(c), out),
        RowValue::ColorValue(ColorValue::LightDark(l, d)) => {
            quote(&format!("light-dark({}, {})", hex(l), hex(d)), out)
        }
        RowValue::ColorValue(ColorValue::Role(id)) => quote(
            crate::style::roles::role_of(id).map_or("transparent", |r| r.name),
            out,
        ),
        RowValue::ColorValue(ColorValue::Platform(id)) => match crate::style::roles::platform(id) {
            Some(p) => quote(&p.text, out),
            None => quote("transparent", out),
        },
        RowValue::ColorValue(ColorValue::Wide(id)) => match crate::style::wide::wide(id) {
            Some(w) => quote(&w.text, out),
            None => quote("transparent", out),
        },
        RowValue::ColorValue(c @ (ColorValue::Moving(..) | ColorValue::Profiled(_))) => {
            let mut text = String::new();
            crate::gradient::color_css(&mut text, c);
            quote(&text, out)
        }
        RowValue::Enum(name) => quote(name, out),
        RowValue::Vec2(v) => {
            let _ = write!(out, "[{},{}]", num(v.x as f64), num(v.y as f64));
        }
        RowValue::ClipPath(p) => quote(&p.css(), out),
        RowValue::AspectRatio(r) => quote(&r.css(), out),
        RowValue::DragTimeline(d) => quote(&d.css(), out),
        RowValue::AnimationTimeline(t) => quote(&t.css(), out),
        RowValue::AnimationRange(r) => quote(&r.css(), out),
        RowValue::TimelineScope(s) => quote(&s.css(), out),
        RowValue::TimelineName(n) => quote(&n.css(), out),
        RowValue::ViewTimelineInset(i) => quote(&i.css(), out),
        RowValue::PositionTryFallbacks(s) => quote(&s.css(), out),
        RowValue::BackgroundImage(g) | RowValue::MaskImage(g) => quote(&g.css(), out),
        RowValue::TextShadow(s) => quote(&s.css(), out),
        RowValue::FontVariations(v) => quote(&v.css(), out),
        RowValue::FontFeatures(f) => quote(&f.css(), out),
        RowValue::BoxShadow(s) => quote(&s.css(), out),
        RowValue::CornerShape(c) => quote(&c.css(), out),
        RowValue::RotateAxis(a) => quote(&a.css(), out),
        RowValue::SymbolPalette(p) => quote(&p.css(), out),
        RowValue::ShapeOutside(p) => quote(&p.css(), out),
        RowValue::Transitions(_) => quote("(transition)", out),
        RowValue::Paint(p) => quote(&p.css(), out),
        RowValue::DashArray(d) => quote(&d.css(), out),
        RowValue::Transform(t) => quote(&t.css(), out),
        RowValue::TransformOrigin(t) => quote(&t.css(), out),
        RowValue::PaintOrder(p) => quote(&p.css(), out),
        RowValue::Marker(m) => quote(&m.css(), out),
        RowValue::Filter(f) => quote(&f.css(), out),
        RowValue::BackdropFilter(f) => quote(&f.css(), out),
        RowValue::Animations(a) => quote(&a.css(), out),
        RowValue::Tracks(_) | RowValue::Placement(_) => quote("(grid)", out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unbounded_maximum_prints_none_as_css_does() {
        let print = |row, v| {
            let mut s = String::new();
            row_json(row, v, &mut s);
            s
        };
        let auto = || RowValue::Dimension(Dimension::Auto);
        assert_eq!(print(StyleId::MaxWidth, auto()), "\"none\"");
        assert_eq!(print(StyleId::MaxHeight, auto()), "\"none\"");
        assert_eq!(print(StyleId::Width, auto()), "\"auto\"");
    }
}
