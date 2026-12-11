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

/// Find the closing `>` of an HTML tag starting at `s[0] == '<'`, respecting quoted attributes.
fn find_tag_end(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 1usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Unescape HTML character references inside an attribute value before emitting into raw-text `<style>`.
fn unescape_html_attr(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let ent = &after[..semi];
            let decoded = match ent {
                "quot" => Some('"'),
                "apos" | "#39" | "#x27" | "#X27" => Some('\''),
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Locate a top-level attribute `name="..."` in `tag_str`, skipping quoted values of other attributes.
/// Returns `(attr_start_including_leading_ws, value_start, value_end, quote_end_inclusive)`.
fn find_tag_attr(tag_str: &str, name: &str) -> Option<(usize, usize, usize, usize)> {
    let bytes = tag_str.as_bytes();
    let mut i = 1usize;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/'
    {
        i += 1;
    }
    while i < bytes.len() {
        let ws_start = i;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' || bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let attr_name = &tag_str[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                let val_start = i + 1;
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                if i < bytes.len() {
                    let val_end = i;
                    let q_end = i;
                    i += 1;
                    if attr_name.eq_ignore_ascii_case(name) {
                        return Some((ws_start, val_start, val_end, q_end));
                    }
                }
            } else {
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
            }
        }
    }
    None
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
            let Some(rel_end) = find_tag_end(rest) else {
                out.push_str(rest);
                break;
            };
            let tag_str = &html[i..=i + rel_end];
            if !tag_str.starts_with("</") && !tag_str.starts_with("<!") {
                if let Some((st_start, val_start, val_end, q_end)) = find_tag_attr(tag_str, "style")
                {
                    let decl = unescape_html_attr(tag_str[val_start..val_end].trim());
                    let cls_id = if let Some(&id) = rules.get(&decl) {
                        id
                    } else {
                        let id = ordered.len();
                        rules.insert(decl.clone(), id);
                        ordered.push(decl);
                        id
                    };
                    let cls = format!("x3s-{cls_id}");
                    let mut rewritten = String::with_capacity(tag_str.len());
                    rewritten.push_str(&tag_str[..st_start]);
                    rewritten.push_str(&tag_str[q_end + 1..]);
                    if let Some((_, c_val_start, _, _)) = find_tag_attr(&rewritten, "class") {
                        rewritten.insert_str(c_val_start, &format!("{cls} "));
                    } else {
                        let insert_at = if rewritten.ends_with("/>") {
                            rewritten.len() - 2
                        } else {
                            rewritten.len() - 1
                        };
                        rewritten.insert_str(insert_at, &format!(" class=\"{cls}\""));
                    }
                    out.push_str(&rewritten);
                    i += rel_end + 1;
                    continue;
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
/// documents and externalized region scripts so `name==="style"` writes via CSP3-exempt CSSOM
/// `node.style.setProperty(...)` instead of `setAttribute("style", ...)` (`LLP 1210.000` D5.2,
/// `P9`: 0 B on non-SDUI apps).
pub(crate) fn rewrite_dynamic_styles_to_cssom(source: &str) -> String {
    const CSSOM_BODY: &str = "if(name==='style'){const sv=String(value);const bad=/[\\\\;{}<>]|[\\x00-\\x1f\\x7f]|url\\(|image-set\\(|@import|expression\\(|javascript:|data:|\\/\\*/i;if(node._x3st!==sv){node._x3st=sv;for(let p=node.style.length-1;p>=0;p--)node.style.removeProperty(node.style[p]);for(const d of sv.split(';')){const c=d.indexOf(':');if(c>0){const k=d.slice(0,c).trim(),val=d.slice(c+1).trim();if(k&&val.length<=256&&!bad.test(k)&&!bad.test(val))node.style.setProperty(k,val);}}}}else ";
    const FRESH_NEEDLE: &str =
        "if(fresh||node.getAttribute(name)!==String(value))node.setAttribute(name,value);";
    const PLAIN_NEEDLE: &str =
        "if(node.getAttribute(name)!==String(value))node.setAttribute(name,value);";
    if source.contains(CSSOM_BODY) {
        return source.to_owned();
    }
    source
        .replace(FRESH_NEEDLE, &format!("{CSSOM_BODY}{FRESH_NEEDLE}"))
        .replace(PLAIN_NEEDLE, &format!("{CSSOM_BODY}{PLAIN_NEEDLE}"))
}

fn rehash_region(
    files: &mut BTreeMap<String, Vec<u8>>,
    path: String,
    old_src: &str,
    new_src: String,
) -> (String, String, String, String) {
    let old_sri = format!("sha256-{}", sha256_b64(old_src.as_bytes()));
    let new_path = format!(
        "regions/{}.js",
        crate::chunk_api::digest(new_src.as_bytes())
    );
    let new_sri = format!("sha256-{}", sha256_b64(new_src.as_bytes()));
    files.remove(&path);
    files.insert(new_path.clone(), new_src.into_bytes());
    (path, new_path, old_sri, new_sri)
}

fn rewrite_region_scripts_to_cssom(
    document_files: &BTreeSet<String>,
    files: &mut BTreeMap<String, Vec<u8>>,
) {
    let region_keys = |fs: &BTreeMap<String, Vec<u8>>| -> Vec<String> {
        fs.keys()
            .filter(|k| k.starts_with("regions/") && k.ends_with(".js"))
            .cloned()
            .collect()
    };
    let mut renames: Vec<(String, String, String, String)> = Vec::new();
    for path in region_keys(files) {
        let Some(src) = files
            .get(&path)
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(str::to_owned)
        else {
            continue;
        };
        let rewritten = rewrite_dynamic_styles_to_cssom(&src);
        if rewritten != src {
            renames.push(rehash_region(files, path, &src, rewritten));
        }
    }
    for _ in 0..4 {
        if renames.is_empty() {
            break;
        }
        let apply = |text: &str| {
            renames
                .iter()
                .fold(text.to_owned(), |acc, (op, np, os, ns)| {
                    acc.replace(op, np).replace(os, ns)
                })
        };
        let mut next = Vec::new();
        for path in region_keys(files) {
            let Some(src) = files
                .get(&path)
                .and_then(|b| std::str::from_utf8(b).ok())
                .map(str::to_owned)
            else {
                continue;
            };
            let updated = apply(&src);
            if updated != src {
                next.push(rehash_region(files, path, &src, updated));
            }
        }
        for doc in document_files {
            if let Some(raw) = files.get_mut(doc) {
                if let Ok(text) = std::str::from_utf8(raw) {
                    let updated = apply(text);
                    if updated != text {
                        *raw = updated.into_bytes();
                    }
                }
            }
        }
        renames = next;
    }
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
        let Some(gt) = find_tag_end(&rest[pos..]).map(|e| e - open_prefix.len()) else {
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

    rewrite_region_scripts_to_cssom(document_files, files);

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
