//! The web target's account sign-in (LLP 1172.009 E5, E15). A backend on the page's own
//! origin keeps the tokens and sets an `HttpOnly` session cookie, so no script on the page
//! reads a credential. The build answers `exactAccount()`, `exactSignIn()` and
//! `exactSignOut()` as declared requests to the endpoints `auth.web` names, carried by the
//! page's request runtime with the session cookie (`credentials: 'same-origin'`). The account
//! runtime (`auth.js`) is emitted only into a page that declares web sign-in, so every other
//! page keeps every byte (P9).

use crate::plan::Plan;
use exact_plan::{FetchPartsRange, FetchPartsRow, FetchesRow, StrId};

/// The account sources, each with its method and the `auth.web` endpoint it asks.
const SOURCES: [(&str, &str); 3] = [
    ("exactAccount", "GET"),
    ("exactSignIn", "POST"),
    ("exactSignOut", "POST"),
];

/// Answer `plan`'s account sources from `manifest`'s `auth.web`, after lowering: each becomes
/// a declared request to the page's own origin. A plan that names no account source, or a
/// manifest without `auth.web`, is left as it was.
pub(crate) fn lower(plan: &mut exact_plan::Plan, manifest: &serde_json::Value) {
    let Ok(Some(web)) = contract::web_auth(manifest) else {
        return;
    };
    for (name, method) in SOURCES {
        let url = match name {
            "exactAccount" => &web.session,
            "exactSignIn" => &web.sign_in,
            _ => &web.sign_out,
        };
        let Some(source) = plan.sources.iter().position(|s| plan.str(s.name) == name) else {
            continue;
        };
        if plan.fetch_named(name).is_some() {
            continue;
        }
        let headers = if method == "POST" {
            // A header a cross-site form cannot send: a cross-origin caller is preflighted.
            vec![("X-Exact-Account", name)]
        } else {
            vec![]
        };
        let start = plan.fetch_parts.len() as u32;
        for (header, value) in headers {
            let row = FetchPartsRow {
                name: intern(plan, header),
                value: intern(plan, value),
            };
            plan.fetch_parts.push(row);
        }
        let headers = FetchPartsRange {
            start,
            len: plan.fetch_parts.len() as u32 - start,
        };
        let row = FetchesRow {
            source: exact_plan::SourcesId(source as u32),
            method: intern(plan, method),
            url: intern(plan, url),
            origin: intern(plan, "this page's origin"),
            params: FetchPartsRange { start, len: 0 },
            headers,
            body: intern(plan, ""),
            document: intern(plan, ""),
            pointer: intern(plan, ""),
        };
        plan.fetches.push(row);
    }
}

fn intern(plan: &mut exact_plan::Plan, text: &str) -> StrId {
    let found = plan.strings.iter().position(|s| s == text);
    StrId(found.unwrap_or_else(|| {
        plan.strings.push(text);
        plan.strings.len() - 1
    }) as u32)
}

/// Whether `plan` answers account sources as `lower` writes them: a page with web sign-in.
pub(crate) fn declared(plan: &Plan) -> bool {
    SOURCES
        .iter()
        .any(|(name, _)| plan.fetch_named(name).is_some())
}

/// Why `plan`'s page cannot carry web sign-in in this slice, if it cannot: only a page with
/// one live turn runtime does (no routes, split regions or kept answers, and never one
/// settled at build). `live` is whether the page is projected with its turn runtime.
pub(crate) fn refusal(
    plan: &Plan,
    census: &crate::census::Census,
    live: bool,
) -> Option<&'static str> {
    if !declared(plan) {
        return None;
    }
    if plan.router.is_some() {
        return Some("account sign-in on the web is published for a page without routes; remove `routes` or build for a native host");
    }
    if census.split_regions || census.fragment.is_some() || census.embed.is_some() {
        return Some("account sign-in on the web is published as a whole document; build without a fragment, embedding or split regions");
    }
    if plan.resources.iter().any(|r| r.keep) {
        return Some("a page with account sign-in keeps no answer across launches; remove `keep`");
    }
    if !live {
        return Some("account sign-in on the web is published only with its live account runtime; build for a native host");
    }
    None
}

/// The request factory of fetch row `f`, `request` being what the page would send for it:
/// the session is read past every cache, a sign-out fences the login before it leaves, and
/// every other request of a page with web sign-in is account-scoped, refused while the login
/// is fenced.
pub(crate) fn factory(plan: &Plan, f: &FetchesRow, request: String) -> String {
    match plan.str(plan.sources[f.source.0 as usize].name) {
        "exactAccount" => format!("args=>Object.assign(({request})(args),{{cache:'no-store'}})"),
        "exactSignOut" => format!("args=>(accountLeave(),({request})(args))"),
        "exactSignIn" => request,
        _ if declared(plan) => format!("args=>(accountSend(),({request})(args))"),
        _ => request,
    }
}

/// The decoder of resource `row`, `decode` being the shape's: an account answer must be the
/// public account record before the shape reads it, and before any login changes.
pub(crate) fn seen(plan: &Plan, row: &exact_plan::ResourcesRow, decode: String) -> String {
    if declared(plan) && plan.str(row.source) == "exactAccount" {
        format!("(accountValid(v),{decode})")
    } else {
        decode
    }
}

fn account_script(paginated: bool) -> Result<String, String> {
    let template = include_str!("auth.js");
    if !paginated {
        return Ok(template.to_owned());
    }
    // An account switch can reopen the same query in this turn. Close it
    // first so a forced refresh cannot preserve the previous login's pages.
    let script = crate::active::events::replace_once(
        template,
        "resources.map(row=>row.value)",
        "resources.map(row=>row.pageLimit?null:row.value)",
    )?;
    crate::active::events::replace_once(
        &script,
        "for(const i of accountScoped)Object.assign(",
        "for(const i of accountScoped)if(resources[i].pageLimit)pageGate(resources[i],i,false);else Object.assign(",
    )
}

/// The account runtime for `plan`'s page, and the edits of the request runtime it needs:
/// credentials sent to the page's own origin, a GET's cache chosen by its request, and each
/// accepted delivery handed to the account runtime with the answer it decoded. Every edit
/// must find its text exactly once.
pub(crate) fn runtime(
    plan: &Plan,
    web: Option<&contract::WebAuth>,
    activation: &mut String,
) -> Result<(), String> {
    if !declared(plan) {
        return Ok(());
    }
    let web = web.ok_or("account sign-in on the web needs `auth.web`")?;
    let indices = |name: &str| -> Vec<String> {
        let rows = plan.resources.iter().map(|r| plan.str(r.source));
        let rows = rows.enumerate().filter(|(_, source)| match name {
            "" => *source != "exactAccount" && plan.fetch_named(source).is_some(),
            _ => *source == name,
        });
        rows.map(|(i, _)| i.to_string()).collect()
    };
    let fetch = |name: &str| {
        let found = plan
            .fetches
            .iter()
            .position(|f| plan.str(plan.sources[f.source.0 as usize].name) == name);
        found.map_or("-1".into(), |i| i.to_string())
    };
    let rows = indices("exactAccount");
    let mut script = account_script(!plan.resource_pages.is_empty())?;
    if plan.resources.iter().any(|r| r.gate.len > 1) {
        for (from, to) in [
            (
                "row.gate=()=>!accountHold&&gate();",
                "row.gate=p0=>gate.call(row,p0)&&!accountHold;",
            ),
            (
                "row.gate=()=>!accountLeaving()&&gate();",
                "row.gate=p0=>gate.call(row,p0)&&!accountLeaving();",
            ),
        ] {
            script = crate::active::events::replace_once(&script, from, to)?;
        }
    }
    for (from, to) in [
        ("/*account.app*/''", crate::resource::quote(&plan.app_id)),
        ("/*account.issuer*/''", crate::resource::quote(&web.issuer)),
        (
            "/*account.session*/''",
            crate::resource::quote(&web.session),
        ),
        ("/*account.rows*/[]", format!("[{}]", rows.join(","))),
        (
            "/*account.scoped*/[]",
            format!("[{}]", indices("").join(",")),
        ),
        ("/*account.sign-in*/-1", fetch("exactSignIn")),
        ("/*account.sign-out*/-1", fetch("exactSignOut")),
    ] {
        script = script.replacen(from, &to, 1);
    }
    for (from, to) in [
        ("credentials:'omit'", "credentials:'same-origin'"),
        ("const session=crypto.randomUUID()", "const session=accountId()"),
        (
            "options.cache=forced?'reload':'default';",
            "options.cache=request.cache||(forced?'reload':'default');",
        ),
        (
            "try{return {value:row.decode(parsed)};}",
            "try{return {value:row.decode(parsed),raw:parsed};}",
        ),
        (
            "if(success)row.value=answer.value;",
            "if(success){row.value=answer.value;if(accountRows.includes(entry.resource))accountSeen(answer.raw);}",
        ),
        (
            "const result=turn(apply(decodeReply(entry,reply)));",
            "const result=accountAfter(entry,turn(apply(accountAnswer=decodeReply(entry,reply))));",
        ),
    ] {
        if activation.matches(from).count() != 1 {
            return Err(format!(
                "Restore the request runtime the account runtime edits: {from}"
            ));
        }
        *activation = activation.replacen(from, to, 1);
    }
    // Each hook the page's rows carry, so a runtime shape that skips one is refused.
    for (hooked, hook) in [
        (!rows.is_empty(), "(accountValid(v),"),
        (
            plan.fetch_named("exactSignOut").is_some(),
            "(accountLeave(),",
        ),
    ] {
        if hooked && !activation.contains(hook) {
            return Err(format!(
                "account sign-in on the web needs the page's own request rows; this page has none for {hook}"
            ));
        }
    }
    let anchor = "function turn(";
    if activation.matches(anchor).count() != 1 {
        return Err(format!(
            "Restore the turn the account runtime precedes: {anchor}"
        ));
    }
    let at = activation.find(anchor).expect("counted once");
    activation.insert_str(at, &script);
    Ok(())
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
