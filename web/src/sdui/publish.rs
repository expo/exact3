//! Auto-wiring SDUI publisher for `exact-static-web` (`LLP 1210.000` D5, `P9`).
//!
//! Inspects a compiled `Plan` for `as remote X3RS` fetches (`Accept: application/vnd.exact.x3rs+bin`)
//! or built-in `<remote-surface>` / `<widget-surface>` view slots.
//! - Apps that use none (`hello`, static sites, `apps/notes/app.contract`) emit **0 bytes** and
//!   **0 extra files** (`P9`).
//! - Apps that declare them receive the build-closed `<script type="importmap">`, external
//!   `async` `sdui/exact-stream.mjs` (`<= 512 B Br`), lazy opt-in SDUI ES modules with SHA-256 SRI,
//!   and `sdui-csp.json` carrying strict hash-only HTTP `Content-Security-Policy` headers.

use crate::chunk_api::{build_document_csp_v2, ChunkCapabilities, DocumentCspPolicy};
use crate::sdui::stream::{sha256_b64, EXACT_STREAM_MJS};
use crate::sdui::webview::WEBVIEW_BRIDGE_MJS;
use crate::sdui::{
    emit_module_js, CELL_GRAPH_MJS, CHART_MJS, DIAGRAM_MJS, HOST_CORE_MJS, MATH_MJS,
    SURFACE_HOST_MJS,
};
use std::collections::{BTreeMap, BTreeSet};

/// Appends the runtime `data-exact-surface` marker attribute for `<remote-surface>` / `<widget-surface>`.
pub(crate) fn push_surface_attr(
    plan: &crate::plan::Plan<'_>,
    site: usize,
    attrs: &mut Vec<String>,
) {
    if let Some(surface) =
        match crate::projection::props::literal(plan, site, exact_kernel_style::PropId::SemanticTag)
            .as_deref()
        {
            Some("remote-surface") => Some("remote"),
            Some("widget-surface") => Some("widget"),
            _ => None,
        }
    {
        attrs.push(format!("'data-exact-surface':\"{surface}\""));
    }
}

/// Returns `true` iff `plan` declares an `X3RS` remote fetch or a `<remote-surface>`/`<widget-surface>` slot.
pub(crate) fn plan_uses_sdui(plan: &crate::plan::Plan<'_>) -> bool {
    let has_x3rs_fetch = plan.fetches.iter().any(|f| {
        plan.fetch_parts(f.headers)
            .any(|(k, v)| k.eq_ignore_ascii_case("Accept") && v == "application/vnd.exact.x3rs+bin")
    });
    has_x3rs_fetch
        || (0..plan.nodes.len()).any(|site| {
            matches!(
                crate::projection::props::literal(
                    plan,
                    site,
                    exact_kernel_style::PropId::SemanticTag
                )
                .as_deref(),
                Some("remote-surface" | "widget-surface")
            )
        })
}

/// Hoist static HTML `style="..."` attributes into deduplicated `.x3s-N{...}` rules inside
/// `<head><style>` so SDUI documents pass strict hash-only `style-src` CSP v2 with zero
/// `'unsafe-inline'` and zero `'unsafe-hashes'` (`LLP 1210.000` D5.2).
fn hoist_inline_styles(html: &str) -> String {
    let mut rules: BTreeMap<String, usize> = BTreeMap::new();
    let mut ordered: Vec<String> = Vec::new();
    let mut out = String::with_capacity(html.len());
    let mut i = 0usize;
    let bytes = html.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rest = &html[i..];
            // Copy raw <script>...</script> and <style>...</style> blocks verbatim.
            if rest.starts_with("<script") || rest.starts_with("<style") {
                let close = if rest.starts_with("<script") {
                    "</script>"
                } else {
                    "</style>"
                };
                if let Some(end) = rest.find(close) {
                    let stop = i + end + close.len();
                    out.push_str(&html[i..stop]);
                    i = stop;
                    continue;
                }
            }
            let Some(rel_end) = rest.find('>') else {
                out.push_str(rest);
                break;
            };
            let tag_str = &html[i..=i + rel_end];
            if !tag_str.starts_with("</") && !tag_str.starts_with("<!") {
                if let Some(st_pos) = tag_str.find(" style=\"") {
                    let after = &tag_str[st_pos + 8..];
                    if let Some(q_end) = after.find('"') {
                        let decl = after[..q_end].trim();
                        let cls_id = if let Some(&id) = rules.get(decl) {
                            id
                        } else {
                            let id = ordered.len();
                            rules.insert(decl.to_owned(), id);
                            ordered.push(decl.to_owned());
                            id
                        };
                        let cls = format!("x3s-{cls_id}");
                        let mut rewritten = String::with_capacity(tag_str.len());
                        rewritten.push_str(&tag_str[..st_pos]);
                        rewritten.push_str(&after[q_end + 1..]);
                        if let Some(cpos) = rewritten.find(" class=\"") {
                            rewritten.insert_str(cpos + 8, &format!("{cls} "));
                        } else {
                            let insert_at = rewritten.len() - 1;
                            rewritten.insert_str(insert_at, &format!(" class=\"{cls}\""));
                        }
                        out.push_str(&rewritten);
                        i += rel_end + 1;
                        continue;
                    }
                }
            }
            out.push_str(tag_str);
            i += rel_end + 1;
            continue;
        }
        let next_lt = html[i..].find('<').map(|p| i + p).unwrap_or(bytes.len());
        out.push_str(&html[i..next_lt]);
        i = next_lt;
    }
    if ordered.is_empty() {
        return out;
    }
    let mut sheet = String::new();
    for (idx, decl) in ordered.iter().enumerate() {
        sheet.push_str(&format!(".x3s-{idx}{{{decl}}}"));
    }
    let safe_sheet = crate::sanitize::escape_inline_style(&sheet);
    if let Some(style_end) = out.find("</style>") {
        let mut combined = String::with_capacity(out.len() + safe_sheet.len());
        combined.push_str(&out[..style_end]);
        combined.push_str(&safe_sheet);
        combined.push_str(&out[style_end..]);
        combined
    } else if let Some(head_end) = out.find("</head>") {
        let mut combined = String::with_capacity(out.len() + safe_sheet.len() + 15);
        combined.push_str(&out[..head_end]);
        combined.push_str("<style>");
        combined.push_str(&safe_sheet);
        combined.push_str("</style>");
        combined.push_str(&out[head_end..]);
        combined
    } else {
        out
    }
}

/// Upgrade `mutation-dom.js` / `resource.js` `node.setAttribute(name,value)` calls on SDUI
/// documents so `name==="style"` writes via CSP3-exempt CSSOM `node.style.setProperty(...)`
/// instead of `setAttribute("style", ...)` (`LLP 1210.000` D5.2, `P9`: 0 B on non-SDUI apps).
pub(crate) fn rewrite_dynamic_styles_to_cssom(html: &str) -> String {
    const NEEDLE: &str =
        "if(node.getAttribute(name)!==String(value))node.setAttribute(name,value);";
    const CSSOM: &str = "if(name==='style'){const sv=String(value);const bad=/[\\\\;{}<>]|[\\x00-\\x1f\\x7f]|url\\(|image-set\\(|@import|expression\\(|javascript:|data:|\\/\\*/i;if(node._x3st!==sv){node._x3st=sv;for(let p=node.style.length-1;p>=0;p--)node.style.removeProperty(node.style[p]);for(const d of sv.split(';')){const c=d.indexOf(':');if(c>0){const k=d.slice(0,c).trim(),val=d.slice(c+1).trim();if(k&&val.length<=256&&!bad.test(k)&&!bad.test(val))node.style.setProperty(k,val);}}}}else if(node.getAttribute(name)!==String(value))node.setAttribute(name,value);";
    html.replace(NEEDLE, CSSOM)
}

/// Extract the text contents of every `<tag ...>...</tag>` occurrence in `html`
/// whose opening tag passes `include_tag`.
fn extract_inline_blocks<'a>(
    html: &'a str,
    tag: &str,
    include_tag: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    let open_prefix = format!("<{tag}");
    let close_tag = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find(&open_prefix) {
        let after_prefix = &rest[pos + open_prefix.len()..];
        let next_ch = after_prefix.as_bytes().first().copied();
        if !matches!(next_ch, Some(b'>' | b' ' | b'\t' | b'\n' | b'\r')) {
            rest = after_prefix;
            continue;
        }
        let Some(gt) = after_prefix.find('>') else {
            break;
        };
        let attrs = &after_prefix[..gt];
        let body_start = &after_prefix[gt + 1..];
        let Some(end) = body_start.find(&close_tag) else {
            break;
        };
        if include_tag(attrs) {
            out.push(&body_start[..end]);
        }
        rest = &body_start[end + close_tag.len()..];
    }
    out
}

/// Attach opt-in SDUI ES modules, build-closed SRI importmap, and `sdui-csp.json` when
/// `plan_uses_sdui(plan)` is true. Guaranteed no-op (`0 B`) otherwise.
pub(crate) fn attach_if_used(
    plan: &crate::plan::Plan<'_>,
    document_files: &BTreeSet<String>,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    if !plan_uses_sdui(plan) {
        return Ok(());
    }

    let modules: [(&str, &str, &str); 7] = [
        ("exact-sdui/host-core", "sdui/host-core.mjs", HOST_CORE_MJS),
        (
            "exact-sdui/cell-graph",
            "sdui/cell-graph.mjs",
            CELL_GRAPH_MJS,
        ),
        ("exact-sdui/chart", "sdui/chart.mjs", CHART_MJS),
        ("exact-sdui/math", "sdui/math.mjs", MATH_MJS),
        ("exact-sdui/diagram", "sdui/diagram.mjs", DIAGRAM_MJS),
        (
            "exact-sdui/surface-host",
            "sdui/surface-host.mjs",
            SURFACE_HOST_MJS,
        ),
        (
            "exact-sdui/webview-bridge",
            "sdui/webview-bridge.mjs",
            WEBVIEW_BRIDGE_MJS,
        ),
    ];

    let mut imports_obj = serde_json::Map::new();
    let mut integrity_obj = serde_json::Map::new();
    let mut module_meta = serde_json::Map::new();

    for (spec, path, src) in modules {
        let emitted = emit_module_js(src);
        let digest = sha256_b64(emitted.as_bytes());
        let url = format!("/{path}");
        let sri = format!("sha256-{digest}");
        imports_obj.insert(spec.into(), serde_json::Value::String(url.clone()));
        integrity_obj.insert(url.clone(), serde_json::Value::String(sri.clone()));
        module_meta.insert(
            spec.into(),
            serde_json::json!({ "url": url, "integrity": sri, "bytes": emitted.len() }),
        );
        files.insert(path.into(), emitted.into_bytes());
    }

    let stream_js = emit_module_js(EXACT_STREAM_MJS);
    let stream_sri = format!("sha256-{}", sha256_b64(stream_js.as_bytes()));
    files.insert("sdui/exact-stream.mjs".into(), stream_js.into_bytes());

    let mut map_root = serde_json::Map::new();
    map_root.insert("imports".into(), serde_json::Value::Object(imports_obj));
    map_root.insert("integrity".into(), serde_json::Value::Object(integrity_obj));
    let import_map_json =
        crate::sanitize::escape_inline_script(&serde_json::Value::Object(map_root).to_string());
    let import_map_hash = sha256_b64(import_map_json.as_bytes());

    let mut head_inject = String::from("<script type=\"importmap\">");
    head_inject.push_str(&import_map_json);
    head_inject.push_str(
        "</script><script type=\"module\" async src=\"/sdui/exact-stream.mjs\" integrity=\"",
    );
    head_inject.push_str(&stream_sri);
    head_inject.push_str("\"></script>");

    let mut policies = serde_json::Map::new();
    for doc_file in document_files {
        let Some(raw) = files.get_mut(doc_file) else {
            continue;
        };
        let Ok(raw_html) = std::str::from_utf8(raw) else {
            continue;
        };
        let html = rewrite_dynamic_styles_to_cssom(&hoist_inline_styles(raw_html));
        let Some(head_close) = html.find("</head>") else {
            continue;
        };
        let mut updated = String::with_capacity(html.len() + head_inject.len());
        updated.push_str(&html[..head_close]);
        updated.push_str(&head_inject);
        updated.push_str(&html[head_close..]);

        let style_hashes: Vec<String> = extract_inline_blocks(&updated, "style", |_| true)
            .into_iter()
            .map(|s| sha256_b64(s.as_bytes()))
            .collect();
        let mut script_hashes = vec![import_map_hash.clone()];
        for body in extract_inline_blocks(&updated, "script", |attrs| {
            !attrs.contains("src=") && !attrs.contains("type=\"application/json\"")
        }) {
            let h = sha256_b64(body.as_bytes());
            if !script_hashes.contains(&h) {
                script_hashes.push(h);
            }
        }
        let script_refs: Vec<&str> = script_hashes.iter().map(String::as_str).collect();
        let style_refs: Vec<&str> = style_hashes.iter().map(String::as_str).collect();
        let csp = build_document_csp_v2(&DocumentCspPolicy {
            inline_script_digests: &script_refs,
            inline_style_digests: &style_refs,
            frame_origins: &[],
            allow_self_scripts: true,
            caps: ChunkCapabilities::default(),
        })
        .map_err(|e| format!("SDUI CSP policy error on {doc_file}: {e:?}"))?;
        policies.insert(doc_file.clone(), serde_json::Value::String(csp));
        *raw = updated.into_bytes();
    }

    let manifest = serde_json::json!({
        "streamScript": { "url": "/sdui/exact-stream.mjs", "integrity": stream_sri },
        "modules": module_meta,
        "policies": policies,
    });
    files.insert(
        "sdui-csp.json".into(),
        serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
    );
    Ok(())
}
