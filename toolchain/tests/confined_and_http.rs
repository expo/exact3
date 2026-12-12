//! Tests for confined directory traversal, embedded rustls HTTP/TLS client
//! enforcement, and `exact-trust` bridge verification/persistence (LLP 1193).
use exact_toolchain::http::{get_bounded, get_bounded_optional, validate_origin_url};
use exact_toolchain::local::{directory, read_confined, read_confined_optional};
use exact_toolchain::release::{read_record, signed_message, ReleaseHead};
use exact_toolchain::trust_bridge::{
    bootstrap_trust, load_state, save_state, verify_and_persist_update, verify_head_against_targets,
};
use exact_trust::{
    encode_envelope, key_id, serialize_root, serialize_targets, serialize_timestamp, sha256_bytes,
    FreshnessPolicy, PublicKeyEntry, RoleKeys, RootMetadata, SignatureEntry, TargetsMetadata,
    TimestampMetadata, TrustState, DEFAULT_AUTOMATED_MAX_AGE, MAX_SIGNED_HEAD_AGE,
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustix::fs::CWD;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::thread;
use std::time::Duration;

fn write_app_pin(app: &Path) {
    fs::write(
        app.join("app.json"),
        format!(r#"{{"toolchain":"sha256:{}"}}"#, "0".repeat(64)),
    )
    .unwrap();
}

#[test]
fn seeded_confined_read_refuses_intermediate_and_leaf_symlinks_and_parent_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root_path = dir.path().join("site");
    fs::create_dir_all(root_path.join("assets")).unwrap();
    fs::write(root_path.join("assets/ok.txt"), b"hello").unwrap();
    fs::write(outside.path().join("secret.txt"), b"secret").unwrap();

    // Intermediate symlink escape: site/escape -> outside
    symlink(outside.path(), root_path.join("escape")).unwrap();
    // Leaf symlink escape: site/assets/link.txt -> outside/secret.txt
    symlink(
        outside.path().join("secret.txt"),
        root_path.join("assets/link.txt"),
    )
    .unwrap();
    // Live origin commits/ symlink escape: site/commits -> outside
    symlink(outside.path(), root_path.join("commits")).unwrap();

    let root_fd = directory(CWD, &root_path).unwrap();
    assert_eq!(
        read_confined(
            &root_fd,
            Path::new("assets/ok.txt"),
            64,
            "unavail",
            "invalid"
        )
        .unwrap(),
        b"hello"
    );

    assert_eq!(
        read_confined(
            &root_fd,
            Path::new("escape/secret.txt"),
            64,
            "unavail",
            "invalid"
        )
        .unwrap_err()
        .code,
        "invalid"
    );
    assert_eq!(
        read_confined(
            &root_fd,
            Path::new("assets/link.txt"),
            64,
            "unavail",
            "invalid"
        )
        .unwrap_err()
        .code,
        "invalid"
    );
    assert_eq!(
        read_confined(
            &root_fd,
            Path::new("../outside/secret.txt"),
            64,
            "unavail",
            "invalid"
        )
        .unwrap_err()
        .code,
        "invalid"
    );
    // Live release::read_record also refuses symlinked commits/ directory.
    assert!(read_record(&root_fd, Path::new("secret.txt")).is_err());

    // Byte cap enforced before full buffering.
    assert_eq!(
        read_confined(
            &root_fd,
            Path::new("assets/ok.txt"),
            3,
            "unavail",
            "invalid"
        )
        .unwrap_err()
        .code,
        "invalid"
    );
}

#[test]
fn seeded_origin_url_refuses_plaintext_non_loopback_and_dns_localhost() {
    assert!(validate_origin_url("https://updates.example.org/stream", false).is_ok());
    assert!(validate_origin_url("https://updates.example.org:8443/stream", false).is_ok());
    assert!(validate_origin_url("https://updates.example.org/v%2F1", false).is_ok());
    assert!(validate_origin_url("http://127.0.0.1/stream%0", true).is_err());
    assert!(validate_origin_url("http://updates.example.org/stream", true).is_err());
    assert!(validate_origin_url("http://localhost:8080/stream", true).is_err());
    assert!(validate_origin_url("http://127.0.0.1:8080/stream", false).is_err());
    assert!(validate_origin_url("http://127.0.0.1:8080/stream", true).is_ok());
    assert!(validate_origin_url("http://[::1]:8080/stream", true).is_ok());
    assert!(validate_origin_url("http://127.0.0.1/stream", true).is_ok());
    assert!(validate_origin_url("http://[::1]/stream", true).is_ok());
    assert!(validate_origin_url("http://127.0.0.1:0/stream", true).is_err());
    assert!(validate_origin_url("http://127.0.0.2:8080/stream", true).is_err());
    assert!(validate_origin_url("https://:443/stream", false).is_err());
    assert!(validate_origin_url("https://host.example:99999/stream", false).is_err());
    assert!(validate_origin_url("https://host.example:0/stream", false).is_err());
    assert!(validate_origin_url("https://[invalid/stream", false).is_err());
    assert!(validate_origin_url("https://evil.example\"onclick=", false).is_err());
    assert!(validate_origin_url("https://user@updates.example.org/stream", false).is_err());
    assert!(validate_origin_url("https://updates.example.org/stream?x=1", false).is_err());
    // get_bounded enforces validate_origin_url at the public entry itself.
    let err = get_bounded(
        "http://127.0.0.1:1/head.json",
        "head.json",
        512,
        Duration::from_secs(1),
        "unavail",
        "bounds",
        false,
        None,
    )
    .unwrap_err();
    assert_eq!(err.code, "toolchain.origin-invalid");
}

#[test]
fn embedded_http_client_refuses_redirects_and_oversized_bodies_without_curl() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req = [0u8; 512];
            let n = stream.read(&mut req).unwrap_or(0);
            let req_str = String::from_utf8_lossy(&req[..n]);
            let resp = if req_str.starts_with("GET /redirect ") {
                "HTTP/1.1 302 Found\r\nLocation: https://evil.example/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string()
            } else if req_str.starts_with("GET /big ") {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{}",
                    "A".repeat(100)
                )
            } else {
                "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nexact".to_string()
            };
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let base = format!("http://{addr}");
    let ok = get_bounded(
        &format!("{base}/ok"),
        "ok",
        16,
        Duration::from_secs(5),
        "unavail",
        "bounds",
        true,
        None,
    )
    .unwrap();
    assert_eq!(ok, b"exact");

    let redir = get_bounded(
        &format!("{base}/redirect"),
        "redirect",
        16,
        Duration::from_secs(5),
        "unavail",
        "bounds",
        true,
        None,
    )
    .unwrap_err();
    assert_eq!(redir.code, "toolchain.origin-redirect");

    let big = get_bounded(
        &format!("{base}/big"),
        "big",
        16,
        Duration::from_secs(5),
        "unavail",
        "bounds",
        true,
        None,
    )
    .unwrap_err();
    assert_eq!(big.code, "bounds");

    server.join().unwrap();
}

#[test]
fn seeded_trust_bridge_persists_root_rotation_before_targets_refusal() {
    let kp = |seed: u8| Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let entry = |k: &Ed25519KeyPair| {
        let mut pk = [0u8; 32];
        pk.copy_from_slice(k.public_key().as_ref());
        PublicKeyEntry {
            key_id: key_id(&pk),
            public_key: pk,
        }
    };
    let sign = |payload: &str, keys: &[&Ed25519KeyPair]| -> Vec<u8> {
        let sigs: Vec<SignatureEntry> = keys
            .iter()
            .map(|k| {
                let e = entry(k);
                let mut sig = [0u8; 64];
                sig.copy_from_slice(k.sign(payload.as_bytes()).as_ref());
                SignatureEntry {
                    key_id: e.key_id,
                    signature: sig,
                }
            })
            .collect();
        encode_envelope(payload, &sigs).into_bytes()
    };
    let role = |threshold: u8, keys: &[&Ed25519KeyPair]| {
        let mut ks: Vec<_> = keys.iter().map(|k| entry(k)).collect();
        ks.sort_by(|a, b| a.key_id.cmp(&b.key_id));
        RoleKeys {
            threshold,
            keys: ks,
        }
    };

    let (r1, r2, t_old, t_new, ts1) = (kp(1), kp(2), kp(3), kp(4), kp(5));
    let now = 1_700_000_000u64;
    let root1 = sign(
        &serialize_root(&RootMetadata {
            domain: "exact.toolchain".into(),
            channel: "stable".into(),
            version: 1,
            issued_at: now,
            expires_at: now + 365 * 86_400,
            freshness: FreshnessPolicy::Automated {
                max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
            },
            max_targets_validity: MAX_SIGNED_HEAD_AGE,
            root: role(2, &[&r1, &r2]),
            targets: role(1, &[&t_old]),
            timestamp: role(1, &[&ts1]),
        }),
        &[&r1, &r2],
    );
    let root2 = sign(
        &serialize_root(&RootMetadata {
            domain: "exact.toolchain".into(),
            channel: "stable".into(),
            version: 2,
            issued_at: now + 10,
            expires_at: now + 365 * 86_400,
            freshness: FreshnessPolicy::Automated {
                max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
            },
            max_targets_validity: MAX_SIGNED_HEAD_AGE,
            root: role(2, &[&r1, &r2]),
            targets: role(1, &[&t_new]),
            timestamp: role(1, &[&ts1]),
        }),
        &[&r1, &r2],
    );

    let app_dir = tempfile::tempdir().unwrap();
    let initial = TrustState {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        root_version: 1,
        root_bytes: root1,
        timestamp_seq_floor: 0,
        timestamp_sha256: None,
        timestamp_floor_keys: None,
        targets_seq_floor: 0,
        targets_sha256: [0u8; 32],
        time_floor: now,
    };
    save_state(&File::open(app_dir.path()).unwrap(), &initial).unwrap();

    // Targets signed by REVOKED t_old paired with valid root2 rotation.
    let bad_targets = sign(
        &serialize_targets(&TargetsMetadata {
            domain: "exact.toolchain".into(),
            channel: "stable".into(),
            sequence: 1,
            issued_at: now + 15,
            expires_at: now + 86_400,
            target: "aarch64-apple-darwin".into(),
            commit: "1111111111111111111111111111111111111111".into(),
            manifest_sha256: sha256_bytes(b"rec"),
            manifest_bytes: 128,
            core_sha256: Some(sha256_bytes(b"core")),
            qualification_sha256: None,
        }),
        &[&t_old],
    );
    let ts = sign(
        &serialize_timestamp(&TimestampMetadata {
            domain: "exact.toolchain".into(),
            channel: "stable".into(),
            timestamp_seq: 1,
            issued_at: now + 15,
            expires_at: now + 86_400,
            targets_sequence: 1,
            targets_sha256: sha256_bytes(&bad_targets),
        }),
        &[&ts1],
    );

    let err = verify_and_persist_update(
        &File::open(app_dir.path()).unwrap(),
        &initial,
        Some(now + 20),
        &[&root2],
        Some(&ts),
        &bad_targets,
    )
    .unwrap_err();
    assert_eq!(err.code, "toolchain.trust-refused");

    // Root v2 MUST already be durably persisted on disk despite targets failure!
    let app_fd = directory(CWD, app_dir.path()).unwrap();
    let reloaded = load_state(&app_fd).unwrap().expect("persisted trust state");
    assert_eq!(reloaded.root_version, 2);
    assert_eq!(reloaded.time_floor, now + 10);

    // Valid targets signed by t_new succeeds against persisted root v2 and matches head.
    let good_targets = sign(
        &serialize_targets(&TargetsMetadata {
            domain: "exact.toolchain".into(),
            channel: "stable".into(),
            sequence: 1,
            issued_at: now + 15,
            expires_at: now + 86_400,
            target: "aarch64-apple-darwin".into(),
            commit: "1111111111111111111111111111111111111111".into(),
            manifest_sha256: sha256_bytes(b"rec"),
            manifest_bytes: 128,
            core_sha256: Some(sha256_bytes(b"core")),
            qualification_sha256: None,
        }),
        &[&t_new],
    );
    let ts2 = sign(
        &serialize_timestamp(&TimestampMetadata {
            domain: "exact.toolchain".into(),
            channel: "stable".into(),
            timestamp_seq: 2,
            issued_at: now + 20,
            expires_at: now + 86_400,
            targets_sequence: 1,
            targets_sha256: sha256_bytes(&good_targets),
        }),
        &[&ts1],
    );
    let outcome = verify_and_persist_update(
        &app_fd,
        &reloaded,
        Some(now + 25),
        &[],
        Some(&ts2),
        &good_targets,
    )
    .unwrap();
    let head = ReleaseHead {
        sequence: 1,
        signed_at: now + 15,
        target: "aarch64-apple-darwin".into(),
        commit: "1111111111111111111111111111111111111111".into(),
        record_sha256: exact_trust::sha256_hex(b"rec"),
        core_sha256: exact_trust::sha256_hex(b"core"),
        signature: String::new(),
    };
    verify_head_against_targets(&head, &outcome.targets).unwrap();

    // Missing core_sha256 in targets must NOT match head.json.
    let mut no_core = outcome.targets.clone();
    no_core.core_sha256 = None;
    assert_eq!(
        verify_head_against_targets(&head, &no_core)
            .unwrap_err()
            .code,
        "toolchain.trust-head-mismatch"
    );

    // Bootstrap trust validates root and persists `.exact/trust-state.json`.
    let boot_dir = tempfile::tempdir().unwrap();
    write_app_pin(boot_dir.path());
    let booted = bootstrap_trust(boot_dir.path(), &initial.root_bytes, now + 1).unwrap();
    assert_eq!(booted.root_version, 1);

    // Unreadable `.exact/trust-state.json` (EACCES) MUST refuse, never return Ok(None).
    use std::os::unix::fs::PermissionsExt;
    let state_path = boot_dir.path().join(".exact/trust-state.json");
    fs::set_permissions(&state_path, fs::Permissions::from_mode(0o000)).unwrap();
    let open_denied = fs::File::open(&state_path).is_err();
    let boot_fd = directory(CWD, boot_dir.path()).unwrap();
    let perm_res = load_state(&boot_fd);
    // Restore permissions before cleanup/assert so tempdir removal succeeds.
    fs::set_permissions(&state_path, fs::Permissions::from_mode(0o600)).unwrap();
    if open_denied {
        assert!(
            perm_res.is_err(),
            "unreadable trust-state.json must fail closed, never downgrade"
        );
    }

    // Confirmed ENOENT returns Ok(None) for read_confined_optional.
    assert!(read_confined_optional(
        &boot_fd,
        Path::new(".exact/does-not-exist.json"),
        1024,
        "invalid"
    )
    .unwrap()
    .is_none());
}

#[test]
fn seeded_live_http_updater_refuses_500_on_root_and_persists_root_when_timestamp_fails() {
    let kp = |seed: u8| Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let entry = |k: &Ed25519KeyPair| {
        let mut pk = [0u8; 32];
        pk.copy_from_slice(k.public_key().as_ref());
        PublicKeyEntry {
            key_id: key_id(&pk),
            public_key: pk,
        }
    };
    let sign = |payload: &str, keys: &[&Ed25519KeyPair]| -> Vec<u8> {
        let sigs: Vec<SignatureEntry> = keys
            .iter()
            .map(|k| {
                let e = entry(k);
                let mut sig = [0u8; 64];
                sig.copy_from_slice(k.sign(payload.as_bytes()).as_ref());
                SignatureEntry {
                    key_id: e.key_id,
                    signature: sig,
                }
            })
            .collect();
        encode_envelope(payload, &sigs).into_bytes()
    };
    let role = |threshold: u8, keys: &[&Ed25519KeyPair]| {
        let mut ks: Vec<_> = keys.iter().map(|k| entry(k)).collect();
        ks.sort_by(|a, b| a.key_id.cmp(&b.key_id));
        RoleKeys {
            threshold,
            keys: ks,
        }
    };

    // 1. Verify get_bounded_optional maps ONLY HTTP 404 to Ok(None), while 500/403 refuse.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = thread::spawn(move || {
        for _ in 0..3 {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 512];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let resp = if req.starts_with("GET /404 ") {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            } else if req.starts_with("GET /500 ") {
                "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            } else {
                "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            };
            let _ = s.write_all(resp.as_bytes());
        }
    });
    let base = format!("http://{addr}");
    assert!(get_bounded_optional(
        &format!("{base}/404"),
        "404",
        64,
        Duration::from_secs(5),
        "unavail",
        "bounds",
        true,
        None,
    )
    .unwrap()
    .is_none());
    assert_eq!(
        get_bounded_optional(
            &format!("{base}/500"),
            "500",
            64,
            Duration::from_secs(5),
            "unavail",
            "bounds",
            true,
            None,
        )
        .unwrap_err()
        .code,
        "unavail"
    );
    assert_eq!(
        get_bounded_optional(
            &format!("{base}/403"),
            "403",
            64,
            Duration::from_secs(5),
            "unavail",
            "bounds",
            true,
            None,
        )
        .unwrap_err()
        .code,
        "unavail"
    );
    srv.join().unwrap();

    // 2. End-to-end live `update_in_cache` over HTTP:
    //    (a) root.2.txt returns 500 -> update MUST fail (never skips revocation).
    //    (b) root.2.txt returns 200 (revoking old key) and timestamp.txt returns 500 ->
    //        update fails AND root.2.txt MUST already be persisted in .exact/trust-state.json!
    //    (c) app marked `toolchainTrustMigrated: true` with missing trust-state.json ->
    //        refuses `toolchain.trust-downgrade` (never falls back to legacy!).
    let (r1, r2, t_old, t_new, ts_k, head_k) = (kp(61), kp(62), kp(63), kp(64), kp(65), kp(66));
    let head_pub_hex: String = head_k
        .public_key()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    std::env::set_var("EXACT_TOOLCHAIN_DEV_PUBLIC_KEY_HEX", &head_pub_hex);

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let root1 = sign(
        &serialize_root(&RootMetadata {
            domain: "exact.toolchain".into(),
            channel: "stable".into(),
            version: 1,
            issued_at: now - 60,
            expires_at: now + 365 * 86_400,
            freshness: FreshnessPolicy::Automated {
                max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
            },
            max_targets_validity: MAX_SIGNED_HEAD_AGE,
            root: role(2, &[&r1, &r2]),
            targets: role(1, &[&t_old]),
            timestamp: role(1, &[&ts_k]),
        }),
        &[&r1, &r2],
    );
    let root2 = sign(
        &serialize_root(&RootMetadata {
            domain: "exact.toolchain".into(),
            channel: "stable".into(),
            version: 2,
            issued_at: now - 30,
            expires_at: now + 365 * 86_400,
            freshness: FreshnessPolicy::Automated {
                max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
            },
            max_targets_validity: MAX_SIGNED_HEAD_AGE,
            root: role(2, &[&r1, &r2]),
            targets: role(1, &[&t_new]),
            timestamp: role(1, &[&ts_k]),
        }),
        &[&r1, &r2],
    );
    let mut head = ReleaseHead {
        sequence: 1,
        signed_at: now - 10,
        target: exact_toolchain::TARGET.into(),
        commit: "1111111111111111111111111111111111111111".into(),
        record_sha256: exact_trust::sha256_hex(b"rec"),
        core_sha256: exact_trust::sha256_hex(b"core"),
        signature: String::new(),
    };
    let head_sig: String = head_k
        .sign(signed_message(&head).as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    head.signature = head_sig;
    let head_json = serde_json::to_vec(&head).unwrap();

    // Case (a): HTTP 500 on trust/root.2.txt refuses update.
    let tmp = tempfile::tempdir().unwrap();
    let app_dir = tmp.path().join("app");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&app_dir).unwrap();
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(
        app_dir.join("app.json"),
        format!(r#"{{"toolchain":"sha256:{}"}}"#, "0".repeat(64)),
    )
    .unwrap();
    bootstrap_trust(&app_dir, &root1, now).unwrap();

    let l1 = TcpListener::bind("127.0.0.1:0").unwrap();
    let a1 = l1.local_addr().unwrap();
    let h1 = head_json.clone();
    let s1 = thread::spawn(move || {
        for _ in 0..2 {
            let (mut s, _) = l1.accept().unwrap();
            let mut buf = [0u8; 512];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req.starts_with("GET /head.json ") {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    h1.len()
                );
                let _ = s.write_all(hdr.as_bytes());
                let _ = s.write_all(&h1);
            } else {
                let _ = s.write_all(
                    b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        }
    });
    let origin1 = Path::new(&format!("http://{a1}")).to_path_buf();
    let err_500 = exact_toolchain::update_in_cache(&app_dir, &origin1, &cache_dir, true)
        .err()
        .expect("500 on root.2.txt must refuse update");
    assert_eq!(err_500.code, "toolchain.trust-unavailable");
    s1.join().unwrap();

    // Case (b): root.2.txt returns 200 (valid revocation) AND root.3.txt returns 500 ->
    // update MUST fail AND root.2.txt prefix MUST STILL be durably persisted BEFORE returning!
    let l2 = TcpListener::bind("127.0.0.1:0").unwrap();
    let a2 = l2.local_addr().unwrap();
    let h2 = head_json.clone();
    let r2_bytes = root2.clone();
    let s2 = thread::spawn(move || {
        for _ in 0..3 {
            let (mut s, _) = l2.accept().unwrap();
            let mut buf = [0u8; 512];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req.starts_with("GET /head.json ") {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    h2.len()
                );
                let _ = s.write_all(hdr.as_bytes());
                let _ = s.write_all(&h2);
            } else if req.starts_with("GET /trust/root.2.txt ") {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    r2_bytes.len()
                );
                let _ = s.write_all(hdr.as_bytes());
                let _ = s.write_all(&r2_bytes);
            } else {
                let _ = s.write_all(
                    b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        }
    });
    let origin2 = Path::new(&format!("http://{a2}")).to_path_buf();
    let err_r3 = exact_toolchain::update_in_cache(&app_dir, &origin2, &cache_dir, true)
        .err()
        .expect("500 on root.3.txt must refuse update");
    assert_eq!(err_r3.code, "toolchain.trust-unavailable");
    s2.join().unwrap();

    let app_fd = directory(CWD, &app_dir).unwrap();
    let persisted = load_state(&app_fd).unwrap().expect("trust state persisted");
    assert_eq!(
        persisted.root_version, 2,
        "root.2.txt revocation must persist even when root.3.txt fetch fails"
    );

    // Case (c): bootstrap_trust already stamped toolchainTrustMigrated=true into app.json!
    // Deleting .exact/trust-state.json MUST immediately refuse legacy downgrade without touching app.json!
    let app_cfg: serde_json::Value =
        serde_json::from_slice(&fs::read(app_dir.join("app.json")).unwrap()).unwrap();
    assert_eq!(app_cfg["toolchainTrustMigrated"], serde_json::json!(true));
    fs::remove_file(app_dir.join(".exact/trust-state.json")).unwrap();
    let l3 = TcpListener::bind("127.0.0.1:0").unwrap();
    let a3 = l3.local_addr().unwrap();
    let h3 = head_json;
    let s3 = thread::spawn(move || {
        let (mut s, _) = l3.accept().unwrap();
        let mut buf = [0u8; 512];
        let _ = s.read(&mut buf);
        let hdr = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            h3.len()
        );
        let _ = s.write_all(hdr.as_bytes());
        let _ = s.write_all(&h3);
    });
    let origin3 = Path::new(&format!("http://{a3}")).to_path_buf();
    let err_dg = exact_toolchain::update_in_cache(&app_dir, &origin3, &cache_dir, true)
        .err()
        .expect("bootstrapped app with missing trust state must refuse legacy downgrade");
    assert_eq!(err_dg.code, "toolchain.trust-downgrade");
    s3.join().unwrap();

    // Case (d): Forged/zero-signature initial root passed to bootstrap_trust MUST refuse!
    let bad_app = tmp.path().join("bad-bootstrap");
    fs::create_dir_all(&bad_app).unwrap();
    write_app_pin(&bad_app);
    let forged_payload = serialize_root(&RootMetadata {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        version: 1,
        issued_at: now - 60,
        expires_at: now + 365 * 86_400,
        freshness: FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        max_targets_validity: MAX_SIGNED_HEAD_AGE,
        root: role(1, &[&r1]),
        targets: role(1, &[&t_old]),
        timestamp: role(1, &[&ts_k]),
    });
    let forged_root = encode_envelope(
        &forged_payload,
        &[SignatureEntry {
            key_id: entry(&r1).key_id,
            signature: [0u8; 64],
        }],
    )
    .into_bytes();
    assert_eq!(
        bootstrap_trust(&bad_app, &forged_root, now)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    assert!(!bad_app.join(".exact/trust-state.json").exists());

    // Case (e): HTTP 200 body truncated shorter than Content-Length refuses origin-truncated!
    let l4 = TcpListener::bind("127.0.0.1:0").unwrap();
    let a4 = l4.local_addr().unwrap();
    let s4 = thread::spawn(move || {
        let (mut s, _) = l4.accept().unwrap();
        let mut buf = [0u8; 512];
        let _ = s.read(&mut buf);
        let _ = s
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nshort");
    });
    assert_eq!(
        get_bounded_optional(
            &format!("http://{a4}/short"),
            "short",
            1024,
            Duration::from_secs(5),
            "unavail",
            "bounds",
            true,
            None,
        )
        .unwrap_err()
        .code,
        "toolchain.origin-truncated"
    );
    s4.join().unwrap();
}

#[test]
fn trust_publish_init_rotate_and_dual_publish_bridge_verify_end_to_end() {
    use exact_toolchain::{
        release::ReleaseHead,
        trust_bridge::{
            bootstrap_trust, load_state, verify_and_persist_update, verify_head_against_targets,
        },
        trust_publish::{
            init_root, rotate_root, sign_origin_checkpoint, sign_targets_and_timestamp,
            write_origin_trust_metadata, TARGETS_FILE, TIMESTAMP_FILE, TRUST_SUBDIR,
        },
    };
    use exact_trust::FreshnessPolicy;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    let rng = SystemRandom::new();
    let gen = || {
        let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap()
    };
    let pub32 = |kp: &Ed25519KeyPair| -> [u8; 32] { kp.public_key().as_ref().try_into().unwrap() };

    let r1 = gen();
    let r2 = gen();
    let t1 = gen();
    let ts1 = gen();
    let now = 1_780_000_000u64;

    let root1 = init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        now,
        now + 365 * 86_400,
        &[&r1],
        &[pub32(&t1)],
        &[pub32(&ts1)],
        1,
        1,
        1,
    )
    .unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let origin = tmp.path().join("origin");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(&origin).unwrap();
    write_app_pin(&app);

    let state1 = bootstrap_trust(&app, &root1, now).unwrap();
    assert_eq!(state1.root_version, 1);

    let head = ReleaseHead {
        sequence: 1,
        signed_at: now,
        target: "aarch64-apple-darwin".into(),
        commit: "a".repeat(40),
        record_sha256: "b".repeat(64),
        core_sha256: "c".repeat(64),
        signature: "0".repeat(128),
    };
    let mk_cp = |r: &[u8], t: &[u8], ts: Option<&[u8]>, k: &Ed25519KeyPair| {
        sign_origin_checkpoint(r, t, ts, 0, 0, &[k]).unwrap()
    };
    let (targets1, ts_bytes1) = sign_targets_and_timestamp(
        &root1,
        &head,
        512,
        Some(&"d".repeat(64)),
        1,
        now,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1 = mk_cp(&root1, &targets1, ts_bytes1.as_deref(), &t1);
    assert!(ts_bytes1.is_some());
    write_origin_trust_metadata(&origin, 1, &root1, &targets1, ts_bytes1.as_deref(), &cp1).unwrap();
    assert!(origin.join(TRUST_SUBDIR).join("root.1.txt").is_file());
    assert!(origin.join(TRUST_SUBDIR).join(TARGETS_FILE).is_file());
    assert!(origin.join(TRUST_SUBDIR).join(TIMESTAMP_FILE).is_file());

    let out1 = verify_and_persist_update(
        &File::open(&app).unwrap(),
        &state1,
        Some(now),
        &[],
        ts_bytes1.as_deref(),
        &targets1,
    )
    .unwrap();
    verify_head_against_targets(&head, &out1.targets).unwrap();

    // Rotate root v1 -> v2 with new targets/timestamp keys and verify full chain.
    let t2 = gen();
    let ts2 = gen();
    let root2 = rotate_root(
        &root1,
        now + 10,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r1],
        &[&r2],
        &[pub32(&t2)],
        &[pub32(&ts2)],
        1,
        1,
        1,
    )
    .unwrap();
    let head2 = ReleaseHead {
        sequence: 2,
        signed_at: now + 20,
        commit: "e".repeat(40),
        record_sha256: "f".repeat(64),
        core_sha256: "1".repeat(64),
        ..head
    };
    let (targets2, ts_bytes2) =
        sign_targets_and_timestamp(&root2, &head2, 1024, None, 2, now + 20, &[&t2], &[&ts2])
            .unwrap();
    let cp2 = mk_cp(&root2, &targets2, ts_bytes2.as_deref(), &t2);
    let app_dir = fs::File::open(&app).unwrap();
    let persisted = load_state(&app_dir).unwrap().unwrap();
    let out2 = verify_and_persist_update(
        &File::open(&app).unwrap(),
        &persisted,
        Some(now + 20),
        &[root2.as_slice()],
        ts_bytes2.as_deref(),
        &targets2,
    )
    .unwrap();
    assert_eq!(out2.next_state.root_version, 2);
    assert_eq!(out2.targets.sequence, 2);
    verify_head_against_targets(&head2, &out2.targets).unwrap();

    // Immutable root version check: idempotent retry succeeds, conflicting v1 refuses.
    write_origin_trust_metadata(&origin, 1, &root1, &targets1, ts_bytes1.as_deref(), &cp1).unwrap();
    let alt_r1 = gen();
    let conflicting_root1 = init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        now,
        now + 365 * 86_400,
        &[&alt_r1],
        &[pub32(&t1)],
        &[pub32(&ts1)],
        1,
        1,
        1,
    )
    .unwrap();
    assert_eq!(
        write_origin_trust_metadata(
            &origin,
            1,
            &conflicting_root1,
            &targets1,
            ts_bytes1.as_deref(),
            &cp1,
        )
        .unwrap_err()
        .code,
        "toolchain.immutable-conflict"
    );

    // Publish rotated root v2 onto origin; subsequent downgrade to v1 or skipping to v4 must refuse.
    write_origin_trust_metadata(&origin, 2, &root2, &targets2, ts_bytes2.as_deref(), &cp2).unwrap();
    assert!(origin.join(TRUST_SUBDIR).join("root.2.txt").is_file());
    // Downgrade to v1 after v2 is published must be refused and leave targets/timestamp untouched.
    let targets_after_v2 = fs::read(origin.join(TRUST_SUBDIR).join(TARGETS_FILE)).unwrap();
    let ts_after_v2 = fs::read(origin.join(TRUST_SUBDIR).join(TIMESTAMP_FILE)).unwrap();
    assert_eq!(
        write_origin_trust_metadata(&origin, 1, &root1, &targets1, ts_bytes1.as_deref(), &cp1)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    assert_eq!(
        fs::read(origin.join(TRUST_SUBDIR).join(TARGETS_FILE)).unwrap(),
        targets_after_v2
    );
    assert_eq!(
        fs::read(origin.join(TRUST_SUBDIR).join(TIMESTAMP_FILE)).unwrap(),
        ts_after_v2
    );

    // Skipping v3 (attempting to publish v4 directly onto an origin at v2) must be refused.
    let r3 = gen();
    let r4 = gen();
    let root3 = rotate_root(
        &root2,
        now + 30,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r2],
        &[&r3],
        &[pub32(&t2)],
        &[pub32(&ts2)],
        1,
        1,
        1,
    )
    .unwrap();
    let root4 = rotate_root(
        &root3,
        now + 40,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r3],
        &[&r4],
        &[pub32(&t2)],
        &[pub32(&ts2)],
        1,
        1,
        1,
    )
    .unwrap();
    let (targets4, ts_bytes4) =
        sign_targets_and_timestamp(&root4, &head2, 1024, None, 4, now + 40, &[&t2], &[&ts2])
            .unwrap();
    let cp4 = mk_cp(&root4, &targets4, ts_bytes4.as_deref(), &t2);
    assert_eq!(
        write_origin_trust_metadata(&origin, 4, &root4, &targets4, ts_bytes4.as_deref(), &cp4)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    assert!(!origin.join(TRUST_SUBDIR).join("root.4.txt").exists());

    // An unchained forged v3 signed by unrelated root keys must also be refused.
    let rogue_root3 = rotate_root(
        &conflicting_root1,
        now + 30,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&alt_r1],
        &[&r3],
        &[pub32(&t2)],
        &[pub32(&ts2)],
        1,
        1,
        1,
    )
    .unwrap();
    assert_eq!(
        write_origin_trust_metadata(
            &origin,
            2,
            &rogue_root3,
            &targets2,
            ts_bytes2.as_deref(),
            &cp2,
        )
        .unwrap_err()
        .code,
        "toolchain.immutable-conflict"
    );
    let rogue_v3 = rotate_root(
        &rogue_root3,
        now + 35,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r3],
        &[&r4],
        &[pub32(&t2)],
        &[pub32(&ts2)],
        1,
        1,
        1,
    )
    .unwrap();
    let (targets_rogue, ts_rogue) =
        sign_targets_and_timestamp(&rogue_v3, &head2, 1024, None, 3, now + 35, &[&t2], &[&ts2])
            .unwrap();
    let cp_rogue = mk_cp(&rogue_v3, &targets_rogue, ts_rogue.as_deref(), &t2);
    assert_eq!(
        write_origin_trust_metadata(
            &origin,
            3,
            &rogue_v3,
            &targets_rogue,
            ts_rogue.as_deref(),
            &cp_rogue,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert!(!origin.join(TRUST_SUBDIR).join("root.3.txt").exists());

    // Corrupting an earlier root in the chain (root.1.txt) must fail even when re-publishing
    // under unchanged root.2.txt so clients are never served a broken chain.
    let corrupted_origin = tmp.path().join("corrupted-origin");
    fs::create_dir_all(&corrupted_origin).unwrap();
    write_origin_trust_metadata(
        &corrupted_origin,
        1,
        &root1,
        &targets1,
        ts_bytes1.as_deref(),
        &cp1,
    )
    .unwrap();
    write_origin_trust_metadata(
        &corrupted_origin,
        2,
        &root2,
        &targets2,
        ts_bytes2.as_deref(),
        &cp2,
    )
    .unwrap();
    fs::write(
        corrupted_origin.join(TRUST_SUBDIR).join("root.1.txt"),
        b"corrupted",
    )
    .unwrap();
    assert_eq!(
        write_origin_trust_metadata(
            &corrupted_origin,
            2,
            &root2,
            &targets2,
            ts_bytes2.as_deref(),
            &cp2,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );

    // If targets installation fails after root.2.txt is linked during a v1 -> v2 rotation,
    // root exposure is irreversible: root.2.txt and staged v2 metadata stay preserved on disk
    // for forward recovery (never retracted to strand clients that already pinned v2), and
    // retrying v2 publication completes forward cleanly once the fault clears.
    let rollback_origin = tmp.path().join("rollback-rotation-origin");
    fs::create_dir_all(&rollback_origin).unwrap();
    write_origin_trust_metadata(
        &rollback_origin,
        1,
        &root1,
        &targets1,
        ts_bytes1.as_deref(),
        &cp1,
    )
    .unwrap();
    let rb_fd = exact_toolchain::local::directory(rustix::fs::CWD, &rollback_origin).unwrap();
    let prepared = exact_toolchain::trust_publish::PreparedOriginTrust::prepare(
        &rb_fd,
        2,
        root2.clone(),
        &targets2,
        ts_bytes2.as_deref(),
        &cp2,
    )
    .unwrap();
    // Inject EISDIR on targets.txt rename after prepare succeeded.
    fs::remove_file(rollback_origin.join(TRUST_SUBDIR).join(TARGETS_FILE)).unwrap();
    fs::create_dir(rollback_origin.join(TRUST_SUBDIR).join(TARGETS_FILE)).unwrap();
    let err = prepared.install(&rb_fd).unwrap_err();
    assert!(
        err.reason
            .contains("root.2.txt is exposed and irreversible")
            && err.reason.contains("forward recovery"),
        "unexpected error: {}",
        err.reason
    );
    assert!(
        rollback_origin
            .join(TRUST_SUBDIR)
            .join("root.2.txt")
            .is_file(),
        "exposed root.2.txt must remain immutable for forward recovery"
    );
    let staged_preserved = fs::read_dir(rollback_origin.join(TRUST_SUBDIR))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".trust-stage-"))
        .count();
    assert!(
        staged_preserved >= 2,
        "staged v2 targets and timestamp must remain preserved for forward recovery (found {staged_preserved})"
    );
    // Clear the injected targets fault, restore the stale v1 targets to simulate a
    // crashed-rotation state (root.2.txt exposed alongside v1 metadata), and verify that
    // a retry which fails during timestamp installation stays forward-only rather than
    // rolling targets.txt back to the retired v1 keys.
    fs::remove_dir(rollback_origin.join(TRUST_SUBDIR).join(TARGETS_FILE)).unwrap();
    fs::write(
        rollback_origin.join(TRUST_SUBDIR).join(TARGETS_FILE),
        &targets1,
    )
    .unwrap();
    let prepared_retry = exact_toolchain::trust_publish::PreparedOriginTrust::prepare(
        &rb_fd,
        2,
        root2.clone(),
        &targets2,
        ts_bytes2.as_deref(),
        &cp2,
    )
    .unwrap();
    fs::remove_file(rollback_origin.join(TRUST_SUBDIR).join(TIMESTAMP_FILE)).unwrap();
    fs::create_dir(rollback_origin.join(TRUST_SUBDIR).join(TIMESTAMP_FILE)).unwrap();
    let retry_err = prepared_retry.install(&rb_fd).unwrap_err();
    assert!(
        retry_err.reason.contains("forward recovery"),
        "expected forward-only error on crashed-rotation retry: {}",
        retry_err.reason
    );
    assert_eq!(
        fs::read(rollback_origin.join(TRUST_SUBDIR).join(TARGETS_FILE)).unwrap(),
        targets2,
        "crashed-rotation retry must NOT roll targets.txt back to retired v1 keys"
    );
    // Clear the timestamp fault and complete forward recovery cleanly.
    fs::remove_dir(rollback_origin.join(TRUST_SUBDIR).join(TIMESTAMP_FILE)).unwrap();
    write_origin_trust_metadata(
        &rollback_origin,
        2,
        &root2,
        &targets2,
        ts_bytes2.as_deref(),
        &cp2,
    )
    .unwrap();
    let remaining_stages = fs::read_dir(rollback_origin.join(TRUST_SUBDIR))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".trust-stage-"))
        .count();
    assert_eq!(
        remaining_stages, 0,
        "successful forward recovery must reclaim stale .trust-stage-* files"
    );
    assert_eq!(
        fs::read(rollback_origin.join(TRUST_SUBDIR).join(TARGETS_FILE)).unwrap(),
        targets2
    );
    assert_eq!(
        fs::read(rollback_origin.join(TRUST_SUBDIR).join(TIMESTAMP_FILE)).unwrap(),
        ts_bytes2.as_deref().unwrap()
    );

    // Expired-root rotation: an already-expired prior root must still be
    // rotatable into an unexpired successor root v(N+1) verified by exact_trust.
    let expired_at = now + 400 * 86_400;
    let r_after_expiry = gen();
    let rotated_from_expired = rotate_root(
        &root2,
        expired_at,
        expired_at + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r2],
        &[&r_after_expiry],
        &[pub32(&t2)],
        &[pub32(&ts2)],
        1,
        1,
        1,
    )
    .unwrap();
    let (_, expired_rot_meta) = exact_trust::parse_root(&rotated_from_expired).unwrap();
    assert_eq!(expired_rot_meta.version, 3);
    // Rotating an expired root into an ALREADY-EXPIRED successor must still be refused.
    assert_eq!(
        rotate_root(
            &root2,
            expired_at,
            expired_at,
            FreshnessPolicy::Automated {
                max_age_secs: 86_400,
            },
            30 * 86_400,
            &[&r2],
            &[&r_after_expiry],
            &[pub32(&t2)],
            &[pub32(&ts2)],
            1,
            1,
            1,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );

    // Same-root sequence rollback (seq 2 -> seq 1) and same-sequence equivocation (differing
    // targets at seq 2) must BOTH be refused before altering origin files.
    let head_seq1_v2 = ReleaseHead {
        sequence: 1,
        ..head2.clone()
    };
    let (targets_seq1_v2, ts_seq1_v2) = sign_targets_and_timestamp(
        &root2,
        &head_seq1_v2,
        1024,
        None,
        1,
        now + 25,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let cp_seq1_v2 = mk_cp(&root2, &targets_seq1_v2, ts_seq1_v2.as_deref(), &t2);
    assert_eq!(
        write_origin_trust_metadata(
            &rollback_origin,
            2,
            &root2,
            &targets_seq1_v2,
            ts_seq1_v2.as_deref(),
            &cp_seq1_v2,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    let head_equiv = ReleaseHead {
        commit: "9".repeat(40),
        ..head2.clone()
    };
    let (targets_equiv, ts_equiv) = sign_targets_and_timestamp(
        &root2,
        &head_equiv,
        1024,
        None,
        2,
        now + 26,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let cp_equiv = mk_cp(&root2, &targets_equiv, ts_equiv.as_deref(), &t2);
    assert_eq!(
        write_origin_trust_metadata(
            &rollback_origin,
            2,
            &root2,
            &targets_equiv,
            ts_equiv.as_deref(),
            &cp_equiv,
        )
        .unwrap_err()
        .code,
        "toolchain.immutable-conflict"
    );
    // Idempotent byte-identical retry at seq 2 still succeeds cleanly.
    write_origin_trust_metadata(
        &rollback_origin,
        2,
        &root2,
        &targets2,
        ts_bytes2.as_deref(),
        &cp2,
    )
    .unwrap();

    // Later-second head repair / timestamp refresh at already-published targets seq 2.
    let (next_ts_seq, eff_now) = exact_toolchain::trust_publish::next_timestamp_floor(
        &rb_fd,
        &root2,
        head2.sequence,
        now + 60,
    )
    .unwrap();
    assert_eq!(next_ts_seq, 3);
    assert_eq!(eff_now, now + 60);
    let (targets2_repair, ts_bytes2_repair) = sign_targets_and_timestamp(
        &root2,
        &head2,
        1024,
        None,
        next_ts_seq,
        eff_now,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let cp2_repair = mk_cp(&root2, &targets2_repair, ts_bytes2_repair.as_deref(), &t2);
    assert_eq!(targets2_repair, targets2);
    assert_ne!(ts_bytes2_repair.as_deref(), ts_bytes2.as_deref());
    write_origin_trust_metadata(
        &rollback_origin,
        2,
        &root2,
        &targets2_repair,
        ts_bytes2_repair.as_deref(),
        &cp2_repair,
    )
    .unwrap();
    // Backward clock during subsequent repair must still preserve effective_now >= prev issued_at.
    let (next_ts_seq_back, eff_now_back) = exact_toolchain::trust_publish::next_timestamp_floor(
        &rb_fd,
        &root2,
        head2.sequence,
        now + 30,
    )
    .unwrap();
    assert_eq!(next_ts_seq_back, 4);
    assert_eq!(eff_now_back, now + 60);

    // Targets-signed `.trust-active.2.txt` (seq 5, time_floor now+90) advances floor
    // past reverted `timestamp.txt`, while uncheckpointed `.trust-exposed-ts-*` refuses.
    let (_, staged_ts5) =
        sign_targets_and_timestamp(&root2, &head2, 1024, None, 5, now + 90, &[&t2], &[&ts2])
            .unwrap();
    let cp5 =
        sign_origin_checkpoint(&root2, &targets2, staged_ts5.as_deref(), 0, 0, &[&t2]).unwrap();
    let trust_dir = rollback_origin.join(TRUST_SUBDIR);
    let cp_path = trust_dir.join(".trust-active.2.txt");
    let orig_cp2 = fs::read(&cp_path).unwrap();
    fs::write(&cp_path, &cp5).unwrap();
    let (next_ts, eff_now) = exact_toolchain::trust_publish::next_timestamp_floor(
        &rb_fd,
        &root2,
        head2.sequence,
        now + 70,
    )
    .unwrap();
    assert_eq!((next_ts, eff_now), (6, now + 90));
    fs::write(&cp_path, &orig_cp2).unwrap();
    let marker = trust_dir.join(".trust-exposed-ts-crash-test");
    fs::write(&marker, staged_ts5.as_deref().unwrap()).unwrap();
    assert_eq!(
        exact_toolchain::trust_publish::next_timestamp_floor(
            &rb_fd,
            &root2,
            head2.sequence,
            now + 70
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    fs::remove_file(&marker).unwrap();

    // Destination chain validation in `write_or_sync_root_at`: a directory holding root A1
    // must refuse installing unrelated root B2 (rotated from a different B1) as root.2.txt.
    let chain_dir = tmp.path().join("chain-check-dir");
    fs::create_dir_all(&chain_dir).unwrap();
    let chain_fd = exact_toolchain::local::directory(rustix::fs::CWD, &chain_dir).unwrap();
    exact_toolchain::trust_publish::write_or_sync_root_at(&chain_fd, 1, &root1, None, now).unwrap();
    assert_eq!(
        exact_toolchain::trust_publish::write_or_sync_root_at(
            &chain_fd,
            2,
            &rogue_root3,
            Some(&conflicting_root1),
            now + 30,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert!(!chain_dir.join("root.2.txt").exists());
    // Valid rotation A1 -> A2 succeeds cleanly into the same directory.
    exact_toolchain::trust_publish::write_or_sync_root_at(
        &chain_fd,
        2,
        &root2,
        Some(&root1),
        now + 10,
    )
    .unwrap();
    assert!(chain_dir.join("root.2.txt").is_file());
}
