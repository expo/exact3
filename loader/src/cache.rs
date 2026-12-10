//! RFC 9111 private HTTP cache with conditional `304`, `Age`, `Vary: *`, `stale-while-revalidate`,
//! and byte-bounded LRU eviction (`LLP 1240.001` D2). `#![no_std]` + `alloc` only.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::Time;
use alloc::collections::BTreeMap;
use exact_engine_api::Reply;

/// Default in-memory HTTP cache cap (8 MiB).
pub const DEFAULT_CACHE_BYTES: usize = 8 * 1024 * 1024;

/// Canonical private key over method, URL, ASCII-lowercased/OWS-trimmed/merged/sorted
/// non-conditional request headers, and optional SHA-256 body digest for read-only `POST`
/// (`LLP 1240.001` D2, `LLP 1240.004` D1).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct CanonicalKey {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body_sha256: Option<[u8; 32]>,
}

impl CanonicalKey {
    pub(crate) fn new(
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
        hash_body: bool,
    ) -> Self {
        let mut merged: BTreeMap<String, String> = BTreeMap::new();
        for (name, value) in headers {
            let lower = name.trim().to_ascii_lowercase();
            // Conditional validators belong to wire revalidation, never to cache/coalescing identity.
            if lower == "if-none-match" || lower == "if-modified-since" {
                continue;
            }
            let val = value.trim_matches(|c| matches!(c, ' ' | '\t'));
            merged
                .entry(lower)
                .and_modify(|existing| {
                    existing.push_str(", ");
                    existing.push_str(val);
                })
                .or_insert_with(|| val.into());
        }
        Self {
            method: method.into(),
            url: url.into(),
            headers: merged.into_iter().collect(),
            body_sha256: (hash_body && !body.is_empty()).then(|| crate::exls::sha256_bytes(body)),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Stored {
    pub reply: Reply,
    pub at: Time,
    pub fresh_ms: Time,
    pub stale_until_ms: Time,
    pub must_revalidate: bool,
    pub no_cache: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub bytes: usize,
    pub touched: u64,
}

impl Stored {
    pub(crate) fn has_validator(&self) -> bool {
        self.etag.is_some() || self.last_modified.is_some()
    }
}

pub(crate) enum Lookup {
    Fresh(Reply, Time),
    StaleWhileRevalidate {
        reply: Reply,
        at: Time,
        stored: Stored,
    },
    Revalidate(Stored),
    Miss,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Directives {
    pub no_store: bool,
    pub no_cache: bool,
    pub must_revalidate: bool,
    pub max_age_ms: Option<Time>,
    pub swr_ms: Time,
    pub vary_star: bool,
}

pub(crate) struct Cache {
    cap_bytes: usize,
    used_bytes: usize,
    clock_seq: u64,
    entries: BTreeMap<CanonicalKey, Stored>,
    /// Recency index (`touched` monotonic stamp -> `CanonicalKey`) so LRU victim selection is
    /// `O(log N)` per evicted entry instead of scanning all remaining entries (`O(N^2)`).
    recency: BTreeMap<u64, CanonicalKey>,
    /// Highest `generation` (`wire_id`) published for each key so an older out-of-order flight
    /// cannot overwrite or evict a newer flight's cache publication.
    published_gen: BTreeMap<CanonicalKey, u64>,
    #[cfg(test)]
    eviction_steps: usize,
}

impl Cache {
    pub(crate) fn new(cap_bytes: usize) -> Self {
        Self {
            cap_bytes,
            used_bytes: 0,
            clock_seq: 0,
            entries: BTreeMap::new(),
            recency: BTreeMap::new(),
            published_gen: BTreeMap::new(),
            #[cfg(test)]
            eviction_steps: 0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.recency.clear();
        self.published_gen.clear();
        self.used_bytes = 0;
    }

    #[cfg(any(debug_assertions, test))]
    pub(crate) fn assert_invariants(&self) {
        assert_eq!(
            self.entries.len(),
            self.recency.len(),
            "cache entries and recency index diverged"
        );
        let mut sum = 0usize;
        for (k, v) in &self.entries {
            sum = sum.saturating_add(v.bytes);
            assert_eq!(
                self.recency.get(&v.touched),
                Some(k),
                "recency index missing or mismatched for cached entry"
            );
        }
        assert_eq!(sum, self.used_bytes, "cache used_bytes diverged");
    }

    #[cfg(test)]
    pub(crate) fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(crate) fn eviction_steps(&self) -> usize {
        self.eviction_steps
    }

    #[cfg(test)]
    pub(crate) fn reset_eviction_steps(&mut self) {
        self.eviction_steps = 0;
    }

    pub(crate) fn invalidate_url(&mut self, url: &str) {
        let target_norm = normalize_http_url(url);
        let mut removed_bytes = 0usize;
        let recency = &mut self.recency;
        self.entries.retain(|k, v| {
            let matched = k.url == url
                || target_norm
                    .as_deref()
                    .is_some_and(|t| normalize_http_url(&k.url).as_deref() == Some(t));
            if matched {
                removed_bytes = removed_bytes.saturating_add(v.bytes);
                recency.remove(&v.touched);
                false
            } else {
                true
            }
        });
        self.used_bytes = self.used_bytes.saturating_sub(removed_bytes);
    }

    pub(crate) fn invalidate_related(
        &mut self,
        request_url: &str,
        response_headers: &[(String, String)],
    ) {
        self.invalidate_url(request_url);
        let Some(base) = ParsedUrl::parse(request_url) else {
            return;
        };
        let base_origin = base.normalized_origin();
        for (name, value) in response_headers {
            if name.eq_ignore_ascii_case("location")
                || name.eq_ignore_ascii_case("content-location")
            {
                let trimmed = value.trim();
                if let Some(resolved) = resolve_uri_reference(&base, trimmed) {
                    if resolved.normalized_origin() == base_origin {
                        self.invalidate_url(&resolved.normalized_url());
                    }
                }
            }
        }
    }

    pub(crate) fn remove(&mut self, key: &CanonicalKey) {
        if let Some(old) = self.entries.remove(key) {
            self.recency.remove(&old.touched);
            self.used_bytes = self.used_bytes.saturating_sub(old.bytes);
        }
    }

    pub(crate) fn lookup(
        &mut self,
        key: &CanonicalKey,
        now: Time,
        serve_stale_seed: bool,
        ignore_must_revalidate_seed: bool,
    ) -> Lookup {
        let Some(entry) = self.entries.get_mut(key) else {
            return Lookup::Miss;
        };
        let elapsed = now.checked_sub(entry.at);
        let fresh =
            (!entry.no_cache && elapsed.is_some_and(|e| e < entry.fresh_ms)) || serve_stale_seed;
        if fresh {
            let old_touched = entry.touched;
            self.clock_seq = self.clock_seq.saturating_add(1);
            entry.touched = self.clock_seq;
            self.recency.remove(&old_touched);
            self.recency.insert(self.clock_seq, key.clone());
            return Lookup::Fresh(entry.reply.clone(), entry.at);
        }
        let mr = entry.must_revalidate && !ignore_must_revalidate_seed;
        let in_swr = !entry.no_cache
            && !mr
            && entry.stale_until_ms > entry.at
            && now >= entry.at
            && now < entry.stale_until_ms;
        if in_swr {
            let old_touched = entry.touched;
            self.clock_seq = self.clock_seq.saturating_add(1);
            entry.touched = self.clock_seq;
            self.recency.remove(&old_touched);
            self.recency.insert(self.clock_seq, key.clone());
            return Lookup::StaleWhileRevalidate {
                reply: entry.reply.clone(),
                at: entry.at,
                stored: entry.clone(),
            };
        }
        if entry.has_validator() {
            return Lookup::Revalidate(entry.clone());
        }
        Lookup::Miss
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn store(
        &mut self,
        key: CanonicalKey,
        reply: &Reply,
        at: Time,
        generation: u64,
        allow_non_cacheable_status_seed: bool,
        ignore_age_seed: bool,
        allow_vary_star_seed: bool,
        unbounded_store_seed: bool,
    ) {
        // Ignore stale completions from flights started earlier than an already-published entry.
        if self
            .published_gen
            .get(&key)
            .is_some_and(|&published| generation < published)
        {
            return;
        }
        self.published_gen.insert(key.clone(), generation);
        self.remove(&key);
        let Reply::Response {
            status,
            headers,
            body,
        } = reply
        else {
            return;
        };
        let is_post = key.method == "POST";
        let status_ok = if is_post {
            matches!(*status, 200 | 203)
        } else {
            cacheable_status(*status)
        };
        if !allow_non_cacheable_status_seed && !status_ok {
            return;
        }
        let d = parse_directives(headers);
        if d.no_store || (d.vary_star && !allow_vary_star_seed) {
            return;
        }
        let etag = first_header(headers, "etag");
        let last_modified = first_header(headers, "last-modified");
        let has_validator = etag.is_some() || last_modified.is_some();

        let age_ms = if ignore_age_seed {
            0
        } else {
            parse_age_ms(headers)
        };
        let (fresh_ms, stale_remaining_ms) = if d.no_cache {
            if !has_validator {
                return;
            }
            (0, 0)
        } else if let Some(max_age_ms) = d.max_age_ms {
            if max_age_ms == 0 && !has_validator {
                return;
            }
            let fresh = max_age_ms.saturating_sub(age_ms);
            let stale_rem = if d.swr_ms == 0 {
                0
            } else {
                max_age_ms.saturating_add(d.swr_ms).saturating_sub(age_ms)
            };
            (fresh, stale_rem)
        } else {
            if !has_validator {
                return;
            }
            (0, 0)
        };
        let stale_until_ms = if stale_remaining_ms > 0 {
            at.saturating_add(stale_remaining_ms)
        } else {
            at
        };
        if fresh_ms == 0 && (d.must_revalidate || stale_remaining_ms == 0) && !has_validator {
            return;
        }

        let bytes = entry_bytes(body, headers);
        if !unbounded_store_seed {
            if self.cap_bytes == 0 || bytes > self.cap_bytes {
                return;
            }
            while self.used_bytes.saturating_add(bytes) > self.cap_bytes {
                let Some((_, oldest_key)) = self.recency.pop_first() else {
                    break;
                };
                #[cfg(test)]
                {
                    self.eviction_steps += 1;
                }
                if let Some(old) = self.entries.remove(&oldest_key) {
                    self.used_bytes = self.used_bytes.saturating_sub(old.bytes);
                }
            }
        }
        self.clock_seq = self.clock_seq.saturating_add(1);
        self.used_bytes = self.used_bytes.saturating_add(bytes);
        self.recency.insert(self.clock_seq, key.clone());
        self.entries.insert(
            key,
            Stored {
                reply: reply.clone(),
                at,
                fresh_ms,
                stale_until_ms,
                must_revalidate: d.must_revalidate,
                no_cache: d.no_cache,
                etag,
                last_modified,
                bytes,
                touched: self.clock_seq,
            },
        );
    }
}

/// RFC 9111 §3 heuristically cacheable complete statuses (explicitly excludes `206 Partial Content`).
pub(crate) fn cacheable_status(status: u16) -> bool {
    matches!(
        status,
        200 | 203 | 204 | 300 | 301 | 404 | 405 | 410 | 414 | 501
    )
}

/// Merge a `304 Not Modified` reply onto a stored `2xx` reply per RFC 9111 §3.2.
/// Replaces any header present in `not_modified_headers` and drops stale `Age` unless refreshed.
pub(crate) fn merge_304(
    stored: &Stored,
    not_modified_headers: &[(String, String)],
    keep_stale_age_seed: bool,
) -> Reply {
    let Reply::Response {
        status,
        headers: old_headers,
        body,
    } = &stored.reply
    else {
        return stored.reply.clone();
    };
    let mut merged: Vec<(String, String)> = old_headers
        .iter()
        .filter(|(k, _)| {
            if !keep_stale_age_seed && k.eq_ignore_ascii_case("age") {
                return false;
            }
            !not_modified_headers
                .iter()
                .any(|(nk, _)| nk.eq_ignore_ascii_case(k))
        })
        .cloned()
        .collect();
    merged.extend(not_modified_headers.iter().cloned());
    Reply::Response {
        status: *status,
        headers: merged,
        body: body.clone(),
    }
}

pub(crate) fn attach_validators(headers: &mut Vec<(String, String)>, stored: &Stored) {
    if let Some(etag) = &stored.etag {
        if !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("if-none-match"))
        {
            headers.push(("If-None-Match".into(), etag.clone()));
        }
    }
    if let Some(lm) = &stored.last_modified {
        if !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("if-modified-since"))
        {
            headers.push(("If-Modified-Since".into(), lm.clone()));
        }
    }
}

/// Strictly parse RFC 9111 §1.2.2 `delta-seconds = 1*DIGIT` in milliseconds.
fn parse_delta_seconds_ms(raw: &str) -> Option<Time> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<u64>().ok().map(|s| s.saturating_mul(1000))
}

fn parse_age_ms(headers: &[(String, String)]) -> Time {
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("age") {
            if let Some(ms) = parse_delta_seconds_ms(v) {
                return ms;
            }
        }
    }
    0
}

fn first_header(headers: &[(String, String)], target: &str) -> Option<String> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(target))
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

pub(crate) fn parse_directives(headers: &[(String, String)]) -> Directives {
    let mut d = Directives::default();
    let mut duplicate_max_age = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("vary") {
            for tok in value.split(',').map(str::trim) {
                if tok == "*" {
                    d.vary_star = true;
                }
            }
            continue;
        }
        if !name.eq_ignore_ascii_case("cache-control") {
            continue;
        }
        for directive in value.split(',').map(str::trim) {
            if directive.eq_ignore_ascii_case("no-store") {
                d.no_store = true;
            } else if directive.eq_ignore_ascii_case("no-cache") {
                d.no_cache = true;
            } else if directive.eq_ignore_ascii_case("must-revalidate") {
                d.must_revalidate = true;
            } else if let Some((k, v)) = directive.split_once('=') {
                let k = k.trim();
                if k.eq_ignore_ascii_case("max-age") {
                    if d.max_age_ms.is_some() || duplicate_max_age {
                        d.max_age_ms = None;
                        duplicate_max_age = true;
                    } else if let Some(ms) = parse_delta_seconds_ms(v) {
                        d.max_age_ms = Some(ms);
                    } else {
                        d.max_age_ms = None;
                        duplicate_max_age = true;
                    }
                } else if k.eq_ignore_ascii_case("stale-while-revalidate") {
                    if let Some(ms) = parse_delta_seconds_ms(v) {
                        d.swr_ms = ms;
                    }
                } else if k.eq_ignore_ascii_case("no-cache") {
                    d.no_cache = true;
                }
            }
        }
    }
    d
}

fn entry_bytes(body: &[u8], headers: &[(String, String)]) -> usize {
    headers.iter().fold(body.len(), |acc, (k, v)| {
        acc.saturating_add(k.len() + v.len())
    })
}

struct ParsedUrl {
    scheme: String,
    host: String,
    port: Option<u16>,
    path: String,
    query: Option<String>,
}

impl ParsedUrl {
    fn parse(raw: &str) -> Option<Self> {
        let (scheme_raw, after_scheme) = raw.split_once("://")?;
        if !scheme_raw.eq_ignore_ascii_case("http") && !scheme_raw.eq_ignore_ascii_case("https") {
            return None;
        }
        let scheme = scheme_raw.to_ascii_lowercase();
        let auth_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..auth_end];
        let (host, port) = parse_authority(authority, &scheme)?;
        let rest = &after_scheme[auth_end..];
        let without_frag = rest.split('#').next().unwrap_or("");
        let (raw_path, query) = match without_frag.split_once('?') {
            Some((p, q)) => (p, Some(q.to_owned())),
            None => (without_frag, None),
        };
        let path = if raw_path.is_empty() {
            "/".to_owned()
        } else {
            remove_dot_segments(raw_path)
        };
        Some(Self {
            scheme,
            host,
            port,
            path,
            query,
        })
    }

    fn normalized_origin(&self) -> (String, String, u16) {
        let port = self.port.unwrap_or_else(|| default_port(&self.scheme));
        (self.scheme.clone(), self.host.clone(), port)
    }

    fn normalized_url(&self) -> String {
        let mut out = String::new();
        out.push_str(&self.scheme);
        out.push_str("://");
        if self.host.contains(':') {
            out.push('[');
            out.push_str(&self.host);
            out.push(']');
        } else {
            out.push_str(&self.host);
        }
        if let Some(p) = self.port {
            if p != default_port(&self.scheme) {
                out.push(':');
                out.push_str(&format!("{p}"));
            }
        }
        out.push_str(&self.path);
        if let Some(q) = &self.query {
            out.push('?');
            out.push_str(q);
        }
        out
    }
}

fn default_port(scheme: &str) -> u16 {
    if scheme == "https" {
        443
    } else {
        80
    }
}

fn parse_authority(authority: &str, scheme: &str) -> Option<(String, Option<u16>)> {
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if host_port.is_empty() {
        return None;
    }
    let (raw_host, raw_port) = if let Some(rest) = host_port.strip_prefix('[') {
        let (ipv6, after) = rest.split_once(']')?;
        if ipv6.is_empty() {
            return None;
        }
        let port = if after.is_empty() {
            None
        } else if let Some(p) = after.strip_prefix(':') {
            Some(p)
        } else {
            return None;
        };
        (ipv6, port)
    } else if let Some((h, p)) = host_port.split_once(':') {
        if h.is_empty() {
            return None;
        }
        (h, Some(p))
    } else {
        (host_port, None)
    };
    let port = match raw_port {
        None | Some("") => None,
        Some(p) => {
            if !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let n = p.parse::<u16>().ok()?;
            (n != default_port(scheme)).then_some(n)
        }
    };
    Some((raw_host.to_ascii_lowercase(), port))
}

fn normalize_http_url(url: &str) -> Option<String> {
    ParsedUrl::parse(url).map(|u| u.normalized_url())
}

/// Resolve an RFC 3986 §5.2 URI reference (absolute, scheme-relative, root-relative,
/// path-relative, query-only, or empty) against `base`.
fn resolve_uri_reference(base: &ParsedUrl, reference: &str) -> Option<ParsedUrl> {
    if reference.is_empty() {
        return Some(ParsedUrl {
            scheme: base.scheme.clone(),
            host: base.host.clone(),
            port: base.port,
            path: base.path.clone(),
            query: base.query.clone(),
        });
    }
    if let Some(after) = reference.strip_prefix("//") {
        return ParsedUrl::parse(&format!("{}://{after}", base.scheme));
    }
    // Absolute URI with explicit scheme (`scheme ":" ...`).
    if let Some((scheme_part, _)) = reference.split_once(':') {
        let mut bytes = scheme_part.bytes();
        let valid_scheme = bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
            && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
        if valid_scheme {
            return ParsedUrl::parse(reference);
        }
    }
    let without_frag = reference.split('#').next().unwrap_or("");
    if without_frag.is_empty() {
        return Some(ParsedUrl {
            scheme: base.scheme.clone(),
            host: base.host.clone(),
            port: base.port,
            path: base.path.clone(),
            query: base.query.clone(),
        });
    }
    if let Some(q) = without_frag.strip_prefix('?') {
        return Some(ParsedUrl {
            scheme: base.scheme.clone(),
            host: base.host.clone(),
            port: base.port,
            path: base.path.clone(),
            query: Some(q.to_owned()),
        });
    }
    let (ref_path, query) = match without_frag.split_once('?') {
        Some((p, q)) => (p, Some(q.to_owned())),
        None => (without_frag, None),
    };
    let merged = if ref_path.starts_with('/') {
        remove_dot_segments(ref_path)
    } else if ref_path.is_empty() {
        base.path.clone()
    } else {
        let base_dir = match base.path.rfind('/') {
            Some(idx) => &base.path[..=idx],
            None => "/",
        };
        remove_dot_segments(&format!("{base_dir}{ref_path}"))
    };
    Some(ParsedUrl {
        scheme: base.scheme.clone(),
        host: base.host.clone(),
        port: base.port,
        path: merged,
        query,
    })
}

/// RFC 3986 §5.2.4 `remove_dot_segments` for HTTP absolute paths.
fn remove_dot_segments(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    let mut trailing_slash = path.ends_with('/');
    for seg in trimmed.split('/') {
        match seg {
            "" => {
                trailing_slash = true;
            }
            "." => {
                trailing_slash = true;
            }
            ".." => {
                segments.pop();
                trailing_slash = true;
            }
            other => {
                segments.push(other);
                trailing_slash = false;
            }
        }
    }
    let mut out = String::from("/");
    for (i, seg) in segments.iter().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(seg);
    }
    if trailing_slash && out.len() > 1 {
        out.push('/');
    }
    out
}
