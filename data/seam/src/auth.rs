//! `openAuthSession` (LLP 1069.006): a request to `exact-auth:` whose body
//! names an authorization URL, the callback it returns to and the `state` it
//! carries. Every host's arm asks this module first, so one rule checks the
//! grants, holds the request for the agent, accepts a callback, and keeps the
//! one-sheet rule; the host only opens the platform's surface (an
//! `ASWebAuthenticationSession`, a popup, a loopback receiver) and reports
//! what came back.
//!
//! @ref LLP 1069.006 D1 (the request and its statuses) / D2 (`auth.session`
//! and `auth.callback`) / D3 (the host's own scheme, host and path match;
//! one sheet per window; supersession) / D7 (the substitute: a hold the
//! agent answers with a callback URL, checked the same way)
//! @ref LLP 1133.005 D9 (a loopback callback: several at once, one per
//! port; exactly one `code` or `error`)
//!
//! The reply is HTTP-shaped: 200 carries the callback URL (delivery, not a
//! sign-in), 499 `cancelled`, 403 the grant, 409 `already open`, 428 `popup
//! blocked` (web), 501 no system browser, 502 anything else (`port in use`
//! included). A callback URL carries a code, so no journal line, hold
//! summary or refusal here ever includes one.

use crate::encoding::{field_bool, field_str, has_duplicate_top_level_key, quote};

/// The reserved URL of an auth session request.
pub const AUTH_URL: &str = "exact-auth:";

/// The path of the web's callback page, on the app's own origin (D4).
pub const WEB_CALLBACK_PATH: &str = "/.exact/auth/callback";

/// One request's session: what the host opens and what it accepts back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// The authorization URL.
    pub url: String,
    /// The callback this request returns to, exactly.
    pub callback: String,
    /// The `state` the callback must carry, exactly once.
    pub state: String,
    /// Ask for no shared cookies (`prefersEphemeralWebBrowserSession`).
    pub ephemeral: bool,
    /// The sentence a loopback callback's page shows under its heading, in
    /// place of the host's own (LLP 1133.005 D9).
    pub message: Option<String>,
}

/// The longest `message` a loopback callback's page shows, in characters.
#[doc(hidden)]
pub const MESSAGE_CHARS: usize = 500;

impl Session {
    /// The request body, `{"url","callback","state","ephemeral","message"}`.
    pub fn from_json(json: &str) -> Result<Session, String> {
        if has_duplicate_top_level_key(json) {
            return Err("an auth session body must not repeat JSON keys".into());
        }
        let text = |k: &str| field_str(json, k).filter(|v| !v.is_empty());
        let (Some(url), Some(callback), Some(state)) =
            (text("url"), text("callback"), text("state"))
        else {
            return Err("an auth session needs url, callback and a non-empty state".into());
        };
        if bent_http(&url) {
            return Err("the authorization URL is not a plain http: or https: URL".into());
        }
        if bent_http(&callback) {
            return Err("the callback is not a scheme:/path or https://host/path".into());
        }
        let parts = Url::parse(&url).ok_or("the authorization URL is not absolute")?;
        if !matches!(parts.scheme.as_str(), "https" | "http") || parts.authority.is_none() {
            return Err("the authorization URL is not http: or https:".into());
        }
        if parts.authority.is_some_and(|a| a.contains('@')) {
            return Err("the authorization URL carries userinfo".into());
        }
        let callback_parts = Url::parse(&callback)
            .filter(|c| c.fragment.is_none() && c.query.is_none())
            .ok_or("the callback is not a scheme:/path or https://host/path")?;
        if matches!(callback_parts.scheme.as_str(), "http" | "https")
            && callback_parts.authority.is_none()
        {
            return Err("the callback is not a scheme:/path or https://host/path".into());
        }
        if callback_parts.authority.is_some_and(|a| a.contains('@')) {
            return Err("the callback carries userinfo".into());
        }
        let message = field_str(json, "message");
        if message.as_ref().is_some_and(|m| {
            m.is_empty() || m.chars().count() > MESSAGE_CHARS || m.chars().any(char::is_control)
        }) {
            return Err(format!(
                "the callback page's message is one line of plain text, 1 to {MESSAGE_CHARS} characters"
            ));
        }
        Ok(Session {
            url,
            callback,
            state,
            ephemeral: field_bool(json, "ephemeral"),
            message,
        })
    }

    /// The body a source sends: `openAuthSession`'s own spelling.
    pub fn to_json(&self) -> String {
        let mut s = String::from("{\"url\":");
        quote(&self.url, &mut s);
        s.push_str(",\"callback\":");
        quote(&self.callback, &mut s);
        s.push_str(",\"state\":");
        quote(&self.state, &mut s);
        s.push_str(&format!(",\"ephemeral\":{}", self.ephemeral));
        if let Some(message) = &self.message {
            s.push_str(",\"message\":");
            quote(message, &mut s);
        }
        s.push('}');
        s
    }

    /// The hold's inspection summary (D7): the authorization URL's origin
    /// and path, its query's parameter names, and the values of `client_id`
    /// and `request_uri` only (a URL can carry an `id_token_hint`); the
    /// callback, `state` and `ephemeral`.
    pub fn summary(&self) -> String {
        self.summary_with(fixture_origin().as_deref())
    }

    /// The summary, with the drive's declared auth fixture, if any.
    #[doc(hidden)]
    pub fn summary_with(&self, fixture: Option<&str>) -> String {
        let parts = Url::parse(&self.url);
        let (origin, path, query) = parts.as_ref().map_or((String::new(), "", ""), |p| {
            (
                p.origin().unwrap_or_default(),
                p.path,
                p.query.unwrap_or(""),
            )
        });
        let mut s = String::from("{\"origin\":");
        quote(&origin, &mut s);
        s.push_str(",\"path\":");
        quote(path, &mut s);
        s.push_str(",\"params\":[");
        let mut shown = String::new();
        for (i, (name, value)) in query_pairs(query).enumerate() {
            if i > 0 {
                s.push(',');
            }
            quote(&name, &mut s);
            if matches!(name.as_str(), "client_id" | "request_uri") {
                shown.push(',');
                quote(&name, &mut shown);
                shown.push(':');
                quote(&value, &mut shown);
            }
        }
        s.push(']');
        s.push_str(&shown);
        // The drive's declared fixture server (its app's own server, named
        // by the authored test's driver): its URL is shown whole, so the
        // test's `authorize` can follow it (LLP 1146 D4). Any other URL,
        // loopback included, keeps D7's redaction.
        if !origin.is_empty() && fixture == Some(origin.as_str()) {
            s.push_str(",\"url\":");
            quote(&self.url, &mut s);
        }
        s.push_str(",\"callback\":");
        if Url::parse(&self.callback).is_some_and(|p| {
            p.authority.is_some_and(|a| a.contains('@'))
                || (matches!(p.scheme.as_str(), "http" | "https") && p.authority.is_none())
        }) {
            quote("<redacted callback>", &mut s);
        } else {
            quote(&self.callback, &mut s);
        }
        s.push_str(",\"state\":");
        quote(&self.state, &mut s);
        s.push_str(&format!(",\"ephemeral\":{}}}", self.ephemeral));
        s
    }
}

/// The pieces of an absolute URL this module compares. Enough for
/// `scheme:/path`, `https://host[:port]/path?query#fragment`; not a general
/// parser.
#[doc(hidden)]
#[allow(missing_docs)]
#[derive(Debug)]
pub struct Url<'a> {
    pub scheme: String,
    pub authority: Option<&'a str>,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub fragment: Option<&'a str>,
}

impl<'a> Url<'a> {
    #[doc(hidden)]
    pub fn parse(text: &'a str) -> Option<Url<'a>> {
        let colon = text.find(':')?;
        let scheme = &text[..colon];
        let mut chars = scheme.chars();
        if !chars.next()?.is_ascii_alphabetic()
            || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            || text.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return None;
        }
        let rest = &text[colon + 1..];
        let (rest, fragment) = match rest.split_once('#') {
            Some((r, f)) => (r, Some(f)),
            None => (rest, None),
        };
        let (rest, query) = match rest.split_once('?') {
            Some((r, q)) => (r, Some(q)),
            None => (rest, None),
        };
        let (authority, path) = match rest.strip_prefix("//") {
            Some(after) => {
                let end = after.find('/').unwrap_or(after.len());
                (Some(&after[..end]), &after[end..])
            }
            None => (None, rest),
        };
        if authority.is_some_and(str::is_empty) {
            return None;
        }
        if authority.is_none() && !(path.starts_with('/') && !path.starts_with("//")) {
            return None;
        }
        Some(Url {
            scheme: scheme.to_ascii_lowercase(),
            authority,
            path,
            query,
            fragment,
        })
    }

    #[doc(hidden)]
    pub fn origin(&self) -> Option<String> {
        Some(format!(
            "{}://{}",
            self.scheme,
            self.authority?.rsplit('@').next()?.to_ascii_lowercase()
        ))
    }
}

/// A query's `name=value` pairs, percent-decoded, `+` as a space.
#[doc(hidden)]
pub fn query_pairs(query: &str) -> impl Iterator<Item = (String, String)> + '_ {
    query.split('&').filter(|p| !p.is_empty()).map(|pair| {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        (decode(name), decode(value))
    })
}

/// `%` and two hex digits as a byte (a trailing one too), `+` a space,
/// anything else as written: the loopback receiver's rule as well
/// (`exact-listen`'s `loopback.rs`), so the two read one `state`.
#[doc(hidden)]
pub fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| Some(hex(*bytes.get(i + 1)?)? << 4 | hex(*bytes.get(i + 2)?)?))
            .flatten();
        match (bytes[i], escaped) {
            (_, Some(b)) => {
                out.push(b);
                i += 2;
            }
            (b'+', _) => out.push(b' '),
            (b, _) => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `a` and `b` are equal, in time that depends on their lengths only.
#[doc(hidden)]
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// The auth fixture an agent drive declared (`EXACT_AUTH_FIXTURE`, LLP 1146
/// D4): a loopback origin only, and only under the agent, which reads it.
fn fixture_origin() -> Option<String> {
    let agent = std::env::var_os("EXACT_AGENT").is_some();
    declared_fixture(std::env::var("EXACT_AUTH_FIXTURE").ok(), agent)
}

/// The fixture `value` declares, under the agent and when it is loopback.
#[doc(hidden)]
pub fn declared_fixture(value: Option<String>, agent: bool) -> Option<String> {
    let origin = value?;
    let parsed = Url::parse(&origin)?;
    (loopback(&parsed) && agent).then_some(origin)
}

/// Whether `url` is on a loopback host (`localhost`, `127.0.0.1`, `[::1]`).
fn loopback(url: &Url<'_>) -> bool {
    let host = url.authority.unwrap_or("");
    let host = host.rsplit_once(':').map_or(host, |(h, port)| {
        if port.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            host
        }
    });
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// `net.fetch`'s grammar for one `auth.session` target: an origin, or
/// `scheme://*.domain` (a subdomain of a domain of two or more labels).
/// The refusal of the first `auth.session` line that is not an origin, for
/// the bake to report. D2 matches a sign-in URL's origin against the grant, so
/// a line with a path (an issuer, say) admits no sign-in at all.
pub fn session_grant_refusal(grants: &str) -> Option<String> {
    grants.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("auth.session")?;
        // Another grant word that begins so (`auth.sessions`) is not this one.
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let grant = rest.trim();
        if grant.is_empty() {
            return Some("grants: `auth.session` names no origin. An auth.session grant names a scheme, host and port, and admits every sign-in page there; write `auth.session https://login.example`, the sign-in page's".into());
        }
        let url = Url::parse(grant);
        let origin = url.as_ref().filter(|u| {
            matches!(u.scheme.as_str(), "http" | "https") && u.authority.is_some()
        });
        if origin.is_some_and(|u| matches!(u.path, "" | "/") && u.query.is_none() && u.fragment.is_none()) {
            return None;
        }
        let write = origin
           .and_then(Url::origin)
           .map_or(String::new(), |o| format!("; write `auth.session {o}`"));
        Some(format!(
            "grants: `auth.session {grant}` is not an origin. An auth.session grant names a scheme, host and port, and admits every sign-in page there{write}"
        ))
    })
}

#[doc(hidden)]
pub fn origin_admits(grant: &str, url: &Url<'_>) -> bool {
    let Some(origin) = url.origin() else {
        return false;
    };
    let Ok(origin) = exact_grants::origin_of(&origin) else {
        return false;
    };
    exact_grants::GrantSet::parse(&format!("net.fetch {grant}"))
        .is_ok_and(|set| set.permits(&exact_grants::Operation::Fetch { origin }))
}

/// The grant lines that apply: the app's, narrowed by a mixed app's source
/// scope, which may only select lines the app has.
fn effective<'a>(admitted: &'a str, scope: Option<&'a str>) -> Result<Vec<&'a str>, String> {
    let lines = |s: &'a str| -> Vec<&'a str> {
        s.lines().map(str::trim).filter(|l| !l.is_empty()).collect()
    };
    let admitted_lines = lines(admitted);
    match scope {
        None => Ok(admitted_lines),
        Some(scope) => {
            let scoped = lines(scope);
            if scoped.iter().any(|l| !admitted_lines.contains(l)) {
                return Err("the source's grants exceed the app's".into());
            }
            Ok(scoped)
        }
    }
}

/// Every `auth.callback` the grants name, in order.
pub fn callbacks(grants: &str) -> Vec<String> {
    grants
        .lines()
        .filter_map(|l| l.trim().strip_prefix("auth.callback "))
        .map(|c| c.trim().to_string())
        .collect()
}

/// This carrier's callback, known before PAR (D2): on the web
/// `<origin>/.exact/auth/callback`; natively the first private-use scheme
/// the app grants, else its first claimed https callback that is not the
/// web's page. `None` when the grants name none.
pub fn carrier_callback(grants: &str, web_origin: Option<&str>) -> Option<String> {
    if let Some(origin) = web_origin {
        return Some(format!(
            "{}{WEB_CALLBACK_PATH}",
            origin.trim_end_matches('/')
        ));
    }
    let all = callbacks(grants);
    all.iter()
        .find(|c| Url::parse(c).is_some_and(|u| u.authority.is_none()))
        // A loopback grant names no port, so it is no callback by itself.
        .or_else(|| {
            all.iter()
                .find(|c| !c.ends_with(WEB_CALLBACK_PATH) && !c.starts_with("http:"))
        })
        .cloned()
}

/// A browser's URL parser reads a backslash in an http(s) URL as a slash and
/// drops tabs and newlines, so such a URL can carry userinfo this parser does
/// not see as authority: it is refused before anything echoes it.
fn bent_http(raw: &str) -> bool {
    let lower = raw.trim_start().to_ascii_lowercase();
    (lower.starts_with("http:") || lower.starts_with("https:"))
        && raw.contains(['\\', '\t', '\n', '\r'])
}

/// D2's checks: the authorization URL is on a granted `auth.session`
/// origin, and the callback is a granted `auth.callback` — or, on a
/// loopback development page, that page's own callback. `Err` is the 403
/// text, naming the grant it lacks.
pub fn check_grants(
    session: &Session,
    admitted: &str,
    scope: Option<&str>,
    web_origin: Option<&str>,
) -> Result<(), String> {
    let lines = effective(admitted, scope)?;
    if bent_http(&session.url) || bent_http(&session.callback) {
        return Err("the authorization URL or callback is not a plain http(s) URL".into());
    }
    let url = Url::parse(&session.url).ok_or("the authorization URL is not absolute")?;
    if url.authority.is_some_and(|a| a.contains('@')) {
        return Err("the authorization URL carries userinfo".into());
    }
    let callback_url =
        Url::parse(&session.callback).ok_or("the callback is not an absolute URL")?;
    if callback_url.authority.is_some_and(|a| a.contains('@'))
        || (matches!(callback_url.scheme.as_str(), "http" | "https")
            && callback_url.authority.is_none())
    {
        return Err("the callback has userinfo or malformed HTTP(S) authority".into());
    }
    let origin = url.origin().unwrap_or_default();
    if !lines.iter().any(|l| {
        l.strip_prefix("auth.session ")
            .is_some_and(|g| origin_admits(g.trim(), &url))
    }) {
        return Err(format!("outside the app's grants (auth.session {origin})"));
    }
    // A loopback callback (LLP 1133.005 D9) is granted at any port; on a
    // native host an `http:` callback is one or nothing.
    let looped = loopback_callback(&session.callback);
    let http = Url::parse(&session.callback).is_some_and(|u| u.scheme == "http");
    if web_origin.is_none() && http && looped.is_none() {
        return Err(format!(
            "a loopback callback is http://127.0.0.1:<port>/<path> or http://[::1]:<port>/<path>, not {} (RFC 8252 §8.3)",
            session.callback
        ));
    }
    let granted = lines.iter().any(|l| {
        l.strip_prefix("auth.callback ")
            .map(str::trim)
            .is_some_and(|g| {
                g == session.callback || looped.is_some() && loopback_admits(g, &session.callback)
            })
    });
    let development = web_origin.is_some_and(|o| {
        session.callback == format!("{}{WEB_CALLBACK_PATH}", o.trim_end_matches('/'))
            && Url::parse(o).is_some_and(|u| loopback(&u))
    });
    if !granted && !development {
        return Err(format!(
            "outside the app's grants (auth.callback {})",
            session.callback
        ));
    }
    Ok(())
}

/// A loopback callback's host (`127.0.0.1` or `[::1]`), port and path
/// (LLP 1133.005 D9): `http://127.0.0.1:<port>/<path>` with a port of 1 to
/// 65535 as a browser writes it in `Host` (no sign or leading zero, not the
/// default 80, which `Host` leaves out), no query and no fragment.
/// `localhost` is none: RFC 8252 §8.3.
pub fn loopback_callback(callback: &str) -> Option<(&'static str, u16, String)> {
    let url = Url::parse(callback)?;
    if url.scheme != "http" || url.query.is_some() || url.fragment.is_some() {
        return None;
    }
    let (host, port) = url.authority?.rsplit_once(':')?;
    let host = match host {
        "127.0.0.1" => "127.0.0.1",
        "[::1]" => "[::1]",
        _ => return None,
    };
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|p| *p > 0 && *p != 80 && p.to_string() == port)?;
    (url.path.starts_with('/') && url.path.len() > 1).then(|| (host, port, url.path.to_string()))
}

/// Whether the grant `http://127.0.0.1/<path>` (or `[::1]`, with no port)
/// admits the loopback `callback`: the same host and path, at any port, as
/// RFC 8252 §7.3 asks of an authorization server.
fn loopback_admits(grant: &str, callback: &str) -> bool {
    let (Some(g), Some((host, _, path))) = (Url::parse(grant), loopback_callback(callback)) else {
        return false;
    };
    g.scheme == "http"
        && g.authority == Some(host)
        && g.path == path
        && g.query.is_none()
        && g.fragment.is_none()
}

/// D3's match, on every host: `got`'s scheme, host and path equal
/// `session.callback`'s exactly (no userinfo; the same port), and its query
/// carries `state` exactly once, equal to the request's. `Err` says which
/// check failed, never the URL.
pub fn accept(session: &Session, got: &str) -> Result<(), String> {
    let want = Url::parse(&session.callback).ok_or("the request's callback is unreadable")?;
    let url = Url::parse(got).ok_or("the callback is not an absolute URL")?;
    if url.scheme != want.scheme {
        return Err("the callback's scheme is not the request's".into());
    }
    if url.authority.is_some_and(|a| a.contains('@')) {
        return Err("the callback carries userinfo".into());
    }
    let host = |u: &Url<'_>| u.authority.map(str::to_ascii_lowercase);
    if host(&url) != host(&want) {
        return Err("the callback's host is not the request's".into());
    }
    if url.path != want.path {
        return Err("the callback's path is not the request's".into());
    }
    let states: Vec<String> = query_pairs(url.query.unwrap_or(""))
        .filter(|(n, _)| n == "state")
        .map(|(_, v)| v)
        .collect();
    match states.as_slice() {
        [one] if same(one, &session.state) => Ok(()),
        [] => Err("the callback carries no state".into()),
        [_] => Err("the callback's state is not the request's".into()),
        _ => Err("the callback carries state more than once".into()),
    }
}

/// A loopback callback's further check (LLP 1133.005 D9): it is an
/// authorization response, so its query carries exactly one non-empty
/// `code` and no `error`, or the reverse (RFC 6749 §4.1.2, §4.1.2.1). The
/// receiver answers anything else 400 and keeps listening, so a stray
/// request with the right `state` does not end the sign-in.
pub fn one_code_or_error(got: &str) -> Result<(), String> {
    let query = Url::parse(got).and_then(|u| u.query).unwrap_or("");
    let (mut codes, mut errors) = (Vec::new(), Vec::new());
    for (name, value) in query_pairs(query) {
        match name.as_str() {
            "code" => codes.push(value),
            "error" => errors.push(value),
            _ => {}
        }
    }
    match (codes.as_slice(), errors.as_slice()) {
        ([one], []) | ([], [one]) if !one.is_empty() => Ok(()),
        _ => Err("the callback does not carry exactly one code or error".into()),
    }
}
