use crate::*;
use std::io::{Read, Write};
use std::net::TcpStream;

#[test]
fn loopback_http_and_rfc6455_websocket_handshake_work_and_destroy_cleans_up() {
    schema().validate().unwrap();
    // RFC 6455 §1.3 official vector.
    assert_eq!(
        websocket_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );

    let mut srv = LocalServerSession::default();
    let (id, addr) = srv.bind_loopback("127.0.0.1", 0).unwrap();
    assert!(addr.ip().is_loopback());

    let client = std::thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /cb?code=abc&state=xyz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp
    });
    let req = srv
        .serve_one_http(id, |_| (200, vec![], b"callback-ok".to_vec()))
        .unwrap();
    assert_eq!(req.method, "GET");
    assert_eq!(req.target, "/cb?code=abc&state=xyz");
    let resp = client.join().unwrap();
    assert!(resp.contains("200 OK") && resp.ends_with("callback-ok"));

    srv.destroy();
    assert_eq!(srv.active_listener_count(), 0);
    assert_eq!(
        srv.bind_loopback("127.0.0.1", 0).unwrap_err(),
        LocalServerError::Destroyed
    );
}

#[cfg(unix)]
#[test]
fn unix_domain_socket_sets_0600_and_destroy_removes_socket_file() {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;

    let path = std::env::temp_dir().join(format!("exact-ls-{}.sock", std::process::id()));
    let mut srv = LocalServerSession::default();
    let id = srv.bind_unix_socket(&path).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let p2 = path.clone();
    let client = std::thread::spawn(move || {
        let mut s = UnixStream::connect(&p2).unwrap();
        s.write_all(b"ping").unwrap();
        let mut buf = [0u8; 16];
        let n = s.read(&mut buf).unwrap();
        String::from_utf8_lossy(&buf[..n]).into_owned()
    });
    let received = srv.accept_one_unix_line(id, b"pong").unwrap();
    assert_eq!(received, "ping");
    assert_eq!(client.join().unwrap(), "pong");

    srv.destroy();
    assert!(!path.exists());
}

#[test]
fn seeded_non_loopback_bind_and_bad_pipe_names_are_refused() {
    let mut srv = LocalServerSession::default();
    assert!(matches!(
        srv.bind_loopback("0.0.0.0", 0),
        Err(LocalServerError::NonLoopbackRefused(_))
    ));
    assert!(matches!(
        srv.bind_loopback("203.0.113.5", 0),
        Err(LocalServerError::NonLoopbackRefused(_))
    ));
    assert!(validate_windows_pipe_name(r"\\.\pipe\exact-auth-1").is_ok());
    assert!(validate_windows_pipe_name(r"\\.\pipe\other").is_err());
    assert!(validate_windows_pipe_name(r"\\.\pipe\exact-..\escape").is_err());
}

fn http_exchange(addr: std::net::SocketAddr, request: &[u8]) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    stream.write_all(request).unwrap();
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut resp = String::new();
    stream.read_to_string(&mut resp).unwrap();
    resp
}

#[test]
fn threaded_oauth_callback_server_validates_nonce_rejects_replay_and_cleans_up() {
    use crate::server::{LoopbackOAuthServer, MAX_HTTP_REQUEST_BYTES};
    use std::time::Duration;

    let mut srv_a = LoopbackOAuthServer::bind("127.0.0.1", 0, "/oauth/cb", "nonce-alpha").unwrap();
    let mut srv_b = LoopbackOAuthServer::bind("127.0.0.1", 0, "/oauth/cb", "nonce-beta").unwrap();
    assert_ne!(srv_a.local_addr().port(), srv_b.local_addr().port());
    assert!(srv_a.redirect_uri().ends_with("/oauth/cb"));

    // 1. Wrong path -> 404 Not Found.
    let r404 = http_exchange(
        srv_a.local_addr(),
        b"GET /wrong HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert!(r404.starts_with("HTTP/1.1 404"), "{r404}");

    // 2. Wrong OAuth state nonce -> 400 Bad Request.
    let r400 = http_exchange(
        srv_a.local_addr(),
        b"GET /oauth/cb?code=c1&state=wrong-nonce HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert!(r400.starts_with("HTTP/1.1 400"), "{r400}");

    // 3. Oversized request head (> 16 KiB) -> 413 Payload Too Large.
    let huge = format!(
        "GET /oauth/cb?state=nonce-alpha&pad={} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        "x".repeat(MAX_HTTP_REQUEST_BYTES + 256)
    );
    let r413 = http_exchange(srv_a.local_addr(), huge.as_bytes());
    assert!(r413.starts_with("HTTP/1.1 413"), "{r413}");

    // 4. Valid nonce on session A and session B independently -> 200 OK.
    let r200_a = http_exchange(
        srv_a.local_addr(),
        b"GET /oauth/cb?code=code%20a&state=nonce-alpha HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert!(r200_a.starts_with("HTTP/1.1 200"), "{r200_a}");
    let hit_a = srv_a.await_callback(Duration::from_secs(2)).unwrap();
    assert_eq!(hit_a.code.as_deref(), Some("code a"));
    assert_eq!(hit_a.state, "nonce-alpha");

    // 5. Replay against already-consumed single-use callback -> 410 Gone.
    let r410 = http_exchange(
        srv_a.local_addr(),
        b"GET /oauth/cb?code=replayed&state=nonce-alpha HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert!(r410.starts_with("HTTP/1.1 410"), "{r410}");

    // 6. Shutting down session A leaves session B completely operational.
    let addr_a = srv_a.local_addr();
    srv_a.shutdown();
    assert!(TcpStream::connect(addr_a).is_err());

    let r200_b = http_exchange(
        srv_b.local_addr(),
        b"GET /oauth/cb?code=code-b&state=nonce-beta HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert!(r200_b.starts_with("HTTP/1.1 200"), "{r200_b}");
    let hit_b = srv_b.await_callback(Duration::from_secs(2)).unwrap();
    assert_eq!(hit_b.code.as_deref(), Some("code-b"));
    srv_b.shutdown();
}

#[test]
fn native_local_server_host_matches_l1_trace_parity_and_enforces_web_refusal() {
    use crate::server::{HostReply, LocalServerNativeHost};
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{
        Binding, CallOrigin, DoorError, ModuleDoor, PermissionState, SessionGrants,
    };
    use exact_module_doubles::{compare_door_traces, L0Interpreter, L1SessionHost};
    use std::collections::BTreeSet;
    use std::time::Duration;

    let l0 = L0Interpreter::new(schema());
    assert!(l0.evaluate_operation("bindLoopback").is_ok());
    assert!(l0.evaluate_operation("closeListener").is_ok());

    let make_door = |session_id: u64, target: Target, binding: Binding| {
        let mut grants = SessionGrants::default();
        grants.capabilities.insert("net.listen.loopback".into());
        let mut door =
            ModuleDoor::new(session_id, 1, target, vec![schema()], grants, false).unwrap();
        door.bind_package(
            PACKAGE_ID,
            "default",
            binding,
            BTreeSet::from(["loopback".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        door
    };

    // Canonical scenario under Binding::Double (L1SessionHost).
    let mut coords_d = HostCoordinatorRegistry::default();
    let mut door_d = make_door(1, Target::Ios, Binding::Double);
    let mut l1 = L1SessionHost::new(PACKAGE_ID, "default", Binding::Double, LocalServerReducer);
    l1.call(
        &mut door_d,
        &mut coords_d,
        "bindLoopback",
        BTreeMap::from([
            ("host".into(), json!("127.0.0.1")),
            ("port".into(), json!(0)),
        ]),
        1,
        CallOrigin::App,
        false,
        true,
        None,
    )
    .unwrap();
    l1.call(
        &mut door_d,
        &mut coords_d,
        "closeListener",
        BTreeMap::from([("listenerId".into(), json!(1))]),
        1,
        CallOrigin::App,
        false,
        true,
        None,
    )
    .unwrap();
    door_d.destroy(&mut coords_d);

    // Canonical scenario under Binding::Real (LocalServerNativeHost).
    let mut coords_r = HostCoordinatorRegistry::default();
    let mut door_r = make_door(2, Target::Ios, Binding::Real);
    let mut native = LocalServerNativeHost::new_real();
    let (bound, closed) = native
        .run_canonical_scenario(&mut door_r, &mut coords_r)
        .unwrap();
    assert!(bound["address"]
        .as_str()
        .unwrap()
        .starts_with("http://127.0.0.1:"));
    assert_eq!(closed, json!(true));
    assert!(native.is_destroyed());
    assert_eq!(native.active_listener_count(), 0);

    compare_door_traces(door_d.trace(), door_r.trace()).unwrap();

    // End-to-end OAuth callback capture through LocalServerNativeHost + ModuleDoor.
    let mut coords_o = HostCoordinatorRegistry::default();
    let mut door_o = make_door(3, Target::Android, Binding::Real);
    let mut oauth_host = LocalServerNativeHost::new_real();
    let HostReply::Done(listener) = oauth_host
        .bind_oauth_callback(
            &mut door_o,
            &mut coords_o,
            1,
            "127.0.0.1",
            "/auth",
            "st-123",
        )
        .unwrap()
    else {
        panic!("an OAuth bind with no held lease must not wait");
    };
    let lid = listener["listenerId"].as_u64().unwrap();
    let uri = listener["address"].as_str().unwrap().to_string();
    let addr: SocketAddr = uri
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap()
        .0
        .parse()
        .unwrap();
    let resp = http_exchange(
        addr,
        b"GET /auth?code=auth-ok&state=st-123 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert!(resp.starts_with("HTTP/1.1 200"));
    let hit = oauth_host
        .await_oauth_callback(lid, Duration::from_secs(2))
        .unwrap();
    assert_eq!(hit.code.as_deref(), Some("auth-ok"));
    oauth_host.destroy(&mut door_o, &mut coords_o);
    assert_eq!(oauth_host.active_listener_count(), 0);
    assert!(matches!(
        oauth_host.bind_loopback(&mut door_o, &mut coords_o, 1, "127.0.0.1", 0),
        Err(DoorError::SessionDestroyed { session_id: 3 })
    ));

    // Seeded: Target::Web Binding::Real refuses without fallback; Binding::Double still sees DeclaredRefusal!
    let mut grants_web = SessionGrants::default();
    grants_web.capabilities.insert("net.listen.loopback".into());
    let mut door_web_real =
        ModuleDoor::new(4, 1, Target::Web, vec![schema()], grants_web.clone(), false).unwrap();
    assert!(matches!(
        door_web_real.bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["loopback".into()]),
            true,
            PermissionState::Granted,
        ),
        Err(DoorError::ProviderFallbackRefused { .. })
    ));

    let mut coords_web = HostCoordinatorRegistry::default();
    let mut door_web_dbl =
        ModuleDoor::new(5, 1, Target::Web, vec![schema()], grants_web, false).unwrap();
    door_web_dbl
        .bind_package(
            PACKAGE_ID,
            "default",
            Binding::Double,
            BTreeSet::from(["loopback".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
    let mut web_host = LocalServerNativeHost::new_real();
    assert!(matches!(
        web_host.bind_loopback(&mut door_web_dbl, &mut coords_web, 1, "127.0.0.1", 0),
        Err(DoorError::DeclaredRefusal { .. })
    ));
}

/// An Android app that links `loopback` asks for `INTERNET`, which an `AF_INET` listener
/// needs even on loopback; `ipc`, which has no Android adapter, is refused there.
#[test]
fn loopback_on_android_contributes_the_internet_permission() {
    use exact_module_schema::closure::{
        solve_closure, AppModulePlan, ArtifactKind, ArtifactPlan, EmbedMode,
    };
    use std::collections::BTreeSet;
    let s = schema();
    let android_permissions = |slice: &str| -> Result<Vec<String>, String> {
        let plan = AppModulePlan {
            app_id: "app.example".into(),
            target: Target::Android,
            profile: DistributionProfile::AppStore,
            embed_mode: EmbedMode::Standalone,
            selected_providers: BTreeMap::new(),
            config_values: BTreeMap::new(),
            acknowledged_privileged: BTreeSet::new(),
            artifacts: vec![ArtifactPlan {
                kind: ArtifactKind::MainExecutable,
                id: "main".into(),
                reached_symbols: vec![],
                link_ahead_slices: vec![(PACKAGE_ID.into(), slice.into())],
                opted_in_activation_roots: vec![],
            }],
        };
        let closure = solve_closure(&[&s], &plan).map_err(|e| format!("{e:?}"))?;
        Ok((closure.contributions.iter())
            .filter_map(|c| match c {
                BundleContribution::AndroidPermission { name } => Some(name.clone()),
                _ => None,
            })
            .collect())
    };
    assert_eq!(
        android_permissions("loopback").unwrap(),
        ["android.permission.INTERNET"]
    );
    let refused = android_permissions("ipc").unwrap_err();
    assert!(
        refused.contains("local IPC sockets have no Android adapter"),
        "{refused}"
    );
}

#[test]
fn regression_serve_one_http_timeouts_fragmented_reads_host_and_crlf_refusal() {
    use std::time::Duration;

    let mut srv = LocalServerSession::default();
    let (id, addr) = srv.bind_loopback("127.0.0.1", 0).unwrap();

    // 1. Idle connection without sending bytes times out promptly instead of hanging forever.
    let idle_client = std::thread::spawn(move || {
        let _s = TcpStream::connect(addr).unwrap();
        std::thread::sleep(Duration::from_millis(300));
    });
    let err = srv
        .serve_one_http_with_timeout(id, Duration::from_millis(80), |_| (200, vec![], vec![]))
        .unwrap_err();
    assert!(matches!(err, LocalServerError::Io(_)), "{err:?}");
    idle_client.join().unwrap();

    // 2. Non-loopback Host header (DNS rebinding) is refused.
    let rebind_client = std::thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /cb HTTP/1.1\r\nHost: evil.example\r\n\r\n")
            .unwrap();
        let _ = s.shutdown(std::net::Shutdown::Write);
    });
    let err = srv
        .serve_one_http_with_timeout(id, Duration::from_millis(500), |_| (200, vec![], vec![]))
        .unwrap_err();
    assert!(
        matches!(err, LocalServerError::Io(ref m) if m.contains("Host")),
        "{err:?}"
    );
    rebind_client.join().unwrap();

    // 3. Fragmented TCP request split across multiple writes is read completely.
    let frag_client = std::thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /cb?code=ok&state=s1 ").unwrap();
        s.flush().unwrap();
        std::thread::sleep(Duration::from_millis(15));
        s.write_all(b"HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let _ = s.shutdown(std::net::Shutdown::Write);
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        resp
    });
    let req = srv
        .serve_one_http_with_timeout(id, Duration::from_millis(500), |_| {
            (200, vec![], b"done".to_vec())
        })
        .unwrap();
    assert_eq!(req.target, "/cb?code=ok&state=s1");
    assert!(frag_client.join().unwrap().ends_with("done"));

    // 4. Response header containing CR/LF is refused.
    let crlf_client = std::thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /cb HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let _ = s.shutdown(std::net::Shutdown::Write);
    });
    let err = srv
        .serve_one_http_with_timeout(id, Duration::from_millis(500), |_| {
            (
                200,
                vec![("X-Test".into(), "ok\r\nInjected: bad".into())],
                vec![],
            )
        })
        .unwrap_err();
    assert!(
        matches!(err, LocalServerError::InvalidArgument(_)),
        "{err:?}"
    );
    crlf_client.join().unwrap();

    srv.destroy();
}
