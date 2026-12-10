//! Android hybrid HTTP transport queue, header framing, abort draining, and launch preloads
//! (`LLP 1240.001` D4, `LLP 1240.002` D1–D2).
use exact_engine_api::FailureKind;
use exact_loader::{Exchange, Request, Transport};
use exact_plan::launch_set::LaunchSet;
use exact_plan::Plan;
use std::collections::BTreeMap;

/// Outbound HTTP request emitted by the engine loader for Android's transport, with the
/// headers and body the source declares (a JSON body, an API's content type).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingHttp {
    pub id: u64,
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub(crate) struct QueueTransport {
    next_id: u64,
    pub(crate) exchanges: BTreeMap<u64, Exchange>,
    pub(crate) started: Vec<PendingHttp>,
    pub(crate) aborted: Vec<u64>,
}

impl QueueTransport {
    pub(crate) fn new() -> Self {
        Self {
            next_id: 1,
            exchanges: BTreeMap::new(),
            started: Vec::new(),
            aborted: Vec::new(),
        }
    }
}

impl Transport for QueueTransport {
    fn start(&mut self, exchange: Exchange, request: &Request) {
        let id = self.next_id;
        self.next_id += 1;
        self.exchanges.insert(id, exchange);
        self.started.push(PendingHttp {
            id,
            method: request.method.clone(),
            url: request.url.clone(),
            headers: request.headers.clone(),
            body: request.body.clone(),
        });
    }

    fn abort(&mut self, exchange: &Exchange) {
        let ticket = exchange.info().ticket;
        if let Some((&id, _)) = self
            .exchanges
            .iter()
            .find(|(_, ex)| ex.info().ticket == ticket)
        {
            self.exchanges.remove(&id);
            let before = self.started.len();
            self.started.retain(|p| p.id != id);
            // Only emit an abort to Kotlin if the request was already dispatched past `started`.
            if self.started.len() == before {
                self.aborted.push(id);
            }
        }
    }
}

#[inline]
fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

/// Frame requests for the Android transport in one buffer `ExactActivity` reads: a count,
/// then per request its id, method, URL, headers and body, little-endian, strings and the
/// body each prefixed with their byte length. A count or length past `u32` is refused by
/// name, never truncated.
pub fn encode_http_requests(requests: &[PendingHttp]) -> Result<Vec<u8>, String> {
    fn framed(buf: &mut Vec<u8>, what: &str, len: usize) -> Result<(), String> {
        let n = u32::try_from(len).map_err(|_| format!("http.frame-overflow: {what} is {len}"))?;
        push_u32(buf, n);
        Ok(())
    }
    let mut buf = Vec::new();
    framed(&mut buf, "the request count", requests.len())?;
    for r in requests {
        push_u64(&mut buf, r.id);
        for (what, text) in [("a method", &r.method), ("a URL", &r.url)] {
            framed(&mut buf, what, text.len())?;
            buf.extend_from_slice(text.as_bytes());
        }
        framed(&mut buf, "a header count", r.headers.len())?;
        for (name, value) in &r.headers {
            for text in [name, value] {
                framed(&mut buf, "a header", text.len())?;
                buf.extend_from_slice(text.as_bytes());
            }
        }
        framed(&mut buf, "a body", r.body.len())?;
        buf.extend_from_slice(&r.body);
    }
    Ok(buf)
}

/// Decode a little-endian framed response header block (`count: u32`, followed by `count` pairs
/// of `(name_len: u32, name_utf8, val_len: u32, val_utf8)`) sent across JNI (`LLP 1240.001` D4).
pub fn decode_http_headers(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut at = 0usize;
    let read_u32 = |pos: &mut usize| -> Result<u32, String> {
        let slice = bytes
            .get(*pos..*pos + 4)
            .ok_or_else(|| "http.header-frame: truncated length".to_owned())?;
        *pos += 4;
        Ok(u32::from_le_bytes(slice.try_into().unwrap()))
    };
    let read_str = |pos: &mut usize| -> Result<String, String> {
        let len = read_u32(pos)? as usize;
        let slice = bytes
            .get(*pos..*pos + len)
            .ok_or_else(|| "http.header-frame: truncated string".to_owned())?;
        *pos += len;
        std::str::from_utf8(slice)
            .map(str::to_owned)
            .map_err(|_| "http.header-frame: invalid UTF-8".to_owned())
    };
    let count = read_u32(&mut at)? as usize;
    if count > 256 {
        return Err(format!(
            "http.header-frame: header count {count} exceeds 256"
        ));
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let name = read_str(&mut at)?;
        let value = read_str(&mut at)?;
        out.push((name, value));
    }
    if at != bytes.len() {
        return Err("http.header-frame: trailing bytes".into());
    }
    Ok(out)
}

/// Encode response headers in the exact wire format `decode_http_headers` accepts.
pub fn encode_http_headers(headers: &[(String, String)]) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let count = u32::try_from(headers.len())
        .map_err(|_| format!("http.header-frame: count {} overflows u32", headers.len()))?;
    push_u32(&mut buf, count);
    for (name, value) in headers {
        for text in [name, value] {
            let len = u32::try_from(text.len())
                .map_err(|_| format!("http.header-frame: length {} overflows u32", text.len()))?;
            push_u32(&mut buf, len);
            buf.extend_from_slice(text.as_bytes());
        }
    }
    Ok(buf)
}

/// Map JNI failure kind integer (`0 = Network`, `1 = Refused`, `2 = Timeout`) matching Apple's
/// `exact_carrier_failure` (`LLP 1240.001` D4).
pub fn failure_kind_from_wire(kind: u32) -> FailureKind {
    match kind {
        1 => FailureKind::Refused,
        2 => FailureKind::Timeout,
        _ => FailureKind::Network,
    }
}

/// Whether a bare preload stands in for a request: a GET whose only header is the
/// `Accept: application/json` every bare-URL preload sends. Retained for legacy callers;
/// full header/body-preserving preloads use [`launch_requests`].
pub fn preload_stands_in(method: &str, headers: &[(String, String)]) -> bool {
    let accept = |(name, value): &(String, String)| {
        name.eq_ignore_ascii_case("accept") && value == "application/json"
    };
    method.eq_ignore_ascii_case("GET") && headers.iter().all(accept)
}

/// Derive bare unconditional launch `GET` URLs directly from a compiled plan before boot.
pub fn launch_urls(plan_bytes: &[u8], url: &str) -> Vec<String> {
    let Ok(plan) = Plan::decode(plan_bytes) else {
        return Vec::new();
    };
    let set = LaunchSet::derive(&plan);
    let mut out = Vec::new();
    for row in &set.rows {
        if let Some(req) = exact_loader::launch::resolve(&plan, row, url) {
            if req.body.is_empty()
                && preload_stands_in(&req.method, &req.headers)
                && !out.contains(&req.url)
            {
                out.push(req.url);
            }
        }
    }
    out
}

/// Derive full header- and body-preserving launch requests (`GET` and verified read-only GraphQL
/// `POST`, honoring route guards) from an encoded plan (`LLP 1240.002` D1–D2).
pub fn launch_requests(plan_bytes: &[u8], url: &str) -> Vec<PendingHttp> {
    let mut out = Vec::new();
    for (idx, req) in exact_loader::launch::requests(plan_bytes, url)
        .into_iter()
        .enumerate()
    {
        if req.method != "GET" && req.method != "POST" {
            continue;
        }
        out.push(PendingHttp {
            id: (idx + 1) as u64,
            method: req.method,
            url: req.url,
            headers: req.headers,
            body: req.body,
        });
    }
    out
}
