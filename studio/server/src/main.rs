//! A development-only Studio server (LLP 1172.020 E10; LLP 1193 D3.2): one board over an
//! app directory and its scenarios, on loopback, serving the board's interface as it is and
//! the canvas's pages.
//!
//! - `GET /board` answers the board; `GET /board/<pointer>` the part a JSON pointer names.
//! - `POST /<op>` is one [`Op`] by its variant's name. The body is the variant's content as
//!   the interface serializes it; a variant that carries one string may take it as the last
//!   path segment instead (`POST /select/list`), and a unit variant takes neither.
//! - Every request must carry a loopback `Host` header for the bound port and, when present,
//!   a matching loopback `Origin` and allowed `Sec-Fetch-Site`. Every mutating `POST` also
//!   requires the per-session random bearer token (`Authorization: Bearer <token>`).
//! - An understood operation answers `200` with `{accepted, said, refused}`.
//!   A refusal carries its message and fix in that outcome record.
//!   A body that is not an operation answers `400` with the reason serde gives.
//! - Every answer carries `Exact-Launches` (hosts launched) and `Exact-Ticks` (scheduler
//!   ticks), so a client can count what the board did.
//! - Any other `GET` is a confined regular file of the canvas's built site, opened
//!   component-by-component with `O_DIRECTORY | O_NOFOLLOW` and `O_NONBLOCK`.
//!
//! The scheduler ticks on its own thread while a refresh is stale or running. Otherwise it
//! waits on a condition variable that only an operation signals, so an idle board ticks no
//! more: `Exact-Ticks` stays put.
#![forbid(unsafe_code)]
use exact_studio::api::{Bounds, Op, Said, Scenario, Studio};
use exact_studio::{Board, Hosts};
use rustix::fd::AsFd;
use rustix::fs::{openat, statat, AtFlags, FileType, Mode, OFlags, CWD};
use serde_json::{json, Value};
use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::num::IntErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const MAX_HEADER_LINE: usize = 8 * 1024;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_STATIC_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CONNECTIONS: usize = 64;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

const USAGE: &str = "usage: exact-studio-server --app DIR --scenarios FILE.json --site DIR \
--scratch DIR [--port 4740] [--live N] [--refreshes N]";

struct State {
    board: Board,
    /// A refresh may be stale or running: the scheduler ticks until one tick finds neither.
    busy: bool,
    ticks: usize,
}

struct Server {
    state: Mutex<State>,
    wake: Condvar,
    hosts: Arc<AtomicUsize>,
    connections: Arc<AtomicUsize>,
    site_dir: File,
    port: u16,
    token: String,
    io_timeout: Duration,
}

struct ConnectionGuard(Arc<AtomicUsize>);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// An answer: its status, content type and body.
type Answer = (u16, &'static str, Vec<u8>);

fn main() {
    if let Err(why) = run(std::env::args().skip(1).collect()) {
        eprintln!("exact-studio-server: {why}\n{USAGE}");
        std::process::exit(2);
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    let flag = |name: &str| {
        let at = args.iter().position(|a| a == name)?;
        args.get(at + 1).cloned()
    };
    let path = |name: &str| {
        flag(name)
            .map(PathBuf::from)
            .ok_or(format!("{name} is required"))
    };
    let number = |name: &str, unsaid: usize| match flag(name) {
        Some(n) => n
            .parse()
            .map_err(|_| format!("{name} takes a number, not `{n}`")),
        None => Ok(unsaid),
    };
    let (app, site, scratch) = (path("--app")?, path("--site")?, path("--scratch")?);
    let read = std::fs::read(path("--scenarios")?).map_err(|e| format!("--scenarios: {e}"))?;
    let scenarios: Vec<Scenario> =
        serde_json::from_slice(&read).map_err(|e| format!("--scenarios: {e}"))?;
    let declared = Bounds::DECLARED;
    let live = number("--live", declared.live)?;
    let bounds = Bounds {
        live,
        refreshes: number("--refreshes", declared.refreshes)?,
    };
    let port_num = number("--port", 4740)?;
    let port = u16::try_from(port_num)
        .map_err(|_| format!("--port must be in 0..=65535, not `{port_num}`"))?;
    let site_dir = open_site_root(&site)?;
    if read_confined_regular(&site_dir, &["index.html"]).is_none() {
        return Err(format!(
            "--site {} holds no regular index.html: build apps/studio",
            site.display()
        ));
    }
    let hosts = Arc::new(AtomicUsize::new(0));
    let mut carriers = Hosts::default();
    for host in ["engine", "web"] {
        let launches = hosts.clone();
        carriers = carriers.carrier(
            host,
            Arc::new(move |app, dir| {
                launches.fetch_add(1, Ordering::SeqCst);
                if host == "engine" {
                    return Ok(Box::new(exact_session_host_engine::Interim::launch(
                        app, dir,
                    )?));
                }
                Ok(Box::new(exact_session_web::Web::launch_at(app, dir)?))
            }),
        );
    }
    let mut board = Board::new(&app, &scratch, Arc::new(carriers), bounds)
        .map_err(|r| format!("{}: {}", r.message, r.fix))?;
    board
        .call(Op::Declare(scenarios))
        .map_err(|r| format!("{}: {}", r.message, r.fix))?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("127.0.0.1:{port}: {e}; stop what holds it or pass --port"))?;
    let bound_port = listener
        .local_addr()
        .map_err(|e| format!("local address: {e}"))?
        .port();
    let token = generate_session_token()?;
    let state = Mutex::new(State {
        board,
        busy: true,
        ticks: 0,
    });
    let server = Arc::new(Server {
        state,
        wake: Condvar::new(),
        hosts,
        connections: Arc::new(AtomicUsize::new(0)),
        site_dir,
        port: bound_port,
        token,
        io_timeout: IO_TIMEOUT,
    });
    let ticker = server.clone();
    std::thread::spawn(move || ticker.schedule());
    println!(
        "Exact Studio on http://127.0.0.1:{bound_port}/ token={}",
        server.token
    );
    let _ = std::io::stdout().flush();
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(_) => continue,
        };
        server.dispatch(stream);
    }
    Ok(())
}

fn generate_session_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("cannot generate session token: {e}"))?;
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

/// Resolves `--site` to its canonical path and acquires the root directory descriptor
/// component-by-component from `/` using `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`.
fn open_site_root(site: &Path) -> Result<File, String> {
    let canonical =
        std::fs::canonicalize(site).map_err(|e| format!("--site {}: {e}", site.display()))?;
    let mut current = openat(
        CWD,
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|e| format!("--site {}: {e}", site.display()))?;
    for component in canonical.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(part) => {
                let name = part.to_str().ok_or_else(|| {
                    format!("--site {}: non-UTF-8 path component", site.display())
                })?;
                current = open_confined_dir(&current, name).ok_or_else(|| {
                    format!(
                        "--site {}: refusing non-directory or symlink segment `{name}`",
                        site.display()
                    )
                })?;
            }
            _ => {
                return Err(format!(
                    "--site {}: unexpected path component in canonical root",
                    site.display()
                ));
            }
        }
    }
    Ok(current)
}

impl Server {
    fn try_acquire_slot(&self) -> Option<ConnectionGuard> {
        let mut current = self.connections.load(Ordering::Acquire);
        loop {
            if current >= MAX_CONNECTIONS {
                return None;
            }
            match self.connections.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(ConnectionGuard(self.connections.clone())),
                Err(next) => current = next,
            }
        }
    }

    fn dispatch(self: &Arc<Self>, mut stream: TcpStream) {
        let Some(guard) = self.try_acquire_slot() else {
            reply_busy(&mut stream);
            return;
        };
        let server = self.clone();
        if std::thread::Builder::new()
            .spawn(move || {
                let _guard = guard;
                server.answer(stream);
            })
            .is_err()
        {
            // `guard` was moved into the closure and dropped on spawn error.
            let _ = std::io::stderr().write_all(b"exact-studio-server: worker spawn failed\n");
        }
    }

    /// Tick while a refresh may be stale or running; otherwise sleep until an operation.
    fn schedule(&self) {
        let mut state = self.state.lock().unwrap();
        loop {
            while !state.busy {
                state = self.wake.wait(state).unwrap();
            }
            let said = state.board.call(Op::Tick { wait_ms: 25 });
            state.ticks += 1;
            state.busy = matches!(said, Ok(Said::Ticked { started, finished, running })
                if running > 0 || !started.is_empty() || !finished.is_empty());
            drop(state);
            std::thread::yield_now();
            state = self.state.lock().unwrap();
        }
    }

    fn answer(&self, mut stream: TcpStream) {
        let deadline = Instant::now() + self.io_timeout;
        let _ = stream.set_read_timeout(Some(self.io_timeout));
        let _ = stream.set_write_timeout(Some(self.io_timeout));
        let (status, kind, body) = match self.read(&mut stream, deadline) {
            Ok((method, path, body)) => self.route(&method, &path, &body),
            Err(answer) => answer,
        };
        let launches = self.hosts.load(Ordering::SeqCst);
        let ticks = self.state.lock().unwrap().ticks;
        let head = format!(
            "HTTP/1.1 {status} {}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
             Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
             X-Frame-Options: DENY\r\nContent-Security-Policy: frame-ancestors 'none'\r\n\
             Exact-Launches: {launches}\r\nExact-Ticks: {ticks}\r\n\
             Connection: close\r\n\r\n",
            reason(status),
            body.len()
        );
        // Allow a brief grace window to flush an already-generated error reply (e.g. 408).
        let write_deadline = deadline.max(Instant::now() + Duration::from_millis(250));
        if write_all_with_deadline(&mut stream, head.as_bytes(), write_deadline).is_ok() {
            let _ = write_all_with_deadline(&mut stream, &body, write_deadline);
        }
        let _ = stream.shutdown(std::net::Shutdown::Write);
    }

    fn allowed_host(&self, host: &str) -> bool {
        let allowed = [
            format!("127.0.0.1:{}", self.port),
            format!("localhost:{}", self.port),
            format!("[::1]:{}", self.port),
        ];
        if allowed.iter().any(|ok| host.eq_ignore_ascii_case(ok)) {
            return true;
        }
        self.port == 80
            && ["127.0.0.1", "localhost", "[::1]"]
                .iter()
                .any(|ok| host.eq_ignore_ascii_case(ok))
    }

    fn allowed_origin(&self, origin: &str) -> bool {
        let Some(rest) = origin
            .get(..7)
            .filter(|s| s.eq_ignore_ascii_case("http://"))
            .map(|_| &origin[7..])
        else {
            return false;
        };
        self.allowed_host(rest)
    }

    /// Parses and authenticates one HTTP/1.x request under an absolute deadline before
    /// reading its body.
    fn read(
        &self,
        stream: &mut TcpStream,
        deadline: Instant,
    ) -> Result<(String, String, Vec<u8>), Answer> {
        let bad = |msg: String| (400, "text/plain", msg.into_bytes());
        let forbidden = |msg: &'static str| (403, "text/plain", msg.as_bytes().to_vec());
        let read_stream = stream.try_clone().map_err(|e| bad(e.to_string()))?;
        let mut reader = BufReader::new(read_stream);
        let line = read_bounded_line(&mut reader, MAX_HEADER_LINE, deadline)?;
        let mut total_headers = line.len();
        let req_line = strip_http_crlf(&line)?;
        if req_line.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(bad("control character in request line".into()));
        }
        let mut parts = req_line.split(' ');
        let Some(method) = parts.next().filter(|m| !m.is_empty()) else {
            return Err(bad("missing HTTP method".into()));
        };
        let Some(target) = parts.next().filter(|t| !t.is_empty()) else {
            return Err(bad("missing HTTP request target".into()));
        };
        let Some(version) = parts.next().filter(|v| v.starts_with("HTTP/1.")) else {
            return Err(bad("missing or unsupported HTTP version".into()));
        };
        if parts.next().is_some() || !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
            return Err(bad("malformed HTTP request line".into()));
        }
        let method = method.to_string();
        let path = target.split('?').next().unwrap_or_default().to_string();

        let mut length: Option<usize> = None;
        let mut host: Option<String> = None;
        let mut origin: Option<String> = None;
        let mut fetch_site: Option<String> = None;
        let mut authorization: Option<String> = None;
        let mut headers = 0usize;

        loop {
            let remaining = MAX_HEADER_BYTES.saturating_sub(total_headers);
            let header = read_bounded_line(&mut reader, remaining.min(MAX_HEADER_LINE), deadline)?;
            total_headers += header.len();
            let trimmed = strip_http_crlf(&header)?;
            if trimmed.is_empty() {
                break;
            }
            headers += 1;
            if headers > MAX_HEADERS {
                return Err(bad("too many headers".into()));
            }
            let Some((k, v)) = trimmed.split_once(':') else {
                return Err(bad("malformed header".into()));
            };
            if k.is_empty() || !k.bytes().all(is_header_token) {
                return Err(bad("malformed header name".into()));
            }
            if v.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
                return Err(bad("control character in header value".into()));
            }
            let val = trim_http_ows(v);
            if k.eq_ignore_ascii_case("transfer-encoding") {
                return Err(bad("Transfer-Encoding is not supported".into()));
            } else if k.eq_ignore_ascii_case("content-length") {
                if length.is_some() {
                    return Err(bad("duplicate Content-Length header".into()));
                }
                length = Some(parse_content_length(val)?);
            } else if k.eq_ignore_ascii_case("host") {
                if host.is_some() {
                    return Err(bad("duplicate Host header".into()));
                }
                host = Some(val.to_string());
            } else if k.eq_ignore_ascii_case("origin") {
                if origin.is_some() {
                    return Err(forbidden("duplicate Origin header"));
                }
                origin = Some(val.to_string());
            } else if k.eq_ignore_ascii_case("sec-fetch-site") {
                if fetch_site.is_some() {
                    return Err(forbidden("duplicate Sec-Fetch-Site header"));
                }
                fetch_site = Some(val.to_string());
            } else if k.eq_ignore_ascii_case("authorization") {
                if authorization.is_some() {
                    return Err(forbidden("duplicate Authorization header"));
                }
                authorization = Some(val.to_string());
            }
        }

        let Some(host) = host else {
            return Err(bad("missing Host header".into()));
        };
        if !self.allowed_host(&host) {
            return Err(forbidden("Host must name this loopback Studio server"));
        }
        if let Some(origin_val) = origin.as_deref() {
            if !self.allowed_origin(origin_val) {
                return Err(forbidden("Origin must match this loopback Studio server"));
            }
        }
        if let Some(site_val) = fetch_site.as_deref() {
            let allowed = if method == "POST" {
                site_val.eq_ignore_ascii_case("same-origin")
            } else {
                site_val.eq_ignore_ascii_case("same-origin")
                    || site_val.eq_ignore_ascii_case("none")
            };
            if !allowed {
                return Err(forbidden("cross-site Studio request refused"));
            }
        }

        if method == "POST" {
            self.authorize_bearer(authorization.as_deref())?;
        }

        let length = length.unwrap_or(0);
        let body = read_exact_bounded_body(&mut reader, length, deadline)?;
        Ok((method, path, body))
    }

    fn authorize_bearer(&self, authorization: Option<&str>) -> Result<(), Answer> {
        let forbidden = || {
            (
                403,
                "text/plain",
                b"missing or invalid Studio session token".to_vec(),
            )
        };
        let Some(auth) = authorization else {
            return Err(forbidden());
        };
        let Some(rest) = auth
            .get(..7)
            .filter(|s| s.eq_ignore_ascii_case("bearer "))
            .map(|_| &auth[7..])
        else {
            return Err(forbidden());
        };
        if ct_eq(rest.as_bytes(), self.token.as_bytes()) {
            Ok(())
        } else {
            Err(forbidden())
        }
    }

    /// Injects a same-origin `fetch` wrapper into valid UTF-8 HTML `<head>` so the served
    /// Studio canvas attaches this session's bearer token only when the normalized `Request`
    /// (resolved against the real document base URL) targets `location.origin` with `POST`.
    /// Returns `None` on invalid UTF-8 so callers never serve a blank 200.
    fn inject_session_bootstrap(&self, bytes: Vec<u8>) -> Option<Vec<u8>> {
        let html = String::from_utf8(bytes).ok()?;
        let Some((before, after)) = html.split_once("<head>") else {
            return Some(html.into_bytes());
        };
        let script = format!(
            "<script>(()=>{{const f=window.fetch,t=\"{}\";window.fetch=function(u,o){{\
             const r=new Request(u,o);\
             if(r.method==='POST'&&new URL(r.url).origin===location.origin){{\
             const h=new Headers(r.headers);\
             if(!h.has('Authorization'))h.set('Authorization','Bearer '+t);\
             return f.call(this,new Request(r,{{headers:h,credentials:'omit'}}));}}\
             return f.call(this,r);}};}})();</script>",
            self.token
        );
        Some(format!("{before}<head>{script}{after}").into_bytes())
    }

    fn route(&self, method: &str, path: &str, body: &[u8]) -> Answer {
        match (method, path.strip_prefix("/board")) {
            ("POST", _) => self.operate(path, body),
            ("GET", Some(pointer)) if pointer.is_empty() || pointer.starts_with('/') => {
                let said = self.state.lock().unwrap().board.call(Op::Read);
                let Ok(Said::Board(board)) = said else {
                    unreachable!("a read answers the board")
                };
                let board = serde_json::to_value(board).expect("a board serializes");
                match board.pointer(pointer) {
                    Some(part) => (200, "application/json", part.to_string().into_bytes()),
                    None => (
                        404,
                        "text/plain",
                        format!("the board has no `{pointer}`").into(),
                    ),
                }
            }
            ("GET", _) => self.file(path),
            _ => (
                405,
                "text/plain",
                b"GET a file or the board; POST an operation".to_vec(),
            ),
        }
    }

    /// One operation, by its variant's name, as the interface deserializes it.
    fn operate(&self, path: &str, body: &[u8]) -> Answer {
        let Some(rest) = path.strip_prefix('/') else {
            return (400, "text/plain", b"path must start with /".to_vec());
        };
        let (variant, segment) = match rest.split_once('/') {
            Some((variant, segment)) => (variant, Some(decode(segment))),
            None => (rest, None),
        };
        let content = match (body.is_empty(), segment) {
            (false, _) => match serde_json::from_slice(body) {
                Ok(content) => Some(content),
                Err(e) => return (400, "text/plain", format!("the body: {e}").into_bytes()),
            },
            (true, segment) => segment.map(Value::String),
        };
        let op = match content {
            Some(content) => json!({ variant: content }),
            None => Value::String(variant.into()),
        };
        let op: Op = match serde_json::from_value(op) {
            Ok(op) => op,
            Err(e) => return (400, "text/plain", format!("`{variant}`: {e}").into_bytes()),
        };
        let mut state = self.state.lock().unwrap();
        let said = state.board.call(op);
        state.busy = true;
        self.wake.notify_one();
        let outcome = match said {
            Ok(said) => json!({"accepted":true,"said":said,"refused":null}),
            Err(refused) => json!({"accepted":false,"said":null,"refused":refused}),
        };
        (
            200,
            "application/json",
            serde_json::to_vec(&outcome).expect("an outcome serializes"),
        )
    }

    fn not_found(&self) -> Answer {
        let missing = read_confined_regular(&self.site_dir, &["404.html"]).unwrap_or_default();
        (404, "text/html; charset=utf-8", missing)
    }

    fn file(&self, path: &str) -> Answer {
        let Some(relative) = path.strip_prefix('/') else {
            return (400, "text/plain", b"path must start with /".to_vec());
        };
        if relative.contains(['\\', '\0']) {
            return self.not_found();
        }
        if relative.is_empty() {
            return match read_confined_regular(&self.site_dir, &["index.html"])
                .and_then(|bytes| self.inject_session_bootstrap(bytes))
            {
                Some(bytes) => (200, "text/html; charset=utf-8", bytes),
                None => self.not_found(),
            };
        }
        let trailing_slash = relative.ends_with('/');
        let trimmed = relative.strip_suffix('/').unwrap_or(relative);
        if trimmed.is_empty() {
            return self.not_found();
        }
        let segments: Vec<&str> = trimmed.split('/').collect();
        if segments
            .iter()
            .any(|s| s.is_empty() || *s == "." || *s == "..")
        {
            return self.not_found();
        }
        let Some((bytes, file_name)) =
            read_confined_site_path(&self.site_dir, &segments, trailing_slash)
        else {
            return self.not_found();
        };
        let kind = match Path::new(file_name).extension().and_then(|e| e.to_str()) {
            Some("html") => "text/html; charset=utf-8",
            Some("json") => "application/json",
            Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            _ => "application/octet-stream",
        };
        let bytes = if kind == "text/html; charset=utf-8" {
            let Some(injected) = self.inject_session_bootstrap(bytes) else {
                return self.not_found();
            };
            injected
        } else {
            bytes
        };
        (200, kind, bytes)
    }
}

fn reply_busy(stream: &mut TcpStream) {
    let _ = stream.set_nonblocking(true);
    let body = b"too many concurrent Studio connections";
    let reply = format!(
        "HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{}",
        body.len(),
        std::str::from_utf8(body).unwrap()
    );
    let raw = reply.as_bytes();
    let mut written = 0usize;
    while written < raw.len() {
        match stream.write(&raw[written..]) {
            Ok(0) => break,
            Ok(n) => written += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut drain = [0u8; 1024];
    let mut drained = 0usize;
    while drained < 64 * 1024 {
        let limit = drain.len().min(64 * 1024 - drained);
        match stream.read(&mut drain[..limit]) {
            Ok(0) => break,
            Ok(n) => drained += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn is_safe_segment(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// Walks `segments` beneath `site_dir` opening every intermediate directory with
/// `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`. If the leaf is a directory, opens its
/// `index.html` through the same confined regular-file check.
fn read_confined_site_path<'a>(
    site_dir: &File,
    segments: &[&'a str],
    require_dir: bool,
) -> Option<(Vec<u8>, &'a str)> {
    let (leaf, parents) = segments.split_last()?;
    if !is_safe_segment(leaf) {
        return None;
    }
    let mut current: Option<File> = None;
    for &dir_name in parents {
        let opened = open_confined_dir(current.as_ref().unwrap_or(site_dir), dir_name)?;
        current = Some(opened);
    }
    let parent = current.as_ref().unwrap_or(site_dir);
    let st = statat(parent, *leaf, AtFlags::SYMLINK_NOFOLLOW).ok()?;
    match FileType::from_raw_mode(st.st_mode) {
        FileType::Directory => {
            let dir = open_confined_dir(parent, leaf)?;
            let bytes = read_confined_leaf(&dir, "index.html")?;
            Some((bytes, "index.html"))
        }
        FileType::RegularFile if !require_dir => {
            let bytes = read_confined_leaf(parent, leaf)?;
            Some((bytes, *leaf))
        }
        _ => None,
    }
}

fn read_confined_regular(site_dir: &File, segments: &[&str]) -> Option<Vec<u8>> {
    let (leaf, parents) = segments.split_last()?;
    let mut current: Option<File> = None;
    for &dir_name in parents {
        let opened = open_confined_dir(current.as_ref().unwrap_or(site_dir), dir_name)?;
        current = Some(opened);
    }
    read_confined_leaf(current.as_ref().unwrap_or(site_dir), leaf)
}

fn open_confined_dir(parent: impl AsFd, name: &str) -> Option<File> {
    if !is_safe_segment(name) {
        return None;
    }
    openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()
    .map(File::from)
}

fn read_confined_leaf(parent: impl AsFd, name: &str) -> Option<Vec<u8>> {
    if !is_safe_segment(name) {
        return None;
    }
    let st = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
        return None;
    }
    let file = openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()
    .map(File::from)?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_STATIC_FILE_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len().min(64 * 1024) as usize);
    file.take(MAX_STATIC_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_STATIC_FILE_BYTES {
        return None;
    }
    Some(bytes)
}

fn trim_http_ows(s: &str) -> &str {
    s.trim_matches([' ', '\t'])
}

fn is_header_token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

fn parse_content_length(raw: &str) -> Result<usize, Answer> {
    if raw.is_empty()
        || !raw.bytes().all(|b| b.is_ascii_digit())
        || (raw.len() > 1 && raw.starts_with('0'))
    {
        return Err((400, "text/plain", b"invalid Content-Length".to_vec()));
    }
    match raw.parse::<usize>() {
        Ok(n) if n <= MAX_BODY_BYTES => Ok(n),
        Ok(n) => Err((
            413,
            "text/plain",
            format!("Content-Length {n} exceeds {MAX_BODY_BYTES} bytes").into_bytes(),
        )),
        Err(e) if *e.kind() == IntErrorKind::PosOverflow => Err((
            413,
            "text/plain",
            format!("Content-Length exceeds {MAX_BODY_BYTES} bytes").into_bytes(),
        )),
        Err(_) => Err((400, "text/plain", b"invalid Content-Length".to_vec())),
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

fn strip_http_crlf(line: &str) -> Result<&str, Answer> {
    let Some(without_lf) = line.strip_suffix('\n') else {
        return Err((400, "text/plain", b"truncated HTTP header line".to_vec()));
    };
    let trimmed = without_lf.strip_suffix('\r').unwrap_or(without_lf);
    if trimmed.contains('\r') {
        return Err((400, "text/plain", b"bare CR in HTTP header line".to_vec()));
    }
    Ok(trimmed)
}

fn set_remaining_read_timeout(stream: &TcpStream, deadline: Instant) -> Result<(), Answer> {
    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
        return Err((408, "text/plain", b"request timed out".to_vec()));
    };
    if remaining.is_zero() {
        return Err((408, "text/plain", b"request timed out".to_vec()));
    }
    stream
        .set_read_timeout(Some(remaining))
        .map_err(|e| (400, "text/plain", e.to_string().into_bytes()))
}

fn write_all_with_deadline(
    stream: &mut TcpStream,
    bytes: &[u8],
    deadline: Instant,
) -> std::io::Result<()> {
    let mut written = 0usize;
    while written < bytes.len() {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "response write timed out",
            ));
        };
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "response write timed out",
            ));
        }
        stream.set_write_timeout(Some(remaining))?;
        match stream.write(&bytes[written..]) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    ErrorKind::WriteZero,
                    "socket closed during write",
                ));
            }
            Ok(n) => written += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn read_bounded_line(
    reader: &mut BufReader<TcpStream>,
    max_bytes: usize,
    deadline: Instant,
) -> Result<String, Answer> {
    let mut buf = Vec::new();
    let limit = max_bytes.saturating_add(1);
    loop {
        if Instant::now() >= deadline {
            return Err((408, "text/plain", b"request timed out".to_vec()));
        }
        set_remaining_read_timeout(reader.get_ref(), deadline)?;
        let avail = match reader.fill_buf() {
            Ok([]) => return Err((400, "text/plain", b"truncated HTTP header".to_vec())),
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                return Err((408, "text/plain", b"request timed out".to_vec()));
            }
            Err(e) => return Err((400, "text/plain", e.to_string().into_bytes())),
        };
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > max_bytes {
                reader.consume(take);
                return Err((400, "text/plain", b"request header too large".to_vec()));
            }
            buf.extend_from_slice(&avail[..take]);
            reader.consume(take);
            if Instant::now() >= deadline {
                return Err((408, "text/plain", b"request timed out".to_vec()));
            }
            return String::from_utf8(buf)
                .map_err(|_| (400, "text/plain", b"request header must be UTF-8".to_vec()));
        }
        let take = avail.len().min(limit.saturating_sub(buf.len()));
        buf.extend_from_slice(&avail[..take]);
        reader.consume(take);
        if buf.len() > max_bytes {
            return Err((400, "text/plain", b"request header too large".to_vec()));
        }
    }
}

fn read_exact_bounded_body(
    reader: &mut BufReader<TcpStream>,
    length: usize,
    deadline: Instant,
) -> Result<Vec<u8>, Answer> {
    let mut body = Vec::with_capacity(length.min(64 * 1024));
    let mut buf = [0u8; 8192];
    while body.len() < length {
        set_remaining_read_timeout(reader.get_ref(), deadline)?;
        let want = (length - body.len()).min(buf.len());
        match reader.read(&mut buf[..want]) {
            Ok(0) => {
                return Err((
                    400,
                    "text/plain",
                    format!(
                        "truncated body: expected {length} bytes, got {}",
                        body.len()
                    )
                    .into_bytes(),
                ));
            }
            Ok(n) => body.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                return Err((408, "text/plain", b"request timed out".to_vec()));
            }
            Err(e) => return Err((400, "text/plain", e.to_string().into_bytes())),
        }
    }
    Ok(body)
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        503 => "Service Unavailable",
        _ => "Conflict",
    }
}

/// A path segment with its `%XX` escapes decoded.
fn decode(segment: &str) -> String {
    let (bytes, mut out, mut at) = (segment.as_bytes(), vec![], 0);
    while at < bytes.len() {
        let hex = segment
            .get(at + 1..at + 3)
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[at], hex) {
            (b'%', Some(byte)) => (out.push(byte), at += 3),
            (byte, _) => (out.push(byte), at += 1),
        };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Shutdown;

    struct Fixture {
        dir: PathBuf,
        addr: std::net::SocketAddr,
        server: Arc<Server>,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            Self::with_timeout(name, IO_TIMEOUT)
        }

        fn with_timeout(name: &str, io_timeout: Duration) -> Self {
            let dir = PathBuf::from(format!("/tmp/exss-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let app = dir.join("app");
            let site = dir.join("site");
            let scratch = dir.join("scratch");
            std::fs::create_dir_all(&app).unwrap();
            std::fs::create_dir_all(&site).unwrap();
            std::fs::write(app.join("app.contract"), "view Main {}\n").unwrap();
            std::fs::write(
                site.join("index.html"),
                "<!doctype html><html><head></head><body>ok</body></html>",
            )
            .unwrap();
            std::fs::write(site.join("404.html"), "missing").unwrap();
            let board =
                Board::new(&app, &scratch, Arc::new(Hosts::default()), Bounds::DECLARED).unwrap();
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            let server = Arc::new(Server {
                state: Mutex::new(State {
                    board,
                    busy: false,
                    ticks: 0,
                }),
                wake: Condvar::new(),
                hosts: Arc::new(AtomicUsize::new(0)),
                connections: Arc::new(AtomicUsize::new(0)),
                site_dir: open_site_root(&site).unwrap(),
                port: addr.port(),
                token: generate_session_token().unwrap(),
                io_timeout,
            });
            let accept_server = server.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    accept_server.dispatch(stream);
                }
            });
            Fixture { dir, addr, server }
        }

        fn host(&self) -> String {
            format!("127.0.0.1:{}", self.addr.port())
        }

        fn origin(&self) -> String {
            format!("http://127.0.0.1:{}", self.addr.port())
        }

        fn token(&self) -> &str {
            &self.server.token
        }

        fn send(&self, raw: &[u8]) -> String {
            self.send_with_shutdown(raw, false)
        }

        fn send_with_shutdown(&self, raw: &[u8], shutdown_write: bool) -> String {
            let mut stream = TcpStream::connect(self.addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream.write_all(raw).unwrap();
            if shutdown_write {
                let _ = stream.shutdown(Shutdown::Write);
            }
            let mut reply = Vec::new();
            stream.read_to_end(&mut reply).unwrap();
            String::from_utf8(reply).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = &self.server;
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn confined_open_rejects_traversal_intermediate_symlinks_and_in_site_fifos() {
        let fixture = Fixture::new("traversal");
        let host = fixture.host();
        let outside = fixture.dir.join("outside.txt");
        let outside_dir = fixture.dir.join("outside_dir");
        std::fs::create_dir_all(&outside_dir).unwrap();
        std::fs::write(&outside, "secret").unwrap();
        std::fs::write(outside_dir.join("secret.txt"), "nested-secret").unwrap();

        #[cfg(unix)]
        {
            // FIFO outside site reached via traversal.
            let fifo = fixture.dir.join("trap.fifo");
            let status = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap();
            assert!(status.success());
            let req = format!(
                "GET /../../../../../../../..{} HTTP/1.1\r\nHost: {host}\r\n\r\n",
                fifo.display()
            );
            let reply = fixture.send(req.as_bytes());
            assert!(
                reply.starts_with("HTTP/1.1 404 Not Found\r\n"),
                "traversal to FIFO must return 404 immediately: {reply:?}"
            );

            // FIFO placed directly inside --site must never block on open.
            let site_fifo = fixture.dir.join("site/local.fifo");
            let status = std::process::Command::new("mkfifo")
                .arg(&site_fifo)
                .status()
                .unwrap();
            assert!(status.success());
            let reply = fixture
                .send(format!("GET /local.fifo HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes());
            assert!(
                reply.starts_with("HTTP/1.1 404 Not Found\r\n"),
                "FIFO inside site must return 404 immediately: {reply:?}"
            );

            // Leaf symlink escaping site.
            let escape = fixture.dir.join("site/escape.txt");
            std::os::unix::fs::symlink(&outside, &escape).unwrap();
            let reply = fixture
                .send(format!("GET /escape.txt HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes());
            assert!(
                reply.starts_with("HTTP/1.1 404 Not Found\r\n"),
                "leaf symlink must return 404: {reply:?}"
            );
            assert!(!reply.contains("secret"));

            // Intermediate directory symlink escaping site (O_DIRECTORY | O_NOFOLLOW).
            let link_dir = fixture.dir.join("site/assets");
            std::os::unix::fs::symlink(&outside_dir, &link_dir).unwrap();
            let reply = fixture.send(
                format!("GET /assets/secret.txt HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes(),
            );
            assert!(
                reply.starts_with("HTTP/1.1 404 Not Found\r\n"),
                "intermediate symlink dir must return 404: {reply:?}"
            );
            assert!(!reply.contains("nested-secret"));

            // Symlinked 404.html inside site must never leak outside content.
            std::fs::remove_file(fixture.dir.join("site/404.html")).unwrap();
            std::os::unix::fs::symlink(&outside, fixture.dir.join("site/404.html")).unwrap();
            let reply = fixture
                .send(format!("GET /does-not-exist HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes());
            assert!(reply.starts_with("HTTP/1.1 404 Not Found\r\n"), "{reply:?}");
            assert!(!reply.contains("secret"));
            assert!(!reply.contains(fixture.token()));
        }

        // Non-UTF-8 HTML file returns 404 instead of blank 200.
        std::fs::write(fixture.dir.join("site/bad.html"), [0xff, 0xfe, 0xfd]).unwrap();
        let bad_html =
            fixture.send(format!("GET /bad.html HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes());
        assert!(
            bad_html.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "{bad_html:?}"
        );

        let req = format!(
            "GET /../../../../../../../..{} HTTP/1.1\r\nHost: {host}\r\n\r\n",
            outside.display()
        );
        let reply = fixture.send(req.as_bytes());
        assert!(reply.starts_with("HTTP/1.1 404 Not Found\r\n"), "{reply:?}");
        assert!(!reply.contains("secret"));

        let ok = fixture.send(format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes());
        assert!(ok.starts_with("HTTP/1.1 200 OK\r\n"), "{ok:?}");
        assert!(ok.contains("X-Frame-Options: DENY"));
        assert!(ok.contains("new Request(u,o)"));
        assert!(ok.contains("credentials:'omit'"));
        assert!(ok.contains(fixture.token()));
        assert!(ok.ends_with("<body>ok</body></html>"));
    }

    #[test]
    fn host_origin_fetch_site_and_bearer_token_are_enforced() {
        let fixture = Fixture::new("auth");
        let host = fixture.host();
        let origin = fixture.origin();
        let token = fixture.token().to_string();

        // Missing or duplicate Host -> 400.
        assert!(fixture
            .send(b"GET / HTTP/1.1\r\n\r\n")
            .starts_with("HTTP/1.1 400 Bad Request\r\n"));
        assert!(fixture
            .send(format!("GET / HTTP/1.1\r\nHost: {host}\r\nHost: {host}\r\n\r\n").as_bytes())
            .starts_with("HTTP/1.1 400 Bad Request\r\n"));

        // DNS rebinding / wrong-port Host -> 403.
        for bad_host in [
            format!("evil.example:{}", fixture.addr.port()),
            "127.0.0.1:9999".into(),
            "127.0.0.1".into(),
        ] {
            let reply =
                fixture.send(format!("GET / HTTP/1.1\r\nHost: {bad_host}\r\n\r\n").as_bytes());
            assert!(
                reply.starts_with("HTTP/1.1 403 Forbidden\r\n"),
                "bad host `{bad_host}` must 403: {reply:?}"
            );
            assert!(!reply.contains(&token));
        }

        // Cross-origin / wrong-port / null Origin -> 403 even with valid token.
        for bad_origin in [
            "https://evil.example",
            "http://127.0.0.1:9999",
            "null",
            &format!("https://127.0.0.1:{}", fixture.addr.port()),
        ] {
            let req = format!(
                "POST /read HTTP/1.1\r\nHost: {host}\r\nOrigin: {bad_origin}\r\n\
                 Authorization: Bearer {token}\r\n\r\n"
            );
            let reply = fixture.send(req.as_bytes());
            assert!(
                reply.starts_with("HTTP/1.1 403 Forbidden\r\n"),
                "bad origin `{bad_origin}` must 403: {reply:?}"
            );
        }

        // Cross-site and same-site (other port) Sec-Fetch-Site -> 403.
        for bad_site in ["cross-site", "same-site"] {
            let reply = fixture.send(
                format!("GET / HTTP/1.1\r\nHost: {host}\r\nSec-Fetch-Site: {bad_site}\r\n\r\n")
                    .as_bytes(),
            );
            assert!(
                reply.starts_with("HTTP/1.1 403 Forbidden\r\n"),
                "Sec-Fetch-Site `{bad_site}` must 403: {reply:?}"
            );
            assert!(!reply.contains(&token));
        }

        // Unauthenticated POST or wrong/malformed bearer token -> 403.
        for req in [
            format!("POST /read HTTP/1.1\r\nHost: {host}\r\n\r\n"),
            format!("POST /read HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\n\r\n"),
            format!(
                "POST /read HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer deadbeef\r\n\r\n"
            ),
            format!("POST /read HTTP/1.1\r\nHost: {host}\r\nAuthorization: Basic {token}\r\n\r\n"),
        ] {
            let reply = fixture.send(req.as_bytes());
            assert!(
                reply.starts_with("HTTP/1.1 403 Forbidden\r\n"),
                "unauthenticated POST must 403: {reply:?}"
            );
        }

        // Valid bearer token POST -> 200 (with or without matching same-origin Origin).
        let ok_bearer = fixture.send(
            format!("POST /read HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\r\n")
                .as_bytes(),
        );
        assert!(
            ok_bearer.starts_with("HTTP/1.1 200 OK\r\n"),
            "{ok_bearer:?}"
        );

        let ok_browser = fixture.send(
            format!(
                "POST /read HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\n\
                 Sec-Fetch-Site: same-origin\r\nAuthorization: Bearer {token}\r\n\r\n"
            )
            .as_bytes(),
        );
        assert!(
            ok_browser.starts_with("HTTP/1.1 200 OK\r\n"),
            "{ok_browser:?}"
        );
    }

    #[test]
    fn malformed_post_paths_and_truncated_headers_return_400() {
        let fixture = Fixture::new("post-paths");
        let host = fixture.host();
        let token = fixture.token().to_string();
        for target in ["?x", "é", "select"] {
            let request = format!(
                "POST {target} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\r\n"
            );
            let reply = fixture.send(request.as_bytes());
            assert!(
                reply.starts_with("HTTP/1.1 400 Bad Request\r\n"),
                "expected 400 for malformed POST `{target}`, got {reply:?}"
            );
        }

        // Premature EOF without terminating blank line must never execute POST.
        for truncated in [
            format!("POST /read HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}"),
            format!("POST /read HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n"),
        ] {
            let reply = fixture.send_with_shutdown(truncated.as_bytes(), true);
            assert!(
                reply.starts_with("HTTP/1.1 400 Bad Request\r\n"),
                "truncated header must return 400: {reply:?}"
            );
        }

        // Bare / repeated CR in header line -> 400.
        let bare_cr = format!("GET / HTTP/1.1\r\r\nHost: {host}\r\n\r\n");
        assert!(fixture
            .send(bare_cr.as_bytes())
            .starts_with("HTTP/1.1 400 Bad Request\r\n"));
    }

    #[test]
    fn oversized_malformed_headers_and_connection_cap_are_enforced() {
        let fixture = Fixture::new("limits");
        let host = fixture.host();
        let token = fixture.token().to_string();

        // > 4 MiB body cap -> 413.
        for length in [
            (MAX_BODY_BYTES + 1).to_string(),
            "999999999999999".into(),
            "999999999999999999999999999".into(),
        ] {
            let req = format!(
                "POST /read HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\
                 Content-Length: {length}\r\n\r\n"
            );
            let reply = fixture.send(req.as_bytes());
            assert!(
                reply.starts_with("HTTP/1.1 413 Payload Too Large\r\n"),
                "expected 413 for Content-Length {length}, got {reply:?}"
            );
        }

        // Strict Content-Length grammar (reject leading +, -, leading zero, duplicate, TE).
        for bad_hdr in [
            "Content-Length: +4",
            "Content-Length: -1",
            "Content-Length: 010",
            "Content-Length: 4\u{00a0}",
            "Content-Length: 0\r\nContent-Length: 0",
            "Transfer-Encoding: chunked",
        ] {
            let req = format!(
                "POST /read HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\
                 {bad_hdr}\r\n\r\n"
            );
            let reply = fixture.send(req.as_bytes());
            assert!(
                reply.starts_with("HTTP/1.1 400 Bad Request\r\n"),
                "expected 400 for `{bad_hdr}`, got {reply:?}"
            );
        }

        // > 16 KiB total headers -> 400.
        let big_headers = format!(
            "GET / HTTP/1.1\r\nHost: {host}\r\n{}\r\n",
            format!("X-Pad: {}\r\n", "a".repeat(1024)).repeat(17)
        );
        assert!(fixture
            .send(big_headers.as_bytes())
            .starts_with("HTTP/1.1 400 Bad Request\r\n"));

        // Header count flood -> 400.
        let many_headers = format!(
            "GET / HTTP/1.1\r\nHost: {host}\r\n{}\r\n",
            "X-Pad: v\r\n".repeat(MAX_HEADERS + 1)
        );
        let reply = fixture.send(many_headers.as_bytes());
        assert!(
            reply.starts_with("HTTP/1.1 400 Bad Request\r\n"),
            "expected 400 for header flood, got {reply:?}"
        );

        // Connection cap saturates cleanly via real ConnectionGuards with 503 and recovers on drop.
        let wait_until = Instant::now() + Duration::from_secs(2);
        while fixture.server.connections.load(Ordering::Acquire) != 0 {
            assert!(
                Instant::now() < wait_until,
                "prior worker did not release slot"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let guards: Vec<_> = (0..MAX_CONNECTIONS)
            .map(|_| fixture.server.try_acquire_slot().expect("slot available"))
            .collect();
        let busy = fixture.send(format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes());
        assert!(
            busy.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
            "expected 503 at connection cap: {busy:?}"
        );
        drop(guards);

        let ok = fixture.send(format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes());
        assert!(
            ok.starts_with("HTTP/1.1 200 OK\r\n"),
            "server must remain healthy after rejecting oversized requests: {ok:?}"
        );
    }

    #[test]
    fn slow_trickle_header_hits_absolute_deadline_and_releases_slot() {
        let fixture = Fixture::with_timeout("trickle", Duration::from_millis(300));
        let start = Instant::now();
        let mut reader = TcpStream::connect(fixture.addr).unwrap();
        reader
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut writer = reader.try_clone().unwrap();
        // Keep dribbling one byte every 50 ms for up to 3 s (far past the 900 ms ceiling),
        // while reading concurrently so an inactivity-only timeout cannot pass this test.
        let trickle = std::thread::spawn(move || {
            for _ in 0..60 {
                if writer.write_all(b"G").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let mut reply = Vec::new();
        let _ = reader.read_to_end(&mut reply);
        let elapsed = start.elapsed();
        let reply = String::from_utf8(reply).unwrap();
        assert!(
            reply.starts_with("HTTP/1.1 408 Request Timeout\r\n"),
            "trickling header must return 408 while bytes continue arriving: {reply:?}"
        );
        assert!(
            elapsed < Duration::from_millis(900),
            "trickling header elapsed {elapsed:?}, exceeding absolute deadline window"
        );
        let wait_until = Instant::now() + Duration::from_secs(1);
        while fixture.server.connections.load(Ordering::Acquire) != 0 {
            assert!(
                Instant::now() < wait_until,
                "timed-out worker did not release slot"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(reader);
        let _ = trickle.join();
    }
}
