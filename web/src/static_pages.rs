//! Build-time static `pages="@static"` URL expansion, closed-domain address checks,
//! and `--previous` URL continuity verification (`LLP 1235` D2/D3).

use crate::diagnostic::{refusal, INPUT, STATIC, URL_CONTINUITY};
use crate::plan::Plan;
use exact_diag::Diagnostic;
use exact_plan::{RenderPolicy, RoutesRow};
use std::collections::BTreeSet;

/// Whether `root` is a valid fragment mount element id (`[A-Za-z_][A-Za-z0-9_-]*`).
pub(crate) fn valid_root(root: &str) -> bool {
    root.bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && root
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Format the `308` escaped-path redirect row for a literal route pattern.
pub(crate) fn literal_escape_redirect_row(pattern: &str, document: &str) -> serde_json::Value {
    let escaped = pattern
        .bytes()
        .map(|b| {
            if b == b'/' {
                "/".into()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect::<String>();
    serde_json::json!({"pattern": escaped, "document": document, "status": 308, "redirect": pattern})
}

/// Check `manifest.get("web_host")` capability (`exact-path` vs `patterns`).
pub(crate) fn parse_exact_paths(manifest: &serde_json::Value) -> Result<bool, Box<Diagnostic>> {
    match manifest.get("web_host") {
        None => Ok(false),
        Some(v) if v == "exact-path" => Ok(true),
        Some(v) if v == "patterns" => Ok(false),
        Some(_) => Err(refusal(
            INPUT,
            "Unknown web_host capability",
            "Set web_host to patterns or exact-path",
        )
        .into()),
    }
}

/// True when `plan` has only literal / `pages="@static"` routes plus root scalar
/// state (no resources, mutations, timers, or owned visit slots), so live routes
/// can use the scalar route session even when `routes` has multiple root rows (`LLP 1235` D3).
pub(crate) fn is_scalar_session(plan: &Plan) -> bool {
    plan.router.is_some()
        && has_static_pages(plan)
        && !plan.handlers.is_empty()
        && plan.resources.is_empty()
        && plan.mutations.is_empty()
        && plan.timers.is_empty()
        && !plan.slots.iter().any(|s| s.owner.is_some() || s.persist)
        && !crate::admission::clock::enabled(plan)
        && !crate::resource::slots(plan).is_empty()
}

/// On a mixed site with static `pages="@static"` routes and no client-side router writes,
/// compute the settled route-arm selection for a live document so static-only article
/// arms/Markdown stay out of interactive sibling bundles (`LLP 1235` D3/D4).
/// When an action writes the router slot (e.g. `nav = push(nav, url)`), keep all route arms
/// in the interactive bundle so client-side navigation to static routes never renders blank.
pub(crate) fn live_route_arms(
    plan: &Plan,
    runner: &exact_core_engine::DevStyleSnapshot,
    live_page: bool,
    development: bool,
) -> Option<std::collections::BTreeMap<u32, usize>> {
    let writes_router = plan
        .router
        .is_some_and(|slot| crate::active::writable(plan).contains(&slot.0));
    if !(live_page
        && !development
        && !writes_router
        && !plan
            .handlers
            .iter()
            .any(|h| h.event == exact_plan::EventKind::Navigate)
        && has_static_pages(plan))
    {
        return None;
    }
    // `regions::selection` evaluates strictly route-name guards (`name_guards`),
    // so per-article data conditions never vary across concrete documents of one route.
    Some(crate::regions::selection(plan, runner))
}

/// Resolve Markdown content for a node during static/live projection (`LLP 1235` D4):
/// on `!live` static documents, parses settled text directly; on live documents,
/// records any deferred non-constant row-Markdown refusal or requires constant text.
pub(crate) fn project_node_markup(
    plan: &Plan,
    site: usize,
    settled_text: &str,
    live: bool,
    row_markup: Option<&crate::markup::row::Bake>,
) -> Result<Option<crate::markup::Content>, Box<Diagnostic>> {
    if !live || plan.facts.development {
        crate::markup::settled_content(plan, site, settled_text)
            .map_err(|e| crate::projection::unsupported(e).into())
    } else {
        if let Some(deferred) = row_markup.and_then(|bake| bake.deferred_refusal(site)) {
            return Err(Box::new(deferred.clone()));
        }
        crate::markup::content(plan, site).map_err(|e| crate::projection::unsupported(e).into())
    }
}

/// Resolve constant Markdown content for a live view node, recording any deferred
/// non-constant row-Markdown refusal onto `census` instead of aborting static sites.
pub(crate) fn live_node_markup(
    plan: &Plan,
    id: usize,
    census: &mut crate::census::Census,
) -> Result<Option<crate::markup::Content>, String> {
    match crate::markup::content(plan, id) {
        Ok(m) => Ok(m),
        Err(why) => {
            if let Some(deferred) = census
                .row_markup
                .as_ref()
                .and_then(|bake| bake.deferred_refusal(id))
            {
                if census.development {
                    return Ok(None);
                }
                census.refuse(format!("node:{id}"), deferred.message.clone());
                Ok(None)
            } else {
                Err(why)
            }
        }
    }
}

/// True when `route` is a build-time statically enumerated parameterized route
/// (`render=build pages="@static"`).
pub(crate) fn is_static_pages_route(plan: &Plan, route: &RoutesRow) -> bool {
    route.render == RenderPolicy::Build && plan.route_static_pages(route).is_some()
}
pub(crate) fn has_static_pages(plan: &Plan) -> bool {
    plan.routes.iter().any(|r| is_static_pages_route(plan, r))
}

/// Expand a `pages="@static"` route row into concrete `(canonical_url, output_file)`
/// pairs in declaration order (`<prefix>/<encoded>/index.html`).
pub(crate) fn expand_route_documents(
    plan: &Plan,
    route: &RoutesRow,
) -> Result<Vec<(String, String)>, Box<Diagnostic>> {
    let pattern = plan.str(route.pattern);
    let Some(values) = plan.route_static_pages(route) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        let encoded = exact_route::encode_route_segment(&value).map_err(|e| {
            refusal(
                INPUT,
                format!(
                    "Invalid static page segment {value:?} on route {pattern}: {}",
                    e.message
                ),
                "Produce non-empty, non-dot URL segments in `pages=`",
            )
        })?;
        let raw_url: String = pattern
            .split('/')
            .map(|seg| {
                if seg.starts_with(':') {
                    encoded.as_str()
                } else {
                    seg
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        let canonical = exact_route::canonical(&raw_url);
        let file = format!("{}/index.html", canonical.trim_matches('/'));
        out.push((canonical, file));
    }
    Ok(out)
}

/// Append concrete documents for a `render=build pages="@static"` route to `documents`
/// (and optionally exact-URL rows to `rows`), refusing duplicate output files.
pub(crate) fn push_static_documents(
    plan: &Plan,
    route: &RoutesRow,
    documents: &mut Vec<(String, String)>,
    mut rows: Option<&mut Vec<serde_json::Value>>,
) -> Result<(), Box<Diagnostic>> {
    let mut seen: std::collections::HashSet<String> =
        documents.iter().map(|(_, f)| f.clone()).collect();
    for (concrete_url, file) in expand_route_documents(plan, route)? {
        if !seen.insert(file.clone()) {
            return Err(refusal(
                INPUT,
                format!("Route {concrete_url} repeats an output"),
                "Give each route a unique path",
            )
            .into());
        }
        if let Some(rows) = rows.as_deref_mut() {
            rows.push(serde_json::json!({"url": concrete_url, "document": file}));
        }
        documents.push((concrete_url, file));
    }
    Ok(())
}

/// Collect the sorted list of every concrete URL produced by `render=build pages="@static"`
/// routes across `plan` (recorded in `Receipt.enumerated_urls` and build result).
pub(crate) fn enumerated_urls(plan: &Plan) -> Result<Vec<String>, Box<Diagnostic>> {
    let mut urls = BTreeSet::new();
    for route in plan
        .routes
        .iter()
        .filter(|r| is_static_pages_route(plan, r))
    {
        urls.extend(
            expand_route_documents(plan, route)?
                .into_iter()
                .map(|(u, _)| u),
        );
    }
    Ok(urls.into_iter().collect())
}

/// Verify that every concrete URL previously enumerated by `pages="@static"` in
/// `previous_urls` is still reachable in the current build (either still enumerated,
/// matching a literal route, or covered by a declared `redirect` in `plan.redirects`)
/// (`LLP 1235` D2, `P10`, `LLP 1172.007` E10).
pub(crate) fn check_url_continuity(
    plan: &Plan,
    previous_urls: &[String],
    current_urls: &[String],
) -> Result<(), Box<Diagnostic>> {
    if previous_urls.is_empty() {
        return Ok(());
    }
    let current_set: BTreeSet<&str> = current_urls.iter().map(String::as_str).collect();
    let literal_set: BTreeSet<String> = plan
        .routes
        .iter()
        .filter(|r| !r.notfound && !plan.str(r.pattern).contains(':'))
        .map(|r| exact_route::canonical(plan.str(r.pattern)))
        .collect();

    let mut dropped = Vec::new();
    for old_url in previous_urls {
        let canon = exact_route::canonical(old_url);
        if current_set.contains(canon.as_str())
            || literal_set.contains(&canon)
            || matches_declared_redirect(plan, &canon)
        {
            continue;
        }
        dropped.push(canon);
    }

    if dropped.is_empty() {
        return Ok(());
    }
    let first = &dropped[0];
    let list = if dropped.len() == 1 {
        format!("`{first}`")
    } else {
        format!("`{}` (and {} more)", first, dropped.len() - 1)
    };
    let fallback_target = plan
        .routes
        .iter()
        .find(|r| !r.notfound && !plan.str(r.pattern).contains(':'))
        .map(|r| plan.str(r.name))
        .unwrap_or("home");
    Err(refusal(
        URL_CONTINUITY,
        format!(
            "Previously published static URL {list} was removed without a redirect"
        ),
        format!(
            "Restore the removed entry or declare `redirect \"{first}\" -> {fallback_target}` in `routes`"
        ),
    )
    .into())
}

/// True when `canonical_url` matches a declared `redirect` pattern in `plan.redirects`.
fn matches_declared_redirect(plan: &Plan, canonical_url: &str) -> bool {
    if plan.redirects.is_empty() {
        return false;
    }
    fn split(s: &str) -> Vec<&str> {
        let p = s.split('?').next().unwrap_or(s);
        if p == "/" {
            Vec::new()
        } else {
            p.trim_start_matches('/').split('/').collect()
        }
    }
    let parts = split(canonical_url);
    plan.redirects.iter().any(|rd| {
        let from = exact_route::canonical(plan.str(rd.from_pattern));
        let fparts = split(&from);
        fparts.len() == parts.len()
            && fparts.iter().zip(&parts).all(|(pat, seg)| {
                if pat.starts_with(':') {
                    !seg.is_empty()
                } else {
                    pat == seg
                }
            })
    })
}

/// Refuse any unresolved external `pages=source(...)` route on `--static-web`.
pub(crate) fn refuse_external_pages(pattern: &str, message: &str, fix: &str) -> Box<Diagnostic> {
    refusal(STATIC, format!("Route {pattern} {message}"), fix).into()
}

/// Resolve a literal redirect matching `canonical_url` directly against `plan.redirects`
/// (returning the target route's canonical URL when matched). Used when a literal redirect
/// reclaims a retired slug from a closed-domain `pages="@static"` route (`LLP 1235` D2).
pub(crate) fn resolve_literal_redirect(plan: &Plan, canonical_url: &str) -> Option<String> {
    if plan.redirects.is_empty() {
        return None;
    }
    let (path, query) = canonical_url
        .split_once('?')
        .map_or((canonical_url, ""), |(p, q)| (p, q));
    for rd in &plan.redirects {
        let from = plan.str(rd.from_pattern);
        if from.contains(':') {
            continue;
        }
        if exact_route::canonical(from) == path {
            let target = plan.routes.get(rd.to_route.0 as usize)?;
            let mut dest = exact_route::canonical(plan.str(target.pattern));
            if !query.is_empty() {
                dest.push('?');
                dest.push_str(query);
            }
            return Some(dest);
        }
    }
    None
}

/// Check closed-domain `pages="@static"` membership when resolving `raw` in `routes::address`:
/// returns `Some(Ok(url))` for a literal redirect reclaiming a retired slug or an unmatched
/// slug falling through to `notfound`, `Some(Err(...))` when no `notfound` exists, or `None`
/// to proceed with normal `exact_location` canonicalization.
pub(crate) fn closed_domain_address_override(
    plan: &Plan,
    raw: &str,
) -> Option<Result<String, String>> {
    if !has_static_pages(plan) {
        return None;
    }
    let canon = exact_route::canonical(raw);
    if let Some(dest) = resolve_literal_redirect(plan, &canon) {
        return Some(Ok(dest));
    }
    if matches_declared_redirect(plan, &canon) || plan.route_pattern(&canon).is_some() {
        return None;
    }
    // `exact_route::Table` (with `allowed_values` populated from `route_static_pages`) did not
    // match any declared pattern. If `notfound` exists, preserve the unmatched canonical URL
    // (preserving query/spelling as `unmatched_url` does); otherwise refuse with UnknownRoute.
    if plan.routes.iter().any(|r| r.notfound) {
        Some(Ok(canon))
    } else {
        Some(Err(format!("UnknownRoute: {raw}")))
    }
}
