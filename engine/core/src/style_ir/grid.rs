//! Compact `#![no_std]` representation and parser for CSS `grid-template-columns` tracks
//! and `env(safe-area-inset-*)` lengths.
use super::StyleValue;

/// A repeated CSS Grid track definition (`repeat(N|auto-fill|auto-fit, ...)` or uniform tracks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridRepeatSpec {
    /// `0` = fixed `count`, `1` = `auto-fill`, `2` = `auto-fit`.
    pub mode: u8,
    /// Fixed repetition count (1..=255 for `mode == 0`, 1 for auto-fill/auto-fit).
    pub count: u8,
    /// `0` = Auto, `1` = Px (1/4 px), `2` = MinContent, `3` = MaxContent, `4` = Percent (1/10 %).
    pub min_kind: u8,
    /// `0` = Auto, `1` = Px (1/4 px), `2` = Fr (1/64 fr), `3` = MinContent, `4` = MaxContent, `5` = Percent (1/10 %).
    pub max_kind: u8,
    pub min_val: u16,
    pub max_val: u16,
}

/// Compact grid track definition held on `ExtraStyle`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridColumns {
    Tracks([u16; 4]),
    Repeat(GridRepeatSpec),
}

/// Optional Tier-2 layout, typography, scroll-snap, visual, and SVG styles.
/// Allocated only on nodes that declare one of these properties.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtraStyle {
    pub aspect_ratio: [u32; 2],
    pub grid_columns: Option<GridColumns>,
    pub letter_spacing: u32,
    pub opacity: u32,
    pub line_clamp: u8,
    pub text_overflow: u8,
    pub white_space: u8,
    pub text_decoration_line: u8,
    pub pointer_events: u8,
    pub scroll_snap_type: u8,
    pub scroll_snap_align: u8,
    pub svg_cx: u32,
    pub svg_cy: u32,
    pub svg_r: u32,
    pub svg_stroke_width: u32,
    pub svg_fill: StyleValue,
    pub svg_stroke: StyleValue,
    pub svg_stroke_linecap: u8,
    pub svg_stroke_linejoin: u8,
}

impl Default for ExtraStyle {
    fn default() -> Self {
        Self {
            aspect_ratio: [0; 2],
            grid_columns: None,
            letter_spacing: 0,
            opacity: 1.0f32.to_bits(),
            line_clamp: 0,
            text_overflow: 0,
            white_space: 0,
            text_decoration_line: 0,
            pointer_events: 0,
            scroll_snap_type: 0,
            scroll_snap_align: 0,
            svg_cx: 0,
            svg_cy: 0,
            svg_r: 0,
            svg_stroke_width: 1.0f32.to_bits(),
            svg_fill: StyleValue::Keyword(0),
            svg_stroke: StyleValue::Keyword(0),
            svg_stroke_linecap: 0,
            svg_stroke_linejoin: 0,
        }
    }
}

impl ExtraStyle {
    pub(crate) fn apply(&mut self, p: super::StylePropId, v: StyleValue) -> bool {
        use super::StylePropId as P;
        let svg_len = |v: StyleValue, default: f32| match v {
            StyleValue::Factor(b) => b,
            StyleValue::Length(n) => (n as f32 / 64.).to_bits(),
            _ => default.to_bits(),
        };
        match (p, v) {
            (P::ASPECT_RATIO, StyleValue::Auto) => self.aspect_ratio = [0; 2],
            (P::ASPECT_RATIO, StyleValue::Ratio(r)) => self.aspect_ratio = r,
            (P::GRID_TEMPLATE_COLUMNS, StyleValue::Auto) => self.grid_columns = None,
            (P::GRID_TEMPLATE_COLUMNS, StyleValue::GridTracks(t)) => {
                self.grid_columns = Some(GridColumns::Tracks(t));
            }
            (P::GRID_TEMPLATE_COLUMNS, StyleValue::GridRepeat(r)) => {
                self.grid_columns = Some(GridColumns::Repeat(r));
            }
            (P::LETTER_SPACING, StyleValue::Auto) => self.letter_spacing = 0,
            (P::LETTER_SPACING, StyleValue::Points(bits)) => self.letter_spacing = bits,
            (P::LINE_CLAMP, StyleValue::Keyword(k)) => self.line_clamp = k as u8,
            (P::TEXT_OVERFLOW, StyleValue::Keyword(k)) => self.text_overflow = k as u8,
            (P::WHITE_SPACE, StyleValue::Keyword(k)) => self.white_space = k as u8,
            (P::TEXT_DECORATION_LINE, StyleValue::Keyword(k)) => {
                self.text_decoration_line = k as u8;
            }
            (P::OPACITY, StyleValue::Factor(bits)) => self.opacity = bits,
            (P::POINTER_EVENTS, StyleValue::Keyword(k)) => self.pointer_events = k as u8,
            (P::SCROLL_SNAP_TYPE, StyleValue::Keyword(k)) => self.scroll_snap_type = k as u8,
            (P::SCROLL_SNAP_ALIGN, StyleValue::Keyword(k)) => self.scroll_snap_align = k as u8,
            (P::SVG_CX, v) => self.svg_cx = svg_len(v, 0.0),
            (P::SVG_CY, v) => self.svg_cy = svg_len(v, 0.0),
            (P::SVG_R, v) => self.svg_r = svg_len(v, 0.0),
            (P::SVG_STROKE_WIDTH, v) => self.svg_stroke_width = svg_len(v, 1.0),
            (P::SVG_FILL, v) => self.svg_fill = v,
            (P::SVG_STROKE, v) => self.svg_stroke = v,
            (P::SVG_STROKE_LINECAP, StyleValue::Keyword(k)) => self.svg_stroke_linecap = k as u8,
            (P::SVG_STROKE_LINEJOIN, StyleValue::Keyword(k)) => self.svg_stroke_linejoin = k as u8,
            _ => return false,
        }
        true
    }
}

/// Single-track encoding inside `[u16; 4]`:
/// - `0`: absent/end
/// - `1`: `auto`
/// - `2`: `min-content`
/// - `3`: `max-content`
/// - `(1 << 14) | v`: `Fr(v / 64.0)`
/// - `(2 << 14) | v`: `Px(v / 4.0)`
/// - `(3 << 14) | v`: `MinMax(0px, Fr(v / 64.0))`
pub const TRACK_NONE: u16 = 0;
pub const TRACK_AUTO: u16 = 1;
pub const TRACK_MIN_CONTENT: u16 = 2;
pub const TRACK_MAX_CONTENT: u16 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
struct ParsedTrack {
    min_kind: u8,
    max_kind: u8,
    min_val: u16,
    max_val: u16,
    /// Encoded `[u16; 4]` form when representable as a single 16-bit track.
    short: Option<u16>,
}

fn quarter_px(px: f32) -> Option<u16> {
    if !px.is_finite() || px < 0. {
        return None;
    }
    let scaled = f64::from(px) * 4. + 0.5;
    if scaled >= 16384. {
        return None;
    }
    let q = scaled as u16;
    (((f64::from(q) / 4.) as f32 - px).abs() <= 0.125).then_some(q)
}

fn fr_64(fr: f32) -> Option<u16> {
    if !fr.is_finite() || fr < 0. {
        return None;
    }
    let scaled = f64::from(fr) * 64. + 0.5;
    if scaled >= 16384. {
        return None;
    }
    Some(scaled as u16)
}

fn tenth_percent(pct: f32) -> Option<u16> {
    if !pct.is_finite() || pct < 0. {
        return None;
    }
    let scaled = f64::from(pct) * 10. + 0.5;
    if scaled >= f64::from(u16::MAX) {
        return None;
    }
    Some(scaled as u16)
}

fn parse_bound(token: &str, allow_fr: bool) -> Option<(u8, u16)> {
    let t = token.trim();
    if t == "auto" {
        return Some((0, 0));
    }
    if t == "min-content" {
        return Some((if allow_fr { 3 } else { 2 }, 0));
    }
    if t == "max-content" {
        return Some((if allow_fr { 4 } else { 3 }, 0));
    }
    if t == "0" {
        return Some((1, 0));
    }
    if let Some(rest) = t.strip_suffix("px") {
        let px: f32 = rest.trim().parse().ok()?;
        return Some((1, quarter_px(px)?));
    }
    if let Some(rest) = t.strip_suffix("rem") {
        let rem: f32 = rest.trim().parse().ok()?;
        return Some((1, quarter_px(rem * 16.0)?));
    }
    if allow_fr {
        if let Some(rest) = t.strip_suffix("fr") {
            let fr: f32 = rest.trim().parse().ok()?;
            return Some((2, fr_64(fr)?));
        }
    }
    if let Some(rest) = t.strip_suffix('%') {
        let pct: f32 = rest.trim().parse().ok()?;
        return Some((if allow_fr { 5 } else { 4 }, tenth_percent(pct)?));
    }
    None
}

fn parse_track(token: &str) -> Option<ParsedTrack> {
    let t = token.trim();
    if let Some(inner) = t
        .strip_prefix("minmax(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let (min_s, max_s) = inner.split_once(',')?;
        let (min_kind, min_val) = parse_bound(min_s, false)?;
        let (max_kind, max_val) = parse_bound(max_s, true)?;
        let short = if min_kind == 1 && min_val == 0 && max_kind == 2 {
            Some((3 << 14) | max_val)
        } else {
            None
        };
        return Some(ParsedTrack {
            min_kind,
            max_kind,
            min_val,
            max_val,
            short,
        });
    }
    if t == "auto" {
        return Some(ParsedTrack {
            min_kind: 0,
            max_kind: 0,
            min_val: 0,
            max_val: 0,
            short: Some(TRACK_AUTO),
        });
    }
    if t == "min-content" {
        return Some(ParsedTrack {
            min_kind: 2,
            max_kind: 3,
            min_val: 0,
            max_val: 0,
            short: Some(TRACK_MIN_CONTENT),
        });
    }
    if t == "max-content" {
        return Some(ParsedTrack {
            min_kind: 3,
            max_kind: 4,
            min_val: 0,
            max_val: 0,
            short: Some(TRACK_MAX_CONTENT),
        });
    }
    if let Some(rest) = t.strip_suffix("fr") {
        let fr: f32 = rest.trim().parse().ok()?;
        let v = fr_64(fr)?;
        return Some(ParsedTrack {
            min_kind: 0,
            max_kind: 2,
            min_val: 0,
            max_val: v,
            short: Some((1 << 14) | v),
        });
    }
    let (kind, val) = parse_bound(t, false)?;
    let max_kind = match kind {
        0 => 0,
        1 => 1,
        2 => 3,
        3 => 4,
        4 => 5,
        _ => return None,
    };
    let short = if kind == 1 {
        Some((2 << 14) | val)
    } else {
        None
    };
    Some(ParsedTrack {
        min_kind: kind,
        max_kind,
        min_val: val,
        max_val: val,
        short,
    })
}

/// Split top-level whitespace-separated track tokens without breaking inside `(...)`.
fn split_tracks<'a>(s: &'a str, out: &mut [&'a str; 16]) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut n = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        let mut depth = 0u32;
        while i < bytes.len() {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => {
                    depth = depth.checked_sub(1)?;
                }
                b if b.is_ascii_whitespace() && depth == 0 => break,
                _ => {}
            }
            i += 1;
        }
        if depth != 0 || n >= out.len() {
            return None;
        }
        out[n] = &s[start..i];
        n += 1;
    }
    Some(n)
}

/// Parse a CSS `grid-template-columns` declaration into a `Copy` `StyleValue`.
pub fn parse_grid_template(raw: &str) -> Option<StyleValue> {
    let s = raw.trim();
    if s.is_empty() || s == "none" {
        return Some(StyleValue::GridTracks([TRACK_NONE; 4]));
    }
    if let Some(inner) = s
        .strip_prefix("repeat(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let (rep_s, track_s) = inner.split_once(',')?;
        let rep = rep_s.trim();
        let (mode, count) = match rep {
            "auto-fill" => (1u8, 1u8),
            "auto-fit" => (2u8, 1u8),
            other => {
                let n: u8 = other.parse().ok()?;
                if n == 0 {
                    return None;
                }
                (0u8, n)
            }
        };
        let t = parse_track(track_s)?;
        return Some(StyleValue::GridRepeat(GridRepeatSpec {
            mode,
            count,
            min_kind: t.min_kind,
            max_kind: t.max_kind,
            min_val: t.min_val,
            max_val: t.max_val,
        }));
    }
    let mut parts = [""; 16];
    let n = split_tracks(s, &mut parts)?;
    if n == 0 {
        return None;
    }
    let first = parse_track(parts[0])?;
    let mut uniform = true;
    let mut parsed = [first; 16];
    for i in 1..n {
        let t = parse_track(parts[i])?;
        if t != first {
            uniform = false;
        }
        parsed[i] = t;
    }
    if uniform {
        return Some(StyleValue::GridRepeat(GridRepeatSpec {
            mode: 0,
            count: n as u8,
            min_kind: first.min_kind,
            max_kind: first.max_kind,
            min_val: first.min_val,
            max_val: first.max_val,
        }));
    }
    if n <= 4 {
        let mut short = [TRACK_NONE; 4];
        for i in 0..n {
            short[i] = parsed[i].short?;
        }
        return Some(StyleValue::GridTracks(short));
    }
    None
}

/// Parse `env(safe-area-inset-<edge>[, fallback])` or `calc(Npx + env(safe-area-inset-<edge>))`.
pub fn parse_safe_area_length(raw: &str) -> Option<StyleValue> {
    let s = raw.trim();
    if let Some(edge) = parse_env_edge(s) {
        return Some(StyleValue::SafeArea { edge, offset: 0 });
    }
    let inner = s
        .strip_prefix("calc(")
        .and_then(|rest| rest.strip_suffix(')'))?
        .trim();
    // Split on top-level `+` or `-` (surrounded by spaces, as CSS calc requires).
    let (lhs, op, rhs) = split_calc_add(inner)?;
    if let Some(edge) = parse_env_edge(lhs) {
        let px = parse_px(rhs)?;
        let signed = if op == b'-' { -px } else { px };
        return Some(StyleValue::SafeArea {
            edge,
            offset: signed,
        });
    }
    if let Some(edge) = parse_env_edge(rhs) {
        if op != b'+' {
            return None;
        }
        let px = parse_px(lhs)?;
        return Some(StyleValue::SafeArea { edge, offset: px });
    }
    None
}

fn parse_env_edge(raw: &str) -> Option<u8> {
    let inner = raw
        .trim()
        .strip_prefix("env(")
        .and_then(|rest| rest.strip_suffix(')'))?
        .trim();
    let name = inner.split(',').next()?.trim();
    match name {
        "safe-area-inset-top" => Some(0),
        "safe-area-inset-right" => Some(1),
        "safe-area-inset-bottom" => Some(2),
        "safe-area-inset-left" => Some(3),
        _ => None,
    }
}

fn split_calc_add(s: &str) -> Option<(&str, u8, &str)> {
    let bytes = s.as_bytes();
    let mut depth = 0u32;
    for i in 0..bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth = depth.checked_sub(1)?,
            b @ (b'+' | b'-') if depth == 0 && i > 0 && i + 1 < bytes.len() => {
                if bytes[i - 1].is_ascii_whitespace() && bytes[i + 1].is_ascii_whitespace() {
                    return Some((s[..i].trim(), b, s[i + 1..].trim()));
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_px(raw: &str) -> Option<i32> {
    let s = raw.trim();
    let n: f64 = if s == "0" {
        0.0
    } else {
        s.strip_suffix("px")?.trim().parse().ok()?
    };
    let scaled = n * 64.0;
    (scaled.is_finite() && scaled == f64::from(scaled as i32)).then_some(scaled as i32)
}

/// Parse CSS `aspect-ratio` (`auto`, `N`, `W / H`, `auto W / H`).
pub fn parse_aspect_ratio(raw: &str) -> Option<StyleValue> {
    let s = raw.trim();
    if s == "auto" {
        return Some(StyleValue::Auto);
    }
    let rest = s.strip_prefix("auto").map(str::trim).unwrap_or(s);
    if let Some((w_s, h_s)) = rest.split_once('/') {
        let w: f32 = w_s.trim().parse().ok()?;
        let h: f32 = h_s.trim().parse().ok()?;
        if w.is_finite() && h.is_finite() && w > 0. && h > 0. {
            return Some(StyleValue::Ratio([w.to_bits(), h.to_bits()]));
        }
        return None;
    }
    let n: f32 = rest.parse().ok()?;
    if n.is_finite() && n > 0. {
        Some(StyleValue::Ratio([n.to_bits(), 1.0f32.to_bits()]))
    } else {
        None
    }
}
