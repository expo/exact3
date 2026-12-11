//! Contrast-safe white-on-fill checks and degenerate `light-dark(X, X)` detection (`LLP 1261.000`).

use contract_syntax::Expr;

/// Split `light-dark(L, D)` into its two top-level arguments `(L, D)`.
pub(super) fn split_light_dark(raw: &str) -> Option<(&str, &str)> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("light-dark(") || !trimmed.ends_with(')') {
        return None;
    }
    let inner = &trimmed["light-dark(".len()..trimmed.len() - 1];
    let mut depth = 0usize;
    let mut comma = None;
    for (i, ch) in inner.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                if comma.is_some() {
                    return None;
                }
                comma = Some(i);
            }
            _ => {}
        }
    }
    let idx = comma?;
    let a = inner[..idx].trim();
    let b = inner[idx + 1..].trim();
    (!a.is_empty() && !b.is_empty()).then_some((a, b))
}

fn parse_opaque_srgb(raw: &str) -> Option<(f32, f32, f32)> {
    let lower = raw.trim().to_ascii_lowercase();
    match exact_color::parse(&lower)? {
        exact_color::Parsed::Legacy(c, _) if (c.a - 1.0).abs() < 1e-4 => Some((
            f32::from(c.r) / 255.0,
            f32::from(c.g) / 255.0,
            f32::from(c.b) / 255.0,
        )),
        _ => None,
    }
}

fn parse_rgba(raw: &str) -> Option<[u8; 4]> {
    let lower = raw.trim().to_ascii_lowercase();
    match exact_color::parse(&lower)? {
        exact_color::Parsed::Legacy(c, _) => {
            Some([c.r, c.g, c.b, (c.a.clamp(0.0, 1.0) * 255.0).round() as u8])
        }
        _ => None,
    }
}

fn linear_channel(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG 2.1 relative luminance for sRGB channels in `0.0..=1.0`.
fn relative_luminance(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * linear_channel(r) + 0.7152 * linear_channel(g) + 0.0722 * linear_channel(b)
}

/// True when `raw` is an opaque sRGB colour achieving >= 3:1 WCAG contrast against `#ffffff`
/// (`LLP 1116.020 D7` / `LLP 1261.000`).
fn meets_white_contrast(raw: &str) -> bool {
    let Some((r, g, b)) = parse_opaque_srgb(raw) else {
        return false;
    };
    let lum = relative_luminance(r, g, b);
    (1.0 + 0.05) / (lum + 0.05) >= 3.0
}

/// True when `raw` is a degenerate `light-dark(L, D)` whose two sides parse to the exact same
/// non-transparent RGBA colour (e.g. `light-dark(#fff, #fff)` or `light-dark(white, #ffffff)`).
pub(super) fn same_light_dark(raw: &str) -> bool {
    let Some((l, d)) = split_light_dark(raw) else {
        return false;
    };
    match (parse_rgba(l), parse_rgba(d)) {
        (Some(a), Some(b)) => a == b && a[3] > 0,
        _ => false,
    }
}

/// True when `e` is `"AccentColor"` or an opaque `light-dark(L, D)` fill where both `L` and `D`
/// achieve >= 3:1 contrast against white (requiring ALL arms of a ternary to qualify, `P13`).
pub(super) fn dark_accent_fill(e: &Expr) -> bool {
    match e {
        Expr::Str(s, _) => {
            if s == "AccentColor" {
                return true;
            }
            let Some((l, d)) = split_light_dark(s) else {
                return false;
            };
            meets_white_contrast(l) && meets_white_contrast(d)
        }
        Expr::Ternary(_, a, b, _) => dark_accent_fill(a) && dark_accent_fill(b),
        Expr::Let { body, .. } => dark_accent_fill(body),
        _ => false,
    }
}
