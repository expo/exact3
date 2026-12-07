//! Runnable cross-platform SDUI showcase server (`LLP 1210.000`, `LLP 1020`).
//!
//! Builds `apps/sdui-demo` via `exact-static-web`, serves the strict-CSP Web showcase
//! plus live binary `X3RS` / `X3WD` / Tier 2b artifact endpoints for Web, iOS, and Android.
//!
//! Usage:
//!   cargo run -p exact-sdui-server --example sdui_demo_server
//!   cargo run -p exact-sdui-server --example sdui_demo_server -- --port 8787 --bind 0.0.0.0

use exact_sdui_server::demo::{
    build_math_diagram_payload, build_mortgage_x3wd, build_pendulum_artifact_html, build_quiz_x3wd,
    build_screen_x3rs, compile_demo_screen_session, demo_envelope_digest, demo_screen_slot_updates,
    ARTIFACT_CSP,
};
use exact_sdui_server::PushHub;
use exact_sdui_wire::{ScalarValue, KEEPALIVE_PING};
use exact_static_web::sdui::stream::sha256_b64;
use exact_static_web::Build;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

struct DemoState {
    revision: u32,
    server_clicks: u32,
    include_unknown: bool,
}

struct AppContext {
    site_files: BTreeMap<String, Vec<u8>>,
    csp_policies: BTreeMap<String, String>,
    mortgage_x3wd: Vec<u8>,
    quiz_x3wd: Vec<u8>,
    math_diagram_json: Vec<u8>,
    artifact_html: Vec<u8>,
    sandbox_port: u16,
    default_host: String,
    state: Mutex<DemoState>,
    push_hub: PushHub,
}

fn write_http_chunk(stream: &mut TcpStream, data: &[u8]) -> std::io::Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    write!(stream, "{:x}\r\n", data.len())?;
    stream.write_all(data)?;
    stream.write_all(b"\r\n")?;
    stream.flush()
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repo root")
        .to_path_buf()
}

fn inject_demo_assets(html: &str, demo_js_sri: &str) -> String {
    let inject = format!(
        "<link rel=\"stylesheet\" href=\"/demo.css\"><script type=\"module\" src=\"/demo-client.mjs\" integrity=\"{demo_js_sri}\"></script>"
    );
    if let Some(pos) = html.find("</head>") {
        let mut out = String::with_capacity(html.len() + inject.len());
        out.push_str(&html[..pos]);
        out.push_str(&inject);
        out.push_str(&html[pos..]);
        out
    } else {
        html.to_owned()
    }
}

fn collect_files(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
    for entry in std::fs::read_dir(dir).expect("read built site dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_files(root, &path, out);
        } else {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(rel, std::fs::read(&path).expect("read built asset"));
        }
    }
}

fn parse_query(target: &str) -> (&str, BTreeMap<String, String>) {
    let (path, qs) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target, ""),
    };
    let mut map = BTreeMap::new();
    for pair in qs.split('&').filter(|p| !p.is_empty()) {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(percent_decode(k), percent_decode(v));
        }
    }
    (path, map)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn read_request(stream: &mut TcpStream) -> Option<(String, String, BTreeMap<String, String>)> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut first = String::new();
    if reader.read_line(&mut first).ok()? == 0 {
        return None;
    }
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut headers = BTreeMap::new();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    Some((method, target, headers))
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn request_host_name(headers: &BTreeMap<String, String>, fallback: &str) -> String {
    let Some(host) = headers.get("host") else {
        return fallback.to_owned();
    };
    if let Some(stripped) = host.strip_prefix('[') {
        if let Some((ipv6, _)) = stripped.split_once(']') {
            return format!("[{ipv6}]");
        }
    }
    host.split(':').next().unwrap_or(fallback).to_owned()
}

fn handle_app_client(mut stream: TcpStream, ctx: Arc<AppContext>) {
    let Some((method, target, headers)) = read_request(&mut stream) else {
        return;
    };
    let (path, query) = parse_query(&target);
    let host_name = request_host_name(&headers, &ctx.default_host);
    let sandbox_origin = format!("http://{host_name}:{}", ctx.sandbox_port);

    if path == "/api/meta" {
        let body = serde_json::json!({
            "envelopeDigest": demo_envelope_digest().to_string(),
            "sandboxOrigin": sandbox_origin,
            "endpoints": {
                "screen": "/api/screen?section=overview",
                "action": "/api/action?name=bump_counter&section=overview",
                "mortgage": "/api/widget/mortgage",
                "quiz": "/api/widget/quiz",
                "mathDiagram": "/api/widget/math-diagram",
                "artifactHtml": "/api/artifact/html",
            }
        });
        write_response(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            &[],
            body.to_string().as_bytes(),
        );
        return;
    }

    if path == "/api/resource-screen" {
        write_response(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            &[],
            b"{}",
        );
        return;
    }

    if path == "/api/screen" {
        let section = match query.get("section").map(String::as_str) {
            Some("finance") => "finance",
            Some("study") => "study",
            _ => "overview",
        };
        let wants_stream = headers
            .get("accept")
            .is_some_and(|a| a.contains("application/vnd.exact.x3rs+stream"));
        if wants_stream {
            let (epoch, bytes) = ctx
                .push_hub
                .snapshot_stream_for_channel(section, None, None, None, None)
                .expect("demo screen channel initialized");
            let epoch_str = epoch.to_string();
            write_response(
                &mut stream,
                "200 OK",
                "application/vnd.exact.x3rs+stream",
                &[("X-Exact-Push-Epoch", epoch_str.as_str())],
                &bytes,
            );
        } else {
            let st = ctx.state.lock().unwrap();
            let bytes =
                build_screen_x3rs(section, st.revision, st.server_clicks, st.include_unknown);
            let epoch_str = ctx.push_hub.channel_epoch(section).to_string();
            write_response(
                &mut stream,
                "200 OK",
                "application/vnd.exact.x3rs+bin",
                &[("X-Exact-Push-Epoch", epoch_str.as_str())],
                &bytes,
            );
        }
        return;
    }

    if path == "/api/stream" {
        let section = match query.get("section").map(String::as_str) {
            Some("finance") => "finance",
            Some("study") => "study",
            _ => "overview",
        };
        let client_epoch = headers
            .get("x-exact-push-epoch")
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&e| e != 0);
        let client_skel = headers.get("x-exact-skeleton-id").and_then(|s| {
            s.parse::<u64>()
                .ok()
                .or_else(|| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        });
        let client_last_seq = headers
            .get("x-exact-last-seq")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let sub = ctx
            .push_hub
            .subscribe(section, client_epoch, client_skel, client_last_seq);
        let head = format!(
            "HTTP/1.1 200 OK\r\n\
             Content-Type: application/vnd.exact.x3rs+stream\r\n\
             X-Exact-Push-Epoch: {}\r\n\
             Cache-Control: no-cache\r\n\
             Transfer-Encoding: chunked\r\n\
             Connection: keep-alive\r\n\r\n",
            sub.epoch
        );
        if stream.write_all(head.as_bytes()).is_err() || stream.flush().is_err() {
            return;
        }
        for frame in &sub.catchup_frames {
            if write_http_chunk(&mut stream, frame).is_err() {
                return;
            }
        }
        loop {
            match sub.rx.recv_timeout(Duration::from_secs(15)) {
                Ok(frame) => {
                    if write_http_chunk(&mut stream, &frame).is_err() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if write_http_chunk(&mut stream, &KEEPALIVE_PING).is_err() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let _ = stream.write_all(b"0\r\n\r\n");
                    let _ = stream.flush();
                    break;
                }
            }
        }
        return;
    }

    if path == "/api/action" && method == "POST" {
        let clean_sec = match query.get("section").map(String::as_str) {
            Some("finance") => "finance",
            Some("study") => "study",
            _ => "overview",
        };
        let name = query
            .get("name")
            .map(String::as_str)
            .unwrap_or("refresh_feed");
        let wants_stream = headers
            .get("accept")
            .is_some_and(|a| a.contains("application/vnd.exact.x3rs+stream"));
        let client_epoch = headers
            .get("x-exact-push-epoch")
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&e| e != 0);
        let client_skel = headers.get("x-exact-skeleton-id").and_then(|s| {
            s.parse::<u64>()
                .ok()
                .or_else(|| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        });
        let client_last_seq = headers
            .get("x-exact-last-seq")
            .and_then(|s| s.parse::<u64>().ok());
        // Hold DemoState lock across channel session update so sequence order is strictly linear.
        let (epoch, stream_bytes, rev, clicks, unk) = {
            let mut st = ctx.state.lock().unwrap();
            st.revision += 1;
            match name {
                "bump_counter" => st.server_clicks += 1,
                "toggle_unknown" => st.include_unknown = !st.include_unknown,
                _ => {}
            }
            let (summary_text, island_note) =
                demo_screen_slot_updates(clean_sec, st.revision, st.server_clicks);
            let updates = [
                ("summary", ScalarValue::Str(summary_text)),
                ("island_status", ScalarValue::Str(island_note)),
            ];
            let latest_delta = if name == "toggle_unknown" {
                let mut sess = compile_demo_screen_session(clean_sec, st.include_unknown);
                let _ = sess.diff(&updates);
                ctx.push_hub.attach_session(clean_sec, sess);
                None
            } else {
                ctx.push_hub
                    .update_session(clean_sec, &updates)
                    .expect("demo session diff")
                    .1
                    .map(|(_, d)| d)
            };
            let (epoch, bytes) = ctx
                .push_hub
                .snapshot_stream_for_channel(
                    clean_sec,
                    client_epoch,
                    client_skel,
                    client_last_seq,
                    latest_delta.as_deref(),
                )
                .expect("demo screen channel snapshot");
            (
                epoch,
                bytes,
                st.revision,
                st.server_clicks,
                st.include_unknown,
            )
        };
        let epoch_str = epoch.to_string();
        if wants_stream {
            write_response(
                &mut stream,
                "200 OK",
                "application/vnd.exact.x3rs+stream",
                &[("X-Exact-Push-Epoch", epoch_str.as_str())],
                &stream_bytes,
            );
        } else {
            let bytes = build_screen_x3rs(clean_sec, rev, clicks, unk);
            write_response(
                &mut stream,
                "200 OK",
                "application/vnd.exact.x3rs+bin",
                &[("X-Exact-Push-Epoch", epoch_str.as_str())],
                &bytes,
            );
        }
        return;
    }

    if path == "/api/widget/mortgage" {
        write_response(
            &mut stream,
            "200 OK",
            "application/vnd.exact.x3wd+bin",
            &[],
            &ctx.mortgage_x3wd,
        );
        return;
    }

    if path == "/api/widget/quiz" {
        write_response(
            &mut stream,
            "200 OK",
            "application/vnd.exact.x3wd+bin",
            &[],
            &ctx.quiz_x3wd,
        );
        return;
    }

    if path == "/api/widget/math-diagram" {
        write_response(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            &[],
            &ctx.math_diagram_json,
        );
        return;
    }

    if path == "/api/artifact/html" {
        write_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            &[],
            &ctx.artifact_html,
        );
        return;
    }

    let rel = match path {
        "/" | "/index.html" => "index.html",
        "/widgets" | "/widgets/" | "/widgets/index.html" => "widgets/index.html",
        "/artifacts" | "/artifacts/" | "/artifacts/index.html" => "artifacts/index.html",
        p if p.starts_with("/section/") => "routes/1.html",
        other => other.trim_start_matches('/'),
    };

    if let Some(bytes) = ctx.site_files.get(rel) {
        let ct = if rel.ends_with(".mjs") || rel.ends_with(".js") {
            "text/javascript; charset=utf-8"
        } else if rel.ends_with(".css") {
            "text/css; charset=utf-8"
        } else if rel.ends_with(".json") {
            "application/json; charset=utf-8"
        } else {
            "text/html; charset=utf-8"
        };
        if let Some(base_csp) = ctx.csp_policies.get(rel) {
            let csp = if rel == "artifacts/index.html" {
                base_csp.replace("frame-src 'none'", &format!("frame-src {sandbox_origin}"))
            } else {
                base_csp.clone()
            };
            write_response(
                &mut stream,
                "200 OK",
                ct,
                &[("Content-Security-Policy", csp.as_str())],
                bytes,
            );
        } else {
            write_response(&mut stream, "200 OK", ct, &[], bytes);
        }
        return;
    }

    let not_found = ctx
        .site_files
        .get("404.html")
        .map(Vec::as_slice)
        .unwrap_or(b"Not Found");
    write_response(
        &mut stream,
        "404 Not Found",
        "text/html; charset=utf-8",
        &[],
        not_found,
    );
}

fn handle_sandbox_client(mut stream: TcpStream, artifact_html: Arc<Vec<u8>>) {
    let Some((_method, target, _headers)) = read_request(&mut stream) else {
        return;
    };
    let (path, _) = parse_query(&target);
    if path == "/artifact/pendulum" {
        write_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            &[
                ("Content-Security-Policy", ARTIFACT_CSP),
                ("Cross-Origin-Resource-Policy", "cross-origin"),
            ],
            &artifact_html,
        );
    } else {
        write_response(
            &mut stream,
            "403 Forbidden",
            "text/plain; charset=utf-8",
            &[("Content-Security-Policy", ARTIFACT_CSP)],
            b"Forbidden by Tier 2b artifact jail",
        );
    }
}

fn main() {
    let mut port: u16 = 8787;
    let mut bind = String::from("127.0.0.1");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                port = args
                    .next()
                    .expect("--port requires a number")
                    .parse()
                    .expect("valid port");
            }
            "--bind" => {
                bind = args.next().expect("--bind requires an IP address");
            }
            _ => {}
        }
    }

    let app_listener =
        TcpListener::bind(format!("{bind}:{port}")).expect("bind main SDUI demo listener");
    let actual_port = app_listener.local_addr().unwrap().port();
    let sandbox_bind_port = if port == 0 { 0 } else { actual_port + 1 };
    let sandbox_listener = TcpListener::bind(format!("{bind}:{sandbox_bind_port}"))
        .expect("bind cross-origin sandbox listener");
    let actual_sandbox_port = sandbox_listener.local_addr().unwrap().port();

    let display_host = if bind == "0.0.0.0" {
        "127.0.0.1".to_owned()
    } else {
        bind.clone()
    };

    let root = repo_root();
    let app_dir = root.join("apps/sdui-demo");
    let built_tmp = tempfile::tempdir().expect("tempdir for sdui-demo build");
    let staged_app = built_tmp.path().join("app");
    std::fs::create_dir_all(&staged_app).expect("create staged app dir");
    let contract_src = std::fs::read_to_string(app_dir.join("app.contract"))
        .expect("read apps/sdui-demo/app.contract")
        .replace(
            "https://sdui-demo.example/api/screen",
            &format!("http://{display_host}:{actual_port}/api/resource-screen"),
        );
    std::fs::write(staged_app.join("app.contract"), contract_src).expect("write staged contract");
    std::fs::copy(app_dir.join("app.json"), staged_app.join("app.json"))
        .expect("copy staged app.json");
    let out_dir = built_tmp.path().join("site");
    let env = exact_static_web::build(&Build {
        app: staged_app,
        out: out_dir.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(
        env.exit_code, 0,
        "failed to build apps/sdui-demo: {:?}",
        env.findings
    );

    let mut site_files = BTreeMap::new();
    collect_files(&out_dir, &out_dir, &mut site_files);

    let demo_css = std::fs::read(app_dir.join("web/demo.css")).expect("read demo.css");
    let demo_js = std::fs::read(app_dir.join("web/demo-client.mjs")).expect("read demo-client.mjs");
    let demo_js_sri = format!("sha256-{}", sha256_b64(&demo_js));
    site_files.insert("demo.css".into(), demo_css);
    site_files.insert("demo-client.mjs".into(), demo_js);

    let csp_json: serde_json::Value =
        serde_json::from_slice(&site_files["sdui-csp.json"]).expect("parse sdui-csp.json");
    let mut csp_policies = BTreeMap::new();
    for (file, policy) in csp_json["policies"].as_object().expect("policies map") {
        if let Some(p) = policy.as_str() {
            csp_policies.insert(file.clone(), p.to_owned());
        }
        if let Some(raw) = site_files.get_mut(file) {
            if let Ok(html) = std::str::from_utf8(raw) {
                *raw = inject_demo_assets(html, &demo_js_sri).into_bytes();
            }
        }
    }

    let artifact_html = Arc::new(build_pendulum_artifact_html().into_bytes());
    let push_hub = PushHub::new();
    for sec in ["overview", "finance", "study"] {
        push_hub.attach_session(sec, compile_demo_screen_session(sec, false));
    }
    let ctx = Arc::new(AppContext {
        site_files,
        csp_policies,
        mortgage_x3wd: build_mortgage_x3wd(),
        quiz_x3wd: build_quiz_x3wd(),
        math_diagram_json: serde_json::to_vec(&build_math_diagram_payload()).unwrap(),
        artifact_html: (*artifact_html).clone(),
        sandbox_port: actual_sandbox_port,
        default_host: display_host.clone(),
        state: Mutex::new(DemoState {
            revision: 1,
            server_clicks: 0,
            include_unknown: false,
        }),
        push_hub,
    });

    let sandbox_html = Arc::clone(&artifact_html);
    thread::spawn(move || {
        for incoming in sandbox_listener.incoming().flatten() {
            let html = Arc::clone(&sandbox_html);
            thread::spawn(move || handle_sandbox_client(incoming, html));
        }
    });

    println!(
        "READY http://{display_host}:{actual_port} SANDBOX http://{display_host}:{actual_sandbox_port}"
    );
    println!("Exact SDUI Showcase running:");
    println!("  Web:              http://{display_host}:{actual_port}/");
    println!("  Widgets (X3WD):   http://{display_host}:{actual_port}/widgets");
    println!("  Sandbox (Tier2b): http://{display_host}:{actual_port}/artifacts");
    println!("  iOS Simulator:    http://127.0.0.1:{actual_port}");
    println!("  Android (adb):    adb reverse tcp:{actual_port} tcp:{actual_port} -> http://127.0.0.1:{actual_port}");
    let _ = std::io::stdout().flush();

    // Keep `built_tmp` alive for the lifetime of the server process.
    let _keep_dir = built_tmp;
    for incoming in app_listener.incoming().flatten() {
        let shared = Arc::clone(&ctx);
        thread::spawn(move || handle_app_client(incoming, shared));
    }
}
