//! End-to-end verification of `apps/sdui-demo` across Native (iOS/Android C-ABI) and Live Web (Chromium)
//! (`LLP 1210.000`, `LLP 1020`, `P9`).

use exact_sdui_host::ffi::{
    exact_sdui_copy_last_texts_json, exact_sdui_copy_projected_scene_json,
    exact_sdui_deliver_x3rs_frame, exact_sdui_dismiss_artifact_sheet, exact_sdui_host_create,
    exact_sdui_host_destroy, exact_sdui_mount_x3wd_widget, exact_sdui_open_artifact_sheet,
    exact_sdui_register_action, exact_sdui_register_component, exact_sdui_remote_get_island_number,
    exact_sdui_remote_set_island_number, exact_sdui_widget_lower_chart,
    exact_sdui_widget_press_node, exact_sdui_widget_set_number_cell, SDUI_OK,
};
use exact_sdui_server::demo::{
    build_math_diagram_payload, build_mortgage_x3wd, build_pendulum_artifact_html, build_quiz_x3wd,
    build_screen_x3rs, compile_demo_screen_session, demo_envelope_digest, demo_screen_slot_updates,
    ARTIFACT_CSP,
};
use exact_sdui_server::PushHub;
use exact_sdui_wire::KEEPALIVE_PING;
use exact_static_web::sdui::stream::sha256_b64;
use exact_static_web::Build;
use exact_vector::record::validate_runtime_wire;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repo root")
        .to_path_buf()
}

#[test]
fn sdui_demo_contract_compiles_for_native_bridges_and_drives_x3rs_x3wd_and_tier_2b() {
    let root = repo_root();
    let app_dir = root.join("apps/sdui-demo");

    // 1. Contract compiles cleanly with X3RS Accept header + remote/widget surface tags.
    let plan = contract::compile_path(&app_dir.join("app.contract")).unwrap();
    let has_x3rs_accept = plan.fetches.iter().any(|f| {
        plan.fetch_parts(f.headers)
            .any(|(k, v)| k.eq_ignore_ascii_case("Accept") && v == "application/vnd.exact.x3rs+bin")
    });
    assert!(
        has_x3rs_accept,
        "apps/sdui-demo must emit X3RS Accept header"
    );

    // 2. Drive the exact demo server payloads through the session-owned native C-ABI host
    //    (shared by iOS `SduiBridge.swift` and Android `ExactSduiBridge.kt` / `jni.rs`).
    let digest = demo_envelope_digest();
    let host = exact_sdui_host_create(42, digest, 844.0);
    assert!(!host.is_null());
    unsafe {
        let comp = b"NoteScratchpad";
        assert_eq!(
            exact_sdui_register_component(host, comp.as_ptr(), comp.len()),
            SDUI_OK
        );
        for act in [
            b"bump_counter".as_slice(),
            b"refresh_feed",
            b"toggle_unknown",
        ] {
            assert_eq!(
                exact_sdui_register_action(host, act.as_ptr(), act.len()),
                SDUI_OK
            );
        }

        // FirstParty X3RS v1 -> persist Client Island state -> refresh to v2 + unknown fallback.
        let x3rs_v1 = build_screen_x3rs("overview", 1, 0, false);
        assert_eq!(
            exact_sdui_deliver_x3rs_frame(host, 1, 1, x3rs_v1.as_ptr(), x3rs_v1.len()),
            SDUI_OK
        );
        let slot = b"scratch";
        let key = b"clicks";
        assert_eq!(
            exact_sdui_remote_set_island_number(
                host,
                1,
                comp.as_ptr(),
                comp.len(),
                slot.as_ptr(),
                slot.len(),
                key.as_ptr(),
                key.len(),
                7.0,
            ),
            SDUI_OK
        );

        let x3rs_v2 = build_screen_x3rs("finance", 2, 1, true);
        assert_eq!(
            exact_sdui_deliver_x3rs_frame(host, 1, 1, x3rs_v2.as_ptr(), x3rs_v2.len()),
            SDUI_OK
        );
        let mut persisted = 0.0_f64;
        assert_eq!(
            exact_sdui_remote_get_island_number(
                host,
                1,
                comp.as_ptr(),
                comp.len(),
                slot.as_ptr(),
                slot.len(),
                key.as_ptr(),
                key.len(),
                &mut persisted,
            ),
            SDUI_OK
        );
        assert_eq!(
            persisted, 7.0,
            "Client Island state must survive X3RS refresh"
        );

        let mut scene_len = 0usize;
        let _ = exact_sdui_copy_projected_scene_json(host, std::ptr::null_mut(), 0, &mut scene_len);
        assert!(scene_len > 32);
        let mut scene_buf = vec![0u8; scene_len];
        assert_eq!(
            exact_sdui_copy_projected_scene_json(
                host,
                scene_buf.as_mut_ptr(),
                scene_buf.len(),
                &mut scene_len,
            ),
            SDUI_OK
        );
        let scene_str = std::str::from_utf8(&scene_buf[..scene_len]).unwrap();
        assert!(scene_str.contains("NoteScratchpad"));
        assert!(scene_str.contains("bump_counter"));

        // Sandboxed X3WD Mortgage + live slider drag + validated VectorRecord chart lowering.
        let mortgage = build_mortgage_x3wd();
        let fb = b"Mortgage fallback";
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                2,
                100,
                0x1111,
                mortgage.as_ptr(),
                mortgage.len(),
                fb.as_ptr(),
                fb.len(),
            ),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_widget_set_number_cell(host, 2, 0, 500_000.0),
            SDUI_OK
        );
        let mut chart_buf = vec![0u8; 65_536];
        let mut chart_len = 0usize;
        assert_eq!(
            exact_sdui_widget_lower_chart(
                host,
                2,
                0,
                360.0,
                200.0,
                chart_buf.as_mut_ptr(),
                chart_buf.len(),
                &mut chart_len,
            ),
            SDUI_OK
        );
        assert!(chart_len > 32);
        assert!(validate_runtime_wire(&chart_buf[..chart_len]).is_ok());

        let mut texts_buf = vec![0u8; 8192];
        let mut texts_len = 0usize;
        assert_eq!(
            exact_sdui_copy_last_texts_json(
                host,
                texts_buf.as_mut_ptr(),
                texts_buf.len(),
                &mut texts_len,
            ),
            SDUI_OK
        );
        let texts_str = std::str::from_utf8(&texts_buf[..texts_len]).unwrap();
        assert!(
            texts_str.contains("$3,160.34"),
            "expected updated monthly payment in {texts_str}"
        );

        // Sandboxed X3WD Quiz: answer Q1(A), Q2(B), Q3(A) -> score 3/3!
        let quiz = build_quiz_x3wd();
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                3,
                101,
                0x2222,
                quiz.as_ptr(),
                quiz.len(),
                fb.as_ptr(),
                fb.len(),
            ),
            SDUI_OK
        );
        // Node indices in quiz JSONL: 0=status, 1=qtext, 2=btn_a, 3=btn_b.
        assert_eq!(exact_sdui_widget_press_node(host, 3, 2, true), SDUI_OK);
        assert_eq!(exact_sdui_widget_press_node(host, 3, 3, true), SDUI_OK);
        assert_eq!(exact_sdui_widget_press_node(host, 3, 2, true), SDUI_OK);
        assert_eq!(
            exact_sdui_copy_last_texts_json(
                host,
                texts_buf.as_mut_ptr(),
                texts_buf.len(),
                &mut texts_len,
            ),
            SDUI_OK
        );
        let quiz_texts = std::str::from_utf8(&texts_buf[..texts_len]).unwrap();
        assert!(
            quiz_texts.contains("Final score: 3/3"),
            "expected perfect quiz score in {quiz_texts}"
        );

        // Tier 2b artifact sheet lifecycle.
        let art_id = b"pendulum";
        assert_eq!(
            exact_sdui_open_artifact_sheet(host, art_id.as_ptr(), art_id.len(), false),
            SDUI_OK
        );
        assert_eq!(exact_sdui_dismiss_artifact_sheet(host), SDUI_OK);
        exact_sdui_host_destroy(host);
    }

    // 3. Math & Diagram payload + native iOS/Android demo sources exist and match bridge APIs.
    let math_diag = build_math_diagram_payload();
    assert!(math_diag["mathWireBytes"].as_u64().unwrap() > 16);
    assert!(math_diag["diagram"]["nativeVectorBytes"].as_u64().unwrap() > 32);

    let ios_src =
        std::fs::read_to_string(app_dir.join("ios/SduiDemoViewController.swift")).unwrap();
    assert!(ios_src.contains("ExactSduiSessionBridge"));
    assert!(ios_src.contains("presentArtifactSheet"));
    assert!(ios_src.contains("ExactSduiTreeView"));
    let ios_tree_src =
        std::fs::read_to_string(root.join("sdui/apple/ExactSduiTreeView.swift")).unwrap();
    assert!(ios_tree_src.contains("lowerChartVector"));

    let android_src = std::fs::read_to_string(app_dir.join("android/SduiDemoActivity.kt")).unwrap();
    assert!(android_src.contains("ExactSduiBridge.loadLibrary(\"sdui_android\")"));
    assert!(android_src.contains("openArtifactSheet"));
    assert!(android_src.contains("lowerChartVectorWire"));
    let android_java_src =
        std::fs::read_to_string(app_dir.join("android/SduiDemoMainActivity.java")).unwrap();
    assert!(android_java_src.contains("ExactSduiTreeView"));
    let android_tree_src =
        std::fs::read_to_string(root.join("sdui/android/ExactSduiTreeView.java")).unwrap();
    assert!(android_tree_src.contains("lowerChartVectorWire"));
}

fn collect_dir(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            collect_dir(root, &p, out);
        } else {
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(rel, std::fs::read(&p).unwrap());
        }
    }
}

fn write_http(stream: &mut TcpStream, status: &str, ct: &str, extra: &[(&str, &str)], body: &[u8]) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

#[test]
fn sdui_demo_runs_all_three_routes_live_in_chromium_with_zero_csp_errors() {
    let root = repo_root();
    let app_dir = root.join("apps/sdui-demo");

    // 1. Bind ephemeral ports first so the local build's resource URL resolves to loopback
    //    with zero DNS errors while keeping `apps/sdui-demo/app.contract` production HTTPS.
    let sandbox_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let sandbox_port = sandbox_listener.local_addr().unwrap().port();
    let sandbox_origin = format!("http://127.0.0.1:{sandbox_port}");
    let app_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let app_port = app_listener.local_addr().unwrap().port();

    let tmp = tempfile::tempdir().unwrap();
    let staged_app = tmp.path().join("app");
    std::fs::create_dir_all(&staged_app).unwrap();
    let contract_src = std::fs::read_to_string(app_dir.join("app.contract"))
        .unwrap()
        .replace(
            "https://sdui-demo.example/api/screen",
            &format!("http://127.0.0.1:{app_port}/api/resource-screen"),
        );
    std::fs::write(staged_app.join("app.contract"), contract_src).unwrap();
    std::fs::copy(app_dir.join("app.json"), staged_app.join("app.json")).unwrap();
    let out_dir = tmp.path().join("site");
    let env = exact_static_web::build(&Build {
        app: staged_app,
        out: out_dir.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(
        env.exit_code, 0,
        "apps/sdui-demo web build failed: {:?}",
        env.findings
    );
    for expected in [
        "index.html",
        "widgets/index.html",
        "artifacts/index.html",
        "sdui/host-core.mjs",
        "sdui/cell-graph.mjs",
        "sdui/chart.mjs",
        "sdui/math.mjs",
        "sdui/diagram.mjs",
        "sdui/webview-bridge.mjs",
        "sdui-csp.json",
    ] {
        assert!(
            out_dir.join(expected).exists(),
            "missing emitted file {expected}"
        );
    }

    let chrome = std::env::var("CHROME")
        .ok()
        .filter(|p| Path::new(p).exists())
        .or_else(|| {
            let p = "/usr/bin/google-chrome";
            Path::new(p).exists().then(|| p.to_string())
        });
    let Some(chrome_path) = chrome else { return };
    if !root.join("node_modules/playwright-core").exists() {
        return;
    }

    // 2. Serve built site + live SDUI endpoints + dedicated cross-origin sandbox on ephemeral ports.
    let mut files = BTreeMap::new();
    collect_dir(&out_dir, &out_dir, &mut files);
    let demo_css = std::fs::read(app_dir.join("web/demo.css")).unwrap();
    let demo_js = std::fs::read(app_dir.join("web/demo-client.mjs")).unwrap();
    let demo_sri = format!("sha256-{}", sha256_b64(&demo_js));
    let inject = format!(
        "<link rel=\"stylesheet\" href=\"/demo.css\"><script type=\"module\" src=\"/demo-client.mjs\" integrity=\"{demo_sri}\"></script>"
    );
    files.insert("demo.css".into(), demo_css);
    files.insert("demo-client.mjs".into(), demo_js);

    let csp_json: serde_json::Value = serde_json::from_slice(&files["sdui-csp.json"]).unwrap();
    let mut policies = BTreeMap::new();
    for (k, v) in csp_json["policies"].as_object().unwrap() {
        policies.insert(k.clone(), v.as_str().unwrap().to_owned());
        if let Some(raw) = files.get_mut(k) {
            let html = std::str::from_utf8(raw).unwrap();
            let pos = html.find("</head>").unwrap();
            let mut next = String::with_capacity(html.len() + inject.len());
            next.push_str(&html[..pos]);
            next.push_str(&inject);
            next.push_str(&html[pos..]);
            *raw = next.into_bytes();
        }
    }

    let artifact_html = Arc::new(build_pendulum_artifact_html().into_bytes());
    let sb_html = Arc::clone(&artifact_html);
    thread::spawn(move || {
        for mut stream in sandbox_listener.incoming().flatten() {
            let mut line = String::new();
            let _ = BufReader::new(stream.try_clone().unwrap()).read_line(&mut line);
            let target = line.split_whitespace().nth(1).unwrap_or("/");
            if target == "/artifact/pendulum" {
                write_http(
                    &mut stream,
                    "200 OK",
                    "text/html; charset=utf-8",
                    &[
                        ("Content-Security-Policy", ARTIFACT_CSP),
                        ("Cross-Origin-Resource-Policy", "cross-origin"),
                    ],
                    &sb_html,
                );
            } else {
                write_http(
                    &mut stream,
                    "403 Forbidden",
                    "text/plain",
                    &[],
                    b"forbidden",
                );
            }
        }
    });

    let files = Arc::new(files);
    let policies = Arc::new(policies);
    let mortgage = Arc::new(build_mortgage_x3wd());
    let quiz = Arc::new(build_quiz_x3wd());
    let math_diag = Arc::new(serde_json::to_vec(&build_math_diagram_payload()).unwrap());
    let state = Arc::new(Mutex::new((1u32, 0u32, false)));
    let push_hub = Arc::new(PushHub::new());
    for sec in ["overview", "finance", "study"] {
        push_hub.attach_session(sec, compile_demo_screen_session(sec, false));
    }
    let sb_origin_clone = sandbox_origin.clone();

    thread::spawn(move || {
        for stream in app_listener.incoming().flatten() {
            let files = Arc::clone(&files);
            let policies = Arc::clone(&policies);
            let mortgage = Arc::clone(&mortgage);
            let quiz = Arc::clone(&quiz);
            let math_diag = Arc::clone(&math_diag);
            let state = Arc::clone(&state);
            let push_hub = Arc::clone(&push_hub);
            let sb_origin_clone = sb_origin_clone.clone();
            thread::spawn(move || {
                let mut stream = stream;
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                let mut headers = BTreeMap::new();
                loop {
                    let mut hline = String::new();
                    if reader.read_line(&mut hline).unwrap_or(0) == 0 || hline.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = hline.trim().split_once(':') {
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                    }
                }
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or("GET");
                let target = parts.next().unwrap_or("/");
                let (path, qs) = target.split_once('?').unwrap_or((target, ""));
                let wants_stream = headers
                    .get("accept")
                    .is_some_and(|a| a.contains("application/vnd.exact.x3rs+stream"));
                let client_epoch = headers
                    .get("x-exact-push-epoch")
                    .and_then(|s| s.parse::<u64>().ok());
                let client_skel = headers
                    .get("x-exact-skeleton-id")
                    .and_then(|s| s.parse::<u64>().ok());
                let client_last_seq_opt = headers
                    .get("x-exact-last-seq")
                    .and_then(|s| s.parse::<u64>().ok());
                let client_last_seq = client_last_seq_opt.unwrap_or(0);
                if path == "/api/meta" {
                    let body = serde_json::json!({
                        "envelopeDigest": demo_envelope_digest().to_string(),
                        "sandboxOrigin": sb_origin_clone,
                    })
                    .to_string();
                    write_http(
                        &mut stream,
                        "200 OK",
                        "application/json",
                        &[],
                        body.as_bytes(),
                    );
                } else if path == "/api/resource-screen" {
                    write_http(&mut stream, "200 OK", "application/json", &[], b"{}");
                } else if path == "/api/stream" {
                    let sec = match qs.split('&').find_map(|p| p.strip_prefix("section=")) {
                        Some("finance") => "finance",
                        Some("study") => "study",
                        _ => "overview",
                    };
                    let sub = push_hub.subscribe(sec, client_epoch, client_skel, client_last_seq);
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
                    let send_chunk = |s: &mut TcpStream, data: &[u8]| -> std::io::Result<()> {
                        if data.is_empty() {
                            return Ok(());
                        }
                        write!(s, "{:x}\r\n", data.len())?;
                        s.write_all(data)?;
                        s.write_all(b"\r\n")?;
                        s.flush()
                    };
                    for frame in &sub.catchup_frames {
                        if send_chunk(&mut stream, frame).is_err() {
                            return;
                        }
                    }
                    loop {
                        match sub.rx.recv_timeout(Duration::from_secs(5)) {
                            Ok(frame) => {
                                if send_chunk(&mut stream, &frame).is_err() {
                                    break;
                                }
                            }
                            Err(RecvTimeoutError::Timeout) => {
                                if send_chunk(&mut stream, &KEEPALIVE_PING).is_err() {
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
                } else if path == "/api/screen" {
                    let clean_sec = match qs.split('&').find_map(|p| p.strip_prefix("section=")) {
                        Some("finance") => "finance",
                        Some("study") => "study",
                        _ => "overview",
                    };
                    let (rev, clicks, unk) = *state.lock().unwrap();
                    if wants_stream {
                        let (epoch, b) = push_hub
                            .snapshot_stream_for_channel(
                                clean_sec,
                                client_epoch,
                                client_skel,
                                client_last_seq_opt,
                                None,
                            )
                            .unwrap();
                        let epoch_str = epoch.to_string();
                        write_http(
                            &mut stream,
                            "200 OK",
                            "application/vnd.exact.x3rs+stream",
                            &[("X-Exact-Push-Epoch", epoch_str.as_str())],
                            &b,
                        );
                    } else {
                        let b = build_screen_x3rs(clean_sec, rev, clicks, unk);
                        let epoch_str = push_hub.channel_epoch(clean_sec).to_string();
                        write_http(
                            &mut stream,
                            "200 OK",
                            "application/vnd.exact.x3rs+bin",
                            &[("X-Exact-Push-Epoch", epoch_str.as_str())],
                            &b,
                        );
                    }
                } else if path == "/api/action" && method == "POST" {
                    let clean_sec = match qs.split('&').find_map(|p| p.strip_prefix("section=")) {
                        Some("finance") => "finance",
                        Some("study") => "study",
                        _ => "overview",
                    };
                    let name = qs
                        .split('&')
                        .find_map(|p| p.strip_prefix("name="))
                        .unwrap_or("");
                    let (epoch, stream_bytes, rev, clicks, unk) = {
                        let mut st = state.lock().unwrap();
                        st.0 += 1;
                        if name == "bump_counter" {
                            st.1 += 1;
                        } else if name == "toggle_unknown" {
                            st.2 = !st.2;
                        }
                        let (rev, clicks, unk) = *st;
                        let (summary_text, island_note) =
                            demo_screen_slot_updates(clean_sec, rev, clicks);
                        let updates = [
                            ("summary", exact_sdui_wire::ScalarValue::Str(summary_text)),
                            (
                                "island_status",
                                exact_sdui_wire::ScalarValue::Str(island_note),
                            ),
                        ];
                        let latest_delta = if name == "toggle_unknown" {
                            let mut session = compile_demo_screen_session(clean_sec, unk);
                            let _ = session.diff(&updates);
                            push_hub.attach_session(clean_sec, session);
                            None
                        } else {
                            push_hub
                                .update_session(clean_sec, &updates)
                                .expect("demo session diff")
                                .1
                                .map(|(_, d)| d)
                        };
                        let (epoch, bytes) = push_hub
                            .snapshot_stream_for_channel(
                                clean_sec,
                                client_epoch,
                                client_skel,
                                client_last_seq_opt,
                                latest_delta.as_deref(),
                            )
                            .unwrap();
                        (epoch, bytes, rev, clicks, unk)
                    };
                    let epoch_str = epoch.to_string();
                    if wants_stream {
                        write_http(
                            &mut stream,
                            "200 OK",
                            "application/vnd.exact.x3rs+stream",
                            &[("X-Exact-Push-Epoch", epoch_str.as_str())],
                            &stream_bytes,
                        );
                    } else {
                        let b = build_screen_x3rs(clean_sec, rev, clicks, unk);
                        write_http(
                            &mut stream,
                            "200 OK",
                            "application/vnd.exact.x3rs+bin",
                            &[("X-Exact-Push-Epoch", epoch_str.as_str())],
                            &b,
                        );
                    }
                } else if path == "/api/widget/mortgage" {
                    write_http(
                        &mut stream,
                        "200 OK",
                        "application/vnd.exact.x3wd+bin",
                        &[],
                        &mortgage,
                    );
                } else if path == "/api/widget/quiz" {
                    write_http(
                        &mut stream,
                        "200 OK",
                        "application/vnd.exact.x3wd+bin",
                        &[],
                        &quiz,
                    );
                } else if path == "/api/widget/math-diagram" {
                    write_http(&mut stream, "200 OK", "application/json", &[], &math_diag);
                } else {
                    let rel = match path {
                        "/" => "index.html",
                        "/widgets" => "widgets/index.html",
                        "/artifacts" => "artifacts/index.html",
                        p if p.starts_with("/section/") => "routes/1.html",
                        other => other.trim_start_matches('/'),
                    };
                    if let Some(bytes) = files.get(rel) {
                        let ct = if rel.ends_with(".mjs") || rel.ends_with(".js") {
                            "text/javascript; charset=utf-8"
                        } else if rel.ends_with(".css") {
                            "text/css; charset=utf-8"
                        } else if rel.ends_with(".json") {
                            "application/json; charset=utf-8"
                        } else {
                            "text/html; charset=utf-8"
                        };
                        if let Some(base_csp) = policies.get(rel) {
                            let csp = if rel == "artifacts/index.html" {
                                base_csp.replace(
                                    "frame-src 'none'",
                                    &format!("frame-src {sb_origin_clone}"),
                                )
                            } else {
                                base_csp.clone()
                            };
                            write_http(
                                &mut stream,
                                "200 OK",
                                ct,
                                &[("Content-Security-Policy", csp.as_str())],
                                bytes,
                            );
                        } else {
                            write_http(&mut stream, "200 OK", ct, &[], bytes);
                        }
                    } else {
                        write_http(
                            &mut stream,
                            "404 Not Found",
                            "text/plain",
                            &[],
                            b"not found",
                        );
                    }
                }
            });
        }
    });

    // 3. Drive real headless Chromium across /, /widgets, and /artifacts!
    let cfg = serde_json::json!({
        "chromePath": chrome_path,
        "base": format!("http://127.0.0.1:{app_port}"),
    });
    let script = r##"
import { chromium } from "playwright-core";
const cfg = JSON.parse(process.env.EXACT_DEMO_CFG);
const browser = await chromium.launch({
  executablePath: cfg.chromePath,
  headless: true,
  args: ["--no-sandbox", "--disable-gpu"],
});
try {
  const page = await browser.newPage({ viewport: { width: 1024, height: 800 } });
  const errors = [];
  const sandboxBlocks = [];
  page.on("pageerror", (e) => errors.push(`pageerror:${e.message}`));
  page.on("console", (m) => {
    if (m.type() !== "error") return;
    const text = m.text();
    if (text.includes("https://example.com/exfil") && text.includes("Content Security Policy")) {
      sandboxBlocks.push(text);
    } else {
      errors.push(`console:${text}`);
    }
  });
  await page.addInitScript(() => {
    window.__csp = [];
    document.addEventListener("securitypolicyviolation", (e) => {
      window.__csp.push(`${e.effectiveDirective}:${e.blockedURI}`);
    });
  });

  // Route 1: Live Feed (X3RS + Client Island persistence + Server Actions + Out-of-Band Binary Push + Unknown Fallback)
  await page.goto(`${cfg.base}/`, { waitUntil: "domcontentloaded" });
  await page.waitForSelector('[data-testid="island-draft"]');
  await page.fill('[data-testid="island-draft"]', "survives refresh");
  await page.evaluate(() => { window.__draftEl = document.querySelector('[data-testid="island-draft"]'); });
  await page.click('[data-testid="island-counter-btn"]');
  await page.click('button:has-text("Server Action (+1)")');
  await page.waitForFunction(() => document.body.textContent.includes("Server revision: v2"));
  const metaAfterDelta = await page.textContent('[data-testid="x3rs-meta"]');
  const sameEl = await page.evaluate(() => document.querySelector('[data-testid="island-draft"]') === window.__draftEl);
  if (!metaAfterDelta.includes("SlotDelta patch") || !sameEl) {
    throw new Error(`Expected in-place SlotDelta without DOM teardown: meta=${metaAfterDelta}, sameEl=${sameEl}`);
  }
  // Out-of-band server mutation from a simulated second client pushes live via binary X3RS stream!
  await fetch(`${cfg.base}/api/action?name=bump_counter&section=overview`, { method: "POST" });
  await page.waitForFunction(() => document.body.textContent.includes("Server revision: v3"));
  const sameElAfterPush = await page.evaluate(() => document.querySelector('[data-testid="island-draft"]') === window.__draftEl);
  if (!sameElAfterPush) {
    throw new Error("Expected persistent binary push SlotDelta to preserve Client Island DOM identity");
  }
  await page.click('button:has-text("Test Unknown Component Fallback")');
  await page.waitForFunction(() => document.body.textContent.includes("FutureChartV9"));
  const draft = await page.inputValue('[data-testid="island-draft"]');
  const localClicks = await page.textContent('[data-testid="island-counter-btn"]');
  if (draft !== "survives refresh" || localClicks !== "Local clicks: 1") {
    throw new Error(`Client Island state lost: draft=${draft}, clicks=${localClicks}`);
  }

  // Route 2 via SPA navigation link click: Widgets (X3WD Mortgage + live Chart + Quiz + MathML + Diagram)
  let widgetFetches = 0;
  page.on("request", (req) => { if (req.url().includes("/api/widget/mortgage")) widgetFetches += 1; });
  await page.click('[data-testid="nav-widgets"]');
  await page.waitForSelector('[data-testid="mortgage-body"] svg path');
  const fetchesAfterMount = widgetFetches;
  const loanSlider = page.locator('[data-testid="mortgage-body"] input[type="range"]').first();
  await loanSlider.fill("600000");
  await loanSlider.dispatchEvent("input");
  await page.waitForFunction(() => document.body.textContent.includes("$3,792.41"));
  if (widgetFetches !== fetchesAfterMount) {
    throw new Error(`Slider drag triggered extra HTTP fetch: ${widgetFetches} vs ${fetchesAfterMount}`);
  }
  await page.click('[data-testid="quiz-body"] button:has-text("A:")');
  await page.click('[data-testid="quiz-body"] button:has-text("B:")');
  await page.click('[data-testid="quiz-body"] button:has-text("A:")');
  await page.waitForFunction(() => document.body.textContent.includes("Final score: 3/3"));
  const mathCount = await page.locator('[data-testid="math-rendered"] math mfrac').count();
  const diagCount = await page.locator('[data-testid="diagram-rendered"] svg rect').count();
  if (mathCount < 1 || diagCount < 5) {
    throw new Error(`Math/Diagram missing: math=${mathCount}, diagRects=${diagCount}`);
  }

  // Route 3: Artifacts (Tier 2b Jailed Sandbox + origin refusals + verified WidgetEvent + Jail Probe)
  await page.goto(`${cfg.base}/artifacts`, { waitUntil: "networkidle" });
  if (await page.locator("iframe").count() !== 0) {
    throw new Error("Expected 0 live iframes before opening sandbox");
  }
  await page.click('[data-testid="artifact-origin-probe-btn"]');
  await page.waitForFunction(() =>
    document.querySelector('[data-testid="artifact-log"]').textContent.includes("same-origin: REFUSED")
  );
  await page.click('[data-testid="artifact-open-btn"]');
  await page.waitForSelector('iframe[sandbox="allow-scripts"]');
  const frame = page.frameLocator('iframe[sandbox="allow-scripts"]');
  await frame.locator("#btn-event").click();
  await page.waitForFunction(() =>
    document.querySelector('[data-testid="artifact-log"]').textContent.includes("artifact_checkpoint")
  );
  await frame.locator("#btn-jail").click();
  await page.waitForFunction(() =>
    document.querySelector('[data-testid="artifact-log"]').textContent.includes("storageBlocked\":true")
  );
  await page.click('[data-testid="artifact-close-btn"]');
  if (await page.locator("iframe").count() !== 0) {
    throw new Error("Expected 0 iframes after dismiss");
  }

  const csp = await page.evaluate(() => window.__csp);
  if (sandboxBlocks.length === 0) {
    throw new Error("Expected sandbox connect-src 'none' CSP block on example.com/exfil");
  }
  if (errors.length || csp.length) {
    throw new Error(`Host errors/CSP violations: errors=${JSON.stringify(errors)} csp=${JSON.stringify(csp)}`);
  }
  console.log("DEMO_CHROMIUM_OK");
} finally {
  await browser.close();
}
"##;

    let out = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .env("EXACT_DEMO_CFG", cfg.to_string())
        .current_dir(&root)
        .output()
        .expect("run Playwright demo verification");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("DEMO_CHROMIUM_OK"),
        "Live Chromium demo E2E failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
}
