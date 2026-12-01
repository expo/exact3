#![forbid(unsafe_code)]
//! What a request a source sends may carry (LLP 1162.001 D1, D3). A
//! declared source is checked by this rule when it is lowered, and a data
//! module's request by the same rule when its host hands it to the runner
//! (LLP 1189 §5.12 H3), so a module reaches no further than a declared
//! source and both are refused in the same words. Each check answers the
//! words of its refusal; the caller names the request they are about.

/// The methods a request may name.
pub const METHODS: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];

/// Fetch's forbidden request-header names, which a browser drops
/// (fetch.spec.whatwg.org, "forbidden request-header"), and the prefixes.
pub const FORBIDDEN: [&str; 21] = [
    "accept-charset",
    "accept-encoding",
    "access-control-request-headers",
    "access-control-request-method",
    "connection",
    "content-length",
    "cookie",
    "cookie2",
    "date",
    "dnt",
    "expect",
    "host",
    "keep-alive",
    "origin",
    "referer",
    "set-cookie",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "via",
];

/// The schemes a fetch reaches.
pub const FETCH: [&str; 2] = ["https", "http"];

/// The schemes a socket reaches.
pub const SOCKET: [&str; 2] = ["wss", "ws"];

/// Whether `name` is an HTTP field name (RFC 9110 §5.6.2, a `token`).
pub fn token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Whether a request may name `method`.
pub fn method(method: &str) -> Result<(), String> {
    if METHODS.contains(&method) {
        return Ok(());
    }
    let named = METHODS.map(|m| format!("`\"{m}\"`")).join(", ");
    Err(format!("`method` is one of {named}, in capitals"))
}

/// Whether a request may carry the header `name`: a field name, and not one
/// the browser sets itself.
pub fn header(name: &str) -> Result<(), String> {
    let lower = name.to_ascii_lowercase();
    if !token(name) {
        Err(format!("`{name}` is not a header name"))
    } else if FORBIDDEN.contains(&lower.as_str())
        || lower.starts_with("proxy-")
        || lower.starts_with("sec-")
    {
        Err(format!("`{name}` is a header the browser sets itself and drops from a request; leave it to the host"))
    } else {
        Ok(())
    }
}

/// Whether header `name` may carry `value`: one with a line break would
/// split the request.
pub fn value(name: &str, value: &str) -> Result<(), String> {
    match value.contains(['\r', '\n', '\0']) {
        true => Err(format!("the header `{name}`'s value has a line break")),
        false => Ok(()),
    }
}

/// Whether a request with `method` may send a body.
pub fn body(method: &str) -> Result<(), String> {
    match method == "GET" {
        true => Err("sends a body, which a `GET` cannot: name its `method`".into()),
        false => Ok(()),
    }
}

/// `scheme://host[:port]`, lowercased, the default port left out, from the
/// literal head of `url` (before any `{…}`), whose scheme is one of
/// `schemes`; or why the head names no such origin. A URL with a user or a
/// password names none.
pub fn origin(url: &str, schemes: &[&str]) -> Result<String, String> {
    let head = &url[..url.find('{').unwrap_or(url.len())];
    let (scheme, rest) = head
        .split_once("://")
        .ok_or_else(|| format!("the URL is absolute: `{}://host/path`", schemes[0]))?;
    let scheme = scheme.to_ascii_lowercase();
    if !schemes.contains(&scheme.as_str()) {
        let named: Vec<String> = schemes.iter().map(|s| format!("`{s}`")).collect();
        return Err(format!(
            "the URL's scheme is {}, not `{scheme}`",
            named.join(" or ")
        ));
    }
    // The authority ends at a path, a query or a fragment, or at the end of
    // a URL with no `{…}` at all (`https://api.example.com`).
    let end = match rest.find(['/', '?', '#']) {
        Some(end) => end,
        None if head.len() == url.len() => rest.len(),
        None => return Err("the URL's origin is written out, before any `{…}`: `https://host/{id}`, not `https://{host}/…`".into()),
    };
    let authority = &rest[..end];
    if authority.is_empty() {
        return Err("the URL names no host".into());
    }
    if authority.contains('@') {
        return Err("the URL has no user or password".into());
    }
    if authority.contains(char::is_whitespace) || authority.contains('\\') {
        return Err("the URL's host has a space or `\\`".into());
    }
    let authority = authority.to_ascii_lowercase();
    let authority = match (scheme.as_str(), authority.rsplit_once(':')) {
        ("https" | "wss", Some((host, "443"))) | ("http" | "ws", Some((host, "80"))) => {
            host.to_string()
        }
        _ => authority,
    };
    Ok(format!("{scheme}://{authority}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_origin_is_the_literal_head_of_the_url() {
        let origin = |url| origin(url, &FETCH);
        // A URL that is its origin alone ends the authority at its end.
        assert_eq!(
            origin("https://api.example.com"),
            Ok("https://api.example.com".into())
        );
        assert_eq!(
            origin("http://127.0.0.1:8080"),
            Ok("http://127.0.0.1:8080".into())
        );
        assert_eq!(
            origin("https://API.example.com/v1/{id}"),
            Ok("https://api.example.com".into())
        );
        assert_eq!(
            origin("https://api.example.com:443/x"),
            Ok("https://api.example.com".into())
        );
        assert_eq!(
            origin("http://127.0.0.1:8080/x?q={q}"),
            Ok("http://127.0.0.1:8080".into())
        );
        assert_eq!(origin("http://[::1]:80/x"), Ok("http://[::1]".into()));
        assert!(origin("https://{host}/x").is_err());
        assert!(origin("https://api.example.com{path}").is_err());
        assert!(origin("ftp://example.com/x").is_err());
        assert!(origin("https://user@example.com/x").is_err());
        assert!(origin("/relative").is_err());
    }

    #[test]
    fn a_socket_origin_takes_the_socket_schemes() {
        assert_eq!(
            origin("wss://Feed.example.com:443/live", &SOCKET),
            Ok("wss://feed.example.com".into())
        );
        assert_eq!(
            origin("https://feed.example.com/live", &SOCKET),
            Err("the URL's scheme is `wss` or `ws`, not `https`".into())
        );
        assert_eq!(
            origin("wss://u:p@feed.example.com/live", &SOCKET),
            Err("the URL has no user or password".into())
        );
    }

    #[test]
    fn a_header_is_a_field_name_the_browser_does_not_set() {
        assert!(header("Authorization").is_ok());
        for name in ["Cookie", "HOST", "proxy-x", "Sec-Fetch-Site", "a b", ""] {
            assert!(header(name).is_err(), "{name}");
        }
        assert!(value("x", "a\r\nb").is_err());
        assert!(method("HEAD").is_err() && method("PATCH").is_ok());
        assert!(body("GET").is_err() && body("DELETE").is_ok());
    }
}
