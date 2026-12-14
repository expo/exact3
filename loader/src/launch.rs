//! A launch row resolved at a launch URL (LLP 1162.000 D3, LLP 1240.002 D1–D2): the request
//! `Open` makes there, or nothing. Respects route-guard Hold suppression (`LLP 1212.001` D2),
//! encodes verified query-only GraphQL `POST` JSON bodies byte-identically to `engine/core-fetch`,
//! and keeps every function `#[inline]` so products with no launch rows compile none of it.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::Request;
use alloc::collections::{BTreeMap, BTreeSet};
use exact_plan::launch_set::{Launch, LaunchBody, LaunchRow, LaunchSet};
use exact_plan::{Plan, Value};
use exact_route::{Entry, Route, Router, Table};

/// Resolved launch-set requests for `url`, derived from an encoded plan.
#[inline]
pub fn requests(plan_bytes: &[u8], url: &str) -> Vec<Request> {
    let Ok(plan) = Plan::decode(plan_bytes) else {
        return Vec::new();
    };
    let path = url
        .find("://")
        .map(|i| {
            let rest = &url[i + 3..];
            rest.find('/').map(|j| &rest[j..]).unwrap_or("/")
        })
        .unwrap_or(url);
    let set: LaunchSet<String> = LaunchSet::derive(&plan);
    set.rows
        .iter()
        .filter_map(|row| resolve(&plan, row, path))
        .collect()
}

/// Whether `row` is safe to fire before the launch URL is known (`LLP 1240.002` D1/D3):
/// unconditional literal gate, all args literal, and never suppressed by any route guard.
#[inline]
pub fn guard_safe_pre_url(plan: &Plan, row: &LaunchRow) -> bool {
    if row.gate != Launch::Literal(Value::Bool(true)) {
        return false;
    }
    if !row.args.iter().all(|(_, a)| is_pure_literal(a)) {
        return false;
    }
    if plan.route_guards.is_empty() {
        return true;
    }
    let Some(res_idx) = plan
        .resources
        .iter()
        .position(|r| plan.str(r.name) == row.resource)
    else {
        return false;
    };
    // Must be admitted by R(guard) on EVERY guarded route in the plan.
    let mut by_route: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for g in &plan.route_guards {
        let entry = by_route.entry(g.route.0 as usize).or_default();
        for r in plan.route_guard_resources(g) {
            entry.insert(r as usize);
        }
    }
    by_route.values().all(|allowed| allowed.contains(&res_idx))
}

#[inline]
fn is_pure_literal(t: &Launch) -> bool {
    match t {
        Launch::Literal(_) => true,
        Launch::Record(fields) => fields.iter().all(|(_, v)| is_pure_literal(v)),
        Launch::OptSome(inner) => is_pure_literal(inner),
        _ => false,
    }
}

/// The request `row` makes when `plan` opens `url`, or `None` when `Open` there would not.
#[inline]
pub fn resolve(plan: &Plan, row: &LaunchRow, url: &str) -> Option<Request> {
    let (entry, params, route_idx) = top(plan, url)?;
    if let Some(route) = route_idx {
        if !admitted_by_route_guards(plan, route, &row.resource) {
            return None;
        }
    }
    let value = |t| eval(t, entry.as_ref(), &params);
    if value(&row.gate)? != Value::Bool(true) {
        return None;
    }
    let (mut out, mut rest) = (String::new(), row.url.as_str());
    while let Some(open) = rest.find('{') {
        let close = open + rest[open..].find('}')?;
        let (_, arg) = row.args.iter().find(|(n, _)| *n == rest[open + 1..close])?;
        out.push_str(&rest[..open]);
        let mut text = String::new();
        match value(arg)? {
            Value::Number(n) => exact_num::push_js(n, &mut text),
            Value::Bool(b) => text.push_str(if b { "true" } else { "false" }),
            v => text.push_str(v.as_str()?),
        }
        // RFC 6570 simple expansion: every byte but the unreserved, as `%XX`.
        for b in text.bytes() {
            match b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                true => out.push(char::from(b)),
                false => out.push_str(&format!("%{b:02X}")),
            }
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    let body = match &row.body {
        LaunchBody::Empty => Vec::new(),
        LaunchBody::Json => {
            let mut vars = BTreeMap::new();
            for (name, term) in &row.args {
                vars.insert(name.as_str(), eval_json(term, entry.as_ref(), &params)?);
            }
            let mut buf = String::new();
            write_json_object(&vars, &mut buf);
            buf.into_bytes()
        }
        LaunchBody::Graphql(doc) => {
            let mut vars = BTreeMap::new();
            for (name, term) in &row.args {
                vars.insert(name.as_str(), eval_json(term, entry.as_ref(), &params)?);
            }
            let mut buf = String::new();
            buf.push_str("{\"query\":");
            write_json_string(doc, &mut buf);
            buf.push_str(",\"variables\":");
            write_json_object(&vars, &mut buf);
            buf.push('}');
            buf.into_bytes()
        }
    };
    let (target, method, headers) = (
        row.resource.clone(),
        row.method.clone(),
        row.headers.clone(),
    );
    let cacheable = (method == "GET" && body.is_empty())
        || (method == "POST" && matches!(row.body, LaunchBody::Graphql(_)));
    Some(Request {
        capability: (),
        target,
        method,
        url: out,
        headers,
        body,
        forced: false,
        cacheable,
    })
}

/// Route-guard Hold suppression matching `CoreEngine::open` and `web/src/route_requests.rs:76-97`.
#[inline]
fn admitted_by_route_guards(plan: &Plan, route: usize, resource: &str) -> bool {
    if plan.route_guards.is_empty() {
        return true;
    }
    // Check matched route and any ancestor route carrying a guard.
    let mut guarded = false;
    let mut allowed = BTreeSet::new();
    let mut cursor = Some(route);
    while let Some(r_idx) = cursor {
        for g in plan
            .route_guards
            .iter()
            .filter(|g| g.route.0 as usize == r_idx)
        {
            guarded = true;
            for r in plan.route_guard_resources(g) {
                allowed.insert(r as usize);
            }
        }
        cursor = plan
            .routes
            .get(r_idx)
            .and_then(|r| r.parent.map(|p| p.0 as usize));
    }
    if !guarded {
        return true;
    }
    let Some(res_idx) = plan
        .resources
        .iter()
        .position(|r| plan.str(r.name) == resource)
    else {
        return false;
    };
    allowed.contains(&res_idx)
}

/// The top route entry, its parameter record, and its matched route index when `plan` opens `url`.
#[inline]
fn top(plan: &Plan, url: &str) -> Option<(Option<Entry>, Vec<String>, Option<usize>)> {
    if plan.router.is_none() {
        return (url == "/").then(|| (None, Vec::new(), None));
    }
    let table = Table {
        routes: plan
            .routes
            .iter()
            .map(|r| Route {
                name: plan.str(r.name).into(),
                pattern: plan.str(r.pattern).into(),
                parent: r.parent.map(|p| p.0 as usize),
                tab: r.tab,
                notfound: r.notfound,
                allowed_values: plan.route_static_pages(r),
            })
            .collect(),
    };
    let declared: Vec<_> = table
        .routes
        .iter()
        .map(|r| exact_location::Declared {
            name: &r.name,
            pattern: &r.pattern,
            parent: r.parent,
            tab: r.tab,
            notfound: r.notfound,
            pages: r
                .allowed_values
                .clone()
                .map(exact_location::StaticPages::new),
        })
        .collect();
    let names = table.param_names();
    let queries: Vec<_> = plan.query_params.iter().map(|q| plan.str(q.name)).collect();
    let location = exact_location::canonical(&declared, &names, &queries, Some(url)).ok()?;
    let router = match Router::launch(&table, &location) {
        (router, None) => router,
        (_, Some(_)) => Router::launch(&table, "/").0,
    };
    let entry = exact_route::top(&router)?;
    let route_idx = plan
        .routes
        .iter()
        .position(|r| !r.notfound && plan.str(r.name) == entry.name);
    let params = names
        .iter()
        .map(|n| entry.params.get(n).cloned().unwrap_or_default());
    Some((Some(entry.clone()), params.collect(), route_idx))
}

/// What `t` is at the top entry `entry` with the parameter record `params`.
#[inline]
fn eval(t: &Launch, entry: Option<&Entry>, params: &[String]) -> Option<Value> {
    let bool = |t| match eval(t, entry, params)? {
        Value::Bool(b) => Some(b),
        _ => None,
    };
    Some(match t {
        Launch::Literal(v) => v.clone(),
        Launch::RouteName => Value::str(&entry?.name),
        Launch::Param(k) => Value::str(params.get(usize::from(*k))?),
        Launch::Query(q) => Value::str(&exact_route::search_param(entry?, q)),
        Launch::Eq(a, b) => Value::Bool(eval(a, entry, params)? == eval(b, entry, params)?),
        Launch::Not(a) => Value::Bool(!bool(a)?),
        Launch::If(c, a, b) => eval(if bool(c)? { a } else { b }, entry, params)?,
        Launch::Record(fields) => {
            let mut vals = Vec::with_capacity(fields.len());
            for (_, v) in fields {
                vals.push(eval(v, entry, params)?);
            }
            Value::record(vals)
        }
        Launch::OptSome(inner) => Value::some(eval(inner, entry, params)?),
    })
}

enum JsonVal {
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    Object(BTreeMap<String, JsonVal>),
}

#[inline]
fn eval_json(t: &Launch, entry: Option<&Entry>, params: &[String]) -> Option<JsonVal> {
    match t {
        Launch::Record(fields) => {
            let mut obj = BTreeMap::new();
            for (name, val) in fields {
                obj.insert(name.clone(), eval_json(val, entry, params)?);
            }
            Some(JsonVal::Object(obj))
        }
        Launch::OptSome(inner) => eval_json(inner, entry, params),
        Launch::If(c, a, b) => match eval(c, entry, params)? {
            Value::Bool(true) => eval_json(a, entry, params),
            Value::Bool(false) => eval_json(b, entry, params),
            _ => None,
        },
        _ => value_to_json(eval(t, entry, params)?),
    }
}

#[inline]
fn value_to_json(v: Value) -> Option<JsonVal> {
    match v {
        Value::Option(None) => Some(JsonVal::Null),
        Value::Option(Some(inner)) => value_to_json((*inner).clone()),
        Value::Bool(b) => Some(JsonVal::Bool(b)),
        Value::Number(n) if n.is_finite() => Some(JsonVal::Number(n)),
        other => other.as_str().map(|s| JsonVal::Str(s.into())),
    }
}

#[inline]
fn write_json_val(v: &JsonVal, out: &mut String) {
    match v {
        JsonVal::Null => out.push_str("null"),
        JsonVal::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JsonVal::Number(n) => exact_num::push_js(*n, out),
        JsonVal::Str(s) => write_json_string(s, out),
        JsonVal::Object(map) => {
            out.push('{');
            for (i, (k, val)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json_string(k, out);
                out.push(':');
                write_json_val(val, out);
            }
            out.push('}');
        }
    }
}

#[inline]
fn write_json_object(map: &BTreeMap<&str, JsonVal>, out: &mut String) {
    out.push('{');
    for (i, (k, val)) in map.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_json_string(k, out);
        out.push(':');
        write_json_val(val, out);
    }
    out.push('}');
}

#[inline]
fn write_json_string(s: &str, out: &mut String) {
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
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_derives_unconditional_get_from_encoded_plan() {
        let source = r#"
type Item = { id: string }

source fetchItems() -> Item[]:
  url "http://127.0.0.1:8787/items"

component App:
  resource items = fetchItems() as shape Item[] else empty()
  view:
    text "ok"
"#;
        let plan = contract::compile(source).expect("compile contract");
        let encoded = plan.encode();
        let reqs = requests(&encoded, "exact3:///");
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].method, "GET");
        assert_eq!(reqs[0].url, "http://127.0.0.1:8787/items");
        assert!(reqs[0]
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("accept") && v == "application/json"));
        assert!(requests(b"not a valid plan", "exact3:///").is_empty());
    }

    #[test]
    fn apps_shop_derives_readonly_graphql_home_post_matching_core_open() {
        use exact_core_engine::{CoreEngine, HostInputs};
        use exact_engine_api::{Engine, Measurement, Metrics, StyledPlatform, Viewport};
        struct Mono;
        impl StyledPlatform for Mono {
            fn measure(&self, r: &Measurement<'_>) -> Metrics {
                let len: usize = r.runs.iter().map(|run| run.text.chars().count()).sum();
                let size = r.runs.first().map_or(16., |run| run.style.font_size);
                Metrics {
                    width: len as f32 * size * 0.5,
                    height: size * 1.2,
                    baseline: size,
                }
            }
        }
        let shop =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/shop/app.contract");
        let plan = contract::compile_path(&shop).expect("compile apps/shop");
        let encoded = plan.encode();
        let reqs = requests(&encoded, "exact3:///");
        assert_eq!(
            reqs.len(),
            1,
            "apps/shop must derive shopApi.home launch row"
        );
        assert_eq!(reqs[0].target, "homeRaw");
        assert_eq!(reqs[0].method, "POST");
        assert_eq!(reqs[0].url, "https://shop.example/api");
        assert!(!reqs[0].body.is_empty());

        // Verify byte-for-byte parity with CoreEngine::open("/")!
        let mut engine = CoreEngine::new(
            plan,
            1,
            HostInputs {
                viewport: Viewport {
                    width: 390.,
                    height: 844.,
                    font: 16.,
                },
                platform: Box::new(Mono),
                column: exact_kernel_style::style::metrics::column(),
            },
        )
        .expect("boot shop");
        engine.open("/").expect("open shop /");
        let open_work = engine.take_work();
        assert_eq!(open_work.len(), 1);
        assert_eq!(reqs[0].target, open_work[0].target);
        assert_eq!(reqs[0].method, open_work[0].method);
        assert_eq!(reqs[0].url, open_work[0].url);
        assert_eq!(reqs[0].headers, open_work[0].headers);
        assert_eq!(
            String::from_utf8_lossy(&reqs[0].body),
            String::from_utf8_lossy(&open_work[0].body)
        );
    }

    #[test]
    fn graphql_mutation_and_multi_op_post_refused_in_launch_set() {
        assert!(exact_plan::launch_set::is_readonly_graphql_document(
            "query Home { items { id } }"
        ));
        assert!(exact_plan::launch_set::is_readonly_graphql_document(
            "# header comment\n{ items { id } }"
        ));
        assert!(!exact_plan::launch_set::is_readonly_graphql_document(
            "mutation DoWrite { write }"
        ));
        assert!(!exact_plan::launch_set::is_readonly_graphql_document(
            "query A { id } mutation B { write }"
        ));
        assert!(!exact_plan::launch_set::is_readonly_graphql_document(
            "subscription Live { tick }"
        ));
    }
}
