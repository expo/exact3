//! What the host carries for the account door (LLP 1172.009 E5): the system sign-in sheet and
//! every HTTP request, each answered once through a completion that lands in the origin's inbox
//! and wakes the host. Nothing here runs on the pumping thread: a sheet answers on the host's
//! main thread, a request on the carrier's own, and a token request waits for its answer on a
//! thread of its own, with no lease of the credential store held while it waits.
use exact_apple_auth::SheetEnd;
use exact_auth_door::{DoorCapability, Exchanged, RefreshTicket, Refreshing, SignInTicket};
use exact_auth_oauth::{AuthError, TokenResponse, TokenTransport};
use exact_engine_api::{FailureKind, Reply};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{mpsc, Arc, Mutex};
use std::{fmt, time::Duration};
use url::Url;

/// How long a token request waits for its carrier's answer before it fails as unsent.
pub const TOKEN_WAIT: Duration = Duration::from_secs(60);

/// One HTTP request as it leaves, its credentials filled. Its `Debug` names no header value.
pub struct Request {
    /// What [`Carrier::cancel`] names it by: never 0, and never another request's.
    pub id: u64,
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<_> = self.headers.iter().map(|(name, _)| name).collect();
        f.debug_struct("Request")
            .field("id", &self.id)
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &names)
            .field("body", &self.body.len())
            .finish()
    }
}

/// What the carrier heard: the server's status, headers and body, or why there was no answer.
/// A redirect is an answer like any other: the carrier never follows one.
#[derive(Debug)]
pub enum Answer {
    Response {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    Failed {
        kind: FailureKind,
        message: String,
    },
}

impl Answer {
    pub(crate) fn reply(self) -> Reply {
        match self {
            Answer::Response {
                status,
                headers,
                body,
            } => Reply::Response {
                status,
                headers,
                body,
            },
            Answer::Failed { kind, message } => Reply::Failed { kind, message },
        }
    }
}

/// A sheet's completion: how it ended and the callback URL it reached.
pub type SheetDone = Box<dyn FnOnce(SheetEnd, String) + Send>;
/// A request's completion.
pub type SendDone = Box<dyn FnOnce(Answer) + Send>;

/// The host's side of the account door: it shows the system sign-in sheet and sends HTTP. Each
/// call returns at once and calls its completion exactly once, on any thread.
pub trait Carrier: Send + Sync {
    /// Show the sheet for `url`, which returns to `callback`.
    fn authorize(&self, url: &str, callback: &str, done: SheetDone);
    /// Send `request` and answer what came back.
    fn send(&self, request: Request, done: SendDone);
    /// Stop the request `id` when it is still in flight: its completion is then called once,
    /// refused. A request already answered is left as it is.
    fn cancel(&self, id: u64);
}

/// A completion for the door, in the order it landed.
pub(crate) enum Completion {
    Authorized(SignInTicket, Result<String, AuthError>),
    Exchanged(u64, SignInTicket, Exchanged),
    Refreshed(u64, RefreshTicket, Refreshing),
    Answered(u64, DoorCapability, Reply),
    /// A token exchange that sent nothing, the store's lease being held.
    Unsent(u64),
}

/// Where completions land, the wake that tells the host to pump, and how many handed-out
/// steps and requests have not answered yet.
pub(crate) struct Inbox {
    landed: Mutex<Vec<Completion>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    outstanding: AtomicUsize,
}

impl Inbox {
    pub(crate) fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Arc::new(Self {
            landed: Mutex::new(Vec::new()),
            wake,
            outstanding: AtomicUsize::new(0),
        })
    }

    /// A step or request was handed out: its completion is owed.
    pub(crate) fn owe(&self) {
        self.outstanding.fetch_add(1, SeqCst);
    }

    /// Completions owed, and landed but not yet delivered.
    pub(crate) fn outstanding(&self) -> usize {
        let landed = self.landed.lock().map_or(0, |landed| landed.len());
        self.outstanding.load(SeqCst) + landed
    }

    /// A completion landed, for the next pump.
    pub(crate) fn push(&self, completion: Completion) {
        self.outstanding.fetch_sub(1, SeqCst);
        self.landed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(completion);
        (self.wake)();
    }

    pub(crate) fn take(&self) -> Vec<Completion> {
        let mut landed = self
            .landed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *landed)
    }

    pub(crate) fn wake(&self) {
        (self.wake)();
    }
}

/// Synchronizes cancellation of an off-main token exchange with its handoff to the carrier:
/// if the origin cancels before the worker sends, the worker never calls [`Carrier::send`];
/// if the worker sends first, it registers the request with the carrier before releasing the
/// gate so [`Carrier::cancel`] always sees it in flight.
#[derive(Default)]
pub(crate) struct ExchangeGate {
    state: Mutex<ExchangeState>,
}

#[derive(Default)]
struct ExchangeState {
    cancelled: bool,
    sent: bool,
}

impl ExchangeGate {
    /// Mark the exchange cancelled; returns whether it was already handed to the carrier.
    pub(crate) fn cancel(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.cancelled = true;
        state.sent
    }
}

/// The token endpoint through the host's carrier, for a thread that may wait: the form is
/// posted, numbered with the id the origin gave its step, and its answer read as the OAuth
/// controller reads its own transport's.
pub(crate) struct HostTransport {
    carrier: Arc<dyn Carrier>,
    id: u64,
    gate: Option<Arc<ExchangeGate>>,
}

impl HostTransport {
    pub(crate) fn gated(carrier: Arc<dyn Carrier>, id: u64, gate: Arc<ExchangeGate>) -> Self {
        Self {
            carrier,
            id,
            gate: Some(gate),
        }
    }
}

impl TokenTransport for HostTransport {
    fn exchange(&self, endpoint: &Url, form: &str) -> Result<TokenResponse, AuthError> {
        let (answered, answer) = mpsc::sync_channel(1);
        let request = Request {
            id: self.id,
            method: "POST".into(),
            url: endpoint.as_str().into(),
            headers: vec![
                (
                    "Content-Type".into(),
                    "application/x-www-form-urlencoded".into(),
                ),
                ("Accept".into(), "application/json".into()),
            ],
            body: form.as_bytes().to_vec(),
        };
        let done: SendDone = Box::new(move |answer| {
            let _ = answered.send(answer);
        });
        if let Some(gate) = &self.gate {
            let mut state = gate.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.cancelled {
                return Err(AuthError::TokenTransport);
            }
            state.sent = true;
            self.carrier.send(request, done);
        } else {
            self.carrier.send(request, done);
        }
        match answer.recv_timeout(TOKEN_WAIT) {
            Ok(Answer::Response {
                status: 200, body, ..
            }) => TokenResponse::from_json(&body),
            Ok(Answer::Response { status, body, .. }) => Err(TokenResponse::refusal(status, &body)),
            Ok(Answer::Failed { .. }) | Err(_) => Err(AuthError::TokenTransport),
        }
    }
}

/// Header pairs as they cross to the host and back: each name and each value as its length,
/// four bytes little-endian, then its bytes. A value holds any byte, a newline included, and
/// stays one value.
pub fn encode_headers(headers: &[(String, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    for field in headers.iter().flat_map(|(name, value)| [name, value]) {
        out.extend_from_slice(&(field.len() as u32).to_le_bytes());
        out.extend_from_slice(field.as_bytes());
    }
    out
}

/// The pairs [`encode_headers`] wrote, or none when `bytes` is not such a list.
pub fn decode_headers(mut bytes: &[u8]) -> Option<Vec<(String, String)>> {
    fn field(bytes: &mut &[u8]) -> Option<String> {
        let (len, rest) = bytes.split_first_chunk::<4>()?;
        let len = u32::from_le_bytes(*len) as usize;
        let (text, rest) = (rest.get(..len)?, &rest[len..]);
        *bytes = rest;
        String::from_utf8(text.to_vec()).ok()
    }
    let mut headers = Vec::new();
    while !bytes.is_empty() {
        let name = field(&mut bytes)?;
        headers.push((name, field(&mut bytes)?));
    }
    Some(headers)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Headers = Vec<(String, String)>;

    /// Whether every pair, a value with a newline included, crosses as itself.
    fn crosses(
        encode: fn(&[(String, String)]) -> Vec<u8>,
        decode: fn(&[u8]) -> Option<Headers>,
    ) -> bool {
        let headers = vec![
            ("X-Note".to_owned(), "one\nInjected: two".to_owned()),
            ("Authorization".to_owned(), "Bearer t".to_owned()),
            ("Empty".to_owned(), String::new()),
        ];
        decode(&encode(&headers)) == Some(headers)
    }

    #[test]
    fn a_header_value_with_a_newline_stays_one_header() {
        assert!(crosses(encode_headers, decode_headers));
        let encoded = encode_headers(&[("A".into(), "b".into())]);
        assert_eq!(decode_headers(&encoded[..encoded.len() - 1]), None);
        assert_eq!(decode_headers(&[]), Some(Vec::new()));
    }

    #[test]
    fn seeded_newline_separated_headers_are_refused() {
        // The seed: `name: value` lines, split on newlines at the host.
        fn lines(headers: &[(String, String)]) -> Vec<u8> {
            let lines: String = headers.iter().map(|(n, v)| format!("{n}: {v}\n")).collect();
            lines.into_bytes()
        }
        fn split(bytes: &[u8]) -> Option<Headers> {
            let text = std::str::from_utf8(bytes).ok()?;
            let pair = |line: &str| {
                let (name, value) = line.split_once(':')?;
                Some((name.to_owned(), value.trim_start().to_owned()))
            };
            text.lines().map(pair).collect()
        }
        assert!(!crosses(lines, split), "the check passed split headers");
    }
}
