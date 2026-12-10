//! Loopback HTTP dev server with run-unique generations, `routes.json` resolution,
//! and response-only reload injection so `exact-static-web` stays untouched (LLP 1199 D4).

use exact_op::Verdict;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const RELOAD_SCRIPT: &str = r#"<script>(function(){var v=null;setInterval(function(){fetch("/__exact_dev/version",{cache:"no-store"}).then(function(r){return r.text()}).then(function(t){if(v===null){v=t}else if(v!==t){location.reload()}}).catch(function(){})},400)})();</script>"#;

#[derive(Clone, Debug)]
pub struct RouteRow {
    pub pattern: String,
    pub document: String,
    pub status: Option<u16>,
    pub redirect: Option<String>,
}

#[derive(Clone, Debug)]
struct ActiveState {
    revision: String,
    dir: Option<PathBuf>,
    routes: Vec<RouteRow>,
    error_html: Option<String>,
}

pub struct BuildOutcome {
    pub passed: bool,
    pub revision: String,
    pub summary: String,
    pub warnings: Vec<String>,
}

pub struct DevServer {
    app: PathBuf,
    run_id: String,
    run_root: PathBuf,
    port: u16,
    generation: u64,
    retained: Vec<PathBuf>,
    session: contract::CompileSession,
    state: Arc<RwLock<ActiveState>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl DevServer {
    pub fn bind(app: PathBuf, requested_port: Option<u16>) -> Result<Self, String> {
        let listener = match requested_port {
            Some(port) => TcpListener::bind(("127.0.0.1", port))
                .map_err(|e| format!("cannot bind 127.0.0.1:{port}: {e}"))?,
            None => bind_range(8765, 8864)?,
        };
        let port = listener
            .local_addr()
            .map_err(|e| format!("read bound port: {e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("configure listener: {e}"))?;

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let run_id = format!("{}-{now_ms}", std::process::id());
        let web_root = app.join(".exact/dev-web");
        prune_stale_runs(&web_root);
        let run_root = web_root.join(format!("run-{run_id}"));
        fs::create_dir_all(&run_root).map_err(|e| format!("create {}: {e}", run_root.display()))?;

        let state = Arc::new(RwLock::new(ActiveState {
            revision: format!("{run_id}-0"),
            dir: None,
            routes: Vec::new(),
            error_html: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_state = Arc::clone(&state);
        let worker_stop = Arc::clone(&stop);
        let worker = thread::spawn(move || serve_loop(listener, worker_state, worker_stop));

        Ok(Self {
            app,
            run_id,
            run_root,
            port,
            generation: 0,
            retained: Vec::new(),
            session: contract::CompileSession::new(),
            state,
            stop,
            worker: Some(worker),
        })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    #[cfg(test)]
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn rebuilds(&self) -> u64 {
        self.generation
    }

    pub fn rebuild(&mut self) -> BuildOutcome {
        self.generation += 1;
        let gen = self.generation;
        let revision = format!("{}-{gen}", self.run_id);
        let out = self.run_root.join(format!("gen-{gen}"));
        let envelope = exact_static_web::build_in_session(
            &exact_static_web::Build {
                app: self.app.clone(),
                out: out.clone(),
                development: true,
                fragment: None,
            },
            &mut self.session,
            exact_static_web::Measure::RawOnly,
        );
        if envelope.verdict == Verdict::Pass {
            let routes = read_routes(&out);
            let warnings = envelope
                .findings
                .iter()
                .map(exact_diag::render)
                .collect::<Vec<_>>();
            if let Ok(mut guard) = self.state.write() {
                *guard = ActiveState {
                    revision: revision.clone(),
                    dir: Some(out.clone()),
                    routes,
                    error_html: None,
                };
            }
            self.retained.push(out);
            while self.retained.len() > 2 {
                let old = self.retained.remove(0);
                let _ = fs::remove_dir_all(old);
            }
            BuildOutcome {
                passed: true,
                revision,
                summary: envelope.text,
                warnings,
            }
        } else {
            let _ = fs::remove_dir_all(&out);
            let details: Vec<String> = envelope.findings.iter().map(exact_diag::render).collect();
            let text = if details.is_empty() {
                envelope.text.clone()
            } else {
                details.join("\n\n")
            };
            let error_html = render_error_page(&text);
            if let Ok(mut guard) = self.state.write() {
                guard.revision = revision.clone();
                guard.error_html = Some(error_html);
            }
            BuildOutcome {
                passed: false,
                revision,
                summary: text,
                warnings: Vec::new(),
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for DevServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn bind_range(from: u16, to: u16) -> Result<TcpListener, String> {
    let mut last = None;
    for port in from..=to {
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => return Ok(listener),
            Err(err) => last = Some(err),
        }
    }
    Err(format!(
        "no free loopback port in {from}..={to}: {}",
        last.map_or_else(|| "unavailable".into(), |e| e.to_string())
    ))
}

fn prune_stale_runs(web_root: &Path) {
    let Ok(entries) = fs::read_dir(web_root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(rest) = name.strip_prefix("run-") else {
            continue;
        };
        let Some(pid_str) = rest.split('-').next() else {
            continue;
        };
        if let Ok(pid) = pid_str.parse::<u32>() {
            if pid != std::process::id() && !pid_alive(pid) {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        std::process::Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

fn read_routes(dir: &Path) -> Vec<RouteRow> {
    let Ok(text) = fs::read_to_string(dir.join("routes.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| {
                let pattern = item
                    .get("pattern")
                    .or_else(|| item.get("url"))
                    .and_then(|v| v.as_str())?
                    .to_string();
                let document = item.get("document")?.as_str()?.to_string();
                let status = item
                    .get("status")
                    .and_then(|v| v.as_u64())
                    .and_then(|n| u16::try_from(n).ok());
                let redirect = item
                    .get("redirect")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                Some(RouteRow {
                    pattern,
                    document,
                    status,
                    redirect,
                })
            })
            .collect(),
        serde_json::Value::Object(map) => map
            .into_iter()
            .filter_map(|(pattern, doc)| {
                Some(RouteRow {
                    pattern,
                    document: doc.as_str()?.to_string(),
                    status: None,
                    redirect: None,
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn serve_loop(listener: TcpListener, state: Arc<RwLock<ActiveState>>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let snapshot = state.read().ok().map(|s| s.clone());
                if let Some(snapshot) = snapshot {
                    handle_connection(stream, &snapshot);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn handle_connection(mut stream: TcpStream, state: &ActiveState) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() || request_line.is_empty() {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    if !matches!(method, "GET" | "HEAD") {
        write_response(
            &mut stream,
            405,
            "Method Not Allowed",
            "text/plain; charset=utf-8",
            b"Method Not Allowed",
            None,
            method == "HEAD",
        );
        return;
    }
    let path = raw_target.split('?').next().unwrap_or("/");
    if path == "/__exact_dev/version" {
        write_response(
            &mut stream,
            200,
            "OK",
            "text/plain; charset=utf-8",
            state.revision.as_bytes(),
            None,
            method == "HEAD",
        );
        return;
    }
    if let Some(ref error_html) = state.error_html {
        let body = inject_reload(error_html.as_bytes());
        write_response(
            &mut stream,
            500,
            "Internal Server Error",
            "text/html; charset=utf-8",
            &body,
            None,
            method == "HEAD",
        );
        return;
    }
    let Some(ref dir) = state.dir else {
        write_response(
            &mut stream,
            503,
            "Service Unavailable",
            "text/plain; charset=utf-8",
            b"Building...",
            None,
            method == "HEAD",
        );
        return;
    };

    match resolve_request(dir, &state.routes, path) {
        Resolved::Redirect { status, location } => {
            write_response(
                &mut stream,
                status,
                reason_phrase(status),
                "text/plain; charset=utf-8",
                b"",
                Some(&location),
                true,
            );
        }
        Resolved::File {
            status,
            content_type,
            body,
        } => {
            let payload = if content_type.starts_with("text/html") {
                inject_reload(&body)
            } else {
                body
            };
            write_response(
                &mut stream,
                status,
                reason_phrase(status),
                content_type,
                &payload,
                None,
                method == "HEAD",
            );
        }
    }
}

enum Resolved {
    Redirect {
        status: u16,
        location: String,
    },
    File {
        status: u16,
        content_type: &'static str,
        body: Vec<u8>,
    },
}

fn resolve_request(dir: &Path, routes: &[RouteRow], raw_path: &str) -> Resolved {
    // 1. Check routes.json exact redirects & patterns first for canonical handling.
    if let Some(row) = match_route(routes, raw_path) {
        if let Some(ref target) = row.redirect {
            return Resolved::Redirect {
                status: row.status.unwrap_or(308),
                location: target.clone(),
            };
        }
        if let Some(file) = safe_join(dir, &row.document) {
            if let Ok(body) = fs::read(&file) {
                return Resolved::File {
                    status: row.status.unwrap_or(200),
                    content_type: content_type_for(&file),
                    body,
                };
            }
        }
    }

    // 2. Direct static asset under `dir`.
    let trimmed = raw_path.trim_start_matches('/');
    let rel = if trimmed.is_empty() {
        "index.html".to_string()
    } else {
        trimmed.to_string()
    };
    if let Some(file) = safe_join(dir, &rel) {
        if file.is_file() {
            if let Ok(body) = fs::read(&file) {
                return Resolved::File {
                    status: 200,
                    content_type: content_type_for(&file),
                    body,
                };
            }
        }
        let nested = file.join("index.html");
        if nested.is_file() {
            if let Ok(body) = fs::read(&nested) {
                return Resolved::File {
                    status: 200,
                    content_type: "text/html; charset=utf-8",
                    body,
                };
            }
        }
    }

    // 3. Dedicated 404.html when present, else plain 404.
    let not_found = dir.join("404.html");
    if let Ok(body) = fs::read(&not_found) {
        return Resolved::File {
            status: 404,
            content_type: "text/html; charset=utf-8",
            body,
        };
    }
    Resolved::File {
        status: 404,
        content_type: "text/html; charset=utf-8",
        body: b"<!doctype html><html><body><h1>404 Not Found</h1></body></html>".to_vec(),
    }
}

pub fn match_route<'a>(routes: &'a [RouteRow], path: &str) -> Option<&'a RouteRow> {
    // Exact pattern match before parametric match.
    if let Some(exact) = routes.iter().find(|r| r.pattern == path) {
        return Some(exact);
    }
    let req_parts: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    routes.iter().find(|row| {
        if !row.pattern.contains(':') {
            return false;
        }
        let pat_parts: Vec<&str> = row
            .pattern
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        pat_parts.len() == req_parts.len()
            && pat_parts
                .iter()
                .zip(&req_parts)
                .all(|(p, r)| p.starts_with(':') || p == r)
    })
}

fn safe_join(base: &Path, relative: &str) -> Option<PathBuf> {
    let mut path = base.to_path_buf();
    for comp in Path::new(relative).components() {
        match comp {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(path)
}

fn inject_reload(html_bytes: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(html_bytes);
    if let Some(at) = text.rfind("</body>") {
        let mut out = String::with_capacity(text.len() + RELOAD_SCRIPT.len());
        out.push_str(&text[..at]);
        out.push_str(RELOAD_SCRIPT);
        out.push_str(&text[at..]);
        out.into_bytes()
    } else {
        let mut out = text.into_owned();
        out.push_str(RELOAD_SCRIPT);
        out.into_bytes()
    }
}

fn render_error_page(diagnostics: &str) -> String {
    let escaped = diagnostics
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Build failed</title>\
         <style>body{{font-family:ui-monospace,monospace;padding:24px;background:#161618;color:#f5f5f7}}\
         h1{{color:#ff6961;font-size:18px}}pre{{white-space:pre-wrap;line-height:1.45}}</style></head>\
         <body><h1>Exact dev: build failed</h1><pre>{escaped}</pre></body></html>"
    )
}

fn content_type_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("wasm") => "application/wasm",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        308 => "Permanent Redirect",
        404 => "Not Found",
        405 => "Method Not Allowed",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
    location: Option<&str>,
    head_only: bool,
) {
    let mut header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(loc) = location {
        header.push_str(&format!("Location: {loc}\r\n"));
    }
    header.push_str("\r\n");
    let _ = stream.write_all(header.as_bytes());
    if !head_only {
        let _ = stream.write_all(body);
    }
    let _ = stream.flush();
}
