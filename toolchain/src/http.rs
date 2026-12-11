//! Embedded Rust HTTP/TLS client replacing external `curl` subprocesses (LLP 1193 D2.1).
use crate::{fetch::Deadline, refuse, Result};
use rustix::fs::{Mode, OFlags};
use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const CA_BUNDLE_LIMIT: u64 = 4 * 1024 * 1024;

/// A CA bundle refusal carries its own fix in place of the general remedy.
fn ca_refusal(code: &'static str, reason: String, fix: &str) -> crate::Refusal {
    let remedy = Some(fix.to_owned());
    crate::Refusal {
        code,
        reason,
        remedy,
    }
}

/// Opens, reads and decodes a PEM bundle on the deadline's reader. The open does not
/// block, so a FIFO without a writer reads as empty and a silent writer is waited on
/// only until the deadline; a stalled filesystem is left to the reader's read handle.
fn read_ca_bundle(
    path: &Path,
    object: &str,
    fix: &str,
    deadline: Deadline,
) -> Result<Vec<ureq::tls::Certificate<'static>>> {
    let refused =
        |what: String| ca_refusal("toolchain.origin-tls", format!("{object}: {what}"), fix);
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = rustix::fs::open(path, flags, Mode::empty())
        .map(File::from)
        .map_err(|e| refused(format!("cannot open it ({e})")))?;
    let mut bytes = Vec::new();
    while let Err(e) = (&file)
        .take(CA_BUNDLE_LIMIT + 1 - bytes.len() as u64)
        .read_to_end(&mut bytes)
    {
        if e.kind() != ErrorKind::WouldBlock {
            return Err(refused(format!("cannot read it ({e})")));
        }
        thread::sleep(deadline.remaining(object)?.min(Duration::from_millis(5)));
    }
    if bytes.len() as u64 > CA_BUNDLE_LIMIT {
        return Err(refused(format!(
            "it is larger than {CA_BUNDLE_LIMIT} bytes"
        )));
    }
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    let mut certs = Vec::new();
    for item in CertificateDer::pem_slice_iter(&bytes) {
        let der =
            item.map_err(|e| refused(format!("it holds an invalid PEM certificate ({e})")))?;
        certs.push(ureq::tls::Certificate::from_der(der.as_ref()).to_owned());
    }
    if certs.is_empty() {
        return Err(refused("it holds no PEM certificate".into()));
    }
    Ok(certs)
}

fn build_tls_config(
    ca_bundle: Option<&Path>,
    path_label: &str,
    deadline: Deadline,
) -> Result<ureq::tls::TlsConfig> {
    #[cfg(target_os = "macos")]
    let env_ca =
        std::env::var_os("SSL_CERT_FILE").map(|path| ("SSL_CERT_FILE", PathBuf::from(path)));
    #[cfg(not(target_os = "macos"))]
    let env_ca: Option<(&str, PathBuf)> = None;
    let test_ca = "EXACT_TOOLCHAIN_CA_BUNDLE or CURL_CA_BUNDLE";
    let bundle = ca_bundle
        .map(|path| (test_ca, path.to_path_buf()))
        .or(env_ca);
    let roots = if let Some((variable, path)) = bundle {
        let fix = format!(
            "set {variable} to a readable PEM file of at most {CA_BUNDLE_LIMIT} bytes, or unset it"
        );
        if path.as_os_str().is_empty() {
            let empty = format!("{path_label}: {variable} is empty");
            return Err(ca_refusal("toolchain.origin-tls", empty, &fix));
        }
        let object = format!("{path_label}: CA bundle {}", path.display());
        let (reader, reader_fix) = (object.clone(), fix.clone());
        let certs = deadline
            .run(&object, move || {
                read_ca_bundle(&path, &reader, &reader_fix, deadline)
            })
            .map_err(|refusal| match refusal.code {
                "toolchain.origin-timeout" => {
                    let late = format!("{object}: not read within the fetch deadline");
                    ca_refusal(refusal.code, late, &fix)
                }
                _ => refusal,
            })?;
        ureq::tls::RootCerts::Specific(Arc::new(certs))
    } else {
        ureq::tls::RootCerts::PlatformVerifier
    };
    Ok(ureq::tls::TlsConfig::builder().root_certs(roots).build())
}

/// Validates an origin URL: HTTPS-only by default, with plaintext `http://`
/// permitted ONLY on literal loopback IP addresses (`127.0.0.1` / `[::1]`) when
/// `allow_loopback_http` is true (never DNS-resolved `localhost`, LLP 1193 D2.1).
pub fn validate_origin_url(base: &str, allow_loopback_http: bool) -> Result<()> {
    let invalid = || {
        refuse(
            "toolchain.origin-invalid",
            "configure an HTTPS origin URL without credentials, query or fragment",
        )
    };
    let (scheme, rest) = base.split_once("://").ok_or_else(invalid)?;
    let (authority, path_rest) = match rest.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (rest, None),
    };
    if authority.is_empty()
        || authority.contains('@')
        || base.contains(['?', '#', '\\'])
        || base.chars().any(|c| c.is_control() || c.is_whitespace())
        || path_rest.is_some_and(|p| p.bytes().any(|b| !valid_origin_path_byte(b)))
    {
        return Err(invalid());
    }
    let (host, port) = split_origin_authority(authority).ok_or_else(invalid)?;
    if port == Some(0) {
        return Err(invalid());
    }
    match scheme {
        "https" if is_valid_https_host(host) => Ok(()),
        "http" if allow_loopback_http && (host == "127.0.0.1" || host == "[::1]") => Ok(()),
        _ => Err(invalid()),
    }
}

fn split_origin_authority(authority: &str) -> Option<(&str, Option<u16>)> {
    if let Some(after_open) = authority.strip_prefix('[') {
        let (inside, tail) = after_open.split_once(']')?;
        let host = &authority[..inside.len() + 2];
        if inside.parse::<std::net::Ipv6Addr>().is_err() {
            return None;
        }
        let port = match tail {
            "" => None,
            _ => Some(parse_origin_port(tail.strip_prefix(':')?)?),
        };
        Some((host, port))
    } else if let Some((host, port_str)) = authority.split_once(':') {
        if host.is_empty() || port_str.contains(':') {
            return None;
        }
        Some((host, Some(parse_origin_port(port_str)?)))
    } else {
        Some((authority, None))
    }
}

fn parse_origin_port(raw: &str) -> Option<u16> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u16>().ok()
}

fn is_valid_https_host(host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    if host.starts_with('[') && host.ends_with(']') {
        return host[1..host.len() - 1]
            .parse::<std::net::Ipv6Addr>()
            .is_ok();
    }
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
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

fn valid_origin_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'/' | b'-'
                | b'.'
                | b'_'
                | b'~'
                | b'%'
                | b'!'
                | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b'='
                | b':'
                | b'@'
        )
}

/// Fetches an optional resource at `url`, returning `Ok(None)` ONLY on confirmed
/// HTTP 404 Not Found. Every other non-200 status (403, 500, 502, 503, ...),
/// redirect, timeout, TLS failure, or transport error returns `Err(...)`.
#[allow(clippy::too_many_arguments)]
pub fn get_bounded_optional(
    url: &str,
    path_label: &str,
    limit: u64,
    timeout: Duration,
    unavailable: &'static str,
    bounds: &'static str,
    allow_loopback_http: bool,
    dev_ca_bundle: Option<&Path>,
) -> Result<Option<Vec<u8>>> {
    validate_origin_url(url, allow_loopback_http)?;
    let named = |code, message: &str| refuse(code, format!("{path_label}: {message}"));
    let too_big = || refuse(bounds, format!("{path_label}: serve at most {limit} bytes"));

    let deadline = Deadline::after(timeout, path_label)?;
    let tls = if url.starts_with("https://") {
        build_tls_config(dev_ca_bundle, path_label, deadline)?
    } else {
        ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build()
    };
    let remaining = deadline.remaining(path_label)?;
    let config = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_global(Some(remaining))
        .timeout_connect(Some(remaining))
        .timeout_recv_response(Some(remaining))
        .timeout_recv_body(Some(remaining))
        .tls_config(tls)
        .build();
    let agent = config.new_agent();

    let mut response = agent
        .get(url)
        .call()
        .map_err(|err| map_error(err, path_label, unavailable))?;
    let status = response.status().as_u16();
    if (300..400).contains(&status) {
        return Err(named(
            "toolchain.origin-redirect",
            "configure the final origin URL directly",
        ));
    }
    if status == 404 {
        return Ok(None);
    }
    if status != 200 {
        return Err(named(
            unavailable,
            "serve this object from the configured origin and retry",
        ));
    }
    let mut expected_len: Option<u64> = None;
    for v in response.headers().get_all("content-length") {
        let raw = v.to_str().map_err(|_| {
            named(
                "toolchain.origin-truncated",
                "serve a valid decimal Content-Length header",
            )
        })?;
        let trimmed = raw.trim_matches(|c| matches!(c, ' ' | '\t'));
        if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
            return Err(named(
                "toolchain.origin-truncated",
                "serve a valid decimal Content-Length header",
            ));
        }
        let parsed = trimmed.parse::<u64>().map_err(|_| {
            named(
                "toolchain.origin-truncated",
                "serve a valid decimal Content-Length header",
            )
        })?;
        if let Some(prev) = expected_len {
            if prev != parsed {
                return Err(named(
                    "toolchain.origin-truncated",
                    "serve a single consistent Content-Length header",
                ));
            }
        } else {
            expected_len = Some(parsed);
        }
        if parsed > limit {
            return Err(too_big());
        }
    }

    let mut body = Vec::new();
    let read_res = response
        .body_mut()
        .as_reader()
        .take(limit.saturating_add(1))
        .read_to_end(&mut body);
    if let Err(err) = read_res {
        if let Some(ureq_err) = err.get_ref().and_then(|e| e.downcast_ref::<ureq::Error>()) {
            return Err(map_error_ref(ureq_err, path_label, unavailable));
        }
        if matches!(
            err.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            return Err(refuse(
                "toolchain.origin-timeout",
                format!(
                    "{path_label}: retry with an origin that can serve the requested object within the fetch deadline"
                ),
            ));
        }
        if err.kind() == std::io::ErrorKind::InvalidData {
            return Err(named(
                "toolchain.origin-tls",
                "use an origin with a TLS certificate trusted by this machine",
            ));
        }
        return Err(named(
            "toolchain.origin-truncated",
            "retry with an origin serving the complete object",
        ));
    }
    if body.len() as u64 > limit {
        return Err(too_big());
    }
    if expected_len.is_some_and(|exp| body.len() as u64 != exp) {
        return Err(named(
            "toolchain.origin-truncated",
            "retry with an origin serving the complete object",
        ));
    }
    Ok(Some(body))
}

/// Fetches `url` with URL policy enforcement at the single public entry,
/// strict redirect refusal, explicit socket/global timeout, zero proxy/PATH
/// dependence, and streaming byte bound `limit` enforced prior to full buffering.
#[allow(clippy::too_many_arguments)]
pub fn get_bounded(
    url: &str,
    path_label: &str,
    limit: u64,
    timeout: Duration,
    unavailable: &'static str,
    bounds: &'static str,
    allow_loopback_http: bool,
    dev_ca_bundle: Option<&Path>,
) -> Result<Vec<u8>> {
    get_bounded_optional(
        url,
        path_label,
        limit,
        timeout,
        unavailable,
        bounds,
        allow_loopback_http,
        dev_ca_bundle,
    )?
    .ok_or_else(|| {
        refuse(
            unavailable,
            format!("{path_label}: serve this object from the configured origin and retry"),
        )
    })
}

fn map_error(err: ureq::Error, path_label: &str, unavailable: &'static str) -> crate::Refusal {
    map_error_ref(&err, path_label, unavailable)
}

fn map_error_ref(err: &ureq::Error, path_label: &str, unavailable: &'static str) -> crate::Refusal {
    let named = |code, message: &str| refuse(code, format!("{path_label}: {message}"));
    match err {
        ureq::Error::Timeout(_) => refuse(
            "toolchain.origin-timeout",
            format!(
                "{path_label}: retry with an origin that can serve the requested object within the fetch deadline"
            ),
        ),
        ureq::Error::Tls(_) => named(
            "toolchain.origin-tls",
            "use an origin with a TLS certificate trusted by this machine",
        ),
        ureq::Error::Rustls(inner) => tls_client_refusal(inner, path_label),
        ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed
        | ureq::Error::ConnectProxyFailed(_) => named(
            "toolchain.origin-connection",
            "make the configured origin reachable and retry",
        ),
        ureq::Error::Io(io_err)
            if matches!(
                io_err.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) =>
        {
            refuse(
                "toolchain.origin-timeout",
                format!(
                    "{path_label}: retry with an origin that can serve the requested object within the fetch deadline"
                ),
            )
        }
        ureq::Error::Io(io_err)
            if matches!(
                io_err.kind(),
                std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::HostUnreachable
                    | std::io::ErrorKind::NetworkUnreachable
                    | std::io::ErrorKind::AddrNotAvailable
            ) =>
        {
            named(
                "toolchain.origin-connection",
                "make the configured origin reachable and retry",
            )
        }
        ureq::Error::Io(io_err) if io_err.kind() == std::io::ErrorKind::InvalidData => named(
            "toolchain.origin-tls",
            "use an origin with a TLS certificate trusted by this machine",
        ),
        ureq::Error::Io(_) | ureq::Error::BodyStalled | ureq::Error::Protocol(_) => named(
            "toolchain.origin-truncated",
            "retry with an origin serving the complete object",
        ),
        ureq::Error::BadUri(_) => named(
            "toolchain.origin-invalid",
            "configure a valid HTTPS origin URL",
        ),
        _ => named(
            unavailable,
            "serve this object from the configured origin and retry",
        ),
    }
}

/// The TLS client is built before any handshake (a refused certificate arrives as `Io`), and
/// building it fails with the payload kept in the reason.
fn tls_client_refusal(err: &rustls::Error, path_label: &str) -> crate::Refusal {
    #[cfg(target_os = "linux")]
    if let rustls::Error::General(text) = err {
        // The platform verifier loads the certificates `SSL_CERT_FILE` and `SSL_CERT_DIR`
        // name, or the system store's when neither is set, and refuses an empty store.
        if text.starts_with("No CA certificates were loaded") {
            let file = std::env::var_os("SSL_CERT_FILE").is_some();
            let dirs = std::env::var_os("SSL_CERT_DIR").is_some_and(|dirs| {
                std::env::split_paths(&dirs).any(|dir| !dir.as_os_str().is_empty())
            });
            let named: Vec<_> = [("SSL_CERT_FILE", file), ("SSL_CERT_DIR", dirs)]
                .into_iter()
                .filter_map(|(name, set)| set.then_some(name))
                .collect();
            let reason =
                format!("{path_label}: this machine's TLS trust store did not load: {err}");
            return ca_refusal("toolchain.origin-tls", reason, &trust_store_remedy(&named));
        }
    }
    let reason = format!("{path_label}: the TLS client could not be built: {err}");
    ca_refusal(
        "toolchain.origin-tls",
        reason,
        "repair this machine's TLS configuration and retry",
    )
}

/// What clears a Linux trust store that loaded no certificate, given the variables that chose it.
#[cfg(target_os = "linux")]
fn trust_store_remedy(set: &[&str]) -> String {
    match set {
        [] => {
            "install this machine's CA certificates, or set SSL_CERT_FILE to a readable PEM bundle"
                .to_owned()
        }
        [one] => {
            format!("point {one} at readable PEM certificates, or unset it to use the system store")
        }
        _ => format!(
            "point {} at readable PEM certificates, or unset them to use the system store",
            set.join(" and ")
        ),
    }
}

impl Deadline {
    fn after(timeout: Duration, path_label: &str) -> Result<Self> {
        Instant::now()
            .checked_add(timeout)
            .map(Self)
            .ok_or_else(|| {
                refuse(
                    "toolchain.origin-timeout",
                    format!("{path_label}: configure a fetch timeout that fits in the host clock"),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_overflow_refuses_without_panicking() {
        let err = get_bounded_optional(
            "https://127.0.0.1:1/stream/head.json",
            "stream/head.json",
            1024,
            Duration::MAX,
            "toolchain.origin-unavailable",
            "toolchain.origin-bounds",
            false,
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, "toolchain.origin-timeout", "{err}");
        assert!(err.reason.contains("stream/head.json"), "{err}");
    }

    /// A Linux trust store that loaded nothing names the variables that chose it, or none.
    #[cfg(target_os = "linux")]
    #[test]
    fn trust_store_remedy_names_the_variables_that_chose_the_store() {
        let none = trust_store_remedy(&[]);
        assert!(
            none.starts_with("install this machine's CA certificates"),
            "{none}"
        );
        assert!(!none.contains("SSL_CERT_DIR"), "{none}");
        let file = trust_store_remedy(&["SSL_CERT_FILE"]);
        assert_eq!(
            file,
            "point SSL_CERT_FILE at readable PEM certificates, or unset it to use the system store"
        );
        let both = trust_store_remedy(&["SSL_CERT_FILE", "SSL_CERT_DIR"]);
        assert!(
            both.starts_with("point SSL_CERT_FILE and SSL_CERT_DIR at")
                && both.contains("unset them"),
            "{both}"
        );
    }

    /// The reader itself returns by the deadline, so a FIFO leaves no thread behind it.
    #[test]
    fn ca_bundle_fifo_reader_returns_by_its_deadline() {
        let folder = tempfile::tempdir().unwrap();
        let fifo = folder.path().join("ca.pem");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        let read = |fifo: PathBuf| {
            let (send, receive) = std::sync::mpsc::channel();
            let deadline = Deadline(Instant::now() + Duration::from_millis(200));
            thread::spawn(move || send.send(read_ca_bundle(&fifo, "ca", "fix", deadline)));
            let read = receive.recv_timeout(Duration::from_secs(5));
            read.expect("the CA bundle reader outlived its deadline")
                .unwrap_err()
        };
        let empty = read(fifo.clone());
        assert_eq!(empty.code, "toolchain.origin-tls", "{empty}");
        assert_eq!(empty.reason, "ca: it holds no PEM certificate");
        assert_eq!(empty.remedy.as_deref(), Some("fix"));
        let flags = OFlags::RDWR | OFlags::NONBLOCK;
        let _writer = rustix::fs::open(&fifo, flags, Mode::empty()).unwrap();
        let silent = read(fifo);
        assert_eq!(silent.code, "toolchain.origin-timeout", "{silent}");
    }
}
