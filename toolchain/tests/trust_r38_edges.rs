//! Integration tests for expired Automated targets repair, backward-clock root
//! rotation and idempotent re-sync, checkpoint/snapshot-only trust origin guards,
//! and wiped-metadata migration refusal (LLP 1193 S2).
use exact_toolchain::local::directory;
use exact_toolchain::release::ReleaseTarget;
use exact_toolchain::trust_publish;
use exact_trust::FreshnessPolicy;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustix::fs::CWD;
use std::fs;

fn make_key() -> (Ed25519KeyPair, [u8; 32]) {
    let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let kp = Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap();
    let pk: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
    (kp, pk)
}

fn sample_head(seq: u64, issued_at: u64) -> ReleaseTarget {
    ReleaseTarget {
        sequence: seq,
        issued_at,
        target: "aarch64-apple-darwin".into(),
        commit: "a".repeat(40),
        record_sha256: "b".repeat(64),
        core_sha256: "c".repeat(64),
    }
}

fn mk_cp(
    root: &[u8],
    targets: &[u8],
    ts: Option<&[u8]>,
    ts_floor: u64,
    time_floor: u64,
    signer: &Ed25519KeyPair,
) -> Vec<u8> {
    trust_publish::sign_origin_checkpoint(root, targets, ts, ts_floor, time_floor, &[signer])
        .unwrap()
}

#[test]
fn automated_expired_targets_repair_and_checkpoint_ahead_of_targets_rotation_guard() {
    let tmp = tempfile::tempdir().unwrap();
    let t0 = 1_800_000_000u64;
    let (r1, _) = make_key();
    let (r2, _) = make_key();
    let (t1, t1_pub) = make_key();
    let (_t2, t2_pub) = make_key();
    let (ts1, ts1_pub) = make_key();
    let (_ts2, ts2_pub) = make_key();

    let root_v1 = trust_publish::init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        60,
        t0,
        t0 + 365 * 86_400,
        &[&r1],
        &[t1_pub],
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let root_v2 = trust_publish::rotate_root(
        &root_v1,
        t0 + 30,
        t0 + 2 * 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        60,
        &[&r1],
        &[&r2],
        &[t2_pub],
        &[ts2_pub],
        1,
        1,
        1,
    )
    .unwrap();

    let origin = tmp.path().join("auto-expired-repair");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();

    let head1 = sample_head(1, t0 + 10);
    let (t1_1, ts1_1) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        t0 + 10,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1_1 = mk_cp(&root_v1, &t1_1, ts1_1.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &t1_1,
        ts1_1.as_deref(),
        &cp1_1,
    )
    .unwrap();

    // Commit seq 2 at T+20 (expires at T+80), then resume at T+200 (after targets expired).
    let head2 = sample_head(2, t0 + 20);
    assert_eq!(
        trust_publish::sign_targets_and_timestamp(
            &root_v1,
            &head2,
            1024,
            None,
            2,
            t0 + 200,
            &[&t1],
            &[&ts1],
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    let (t1_2, ts1_2) = trust_publish::sign_targets_and_timestamp_with_options(
        &root_v1,
        &head2,
        1024,
        None,
        2,
        t0 + 200,
        &[&t1],
        &[&ts1],
        true,
    )
    .unwrap();
    assert!(ts1_2.is_some());
    assert_eq!(
        trust_publish::sign_origin_checkpoint(
            &root_v1,
            &t1_2,
            ts1_2.as_deref(),
            1,
            t0 + 200,
            &[&t1],
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    let cp1_2 = trust_publish::sign_origin_checkpoint_with_options(
        &root_v1,
        &t1_2,
        ts1_2.as_deref(),
        1,
        t0 + 200,
        &[&t1],
        true,
    )
    .unwrap();
    trust_publish::PreparedOriginTrust::prepare_with_signer(
        &origin_fd,
        1,
        root_v1.clone(),
        &t1_2,
        ts1_2.as_deref(),
        &cp1_2,
        None,
        true,
    )
    .unwrap()
    .install(&origin_fd)
    .unwrap();

    // `write_or_sync_root_at` refuses exposing `root.2.txt` when `.trust-active.1.txt`
    // advanced ahead of `targets.txt`.
    let head3 = sample_head(3, t0 + 210);
    let (t1_3, ts1_3) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head3,
        1024,
        None,
        3,
        t0 + 210,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1_3 = mk_cp(&root_v1, &t1_3, ts1_3.as_deref(), 2, t0 + 210, &t1);
    fs::write(origin.join("trust/.trust-active.1.txt"), &cp1_3).unwrap();
    let trust_fd = directory(CWD, &origin.join("trust")).unwrap();
    assert_eq!(
        trust_publish::write_or_sync_root_at(&trust_fd, 2, &root_v2, Some(&root_v1), t0 + 220)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    assert!(!origin.join("trust/root.2.txt").exists());
}

#[test]
fn backward_clock_root_sync_and_rotation_recover_while_unexposed_future_root_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let t0 = 1_800_000_000u64;
    let (r1, _) = make_key();
    let (r2, _) = make_key();
    let (_t1, t1_pub) = make_key();
    let (_t2, t2_pub) = make_key();
    let (_ts1, ts1_pub) = make_key();
    let (_ts2, ts2_pub) = make_key();

    let root_v1 = trust_publish::init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        t0 + 7200,
        t0 + 7200 + 365 * 86_400,
        &[&r1],
        &[t1_pub],
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();

    // Unexposed future-dated root MUST still fail when the directory holds no prior root.
    let empty_dir = tmp.path().join("empty-roots");
    fs::create_dir_all(&empty_dir).unwrap();
    let empty_fd = directory(CWD, &empty_dir).unwrap();
    assert_eq!(
        trust_publish::write_or_sync_root_at(&empty_fd, 1, &root_v1, None, t0)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // Once exposed at T+7200, stepping wall clock back to T still allows BOTH idempotent
    // re-sync AND rotating to root v2.
    trust_publish::write_or_sync_root_at(&empty_fd, 1, &root_v1, None, t0 + 7200).unwrap();
    trust_publish::write_or_sync_root_at(&empty_fd, 1, &root_v1, None, t0).unwrap();

    let root_v2 = trust_publish::rotate_root(
        &root_v1,
        t0,
        t0 + 7200 + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r1],
        &[&r2],
        &[t2_pub],
        &[ts2_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let (_, r2_meta) = exact_trust::parse_root(&root_v2).unwrap();
    assert_eq!(r2_meta.issued_at, t0 + 7200);
    trust_publish::write_or_sync_root_at(&empty_fd, 2, &root_v2, Some(&root_v1), t0).unwrap();
    // Idempotent retry of root v2 under the same backward wall clock also succeeds.
    trust_publish::write_or_sync_root_at(&empty_fd, 2, &root_v2, Some(&root_v1), t0).unwrap();
}

#[test]
fn checkpoint_or_snapshot_only_trust_dir_is_not_legacy_and_wiped_origin_refuses_rotation() {
    let tmp = tempfile::tempdir().unwrap();
    let t0 = 1_800_000_000u64;
    let (r1, _) = make_key();
    let (r2, _) = make_key();
    let (r3, _) = make_key();
    let (t1, t1_pub) = make_key();
    let (ts1, ts1_pub) = make_key();

    let root_v1 = trust_publish::init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        t0,
        t0 + 365 * 86_400,
        &[&r1],
        &[t1_pub],
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let root_v2 = trust_publish::rotate_root(
        &root_v1,
        t0 + 50,
        t0 + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r1],
        &[&r2],
        &[t1_pub],
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let root_v3 = trust_publish::rotate_root(
        &root_v2,
        t0 + 100,
        t0 + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r2],
        &[&r3],
        &[t1_pub],
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();

    // 1. An origin holding ONLY `.trust-active.1.txt` or `.trust-prev-targets.1.txt`
    // (no root.*.txt, targets.txt, or timestamp.txt) MUST NOT be treated as legacy.
    let head1 = sample_head(1, t0 + 10);
    let (t_bytes, ts_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        t0 + 10,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1 = mk_cp(&root_v1, &t_bytes, ts_bytes.as_deref(), 0, 0, &t1);

    for (label, fname, contents) in [
        ("checkpoint-only", ".trust-active.1.txt", cp1.as_slice()),
        (
            "prev-snapshot-only",
            ".trust-prev-targets.1.txt",
            t_bytes.as_slice(),
        ),
        (
            "ts-snapshot-only",
            ".trust-ts-targets.1.txt",
            t_bytes.as_slice(),
        ),
    ] {
        let origin = tmp.path().join(label);
        fs::create_dir_all(origin.join("trust")).unwrap();
        fs::write(origin.join("trust").join(fname), contents).unwrap();
        let origin_fd = directory(CWD, &origin).unwrap();
        assert!(
            trust_publish::origin_has_trust_metadata(&origin_fd).unwrap(),
            "{label} must be recognized as having trust metadata"
        );
        assert_eq!(
            trust_publish::require_origin_trust_matches_target(&origin_fd, &head1)
                .unwrap_err()
                .code,
            "toolchain.trust-refused",
            "{label} must refuse plain repair"
        );
    }

    // 2. Wiping targets.txt, timestamp.txt, and .trust-active.* while root.1.txt + root.2.txt
    // remain on disk MUST refuse linking root.3.txt when `require_migrated = true` (live origin).
    let wiped = tmp.path().join("wiped-origin");
    fs::create_dir_all(wiped.join("trust")).unwrap();
    fs::write(wiped.join("trust/root.1.txt"), &root_v1).unwrap();
    fs::write(wiped.join("trust/root.2.txt"), &root_v2).unwrap();
    let trust_fd = directory(CWD, &wiped.join("trust")).unwrap();
    assert_eq!(
        trust_publish::write_or_sync_root_at_with_options(
            &trust_fd,
            3,
            &root_v3,
            Some(&root_v2),
            t0 + 120,
            true,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert!(!wiped.join("trust/root.3.txt").exists());
}

#[test]
fn prepare_writes_zero_origin_files_and_compromised_timestamp_key_cannot_poison_floor() {
    let tmp = tempfile::tempdir().unwrap();
    let t0 = 1_800_000_000u64;
    let (r1, _) = make_key();
    let (r2, _) = make_key();
    let (t1, t1_pub) = make_key();
    let (ts1, ts1_pub) = make_key();

    let root_v1 = trust_publish::init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        t0,
        t0 + 365 * 86_400,
        &[&r1],
        &[t1_pub],
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let head1 = sample_head(1, t0 + 10);
    let (t_bytes, ts_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        t0 + 10,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1 = mk_cp(&root_v1, &t_bytes, ts_bytes.as_deref(), 0, 0, &t1);

    // 1. Fresh origin: `PreparedOriginTrust::prepare` MUST NOT create `trust/` or any
    // `.trust-stage-*` files before `install()` runs (after `<key>.trust` and backup commit).
    let fresh = tmp.path().join("fresh-no-prestage");
    fs::create_dir_all(&fresh).unwrap();
    let fresh_fd = directory(CWD, &fresh).unwrap();
    fresh_fd.lock().unwrap();
    let prepared = trust_publish::PreparedOriginTrust::prepare(
        &fresh_fd,
        1,
        root_v1.clone(),
        &t_bytes,
        ts_bytes.as_deref(),
        &cp1,
    )
    .unwrap();
    assert!(!fresh.join("trust").exists());
    drop(prepared);
    assert!(!fresh.join("trust").exists());

    // Now install v1 cleanly, then prepare seq 2 and verify ZERO `.trust-stage-*` files
    // exist in `trust/` before `install()` runs.
    trust_publish::write_origin_trust_metadata_at(
        &fresh_fd,
        1,
        &root_v1,
        &t_bytes,
        ts_bytes.as_deref(),
        &cp1,
    )
    .unwrap();
    let (_, ts_seq2) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        2,
        t0 + 20,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp2 = mk_cp(&root_v1, &t_bytes, ts_seq2.as_deref(), 1, t0 + 10, &t1);
    let prep2 = trust_publish::PreparedOriginTrust::prepare(
        &fresh_fd,
        1,
        root_v1.clone(),
        &t_bytes,
        ts_seq2.as_deref(),
        &cp2,
    )
    .unwrap();
    let stages_before_install: Vec<_> = fs::read_dir(fresh.join("trust"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".trust-stage-"))
        .collect();
    assert!(
        stages_before_install.is_empty(),
        "prepare must never leak signed stage files into origin before install"
    );
    drop(prep2);

    // 2. Compromised online timestamp key plants a valid `ts1`-signed `timestamp.txt`
    // with far-future `issued_at` or `u64::MAX` sequence on the origin. Neither may
    // advance `time_floor` or `timestamp_seq` past the targets-signed checkpoint.
    let saved_ts = fs::read(fresh.join("trust/timestamp.txt")).unwrap();
    let targets_hash = exact_toolchain::digest(&t_bytes);
    let rogue_future_payload = format!(
        "exact-trust-v1:timestamp\ndomain exact.toolchain\nchannel stable\ntimestamp_seq 2\nissued_at {}\nexpires_at {}\ntargets_sequence 1\ntargets_sha256 {}",
        t0 + 10_000_000,
        t0 + 10_000_000 + 86_400,
        targets_hash,
    );
    let sig_kid = exact_trust::key_id(&ts1_pub);
    let sign_ts = |payload: &str| -> Vec<u8> {
        let sig = ts1.sign(payload.as_bytes());
        let sig_hex: String = sig.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        format!("{payload}\n---\nsig {sig_kid} {sig_hex}\n").into_bytes()
    };
    fs::write(
        fresh.join("trust/timestamp.txt"),
        sign_ts(&rogue_future_payload),
    )
    .unwrap();
    assert_eq!(
        trust_publish::origin_floor_state(&fresh_fd, &root_v1, 1, t0 + 30)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    let rogue_max_payload = format!(
        "exact-trust-v1:timestamp\ndomain exact.toolchain\nchannel stable\ntimestamp_seq {}\nissued_at {}\nexpires_at {}\ntargets_sequence 1\ntargets_sha256 {}",
        u64::MAX,
        t0 + 10,
        t0 + 10 + 86_400,
        targets_hash,
    );
    fs::write(
        fresh.join("trust/timestamp.txt"),
        sign_ts(&rogue_max_payload),
    )
    .unwrap();
    assert_eq!(
        trust_publish::origin_floor_state(&fresh_fd, &root_v1, 1, t0 + 30)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // Also test during open root rotation sharing the same timestamp key (`ts1`).
    fs::write(fresh.join("trust/timestamp.txt"), &saved_ts).unwrap();
    let root_v2_same_ts = trust_publish::rotate_root(
        &root_v1,
        t0 + 25,
        t0 + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r1],
        &[&r2],
        &[t1_pub],
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let trust_fd = directory(CWD, &fresh.join("trust")).unwrap();
    trust_publish::write_or_sync_root_at(&trust_fd, 2, &root_v2_same_ts, Some(&root_v1), t0 + 25)
        .unwrap();
    fs::write(
        fresh.join("trust/timestamp.txt"),
        sign_ts(&rogue_future_payload),
    )
    .unwrap();
    assert_eq!(
        trust_publish::origin_floor_state(&fresh_fd, &root_v2_same_ts, 1, t0 + 30)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // 3. Fresh-directory preparation MUST check `active_meta.version == root_version`
    // (passing version arg 1 alongside a self-signed root v2 bundle must fail closed).
    let bad_ver_origin = tmp.path().join("fresh-version-mismatch");
    fs::create_dir_all(&bad_ver_origin).unwrap();
    let bad_ver_fd = directory(CWD, &bad_ver_origin).unwrap();
    bad_ver_fd.lock().unwrap();
    let (v2_t, v2_ts) = trust_publish::sign_targets_and_timestamp(
        &root_v2_same_ts,
        &head1,
        1024,
        None,
        1,
        t0 + 25,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let v2_cp = mk_cp(&root_v2_same_ts, &v2_t, v2_ts.as_deref(), 0, 0, &t1);
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &bad_ver_fd,
            1,
            &root_v2_same_ts,
            &v2_t,
            v2_ts.as_deref(),
            &v2_cp,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert!(!bad_ver_origin.join("trust").exists());

    // 4. Pre-patch `.exact/trust-state.json` (non-zero `timestamp_seq_floor` with no
    // `timestamp_sha256` field) loads as `None`, preserves omission on save, verifies
    // steady-state `timestamp.txt` at seq 1 while adopting the pin, and refuses
    // subsequent equivocation at seq 1.
    let app = tmp.path().join("upgraded-app");
    fs::create_dir_all(app.join(".exact")).unwrap();
    let legacy_json = serde_json::json!({
        "domain": "exact.toolchain",
        "channel": "stable",
        "root_version": 1,
        "root_text": String::from_utf8(root_v1.clone()).unwrap(),
        "timestamp_seq_floor": 1,
        "targets_seq_floor": 1,
        "targets_sha256": exact_toolchain::digest(&t_bytes),
        "time_floor": t0 + 10,
    });
    fs::write(
        app.join(".exact/trust-state.json"),
        serde_json::to_vec_pretty(&legacy_json).unwrap(),
    )
    .unwrap();
    let app_fd = directory(CWD, &app).unwrap();
    let loaded = exact_toolchain::trust::load_state(&app_fd)
        .unwrap()
        .unwrap();
    assert_eq!(loaded.timestamp_seq_floor, 1);
    assert_eq!(loaded.timestamp_sha256, None);
    // Pre-patch state with non-zero floor fails closed to `None` (cannot prove pre-upgrade epoch).
    assert_eq!(loaded.timestamp_floor_keys, None);
    // Saving while `timestamp_sha256` is `None` must NOT write a zeroed hex digest.
    exact_toolchain::trust::save_state(&app, &loaded).unwrap();
    let resaved_text = fs::read_to_string(app.join(".exact/trust-state.json")).unwrap();
    assert!(!resaved_text.contains("timestamp_sha256"));
    // Steady-state re-verification adopts and persists the digest while keeping epoch fail-closed.
    let outcome = exact_toolchain::trust::verify_and_persist_update(
        &app,
        &loaded,
        Some(t0 + 20),
        &[],
        ts_bytes.as_deref(),
        &t_bytes,
    )
    .unwrap();
    assert_eq!(outcome.next_state.timestamp_floor_keys, None);
    assert_eq!(
        outcome.next_state.timestamp_sha256,
        Some(exact_trust::sha256_bytes(ts_bytes.as_deref().unwrap()))
    );
    let reloaded = exact_toolchain::trust::load_state(&app_fd)
        .unwrap()
        .unwrap();
    assert_eq!(
        reloaded.timestamp_sha256,
        outcome.next_state.timestamp_sha256
    );
    let (_, ts_alt) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        t0 + 15,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    assert_eq!(
        exact_toolchain::trust::verify_and_persist_update(
            &app,
            &reloaded,
            Some(t0 + 20),
            &[],
            ts_alt.as_deref(),
            &t_bytes,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );

    // 5. Fresh-directory `write_origin_trust_metadata_with_signer` MUST enforce
    // signer floor `root_version` and `(domain, channel)` even when `trust/` is absent
    // and `allow_behind_signer = true`.
    let missing_trust_origin = tmp.path().join("fresh-signer-root-floor");
    fs::create_dir_all(&missing_trust_origin).unwrap();
    let missing_fd = directory(CWD, &missing_trust_origin).unwrap();
    missing_fd.lock().unwrap();
    let signer_v2_floor = trust_publish::OriginCheckpoint {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        root_version: 2,
        root_sha256: exact_trust::sha256_bytes(&root_v2_same_ts),
        targets_seq: 1,
        targets_sha256: exact_trust::sha256_bytes(&t_bytes),
        timestamp_seq_floor: 1,
        timestamp_sha256: Some(exact_trust::sha256_bytes(ts_bytes.as_deref().unwrap())),
        time_floor: t0 + 10,
    };
    assert_eq!(
        trust_publish::write_origin_trust_metadata_with_signer(
            &missing_fd,
            1,
            &root_v1,
            &t_bytes,
            ts_bytes.as_deref(),
            &cp1,
            Some(&signer_v2_floor),
            true,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert!(!missing_trust_origin.join("trust").exists());

    let wrong_domain_floor = trust_publish::OriginCheckpoint {
        domain: "other.domain".into(),
        root_version: 1,
        ..signer_v2_floor.clone()
    };
    assert_eq!(
        trust_publish::write_origin_trust_metadata_with_signer(
            &missing_fd,
            1,
            &root_v1,
            &t_bytes,
            ts_bytes.as_deref(),
            &cp1,
            Some(&wrong_domain_floor),
            true,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert!(!missing_trust_origin.join("trust").exists());

    // 6. Checkpoint-only directory holding ONLY `.trust-active.2.txt` (no `root.*.txt`)
    // MUST NOT be treated as a fresh v1 origin and wiped.
    let cp_only = tmp.path().join("checkpoint-v2-only");
    fs::create_dir_all(cp_only.join("trust")).unwrap();
    fs::write(cp_only.join("trust/.trust-active.2.txt"), &v2_cp).unwrap();
    let cp_only_fd = directory(CWD, &cp_only).unwrap();
    cp_only_fd.lock().unwrap();
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &cp_only_fd,
            1,
            &root_v1,
            &t_bytes,
            ts_bytes.as_deref(),
            &cp1,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert!(cp_only.join("trust/.trust-active.2.txt").is_file());

    // 7. `write_or_sync_root_at` on a migrated Automated origin MUST refuse linking
    // `root.2.txt` when `timestamp.txt` is missing OR exceeds checkpoint bounds
    // (`timestamp_seq = u64::MAX` / future `issued_at`).
    let rot_guard = tmp.path().join("rot-ts-guard");
    fs::create_dir_all(&rot_guard).unwrap();
    let rot_guard_fd = directory(CWD, &rot_guard).unwrap();
    rot_guard_fd.lock().unwrap();
    trust_publish::write_origin_trust_metadata_at(
        &rot_guard_fd,
        1,
        &root_v1,
        &t_bytes,
        ts_bytes.as_deref(),
        &cp1,
    )
    .unwrap();
    let rot_trust_fd = directory(CWD, &rot_guard.join("trust")).unwrap();
    // Missing `timestamp.txt` -> refused.
    fs::remove_file(rot_guard.join("trust/timestamp.txt")).unwrap();
    assert_eq!(
        trust_publish::write_or_sync_root_at(
            &rot_trust_fd,
            2,
            &root_v2_same_ts,
            Some(&root_v1),
            t0 + 25,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert!(!rot_guard.join("trust/root.2.txt").exists());
    // Rogue online-key `u64::MAX` timestamp -> refused.
    fs::write(
        rot_guard.join("trust/timestamp.txt"),
        sign_ts(&rogue_max_payload),
    )
    .unwrap();
    assert_eq!(
        trust_publish::write_or_sync_root_at(
            &rot_trust_fd,
            2,
            &root_v2_same_ts,
            Some(&root_v1),
            t0 + 25,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert!(!rot_guard.join("trust/root.2.txt").exists());
    // Restoring valid checkpoint-bound `timestamp.txt` succeeds cleanly.
    fs::write(rot_guard.join("trust/timestamp.txt"), &saved_ts).unwrap();
    trust_publish::write_or_sync_root_at(
        &rot_trust_fd,
        2,
        &root_v2_same_ts,
        Some(&root_v1),
        t0 + 25,
    )
    .unwrap();
    assert!(rot_guard.join("trust/root.2.txt").is_file());

    // 8. Idempotent `write_or_sync_root_at_with_options(..., require_migrated=true)`
    // MUST still enforce predecessor migration even when `root.2.txt` already exists
    // (e.g. copied from a staging directory into an Automated origin missing `timestamp.txt`).
    fs::remove_file(rot_guard.join("trust/timestamp.txt")).unwrap();
    assert_eq!(
        trust_publish::write_or_sync_root_at_with_options(
            &rot_trust_fd,
            2,
            &root_v2_same_ts,
            Some(&root_v1),
            t0 + 25,
            true,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    fs::write(rot_guard.join("trust/timestamp.txt"), &saved_ts).unwrap();
    trust_publish::write_or_sync_root_at_with_options(
        &rot_trust_fd,
        2,
        &root_v2_same_ts,
        Some(&root_v1),
        t0 + 25,
        true,
    )
    .unwrap();

    // 9. Active-root rogue `timestamp.txt` at `timestamp_seq < cp.timestamp_seq_floor`
    // with `targets_sequence = u64::MAX` (unbound to live `targets.txt` / snapshots)
    // MUST be refused rather than poisoning `check_metadata_monotonicity`.
    let rogue_origin = tmp.path().join("rogue-low-seq-ts");
    fs::create_dir_all(&rogue_origin).unwrap();
    let rogue_fd = directory(CWD, &rogue_origin).unwrap();
    rogue_fd.lock().unwrap();
    let head2 = sample_head(2, t0 + 30);
    let (t2_bytes, ts2_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head2,
        1024,
        None,
        2,
        t0 + 30,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp2 = trust_publish::sign_origin_checkpoint(
        &root_v1,
        &t2_bytes,
        ts2_bytes.as_deref(),
        2,
        t0 + 30,
        &[&t1],
    )
    .unwrap();
    trust_publish::write_origin_trust_metadata_at(
        &rogue_fd,
        1,
        &root_v1,
        &t2_bytes,
        ts2_bytes.as_deref(),
        &cp2,
    )
    .unwrap();
    let rogue_unbound_payload = format!(
        "exact-trust-v1:timestamp\ndomain exact.toolchain\nchannel stable\ntimestamp_seq 1\nissued_at {}\nexpires_at {}\ntargets_sequence {}\ntargets_sha256 {}",
        t0 + 25,
        t0 + 3600,
        u64::MAX,
        "aa".repeat(32)
    );
    fs::write(
        rogue_origin.join("trust/timestamp.txt"),
        sign_ts(&rogue_unbound_payload),
    )
    .unwrap();
    assert_eq!(
        trust_publish::origin_floor_state(&rogue_fd, &root_v1, 3, t0 + 40)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    // Restore valid `timestamp.txt`, then plant oversized `.trust-exposed-ts-*` -> refused.
    fs::write(
        rogue_origin.join("trust/timestamp.txt"),
        ts2_bytes.as_deref().unwrap(),
    )
    .unwrap();
    let oversized_marker = rogue_origin.join("trust/.trust-exposed-ts-oversized");
    fs::write(
        &oversized_marker,
        vec![b'x'; exact_trust::TIMESTAMP_LIMIT + 1],
    )
    .unwrap();
    let head3 = sample_head(3, t0 + 45);
    let (t3_bytes, ts3_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head3,
        1024,
        None,
        3,
        t0 + 45,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp3 = trust_publish::sign_origin_checkpoint(
        &root_v1,
        &t3_bytes,
        ts3_bytes.as_deref(),
        3,
        t0 + 45,
        &[&t1],
    )
    .unwrap();
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &rogue_fd,
            1,
            &root_v1,
            &t3_bytes,
            ts3_bytes.as_deref(),
            &cp3,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    fs::remove_file(&oversized_marker).unwrap();

    // 10. First-publication crash after staging `.trust-stage-*` and before writing
    // `.trust-active.1.txt` MUST recover via bridged repair when an authoritative
    // signer floor is supplied, while still refusing unauthenticated stages.
    let stage_crash = tmp.path().join("first-pub-stage-crash");
    fs::create_dir_all(stage_crash.join("trust")).unwrap();
    fs::write(
        stage_crash.join("trust/.trust-stage-interrupted"),
        b"staged",
    )
    .unwrap();
    let sc_fd = directory(CWD, &stage_crash).unwrap();
    sc_fd.lock().unwrap();
    // Without signer floor -> refused.
    assert_eq!(
        trust_publish::write_origin_trust_metadata_with_signer(
            &sc_fd,
            1,
            &root_v1,
            &t_bytes,
            ts_bytes.as_deref(),
            &cp1,
            None,
            false,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    // With authoritative signer floor (`allow_behind_signer = true`) -> recovers & cleans stage.
    let sf_cp1 = trust_publish::OriginCheckpoint {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        root_version: 1,
        root_sha256: exact_trust::sha256_bytes(&root_v1),
        targets_seq: 1,
        targets_sha256: exact_trust::sha256_bytes(&t_bytes),
        timestamp_seq_floor: 1,
        timestamp_sha256: Some(exact_trust::sha256_bytes(ts_bytes.as_deref().unwrap())),
        time_floor: t0 + 10,
    };
    trust_publish::write_origin_trust_metadata_with_signer(
        &sc_fd,
        1,
        &root_v1,
        &t_bytes,
        ts_bytes.as_deref(),
        &cp1,
        Some(&sf_cp1),
        true,
    )
    .unwrap();
    assert!(!stage_crash.join("trust/.trust-stage-interrupted").exists());
    assert!(stage_crash.join("trust/.trust-active.1.txt").is_file());

    // 11. Epoch-history overflow (`timestamp_floor_keys: None` with `timestamp_seq_floor > 0`)
    // MUST survive `trust::save_state` / `load_state` as fail-closed `None` rather than
    // being reconstructed from `current_root`.
    let app_dir = tmp.path().join("overflow-state-app");
    fs::create_dir_all(&app_dir).unwrap();
    let app_dir_fd = directory(CWD, &app_dir).unwrap();
    let overflow_state = exact_trust::TrustState {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        root_version: 1,
        root_bytes: root_v1.clone(),
        timestamp_seq_floor: 99,
        timestamp_sha256: Some([0x11; 32]),
        timestamp_floor_keys: None,
        targets_seq_floor: 1,
        targets_sha256: [0x22; 32],
        time_floor: t0 + 20,
    };
    exact_toolchain::trust::save_state(&app_dir, &overflow_state).unwrap();
    let reloaded = exact_toolchain::trust::load_state(&app_dir_fd)
        .unwrap()
        .expect("saved state must reload");
    assert_eq!(reloaded.timestamp_floor_keys, None);
    assert_eq!(reloaded.timestamp_seq_floor, 99);
    // Rotating to a disjoint timestamp key MUST NOT reset the overflowed epoch floor.
    let (_ts_disjoint, ts_disjoint_pub) = make_key();
    let root_v2_disjoint = trust_publish::rotate_root(
        &root_v1,
        t0 + 30,
        t0 + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r1],
        &[&r2],
        &[t1_pub],
        &[ts_disjoint_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let vr = exact_trust::verify_root_chain(
        &reloaded,
        Some(t0 + 35),
        &[root_v2_disjoint.as_slice()],
        &exact_trust::RingEd25519Verifier,
        exact_trust::VerifierPolicy::default(),
    )
    .unwrap();
    assert_eq!(vr.next_state.timestamp_seq_floor, 99);
    assert_eq!(vr.next_state.timestamp_sha256, Some([0x11; 32]));
    assert_eq!(vr.next_state.timestamp_floor_keys, None);

    // 12. Predecessor-signed `timestamp.txt` bound to a predecessor-signed snapshot
    // whose `targets_sequence` exceeds `prev_cp.targets_seq` MUST be refused during
    // root rotation (preventing revoked predecessor keys from poisoning floors).
    let pred_rot = tmp.path().join("pred-ts-targets-bound");
    fs::create_dir_all(&pred_rot).unwrap();
    let pred_fd = directory(CWD, &pred_rot).unwrap();
    pred_fd.lock().unwrap();
    trust_publish::write_origin_trust_metadata_at(
        &pred_fd,
        1,
        &root_v1,
        &t2_bytes,
        ts2_bytes.as_deref(),
        &cp2,
    )
    .unwrap();
    let pred_trust_fd = directory(CWD, &pred_rot.join("trust")).unwrap();
    trust_publish::write_or_sync_root_at(
        &pred_trust_fd,
        2,
        &root_v2_disjoint,
        Some(&root_v1),
        t0 + 35,
    )
    .unwrap();
    // Plant predecessor-signed snapshot at targets seq 100 (> prev_cp.targets_seq=2)
    // and predecessor-signed timestamp at seq 1 (< prev_cp.timestamp_seq_floor=2) binding it.
    let head100 = sample_head(100, t0 + 25);
    let (v1_t100, v1_ts100_seq1) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head100,
        1024,
        None,
        1,
        t0 + 25,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    fs::write(pred_rot.join("trust/.trust-ts-targets.1.txt"), &v1_t100).unwrap();
    fs::write(
        pred_rot.join("trust/timestamp.txt"),
        v1_ts100_seq1.as_deref().unwrap(),
    )
    .unwrap();
    assert_eq!(
        trust_publish::origin_floor_state(&pred_fd, &root_v2_disjoint, 3, t0 + 40)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // 13. Plain `require_origin_trust_matches_target` on an Automated origin MUST also
    // refuse an oversized `.trust-exposed-ts-*` marker.
    let plain_auto = tmp.path().join("plain-repair-oversized-exposed");
    fs::create_dir_all(&plain_auto).unwrap();
    let plain_fd = directory(CWD, &plain_auto).unwrap();
    plain_fd.lock().unwrap();
    trust_publish::write_origin_trust_metadata_at(
        &plain_fd,
        1,
        &root_v1,
        &t2_bytes,
        ts2_bytes.as_deref(),
        &cp2,
    )
    .unwrap();
    trust_publish::require_origin_trust_matches_target(&plain_fd, &head2).unwrap();
    fs::write(
        plain_auto.join("trust/.trust-exposed-ts-huge"),
        vec![b'z'; exact_trust::TIMESTAMP_LIMIT + 1],
    )
    .unwrap();
    assert_eq!(
        trust_publish::require_origin_trust_matches_target(&plain_fd, &head2)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // 14. Recovery after wiping `trust/` MUST refuse an equivocating self-signed
    // `root.1.txt` (different root key, same targets/timestamp roles) against the
    // signer floor's pinned `root_sha256`.
    let (r_alt, _) = make_key();
    let root_v1_equiv = trust_publish::init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        t0,
        t0 + 365 * 86_400,
        &[&r_alt],
        &[t1_pub],
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let cp1_equiv = mk_cp(
        &root_v1_equiv,
        &t_bytes,
        ts_bytes.as_deref(),
        1,
        t0 + 10,
        &t1,
    );
    let equiv_origin = tmp.path().join("equiv-root-recovery");
    fs::create_dir_all(&equiv_origin).unwrap();
    let equiv_fd = directory(CWD, &equiv_origin).unwrap();
    equiv_fd.lock().unwrap();
    assert_eq!(
        trust_publish::write_origin_trust_metadata_with_signer(
            &equiv_fd,
            1,
            &root_v1_equiv,
            &t_bytes,
            ts_bytes.as_deref(),
            &cp1_equiv,
            Some(&sf_cp1),
            true,
        )
        .unwrap_err()
        .code,
        "toolchain.immutable-conflict"
    );
    assert!(!equiv_origin.join("trust").exists());

    // 15. A targets-signed candidate checkpoint with `time_floor = 0` (< candidate
    // `issued_at`) MUST be refused before installation on a fresh origin.
    let bad_tf_cp = trust_publish::OriginCheckpoint {
        time_floor: 0,
        ..sf_cp1.clone()
    };
    let bad_tf_payload =
        trust_publish::format_checkpoint_payload("exact-trust-v1-origin:active", &bad_tf_cp);
    let bad_tf_sig = t1.sign(bad_tf_payload.as_bytes());
    let bad_tf_env = format!(
        "{bad_tf_payload}\n---\nsig {} {}\n",
        exact_toolchain::release::signature_hex(&t1_pub),
        exact_toolchain::release::signature_hex(bad_tf_sig.as_ref()),
    )
    .into_bytes();
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &equiv_fd,
            1,
            &root_v1,
            &t_bytes,
            ts_bytes.as_deref(),
            &bad_tf_env,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert!(!equiv_origin.join("trust").exists());

    // 16. Recovery with signer pinned to A1 MUST refuse adopting an unrelated
    // attacker-signed chain B1 -> B2 (even when B2 carries legitimate targets/
    // timestamp keys and B1 has a valid B1-targets-signed checkpoint).
    let (atk_r, _) = make_key();
    let (atk_t, atk_t_pub) = make_key();
    let (atk_ts, atk_ts_pub) = make_key();
    let root_b1 = trust_publish::init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        t0,
        t0 + 365 * 86_400,
        &[&atk_r],
        &[atk_t_pub],
        &[atk_ts_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let root_b2 = trust_publish::rotate_root(
        &root_b1,
        t0 + 25,
        t0 + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&atk_r],
        &[&atk_r],
        &[t1_pub],
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let (b1_t, b1_ts) = trust_publish::sign_targets_and_timestamp(
        &root_b1,
        &head1,
        1024,
        None,
        1,
        t0 + 10,
        &[&atk_t],
        &[&atk_ts],
    )
    .unwrap();
    let b1_cp = mk_cp(&root_b1, &b1_t, b1_ts.as_deref(), 1, t0 + 10, &atk_t);
    let b_origin = tmp.path().join("unrelated-b1-b2-chain");
    fs::create_dir_all(&b_origin).unwrap();
    let b_fd = directory(CWD, &b_origin).unwrap();
    b_fd.lock().unwrap();
    trust_publish::write_origin_trust_metadata_at(
        &b_fd,
        1,
        &root_b1,
        &b1_t,
        b1_ts.as_deref(),
        &b1_cp,
    )
    .unwrap();
    let b_trust_fd = directory(CWD, &b_origin.join("trust")).unwrap();
    trust_publish::write_or_sync_root_at(&b_trust_fd, 2, &root_b2, Some(&root_b1), t0 + 25)
        .unwrap();
    let (b2_t, b2_ts) = trust_publish::sign_targets_and_timestamp(
        &root_b2,
        &head2,
        1024,
        None,
        2,
        t0 + 30,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let b2_cp = mk_cp(&root_b2, &b2_t, b2_ts.as_deref(), 2, t0 + 30, &t1);
    assert_eq!(
        trust_publish::write_origin_trust_metadata_with_signer(
            &b_fd,
            2,
            &root_b2,
            &b2_t,
            b2_ts.as_deref(),
            &b2_cp,
            Some(&sf_cp1),
            true,
        )
        .unwrap_err()
        .code,
        "toolchain.immutable-conflict"
    );
}
