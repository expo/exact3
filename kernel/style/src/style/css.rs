//! Shared CSS value projection helpers consumed by both the static web
//! publisher (`web/`) and the live/JS web host (`host/web/`).

use exact_num::{Piece, Shortest32};

use super::relative::{self, Unit};
use super::{env, Dimension, Env};

/// Append `n` in CSS decimal syntax: whole numbers below `1e9` as integers
/// (canonicalizing `-0.0` to `0`), other values as shortest exact decimal.
pub fn number_into(out: &mut String, n: f32) {
    if n.fract() == 0.0 && n.abs() < 1e9 {
        (n as i64).push_to(out);
    } else {
        Shortest32(n).push_to(out);
    }
}

/// Append `dimension` as a CSS `<length-percentage>` / `auto` value.
pub fn dimension_into(out: &mut String, dimension: &Dimension) {
    match dimension {
        Dimension::Auto => out.push_str("auto"),
        Dimension::Intrinsic(size) => out.push_str(size.name()),
        Dimension::Points(p) => {
            number_into(out, *p);
            out.push_str("px");
        }
        Dimension::Percent(p) => {
            number_into(out, *p);
            out.push('%');
        }
        Dimension::Calc(p, plus) => {
            out.push_str("calc(");
            number_into(out, *p);
            out.push_str(if *plus < 0.0 { "% - " } else { "% + " });
            number_into(out, plus.abs());
            out.push_str("px)");
        }
        Dimension::Viewport(unit, n) => {
            number_into(out, *n);
            out.push_str(unit.name());
        }
        Dimension::Env(edge, plus) | Dimension::Region(_, edge, plus) => {
            let inset = if *plus == 0.0 { "env(" } else { "calc(env(" };
            out.push_str(inset);
            out.push_str("safe-area-inset-");
            out.push_str(edge.name());
            out.push(')');
            if *plus != 0.0 {
                out.push_str(if *plus < 0.0 { " - " } else { " + " });
                number_into(out, plus.abs());
                out.push_str("px)");
            }
        }
        Dimension::Segment(var, x, y, plus) => env::css(*var, *x, *y, *plus, out),
        Dimension::Compare(c) => env::browser_css(c.clone(), out),
    }
}

/// Append an authored relative length (`rem`, `em`, viewport unit, text style,
/// capped text style, or when `hairline` is `Some`, ramp and hairline).
/// Returns `false` when `unit` is not emitted in the caller's mode.
pub fn relative_into(out: &mut String, unit: Unit, value: f32, hairline: Option<&str>) -> bool {
    match unit {
        Unit::FontMath(expr) => expr.css(out),
        Unit::Rem => {
            number_into(out, value);
            out.push_str("rem");
        }
        Unit::Em => {
            number_into(out, value);
            out.push_str("em");
        }
        Unit::Viewport(unit) => {
            number_into(out, value);
            out.push_str(unit.name());
        }
        Unit::Ramp(_) if hairline.is_none() => return false,
        Unit::TextStyle(_) | Unit::Ramp(_) => {
            let medium = relative::MEDIUM;
            number_into(
                out,
                value * unit.basis(medium, medium, 1.0, &Env::default()) / medium,
            );
            out.push_str("rem");
        }
        Unit::TextStyleAtMost(_) => out.push_str(&unit.capped_css(value)),
        Unit::Hairline => {
            let Some(hairline) = hairline else {
                return false;
            };
            out.push_str(hairline);
        }
    }
    true
}

/// CSS `text-box-edge` value (CSS Inline Layout 3 §4.2): a lone `cap` or `ex`
/// spells out its `text` under-edge.
pub fn text_box_edge(edge: &str) -> &'static str {
    match edge {
        "text" => "text",
        "cap" => "cap text",
        "ex" => "ex text",
        "text-alphabetic" => "text alphabetic",
        "cap-alphabetic" => "cap alphabetic",
        "ex-alphabetic" => "ex alphabetic",
        _ => "auto",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{env::Edge, ViewportUnit};

    #[test]
    fn dimension_and_relative_css_match_web_grammar() {
        let format = |d: Dimension| {
            let mut out = String::new();
            dimension_into(&mut out, &d);
            out
        };
        assert_eq!(format(Dimension::Auto), "auto");
        assert_eq!(format(Dimension::Points(12.0)), "12px");
        assert_eq!(format(Dimension::Points(-0.0)), "0px");
        assert_eq!(format(Dimension::Percent(50.0)), "50%");
        assert_eq!(format(Dimension::Calc(100.0, -16.0)), "calc(100% - 16px)");
        assert_eq!(format(Dimension::Calc(50.0, 8.5)), "calc(50% + 8.5px)");
        assert_eq!(
            format(Dimension::Viewport(ViewportUnit::Dvh, 100.0)),
            "100dvh"
        );
        assert_eq!(
            format(Dimension::Env(Edge::Bottom, 0.0)),
            "env(safe-area-inset-bottom)"
        );
        assert_eq!(
            format(Dimension::Env(Edge::Top, 12.0)),
            "calc(env(safe-area-inset-top) + 12px)"
        );

        let mut rel = String::new();
        assert!(relative_into(&mut rel, Unit::Rem, 1.5, None));
        assert_eq!(rel, "1.5rem");
        rel.clear();
        let (cap, size) = relative::parse("min(-exact-body, 19px)").unwrap();
        assert!(relative_into(&mut rel, cap, size, None));
        assert_eq!(rel, "min(1rem, 19px)");
        assert!(!relative_into(&mut rel, Unit::Hairline, 1.0, None));
        rel.clear();
        assert!(relative_into(
            &mut rel,
            Unit::Hairline,
            1.0,
            Some("var(--exact-hairline, 1px)")
        ));
        assert_eq!(rel, "var(--exact-hairline, 1px)");
        assert_eq!(text_box_edge("cap"), "cap text");
        assert_eq!(text_box_edge("cap-alphabetic"), "cap alphabetic");
        assert_eq!(text_box_edge("text"), "text");
    }
}
