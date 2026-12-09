//! Tokio HTTP/1.1 + WebSocket runtime for `serve_js` (`+net` feature only).

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use ibex_standalone::cli_host::event_loop::HostEvent;
use sha1::{Digest, Sha1};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc as tokio_mpsc, oneshot, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

pub(super) const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
pub(super) const DEFAULT_MAX_CONNECTIONS: usize = 32;
pub(super) const DEFAULT_MAX_REQ_BODY_BYTES: usize = 1024 * 1024;
pub(super) const DEFAULT_MAX_BUFFERED_BYTES: usize = 16 * 1024 * 1024;
pub(super) const DEFAULT_MAX_PENDING_MSGS: usize = 16;
pub(super) const DEFAULT_MAX_WS_PAYLOAD: usize = 1024 * 1024;
pub(super) const DEFAULT_MAX_WS_OUTBOUND: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum IngressPolicy {
    Credit,
    LatestBinary,
}

#[derive(Clone)]
pub(super) struct UpgradeConfig {
    pub(super) ingress_policy: IngressPolicy,
    pub(super) max_pending: usize,
    pub(super) max_payload_length: usize,
    pub(super) max_outbound_bytes: usize,
}

pub(super) struct SecurityPolicy {
    pub(super) allow_any_origin: bool,
    pub(super) allowed_hosts: HashSet<String>,
    pub(super) allowed_origins: HashSet<String>,
}

impl SecurityPolicy {
    pub(super) fn host_allowed(&self, host_hdr: Option<&str>) -> bool {
        if self.allow_any_origin {
            return true;
        }
        let Some(raw) = host_hdr else {
            return false;
        };
        self.allowed_hosts
            .contains(&raw.trim().to_ascii_lowercase())
    }

    pub(super) fn ws_origin_allowed(&self, origin_hdr: Option<&str>) -> bool {
        if self.allow_any_origin {
            return true;
        }
        // Non-browser WebSocket clients may omit `Origin` (Host was already validated).
        // Browsers always attach `Origin` on WebSocket upgrades; enforce strict match.
        let Some(raw) = origin_hdr else {
            return true;
        };
        let norm = raw.trim().trim_end_matches('/').to_ascii_lowercase();
        self.allowed_origins.contains(&norm)
    }
}

pub(super) struct BudgetGuard {
    pub(super) counter: Arc<AtomicUsize>,
    pub(super) bytes: usize,
}

impl BudgetGuard {
    pub(super) fn try_reserve(
        counter: &Arc<AtomicUsize>,
        max: usize,
        bytes: usize,
    ) -> Option<Self> {
        if bytes == 0 {
            return Some(Self {
                counter: counter.clone(),
                bytes: 0,
            });
        }
        let mut cur = counter.load(Ordering::Relaxed);
        loop {
            let next = cur.checked_add(bytes)?;
            if next > max {
                return None;
            }
            match counter.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => {
                    return Some(Self {
                        counter: counter.clone(),
                        bytes,
                    });
                }
                Err(actual) => cur = actual,
            }
        }
    }
}

impl Drop for BudgetGuard {
    fn drop(&mut self) {
        if self.bytes > 0 {
            self.counter.fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }
}

pub(super) struct LatestBinaryState {
    pub(super) data: Option<Vec<u8>>,
    pub(super) notified: bool,
}

pub(super) struct LatestBinarySlot {
    pub(super) state: Mutex<LatestBinaryState>,
    pub(super) budget: Arc<AtomicUsize>,
    pub(super) max_budget: usize,
}

impl LatestBinarySlot {
    pub(super) fn new(budget: Arc<AtomicUsize>, max_budget: usize) -> Self {
        Self {
            state: Mutex::new(LatestBinaryState {
                data: None,
                notified: false,
            }),
            budget,
            max_budget,
        }
    }

    /// Replace the queued binary payload with `bytes`. Returns `Ok(should_notify)` or
    /// `Err(())` if the listener-wide byte budget would be exceeded.
    pub(super) fn put(&self, bytes: Vec<u8>) -> Result<bool, ()> {
        let mut st = self.state.lock().unwrap();
        let old_len = st.data.as_ref().map_or(0, Vec::len);
        let new_len = bytes.len();
        if new_len > old_len {
            let delta = new_len - old_len;
            let mut cur = self.budget.load(Ordering::Relaxed);
            loop {
                let next = cur.checked_add(delta).ok_or(())?;
                if next > self.max_budget {
                    return Err(());
                }
                match self.budget.compare_exchange_weak(
                    cur,
                    next,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(actual) => cur = actual,
                }
            }
        } else if old_len > new_len {
            self.budget.fetch_sub(old_len - new_len, Ordering::AcqRel);
        }
        st.data = Some(bytes);
        let notify = !st.notified;
        if notify {
            st.notified = true;
        }
        Ok(notify)
    }

    pub(super) fn take(&self) -> Option<Vec<u8>> {
        let mut st = self.state.lock().unwrap();
        st.notified = false;
        let data = st.data.take();
        if let Some(ref b) = data
            && !b.is_empty()
        {
            self.budget.fetch_sub(b.len(), Ordering::AcqRel);
        }
        data
    }
}

impl Drop for LatestBinarySlot {
    fn drop(&mut self) {
        if let Ok(mut st) = self.state.lock()
            && let Some(b) = st.data.take()
            && !b.is_empty()
        {
            self.budget.fetch_sub(b.len(), Ordering::AcqRel);
        }
    }
}

pub(super) enum WsOutbound {
    Text(String),
    Binary(Vec<u8>),
    Close(u16, String),
}

pub(super) enum HttpReply {
    Response {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    Upgrade {
        ws_id: u64,
        extra_headers: Vec<(String, String)>,
        config: UpgradeConfig,
        latest_slot: Option<Arc<LatestBinarySlot>>,
    },
}

pub(super) enum ServeEvent {
    HttpRequest {
        server_id: u64,
        req_id: u64,
        method: String,
        url: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        _body_guard: BudgetGuard,
        remote_addr: String,
        ws_key: Option<String>,
        reply_tx: oneshot::Sender<HttpReply>,
    },
    WsOpen {
        ws_id: u64,
        outbound_tx: tokio_mpsc::UnboundedSender<WsOutbound>,
        outbound_bytes: Arc<AtomicUsize>,
        max_outbound_bytes: usize,
    },
    WsText {
        ws_id: u64,
        text: String,
        _guard: BudgetGuard,
        _permit: Option<OwnedSemaphorePermit>,
    },
    WsBinary {
        ws_id: u64,
        bytes: Vec<u8>,
        _guard: BudgetGuard,
        _permit: Option<OwnedSemaphorePermit>,
    },
    WsBinarySlot {
        ws_id: u64,
    },
    WsClose {
        ws_id: u64,
        code: u16,
        reason: String,
    },
    WsError {
        ws_id: u64,
        message: String,
    },
}

pub(super) struct StartListenerCmd {
    pub(super) server_id: u64,
    pub(super) std_listener: std::net::TcpListener,
    pub(super) scheme_host: String,
    pub(super) security: Arc<SecurityPolicy>,
    pub(super) max_connections: usize,
    pub(super) max_req_body_bytes: usize,
    pub(super) budget: Arc<AtomicUsize>,
    pub(super) max_buffered_bytes: usize,
    pub(super) shutdown_rx: watch::Receiver<bool>,
    pub(super) event_tx: Sender<ServeEvent>,
    pub(super) wake_tx: Sender<HostEvent>,
    pub(super) next_req_id: Arc<AtomicUsize>,
}

pub(super) enum RuntimeCmd {
    StartListener(StartListenerCmd),
    Shutdown,
}

pub(super) struct LazyTokioRuntime {
    pub(super) cmd_tx: tokio_mpsc::UnboundedSender<RuntimeCmd>,
    pub(super) join: Option<JoinHandle<()>>,
}

impl LazyTokioRuntime {
    pub(super) fn spawn() -> Result<Self, String> {
        let (cmd_tx, mut cmd_rx) = tokio_mpsc::unbounded_channel::<RuntimeCmd>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let join = thread::Builder::new()
            .name("tui-serve-io".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_io()
                    .enable_time()
                    .build()
                {
                    Ok(r) => {
                        let _ = ready_tx.send(Ok(()));
                        r
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("tokio runtime build failed: {e}")));
                        return;
                    }
                };
                rt.block_on(async move {
                    while let Some(cmd) = cmd_rx.recv().await {
                        match cmd {
                            RuntimeCmd::StartListener(spec) => {
                                tokio::spawn(run_listener(spec));
                            }
                            RuntimeCmd::Shutdown => break,
                        }
                    }
                });
            })
            .map_err(|e| format!("spawn tui-serve-io thread: {e}"))?;
        ready_rx
            .recv()
            .map_err(|_| "tui-serve-io thread exited during startup".to_string())??;
        Ok(Self {
            cmd_tx,
            join: Some(join),
        })
    }

    pub(super) fn shutdown(&mut self) {
        let _ = self.cmd_tx.send(RuntimeCmd::Shutdown);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for LazyTokioRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(super) fn compute_ws_accept(sec_ws_key: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(sec_ws_key.trim().as_bytes());
    hasher.update(WS_GUID.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(hasher.finalize())
}

pub(super) fn is_ws_upgrade_headers(headers: &HeaderMap) -> Option<String> {
    let upgrade = headers.get(http::header::UPGRADE)?.to_str().ok()?;
    if !upgrade.eq_ignore_ascii_case("websocket") {
        return None;
    }
    let version = headers
        .get(http::header::SEC_WEBSOCKET_VERSION)?
        .to_str()
        .ok()?;
    if version.trim() != "13" {
        return None;
    }
    let key = headers
        .get(http::header::SEC_WEBSOCKET_KEY)?
        .to_str()
        .ok()?
        .trim();
    if key.is_empty() {
        return None;
    }
    Some(key.to_string())
}

pub(super) fn text_response(status: StatusCode, body: &'static str) -> http::Response<Full<Bytes>> {
    http::Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Full::new(Bytes::from_static(body.as_bytes())))
        .unwrap()
}

pub(super) async fn run_listener(spec: StartListenerCmd) {
    let listener = match TcpListener::from_std(spec.std_listener) {
        Ok(l) => l,
        Err(_) => return,
    };
    let conn_sem = Arc::new(Semaphore::new(spec.max_connections.max(1)));
    let budget = spec.budget;
    let mut shutdown_rx = spec.shutdown_rx;

    loop {
        let accept_res = tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
                continue;
            }
            res = listener.accept() => res,
        };
        let (stream, peer) = match accept_res {
            Ok(v) => v,
            Err(_) => break,
        };
        let Ok(conn_permit) = conn_sem.clone().try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let security = spec.security.clone();
        let event_tx = spec.event_tx.clone();
        let wake_tx = spec.wake_tx.clone();
        let scheme_host = spec.scheme_host.clone();
        let next_req_id = spec.next_req_id.clone();
        let budget = budget.clone();
        let max_req_body_bytes = spec.max_req_body_bytes;
        let max_buffered_bytes = spec.max_buffered_bytes;
        let server_id = spec.server_id;
        let conn_shutdown = shutdown_rx.clone();
        let mut conn_watch = shutdown_rx.clone();

        tokio::spawn(async move {
            let _permit = conn_permit;
            let io = TokioIo::new(stream);
            let svc = service_fn(move |req: http::Request<Incoming>| {
                let security = security.clone();
                let event_tx = event_tx.clone();
                let wake_tx = wake_tx.clone();
                let scheme_host = scheme_host.clone();
                let next_req_id = next_req_id.clone();
                let budget = budget.clone();
                let ws_shutdown = conn_shutdown.clone();
                async move {
                    let resp = handle_http_request(
                        req,
                        peer,
                        server_id,
                        &scheme_host,
                        &security,
                        &event_tx,
                        &wake_tx,
                        &next_req_id,
                        &budget,
                        max_req_body_bytes,
                        max_buffered_bytes,
                        ws_shutdown,
                    )
                    .await;
                    Ok::<_, std::convert::Infallible>(resp)
                }
            });
            let conn = http1::Builder::new()
                .serve_connection(io, svc)
                .with_upgrades();
            tokio::pin!(conn);
            tokio::select! {
                _ = &mut conn => {}
                _ = conn_watch.changed() => {}
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_http_request(
    mut req: http::Request<Incoming>,
    peer: SocketAddr,
    server_id: u64,
    scheme_host: &str,
    security: &SecurityPolicy,
    event_tx: &Sender<ServeEvent>,
    wake_tx: &Sender<HostEvent>,
    next_req_id: &Arc<AtomicUsize>,
    budget: &Arc<AtomicUsize>,
    max_req_body_bytes: usize,
    max_buffered_bytes: usize,
    shutdown_rx: watch::Receiver<bool>,
) -> http::Response<Full<Bytes>> {
    let host_hdr = req
        .headers()
        .get(http::header::HOST)
        .and_then(|v| v.to_str().ok());
    if !security.host_allowed(host_hdr) {
        return text_response(StatusCode::FORBIDDEN, "Forbidden: Host header rejected");
    }

    let ws_key = is_ws_upgrade_headers(req.headers());
    if ws_key.is_some() {
        let origin_hdr = req
            .headers()
            .get(http::header::ORIGIN)
            .and_then(|v| v.to_str().ok());
        if !security.ws_origin_allowed(origin_hdr) {
            return text_response(
                StatusCode::FORBIDDEN,
                "Forbidden: WebSocket Origin rejected",
            );
        }
    }

    let method = req.method().as_str().to_string();
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");
    let url = format!("{scheme_host}{path_and_query}");

    let mut headers = Vec::with_capacity(req.headers().len());
    for (name, val) in req.headers() {
        if let Ok(v) = val.to_str() {
            headers.push((name.as_str().to_string(), v.to_string()));
        }
    }

    // Read HTTP body (bounded by both max_req_body_bytes and listener-wide budget).
    let mut body_bytes = Vec::new();
    if ws_key.is_none() {
        let body_stream = req.body_mut();
        while let Some(frame_res) = body_stream.frame().await {
            let Ok(frame) = frame_res else {
                return text_response(StatusCode::BAD_REQUEST, "Bad Request");
            };
            if let Some(chunk) = frame.data_ref() {
                if body_bytes.len().saturating_add(chunk.len()) > max_req_body_bytes {
                    return text_response(StatusCode::PAYLOAD_TOO_LARGE, "Payload Too Large");
                }
                body_bytes.extend_from_slice(chunk);
            }
        }
    }

    let Some(body_guard) = BudgetGuard::try_reserve(budget, max_buffered_bytes, body_bytes.len())
    else {
        return text_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Server memory budget exceeded",
        );
    };

    let req_id = (next_req_id.fetch_add(1, Ordering::Relaxed) + 1) as u64;
    let (reply_tx, reply_rx) = oneshot::channel::<HttpReply>();

    if event_tx
        .send(ServeEvent::HttpRequest {
            server_id,
            req_id,
            method,
            url,
            headers,
            body: body_bytes,
            _body_guard: body_guard,
            remote_addr: peer.to_string(),
            ws_key: ws_key.clone(),
            reply_tx,
        })
        .is_err()
    {
        return text_response(StatusCode::SERVICE_UNAVAILABLE, "Server shutting down");
    }
    let _ = wake_tx.send(HostEvent::Wake);

    let Ok(reply) = reply_rx.await else {
        return text_response(StatusCode::INTERNAL_SERVER_ERROR, "Handler did not reply");
    };

    match reply {
        HttpReply::Response {
            status,
            headers,
            body,
        } => {
            let mut builder = http::Response::builder()
                .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK));
            for (k, v) in headers {
                if let (Ok(hn), Ok(hv)) = (
                    HeaderName::from_bytes(k.as_bytes()),
                    HeaderValue::from_str(&v),
                ) {
                    builder = builder.header(hn, hv);
                }
            }
            builder
                .body(Full::new(Bytes::from(body)))
                .unwrap_or_else(|_| {
                    text_response(StatusCode::INTERNAL_SERVER_ERROR, "Bad response")
                })
        }
        HttpReply::Upgrade {
            ws_id,
            extra_headers,
            config,
            latest_slot,
        } => {
            let Some(key) = ws_key else {
                return text_response(StatusCode::BAD_REQUEST, "Not a WebSocket upgrade");
            };
            let accept = compute_ws_accept(&key);
            let mut builder = http::Response::builder()
                .status(StatusCode::SWITCHING_PROTOCOLS)
                .header(http::header::UPGRADE, "websocket")
                .header(http::header::CONNECTION, "Upgrade")
                .header(http::header::SEC_WEBSOCKET_ACCEPT, accept);
            for (k, v) in extra_headers {
                if let (Ok(hn), Ok(hv)) = (
                    HeaderName::from_bytes(k.as_bytes()),
                    HeaderValue::from_str(&v),
                ) {
                    builder = builder.header(hn, hv);
                }
            }
            let upgrade_fut = hyper::upgrade::on(req);
            let ev_tx = event_tx.clone();
            let wk_tx = wake_tx.clone();
            let b_arc = budget.clone();
            tokio::spawn(async move {
                match upgrade_fut.await {
                    Ok(upgraded) => {
                        pump_server_ws(
                            ws_id,
                            upgraded,
                            config,
                            latest_slot,
                            b_arc,
                            max_buffered_bytes,
                            shutdown_rx,
                            ev_tx,
                            wk_tx,
                        )
                        .await;
                    }
                    Err(e) => {
                        let _ = ev_tx.send(ServeEvent::WsError {
                            ws_id,
                            message: format!("WebSocket upgrade failed: {e}"),
                        });
                        let _ = ev_tx.send(ServeEvent::WsClose {
                            ws_id,
                            code: 1006,
                            reason: "upgrade failed".into(),
                        });
                        let _ = wk_tx.send(HostEvent::Wake);
                    }
                }
            });
            builder.body(Full::new(Bytes::new())).unwrap_or_else(|_| {
                text_response(StatusCode::INTERNAL_SERVER_ERROR, "Upgrade error")
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn pump_server_ws(
    ws_id: u64,
    upgraded: hyper::upgrade::Upgraded,
    config: UpgradeConfig,
    latest_slot: Option<Arc<LatestBinarySlot>>,
    budget: Arc<AtomicUsize>,
    max_buffered_bytes: usize,
    mut shutdown_rx: watch::Receiver<bool>,
    event_tx: Sender<ServeEvent>,
    wake_tx: Sender<HostEvent>,
) {
    let mut ws_cfg = WebSocketConfig::default();
    ws_cfg.max_message_size = Some(config.max_payload_length);
    ws_cfg.max_frame_size = Some(config.max_payload_length);
    let ws_stream =
        WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, Some(ws_cfg)).await;

    let (mut sink, mut stream) = ws_stream.split();
    let (out_tx, mut out_rx) = tokio_mpsc::unbounded_channel::<WsOutbound>();
    let outbound_bytes = Arc::new(AtomicUsize::new(0));

    if event_tx
        .send(ServeEvent::WsOpen {
            ws_id,
            outbound_tx: out_tx.clone(),
            outbound_bytes: outbound_bytes.clone(),
            max_outbound_bytes: config.max_outbound_bytes,
        })
        .is_err()
    {
        return;
    }
    let _ = wake_tx.send(HostEvent::Wake);

    let (pong_tx, mut pong_rx) = tokio_mpsc::channel::<Vec<u8>>(4);
    let mut write_shutdown = shutdown_rx.clone();
    let out_bytes_w = outbound_bytes.clone();
    let write_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = write_shutdown.changed() => {
                    if *write_shutdown.borrow() {
                        let _ = sink.send(Message::Close(None)).await;
                        let _ = sink.close().await;
                        break;
                    }
                }
                Some(p) = pong_rx.recv() => {
                    if sink.send(Message::Pong(p.into())).await.is_err() {
                        break;
                    }
                }
                msg = out_rx.recv() => {
                    let Some(msg) = msg else { break };
                    let send_res = match msg {
                        WsOutbound::Text(s) => {
                            out_bytes_w.fetch_sub(s.len(), Ordering::AcqRel);
                            sink.send(Message::Text(s.into())).await
                        }
                        WsOutbound::Binary(b) => {
                            out_bytes_w.fetch_sub(b.len(), Ordering::AcqRel);
                            sink.send(Message::Binary(b.into())).await
                        }
                        WsOutbound::Close(code, reason) => {
                            let frame = tokio_tungstenite::tungstenite::protocol::CloseFrame {
                                code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::from(code),
                                reason: reason.into(),
                            };
                            let _ = sink.send(Message::Close(Some(frame))).await;
                            let _ = sink.close().await;
                            break;
                        }
                    };
                    if send_res.is_err() {
                        break;
                    }
                }
            }
        }
    });

    let credit_sem = (config.ingress_policy == IngressPolicy::Credit)
        .then(|| Arc::new(Semaphore::new(config.max_pending.max(1))));

    let mut close_code: u16 = 1000;
    let mut close_reason = String::new();

    loop {
        let next_msg = tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    close_code = 1001;
                    close_reason = "server stopped".into();
                    break;
                }
                continue;
            }
            item = stream.next() => item,
        };
        let Some(msg_res) = next_msg else {
            break;
        };
        match msg_res {
            Ok(Message::Text(s)) => {
                let s_str = s.to_string();
                let permit = match &credit_sem {
                    Some(sem) => match sem.clone().acquire_owned().await {
                        Ok(p) => Some(p),
                        Err(_) => break,
                    },
                    None => None,
                };
                let Some(guard) =
                    BudgetGuard::try_reserve(&budget, max_buffered_bytes, s_str.len())
                else {
                    let _ = out_tx.send(WsOutbound::Close(1009, "buffer limit".into()));
                    close_code = 1009;
                    close_reason = "buffer limit".into();
                    break;
                };
                if event_tx
                    .send(ServeEvent::WsText {
                        ws_id,
                        text: s_str,
                        _guard: guard,
                        _permit: permit,
                    })
                    .is_err()
                {
                    break;
                }
                let _ = wake_tx.send(HostEvent::Wake);
            }
            Ok(Message::Binary(b)) => {
                let bytes = b.to_vec();
                if config.ingress_policy == IngressPolicy::LatestBinary
                    && let Some(ref slot) = latest_slot
                {
                    match slot.put(bytes) {
                        Ok(true) => {
                            if event_tx.send(ServeEvent::WsBinarySlot { ws_id }).is_err() {
                                break;
                            }
                            let _ = wake_tx.send(HostEvent::Wake);
                        }
                        Ok(false) => {}
                        Err(()) => {
                            // Listener-wide budget full: drop this binary frame without disconnecting.
                        }
                    }
                } else {
                    let permit = match &credit_sem {
                        Some(sem) => match sem.clone().acquire_owned().await {
                            Ok(p) => Some(p),
                            Err(_) => break,
                        },
                        None => None,
                    };
                    let Some(guard) =
                        BudgetGuard::try_reserve(&budget, max_buffered_bytes, bytes.len())
                    else {
                        let _ = out_tx.send(WsOutbound::Close(1009, "buffer limit".into()));
                        close_code = 1009;
                        close_reason = "buffer limit".into();
                        break;
                    };
                    if event_tx
                        .send(ServeEvent::WsBinary {
                            ws_id,
                            bytes,
                            _guard: guard,
                            _permit: permit,
                        })
                        .is_err()
                    {
                        break;
                    }
                    let _ = wake_tx.send(HostEvent::Wake);
                }
            }
            Ok(Message::Ping(p)) => {
                let _ = pong_tx.try_send(p.to_vec());
            }
            Ok(Message::Pong(_)) | Ok(Message::Frame(_)) => {}
            Ok(Message::Close(frame)) => {
                if let Some(f) = frame {
                    close_code = f.code.into();
                    close_reason = f.reason.to_string();
                }
                break;
            }
            Err(e) => {
                close_code = 1006;
                close_reason = e.to_string();
                let _ = event_tx.send(ServeEvent::WsError {
                    ws_id,
                    message: close_reason.clone(),
                });
                let _ = wake_tx.send(HostEvent::Wake);
                break;
            }
        }
    }

    write_task.abort();
    let _ = event_tx.send(ServeEvent::WsClose {
        ws_id,
        code: close_code,
        reason: close_reason,
    });
    let _ = wake_tx.send(HostEvent::Wake);
}
