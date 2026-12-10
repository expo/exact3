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
    pub swr_ms: Time,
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
}

impl Cache {
    pub(crate) fn new(cap_bytes: usize) -> Self {
        Self {
            cap_bytes,
            used_bytes: 0,
            clock_seq: 0,
            entries: BTreeMap::new(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.used_bytes = 0;
    }

    #[cfg(test)]
    pub(crate) fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn invalidate_url(&mut self, url: &str) {
        let mut removed_bytes = 0usize;
        self.entries.retain(|k, v| {
            if k.url == url {
                removed_bytes = removed_bytes.saturating_add(v.bytes);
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
        let Some(origin) = origin_of(request_url) else {
            return;
        };
        for (name, value) in response_headers {
            if name.eq_ignore_ascii_case("location")
                || name.eq_ignore_ascii_case("content-location")
            {
                let trimmed = value.trim();
                if origin_of(trimmed) == Some(origin) {
                    self.invalidate_url(trimmed);
                }
            }
        }
    }

    pub(crate) fn remove(&mut self, key: &CanonicalKey) {
        if let Some(old) = self.entries.remove(key) {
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
            self.clock_seq = self.clock_seq.saturating_add(1);
            entry.touched = self.clock_seq;
            return Lookup::Fresh(entry.reply.clone(), entry.at);
        }
        let mr = entry.must_revalidate && !ignore_must_revalidate_seed;
        let in_swr = !entry.no_cache
            && !mr
            && entry.swr_ms > 0
            && elapsed.is_some_and(|e| e < entry.fresh_ms.saturating_add(entry.swr_ms));
        if in_swr {
            self.clock_seq = self.clock_seq.saturating_add(1);
            entry.touched = self.clock_seq;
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
        allow_non_cacheable_status_seed: bool,
        ignore_age_seed: bool,
        allow_vary_star_seed: bool,
        unbounded_store_seed: bool,
    ) {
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

        let fresh_ms = if d.no_cache {
            if !has_validator {
                return;
            }
            0
        } else if let Some(max_age_ms) = d.max_age_ms {
            if max_age_ms == 0 && !has_validator {
                return;
            }
            let age_ms = if ignore_age_seed {
                0
            } else {
                parse_age_ms(headers)
            };
            max_age_ms.saturating_sub(age_ms)
        } else {
            if !has_validator {
                return;
            }
            0
        };
        if fresh_ms == 0 && !has_validator && d.swr_ms == 0 {
            return;
        }

        let bytes = entry_bytes(body, headers);
        if !unbounded_store_seed {
            if self.cap_bytes == 0 || bytes > self.cap_bytes {
                return;
            }
            while self.used_bytes.saturating_add(bytes) > self.cap_bytes {
                let Some(oldest_key) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, v)| v.touched)
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                self.remove(&oldest_key);
            }
        }
        self.clock_seq = self.clock_seq.saturating_add(1);
        let swr_ms = if d.no_cache { 0 } else { d.swr_ms };
        self.used_bytes = self.used_bytes.saturating_add(bytes);
        self.entries.insert(
            key,
            Stored {
                reply: reply.clone(),
                at,
                fresh_ms,
                swr_ms,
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

fn origin_of(url: &str) -> Option<&str> {
    let sep = url.find("://")?;
    let rest = &url[sep + 3..];
    let end = rest.find('/').unwrap_or(rest.len());
    (end > 0).then(|| &url[..sep + 3 + end])
}
