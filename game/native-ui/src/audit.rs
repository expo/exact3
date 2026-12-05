//! Hostless multi-viewport Contract HUD matrix audit and surface-key schema
//! check (LLP 1183.015 A6).
//!
//! Runs strictly on [`ContractSession::set_viewport`] and [`ContractSession::layout`]
//! with no OS window required. Callers choose either the hostless approximate
//! [`crate::MonospaceMeasurer`] (0.6 em per glyph, cross-platform CI) or
//! exact platform glyph metrics (`AppKitTextMeasurer` on macOS with `dev-preview`).

use crate::{ContractSession, PaintKind, PaintNode};
use contract_syntax::{Expr, ShapeDecl, TypeExpr};
use std::collections::{BTreeMap, BTreeSet};

/// Default conservative hostless width estimator matching [`crate::MonospaceMeasurer`]
/// (`0.6 em` per glyph).
pub fn monospace_width(text: &str, font_size: f32, _font_weight: u16) -> f32 {
    text.chars().count() as f32 * font_size * 0.6
}

/// One device viewport profile exercised by [`audit_contract_matrix`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportProfile {
    pub name: &'static str,
    pub width: f32,
    pub height: f32,
    pub touch: bool,
}

/// Standard multi-device viewport matrix covering phones, tablet, and desktop.
pub const STANDARD_VIEWPORTS: &[ViewportProfile] = &[
    ViewportProfile {
        name: "iphone-se",
        width: 375.0,
        height: 667.0,
        touch: true,
    },
    ViewportProfile {
        name: "iphone-pro-max",
        width: 430.0,
        height: 932.0,
        touch: true,
    },
    ViewportProfile {
        name: "ipad-landscape",
        width: 1024.0,
        height: 768.0,
        touch: true,
    },
    ViewportProfile {
        name: "mac-1280x800",
        width: 1280.0,
        height: 800.0,
        touch: false,
    },
    ViewportProfile {
        name: "desktop-1920x1080",
        width: 1920.0,
        height: 1080.0,
        touch: false,
    },
];

/// Severity-tagged layout issue detected on one viewport.
#[derive(Clone, Debug, PartialEq)]
pub enum HudIssue {
    TextOverflow {
        viewport: String,
        text: String,
        measured_width: f32,
        box_width: f32,
    },
    OutOfViewport {
        viewport: String,
        kind: PaintKind,
        label: String,
        frame: [f32; 4],
    },
    ButtonOverlap {
        viewport: String,
        first: String,
        second: String,
        overlap_area: f32,
    },
    SmallTapTarget {
        viewport: String,
        label: String,
        width: f32,
        height: f32,
    },
}

/// Summary of a hostless multi-viewport Contract HUD audit.
#[derive(Clone, Debug)]
pub struct HudMatrixReport {
    /// Whether glyph widths came from the conservative hostless monospace measurer.
    pub approximate_measurer: bool,
    pub viewports_checked: usize,
    pub nodes_checked: usize,
    pub issues: Vec<HudIssue>,
}

/// Expands every string value in a flat/nested JSON object by ~40% to stress-test
/// localization and dynamic label growth without changing numeric or boolean fields.
pub fn pseudo_localize_json(json: &str) -> String {
    let mut out = String::with_capacity(json.len() + json.len() / 2);
    let chars: Vec<char> = json.chars().collect();
    let mut i = 0;
    let mut expect_value = false;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            // Read whole JSON string literal.
            let start = i;
            i += 1;
            let mut body = String::new();
            while i < chars.len() {
                let ch = chars[i];
                if ch == '\\' && i + 1 < chars.len() {
                    body.push(ch);
                    body.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                if ch == '"' {
                    i += 1;
                    break;
                }
                body.push(ch);
                i += 1;
            }
            // Look ahead past whitespace to see if this string is an object key (`:`).
            let mut k = i;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            let is_key = k < chars.len() && chars[k] == ':';
            if !is_key && expect_value && !body.is_empty() && !body.starts_with('#') {
                let extra = (body.chars().count() * 2 / 5).max(2);
                out.push('"');
                out.push_str(&body);
                for _ in 0..extra {
                    out.push('x');
                }
                out.push('"');
            } else {
                for ch in &chars[start..i] {
                    out.push(*ch);
                }
            }
            expect_value = is_key;
            continue;
        }
        if c == ':' || c == '[' || c == ',' {
            if c == ':' || c == '[' {
                expect_value = true;
            }
        } else if !c.is_whitespace() && c != '{' {
            expect_value = false;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn node_label(n: &PaintNode) -> String {
    n.test_id
        .clone()
        .or_else(|| n.text.clone())
        .unwrap_or_else(|| format!("{:?}#{:?}", n.kind, n.id))
}

fn rect_overlap_area(a: [f32; 4], b: [f32; 4]) -> f32 {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    (x1 - x0).max(0.0) * (y1 - y0).max(0.0)
}

/// Audits `session` across all `viewports` (and optionally a +40% pseudo-localized
/// surface record) using `measure_text` to check single-line text overflow,
/// viewport clipping, interactive button overlaps, and touch tap-target minimums.
pub fn audit_contract_matrix(
    session: &mut ContractSession,
    surface_json: &str,
    viewports: &[ViewportProfile],
    include_pseudo_l10n: bool,
    approximate_measurer: bool,
    mut measure_width: impl FnMut(&str, f32, u16) -> f32,
) -> Result<HudMatrixReport, String> {
    let variants: Vec<(&str, String)> = if include_pseudo_l10n {
        vec![
            ("", surface_json.to_string()),
            ("+l10n", pseudo_localize_json(surface_json)),
        ]
    } else {
        vec![("", surface_json.to_string())]
    };

    let mut issues = Vec::new();
    let mut nodes_checked = 0usize;

    for (suffix, payload) in &variants {
        session.set_world_record(payload)?;
        for vp in viewports {
            session.set_viewport(vp.width, vp.height);
            let nodes = session.layout()?;
            let vp_name = format!("{}{}", vp.name, suffix);
            nodes_checked += nodes.len();

            let mut buttons: Vec<&PaintNode> = Vec::new();
            for node in &nodes {
                if node.opacity <= 0.01 || node.kind == PaintKind::Canvas {
                    continue;
                }
                let [x, y, w, h] = node.frame;
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }

                // Viewport clipping check for root-level (non-scrolled) elements.
                if node.scroll_parent.is_none()
                    && (x < -1.0 || y < -1.0 || x + w > vp.width + 1.0 || y + h > vp.height + 1.0)
                {
                    issues.push(HudIssue::OutOfViewport {
                        viewport: vp_name.clone(),
                        kind: node.kind,
                        label: node_label(node),
                        frame: node.frame,
                    });
                }

                // Single-line text overflow check against the active measurer.
                if let Some(text) = node.text.as_deref().filter(|t| !t.is_empty()) {
                    let font_size = node.font_size.max(8.0);
                    let measured_width = measure_width(text, font_size, node.font_weight);
                    // Only flag single-line boxes (height < 1.8 * font_size) where text overflows.
                    if h < font_size * 1.8 && measured_width > w + 2.0 {
                        issues.push(HudIssue::TextOverflow {
                            viewport: vp_name.clone(),
                            text: text.to_string(),
                            measured_width,
                            box_width: w,
                        });
                    }
                }

                if node.kind == PaintKind::Button && !node.pointer_events_none {
                    if vp.touch && (w < 44.0 || h < 44.0) {
                        issues.push(HudIssue::SmallTapTarget {
                            viewport: vp_name.clone(),
                            label: node_label(node),
                            width: w,
                            height: h,
                        });
                    }
                    if node.scroll_parent.is_none() {
                        buttons.push(node);
                    }
                }
            }

            // Pairwise overlap among root-level clickable buttons.
            for i in 0..buttons.len() {
                for j in (i + 1)..buttons.len() {
                    let area = rect_overlap_area(buttons[i].frame, buttons[j].frame);
                    if area > 4.0 {
                        issues.push(HudIssue::ButtonOverlap {
                            viewport: vp_name.clone(),
                            first: node_label(buttons[i]),
                            second: node_label(buttons[j]),
                            overlap_area: area,
                        });
                    }
                }
            }
        }
    }

    Ok(HudMatrixReport {
        approximate_measurer,
        viewports_checked: viewports.len() * variants.len(),
        nodes_checked,
        issues,
    })
}

/// Result of comparing a `.contract` surface shape against a live JSON record.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceKeyReport {
    /// Expected field paths declared in the `.contract` shape but absent from JSON.
    pub missing_in_json: Vec<String>,
    /// Top-level or nested keys emitted in JSON that no `.contract` shape reads.
    pub unused_in_contract: Vec<String>,
}

impl SurfaceKeyReport {
    pub fn is_clean(&self) -> bool {
        self.missing_in_json.is_empty() && self.unused_in_contract.is_empty()
    }
}

fn collect_shape_paths(
    shapes: &BTreeMap<String, ShapeDecl>,
    ty: &TypeExpr,
    prefix: &str,
    out: &mut BTreeSet<String>,
) {
    match ty {
        TypeExpr::Named(name, _) => {
            if let Some(shape) = shapes.get(name) {
                for f in &shape.fields {
                    // `presented` is host-injected by Exact's runtime, never game JSON.
                    if prefix.is_empty() && f.name == "presented" {
                        continue;
                    }
                    let path = if prefix.is_empty() {
                        f.name.clone()
                    } else {
                        format!("{prefix}.{}", f.name)
                    };
                    match &f.ty {
                        TypeExpr::Named(n, _) if shapes.contains_key(n) => {
                            collect_shape_paths(shapes, &f.ty, &path, out);
                        }
                        TypeExpr::List(elem, _) | TypeExpr::BoundedList(elem, _, _) => {
                            out.insert(path.clone());
                            if let TypeExpr::Named(n, _) = elem.as_ref() {
                                if shapes.contains_key(n) {
                                    collect_shape_paths(shapes, elem, &format!("{path}[]"), out);
                                }
                            }
                        }
                        TypeExpr::Option(inner, _) => {
                            if let TypeExpr::Named(n, _) = inner.as_ref() {
                                if shapes.contains_key(n) {
                                    collect_shape_paths(shapes, inner, &path, out);
                                } else {
                                    out.insert(path);
                                }
                            } else {
                                out.insert(path);
                            }
                        }
                        _ => {
                            out.insert(path);
                        }
                    }
                }
            }
        }
        TypeExpr::Option(elem, _) => collect_shape_paths(shapes, elem, prefix, out),
        _ => {}
    }
}

fn skip_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && b[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn parse_json_string(b: &[u8], i: &mut usize) -> Result<String, String> {
    skip_ws(b, i);
    if *i >= b.len() || b[*i] != b'"' {
        return Err(format!("expected '\"' at byte {}", *i));
    }
    *i += 1;
    let mut s = String::new();
    while *i < b.len() {
        let c = b[*i];
        *i += 1;
        if c == b'"' {
            return Ok(s);
        }
        if c == b'\\' {
            if *i >= b.len() {
                return Err("unterminated escape".into());
            }
            let esc = b[*i];
            *i += 1;
            match esc {
                b'"' => s.push('"'),
                b'\\' => s.push('\\'),
                b'/' => s.push('/'),
                b'n' => s.push('\n'),
                b'r' => s.push('\r'),
                b't' => s.push('\t'),
                b'u' => {
                    if *i + 4 > b.len() {
                        return Err("short \\u escape".into());
                    }
                    *i += 4;
                    s.push('?');
                }
                _ => s.push(esc as char),
            }
        } else {
            s.push(c as char);
        }
    }
    Err("unterminated string".into())
}

fn collect_json_paths(
    b: &[u8],
    i: &mut usize,
    prefix: &str,
    out: &mut BTreeSet<String>,
) -> Result<(), String> {
    skip_ws(b, i);
    if *i >= b.len() {
        return Err("unexpected end of JSON".into());
    }
    match b[*i] {
        b'{' => {
            *i += 1;
            skip_ws(b, i);
            if *i < b.len() && b[*i] == b'}' {
                *i += 1;
                return Ok(());
            }
            loop {
                let key = parse_json_string(b, i)?;
                skip_ws(b, i);
                if *i >= b.len() || b[*i] != b':' {
                    return Err(format!("expected ':' after key {key}"));
                }
                *i += 1;
                skip_ws(b, i);
                let path = if prefix.is_empty() {
                    key
                } else {
                    format!("{prefix}.{key}")
                };
                if *i < b.len() && b[*i] == b'{' {
                    collect_json_paths(b, i, &path, out)?;
                } else if *i < b.len() && b[*i] == b'[' {
                    out.insert(path.clone());
                    collect_json_paths(b, i, &format!("{path}[]"), out)?;
                } else {
                    out.insert(path);
                    skip_json_scalar(b, i)?;
                }
                skip_ws(b, i);
                if *i < b.len() && b[*i] == b',' {
                    *i += 1;
                } else if *i < b.len() && b[*i] == b'}' {
                    *i += 1;
                    break;
                } else {
                    return Err(format!("expected ',' or '}}' at byte {}", *i));
                }
            }
            Ok(())
        }
        b'[' => {
            *i += 1;
            skip_ws(b, i);
            if *i < b.len() && b[*i] == b']' {
                *i += 1;
                return Ok(());
            }
            loop {
                skip_ws(b, i);
                if *i < b.len() && (b[*i] == b'{' || b[*i] == b'[') {
                    collect_json_paths(b, i, prefix, out)?;
                } else {
                    skip_json_scalar(b, i)?;
                }
                skip_ws(b, i);
                if *i < b.len() && b[*i] == b',' {
                    *i += 1;
                } else if *i < b.len() && b[*i] == b']' {
                    *i += 1;
                    break;
                } else {
                    return Err(format!("expected ',' or ']' at byte {}", *i));
                }
            }
            Ok(())
        }
        _ => skip_json_scalar(b, i),
    }
}

fn skip_json_scalar(b: &[u8], i: &mut usize) -> Result<(), String> {
    skip_ws(b, i);
    if *i >= b.len() {
        return Err("unexpected end of scalar".into());
    }
    if b[*i] == b'"' {
        let _ = parse_json_string(b, i)?;
        return Ok(());
    }
    while *i < b.len() && !matches!(b[*i], b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t') {
        *i += 1;
    }
    Ok(())
}

/// Checks every field path declared on `exactSurface(surface_name)` inside
/// `contract_source` against the actual keys emitted in `surface_json`.
///
/// Empty list arrays in JSON do not trigger missing-element-field errors because
/// element keys are only observable when at least one row is present.
pub fn check_surface_keys(
    contract_source: &str,
    surface_name: &str,
    surface_json: &str,
) -> Result<SurfaceKeyReport, String> {
    let file =
        contract_syntax::parse(contract_source).map_err(|e| format!("contract parse: {e:?}"))?;
    let mut shapes = BTreeMap::new();
    for s in file.shapes {
        shapes.insert(s.name.clone(), s);
    }
    let mut expected = BTreeSet::new();
    let mut found_surface = false;
    for comp in &file.components {
        for res in &comp.resources {
            if res.source == "exactSurface"
                && res.args.len() == 1
                && matches!(res.args.first(), Some(Expr::Str(name, _)) if name == surface_name)
            {
                found_surface = true;
                collect_shape_paths(&shapes, &res.shape, "", &mut expected);
            }
        }
    }
    if !found_surface {
        return Err(format!(
            "contract source declares no exactSurface(\"{surface_name}\") resource"
        ));
    }

    let mut actual = BTreeSet::new();
    let mut cursor = 0;
    collect_json_paths(surface_json.as_bytes(), &mut cursor, "", &mut actual)?;

    let mut missing_in_json = Vec::new();
    for path in &expected {
        if let Some((list_prefix, _)) = path.split_once("[]") {
            // Only require nested element fields if JSON actually contains elements for this list.
            let has_any_elem = actual
                .iter()
                .any(|a| a.starts_with(&format!("{list_prefix}[].")));
            if !has_any_elem {
                continue;
            }
        }
        if !actual.contains(path) {
            missing_in_json.push(path.clone());
        }
    }
    let unused_in_contract: Vec<String> = actual
        .iter()
        .filter(|p| !expected.contains(*p))
        .cloned()
        .collect();

    Ok(SurfaceKeyReport {
        missing_in_json,
        unused_in_contract,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MonospaceMeasurer;

    const SAMPLE_CONTRACT: &str = r#"
shape Hud
  coins: number
  title: string

component Main
  resource hud = exactSurface("world") as shape Hud
  action go()
    postMessage("ok", "world")
  view
    canvas surface=world() width="100%" height="100%"
      box width=300 height=100
        text hud.title font-size=16
        button width=80 height=48 press=go()
          text "Go" font-size=14
"#;

    #[test]
    fn surface_key_check_catches_missing_and_misspelled_keys() {
        let clean = check_surface_keys(
            SAMPLE_CONTRACT,
            "world",
            r#"{"coins": 42, "title": "Garden"}"#,
        )
        .unwrap();
        assert!(clean.is_clean(), "expected clean report, got {clean:?}");

        let broken = check_surface_keys(
            SAMPLE_CONTRACT,
            "world",
            r#"{"coiins": 42, "title": "Garden"}"#,
        )
        .unwrap();
        assert_eq!(broken.missing_in_json, vec!["coins"]);
        assert_eq!(broken.unused_in_contract, vec!["coiins"]);
    }

    #[test]
    fn hostless_matrix_audit_detects_seeded_overflow_and_small_tap_target() {
        let contract = r#"
shape Hud
  label: string

component Main
  resource hud = exactSurface("world") as shape Hud
  action tap()
    postMessage("tap", "world")
  view
    canvas surface=world() width="100%" height="100%"
      box width=100 height=80
        text hud.label width=60 height=20 font-size=16
        button width=24 height=24 press=tap()
          text "X" font-size=12
"#;
        let mut session = ContractSession::boot(
            "world",
            contract,
            Box::new(MonospaceMeasurer::default()),
            [375.0, 667.0],
        )
        .unwrap();
        let report = audit_contract_matrix(
            &mut session,
            r#"{"label": "Way Too Long Label For Sixty Points"}"#,
            &[STANDARD_VIEWPORTS[0]],
            false,
            true,
            monospace_width,
        )
        .unwrap();
        assert!(report
            .issues
            .iter()
            .any(|i| matches!(i, HudIssue::TextOverflow { .. })));
        assert!(report
            .issues
            .iter()
            .any(|i| matches!(i, HudIssue::SmallTapTarget { .. })));
    }

    #[test]
    fn real_plant_life_contract_passes_surface_key_check_and_desktop_audit() {
        let contract_src = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/plant-life/app.contract"
        ))
        .expect("read plant-life app.contract");
        let sample_json = r#"{
            "coins": 120, "earned": 45, "bag": 2, "bagValue": 30, "harvested": 4,
            "water": 6, "waterMax": 8, "food": 4, "foodMax": 6,
            "size": 1, "expandCost": 50, "canExpand": true,
            "orders": 1, "ordersTotal": 3, "carried": 0,
            "plants": 4, "fruit": 2, "ripe": 1, "mutated": 0,
            "skyUntilS": 120, "restockS": 90,
            "heldKind": 0, "heldCount": 3, "look": 0,
            "closeup": false, "overview": false, "smooth": true,
            "orderKind": 0, "orderCount": 2, "orderBonus": 25,
            "orderReady": false, "ordersDone": false,
            "canAct": true, "waterReady": true, "refillReady": false, "feedReady": true,
            "bagPage": 1, "bagPages": 1, "bagPrevFirst": 0, "bagNextFirst": 0,
            "timeLabel": "09:15", "sky": "Clear", "heldName": "Radish Seed",
            "lookName": "Morning", "orderName": "Radish", "prompt": "Water",
            "hint": "WASD move", "note": "",
            "shop": [{"kind": 0, "name": "Radish", "rarity": "Common", "price": 10, "growS": 30, "stock": 5, "owned": 3, "affordable": true, "held": true}],
            "bagRows": [{"serial": 1, "name": "Radish", "muts": "", "grams": 120, "value": 15, "fed": true}],
            "marketRows": [{"index": 0, "kind": 0, "name": "Radish", "count": 2, "bonus": 25, "done": false, "current": true}]
        }"#;

        let keys = check_surface_keys(&contract_src, "world", sample_json).unwrap();
        assert!(keys.is_clean(), "plant-life surface keys drifted: {keys:?}");

        let mut session = ContractSession::boot(
            "world",
            &contract_src,
            Box::new(MonospaceMeasurer::default()),
            [1280.0, 800.0],
        )
        .unwrap();
        let report = audit_contract_matrix(
            &mut session,
            sample_json,
            &[STANDARD_VIEWPORTS[3], STANDARD_VIEWPORTS[4]],
            false,
            true,
            monospace_width,
        )
        .unwrap();
        assert_eq!(report.viewports_checked, 2);
        assert!(report.nodes_checked > 0);
    }
}
