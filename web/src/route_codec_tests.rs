use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedUrl {
    route: String,
    params: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    url: String,
    fragment: String,
    redirected: bool,
    status: Option<u16>,
}

fn eval_guard(
    expr: &GuardExpr,
    params: &BTreeMap<String, String>,
    query: &BTreeMap<String, String>,
) -> bool {
    match expr {
        GuardExpr::ParamEq { name, value } => params.get(name).is_some_and(|v| v == value),
        GuardExpr::ParamNe { name, value } => params.get(name).is_none_or(|v| v != value),
        GuardExpr::QueryEq { name, value } => query.get(name).is_some_and(|v| v == value),
        GuardExpr::QueryNe { name, value } => query.get(name).is_none_or(|v| v != value),
        GuardExpr::QueryPresent { name } => query.contains_key(name),
        GuardExpr::Not(inner) => !eval_guard(inner, params, query),
        GuardExpr::And(items) => items.iter().all(|e| eval_guard(e, params, query)),
        GuardExpr::Or(items) => items.iter().any(|e| eval_guard(e, params, query)),
    }
}

fn validate_param(ty: &ParamType, name: &str, value: &str) -> Result<(), String> {
    match ty {
        ParamType::Text => Ok(()),
        ParamType::SafeUint => {
            if !is_canonical_uint(value) {
                return Err(format!("Type: {name}"));
            }
            let n: u64 = value.parse().map_err(|_| format!("Type: {name}"))?;
            if n > exact_location::SAFE_INT_MAX {
                return Err(format!("Type: {name}"));
            }
            Ok(())
        }
        ParamType::SafeInt => {
            let digits = value.strip_prefix('-').unwrap_or(value);
            if (value.starts_with('-') && digits == "0") || !is_canonical_uint(digits) {
                return Err(format!("Type: {name}"));
            }
            let n: i64 = value.parse().map_err(|_| format!("Type: {name}"))?;
            if !(exact_location::SAFE_INT_MIN..=exact_location::SAFE_INT_MAX as i64).contains(&n) {
                return Err(format!("Type: {name}"));
            }
            Ok(())
        }
        ParamType::Bool => {
            if matches!(value, "true" | "false") {
                Ok(())
            } else {
                Err(format!("Type: {name}"))
            }
        }
        ParamType::Enum(variants) => {
            if variants.iter().any(|v| v == value) {
                Ok(())
            } else {
                Err(format!("Type: {name}"))
            }
        }
    }
}

fn is_canonical_uint(s: &str) -> bool {
    s == "0" || (!s.is_empty() && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()))
}

fn strict_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if !(0x21..=0x7e).contains(&b) {
            return Err("Syntax: raw URL byte".into());
        }
        if b == b'%' {
            if i + 2 >= bytes.len() {
                return Err("Escape: percent escape".into());
            }
            let hi = (bytes[i + 1] as char)
                .to_digit(16)
                .ok_or_else(|| "Escape: percent escape".to_string())?;
            let lo = (bytes[i + 2] as char)
                .to_digit(16)
                .ok_or_else(|| "Escape: percent escape".to_string())?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "Utf8: escaped bytes".into())
}

fn rfc3986_encode(text: &str) -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 15) as usize] as char);
        }
    }
    out
}

fn resolve_spec(spec: &CodecSpec, raw: &str, external: bool) -> Result<ResolvedUrl, String> {
    let (base, fragment) = match raw.split_once('#') {
        Some((b, f)) => (b, exact_location::url::encode_fragment(f)),
        None => (raw, String::new()),
    };
    let (path, query) = match base.split_once('?') {
        Some((p, q)) => (p, q),
        None => (base, ""),
    };
    if !path.starts_with('/') || path.starts_with("//") || path.contains(['?', '#', '\\']) {
        return Err("Syntax: path".into());
    }
    let segments: Vec<String> = if path == "/" {
        Vec::new()
    } else {
        path[1..]
            .split('/')
            .map(strict_decode)
            .collect::<Result<_, _>>()?
    };

    let (segments, mut redirected, mut status) = if let Some((rule, bound)) =
        spec.redirects.iter().find_map(|rule| {
            let parts = split_parts(&rule.from_pattern, false);
            if parts.len() != segments.len() {
                return None;
            }
            let mut bound = BTreeMap::new();
            for (pat, seg) in parts.iter().zip(&segments) {
                if let Some(name) = pat.strip_prefix(':') {
                    if seg.is_empty() || seg == "." || seg == ".." || seg.contains(['/', '\\']) {
                        return None;
                    }
                    bound.insert(name.to_owned(), seg.clone());
                } else if *pat != seg {
                    return None;
                }
            }
            Some((rule, bound))
        }) {
        let target = spec
            .routes
            .iter()
            .find(|r| !r.notfound && r.name == rule.to_route)
            .ok_or_else(|| format!("UnknownRoute: {}", rule.to_route))?;
        let next_segments = split_parts(&target.pattern, false)
            .into_iter()
            .map(|part| {
                if let Some(dst) = part.strip_prefix(':') {
                    let src = rule
                        .param_map
                        .iter()
                        .find(|(d, _)| d == dst)
                        .map(|(_, s)| s.as_str())
                        .ok_or_else(|| format!("Missing: {dst}"))?;
                    bound
                        .get(src)
                        .cloned()
                        .ok_or_else(|| format!("Missing: {src}"))
                } else {
                    Ok(part.to_owned())
                }
            })
            .collect::<Result<Vec<_>, String>>()?;
        (next_segments, true, Some(rule.status))
    } else {
        (segments, false, None)
    };

    let resolved = resolve_matched(
        spec, &segments, query, &fragment, external, redirected, status,
    )?;
    if let Some(guard) = spec.guards.iter().find(|g| g.route == resolved.route) {
        if !eval_guard(&guard.allow, &resolved.params, &resolved.query) {
            redirected = true;
            status = Some(guard.status);
            let target_url = if guard.redirect_to.contains('#') || fragment.is_empty() {
                guard.redirect_to.clone()
            } else {
                format!("{}#{fragment}", guard.redirect_to)
            };
            let (t_base, t_frag) = match target_url.split_once('#') {
                Some((b, f)) => (b, exact_location::url::encode_fragment(f)),
                None => (target_url.as_str(), String::new()),
            };
            let (t_path, t_query) = match t_base.split_once('?') {
                Some((p, q)) => (p, q),
                None => (t_base, ""),
            };
            let t_segs: Vec<String> = if t_path == "/" {
                Vec::new()
            } else {
                t_path[1..]
                    .split('/')
                    .map(strict_decode)
                    .collect::<Result<_, _>>()?
            };
            return resolve_matched(
                spec, &t_segs, t_query, &t_frag, external, redirected, status,
            );
        }
    }
    Ok(resolved)
}

fn resolve_matched(
    spec: &CodecSpec,
    segments: &[String],
    query: &str,
    fragment: &str,
    external: bool,
    redirected: bool,
    status: Option<u16>,
) -> Result<ResolvedUrl, String> {
    let all_queries = spec.all_query_names();
    let mut values = BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (name_raw, val_raw) = match pair.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (pair, None),
        };
        let key = match strict_decode(name_raw) {
            Ok(k) => k,
            Err(_) if external => continue,
            Err(e) => return Err(e),
        };
        if external && !key.starts_with('_') && !all_queries.iter().any(|q| q == &key) {
            continue;
        }
        let Some(val_raw) = val_raw else {
            return Err(format!("Syntax: {pair}"));
        };
        let value = strict_decode(val_raw)?;
        if values.contains_key(&key) {
            return Err(format!("Duplicate: {key}"));
        }
        values.insert(key, value);
    }
    let original_values = values.clone();
    if let Some(ctx) = values.remove("_context") {
        let child = resolve_spec(spec, &ctx, false)?;
        return Err(format!("Placement: {}", child.route));
    }
    let outlet_keys: Vec<String> = values
        .keys()
        .filter(|k| k.starts_with("_outlet."))
        .cloned()
        .collect();
    for key in outlet_keys {
        let val = values.remove(&key).unwrap();
        let name = &key[8..];
        if name.is_empty()
            || !name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        {
            return Err(format!("Syntax: {key}"));
        }
        resolve_spec(spec, &val, false)?;
        return Err(format!("Placement: {name}"));
    }

    let matched = spec.routes.iter().find(|r| {
        if r.notfound {
            return false;
        }
        let parts = split_parts(&r.pattern, false);
        parts.len() == segments.len()
            && parts.iter().zip(segments).all(|(p, s)| {
                if p.starts_with(':') {
                    !s.is_empty()
                } else {
                    *p == s
                }
            })
    });
    let (row, unmatched) = match matched {
        Some(r) => (r, false),
        None => match spec.routes.iter().find(|r| r.notfound) {
            Some(nf) => (nf, true),
            None => return Err("UnknownRoute".into()),
        },
    };
    if unmatched {
        values = original_values;
    }
    let mut params = BTreeMap::new();
    for name in spec.param_names() {
        params.insert(name, String::new());
    }
    let parts = split_parts(&row.pattern, row.notfound);
    let mut path_param_names = BTreeSet::new();
    for (i, part) in parts.iter().enumerate() {
        if let Some(name) = part.strip_prefix(':') {
            if values.contains_key(name) {
                return Err(format!("Duplicate: {name}"));
            }
            let val = segments[i].clone();
            if val.is_empty() || val == "." || val == ".." || val.contains(['/', '\\']) {
                return Err(format!("Type: {name}"));
            }
            if let Some(p) = row.path_params.iter().find(|p| p.name == name) {
                validate_param(&p.ty, name, &val)?;
            }
            path_param_names.insert(name.to_owned());
            params.insert(name.to_owned(), val.clone());
            values.insert(name.to_owned(), val);
        }
    }
    let allowed_queries: Vec<&str> = if spec.has_route_scoped_queries() {
        row.query_params
            .iter()
            .map(|q| q.name.as_str())
            .chain(spec.shared_queries.iter().map(String::as_str))
            .collect()
    } else {
        spec.shared_queries.iter().map(String::as_str).collect()
    };
    let mut out_query = BTreeMap::new();
    for (name, value) in &values {
        if path_param_names.contains(name) {
            continue;
        }
        if !allowed_queries.contains(&name.as_str()) {
            if external {
                continue;
            }
            return Err(format!("UnknownParameter: {name}"));
        }
        if let Some(q) = row.query_params.iter().find(|q| q.name == *name) {
            validate_param(&q.ty, name, value)?;
        }
        out_query.insert(name.clone(), value.clone());
    }
    for q in &row.query_params {
        if q.required && !out_query.contains_key(&q.name) {
            return Err(format!("Missing: {}", q.name));
        }
    }
    let path_out = if unmatched {
        let joined = segments
            .iter()
            .map(|s| rfc3986_encode(s))
            .collect::<Vec<_>>()
            .join("/");
        exact_location::url::canonical(&format!("/{joined}"))
    } else {
        let mut segs = Vec::with_capacity(parts.len());
        for part in &parts {
            if let Some(name) = part.strip_prefix(':') {
                segs.push(rfc3986_encode(&params[name]));
            } else {
                segs.push(exact_location::url::canonical(&format!("/{part}"))[1..].to_owned());
            }
        }
        format!("/{}", segs.join("/"))
    };
    let suffix = out_query
        .iter()
        .map(|(k, v)| format!("{}={}", rfc3986_encode(k), rfc3986_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let url = if suffix.is_empty() {
        path_out
    } else {
        format!("{path_out}?{suffix}")
    };
    Ok(ResolvedUrl {
        route: row.name.clone(),
        params,
        query: out_query,
        url,
        fragment: fragment.to_owned(),
        redirected,
        status,
    })
}

fn rich_codec_spec() -> CodecSpec {
    CodecSpec {
        routes: vec![
            RouteSpec {
                name: "home".into(),
                pattern: "/".into(),
                parent: None,
                notfound: false,
                path_params: vec![],
                query_params: vec![ParamSpec {
                    name: "tab".into(),
                    ty: ParamType::Enum(vec!["all".into(), "open".into(), "closed".into()]),
                    required: false,
                }],
            },
            RouteSpec {
                name: "item".into(),
                pattern: "/items/:id/:offset".into(),
                parent: Some(0),
                notfound: false,
                path_params: vec![
                    ParamSpec {
                        name: "id".into(),
                        ty: ParamType::SafeUint,
                        required: true,
                    },
                    ParamSpec {
                        name: "offset".into(),
                        ty: ParamType::SafeInt,
                        required: true,
                    },
                ],
                query_params: vec![
                    ParamSpec {
                        name: "preview".into(),
                        ty: ParamType::Bool,
                        required: false,
                    },
                    ParamSpec {
                        name: "mode".into(),
                        ty: ParamType::Enum(vec!["read".into(), "edit".into()]),
                        required: false,
                    },
                ],
            },
            RouteSpec {
                name: "admin".into(),
                pattern: "/admin/:section".into(),
                parent: Some(0),
                notfound: false,
                path_params: vec![ParamSpec {
                    name: "section".into(),
                    ty: ParamType::Text,
                    required: true,
                }],
                query_params: vec![ParamSpec {
                    name: "role".into(),
                    ty: ParamType::Enum(vec!["guest".into(), "staff".into()]),
                    required: false,
                }],
            },
            RouteSpec {
                name: "login".into(),
                pattern: "/login".into(),
                parent: Some(0),
                notfound: false,
                path_params: vec![],
                query_params: vec![],
            },
        ],
        shared_queries: vec![],
        redirects: vec![StaticRedirect {
            from_pattern: "/legacy/:oldId".into(),
            to_route: "item".into(),
            param_map: vec![
                ("id".into(), "oldId".into()),
                ("offset".into(), "oldId".into()),
            ],
            status: 308,
        }],
        guards: vec![SyncGuard {
            route: "admin".into(),
            allow: GuardExpr::And(vec![
                GuardExpr::QueryPresent {
                    name: "role".into(),
                },
                GuardExpr::QueryEq {
                    name: "role".into(),
                    value: "staff".into(),
                },
                GuardExpr::ParamNe {
                    name: "section".into(),
                    value: "locked".into(),
                },
            ]),
            redirect_to: "/login".into(),
            status: 302,
        }],
    }
}

fn eval_js_codec(codec_js: &str, cases: &[(&str, bool)]) -> Vec<serde_json::Value> {
    let script = format!(
        r#"{codec_js}
const cases = {cases_json};
const out = cases.map(([raw, ext]) => {{
  try {{
    const d = routeURL(raw, ext);
    return {{ ok: true, route: d.row.name, url: d.url, fragment: d.fragment, redirected: !!d.redirected, status: d.status ?? null, params: d.params }};
  }} catch (e) {{
    return {{ ok: false, reason: e.reason, detail: e.detail }};
  }}
}});
console.log(JSON.stringify(out));
"#,
        cases_json = serde_json::to_string(cases).unwrap(),
    );
    let output = std::process::Command::new("bun")
        .args(["-e", &script])
        .output()
        .expect("run bun compiled route codec check");
    assert!(
        output.status.success(),
        "bun failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("json output from bun")
}

#[test]
fn compiled_codec_matches_rust_for_fragments_typed_params_scoped_queries_redirects_and_guards() {
    let spec = rich_codec_spec();
    assert!(spec.has_typed_params());
    assert!(spec.has_route_scoped_queries());
    let js = emit_codec(&spec);

    let cases: Vec<(&str, bool)> = vec![
        ("/#top", false),
        ("/# a\tb\nc \"<>`café ", false),
        ("/items/42/-7?preview=true&mode=edit#sec-1", false),
        ("/items/0/0", false),
        ("/items/9007199254740991/-9007199254740991", false),
        ("/items/9007199254740992/0", false),
        ("/items/42/-0", false),
        ("/items/01/0", false),
        ("/items/42/1?preview=yes", false),
        ("/items/42/1?mode=invalid", false),
        ("/?tab=open", false),
        ("/?tab=bad", false),
        ("/items/1/2?tab=open", false),
        ("/items/1/2?tab=open", true),
        ("/legacy/99?mode=read#jump", false),
        ("/legacy/notanumber", false),
        ("/admin/users?role=staff#row-1", false),
        ("/admin/users?role=guest#row-1", false),
        ("/admin/users#row-1", false),
        ("/admin/locked?role=staff#row-1", false),
    ];

    let js_results = eval_js_codec(&js, &cases);
    for ((raw, ext), js_res) in cases.iter().zip(&js_results) {
        let rust_res = resolve_spec(&spec, raw, *ext);
        match rust_res {
            Ok(expected) => {
                assert_eq!(js_res["ok"], json!(true), "raw={raw} ext={ext}: {js_res}");
                assert_eq!(js_res["route"], json!(expected.route), "raw={raw}");
                assert_eq!(js_res["url"], json!(expected.url), "raw={raw}");
                assert_eq!(js_res["fragment"], json!(expected.fragment), "raw={raw}");
                assert_eq!(
                    js_res["redirected"],
                    json!(expected.redirected),
                    "raw={raw}"
                );
                assert_eq!(js_res["status"], json!(expected.status), "raw={raw}");
            }
            Err(why) => {
                assert_eq!(
                    js_res["ok"],
                    json!(false),
                    "raw={raw} ext={ext} expected Rust Err({why}), got JS {js_res}"
                );
                let expected_reason = why.split(':').next().unwrap();
                assert_eq!(js_res["reason"], json!(expected_reason), "raw={raw}");
            }
        }
    }
}

#[test]
fn seeded_compiled_route_codec_refuses_type_and_guard_drift() {
    let spec = rich_codec_spec();
    let js = emit_codec(&spec);
    let bad_uint = js.replace("||Number(v)>9007199254740991", "");
    assert_ne!(bad_uint, js);
    let out = eval_js_codec(&bad_uint, &[("/items/9007199254740992/0", false)]);
    assert_eq!(out[0]["ok"], json!(true));
    assert!(resolve_spec(&spec, "/items/9007199254740992/0", false).is_err());

    let bad_guard = js.replace("if(g&&!g[0](", "if(g&&g[0](");
    assert_ne!(bad_guard, js);
    let out = eval_js_codec(&bad_guard, &[("/admin/users?role=guest", false)]);
    assert_eq!(out[0]["route"], json!("admin"));
    assert_eq!(
        resolve_spec(&spec, "/admin/users?role=guest", false)
            .unwrap()
            .route,
        "login"
    );
}

#[test]
fn guard_expr_covers_param_eq_query_ne_not_and_or() {
    let expr = GuardExpr::Or(vec![
        GuardExpr::ParamEq {
            name: "section".into(),
            value: "public".into(),
        },
        GuardExpr::Not(Box::new(GuardExpr::QueryNe {
            name: "role".into(),
            value: "staff".into(),
        })),
    ]);
    let mut p = BTreeMap::new();
    let mut q = BTreeMap::new();
    p.insert("section".into(), "private".into());
    q.insert("role".into(), "guest".into());
    assert!(!eval_guard(&expr, &p, &q));
    p.insert("section".into(), "public".into());
    assert!(eval_guard(&expr, &p, &q));
    p.insert("section".into(), "private".into());
    q.insert("role".into(), "staff".into());
    assert!(eval_guard(&expr, &p, &q));
    assert!(expr.emit_js().contains("||"));
}
