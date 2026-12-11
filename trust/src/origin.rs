/// Check an update URL without resolving the host or decoding the path (LLP 1193 D2.1).
pub fn valid_origin_url(origin: &str, allow_loopback_http: bool) -> bool {
    let Some((scheme, rest)) = origin.split_once("://") else {
        return false;
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if authority.is_empty()
        || authority.contains('@')
        || origin.contains(['?', '#', '\\'])
        || origin.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    if !valid_path(path) {
        return false;
    }
    let host = if authority.ends_with(']') {
        authority
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if !port.bytes().all(|b| b.is_ascii_digit()) || !port.parse::<u16>().is_ok_and(|n| n > 0) {
            return false;
        }
        host
    } else {
        authority
    };
    match scheme {
        "https" => is_valid_https_host(host),
        "http" => allow_loopback_http && (host == "127.0.0.1" || host == "[::1]"),
        _ => false,
    }
}

fn is_valid_https_host(host: &str) -> bool {
    if host.starts_with('[') && host.ends_with(']') {
        return host[1..host.len() - 1]
            .parse::<std::net::Ipv6Addr>()
            .is_ok();
    }
    let trimmed = host.strip_suffix('.').unwrap_or(host);
    !trimmed.is_empty()
        && trimmed.len() <= 253
        && trimmed.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// RFC 3986 §§2.1, 3.3: separators, path characters and complete percent escapes.
fn valid_path(path: &str) -> bool {
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            if !(0..2).all(|_| bytes.next().is_some_and(|digit| digit.is_ascii_hexdigit())) {
                return false;
            }
        } else if !b.is_ascii_alphanumeric() && !b"/-._~!$&'()*+,;=:@".contains(&b) {
            return false;
        }
    }
    true
}
