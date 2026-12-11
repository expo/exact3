use super::*;
use crate::native::{AuthSessionEdge, UnboundAuthSessionEdge};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::thread;

struct TestAuthSessionEdge {
    core: AuthSessionCore,
    granted_callbacks: BTreeSet<String>,
    destroyed: bool,
    code: String,
}

impl TestAuthSessionEdge {
    fn new(granted_callbacks: BTreeSet<String>) -> Self {
        Self {
            core: AuthSessionCore::default(),
            granted_callbacks,
            destroyed: false,
            code: "test-auth-code".into(),
        }
    }
}

impl AuthSessionEdge for TestAuthSessionEdge {
    fn launch_sheet(
        &mut self,
        request_id: u64,
        req: &AuthSessionRequest,
        ctx: &CallContext,
    ) -> Result<String, AuthSessionError> {
        if self.destroyed {
            return Err(AuthSessionError::Destroyed);
        }
        let (callback_url, _) =
            self.core
                .begin(request_id, req.clone(), &self.granted_callbacks, ctx, None)?;
        let redirect = format!("{callback_url}?code={}&state={}", self.code, req.state);
        let verified = self.core.complete_redirect(request_id, &redirect)?;
        Ok(verified.callback_url)
    }

    fn cancel_active(&mut self, request_id: u64) {
        let _ = self.core.cancel(request_id);
    }

    fn destroy(&mut self) {
        self.destroyed = true;
        self.core.destroy();
    }

    fn is_destroyed(&self) -> bool {
        self.destroyed
    }
}

fn user_ctx() -> CallContext {
    CallContext {
        session_id: 1,
        generation: 1,
        owner: 1,
        request_id: 1,
        origin: CallOrigin::UserGesture,
        user_activation: true,
        foreground: true,
        parent_lease: None,
        presentation_id: None,
    }
}

#[test]
fn loopback_auth_session_delivers_verified_callback_and_destroys_cleanly() {
    schema().validate().unwrap();
    let mut core = AuthSessionCore::default();
    let mut grants = BTreeSet::new();
    grants.insert("http://127.0.0.1/auth/cb".to_string());

    let (cb_url, addr) = core
        .begin(
            1,
            AuthSessionRequest {
                auth_url: "https://idp.example/authorize".into(),
                callback_url: String::new(),
                state: "csrf-token-42".into(),
                ephemeral: true,
            },
            &grants,
            &user_ctx(),
            Some("/auth/cb"),
        )
        .unwrap();
    assert_eq!(core.is_ephemeral_active(), Some(true));
    let addr = addr.unwrap();
    assert!(cb_url.starts_with(&format!("http://127.0.0.1:{}/auth/cb", addr.port())));

    let client = thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /auth/cb?code=auth-code-9&state=csrf-token-42 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        resp
    });

    let res = core.accept_loopback_callback().unwrap();
    let resp = client.join().unwrap();
    assert!(resp.contains("200 OK"));
    assert_eq!(res.code.as_deref(), Some("auth-code-9"));
    assert_eq!(res.state, "csrf-token-42");

    core.destroy();
    assert_eq!(
        core.begin(
            2,
            AuthSessionRequest {
                auth_url: "https://idp.example/authorize".into(),
                callback_url: "http://127.0.0.1/auth/cb".into(),
                state: "s2".into(),
                ephemeral: false,
            },
            &grants,
            &user_ctx(),
            None,
        ),
        Err(AuthSessionError::Destroyed)
    );
}

#[test]
fn seeded_refuses_ungranted_callback_csrf_mismatch_and_concurrent_session() {
    let mut core = AuthSessionCore::default();
    let mut grants = BTreeSet::new();
    grants.insert("myapp://auth/callback".to_string());

    // Ungranted callback refused.
    assert!(matches!(
        core.begin(
            1,
            AuthSessionRequest {
                auth_url: "https://idp.example/authorize".into(),
                callback_url: "evil://steal".into(),
                state: "state-1".into(),
                ephemeral: false,
            },
            &grants,
            &user_ctx(),
            None,
        ),
        Err(AuthSessionError::GrantDenied(_))
    ));

    // Start valid session; second concurrent session fails Busy.
    core.begin(
        1,
        AuthSessionRequest {
            auth_url: "https://idp.example/authorize".into(),
            callback_url: "myapp://auth/callback".into(),
            state: "state-1".into(),
            ephemeral: false,
        },
        &grants,
        &user_ctx(),
        None,
    )
    .unwrap();
    assert_eq!(
        core.begin(
            2,
            AuthSessionRequest {
                auth_url: "https://idp.example/authorize".into(),
                callback_url: "myapp://auth/callback".into(),
                state: "state-2".into(),
                ephemeral: false,
            },
            &grants,
            &user_ctx(),
            None,
        ),
        Err(AuthSessionError::Busy)
    );

    // CSRF state mismatch refused.
    assert!(matches!(
        core.complete_redirect(1, "myapp://auth/callback?code=c&state=wrong-state"),
        Err(AuthSessionError::StateMismatch { .. })
    ));
}

#[test]
fn native_auth_session_host_matches_l1_trace_parity_and_isolates_two_sessions() {
    use crate::native::AuthSessionNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{
        Binding, CallOrigin, DoorError, ModuleDoor, PermissionState, SessionGrants,
    };
    use exact_module_doubles::{compare_door_traces, L0Interpreter, L1SessionHost};

    let l0 = L0Interpreter::new(schema());
    assert!(l0.evaluate_operation("openAuthSession").is_ok());

    let make_door = |session_id: u64, target: Target, binding: Binding| {
        let mut grants = SessionGrants::default();
        grants.capabilities.insert("auth.callback".into());
        let mut door =
            ModuleDoor::new(session_id, 1, target, vec![schema()], grants, false).unwrap();
        door.bind_package(
            PACKAGE_ID,
            "default",
            binding,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        door
    };

    // Canonical scenario under Binding::Double (L1SessionHost).
    let mut coords_d = HostCoordinatorRegistry::default();
    let mut door_d = make_door(1, Target::Ios, Binding::Double);
    let mut l1 = L1SessionHost::new(PACKAGE_ID, "default", Binding::Double, AuthSessionReducer);
    l1.call(
        &mut door_d,
        &mut coords_d,
        "openAuthSession",
        BTreeMap::from([
            ("url".into(), json!("https://auth.exact.example/authorize")),
            ("callback".into(), json!("exactapp://auth/callback")),
            ("state".into(), json!("csrf-state-canonical-01")),
            ("ephemeral".into(), json!(true)),
        ]),
        1,
        CallOrigin::UserGesture,
        true,
        true,
        None,
    )
    .unwrap();
    door_d.destroy(&mut coords_d);

    // Canonical scenario under Binding::Real (AuthSessionNativeHost).
    let mut coords_r = HostCoordinatorRegistry::default();
    let mut door_r = make_door(2, Target::Ios, Binding::Real);
    let mut native = AuthSessionNativeHost::new(
        TestAuthSessionEdge::new(BTreeSet::from(["exactapp://auth/callback".into()])),
        BTreeSet::from(["exactapp://auth/callback".into()]),
    );
    let res = native
        .run_canonical_scenario(&mut door_r, &mut coords_r)
        .unwrap();
    assert_eq!(res["ephemeral"], json!(true));
    assert!(res["callbackUrl"]
        .as_str()
        .unwrap()
        .contains("state=csrf-state-canonical-01"));
    assert!(native.is_destroyed());
    compare_door_traces(door_d.trace(), door_r.trace()).unwrap();

    // Two concurrent real sessions stay strictly isolated.
    let mut coords_a = HostCoordinatorRegistry::default();
    let mut coords_b = HostCoordinatorRegistry::default();
    let mut door_a = make_door(10, Target::Ios, Binding::Real);
    let mut door_b = make_door(11, Target::Android, Binding::Real);
    let mut host_a = AuthSessionNativeHost::new(
        TestAuthSessionEdge::new(BTreeSet::from(["app-a://cb".into()])),
        BTreeSet::from(["app-a://cb".into()]),
    );
    let mut host_b = AuthSessionNativeHost::new(
        TestAuthSessionEdge::new(BTreeSet::from(["app-b://cb".into()])),
        BTreeSet::from(["app-b://cb".into()]),
    );

    let req_a = AuthSessionRequest {
        auth_url: "https://idp.exact.example/a".into(),
        callback_url: "app-a://cb".into(),
        state: "state-a".into(),
        ephemeral: true,
    };
    let req_b = AuthSessionRequest {
        auth_url: "https://idp.exact.example/b".into(),
        callback_url: "app-b://cb".into(),
        state: "state-b".into(),
        ephemeral: false,
    };
    assert!(host_a
        .open_auth_session(&mut door_a, &mut coords_a, 1, true, true, &req_a)
        .is_ok());
    host_a.destroy(&mut door_a, &mut coords_a);
    assert!(matches!(
        host_a.open_auth_session(&mut door_a, &mut coords_a, 1, true, true, &req_a),
        Err(DoorError::SessionDestroyed { session_id: 10 })
    ));
    // Session B remains live and unaffected.
    assert!(host_b
        .open_auth_session(&mut door_b, &mut coords_b, 1, true, true, &req_b)
        .is_ok());
    host_b.destroy(&mut door_b, &mut coords_b);
}

#[test]
fn seeded_auth_session_refuses_missing_activation_non_https_and_tvos() {
    use crate::native::AuthSessionNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, DoorError, ModuleDoor, PermissionState, SessionGrants};

    let mut grants = SessionGrants::default();
    grants.capabilities.insert("auth.callback".into());

    // tvOS Binding::Real -> ProviderFallbackRefused.
    let mut door_tv =
        ModuleDoor::new(20, 1, Target::Tvos, vec![schema()], grants.clone(), false).unwrap();
    assert!(matches!(
        door_tv.bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        ),
        Err(DoorError::ProviderFallbackRefused { .. })
    ));

    // Missing user activation -> UserActivationRequired.
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = ModuleDoor::new(21, 1, Target::Ios, vec![schema()], grants, false).unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["core".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut host = AuthSessionNativeHost::new(
        TestAuthSessionEdge::new(BTreeSet::from(["exactapp://cb".into()])),
        BTreeSet::from(["exactapp://cb".into()]),
    );
    let req = AuthSessionRequest {
        auth_url: "https://idp.exact.example/auth".into(),
        callback_url: "exactapp://cb".into(),
        state: "s1".into(),
        ephemeral: false,
    };
    assert!(matches!(
        host.open_auth_session(&mut door, &mut coords, 1, false, true, &req),
        Err(DoorError::UserActivationRequired { .. })
    ));

    // Non-HTTPS non-loopback URL and userinfo-spoofed loopback URL -> refused.
    for bad_url in [
        "http://evil.example/auth",
        "http://localhost@evil.com/auth",
        "http://localhost:80@evil.com/auth",
        "http://127.0.0.1@evil.com/auth",
        "http://[::1]@evil.com/auth",
        "http://localhost.evil.com:8080/auth",
    ] {
        let bad_url_req = AuthSessionRequest {
            auth_url: bad_url.into(),
            callback_url: "exactapp://cb".into(),
            state: "s2".into(),
            ephemeral: false,
        };
        assert!(
            matches!(
                host.open_auth_session(&mut door, &mut coords, 1, true, true, &bad_url_req),
                Err(DoorError::Custom { code, .. }) if code == "InvalidUrl"
            ),
            "expected InvalidUrl refusal for {bad_url}"
        );
    }

    // Unbound production edge honestly refuses without fabricating tokens.
    let mut unbound = AuthSessionNativeHost::new(
        UnboundAuthSessionEdge::default(),
        BTreeSet::from(["exactapp://cb".into()]),
    );
    assert!(matches!(
        unbound.open_auth_session(&mut door, &mut coords, 1, true, true, &req),
        Err(DoorError::Custom { code, .. }) if code == "Unavailable"
    ));
}

#[test]
fn loopback_tolerates_speculative_tcp_preconnect_and_matches_dynamic_port_grant() {
    // Dynamic loopback port redirect matches grant without port.
    let verified = verify_callback_redirect(
        "http://127.0.0.1/auth/cb",
        "state-dyn",
        "http://127.0.0.1:54321/auth/cb?code=c-dyn&state=state-dyn",
    )
    .unwrap();
    assert_eq!(verified.code.as_deref(), Some("c-dyn"));

    let mut core = AuthSessionCore::default();
    let grants = BTreeSet::from(["http://127.0.0.1/auth/cb".to_string()]);
    let (_cb_url, addr) = core
        .begin(
            8,
            AuthSessionRequest {
                auth_url: "https://idp.example/authorize".into(),
                callback_url: String::new(),
                state: "expected-state-88".into(),
                ephemeral: true,
            },
            &grants,
            &user_ctx(),
            Some("/auth/cb"),
        )
        .unwrap();
    let addr = addr.unwrap();

    let client = thread::spawn(move || {
        // Speculative browser TCP preconnect that closes without sending any bytes.
        let preconnect = TcpStream::connect(addr).unwrap();
        drop(preconnect);

        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(
            b"GET /auth/cb?code=after-preconnect&state=expected-state-88 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        )
        .unwrap();
        let _ = s.shutdown(std::net::Shutdown::Write);
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        resp
    });

    let res = core.accept_loopback_callback().unwrap();
    let resp = client.join().unwrap();
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
    assert_eq!(res.code.as_deref(), Some("after-preconnect"));
    core.destroy();
}

#[test]
fn loopback_auth_session_keeps_listening_past_wrong_state_and_favicon_until_valid_callback() {
    let mut core = AuthSessionCore::default();
    let grants = BTreeSet::from(["http://127.0.0.1/auth/cb".to_string()]);
    let (_cb_url, addr) = core
        .begin(
            7,
            AuthSessionRequest {
                auth_url: "https://idp.example/authorize".into(),
                callback_url: String::new(),
                state: "expected-state-77".into(),
                ephemeral: true,
            },
            &grants,
            &user_ctx(),
            Some("/auth/cb"),
        )
        .unwrap();
    let addr = addr.unwrap();

    let client = thread::spawn(move || {
        let send = |req: &[u8]| {
            let mut s = TcpStream::connect(addr).unwrap();
            s.write_all(req).unwrap();
            let _ = s.shutdown(std::net::Shutdown::Write);
            let mut resp = String::new();
            let _ = s.read_to_string(&mut resp);
            resp
        };
        let r_fav = send(b"GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        let r_bad = send(b"GET /auth/cb?code=fake&state=wrong HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        let r_ok =
            send(b"GET /auth/cb?code=real-77&state=expected-state-77 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        (r_fav, r_bad, r_ok)
    });

    let res = core.accept_loopback_callback().unwrap();
    let (r_fav, r_bad, r_ok) = client.join().unwrap();
    assert!(r_fav.starts_with("HTTP/1.1 404"), "{r_fav}");
    assert!(r_bad.starts_with("HTTP/1.1 400"), "{r_bad}");
    assert!(r_ok.starts_with("HTTP/1.1 200"), "{r_ok}");
    assert_eq!(res.code.as_deref(), Some("real-77"));
    assert_eq!(res.state, "expected-state-77");
    core.destroy();
}

/// Counts launches; any launch is a failure for a request the host must refuse first.
#[derive(Default)]
struct RecordingAuthSessionEdge {
    launches: u32,
    destroyed: bool,
}

impl AuthSessionEdge for RecordingAuthSessionEdge {
    fn launch_sheet(
        &mut self,
        _request_id: u64,
        req: &AuthSessionRequest,
        _ctx: &CallContext,
    ) -> Result<String, AuthSessionError> {
        self.launches += 1;
        Ok(format!("{}?code=c&state={}", req.callback_url, req.state))
    }

    fn cancel_active(&mut self, _request_id: u64) {}

    fn destroy(&mut self) {
        self.destroyed = true;
    }

    fn is_destroyed(&self) -> bool {
        self.destroyed
    }
}

#[test]
fn seeded_host_refuses_bad_url_and_ungranted_callback_before_launching_the_sheet() {
    use crate::native::AuthSessionNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, DoorError, ModuleDoor, PermissionState, SessionGrants};

    let mut grants = SessionGrants::default();
    grants.capabilities.insert("auth.callback".into());
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = ModuleDoor::new(30, 1, Target::Ios, vec![schema()], grants, false).unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["core".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut host = AuthSessionNativeHost::new(
        RecordingAuthSessionEdge::default(),
        BTreeSet::from(["exactapp://cb".into()]),
    );
    let refused = [
        (
            "http://localhost@evil.com/auth",
            "exactapp://cb",
            "InvalidUrl",
        ),
        ("http://evil.example/auth", "exactapp://cb", "InvalidUrl"),
        ("https://idp.exact.example/auth", "evil://cb", "GrantDenied"),
    ];
    for (url, callback, expected) in refused {
        let req = AuthSessionRequest {
            auth_url: url.into(),
            callback_url: callback.into(),
            state: "s".into(),
            ephemeral: false,
        };
        assert!(
            matches!(
                host.open_auth_session(&mut door, &mut coords, 1, true, true, &req),
                Err(DoorError::Custom { code, .. }) if code == expected
            ),
            "expected {expected} for {url} -> {callback}"
        );
    }
    assert_eq!(
        host.edge().launches,
        0,
        "a refused request must never launch the sheet"
    );

    // The session's lease was released by each refusal: a valid request still launches.
    let ok = AuthSessionRequest {
        auth_url: "https://idp.exact.example/auth".into(),
        callback_url: "exactapp://cb".into(),
        state: "s".into(),
        ephemeral: false,
    };
    host.open_auth_session(&mut door, &mut coords, 1, true, true, &ok)
        .unwrap();
    assert_eq!(host.edge().launches, 1);
    host.destroy(&mut door, &mut coords);
}

#[test]
fn regression_duplicate_state_code_and_whitespace_state_are_refused() {
    assert!(matches!(
        verify_callback_redirect(
            "http://127.0.0.1/cb",
            "s1",
            "http://127.0.0.1:5000/cb?state=evil&state=s1&code=c1",
        ),
        Err(AuthSessionError::InvalidUrl(_))
    ));
    assert!(matches!(
        verify_callback_redirect(
            "http://127.0.0.1/cb",
            "s1",
            "http://127.0.0.1:5000/cb?state=s1&code=c1&code=c2",
        ),
        Err(AuthSessionError::InvalidUrl(_))
    ));
    assert!(matches!(
        verify_callback_redirect(
            "http://127.0.0.1/cb",
            "   ",
            "http://127.0.0.1:5000/cb?state=%20%20%20&code=c1",
        ),
        Err(AuthSessionError::StateMismatch { .. })
    ));
}

/// Builds the Apple adapter for macOS with a small driver and runs it: URL userinfo spoofing
/// a loopback host is refused, and plain HTTPS and strict loopback are accepted.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "hourly: compiles ExactAuthSession.swift with swiftc"]
fn swift_adapter_refuses_userinfo_auth_urls() {
    use exact_module_schema::codegen::generate_swift6;
    use std::path::Path;
    use std::process::Command;

    const DRIVER: &str = r#"
import ExactModules
import Foundation

@main
struct UserinfoDriver {
  static func main() {
    var failures: [String] = []
    for bad in [
      "http://localhost@evil.com/auth",
      "http://localhost:80@evil.com/auth",
      "http://127.0.0.1@evil.com/auth",
      "https://user:pw@idp.exact.example/auth",
      "https://user@idp.exact.example/auth",
      "http://localhost.evil.com:8080/auth",
      "http://evil.example/auth",
    ] {
      if (try? ExactAuthSessionSlice.validateAuthUrl(bad)) != nil {
        failures.append("accepted \(bad)")
      }
    }
    for good in [
      "https://idp.exact.example/auth",
      "http://127.0.0.1:8080/auth",
      "http://localhost/auth",
    ] {
      if (try? ExactAuthSessionSlice.validateAuthUrl(good)) == nil {
        failures.append("refused \(good)")
      }
    }
    if failures.isEmpty {
      print("ok")
    } else {
      print(failures.joined(separator: "\n"))
      exit(1)
    }
  }
}
"#;

    let available = Command::new("xcrun")
        .args(["--find", "swiftc"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !available {
        return;
    }
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let runtime = crate_dir.join("../../apple-runtime/ExactModules.swift");
    let adapter = crate_dir.join("swift/ExactAuthSession.swift");
    let tmp = std::env::temp_dir().join(format!("exact-auth-session-swift-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let generated = generate_swift6(&schema(), "core", "ExactModules").unwrap();
    std::fs::write(tmp.join("Generated.swift"), &generated.content).unwrap();
    std::fs::write(tmp.join("Driver.swift"), DRIVER).unwrap();

    let run = |args: &[&std::ffi::OsStr]| {
        let out = Command::new("xcrun")
            .arg("swiftc")
            .args(args)
            .current_dir(&tmp)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "swiftc failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&[
        "-swift-version".as_ref(),
        "6".as_ref(),
        "-parse-as-library".as_ref(),
        "-emit-library".as_ref(),
        "-static".as_ref(),
        "-emit-module".as_ref(),
        "-module-name".as_ref(),
        "ExactModules".as_ref(),
        "-o".as_ref(),
        "libExactModules.a".as_ref(),
        runtime.as_os_str(),
    ]);
    run(&[
        "-swift-version".as_ref(),
        "6".as_ref(),
        "-warnings-as-errors".as_ref(),
        "-parse-as-library".as_ref(),
        "-I".as_ref(),
        ".".as_ref(),
        "-L".as_ref(),
        ".".as_ref(),
        "-lExactModules".as_ref(),
        "-o".as_ref(),
        "driver".as_ref(),
        "Generated.swift".as_ref(),
        adapter.as_os_str(),
        "Driver.swift".as_ref(),
    ]);
    let out = Command::new(tmp.join("driver")).output().unwrap();
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(
        out.status.success(),
        "Swift userinfo checks failed:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
}
