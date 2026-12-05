//! Auth session request/summary types shared by host seams (LLP 1210.000 D1).

use super::json_fmt::{field_bool, field_str, quote};

/// The reserved URL of an auth session request.
pub const AUTH_URL: &str = "exact-auth:";

/// The path of the web's callback page, on the app's own origin (D4).
pub use crate::door::WEB_CALLBACK_PATH;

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
pub const MESSAGE_CHARS: usize = 500;

impl Session {
    /// The request body, `{"url","callback","state","ephemeral","message"}`.
    pub fn from_json(json: &str) -> Result<Session, String> {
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
#[derive(Debug)]
struct Url<'a> {
    scheme: String,
    authority: Option<&'a str>,
    path: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

impl<'a> Url<'a> {
    fn parse(text: &'a str) -> Option<Url<'a>> {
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

    fn origin(&self) -> Option<String> {
        Some(format!(
            "{}://{}",
            self.scheme,
            self.authority?.rsplit('@').next()?.to_ascii_lowercase()
        ))
    }
}

/// A query's `name=value` pairs, percent-decoded, `+` as a space.
fn query_pairs(query: &str) -> impl Iterator<Item = (String, String)> + '_ {
    query.split('&').filter(|p| !p.is_empty()).map(|pair| {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        (decode(name), decode(value))
    })
}

/// `%` and two hex digits as a byte (a trailing one too), `+` a space,
/// anything else as written: the loopback receiver's rule as well
/// (`exact-listen`'s `loopback.rs`), so the two read one `state`.
fn decode(text: &str) -> String {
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
pub fn fixture_origin() -> Option<String> {
    let agent = std::env::var_os("EXACT_AGENT").is_some();
    declared_fixture(std::env::var("EXACT_AUTH_FIXTURE").ok(), agent)
}

/// The fixture `value` declares, under the agent and when it is loopback.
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
pub fn origin_admits_url(grant: &str, raw: &str) -> bool {
    let Some(url) = Url::parse(raw) else {
        return false;
    };
    let Some(origin) = url.origin() else {
        return false;
    };
    let Ok(origin) = exact_grants::origin_of(&origin) else {
        return false;
    };
    exact_grants::GrantSet::parse(&format!("net.fetch {grant}"))
        .is_ok_and(|set| set.permits(&exact_grants::Operation::Fetch { origin }))
}

/// A browser's URL parser reads a backslash in an http(s) URL as a slash and
/// drops tabs and newlines, so such a URL can carry userinfo this parser does
/// not see as authority: it is refused before anything echoes it.
pub fn bent_http(raw: &str) -> bool {
    let lower = raw.trim_start().to_ascii_lowercase();
    (lower.starts_with("http:") || lower.starts_with("https:"))
        && raw.contains(['\\', '\t', '\n', '\r'])
}
