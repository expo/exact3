//! Exact3-inspired Server-Driven / Model-Driven Dynamic UI (SDUI) protocol for `unbridled`.
//!
//! The model (or any script it runs via `bash`) can write a JSON document to
//! `$UNBRIDLED_SDUI_PATH` (`$HOME/.config/unbridled/sessions/<id>/sdui.json`) to
//! render live panels or inline transcript cards (metrics, bar charts,
//! sparklines, progress bars, tables, status lists, badges, code, markdown).

use exact_plan::{Items, Value as PlanValue};
use serde::{Deserialize, Serialize};

/// Wire protocol schema version for `@ub/ui` SDUI documents, forms, and previews.
pub const UB_SCHEMA_VERSION: u32 = 1;

fn default_ub_version() -> u32 {
    UB_SCHEMA_VERSION
}

/// Top-level SDUI document written to `sdui.json` or emitted from `ibex` (`ui.panel` / `ui.entry`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct SduiDoc {
    #[serde(default = "default_ub_version")]
    pub ub: u32,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// `"panel"` (pinned live dashboard above prompt) or `"entry"` (inline transcript card).
    #[serde(default = "default_placement")]
    pub placement: String,
    /// Set to `true` to clear the active SDUI panel.
    #[serde(default)]
    pub clear: bool,
    #[serde(default)]
    pub root: Option<SduiNode>,
    /// Shorthand: allow top-level `children` without wrapping in `root`.
    #[serde(default)]
    pub children: Vec<SduiNode>,
}

/// Interactive form / picker / confirmation request emitted by `ibex` via `ui.ask(...)`.
///
/// Pauses the logical tool call in Rust (never a live JS VM stack) until the user
/// submits validated values or cancels.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct AskRequest {
    #[serde(default = "default_ub_version")]
    pub ub: u32,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_submit_label")]
    pub submit_label: String,
    #[serde(default = "default_cancel_label")]
    pub cancel_label: String,
    #[serde(default)]
    pub fields: Vec<AskField>,
}

fn default_submit_label() -> String {
    "Submit".into()
}

fn default_cancel_label() -> String {
    "Cancel".into()
}

/// One typed control inside an [`AskRequest`].
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct AskField {
    pub id: String,
    /// `"text" | "select" | "checkbox" | "confirm"`
    #[serde(default = "default_field_kind")]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub default_value: serde_json::Value,
}

fn default_field_kind() -> String {
    "text".into()
}

/// Structured JSON outcome returned to the model after an interactive [`AskRequest`] resolves.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AskResponse {
    pub ub: u32,
    pub id: String,
    /// `"submitted" | "cancelled" | "unavailable"`
    pub status: String,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub values: serde_json::Map<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl AskRequest {
    /// Validate schema version, field IDs, and kinds before mounting in the TUI (P13).
    pub fn validate(&self) -> Result<(), String> {
        if self.ub != UB_SCHEMA_VERSION {
            return Err(format!(
                "unsupported ask schema version `ub: {}` (expected {})",
                self.ub, UB_SCHEMA_VERSION
            ));
        }
        if self.title.trim().is_empty() && self.fields.is_empty() {
            return Err("ui.ask requires a non-empty title or at least one field".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        for f in &self.fields {
            if f.id.trim().is_empty() {
                return Err("every ui.ask field must declare a non-empty `id`".into());
            }
            if !seen.insert(f.id.as_str()) {
                return Err(format!("duplicate ui.ask field id `{}`", f.id));
            }
            match f.kind.as_str() {
                "text" | "checkbox" | "confirm" => {}
                "select" => {
                    if f.options.is_empty() {
                        return Err(format!(
                            "select field `{}` must provide at least one option",
                            f.id
                        ));
                    }
                }
                other => {
                    return Err(format!(
                        "unsupported ui.ask field kind `{other}` on `{}` (expected text, select, checkbox, or confirm)",
                        f.id
                    ));
                }
            }
        }
        Ok(())
    }

    /// Build initial editable values map from field defaults.
    pub fn initial_values(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut map = serde_json::Map::new();
        for f in &self.fields {
            let val = match f.kind.as_str() {
                "checkbox" | "confirm" => {
                    serde_json::Value::Bool(f.default_value.as_bool().unwrap_or(false))
                }
                "select" => {
                    let def = f
                        .default_value
                        .as_str()
                        .filter(|s| f.options.iter().any(|o| o == s))
                        .or_else(|| f.options.first().map(String::as_str))
                        .unwrap_or("");
                    serde_json::Value::String(def.to_string())
                }
                _ => {
                    let def = match &f.default_value {
                        serde_json::Value::String(s) => s.clone(),
                        serde_json::Value::Number(n) => n.to_string(),
                        serde_json::Value::Bool(b) => b.to_string(),
                        _ => String::new(),
                    };
                    serde_json::Value::String(def)
                }
            };
            map.insert(f.id.clone(), val);
        }
        map
    }

    /// Validate user-entered values before submitting.
    pub fn validate_values(
        &self,
        values: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), String> {
        for f in &self.fields {
            if !f.required {
                continue;
            }
            match f.kind.as_str() {
                "text" | "select" => {
                    let empty = values
                        .get(&f.id)
                        .and_then(serde_json::Value::as_str)
                        .is_none_or(|s| s.trim().is_empty());
                    if empty {
                        let label = if f.label.is_empty() { &f.id } else { &f.label };
                        return Err(format!("Field `{label}` is required."));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Request emitted by `ibex` via `ui.preview(...)` to mount a sandboxed `.contract` prototype.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct PreviewRequest {
    #[serde(default = "default_ub_version")]
    pub ub: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub contract: String,
    /// Optional TypeScript `ibex3` reducer (`export function step(state, action, arg)`)
    /// driving `session(...)` calls inside the previewed `.contract`.
    #[serde(default)]
    pub reducer: Option<String>,
    #[serde(default)]
    pub initial_state: serde_json::Value,
    #[serde(default)]
    pub width: Option<usize>,
    #[serde(default)]
    pub height: Option<usize>,
    #[serde(default)]
    pub close: bool,
}

/// Live editable state for an active interactive `ui.ask` form mounted in `ub`.
#[derive(Clone, Debug)]
pub struct ActiveAsk {
    pub request: AskRequest,
    pub values: serde_json::Map<String, serde_json::Value>,
    pub error: String,
}

impl ActiveAsk {
    pub fn new(request: AskRequest) -> Self {
        let values = request.initial_values();
        Self {
            request,
            values,
            error: String::new(),
        }
    }

    pub fn set_text(&mut self, field_id: &str, text: &str) {
        self.error.clear();
        if self.request.fields.iter().any(|f| f.id == field_id) {
            self.values.insert(
                field_id.to_string(),
                serde_json::Value::String(text.to_string()),
            );
        }
    }

    pub fn pick_option(&mut self, field_id: &str, option: &str) {
        self.error.clear();
        if let Some(f) = self.request.fields.iter().find(|f| f.id == field_id) {
            if f.options.iter().any(|o| o == option) {
                self.values.insert(
                    field_id.to_string(),
                    serde_json::Value::String(option.to_string()),
                );
            }
        }
    }

    pub fn toggle_bool(&mut self, field_id: &str) {
        self.error.clear();
        if self.request.fields.iter().any(|f| f.id == field_id) {
            let cur = self
                .values
                .get(field_id)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            self.values
                .insert(field_id.to_string(), serde_json::Value::Bool(!cur));
        }
    }

    pub fn validate_and_build_response(&mut self) -> Option<AskResponse> {
        match self.request.validate_values(&self.values) {
            Ok(()) => Some(AskResponse {
                ub: UB_SCHEMA_VERSION,
                id: self.request.id.clone(),
                status: "submitted".into(),
                values: self.values.clone(),
                reason: None,
            }),
            Err(err) => {
                self.error = err;
                None
            }
        }
    }

    pub fn cancelled_response(&self, reason: Option<String>) -> AskResponse {
        AskResponse {
            ub: UB_SCHEMA_VERSION,
            id: self.request.id.clone(),
            status: "cancelled".into(),
            values: Default::default(),
            reason,
        }
    }

    pub fn to_plan_value(&self) -> PlanValue {
        let fields: Vec<PlanValue> = self
            .request
            .fields
            .iter()
            .map(|f| {
                let text_val = self
                    .values
                    .get(&f.id)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let bool_val = self
                    .values
                    .get(&f.id)
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let opts: Vec<PlanValue> = f
                    .options
                    .iter()
                    .map(|opt| {
                        PlanValue::Record(Items::from(vec![
                            PlanValue::str(opt),
                            PlanValue::Bool(opt == &text_val),
                        ]))
                    })
                    .collect();
                let label = if f.label.is_empty() {
                    f.id.as_str()
                } else {
                    f.label.as_str()
                };
                PlanValue::Record(Items::from(vec![
                    PlanValue::str(&f.id),
                    PlanValue::str(&f.kind),
                    PlanValue::str(label),
                    PlanValue::str(&f.placeholder),
                    PlanValue::Bool(f.required),
                    PlanValue::str(&text_val),
                    PlanValue::Bool(bool_val),
                    PlanValue::List(Items::from(opts)),
                ]))
            })
            .collect();
        PlanValue::Record(Items::from(vec![
            PlanValue::Bool(true),
            PlanValue::str(&self.request.id),
            PlanValue::str(&self.request.title),
            PlanValue::str(&self.request.description),
            PlanValue::str(&self.request.submit_label),
            PlanValue::str(&self.request.cancel_label),
            PlanValue::str(&self.error),
            PlanValue::List(Items::from(fields)),
        ]))
    }

    pub fn empty_plan_value() -> PlanValue {
        PlanValue::Record(Items::from(vec![
            PlanValue::Bool(false),
            PlanValue::str(""),
            PlanValue::str(""),
            PlanValue::str(""),
            PlanValue::str("Submit"),
            PlanValue::str("Cancel"),
            PlanValue::str(""),
            PlanValue::List(Items::from(Vec::new())),
        ]))
    }
}

fn default_placement() -> String {
    "panel".into()
}

/// Declarative SDUI node vocabulary.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SduiNode {
    Column {
        #[serde(default)]
        title: String,
        #[serde(default)]
        children: Vec<SduiNode>,
    },
    Row {
        #[serde(default)]
        children: Vec<SduiNode>,
    },
    Text {
        #[serde(default)]
        content: String,
        #[serde(default)]
        tone: String,
        #[serde(default)]
        bold: bool,
    },
    Metric {
        #[serde(default)]
        label: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        delta: String,
        #[serde(default)]
        tone: String,
    },
    Progress {
        #[serde(default)]
        label: String,
        #[serde(default)]
        value: f64,
        #[serde(default = "default_max")]
        max: f64,
        #[serde(default)]
        unit: String,
        #[serde(default)]
        tone: String,
    },
    BarChart {
        #[serde(default)]
        title: String,
        #[serde(default)]
        max: Option<f64>,
        #[serde(default)]
        unit: String,
        #[serde(default)]
        items: Vec<BarItem>,
    },
    Sparkline {
        #[serde(default)]
        label: String,
        #[serde(default)]
        values: Vec<f64>,
        #[serde(default)]
        unit: String,
        #[serde(default)]
        tone: String,
    },
    Table {
        #[serde(default)]
        title: String,
        #[serde(default)]
        headers: Vec<String>,
        #[serde(default)]
        rows: Vec<Vec<String>>,
    },
    StatusList {
        #[serde(default)]
        title: String,
        #[serde(default)]
        items: Vec<StatusItem>,
    },
    Badge {
        #[serde(default)]
        text: String,
        #[serde(default)]
        tone: String,
    },
    Code {
        #[serde(default)]
        lang: String,
        #[serde(default)]
        content: String,
    },
    Divider {
        #[serde(default)]
        label: String,
    },
}

fn default_max() -> f64 {
    100.0
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct BarItem {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub value: f64,
    #[serde(default)]
    pub tone: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct StatusItem {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub detail: String,
}

/// Lowered closed-variant visual row rendered by `terminal.contract`.
#[derive(Clone, Debug, Default)]
pub struct RenderedRow {
    pub id: String,
    /// `"heading" | "text" | "bar" | "status" | "table_header" | "table_row" | "code" | "divider" | "metrics"`
    pub kind: String,
    /// `"default" | "muted" | "info" | "success" | "warn" | "danger" | "accent"`
    pub tone: String,
    pub label: String,
    pub value: String,
    pub detail: String,
}

/// Lowered SDUI surface ready for `terminal.contract`.
#[derive(Clone, Debug, Default)]
pub struct RenderedSurface {
    pub active: bool,
    pub id: String,
    pub title: String,
    pub rows: Vec<RenderedRow>,
}

impl RenderedSurface {
    pub fn to_plan_value(&self) -> PlanValue {
        let rows: Vec<PlanValue> = self
            .rows
            .iter()
            .map(|r| {
                PlanValue::Record(Items::from(vec![
                    PlanValue::str(&r.id),
                    PlanValue::str(&r.kind),
                    PlanValue::str(&r.tone),
                    PlanValue::str(&r.label),
                    PlanValue::str(&r.value),
                    PlanValue::str(&r.detail),
                ]))
            })
            .collect();
        PlanValue::Record(Items::from(vec![
            PlanValue::Bool(self.active),
            PlanValue::str(&self.id),
            PlanValue::str(&self.title),
            PlanValue::List(Items::from(rows)),
        ]))
    }

    /// Render a compact Markdown/text representation for inline transcript entries.
    pub fn to_blocks(&self) -> Vec<crate::Block> {
        let mut out = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            let id = format!("s{i}");
            match r.kind.as_str() {
                "code" => out.push(crate::Block {
                    id,
                    kind: "code".into(),
                    lang: r.label.clone(),
                    body: r.value.clone(),
                }),
                "heading" => out.push(crate::Block {
                    id,
                    kind: "text".into(),
                    lang: String::new(),
                    body: format!("**{}**", r.label),
                }),
                "divider" => {
                    let body = if r.label.is_empty() {
                        "────────────────────────────────────────".to_string()
                    } else {
                        format!("── {} ──────────────────────────────", r.label)
                    };
                    out.push(crate::Block {
                        id,
                        kind: "text".into(),
                        lang: String::new(),
                        body,
                    });
                }
                _ => {
                    let mut parts = Vec::new();
                    if !r.label.is_empty() {
                        parts.push(r.label.as_str());
                    }
                    if !r.value.is_empty() {
                        parts.push(r.value.as_str());
                    }
                    if !r.detail.is_empty() {
                        parts.push(r.detail.as_str());
                    }
                    out.push(crate::Block {
                        id,
                        kind: "text".into(),
                        lang: String::new(),
                        body: parts.join("  "),
                    });
                }
            }
        }
        if out.is_empty() {
            out.push(crate::Block {
                id: "s0".into(),
                kind: "text".into(),
                lang: String::new(),
                body: self.title.clone(),
            });
        }
        out
    }
}

/// Lower an already-parsed [`SduiDoc`] into a [`RenderedSurface`].
pub fn lower_doc(doc: &SduiDoc) -> Result<RenderedSurface, String> {
    if doc.ub != UB_SCHEMA_VERSION {
        return Err(format!(
            "unsupported SDUI schema version `ub: {}` (expected {})",
            doc.ub, UB_SCHEMA_VERSION
        ));
    }
    if doc.clear || (doc.root.is_none() && doc.children.is_empty() && doc.title.is_empty()) {
        return Ok(RenderedSurface::default());
    }
    let mut rows = Vec::new();
    if let Some(root) = &doc.root {
        lower_node(root, &mut rows);
    }
    for child in &doc.children {
        lower_node(child, &mut rows);
    }
    for (idx, row) in rows.iter_mut().enumerate() {
        row.id = format!("r{idx}");
    }
    Ok(RenderedSurface {
        active: !rows.is_empty() || !doc.title.is_empty(),
        id: doc.id.clone(),
        title: doc.title.clone(),
        rows,
    })
}

/// Parse an SDUI JSON payload and lower it into a [`RenderedSurface`].
pub fn parse_and_lower(raw: &str) -> Result<(SduiDoc, RenderedSurface), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return Ok((
            SduiDoc {
                clear: true,
                ..SduiDoc::default()
            },
            RenderedSurface::default(),
        ));
    }
    let doc: SduiDoc =
        serde_json::from_str(trimmed).map_err(|e| format!("invalid SDUI JSON: {e}"))?;
    let surface = lower_doc(&doc)?;
    Ok((doc, surface))
}

fn norm_tone(t: &str) -> String {
    match t.trim().to_ascii_lowercase().as_str() {
        "muted" | "dim" | "secondary" => "muted",
        "info" | "blue" => "info",
        "success" | "ok" | "green" | "pass" => "success",
        "warn" | "warning" | "yellow" => "warn",
        "danger" | "error" | "err" | "red" | "fail" => "danger",
        "accent" | "purple" | "magenta" => "accent",
        _ => "default",
    }
    .to_string()
}

fn render_bar(fraction: f64, width: usize) -> String {
    let f = fraction.clamp(0.0, 1.0);
    let eighths = (f * (width as f64) * 8.0).round() as usize;
    let full = eighths / 8;
    let rem = eighths % 8;
    let partial = match rem {
        0 => "",
        1 => "▏",
        2 => "▎",
        3 => "▍",
        4 => "▌",
        5 => "▋",
        6 => "▊",
        _ => "▉",
    };
    let mut out = String::with_capacity(width * 3);
    for _ in 0..full.min(width) {
        out.push('█');
    }
    let used = if !partial.is_empty() && full < width {
        out.push_str(partial);
        full + 1
    } else {
        full.min(width)
    };
    for _ in used..width {
        out.push('░');
    }
    out
}

fn render_sparkline(values: &[f64]) -> String {
    const TICKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    if values.is_empty() {
        return String::new();
    }
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = (max - min).abs();
    values
        .iter()
        .map(|&v| {
            if span < 1e-12 {
                TICKS[3]
            } else {
                let norm = ((v - min) / span).clamp(0.0, 1.0);
                let idx = (norm * 7.0).round() as usize;
                TICKS[idx.min(7)]
            }
        })
        .collect()
}

fn fmt_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    }
}

fn status_glyph(status: &str) -> (&'static str, &'static str) {
    match status.trim().to_ascii_lowercase().as_str() {
        "ok" | "pass" | "done" | "success" => ("✓", "success"),
        "warn" | "warning" => ("⚠", "warn"),
        "error" | "err" | "fail" | "failed" => ("✗", "danger"),
        "running" | "active" | "busy" => ("●", "info"),
        _ => ("○", "muted"),
    }
}

fn lower_node(node: &SduiNode, out: &mut Vec<RenderedRow>) {
    match node {
        SduiNode::Column { title, children } => {
            if !title.is_empty() {
                out.push(RenderedRow {
                    kind: "heading".into(),
                    tone: "info".into(),
                    label: title.clone(),
                    ..RenderedRow::default()
                });
            }
            for c in children {
                lower_node(c, out);
            }
        }
        SduiNode::Row { children } => {
            // Compact horizontal strip for metrics/badges/text placed in a row.
            let mut segments = Vec::new();
            let mut row_tone = String::from("default");
            let mut fallback = Vec::new();
            for c in children {
                match c {
                    SduiNode::Metric {
                        label,
                        value,
                        delta,
                        tone,
                    } => {
                        if row_tone == "default" && !tone.is_empty() {
                            row_tone = norm_tone(tone);
                        }
                        let mut seg = if label.is_empty() {
                            value.clone()
                        } else {
                            format!("{label}: {value}")
                        };
                        if !delta.is_empty() {
                            seg.push_str(&format!(" ({delta})"));
                        }
                        segments.push(seg);
                    }
                    SduiNode::Badge { text, tone } => {
                        if row_tone == "default" && !tone.is_empty() {
                            row_tone = norm_tone(tone);
                        }
                        segments.push(format!("[{text}]"));
                    }
                    SduiNode::Text { content, tone, .. } => {
                        if row_tone == "default" && !tone.is_empty() {
                            row_tone = norm_tone(tone);
                        }
                        segments.push(content.clone());
                    }
                    other => fallback.push(other),
                }
            }
            if !segments.is_empty() {
                out.push(RenderedRow {
                    kind: "metrics".into(),
                    tone: row_tone,
                    label: segments.join("   │   "),
                    ..RenderedRow::default()
                });
            }
            for other in fallback {
                lower_node(other, out);
            }
        }
        SduiNode::Text {
            content,
            tone,
            bold,
        } => {
            out.push(RenderedRow {
                kind: if *bold { "heading" } else { "text" }.into(),
                tone: norm_tone(tone),
                label: content.clone(),
                ..RenderedRow::default()
            });
        }
        SduiNode::Metric {
            label,
            value,
            delta,
            tone,
        } => {
            out.push(RenderedRow {
                kind: "metrics".into(),
                tone: norm_tone(tone),
                label: label.clone(),
                value: value.clone(),
                detail: delta.clone(),
                ..RenderedRow::default()
            });
        }
        SduiNode::Progress {
            label,
            value,
            max,
            unit,
            tone,
        } => {
            let denom = if *max <= 0.0 { 100.0 } else { *max };
            let frac = (*value / denom).clamp(0.0, 1.0);
            let bar = render_bar(frac, 24);
            let pct = (frac * 100.0).round() as i64;
            let detail = if unit.is_empty() {
                format!("{pct}% ({}/{})", fmt_num(*value), fmt_num(denom))
            } else {
                format!("{pct}% ({}/{}{unit})", fmt_num(*value), fmt_num(denom))
            };
            out.push(RenderedRow {
                kind: "bar".into(),
                tone: if tone.is_empty() {
                    "info".into()
                } else {
                    norm_tone(tone)
                },
                label: label.clone(),
                value: bar,
                detail,
                ..RenderedRow::default()
            });
        }
        SduiNode::BarChart {
            title,
            max,
            unit,
            items,
        } => {
            if !title.is_empty() {
                out.push(RenderedRow {
                    kind: "heading".into(),
                    tone: "info".into(),
                    label: title.clone(),
                    ..RenderedRow::default()
                });
            }
            let max_val = max.filter(|m| *m > 0.0).unwrap_or_else(|| {
                items
                    .iter()
                    .map(|i| i.value)
                    .fold(0.0_f64, f64::max)
                    .max(1.0)
            });
            let label_w = items
                .iter()
                .map(|i| i.label.chars().count())
                .max()
                .unwrap_or(0)
                .clamp(4, 18);
            for item in items {
                let frac = (item.value / max_val).clamp(0.0, 1.0);
                let padded = format!("{:<width$}", item.label, width = label_w);
                let val_str = if unit.is_empty() {
                    fmt_num(item.value)
                } else {
                    format!("{}{unit}", fmt_num(item.value))
                };
                out.push(RenderedRow {
                    kind: "bar".into(),
                    tone: if item.tone.is_empty() {
                        "accent".into()
                    } else {
                        norm_tone(&item.tone)
                    },
                    label: padded,
                    value: render_bar(frac, 22),
                    detail: val_str,
                    ..RenderedRow::default()
                });
            }
        }
        SduiNode::Sparkline {
            label,
            values,
            unit,
            tone,
        } => {
            let spark = render_sparkline(values);
            let detail = if values.is_empty() {
                String::new()
            } else {
                let last = *values.last().unwrap_or(&0.0);
                let min = values.iter().copied().fold(f64::INFINITY, f64::min);
                let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                format!(
                    "now {}{unit} (min {}, max {})",
                    fmt_num(last),
                    fmt_num(min),
                    fmt_num(max)
                )
            };
            out.push(RenderedRow {
                kind: "bar".into(),
                tone: if tone.is_empty() {
                    "accent".into()
                } else {
                    norm_tone(tone)
                },
                label: label.clone(),
                value: spark,
                detail,
                ..RenderedRow::default()
            });
        }
        SduiNode::Table {
            title,
            headers,
            rows,
        } => {
            if !title.is_empty() {
                out.push(RenderedRow {
                    kind: "heading".into(),
                    tone: "info".into(),
                    label: title.clone(),
                    ..RenderedRow::default()
                });
            }
            let ncols = headers
                .len()
                .max(rows.iter().map(Vec::len).max().unwrap_or(0));
            if ncols == 0 {
                return;
            }
            let mut widths = vec![0usize; ncols];
            for (c, h) in headers.iter().enumerate() {
                widths[c] = widths[c].max(h.chars().count());
            }
            for r in rows {
                for (c, cell) in r.iter().enumerate() {
                    widths[c] = widths[c].max(cell.chars().count());
                }
            }
            for w in &mut widths {
                *w = (*w).min(28);
            }
            let fmt_row = |cells: &[String]| -> String {
                (0..ncols)
                    .map(|c| {
                        let s = cells.get(c).map(String::as_str).unwrap_or("");
                        format!("{:<width$}", s, width = widths[c])
                    })
                    .collect::<Vec<_>>()
                    .join(" │ ")
            };
            if !headers.is_empty() {
                out.push(RenderedRow {
                    kind: "table_header".into(),
                    tone: "info".into(),
                    label: fmt_row(headers),
                    ..RenderedRow::default()
                });
            }
            for r in rows {
                out.push(RenderedRow {
                    kind: "table_row".into(),
                    tone: "default".into(),
                    label: fmt_row(r),
                    ..RenderedRow::default()
                });
            }
        }
        SduiNode::StatusList { title, items } => {
            if !title.is_empty() {
                out.push(RenderedRow {
                    kind: "heading".into(),
                    tone: "info".into(),
                    label: title.clone(),
                    ..RenderedRow::default()
                });
            }
            for item in items {
                let (glyph, tone) = status_glyph(&item.status);
                out.push(RenderedRow {
                    kind: "status".into(),
                    tone: tone.into(),
                    label: glyph.into(),
                    value: item.label.clone(),
                    detail: item.detail.clone(),
                    ..RenderedRow::default()
                });
            }
        }
        SduiNode::Badge { text, tone } => {
            out.push(RenderedRow {
                kind: "metrics".into(),
                tone: norm_tone(tone),
                label: format!("[{text}]"),
                ..RenderedRow::default()
            });
        }
        SduiNode::Code { lang, content } => {
            out.push(RenderedRow {
                kind: "code".into(),
                tone: "muted".into(),
                label: lang.clone(),
                value: content.clone(),
                ..RenderedRow::default()
            });
        }
        SduiNode::Divider { label } => {
            out.push(RenderedRow {
                kind: "divider".into(),
                tone: "muted".into(),
                label: label.clone(),
                ..RenderedRow::default()
            });
        }
    }
}
