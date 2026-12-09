//! A launch row resolved at a launch URL (LLP 1162.000 D3): the request `Open` makes there,
//! or nothing. The URL is matched as `open` matches it (`exact_location::canonical`, then the
//! router's launch, which opens `/` for a location it refuses), its entry's query is read as
//! `searchParam` reads it, and the template is filled as the runner fills a declared request's.
//! Every function is `#[inline]`, so a product that resolves no row compiles none of it.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::Request;
use exact_plan::launch_set::{Launch, LaunchRow, LaunchSet};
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

/// The request `row` makes when `plan` opens `url`, or `None` when `Open` there would not.
#[inline]
pub fn resolve(plan: &Plan, row: &LaunchRow, url: &str) -> Option<Request> {
    let (entry, params) = top(plan, url)?;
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
    let (target, method, headers) = (
        row.resource.clone(),
        row.method.clone(),
        row.headers.clone(),
    );
    let (body, forced) = (Vec::new(), false);
    Some(Request {
        capability: (),
        target,
        method,
        url: out,
        headers,
        body,
        forced,
    })
}

/// The top route entry and its parameter record when `plan` opens `url`; a plan with no
/// router has neither, and no term reads them.
#[inline]
fn top(plan: &Plan, url: &str) -> Option<(Option<Entry>, Vec<String>)> {
    if plan.router.is_none() {
        return (url == "/").then(|| (None, Vec::new()));
    }
    let declared: Vec<_> = (plan.routes.iter())
        .map(|r| exact_location::Declared {
            name: plan.str(r.name),
            pattern: plan.str(r.pattern),
            parent: r.parent.map(|p| p.0 as usize),
            tab: r.tab,
            notfound: r.notfound,
        })
        .collect();
    let routes = declared.iter().zip(&plan.routes).map(|(d, r)| Route {
        name: d.name.into(),
        pattern: d.pattern.into(),
        parent: d.parent,
        tab: r.tab,
        notfound: d.notfound,
        allowed_values: plan.route_static_pages(r),
    });
    let table = Table {
        routes: routes.collect(),
    };
    let names = table.param_names();
    let queries: Vec<_> = plan.query_params.iter().map(|q| plan.str(q.name)).collect();
    let location = exact_location::canonical(&declared, &names, &queries, Some(url)).ok()?;
    let router = match Router::launch(&table, &location) {
        (router, None) => router,
        (_, Some(_)) => Router::launch(&table, "/").0,
    };
    let entry = exact_route::top(&router)?;
    let params = names
        .iter()
        .map(|n| entry.params.get(n).cloned().unwrap_or_default());
    Some((Some(entry.clone()), params.collect()))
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_derives_unconditional_get_from_encoded_plan() {
        let source = r#"
shape Item
  id: string

source fetchItems() as shape Item[]
  url "http://127.0.0.1:8787/items"

component App
  resource items = fetchItems() as shape Item[] else empty()
  view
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
}
