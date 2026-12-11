//! `@exact/local-server`: Wave 1B loopback HTTP/WebSocket, Unix domain socket,
//! and Windows named-pipe server package (LLP 1172.008.000 §1.2, §3.4).
//!
//! Promotes exact2's `local-listener` out of core hosts into a removable link unit
//! that `@exact/auth-session` and companion tools build upon.
//!
//! Only `ffi` (the C ABI and JNI entry points the Apple and Android adapters call), its
//! tests, and `wake` (one `poll` or `WSAPoll` call) hold unsafe code; the crate denies it
//! elsewhere.
#![deny(unsafe_code)]

pub mod callback;
pub mod ffi;
pub mod server;
#[doc(hidden)]
pub mod wake;

#[cfg(test)]
mod callback_tests;
#[cfg(test)]
mod ffi_tests;
#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod tests;

use exact_module_doubles::{L1Reducer, ReducerEffect, ReducerInput, ReducerState, StepEnv};
use exact_module_schema::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener};
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const PACKAGE_ID: &str = "@exact/local-server";

/// RFC 6455 §1.3 WebSocket GUID for `Sec-WebSocket-Accept` handshake computation.
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// Contract-typed schema for `@exact/local-server` (LLP 1172.008 E3).
pub fn schema() -> ModuleSchema {
    ModuleSchema {
        package_id: PACKAGE_ID.into(),
        kind: ModuleKind::FirstParty,
        version: "0.1.0".into(),
        doc: "Loopback HTTP/WebSocket, Unix domain socket, and Windows named-pipe local server."
            .into(),
        allowed_profiles: vec![],
        coordinators: vec![],
        shapes: vec![ShapeDecl {
            name: "ListenerInfo".into(),
            fields: vec![
                FieldDecl {
                    name: "listenerId".into(),
                    ty: TypeRef::Int {
                        min: Some(1),
                        max: None,
                    },
                    optional: false,
                    doc: "Session-scoped listener handle.".into(),
                },
                FieldDecl {
                    name: "address".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(512),
                    },
                    optional: false,
                    doc: "Bound loopback URL, Unix socket path, or Windows pipe path.".into(),
                },
            ],
            doc: "Bound local listener metadata.".into(),
        }],
        enums: vec![EnumDecl {
            name: "TransportKind".into(),
            members: vec![
                "loopback-tcp".into(),
                "unix-socket".into(),
                "windows-pipe".into(),
            ],
            doc: "Local server transport kind.".into(),
        }],
        slices: vec![
            SliceDecl {
                name: "loopback".into(),
                link_unit: "exact_local_server_loopback".into(),
                shared_rust_core: Some("exact_pkg_local_server".into()),
                host_services: vec![],
                grants: vec![GrantSpec::Capability {
                    name: "net.listen.loopback".into(),
                }],
                // Android refuses `socket()` on an `AF_INET` listener without it, loopback
                // included.
                contributions: vec![BundleContribution::AndroidPermission {
                    name: "android.permission.INTERNET".into(),
                }],
                required_config_keys: vec![],
                doc: "Loopback HTTP/1.1 and WebSocket listener core.".into(),
            },
            SliceDecl {
                name: "ipc".into(),
                link_unit: "exact_local_server_ipc".into(),
                shared_rust_core: Some("exact_pkg_local_server".into()),
                host_services: vec![],
                grants: vec![GrantSpec::Capability {
                    name: "ipc.listen".into(),
                }],
                contributions: vec![],
                required_config_keys: vec![],
                doc: "Unix domain sockets and Windows named pipes.".into(),
            },
        ],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: vec![
                Target::Ios,
                Target::Macos,
                Target::Android,
                Target::Linux,
                Target::Windows,
            ],
            targets: Target::ALL
                .into_iter()
                .map(|t| {
                    let supported = !matches!(t, Target::Web | Target::Tvos);
                    TargetSupport {
                        target: t,
                        supported,
                        min_os: None,
                        refusal_reason: match t {
                            Target::Android => Some(
                                "Android serves the loopback listener only; local IPC sockets have no Android adapter.".into(),
                            ),
                            _ => (!supported).then(|| {
                                format!("local socket listening is unavailable on {}", t.as_str())
                            }),
                        },
                        binding: supported.then(|| format!("local_server_{}", t.as_str())),
                        predicates: match t {
                            Target::Android => vec![SupportPredicate {
                                field: SLICE_PREDICATE.into(),
                                allowed_values: vec!["loopback".into()],
                            }],
                            _ => vec![],
                        },
                        receipt_class: ReceiptClass::Unattended,
                    }
                })
                .collect(),
            contributions: vec![],
            required_config_keys: vec![],
        }],
        operations: vec![
            OperationDecl {
                name: "bindLoopback".into(),
                slice: "loopback".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![
                    FieldDecl {
                        name: "host".into(),
                        ty: TypeRef::String {
                            max_bytes: Some(64),
                        },
                        optional: false,
                        doc: "Loopback IP (`127.0.0.1` or `::1`).".into(),
                    },
                    FieldDecl {
                        name: "port".into(),
                        ty: TypeRef::Int {
                            min: Some(0),
                            max: Some(65_535),
                        },
                        optional: false,
                        doc: "Port (0 for ephemeral).".into(),
                    },
                ],
                result: TypeRef::Named {
                    name: "ListenerInfo".into(),
                },
                errors: vec!["NON_LOOPBACK_REFUSED".into(), "BIND_FAILED".into()],
                resources: vec![ResourceKey::new(PACKAGE_ID, "listeners")],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "Bind a loopback TCP listener.".into(),
            },
            OperationDecl {
                name: "bindUnixSocket".into(),
                slice: "ipc".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![FieldDecl {
                    name: "path".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(256),
                    },
                    optional: false,
                    doc: "Private Unix domain socket path.".into(),
                }],
                result: TypeRef::Named {
                    name: "ListenerInfo".into(),
                },
                errors: vec!["INVALID_PATH".into(), "BIND_FAILED".into()],
                resources: vec![ResourceKey::new(PACKAGE_ID, "listeners")],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "Bind a `0600` Unix domain socket.".into(),
            },
            OperationDecl {
                name: "closeListener".into(),
                slice: "loopback".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![FieldDecl {
                    name: "listenerId".into(),
                    ty: TypeRef::Int {
                        min: Some(1),
                        max: None,
                    },
                    optional: false,
                    doc: "Listener id to close.".into(),
                }],
                result: TypeRef::Bool,
                errors: vec![],
                resources: vec![ResourceKey::new(PACKAGE_ID, "listeners")],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "Close an active listener and release its socket.".into(),
            },
        ],
        published_values: vec![],
        streams: vec![StreamDecl {
            name: "requests".into(),
            slice: "loopback".into(),
            item: TypeRef::String {
                max_bytes: Some(65_536),
            },
            contract: StreamContract::Lossless { capacity: 128 },
            grants: vec![],
            doc: "Incoming HTTP/WebSocket request stream.".into(),
        }],
        views: vec![],
        activation_roots: vec![],
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalServerError {
    NonLoopbackRefused(String),
    InvalidPipeName(String),
    InvalidSocketPath(String),
    Destroyed,
    InvalidArgument(String),
    Io(String),
}

/// The three loopback literals a listener binds to. A name is never resolved: `localhost`
/// binds `127.0.0.1` on every host, so no host consults a resolver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LoopbackHost {
    Ipv4 = 0,
    Ipv6 = 1,
    Localhost = 2,
}

impl LoopbackHost {
    /// Parses exactly `127.0.0.1`, `::1` or `localhost`; anything else is refused.
    pub fn parse(host: &str) -> Result<Self, LocalServerError> {
        match host {
            "127.0.0.1" => Ok(Self::Ipv4),
            "::1" => Ok(Self::Ipv6),
            "localhost" => Ok(Self::Localhost),
            _ => Err(LocalServerError::NonLoopbackRefused(host.into())),
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Ipv4),
            1 => Some(Self::Ipv6),
            2 => Some(Self::Localhost),
            _ => None,
        }
    }

    pub fn ip(self) -> IpAddr {
        match self {
            Self::Ipv4 | Self::Localhost => IpAddr::from([127, 0, 0, 1]),
            Self::Ipv6 => IpAddr::from([0u16, 0, 0, 0, 0, 0, 0, 1]),
        }
    }
}

/// Validates a bind host against the three loopback literals and returns its address.
pub fn validate_loopback_ip(host: &str) -> Result<IpAddr, LocalServerError> {
    LoopbackHost::parse(host).map(LoopbackHost::ip)
}

/// The URL origin of a bound loopback address (`http://127.0.0.1:port`, `http://[::1]:port`).
pub fn loopback_origin(addr: SocketAddr) -> String {
    match addr {
        SocketAddr::V4(v4) => format!("http://{}:{}", v4.ip(), v4.port()),
        SocketAddr::V6(v6) => format!("http://[{}]:{}", v6.ip(), v6.port()),
    }
}

/// Validates Windows named-pipe syntax (`\\.\pipe\exact-<slug>` with zero traversal).
pub fn validate_windows_pipe_name(pipe: &str) -> Result<(), LocalServerError> {
    let Some(rest) = pipe.strip_prefix(r"\\.\pipe\exact-") else {
        return Err(LocalServerError::InvalidPipeName(
            "Windows named pipes must start with \\\\.\\pipe\\exact-".into(),
        ));
    };
    if rest.is_empty()
        || rest.len() > 128
        || !rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        || rest.contains("..")
    {
        return Err(LocalServerError::InvalidPipeName(
            "pipe name contains invalid characters or traversal".into(),
        ));
    }
    Ok(())
}

/// Computes RFC 6455 `Sec-WebSocket-Accept` from `Sec-WebSocket-Key` using SHA-1.
pub fn websocket_accept_key(client_key: &str) -> String {
    let mut input = Vec::with_capacity(client_key.len() + WS_GUID.len());
    input.extend_from_slice(client_key.trim().as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    base64_encode(&sha1_digest(&input))
}

/// Parsed incoming loopback HTTP/1.1 request line + headers (bounded size).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopbackHttpRequest {
    pub method: String,
    pub target: String,
    pub headers: BTreeMap<String, String>,
}

/// Session-scoped real local server managing loopback TCP and Unix domain listeners
/// with deterministic `destroy()` cleanup (LLP 1172.008 E9, P12).
#[derive(Default)]
pub struct LocalServerSession {
    destroyed: bool,
    next_id: u64,
    tcp_listeners: BTreeMap<u64, (TcpListener, SocketAddr)>,
    #[cfg(unix)]
    unix_listeners: BTreeMap<u64, (std::os::unix::net::UnixListener, PathBuf)>,
}

impl LocalServerSession {
    pub fn bind_loopback(
        &mut self,
        host: &str,
        port: u16,
    ) -> Result<(u64, SocketAddr), LocalServerError> {
        self.bind_loopback_at(LoopbackHost::parse(host)?, port)
    }

    /// Binds a TCP listener on one of the three loopback literals.
    pub fn bind_loopback_at(
        &mut self,
        host: LoopbackHost,
        port: u16,
    ) -> Result<(u64, SocketAddr), LocalServerError> {
        if self.destroyed {
            return Err(LocalServerError::Destroyed);
        }
        let listener = TcpListener::bind(SocketAddr::new(host.ip(), port))
            .map_err(|e| LocalServerError::Io(e.to_string()))?;
        let addr = listener
            .local_addr()
            .map_err(|e| LocalServerError::Io(e.to_string()))?;
        self.next_id += 1;
        let id = self.next_id;
        self.tcp_listeners.insert(id, (listener, addr));
        Ok((id, addr))
    }

    /// Accepts one HTTP/1.1 request on a bound loopback listener and writes a response.
    /// Enforces a bounded connection deadline, reads fragmented headers completely up to
    /// `MAX_HTTP_REQUEST_BYTES`, verifies a loopback `Host` header, and rejects CRLF injection
    /// in response headers.
    pub fn serve_one_http<F>(
        &self,
        id: u64,
        responder: F,
    ) -> Result<LoopbackHttpRequest, LocalServerError>
    where
        F: FnOnce(&LoopbackHttpRequest) -> (u16, Vec<(String, String)>, Vec<u8>),
    {
        self.serve_one_http_with_timeout(id, callback::CONNECTION_DEADLINE, responder)
    }

    /// Accepts one HTTP/1.1 request on a bound loopback listener with an explicit per-connection
    /// timeout (`timeout` bounds both waiting for the request head and writing the response).
    pub fn serve_one_http_with_timeout<F>(
        &self,
        id: u64,
        timeout: Duration,
        responder: F,
    ) -> Result<LoopbackHttpRequest, LocalServerError>
    where
        F: FnOnce(&LoopbackHttpRequest) -> (u16, Vec<(String, String)>, Vec<u8>),
    {
        if self.destroyed {
            return Err(LocalServerError::Destroyed);
        }
        let (listener, addr) = self
            .tcp_listeners
            .get(&id)
            .ok_or_else(|| LocalServerError::Io("unknown listener id".into()))?;
        let accept_deadline = Instant::now() + timeout;
        let (mut stream, _) = accept_with_deadline(listener, accept_deadline)?;
        let deadline = Instant::now() + timeout;
        let _ = stream.set_nonblocking(false);
        let head = read_http_head_bounded(&mut stream, deadline)?;
        let raw = std::str::from_utf8(&head)
            .map_err(|_| LocalServerError::Io("invalid UTF-8 HTTP request".into()))?;
        let req = parse_http_head(raw, addr.port())?;
        let (status, headers, body) = responder(&req);
        let reason = match status {
            101 => "Switching Protocols",
            200 => "OK",
            400 => "Bad Request",
            404 => "Not Found",
            _ => "Status",
        };
        let mut resp = format!("HTTP/1.1 {status} {reason}\r\n");
        for (k, v) in headers {
            if k.is_empty()
                || k.bytes()
                    .any(|b| b == b'\r' || b == b'\n' || b == b':' || b < 0x20 || b == 0x7f)
                || v.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
            {
                return Err(LocalServerError::InvalidArgument(
                    "HTTP response header contains forbidden CR/LF or control characters".into(),
                ));
            }
            resp.push_str(&format!("{k}: {v}\r\n"));
        }
        resp.push_str(&format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        ));
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(LocalServerError::Io("HTTP response write timed out".into()));
        }
        let _ = stream.set_write_timeout(Some(remaining));
        stream
            .write_all(resp.as_bytes())
            .and_then(|()| stream.write_all(&body))
            .map_err(|e| LocalServerError::Io(e.to_string()))?;
        Ok(req)
    }

    #[cfg(unix)]
    pub fn bind_unix_socket(&mut self, path: &Path) -> Result<u64, LocalServerError> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if self.destroyed {
            return Err(LocalServerError::Destroyed);
        }
        let raw = path.to_string_lossy();
        if raw.contains("..") || !path.is_absolute() {
            return Err(LocalServerError::InvalidSocketPath(
                "Unix socket path must be absolute without '..'".into(),
            ));
        }
        let Some(parent) = path.parent() else {
            return Err(LocalServerError::InvalidSocketPath(
                "Unix socket path must have a parent directory".into(),
            ));
        };
        let Some(file_name) = path.file_name() else {
            return Err(LocalServerError::InvalidSocketPath(
                "Unix socket path must name a file".into(),
            ));
        };
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(LocalServerError::InvalidSocketPath(
                    "refusing symlinked Unix socket path".into(),
                ));
            }
            let _ = std::fs::remove_file(path);
        }
        // Bind inside a freshly created `0700` staging directory, set `0600` on the socket while
        // it is still unreachable to other users, then atomically rename into place without
        // following symlinks (eliminates both the pre-chmod window and symlink TOCTOU).
        let stage_dir = parent.join(format!(
            ".exact-sock-stage-{}-{}",
            std::process::id(),
            self.next_id + 1
        ));
        let _ = std::fs::remove_dir_all(&stage_dir);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&stage_dir)
            .map_err(|e| LocalServerError::Io(e.to_string()))?;
        let staged_path = stage_dir.join(file_name);
        let bind_res = (|| -> Result<std::os::unix::net::UnixListener, LocalServerError> {
            let listener = std::os::unix::net::UnixListener::bind(&staged_path)
                .map_err(|e| LocalServerError::Io(e.to_string()))?;
            std::fs::set_permissions(&staged_path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| LocalServerError::Io(e.to_string()))?;
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                if meta.file_type().is_symlink() {
                    return Err(LocalServerError::InvalidSocketPath(
                        "refusing symlinked Unix socket path".into(),
                    ));
                }
            }
            std::fs::rename(&staged_path, path).map_err(|e| LocalServerError::Io(e.to_string()))?;
            Ok(listener)
        })();
        let _ = std::fs::remove_dir_all(&stage_dir);
        let listener = bind_res?;
        self.next_id += 1;
        let id = self.next_id;
        self.unix_listeners
            .insert(id, (listener, path.to_path_buf()));
        Ok(id)
    }

    #[cfg(unix)]
    pub fn accept_one_unix_line(&self, id: u64, reply: &[u8]) -> Result<String, LocalServerError> {
        let (listener, _) = self
            .unix_listeners
            .get(&id)
            .ok_or_else(|| LocalServerError::Io("unknown unix listener".into()))?;
        let (mut stream, _) = listener
            .accept()
            .map_err(|e| LocalServerError::Io(e.to_string()))?;
        let mut buf = [0u8; 4096];
        let n = stream
            .read(&mut buf)
            .map_err(|e| LocalServerError::Io(e.to_string()))?;
        stream
            .write_all(reply)
            .map_err(|e| LocalServerError::Io(e.to_string()))?;
        Ok(String::from_utf8_lossy(&buf[..n]).into_owned())
    }

    /// The address a live TCP listener of this session is bound to.
    pub fn listener_addr(&self, id: u64) -> Option<SocketAddr> {
        self.tcp_listeners.get(&id).map(|(_, addr)| *addr)
    }

    pub fn close_listener(&mut self, id: u64) -> bool {
        let removed_tcp = self.tcp_listeners.remove(&id).is_some();
        #[cfg(unix)]
        let removed_unix = if let Some((_, path)) = self.unix_listeners.remove(&id) {
            let _ = std::fs::remove_file(path);
            true
        } else {
            false
        };
        #[cfg(not(unix))]
        let removed_unix = false;
        removed_tcp || removed_unix
    }

    /// Deterministic teardown releasing every socket and removing bound Unix socket paths (E9).
    pub fn destroy(&mut self) {
        self.destroyed = true;
        self.tcp_listeners.clear();
        #[cfg(unix)]
        {
            for (_, (_, path)) in std::mem::take(&mut self.unix_listeners) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    pub fn active_listener_count(&self) -> usize {
        #[cfg(unix)]
        {
            self.tcp_listeners.len() + self.unix_listeners.len()
        }
        #[cfg(not(unix))]
        {
            self.tcp_listeners.len()
        }
    }
}

/// Pure package-owned L1 reducer for `@exact/local-server` (`Binding::Double`, E12).
pub struct LocalServerReducer;

impl L1Reducer for LocalServerReducer {
    fn initial_state(&self) -> ReducerState {
        ReducerState {
            session: json!({"nextId": 1, "listeners": {}}),
            durable: json!({}),
        }
    }

    fn step(
        &self,
        state: &ReducerState,
        input: &ReducerInput,
        _env: &StepEnv,
    ) -> (ReducerState, Vec<ReducerEffect>) {
        let mut next = state.clone();
        let mut effects = Vec::new();
        if let ReducerInput::Call {
            request_id,
            operation,
            args,
        } = input
        {
            match operation.as_str() {
                "bindLoopback" => {
                    let host = args.get("host").and_then(Json::as_str).unwrap_or("");
                    if let Ok(ip) = validate_loopback_ip(host) {
                        let id = next.session["nextId"].as_u64().unwrap_or(1);
                        let port = args.get("port").and_then(Json::as_u64).unwrap_or(0);
                        let assigned = if port == 0 { 40_000 + id } else { port };
                        let addr = loopback_origin(SocketAddr::new(ip, assigned as u16));
                        next.session["nextId"] = json!(id + 1);
                        next.session["listeners"][id.to_string()] = json!(addr.clone());
                        effects.push(ReducerEffect::Reply {
                            request_id: *request_id,
                            result: Ok(json!({"listenerId": id, "address": addr})),
                        });
                    } else {
                        effects.push(ReducerEffect::Reply {
                            request_id: *request_id,
                            result: Err("NON_LOOPBACK_REFUSED".into()),
                        });
                    }
                }
                "closeListener" => {
                    let id = args.get("listenerId").and_then(Json::as_u64).unwrap_or(0);
                    let removed = next.session["listeners"]
                        .as_object_mut()
                        .and_then(|m| m.remove(&id.to_string()))
                        .is_some();
                    effects.push(ReducerEffect::Reply {
                        request_id: *request_id,
                        result: Ok(json!(removed)),
                    });
                }
                _ => {}
            }
        }
        (next, effects)
    }
}

fn accept_with_deadline(
    listener: &TcpListener,
    deadline: Instant,
) -> Result<(std::net::TcpStream, SocketAddr), LocalServerError> {
    let _ = listener.set_nonblocking(true);
    let res = loop {
        match listener.accept() {
            Ok(pair) => break Ok(pair),
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    break Err(LocalServerError::Io("HTTP accept timed out".into()));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => break Err(LocalServerError::Io(e.to_string())),
        }
    };
    let _ = listener.set_nonblocking(false);
    res
}

fn read_http_head_bounded(
    stream: &mut std::net::TcpStream,
    deadline: Instant,
) -> Result<Vec<u8>, LocalServerError> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(LocalServerError::Io("HTTP request read timed out".into()));
        }
        stream
            .set_read_timeout(Some(remaining))
            .map_err(|e| LocalServerError::Io(e.to_string()))?;
        match stream.read(&mut chunk) {
            Ok(0) => {
                if buf.is_empty() {
                    return Err(LocalServerError::Io("empty HTTP request".into()));
                }
                return Err(LocalServerError::Io("truncated HTTP request head".into()));
            }
            Ok(n) => {
                if buf.len() + n > callback::MAX_HTTP_REQUEST_BYTES {
                    return Err(LocalServerError::Io("HTTP request head too large".into()));
                }
                let from = buf.len().saturating_sub(3);
                buf.extend_from_slice(&chunk[..n]);
                if buf[from..].windows(4).any(|w| w == b"\r\n\r\n") {
                    return Ok(buf);
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Err(LocalServerError::Io("HTTP request read timed out".into()));
            }
            Err(e) => return Err(LocalServerError::Io(e.to_string())),
        }
    }
}

fn parse_http_head(raw: &str, expected_port: u16) -> Result<LoopbackHttpRequest, LocalServerError> {
    let mut lines = raw.split("\r\n");
    let first = lines
        .next()
        .ok_or_else(|| LocalServerError::Io("empty HTTP request".into()))?;
    let mut parts = first.split(' ');
    let method = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| LocalServerError::Io("missing HTTP method".into()))?
        .to_string();
    let target = parts
        .next()
        .filter(|s| s.starts_with('/'))
        .ok_or_else(|| LocalServerError::Io("missing HTTP target".into()))?
        .to_string();
    let version = parts.next().unwrap_or("");
    if (version != "HTTP/1.1" && version != "HTTP/1.0") || parts.next().is_some() {
        return Err(LocalServerError::Io("invalid HTTP request line".into()));
    }
    let mut headers = BTreeMap::new();
    let mut hosts = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((k, v)) = line.split_once(':') else {
            return Err(LocalServerError::Io("malformed HTTP header line".into()));
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim().to_string();
        if key == "host" {
            hosts.push(val.clone());
        }
        headers.insert(key, val);
    }
    match hosts.as_slice() {
        [host] if callback::host_is_loopback(host, expected_port) => {}
        [] => return Err(LocalServerError::Io("missing Host header".into())),
        [_] => {
            return Err(LocalServerError::Io(
                "Host header is not this loopback listener".into(),
            ))
        }
        _ => return Err(LocalServerError::Io("duplicate Host header".into())),
    }
    Ok(LoopbackHttpRequest {
        method,
        target,
        headers,
    })
}

/// Minimal FIPS 180-4 SHA-1 used exclusively for RFC 6455 `Sec-WebSocket-Accept` handshake.
fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    let _ = Sha256::new();
    out
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}
