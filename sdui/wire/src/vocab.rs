//! Single-source canonical SDUI vocabulary and canonical `WidgetEvent` encoding
//! (`LLP 1222.000` D2, `LLP 1222.002` D1, `P15`).
//!
//! `diagnostics.rs`, `jsonl.rs`, `widget_schema_card()`, and cross-host parity tests
//! derive their node kinds, wire containers, number formats, and chart marks directly
//! from these tables.

use crate::cells::{ScalarValue, MAX_STRING_BYTES};
use crate::codec::{NodeKind, WireError, MAX_EVENT_PAYLOAD_BYTES};
use crate::format::{canonical_f64, NumFmt};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// All 14 `Sandboxed` (`X3WD`) widget node kinds admitted on the wire and rendered across hosts
/// (`math` and `diagram` render via optional leaf modules on Web; `grid` renders as a vertical
/// stack across native and Web).
pub const SANDBOXED_RENDERED_KINDS: &[(NodeKind, &str)] = &[
    (NodeKind::Column, "column"),
    (NodeKind::Row, "row"),
    (NodeKind::Card, "card"),
    (NodeKind::Grid, "grid"),
    (NodeKind::Text, "text"),
    (NodeKind::Kpi, "kpi"),
    (NodeKind::Button, "button"),
    (NodeKind::Slider, "slider"),
    (NodeKind::Switch, "switch"),
    (NodeKind::Input, "input"),
    (NodeKind::Chart, "chart"),
    (NodeKind::Math, "math"),
    (NodeKind::Diagram, "diagram"),
    (NodeKind::PreviewCard, "preview-card"),
];

/// Canonical `Sandboxed` node kind names derived directly from [`SANDBOXED_RENDERED_KINDS`].
pub const CANONICAL_WIDGET_NODE_KIND_NAMES: &[&str] = &[
    "column",
    "row",
    "card",
    "grid",
    "text",
    "kpi",
    "button",
    "slider",
    "switch",
    "input",
    "chart",
    "math",
    "diagram",
    "preview-card",
];

/// Two `FirstParty` (`X3RS`)-only node kinds.
pub const FIRST_PARTY_EXTRA_KINDS: &[(NodeKind, &str)] = &[
    (NodeKind::ComponentIsland, "component-island"),
    (NodeKind::DeferredSlot, "deferred-slot"),
];

/// Closed set of node kinds that own wire children (used by native `ExactSduiTreeView`
/// reconciliation so composite leaf controls are never treated as wire containers).
pub const WIRE_CONTAINER_KINDS: &[NodeKind] = &[
    NodeKind::Column,
    NodeKind::Row,
    NodeKind::Card,
    NodeKind::Grid,
];

/// Canonical tag names for [`WIRE_CONTAINER_KINDS`].
pub const WIRE_CONTAINER_NAMES: &[&str] = &["column", "row", "card", "grid"];

/// Four reserved wire tags (`10..=13`) refused at compile and decode until rendered on all hosts.
pub const RESERVED_UNRENDERED_TAGS: &[u8] = &[10, 11, 12, 13];

/// Legacy authoring names mapped to [`RESERVED_UNRENDERED_TAGS`].
/// Note: `"op":"table"` and `"op":"row"` remain valid JSONL *data* ops for lookup formulas.
pub const RESERVED_UNRENDERED_KIND_NAMES: &[&str] =
    &["select", "tabs", "table", "data-table", "each"];

/// All 10 canonical `NumFmt` variants matching `NumFmt::from_name` verbatim (`P15`).
pub const CANONICAL_NUM_FMTS: &[(NumFmt, &str)] = &[
    (NumFmt::Plain, "plain"),
    (NumFmt::Fixed0, "int"),
    (NumFmt::Fixed1, "fixed1"),
    (NumFmt::Fixed2, "fixed2"),
    (NumFmt::Usd, "USD"),
    (NumFmt::UsdWhole, "USD0"),
    (NumFmt::Percent0, "percent0"),
    (NumFmt::Percent1, "percent1"),
    (NumFmt::Percent2, "percent2"),
    (NumFmt::Compact, "compact"),
];

/// Canonical `NumFmt` names advertised to agents and diagnostics.
pub const CANONICAL_NUM_FMT_NAMES: &[&str] = &[
    "plain", "int", "fixed1", "fixed2", "USD", "USD0", "percent0", "percent1", "percent2",
    "compact",
];

/// Supported non-canonical `NumFmt` aliases accepted by `NumFmt::from_name`.
pub const NUM_FMT_ALIASES: &[(&str, NumFmt)] = &[
    ("", NumFmt::Plain),
    ("fixed0", NumFmt::Fixed0),
    ("usd", NumFmt::Usd),
    ("usd0", NumFmt::UsdWhole),
    ("usd_whole", NumFmt::UsdWhole),
    ("pct0", NumFmt::Percent0),
    ("pct1", NumFmt::Percent1),
    ("pct2", NumFmt::Percent2),
    ("pct", NumFmt::Percent2),
    ("percent", NumFmt::Percent2),
];

/// Closed chart mark names (wire tags `0..=5`).
pub const CANONICAL_CHART_MARKS: &[&str] = &["line", "bar", "area", "scatter", "pie", "sparkline"];

pub fn node_kind_from_rendered_name(name: &str) -> Option<NodeKind> {
    SANDBOXED_RENDERED_KINDS
        .iter()
        .find_map(|&(k, n)| (n == name).then_some(k))
}

pub fn is_reserved_unrendered_kind_name(name: &str) -> bool {
    RESERVED_UNRENDERED_KIND_NAMES.contains(&name)
}

pub fn is_wire_container(kind: NodeKind) -> bool {
    WIRE_CONTAINER_KINDS.contains(&kind)
}

pub fn is_wire_container_name(name: &str) -> bool {
    WIRE_CONTAINER_NAMES.contains(&name)
}

pub fn chart_mark_from_name(name: &str) -> Option<u8> {
    CANONICAL_CHART_MARKS
        .iter()
        .position(|&m| m == name)
        .map(|i| i as u8)
}

fn push_json_escaped(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Format a finite `f64` matching ECMAScript `JSON.stringify` (`Number::toString`) across the
/// full finite range — scientific notation for `0 < |v| < 1e-6` or `|v| >= 1e21` (with explicit
/// `+` on positive exponents like `1e+21`) and shortest decimal otherwise; non-finite maps to `null`.
pub fn format_canonical_json_number(n: f64) -> String {
    let v = canonical_f64(n);
    if !v.is_finite() {
        return String::from("null");
    }
    let abs = libm::fabs(v);
    if abs == 0.0 {
        return String::from("0");
    }
    if abs < 1e-6 || abs >= 1e21 {
        let raw = format!("{v:e}");
        if let Some(pos) = raw.find('e') {
            let exp = &raw[pos + 1..];
            if !exp.starts_with('-') && !exp.starts_with('+') {
                let mut out = String::with_capacity(raw.len() + 1);
                out.push_str(&raw[..=pos]);
                out.push('+');
                out.push_str(exp);
                return out;
            }
        }
        return raw;
    }
    if abs < 1e15 && libm::trunc(v) == v {
        return format!("{}", v as i64);
    }
    v.to_string()
}

/// Encode a canonical `WidgetEvent` JSON object in declared wire field order so Rust native
/// hosts and Web `JSON.stringify` emit identical UTF-8 bytes (`LLP 1222.000` D2, `LLP 1222.002` D5).
/// Refuses duplicate keys or UTF-8 payloads exceeding `MAX_EVENT_PAYLOAD_BYTES` (4,096 B).
pub fn encode_widget_event_json(fields: &[(&str, &ScalarValue)]) -> Result<String, WireError> {
    let mut out = String::new();
    out.push('{');
    for (idx, (k, v)) in fields.iter().enumerate() {
        if fields[..idx].iter().any(|(prev, _)| prev == k) {
            return Err(WireError::InvalidTag);
        }
        if idx > 0 {
            out.push(',');
        }
        push_json_escaped(&mut out, k);
        out.push(':');
        match v {
            ScalarValue::Number(n) => out.push_str(&format_canonical_json_number(*n)),
            ScalarValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            ScalarValue::Str(s) => {
                if s.len() > MAX_STRING_BYTES {
                    return Err(WireError::BudgetExceeded);
                }
                push_json_escaped(&mut out, s);
            }
        }
        if out.len() > MAX_EVENT_PAYLOAD_BYTES {
            return Err(WireError::BudgetExceeded);
        }
    }
    out.push('}');
    if out.len() > MAX_EVENT_PAYLOAD_BYTES {
        return Err(WireError::BudgetExceeded);
    }
    Ok(out)
}

/// Length-framed binary encoding for C-ABI/JNI single-shot `WidgetEvent` retrieval
/// (`[u16_le action_len][action_utf8][u32_le payload_len][payload_utf8]`, zero NUL ambiguity).
pub fn encode_length_prefixed_event(
    action: &str,
    payload_json: &str,
) -> Result<Vec<u8>, WireError> {
    let action_len = u16::try_from(action.len()).map_err(|_| WireError::BudgetExceeded)?;
    if payload_json.len() > MAX_EVENT_PAYLOAD_BYTES {
        return Err(WireError::BudgetExceeded);
    }
    let payload_len = u32::try_from(payload_json.len()).map_err(|_| WireError::BudgetExceeded)?;
    let mut out = Vec::with_capacity(6 + action.len() + payload_json.len());
    out.extend_from_slice(&action_len.to_le_bytes());
    out.extend_from_slice(action.as_bytes());
    out.extend_from_slice(&payload_len.to_le_bytes());
    out.extend_from_slice(payload_json.as_bytes());
    Ok(out)
}

/// Decode a length-framed `[u16_le action_len][action_utf8][u32_le payload_len][payload_utf8]` event.
pub fn decode_length_prefixed_event(bytes: &[u8]) -> Result<(String, String), WireError> {
    if bytes.len() < 6 {
        return Err(WireError::Truncated);
    }
    let action_len = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
    if bytes.len() < 2 + action_len + 4 {
        return Err(WireError::Truncated);
    }
    let action = core::str::from_utf8(&bytes[2..2 + action_len])
        .map_err(|_| WireError::InvalidUtf8)?
        .to_string();
    let plen_off = 2 + action_len;
    let payload_len = u32::from_le_bytes([
        bytes[plen_off],
        bytes[plen_off + 1],
        bytes[plen_off + 2],
        bytes[plen_off + 3],
    ]) as usize;
    if payload_len > MAX_EVENT_PAYLOAD_BYTES {
        return Err(WireError::BudgetExceeded);
    }
    let body_start = plen_off + 4;
    if bytes.len() < body_start + payload_len {
        return Err(WireError::Truncated);
    }
    if bytes.len() != body_start + payload_len {
        return Err(WireError::TrailingBytes);
    }
    let payload = core::str::from_utf8(&bytes[body_start..body_start + payload_len])
        .map_err(|_| WireError::InvalidUtf8)?
        .to_string();
    Ok((action, payload))
}
