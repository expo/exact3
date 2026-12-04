use super::*;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};

#[test]
fn repair_bridge_in_later_second_advances_timestamp_seq_without_equivocation() {
    let tmp = tempfile::tempdir().unwrap();
    let origin = tmp.path().join("origin");
    fs::create_dir_all(&origin).unwrap();
    let keys_dir = tmp.path().join("keys");
    fs::create_dir_all(&keys_dir).unwrap();
    let rng = SystemRandom::new();
    let gen = |name: &str| {
        let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let path = keys_dir.join(name);
        fs::write(&path, doc.as_ref()).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap();
        let pub32: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
        (path, kp, pub32)
    };
    let (_rp, r1, _rpub) = gen("root.der");
    let (tp, _t1, tpub) = gen("targets.der");
    let (tsp, _ts1, tspub) = gen("timestamp.der");
    let now = 1_800_000_000u64;
    let root_bytes = trust_publish::init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        now,
        now + 365 * 86_400,
        &[&r1],
        &[tpub],
        &[tspub],
        1,
        1,
        1,
    )
    .unwrap();
    let root_path = keys_dir.join("root.1.txt");
    fs::write(&root_path, &root_bytes).unwrap();
    let head = ReleaseTarget {
        sequence: 1,
        issued_at: now,
        target: "aarch64-apple-darwin".into(),
        commit: "a".repeat(40),
        record_sha256: "b".repeat(64),
        core_sha256: "c".repeat(64),
    };
    let bridge = TrustSignArgs {
        root_path: &root_path,
        targets_key_path: &tp,
        timestamp_key_path: &tsp,
    };
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();
    prepare_trust(&origin_fd, &head, 1024, now, &bridge, None, false)
        .unwrap()
        .0
        .install(&origin_fd)
        .unwrap();
    let ts1 = fs::read(origin.join("trust/timestamp.txt")).unwrap();
    let (_, ts1_meta) = exact_trust::parse_timestamp(&ts1).unwrap();
    assert_eq!(ts1_meta.timestamp_seq, 1);

    // Simulate --repair-head running 60s later after an interrupted publish.
    prepare_trust(&origin_fd, &head, 1024, now + 60, &bridge, None, false)
        .unwrap()
        .0
        .install(&origin_fd)
        .unwrap();
    let ts2 = fs::read(origin.join("trust/timestamp.txt")).unwrap();
    let (_, ts2_meta) = exact_trust::parse_timestamp(&ts2).unwrap();
    assert_eq!(ts2_meta.timestamp_seq, 2);
    assert_eq!(ts2_meta.issued_at, now + 60);
    assert_eq!(ts2_meta.targets_sequence, 1);
    assert_eq!(
        ts2_meta.targets_sha256, ts1_meta.targets_sha256,
        "later-second repair must preserve identical targets_sha256"
    );

    // Backward wall-clock jump (now < target.issued_at) must not lock out publish/repair.
    let head_future = ReleaseTarget {
        sequence: 2,
        issued_at: now + 5_000,
        ..head.clone()
    };
    prepare_trust(
        &origin_fd,
        &head_future,
        1024,
        now - 10_000,
        &bridge,
        None,
        false,
    )
    .unwrap()
    .0
    .install(&origin_fd)
    .unwrap();
    let ts3 = fs::read(origin.join("trust/timestamp.txt")).unwrap();
    let (_, ts3_meta) = exact_trust::parse_timestamp(&ts3).unwrap();
    assert_eq!(ts3_meta.timestamp_seq, 3);
    assert_eq!(ts3_meta.issued_at, head_future.issued_at);
    assert_eq!(ts3_meta.targets_sequence, 2);

    // Verify require_origin_trust_matches_target detects stale/ahead targets.
    trust_publish::require_origin_trust_matches_target(&origin_fd, &head_future).unwrap();
    let head_ahead = ReleaseTarget {
        sequence: 3,
        issued_at: now + 6_000,
        ..head_future.clone()
    };
    assert_eq!(
        trust_publish::require_origin_trust_matches_target(&origin_fd, &head_ahead)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    // Once origin holds trust metadata, origin_has_trust_metadata detects it.
    assert!(trust_publish::origin_has_trust_metadata(&origin_fd).unwrap());

    // Crash between `PreparedOriginTrust::prepare` and ledger append leaves only
    // unexposed `.trust-stage-*` files: both repairing ledger N and retrying
    // N+1 with a different `issued_at` must succeed and clean up the abandoned stage.
    let targets_k = load_ed25519_key(&tp).unwrap();
    let ts_k = load_ed25519_key(&tsp).unwrap();
    let head_n_plus_1_a = ReleaseTarget {
        sequence: 3,
        issued_at: head_future.issued_at + 200,
        ..head_future.clone()
    };
    let (_, abandoned_ts) = trust_publish::sign_targets_and_timestamp(
        &root_bytes,
        &head_n_plus_1_a,
        1024,
        None,
        6,
        head_n_plus_1_a.issued_at,
        &[&targets_k],
        &[&ts_k],
    )
    .unwrap();
    fs::write(
        origin.join("trust/.trust-stage-pre-ledger-crash"),
        abandoned_ts.as_deref().unwrap(),
    )
    .unwrap();
    prepare_trust(
        &origin_fd,
        &head_future,
        1024,
        head_future.issued_at + 210,
        &bridge,
        None,
        false,
    )
    .unwrap()
    .0
    .install(&origin_fd)
    .unwrap();
    assert!(!origin.join("trust/.trust-stage-pre-ledger-crash").exists());
    fs::write(
        origin.join("trust/.trust-stage-pre-ledger-crash-2"),
        abandoned_ts.as_deref().unwrap(),
    )
    .unwrap();
    let head_n_plus_1_b = ReleaseTarget {
        sequence: 3,
        issued_at: head_future.issued_at + 250,
        ..head_future.clone()
    };
    let (prepared_n_plus_1, _, _, _) = prepare_trust(
        &origin_fd,
        &head_n_plus_1_b,
        1024,
        head_future.issued_at + 250,
        &bridge,
        None,
        false,
    )
    .unwrap();
    drop(prepared_n_plus_1);
    fs::remove_file(origin.join("trust/.trust-stage-pre-ledger-crash-2")).unwrap();

    // Crash-surviving exposed timestamp marker (`.trust-exposed-ts-*`, seq 6) must
    // refuse direct installation of seq 5, and an equal-seq differing-digest
    // `.trust-exposed-ts-*` at the current floor must refuse with immutable-conflict.
    let (t_seq2, ts_seq6) = trust_publish::sign_targets_and_timestamp(
        &root_bytes,
        &head_future,
        1024,
        None,
        6,
        head_future.issued_at + 260,
        &[&targets_k],
        &[&ts_k],
    )
    .unwrap();
    fs::write(
        origin.join("trust/.trust-exposed-ts-retained-floor"),
        ts_seq6.as_deref().unwrap(),
    )
    .unwrap();
    let (_, ts_seq5) = trust_publish::sign_targets_and_timestamp(
        &root_bytes,
        &head_future,
        1024,
        None,
        5,
        head_future.issued_at + 240,
        &[&targets_k],
        &[&ts_k],
    )
    .unwrap();
    let cp_seq5 = trust_publish::sign_origin_checkpoint(
        &root_bytes,
        &t_seq2,
        ts_seq5.as_deref(),
        0,
        0,
        &[&targets_k],
    )
    .unwrap();
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd,
            1,
            &root_bytes,
            &t_seq2,
            ts_seq5.as_deref(),
            &cp_seq5,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    fs::remove_file(origin.join("trust/.trust-exposed-ts-retained-floor")).unwrap();

    // Active-key-signed `.trust-exposed-ts-*` equivocating at current live timestamp seq (4)
    // with a different timestamp digest must be refused with `toolchain.immutable-conflict`.
    let (_, ts_seq4_alt) = trust_publish::sign_targets_and_timestamp(
        &root_bytes,
        &head_future,
        1024,
        None,
        4,
        head_future.issued_at + 215,
        &[&targets_k],
        &[&ts_k],
    )
    .unwrap();
    fs::write(
        origin.join("trust/.trust-exposed-ts-equivocate"),
        ts_seq4_alt.as_deref().unwrap(),
    )
    .unwrap();
    assert_eq!(
        trust_publish::origin_floor_state(
            &origin_fd,
            &root_bytes,
            head_future.sequence,
            head_future.issued_at + 220,
        )
        .unwrap_err()
        .code,
        "toolchain.immutable-conflict"
    );
    fs::remove_file(origin.join("trust/.trust-exposed-ts-equivocate")).unwrap();

    // Backward clock jump when publishing an OLDER target under a NEWER root:
    // persisted timestamp time floor must be recovered BEFORE root verification.
    let older_head = ReleaseTarget {
        sequence: 1,
        issued_at: now - 3_600,
        ..head.clone()
    };
    let legacy_origin = tmp.path().join("legacy-origin");
    fs::create_dir_all(&legacy_origin).unwrap();
    let legacy_fd = directory(CWD, &legacy_origin).unwrap();
    legacy_fd.lock().unwrap();
    prepare_trust(
        &legacy_fd,
        &older_head,
        1024,
        now + 10,
        &bridge,
        None,
        false,
    )
    .unwrap()
    .0
    .install(&legacy_fd)
    .unwrap();
    prepare_trust(
        &legacy_fd,
        &older_head,
        1024,
        now - 2_000,
        &bridge,
        None,
        false,
    )
    .unwrap()
    .0
    .install(&legacy_fd)
    .unwrap();

    // Idempotent retry on a corrupted/unrelated chain (A1 + B2) in write_or_sync_root_at
    // must refuse rather than returning early on byte match.
    let (_rp2, r_other, _rpub2) = gen("other-root.der");
    let root_b1 = trust_publish::init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        now,
        now + 365 * 86_400,
        &[&r_other],
        &[tpub],
        &[tspub],
        1,
        1,
        1,
    )
    .unwrap();
    let (_rp3, r_other2, _rpub3) = gen("other-root2.der");
    let root_b2 = trust_publish::rotate_root(
        &root_b1,
        now + 10,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r_other],
        &[&r_other2],
        &[tpub],
        &[tspub],
        1,
        1,
        1,
    )
    .unwrap();
    let split_dir = tmp.path().join("split-chain");
    fs::create_dir_all(&split_dir).unwrap();
    fs::write(split_dir.join("root.1.txt"), &root_bytes).unwrap();
    fs::write(split_dir.join("root.2.txt"), &root_b2).unwrap();
    let split_fd = directory(CWD, &split_dir).unwrap();
    assert_eq!(
        trust_publish::write_or_sync_root_at(&split_fd, 2, &root_b2, Some(&root_b1), now + 10)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // Unverified / forged `.trust-exposed-ts-*` timestamp with u64::MAX seq and far-future
    // issued_at must NOT poison `next_timestamp_floor` or `PreparedOriginTrust::prepare`.
    let forged_stage = format!(
        "exact-trust-v1:timestamp\ndomain exact.toolchain\nchannel stable\ntimestamp_seq {}\nissued_at {}\nexpires_at {}\ntargets_sequence 2\ntargets_sha256 {}\n---\nsig {} {}\n",
        u64::MAX,
        now + 9_999_999,
        now + 10_086_399,
        "0".repeat(64),
        "1".repeat(64),
        "2".repeat(128),
    );
    fs::write(origin.join("trust/.trust-exposed-ts-forged"), &forged_stage).unwrap();
    let (safe_seq, safe_now) = trust_publish::next_timestamp_floor(
        &origin_fd,
        &root_bytes,
        head_future.sequence,
        head_future.issued_at + 300,
    )
    .unwrap();
    assert!(safe_seq < 100, "forged stage must not poison timestamp_seq");
    assert_eq!(safe_now, head_future.issued_at + 300);
    fs::remove_file(origin.join("trust/.trust-exposed-ts-forged")).unwrap();

    // SignedHead origin with leftover Automated `timestamp.txt` must be refused by
    // `require_origin_trust_matches_target` rather than treated as aligned.
    let sh_root = trust_publish::init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::SignedHead {
            max_age_secs: 30 * 86_400,
        },
        30 * 86_400,
        now,
        now + 365 * 86_400,
        &[&r1],
        &[tpub],
        &[tspub],
        1,
        1,
        1,
    )
    .unwrap();
    let (sh_targets, sh_ts) = trust_publish::sign_targets_and_timestamp(
        &sh_root,
        &head,
        1024,
        None,
        1,
        now + 10,
        &[&targets_k],
        &[&ts_k],
    )
    .unwrap();
    assert!(sh_ts.is_none());
    let sh_origin = tmp.path().join("signed-head-leftover");
    fs::create_dir_all(&sh_origin).unwrap();
    let sh_fd = directory(CWD, &sh_origin).unwrap();
    sh_fd.lock().unwrap();
    let sh_cp =
        trust_publish::sign_origin_checkpoint(&sh_root, &sh_targets, None, 0, 0, &[&targets_k])
            .unwrap();
    trust_publish::write_origin_trust_metadata_at(&sh_fd, 1, &sh_root, &sh_targets, None, &sh_cp)
        .unwrap();
    trust_publish::require_origin_trust_matches_target(&sh_fd, &head).unwrap();
    fs::write(sh_origin.join("trust/timestamp.txt"), &forged_stage).unwrap();
    assert_eq!(
        trust_publish::require_origin_trust_matches_target(&sh_fd, &head)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // Lone higher root (root.2.txt without root.1.txt) must be refused by
    // `write_or_sync_root_at` both on fresh install and on idempotent retry.
    let lone_dir = tmp.path().join("lone-root-dir");
    fs::create_dir_all(&lone_dir).unwrap();
    let lone_fd = directory(CWD, &lone_dir).unwrap();
    assert_eq!(
        trust_publish::write_or_sync_root_at(&lone_fd, 2, &root_b2, Some(&root_b1), now + 10)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    assert!(!lone_dir.join("root.2.txt").exists());
    fs::write(lone_dir.join("root.2.txt"), &root_b2).unwrap();
    assert_eq!(
        trust_publish::write_or_sync_root_at(&lone_fd, 2, &root_b2, Some(&root_b1), now + 10)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // After rotating to root v2 with a fresh timestamp key (retiring v1's key),
    // an exposure marker signed ONLY by v1's retired timestamp key with
    // `timestamp_seq = u64::MAX` must NOT advance or poison `next_timestamp_floor`.
    let (_rp_new, r2_new, _rpub_new) = gen("root2-new.der");
    let (_tp_new, t2_new, tpub_new) = gen("targets2-new.der");
    let (_tsp_new, ts2_new, tspub_new) = gen("ts2-new.der");
    let root_v2 = trust_publish::rotate_root(
        &root_bytes,
        head_future.issued_at + 310,
        head_future.issued_at + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r1],
        &[&r2_new],
        &[tpub_new],
        &[tspub_new],
        1,
        1,
        1,
    )
    .unwrap();
    let (_, retired_max_ts) = trust_publish::sign_targets_and_timestamp(
        &root_bytes,
        &head_future,
        1024,
        None,
        u64::MAX,
        head_future.issued_at + 300,
        &[&targets_k],
        &[&ts_k],
    )
    .unwrap();
    fs::write(
        origin.join("trust/.trust-exposed-ts-retired-key"),
        retired_max_ts.as_deref().unwrap(),
    )
    .unwrap();
    let (v2_seq, _v2_now) = trust_publish::next_timestamp_floor(
        &origin_fd,
        &root_v2,
        head_future.sequence,
        head_future.issued_at + 310,
    )
    .unwrap();
    assert!(
        v2_seq < 100,
        "retired root v1 timestamp key must not poison root v2 floor (got {v2_seq})"
    );
    let (v2_t, v2_ts) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &ReleaseTarget {
            sequence: 3,
            issued_at: head_future.issued_at + 310,
            ..head_future.clone()
        },
        1024,
        None,
        v2_seq.max(3),
        head_future.issued_at + 310,
        &[&t2_new],
        &[&ts2_new],
    )
    .unwrap();
    let v2_cp =
        trust_publish::sign_origin_checkpoint(&root_v2, &v2_t, v2_ts.as_deref(), 0, 0, &[&t2_new])
            .unwrap();
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        2,
        &root_v2,
        &v2_t,
        v2_ts.as_deref(),
        &v2_cp,
    )
    .unwrap();

    // Once root v2 has migrated, replaying BOTH v1 `targets.txt` AND a revoked
    // v1-signed `timestamp.txt` (via either atomic rename OR in-place truncation)
    // must leave the independent-inode `.trust-active.2.txt` checkpoint intact
    // and refuse in BOTH `next_timestamp_floor` and `write_origin_trust_metadata_at`.
    let (v1_targets_saved, _) = trust_publish::sign_targets_and_timestamp(
        &root_bytes,
        &head_future,
        1024,
        None,
        10,
        head_future.issued_at + 300,
        &[&targets_k],
        &[&ts_k],
    )
    .unwrap();
    let (_, retired_bound_ts) = trust_publish::sign_targets_and_timestamp(
        &root_bytes,
        &head_future,
        1024,
        None,
        u64::MAX - 1,
        head_future.issued_at + 320,
        &[&targets_k],
        &[&ts_k],
    )
    .unwrap();
    fs::write(origin.join("trust/targets.txt"), &v1_targets_saved).unwrap();
    fs::write(
        origin.join("trust/timestamp.txt"),
        retired_bound_ts.as_deref().unwrap(),
    )
    .unwrap();
    assert_eq!(
        fs::read(origin.join("trust/.trust-active.2.txt")).unwrap(),
        v2_cp,
        "in-place overwrite of timestamp.txt must leave independent `.trust-active.2.txt` intact"
    );
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v2, 3, head_future.issued_at + 320,)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd,
            2,
            &root_v2,
            &v2_t,
            v2_ts.as_deref(),
            &v2_cp,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
}

#[test]
fn signer_trust_ledger_blocks_same_root_checkpoint_replay_and_cross_root_predecessor_restore() {
    let tmp = tempfile::tempdir().unwrap();
    let origin = tmp.path().join("origin");
    fs::create_dir_all(&origin).unwrap();
    let signer_dir = tmp.path().join("signer");
    fs::create_dir_all(&signer_dir).unwrap();
    let rng = SystemRandom::new();
    let gen = |name: &str| {
        let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let path = signer_dir.join(name);
        fs::write(&path, doc.as_ref()).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap();
        let pub32: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
        (path, kp, pub32)
    };
    let (_sp, signer_kp, signer_pub) = gen("signer.der");
    let (_r1p, r1, _) = gen("root1.der");
    let (_r2p, r2, _) = gen("root2.der");
    let (t1p, t1, t1_pub) = gen("t1.der");
    let (t2p, t2, t2_pub) = gen("t2.der");
    let (ts1p, ts1, ts1_pub) = gen("ts1.der");
    let (ts2p, _ts2, ts2_pub) = gen("ts2.der");
    let now = 1_800_000_000u64;

    let root_v1 = trust_publish::init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        now,
        now + 365 * 86_400,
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
        now + 100,
        now + 365 * 86_400,
        FreshnessPolicy::SignedHead {
            max_age_secs: 30 * 86_400,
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
    let root_v1_path = signer_dir.join("root.1.txt");
    let root_v2_path = signer_dir.join("root.2.txt");
    fs::write(&root_v1_path, &root_v1).unwrap();
    fs::write(&root_v2_path, &root_v2).unwrap();

    let signer_fd = File::open(&signer_dir).unwrap();
    let trust_path = signer_dir.join("signer.der.trust");
    let mut trust_ledger =
        TrustLedger::load(&signer_fd, Path::new("signer.der.trust"), &signer_pub).unwrap();
    assert!(trust_ledger.floor().is_none());

    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();
    let head1 = ReleaseTarget {
        sequence: 1,
        issued_at: now + 10,
        target: "aarch64-apple-darwin".into(),
        commit: "a".repeat(40),
        record_sha256: "b".repeat(64),
        core_sha256: "c".repeat(64),
    };
    // Publish v1 at timestamp seq 50, then refresh to seq 100, updating signer `<key>.trust`.
    let (v1_t, v1_ts50) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        50,
        now + 20,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let v1_cp50 =
        trust_publish::sign_origin_checkpoint(&root_v1, &v1_t, v1_ts50.as_deref(), 0, 0, &[&t1])
            .unwrap();
    let prep50 = trust_publish::PreparedOriginTrust::prepare_with_signer(
        &origin_fd,
        1,
        root_v1.clone(),
        &v1_t,
        v1_ts50.as_deref(),
        &v1_cp50,
        trust_ledger.floor(),
        false,
    )
    .unwrap();
    trust_ledger
        .commit(
            &trust_path,
            &signer_fd,
            &signer_kp,
            &signer_pub,
            prep50.checkpoint(),
        )
        .unwrap();
    prep50.install(&origin_fd).unwrap();

    let (_, v1_ts100) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        100,
        now + 40,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let v1_cp100 = trust_publish::sign_origin_checkpoint(
        &root_v1,
        &v1_t,
        v1_ts100.as_deref(),
        50,
        now + 20,
        &[&t1],
    )
    .unwrap();
    let prep100 = trust_publish::PreparedOriginTrust::prepare_with_signer(
        &origin_fd,
        1,
        root_v1.clone(),
        &v1_t,
        v1_ts100.as_deref(),
        &v1_cp100,
        trust_ledger.floor(),
        false,
    )
    .unwrap();
    trust_ledger
        .commit(
            &trust_path,
            &signer_fd,
            &signer_kp,
            &signer_pub,
            prep100.checkpoint(),
        )
        .unwrap();
    prep100.install(&origin_fd).unwrap();

    // Reload from disk to verify persistence and signature check.
    let mut trust_ledger =
        TrustLedger::load(&signer_fd, Path::new("signer.der.trust"), &signer_pub).unwrap();
    assert_eq!(trust_ledger.floor().unwrap().timestamp_seq_floor, 100);

    // Attack 1 (same-root replay): overwrite BOTH `.trust-active.1.txt` AND `timestamp.txt`
    // back to the older valid seq-50 artifacts.
    fs::write(origin.join("trust/.trust-active.1.txt"), &v1_cp50).unwrap();
    fs::write(
        origin.join("trust/timestamp.txt"),
        v1_ts50.as_deref().unwrap(),
    )
    .unwrap();
    let bridge_v1 = TrustSignArgs {
        root_path: &root_v1_path,
        targets_key_path: &t1p,
        timestamp_key_path: &ts1p,
    };
    // Normal publish (`allow_behind_signer = false`) MUST refuse the replayed origin!
    assert_eq!(
        prepare_trust(
            &origin_fd,
            &head1,
            1024,
            now + 60,
            &bridge_v1,
            trust_ledger.floor(),
            false,
        )
        .err()
        .expect("replayed checkpoint + timestamp must fail publish")
        .code,
        "toolchain.trust-refused"
    );
    // `require_origin_trust_matches_target_with_signer` MUST refuse!
    assert_eq!(
        trust_publish::require_origin_trust_matches_target_with_signer(
            &origin_fd,
            &head1,
            trust_ledger.floor(),
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    // `--repair-head` (`allow_behind_signer = true`) recovers forward
    // strictly above the signer floor (seq 101, NEVER seq 51)!
    let (repaired, _, _, _) = prepare_trust(
        &origin_fd,
        &head1,
        1024,
        now + 60,
        &bridge_v1,
        trust_ledger.floor(),
        true,
    )
    .unwrap();
    assert_eq!(repaired.checkpoint().timestamp_seq_floor, 101);
    trust_ledger
        .commit(
            &trust_path,
            &signer_fd,
            &signer_kp,
            &signer_pub,
            repaired.checkpoint(),
        )
        .unwrap();
    repaired.install(&origin_fd).unwrap();

    // Rotate cleanly to v2 (SignedHead) preserving floor 101 in both origin and signer ledger.
    let head2 = ReleaseTarget {
        sequence: 2,
        issued_at: now + 120,
        ..head1.clone()
    };
    let bridge_v2 = TrustSignArgs {
        root_path: &root_v2_path,
        targets_key_path: &t2p,
        timestamp_key_path: &ts2p,
    };
    let (prep_v2, _, _, _) = prepare_trust(
        &origin_fd,
        &head2,
        1024,
        now + 120,
        &bridge_v2,
        trust_ledger.floor(),
        false,
    )
    .unwrap();
    assert_eq!(prep_v2.checkpoint().root_version, 2);
    assert_eq!(prep_v2.checkpoint().timestamp_seq_floor, 101);
    trust_ledger
        .commit(
            &trust_path,
            &signer_fd,
            &signer_kp,
            &signer_pub,
            prep_v2.checkpoint(),
        )
        .unwrap();
    prep_v2.install(&origin_fd).unwrap();
    assert!(!origin.join("trust/.trust-active.1.txt").exists());
    assert!(origin.join("trust/.trust-active.2.txt").is_file());

    // Attack 2 (cross-root predecessor restore): delete `.trust-active.2.txt` and write
    // old `.trust-active.1.txt` (floor 50) back onto the SignedHead v2 origin.
    fs::remove_file(origin.join("trust/.trust-active.2.txt")).unwrap();
    fs::write(origin.join("trust/.trust-active.1.txt"), &v1_cp50).unwrap();
    // Normal publish (`allow_behind_signer = false`) MUST refuse!
    assert_eq!(
        prepare_trust(
            &origin_fd,
            &head2,
            1024,
            now + 140,
            &bridge_v2,
            trust_ledger.floor(),
            false,
        )
        .err()
        .expect("predecessor checkpoint restore must fail publish")
        .code,
        "toolchain.trust-refused"
    );
    // Direct low-level attempt to sign a regressed v2 checkpoint (floor 50) against
    // signer floor (101) MUST refuse even with `allow_behind_signer = true`!
    let (v2_t, _) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head2,
        1024,
        None,
        102,
        now + 140,
        &[&t2],
        &[],
    )
    .unwrap();
    let v2_cp_low =
        trust_publish::sign_origin_checkpoint(&root_v2, &v2_t, None, 50, now + 140, &[&t2])
            .unwrap();
    assert_eq!(
        trust_publish::write_origin_trust_metadata_with_signer(
            &origin_fd,
            2,
            &root_v2,
            &v2_t,
            None,
            &v2_cp_low,
            trust_ledger.floor(),
            true,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    // `--repair-head` restores `.trust-active.2.txt` preserving floor 101
    // and removes the planted `.trust-active.1.txt`!
    let (repaired_v2, _, _, _) = prepare_trust(
        &origin_fd,
        &head2,
        1024,
        now + 140,
        &bridge_v2,
        trust_ledger.floor(),
        true,
    )
    .unwrap();
    assert_eq!(repaired_v2.checkpoint().timestamp_seq_floor, 101);
    trust_ledger
        .commit(
            &trust_path,
            &signer_fd,
            &signer_kp,
            &signer_pub,
            repaired_v2.checkpoint(),
        )
        .unwrap();
    repaired_v2.install(&origin_fd).unwrap();
    assert!(origin.join("trust/.trust-active.2.txt").is_file());
    assert!(!origin.join("trust/.trust-active.1.txt").exists());

    // Tampering with `<key>.trust` must fail closed on reload.
    fs::write(&trust_path, b"corrupted").unwrap();
    assert_eq!(
        TrustLedger::load(&signer_fd, Path::new("signer.der.trust"), &signer_pub)
            .err()
            .expect("corrupted signer trust floor must fail")
            .code,
        "toolchain.ledger-invalid"
    );
    // Symlinked `<key>.trust` must be refused via O_NOFOLLOW.
    let outside = tmp.path().join("outside.trust");
    fs::write(&outside, b"outside").unwrap();
    fs::remove_file(&trust_path).unwrap();
    std::os::unix::fs::symlink(&outside, &trust_path).unwrap();
    assert_eq!(
        TrustLedger::load(&signer_fd, Path::new("signer.der.trust"), &signer_pub)
            .err()
            .expect("symlinked signer trust floor must fail")
            .code,
        "toolchain.ledger-invalid"
    );
    // Oversized `<key>.trust` must be refused on the opened fd.
    fs::remove_file(&trust_path).unwrap();
    fs::write(&trust_path, vec![b'x'; trust_publish::CHECKPOINT_LIMIT + 1]).unwrap();
    assert_eq!(
        TrustLedger::load(&signer_fd, Path::new("signer.der.trust"), &signer_pub)
            .err()
            .expect("oversized signer trust floor must fail")
            .code,
        "toolchain.ledger-invalid"
    );
}

#[test]
fn cli_run_args_trust_init_and_rotate_preserve_and_switch_freshness_and_reject_non_canonical_cp() {
    let tmp = tempfile::tempdir().unwrap();
    let keys_dir = tmp.path().join("keys");
    fs::create_dir_all(&keys_dir).unwrap();
    let rng = SystemRandom::new();
    let gen = |name: &str| {
        let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let path = keys_dir.join(name);
        fs::write(&path, doc.as_ref()).unwrap();
        path
    };
    let r1 = gen("r1.der");
    let r2 = gen("r2.der");
    let r3 = gen("r3.der");
    let r4 = gen("r4.der");
    let r5 = gen("r5.der");
    let tk = gen("targets.der");
    let tsk = gen("ts.der");
    let dir = tmp.path().join("cli-trust");
    let s = |p: &Path| p.to_string_lossy().into_owned();

    // 1. `--trust-init` default Automated via `run_args`.
    run_args(&[
        "--trust-init".into(),
        s(&dir),
        "exact.toolchain".into(),
        "stable".into(),
        s(&r1),
        s(&tk),
        s(&tsk),
    ])
    .unwrap();
    let (_, m1) = exact_trust::parse_root(&fs::read(dir.join("root.1.txt")).unwrap()).unwrap();
    assert_eq!(
        m1.freshness,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400
        }
    );

    // 2. `--trust-rotate-root` WITHOUT freshness arg (`freshness: None`) preserves Automated.
    run_args(&[
        "--trust-rotate-root".into(),
        s(&dir),
        s(&dir.join("root.1.txt")),
        s(&r1),
        s(&r2),
        s(&tk),
        s(&tsk),
    ])
    .unwrap();
    let (_, m2) = exact_trust::parse_root(&fs::read(dir.join("root.2.txt")).unwrap()).unwrap();
    assert_eq!(m2.version, 2);
    assert_eq!(m2.freshness, m1.freshness);
    assert_eq!(m2.max_targets_validity, m1.max_targets_validity);

    // 3. `--trust-rotate-root` WITH `signed-head:1209600` switches to SignedHead.
    run_args(&[
        "--trust-rotate-root".into(),
        s(&dir),
        s(&dir.join("root.2.txt")),
        s(&r2),
        s(&r3),
        s(&tk),
        s(&tsk),
        "signed-head:1209600".into(),
    ])
    .unwrap();
    let (_, m3) = exact_trust::parse_root(&fs::read(dir.join("root.3.txt")).unwrap()).unwrap();
    assert_eq!(
        m3.freshness,
        FreshnessPolicy::SignedHead {
            max_age_secs: 1_209_600
        }
    );

    // 4. `--trust-rotate-root` WITHOUT freshness arg preserves SignedHead + max_targets_validity.
    run_args(&[
        "--trust-rotate-root".into(),
        s(&dir),
        s(&dir.join("root.3.txt")),
        s(&r3),
        s(&r4),
        s(&tk),
        s(&tsk),
    ])
    .unwrap();
    let (_, m4) = exact_trust::parse_root(&fs::read(dir.join("root.4.txt")).unwrap()).unwrap();
    assert_eq!(m4.freshness, m3.freshness);
    assert_eq!(m4.max_targets_validity, m3.max_targets_validity);

    // 5. `--trust-rotate-root` WITH `automated:43200` switches back to Automated.
    run_args(&[
        "--trust-rotate-root".into(),
        s(&dir),
        s(&dir.join("root.4.txt")),
        s(&r4),
        s(&r5),
        s(&tk),
        s(&tsk),
        "automated:43200".into(),
    ])
    .unwrap();
    let (_, m5) = exact_trust::parse_root(&fs::read(dir.join("root.5.txt")).unwrap()).unwrap();
    assert_eq!(
        m5.freshness,
        FreshnessPolicy::Automated {
            max_age_secs: 43_200
        }
    );

    // 6. Non-canonical leading-zero integer in checkpoint payload must be refused.
    let bad_cp = format!(
        "exact-trust-v1-origin:active\ndomain exact.toolchain\nchannel stable\nroot_version 01\nroot_sha256 {}\ntargets_seq 1\ntargets_sha256 {}\ntimestamp_seq_floor 1\ntimestamp_sha256 none\ntime_floor 1800000000\n---\nsig {} {}\n",
        "9".repeat(64),
        "a".repeat(64),
        "b".repeat(64),
        "c".repeat(128),
    );
    assert_eq!(
        trust_publish::parse_checkpoint_with_header(
            bad_cp.as_bytes(),
            "exact-trust-v1-origin:active",
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );

    // 7. `parse_freshness` must reject zero and leading-zero intervals.
    for bad in [
        "automated:0",
        "automated:00",
        "automated:086400",
        "signed-head:0",
        "signed-head:01",
    ] {
        assert_eq!(
            parse_freshness(bad).unwrap_err().code,
            "toolchain.usage",
            "expected usage refusal for {bad}"
        );
    }

    // 8. `--trust-init` refuses targeting any `<dir>/trust` directory (both empty
    // and populated origins) so root v1 is always staged outside the origin.
    let empty_origin = tmp.path().join("empty-origin");
    fs::create_dir_all(&empty_origin).unwrap();
    assert_eq!(
        run_args(&[
            "--trust-init".into(),
            s(&empty_origin.join("trust")),
            "exact.toolchain".into(),
            "stable".into(),
            s(&r1),
            s(&tk),
            s(&tsk),
        ])
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert!(!empty_origin.join("trust").exists());

    let live_origin = tmp.path().join("live-origin");
    fs::create_dir_all(&live_origin).unwrap();
    fs::write(live_origin.join("commits.marker"), b"{}").unwrap();
    assert_eq!(
        run_args(&[
            "--trust-init".into(),
            s(&live_origin.join("trust")),
            "exact.toolchain".into(),
            "stable".into(),
            s(&r1),
            s(&tk),
            s(&tsk),
        ])
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );

    // 9. `--trust-rotate-root` recovers after a backward clock jump when the prior root's
    // `issued_at` is far ahead of wall clock (`> CLOCK_SKEW_SECS`).
    let future_dir = tmp.path().join("future-roots");
    fs::create_dir_all(&future_dir).unwrap();
    let r1_kp = load_ed25519_key(&r1).unwrap();
    let tk_kp = load_ed25519_key(&tk).unwrap();
    let tsk_kp = load_ed25519_key(&tsk).unwrap();
    let t_pub: [u8; 32] = tk_kp.public_key().as_ref().try_into().unwrap();
    let ts_pub: [u8; 32] = tsk_kp.public_key().as_ref().try_into().unwrap();
    let future_now = unix_time().unwrap() + 7200;
    let future_r1 = trust_publish::init_root(
        "exact.toolchain",
        "stable",
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        future_now,
        future_now + 365 * 86_400,
        &[&r1_kp],
        &[t_pub],
        &[ts_pub],
        1,
        1,
        1,
    )
    .unwrap();
    fs::write(future_dir.join("root.1.txt"), &future_r1).unwrap();
    run_args(&[
        "--trust-rotate-root".into(),
        s(&future_dir),
        s(&future_dir.join("root.1.txt")),
        s(&r1),
        s(&r2),
        s(&tk),
        s(&tsk),
    ])
    .unwrap();
    let (_, future_m2) =
        exact_trust::parse_root(&fs::read(future_dir.join("root.2.txt")).unwrap()).unwrap();
    assert!(future_m2.issued_at >= future_now);

    // 10. `--trust-rotate-root` refuses `..` parent traversal (e.g. `link/../origin/trust`).
    let trav = future_dir.join("sub/../trust");
    assert_eq!(
        run_args(&[
            "--trust-rotate-root".into(),
            s(&trav),
            s(&future_dir.join("root.1.txt")),
            s(&r1),
            s(&r2),
            s(&tk),
            s(&tsk),
        ])
        .unwrap_err()
        .code,
        "toolchain.origin-invalid"
    );

    // 11. `<key>.trust.backup` refuses same-version root equivocation even when
    // `time_floor` advances (preventing `--backup` from overwriting a pinned root).
    let bk_dir = tmp.path().join("backup-root-pin");
    fs::create_dir_all(&bk_dir).unwrap();
    let bk_key_path = bk_dir.join("signer.der");
    let bk_doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    fs::write(&bk_key_path, bk_doc.as_ref()).unwrap();
    let bk_kp = Ed25519KeyPair::from_pkcs8(bk_doc.as_ref()).unwrap();
    let bk_pub: [u8; 32] = bk_kp.public_key().as_ref().try_into().unwrap();
    let bk_home = directory(CWD, &bk_dir).unwrap();
    let bk_ledger_path = bk_dir.join("signer.ledger");
    fs::write(&bk_ledger_path, b"").unwrap();
    let bk_records = bk_dir.join("signer.records");
    fs::create_dir_all(&bk_records).unwrap();
    let bk_trust_path = bk_dir.join("signer.trust");
    let cp_a = trust_publish::OriginCheckpoint {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        root_version: 1,
        root_sha256: [0xaa; 32],
        targets_seq: 1,
        targets_sha256: [0x11; 32],
        timestamp_seq_floor: 1,
        timestamp_sha256: Some([0x22; 32]),
        time_floor: 1_800_000_010,
    };
    let mut tl_a = TrustLedger::load(&bk_home, Path::new("signer.trust"), &bk_pub).unwrap();
    tl_a.commit(&bk_trust_path, &bk_home, &bk_kp, &bk_pub, &cp_a)
        .unwrap();
    let ack_script = bk_dir.join("ack.sh");
    fs::write(
        &ack_script,
        "#!/bin/sh\nset -e\nif [ -n \"$3\" ]; then h=$(shasum -a 256 \"$3\" | awk '{print $1}'); echo \"exact-trust-backup $h\"; fi\n",
    )
    .unwrap();
    fs::set_permissions(&ack_script, fs::Permissions::from_mode(0o755)).unwrap();
    let signer_a = Signer {
        key: Ed25519KeyPair::from_pkcs8(bk_doc.as_ref()).unwrap(),
        trusted: bk_pub,
        directory: directory(CWD, &bk_dir).unwrap(),
        ledger: Ledger::load(&bk_ledger_path).unwrap(),
        trust_ledger: tl_a,
        path: bk_ledger_path.clone(),
        trust_path: bk_trust_path.clone(),
        records: bk_records.clone(),
    };
    let backup = Backup::for_test(ack_script, &signer_a);
    backup.run(&signer_a).unwrap();
    assert!(backup.covered(&signer_a).unwrap());
    // Replace `<key>.trust` with a valid signer-signed floor for a DIFFERENT root
    // at v1 (`0xbb`) with a HIGHER `time_floor`: MUST refuse with `toolchain.ledger-behind`!
    fs::remove_file(&bk_trust_path).unwrap();
    let cp_b = trust_publish::OriginCheckpoint {
        root_sha256: [0xbb; 32],
        time_floor: 1_800_000_999,
        ..cp_a
    };
    let mut tl_b = TrustLedger::load(&bk_home, Path::new("signer.trust"), &bk_pub).unwrap();
    tl_b.commit(&bk_trust_path, &bk_home, &bk_kp, &bk_pub, &cp_b)
        .unwrap();
    let signer_b = Signer {
        key: Ed25519KeyPair::from_pkcs8(bk_doc.as_ref()).unwrap(),
        trusted: bk_pub,
        directory: directory(CWD, &bk_dir).unwrap(),
        ledger: Ledger::load(&bk_ledger_path).unwrap(),
        trust_ledger: tl_b,
        path: bk_ledger_path,
        trust_path: bk_trust_path,
        records: bk_records,
    };
    assert_eq!(
        backup.covered(&signer_b).unwrap_err().code,
        "toolchain.ledger-behind"
    );
}
