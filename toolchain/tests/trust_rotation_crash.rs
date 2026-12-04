//! Regression tests for origin trust rotation crash recovery, targets-signed
//! active checkpoints, freshness-policy round-trip floors, SignedHead replay
//! protection, and interrupted-refresh rotation recovery (LLP 1193 S2).
use exact_toolchain::local::directory;
use exact_toolchain::release::ReleaseTarget;
use exact_toolchain::trust_publish;
use exact_trust::{
    verify_release, verify_root_chain, FreshnessPolicy, RingEd25519Verifier, TrustState,
    VerifierPolicy,
};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustix::fs::CWD;
use std::fs;
use std::path::Path;

fn make_key() -> (Ed25519KeyPair, [u8; 32]) {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let pubk: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
    (kp, pubk)
}

fn atomic_replace(dest: &Path, bytes: &[u8]) {
    let tmp = dest.with_extension("tmp-replace");
    fs::write(&tmp, bytes).unwrap();
    fs::rename(&tmp, dest).unwrap();
}

fn sample_head(sequence: u64, issued_at: u64) -> ReleaseTarget {
    ReleaseTarget {
        sequence,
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
    prior_ts_floor: u64,
    prior_time: u64,
    targets_key: &Ed25519KeyPair,
) -> Vec<u8> {
    trust_publish::sign_origin_checkpoint(
        root,
        targets,
        ts,
        prior_ts_floor,
        prior_time,
        &[targets_key],
    )
    .unwrap()
}

#[test]
fn post_targets_crash_recovers_reaps_markers_and_refuses_same_seq_targets_equivocation() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 1_800_000_000u64;
    let (r1, _) = make_key();
    let (r2, _) = make_key();
    let (t1, t1_pub) = make_key();
    let (t2, t2_pub) = make_key();
    let (ts1, ts1_pub) = make_key();
    let (ts2, ts2_pub) = make_key();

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
    let root_v2_both = trust_publish::rotate_root(
        &root_v1,
        now + 100,
        now + 365 * 86_400,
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
    let root_v2_ts_only = trust_publish::rotate_root(
        &root_v1,
        now + 100,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r1],
        &[&r2],
        &[t1_pub],
        &[ts2_pub],
        1,
        1,
        1,
    )
    .unwrap();

    let origin = tmp.path().join("bumped-seq-crash");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();

    let head2 = sample_head(2, now + 10);
    let head3 = sample_head(3, now + 110);
    let (v1_targets, v1_ts) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head2,
        1024,
        None,
        5,
        now + 20,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let v1_cp = mk_cp(&root_v1, &v1_targets, v1_ts.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &v1_targets,
        v1_ts.as_deref(),
        &v1_cp,
    )
    .unwrap();

    // Changing targets keys at the SAME sequence 2 must fail closed (`toolchain.immutable-conflict`).
    let (same_seq_equiv_t, same_seq_equiv_ts) = trust_publish::sign_targets_and_timestamp(
        &root_v2_both,
        &head2,
        1024,
        None,
        6,
        now + 120,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let same_seq_cp = mk_cp(
        &root_v2_both,
        &same_seq_equiv_t,
        same_seq_equiv_ts.as_deref(),
        5,
        now + 20,
        &t2,
    );
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd,
            2,
            &root_v2_both,
            &same_seq_equiv_t,
            same_seq_equiv_ts.as_deref(),
            &same_seq_cp,
        )
        .unwrap_err()
        .code,
        "toolchain.immutable-conflict"
    );

    // Stale/unrelated `.trust-prev-targets.2.txt` planted before swap fails closed.
    let (v2_targets, _) = trust_publish::sign_targets_and_timestamp(
        &root_v2_both,
        &head3,
        1024,
        None,
        6,
        now + 120,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let (v1_other_targets, _) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &sample_head(1, now + 5),
        1024,
        None,
        1,
        now + 5,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    fs::write(origin.join("trust/root.2.txt"), &root_v2_both).unwrap();
    fs::write(
        origin.join("trust/.trust-prev-targets.2.txt"),
        &v1_other_targets,
    )
    .unwrap();
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v2_both, head3.sequence, now + 120)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    fs::remove_file(origin.join("trust/.trust-prev-targets.2.txt")).unwrap();

    fs::write(origin.join("trust/.trust-prev-targets.2.txt"), &v1_targets).unwrap();
    atomic_replace(&origin.join("trust/targets.txt"), &v2_targets);
    fs::write(origin.join("trust/.trust-active.0.txt"), b"stale").unwrap();

    let (rec_seq, rec_now) =
        trust_publish::next_timestamp_floor(&origin_fd, &root_v2_both, head3.sequence, now + 120)
            .unwrap();
    assert_eq!(rec_seq, 6);
    let (_, rec_ts) = trust_publish::sign_targets_and_timestamp(
        &root_v2_both,
        &head3,
        1024,
        None,
        rec_seq,
        rec_now,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let rec_cp = mk_cp(
        &root_v2_both,
        &v2_targets,
        rec_ts.as_deref(),
        5,
        rec_now,
        &t2,
    );
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        2,
        &root_v2_both,
        &v2_targets,
        rec_ts.as_deref(),
        &rec_cp,
    )
    .unwrap();

    assert!(origin.join("trust/.trust-active.2.txt").is_file());
    assert!(!origin.join("trust/.trust-prev-targets.2.txt").exists());
    assert!(!origin.join("trust/.trust-active.1.txt").exists());
    assert!(!origin.join("trust/.trust-active.0.txt").exists());

    // Tampering `.trust-active.2.txt` fails closed while live `timestamp.txt` stays intact.
    atomic_replace(&origin.join("trust/.trust-active.2.txt"), b"corrupted");
    assert_eq!(
        fs::read(origin.join("trust/timestamp.txt")).unwrap(),
        rec_ts.as_deref().unwrap(),
        "marker tamper must leave live timestamp.txt bytes untouched"
    );
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v2_both, head3.sequence, now + 150)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd,
            2,
            &root_v2_both,
            &v2_targets,
            rec_ts.as_deref(),
            &rec_cp,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );

    // Deleting `.trust-active.2.txt` after migration MUST also fail closed (never clears floor).
    fs::remove_file(origin.join("trust/.trust-active.2.txt")).unwrap();
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v2_both, head3.sequence, now + 150)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // (b) Same-sequence timestamp-key-only rotation crashing AFTER `.trust-prev-targets.2.txt`
    // + `targets.txt` swap BEFORE `timestamp.txt` swap recovers cleanly.
    let same_origin = tmp.path().join("same-seq-ts-only-crash");
    fs::create_dir_all(&same_origin).unwrap();
    let same_fd = directory(CWD, &same_origin).unwrap();
    same_fd.lock().unwrap();
    trust_publish::write_origin_trust_metadata_at(
        &same_fd,
        1,
        &root_v1,
        &v1_targets,
        v1_ts.as_deref(),
        &v1_cp,
    )
    .unwrap();
    let (v2_same_targets, _) = trust_publish::sign_targets_and_timestamp(
        &root_v2_ts_only,
        &head2,
        1024,
        None,
        6,
        now + 120,
        &[&t1],
        &[&ts2],
    )
    .unwrap();
    assert_eq!(v1_targets, v2_same_targets);
    fs::write(same_origin.join("trust/root.2.txt"), &root_v2_ts_only).unwrap();
    fs::write(
        same_origin.join("trust/.trust-prev-targets.2.txt"),
        &v1_targets,
    )
    .unwrap();
    atomic_replace(&same_origin.join("trust/targets.txt"), &v2_same_targets);

    let (same_seq, same_now) =
        trust_publish::next_timestamp_floor(&same_fd, &root_v2_ts_only, head2.sequence, now + 120)
            .unwrap();
    assert_eq!(same_seq, 6);
    let (_, same_ts) = trust_publish::sign_targets_and_timestamp(
        &root_v2_ts_only,
        &head2,
        1024,
        None,
        same_seq,
        same_now,
        &[&t1],
        &[&ts2],
    )
    .unwrap();
    let same_cp = mk_cp(
        &root_v2_ts_only,
        &v2_same_targets,
        same_ts.as_deref(),
        5,
        same_now,
        &t1,
    );
    trust_publish::write_origin_trust_metadata_at(
        &same_fd,
        2,
        &root_v2_ts_only,
        &v2_same_targets,
        same_ts.as_deref(),
        &same_cp,
    )
    .unwrap();
    assert!(same_origin.join("trust/.trust-active.2.txt").is_file());
    assert!(!same_origin.join("trust/.trust-prev-targets.2.txt").exists());
    assert!(!same_origin.join("trust/.trust-active.1.txt").exists());
}

#[test]
fn revoked_predecessor_timestamp_key_cannot_poison_open_rotation_even_when_digest_bound() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 1_800_000_000u64;
    let (r1, _) = make_key();
    let (r2, _) = make_key();
    let (t1, t1_pub) = make_key();
    let (t2, t2_pub) = make_key();
    let (ts1, ts1_pub) = make_key();
    let (ts2, ts2_pub) = make_key();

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
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r1],
        &[&r2],
        &[t1_pub, t2_pub],
        &[ts2_pub],
        1,
        1,
        1,
    )
    .unwrap();

    let origin = tmp.path().join("open-rotation-poison");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();

    let head2 = sample_head(2, now + 20);
    let (t_seq2, ts_seq2) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head2,
        1024,
        None,
        2,
        now + 20,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1 = mk_cp(&root_v1, &t_seq2, ts_seq2.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &t_seq2,
        ts_seq2.as_deref(),
        &cp1,
    )
    .unwrap();
    fs::write(origin.join("trust/root.2.txt"), &root_v2).unwrap();

    // (1) Unbound revoked v1 timestamp at lower targets_sequence + u64::MAX -> refused.
    let (_, forged_lower_ts) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &sample_head(1, now + 10),
        1024,
        None,
        u64::MAX,
        now + 90,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    atomic_replace(
        &origin.join("trust/timestamp.txt"),
        forged_lower_ts.as_deref().unwrap(),
    );
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v2, 3, now + 120)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // (2) Digest-bound revoked v1 timestamp over exact pre-swap `t_seq2` at u64::MAX -> refused
    // because targets-signed `.trust-active.1.txt` caps `timestamp_seq_floor` at 2.
    let (_, forged_bound_ts) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head2,
        1024,
        None,
        u64::MAX,
        now + 90,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    atomic_replace(
        &origin.join("trust/timestamp.txt"),
        forged_bound_ts.as_deref().unwrap(),
    );
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v2, 3, now + 120)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // (3) Even after `targets.txt` swaps to seq 3 with `.trust-prev-targets.2.txt` = `t_seq2`,
    // the digest-bound revoked v1 timestamp (`u64::MAX`) is STILL refused.
    let head3 = sample_head(3, now + 110);
    let (t_seq3, ts_seq3) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head3,
        1024,
        None,
        3,
        now + 120,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let cp2 = mk_cp(&root_v2, &t_seq3, ts_seq3.as_deref(), 2, now + 20, &t2);
    fs::write(origin.join("trust/.trust-prev-targets.2.txt"), &t_seq2).unwrap();
    atomic_replace(&origin.join("trust/targets.txt"), &t_seq3);
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v2, 3, now + 120)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd,
            2,
            &root_v2,
            &t_seq3,
            ts_seq3.as_deref(),
            &cp2,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
}

#[test]
fn freshness_policy_rotation_signed_head_replay_and_interrupted_refresh_preserve_floors() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 1_800_000_000u64;
    let (r1, _) = make_key();
    let (r2, _) = make_key();
    let (r3, _) = make_key();
    let (r4, _) = make_key();
    let (t1, t1_pub) = make_key();
    let (t2, t2_pub) = make_key();
    let (t3, t3_pub) = make_key();
    let (t4, t4_pub) = make_key();
    let (ts1, ts1_pub) = make_key();
    let (ts4, ts4_pub) = make_key();

    // v1 (Automated) -> v2 (SignedHead) -> v3 (SignedHead) -> v4 (Automated).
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
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let root_v3 = trust_publish::rotate_root(
        &root_v2,
        now + 200,
        now + 365 * 86_400,
        FreshnessPolicy::SignedHead {
            max_age_secs: 30 * 86_400,
        },
        30 * 86_400,
        &[&r2],
        &[&r3],
        &[t3_pub],
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let root_v4 = trust_publish::rotate_root(
        &root_v3,
        now + 300,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r3],
        &[&r4],
        &[t4_pub],
        &[ts4_pub],
        1,
        1,
        1,
    )
    .unwrap();

    let origin = tmp.path().join("policy-roundtrip");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();

    // Publish targets seq 1 under v1 (Automated) at timestamp seq 50, then refresh to 100.
    let head1 = sample_head(1, now + 10);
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
    let v1_cp50 = mk_cp(&root_v1, &v1_t, v1_ts50.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &v1_t,
        v1_ts50.as_deref(),
        &v1_cp50,
    )
    .unwrap();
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
    let v1_cp100 = mk_cp(&root_v1, &v1_t, v1_ts100.as_deref(), 50, now + 20, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &v1_t,
        v1_ts100.as_deref(),
        &v1_cp100,
    )
    .unwrap();

    // (a) Deleting `.trust-active.1.txt` + putting back older seq 50 timestamp (OR deleting
    // `timestamp.txt` and `targets.txt` too while `root.1.txt` exists) MUST fail closed.
    let saved_cp1 = fs::read(origin.join("trust/.trust-active.1.txt")).unwrap();
    fs::remove_file(origin.join("trust/.trust-active.1.txt")).unwrap();
    atomic_replace(
        &origin.join("trust/timestamp.txt"),
        v1_ts50.as_deref().unwrap(),
    );
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v1, 2, now + 50)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    fs::remove_file(origin.join("trust/timestamp.txt")).unwrap();
    fs::remove_file(origin.join("trust/targets.txt")).unwrap();
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v1, 2, now + 50)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    fs::write(origin.join("trust/.trust-active.1.txt"), &saved_cp1).unwrap();
    fs::write(origin.join("trust/targets.txt"), &v1_t).unwrap();

    // (b) Deleting `timestamp.txt` while `.trust-active.1.txt` exists fails closed.
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v1, 2, now + 50)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // (c) Replaying older active-key `timestamp.txt` (seq 50) while `.trust-active.1.txt` holds
    // floor 100 STILL returns 101 from `next_timestamp_floor` and refuses candidate <= 100.
    atomic_replace(
        &origin.join("trust/timestamp.txt"),
        v1_ts50.as_deref().unwrap(),
    );
    let (floor_after_replay, _) =
        trust_publish::next_timestamp_floor(&origin_fd, &root_v1, 2, now + 50).unwrap();
    assert_eq!(floor_after_replay, 101);
    let (_, v1_ts51) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        51,
        now + 50,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let v1_cp51 = mk_cp(&root_v1, &v1_t, v1_ts51.as_deref(), 50, now + 20, &t1);
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd,
            1,
            &root_v1,
            &v1_t,
            v1_ts51.as_deref(),
            &v1_cp51,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );

    // Notice this exact state (`timestamp.txt = seq 50`, `.trust-active.1.txt = floor 100`)
    // ALSO matches an interrupted refresh crash between checkpoint write and timestamp swap:
    // rotating immediately to v2 (SignedHead) MUST preserve floor 100 (and refuse < 100)!
    let head2 = sample_head(2, now + 110);
    let (v2_t, v2_ts) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head2,
        1024,
        None,
        101,
        now + 120,
        &[&t2],
        &[],
    )
    .unwrap();
    assert!(v2_ts.is_none());
    let v2_cp_low = mk_cp(&root_v2, &v2_t, None, 50, now + 120, &t2);
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd, 2, &root_v2, &v2_t, None, &v2_cp_low,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    let floor_v2 =
        trust_publish::origin_floor_state(&origin_fd, &root_v2, head2.sequence, now + 120).unwrap();
    assert_eq!(floor_v2.prior_timestamp_seq_floor, 100);
    let v2_cp = mk_cp(
        &root_v2,
        &v2_t,
        None,
        floor_v2.prior_timestamp_seq_floor,
        floor_v2.effective_now,
        &t2,
    );
    trust_publish::write_origin_trust_metadata_at(&origin_fd, 2, &root_v2, &v2_t, None, &v2_cp)
        .unwrap();
    assert!(!origin.join("trust/timestamp.txt").exists());
    assert!(origin.join("trust/.trust-active.2.txt").is_file());
    assert!(!origin.join("trust/.trust-active.1.txt").exists());

    // Client verifies v1 release at seq 100.
    let client_init = TrustState {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        root_version: 1,
        root_bytes: root_v1.clone(),
        timestamp_seq_floor: 0,
        timestamp_sha256: None,
        timestamp_floor_keys: None,
        targets_seq_floor: 0,
        targets_sha256: [0u8; 32],
        time_floor: now,
    };
    let vr1 = verify_root_chain(
        &client_init,
        Some(now + 40),
        &[],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap();
    let client_v1 = verify_release(
        &vr1,
        Some(now + 40),
        v1_ts100.as_deref(),
        &v1_t,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap()
    .next_state;
    assert_eq!(client_v1.timestamp_seq_floor, 100);

    // Advance SignedHead v2 from seq 2 -> seq 10, then verify SignedHead replay, deletion,
    // and same-sequence equivocation against `.trust-active.2.txt` ALL fail closed!
    let head10 = sample_head(10, now + 150);
    let (v2_t10, _) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head10,
        1024,
        None,
        101,
        now + 150,
        &[&t2],
        &[],
    )
    .unwrap();
    let v2_cp10 = mk_cp(&root_v2, &v2_t10, None, 100, now + 150, &t2);
    trust_publish::write_origin_trust_metadata_at(&origin_fd, 2, &root_v2, &v2_t10, None, &v2_cp10)
        .unwrap();

    // Replay older SignedHead `targets.txt` (seq 2 replacing seq 10) -> refused!
    atomic_replace(&origin.join("trust/targets.txt"), &v2_t);
    let head6 = sample_head(6, now + 160);
    let (v2_t6, _) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head6,
        1024,
        None,
        101,
        now + 160,
        &[&t2],
        &[],
    )
    .unwrap();
    let v2_cp6 = mk_cp(&root_v2, &v2_t6, None, 100, now + 160, &t2);
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd, 2, &root_v2, &v2_t6, None, &v2_cp6,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    assert_eq!(
        trust_publish::require_origin_trust_matches_target(&origin_fd, &head2)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // Deleting SignedHead `targets.txt` -> refused!
    fs::remove_file(origin.join("trust/targets.txt")).unwrap();
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd, 2, &root_v2, &v2_t6, None, &v2_cp6,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );

    // Same-sequence SignedHead targets equivocation at seq 10 -> refused!
    let head10_alt = ReleaseTarget {
        commit: "f".repeat(40),
        ..head10.clone()
    };
    let (v2_t10_alt, _) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head10_alt,
        1024,
        None,
        101,
        now + 150,
        &[&t2],
        &[],
    )
    .unwrap();
    atomic_replace(&origin.join("trust/targets.txt"), &v2_t10_alt);
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v2, 11, now + 170)
            .unwrap_err()
            .code,
        "toolchain.immutable-conflict"
    );
    // Restore valid seq-10 targets.txt.
    atomic_replace(&origin.join("trust/targets.txt"), &v2_t10);

    // Attempting to substitute old v1 checkpoint into `.trust-active.2.txt` fails signature check.
    let saved_cp2 = fs::read(origin.join("trust/.trust-active.2.txt")).unwrap();
    atomic_replace(&origin.join("trust/.trust-active.2.txt"), &v1_cp50);
    assert_eq!(
        trust_publish::next_timestamp_floor(&origin_fd, &root_v3, 11, now + 220)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    atomic_replace(&origin.join("trust/.trust-active.2.txt"), &saved_cp2);

    // Rotate v2 (SignedHead) -> v3 (SignedHead) at seq 11, then v4 (Automated) at seq 12.
    let head11 = sample_head(11, now + 210);
    let (v3_t, _) = trust_publish::sign_targets_and_timestamp(
        &root_v3,
        &head11,
        1024,
        None,
        101,
        now + 220,
        &[&t3],
        &[],
    )
    .unwrap();
    let floor_v3 =
        trust_publish::origin_floor_state(&origin_fd, &root_v3, head11.sequence, now + 220)
            .unwrap();
    assert_eq!(floor_v3.prior_timestamp_seq_floor, 100);
    let v3_cp = mk_cp(
        &root_v3,
        &v3_t,
        None,
        floor_v3.prior_timestamp_seq_floor,
        floor_v3.effective_now,
        &t3,
    );
    trust_publish::write_origin_trust_metadata_at(&origin_fd, 3, &root_v3, &v3_t, None, &v3_cp)
        .unwrap();
    trust_publish::require_origin_trust_matches_target(&origin_fd, &head11).unwrap();

    // Return to v4 (Automated) at targets seq 12: floor 100 MUST survive across v2 + v3 SignedHead!
    let head12 = sample_head(12, now + 310);
    let (v4_seq, v4_now) =
        trust_publish::next_timestamp_floor(&origin_fd, &root_v4, head12.sequence, now + 320)
            .unwrap();
    assert_eq!(v4_seq, 101);
    let (v4_t, v4_ts_rollback) = trust_publish::sign_targets_and_timestamp(
        &root_v4,
        &head12,
        1024,
        None,
        head12.sequence,
        v4_now,
        &[&t4],
        &[&ts4],
    )
    .unwrap();
    let v4_cp_rollback = mk_cp(&root_v4, &v4_t, v4_ts_rollback.as_deref(), 0, v4_now, &t4);
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd,
            4,
            &root_v4,
            &v4_t,
            v4_ts_rollback.as_deref(),
            &v4_cp_rollback,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );

    let (_, v4_ts101) = trust_publish::sign_targets_and_timestamp(
        &root_v4,
        &head12,
        1024,
        None,
        v4_seq,
        v4_now,
        &[&t4],
        &[&ts4],
    )
    .unwrap();
    let v4_cp101 = mk_cp(&root_v4, &v4_t, v4_ts101.as_deref(), 100, v4_now, &t4);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        4,
        &root_v4,
        &v4_t,
        v4_ts101.as_deref(),
        &v4_cp101,
    )
    .unwrap();
    assert!(origin.join("trust/.trust-active.4.txt").is_file());
    assert!(!origin.join("trust/.trust-active.3.txt").exists());

    let vr4 = verify_root_chain(
        &client_v1,
        Some(now + 320),
        &[&root_v2, &root_v3, &root_v4],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap();
    let client_v4 = verify_release(
        &vr4,
        Some(now + 320),
        v4_ts101.as_deref(),
        &v4_t,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap()
    .next_state;
    assert_eq!(client_v4.timestamp_seq_floor, 101);

    // (d) Interrupted v1 refresh (`timestamp.txt = seq 3`, `.trust-active.1.txt = floor 5`)
    // followed IMMEDIATELY by Automated key rotation (`v1 -> v2` with fresh timestamp key)
    // MUST advance to seq 6 and refuse seq 4 / seq 5.
    let keyrot = tmp.path().join("interrupted-refresh-keyrot");
    fs::create_dir_all(&keyrot).unwrap();
    let keyrot_fd = directory(CWD, &keyrot).unwrap();
    keyrot_fd.lock().unwrap();
    let (_, ts3) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        3,
        now + 20,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp3 = mk_cp(&root_v1, &v1_t, ts3.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &keyrot_fd,
        1,
        &root_v1,
        &v1_t,
        ts3.as_deref(),
        &cp3,
    )
    .unwrap();
    // Simulate crash AFTER `.trust-active.1.txt` updated to seq 5, BEFORE `timestamp.txt` swapped.
    let (_, ts5) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        5,
        now + 40,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp5 = mk_cp(&root_v1, &v1_t, ts5.as_deref(), 3, now + 20, &t1);
    atomic_replace(&keyrot.join("trust/.trust-active.1.txt"), &cp5);

    let root_v2_auto = trust_publish::rotate_root(
        &root_v1,
        now + 100,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r1],
        &[&r2],
        &[t2_pub],
        &[ts4_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let (rot_seq, rot_now) =
        trust_publish::next_timestamp_floor(&keyrot_fd, &root_v2_auto, 2, now + 120).unwrap();
    assert_eq!(rot_seq, 6);
    let (v2_auto_t, v2_auto_ts4) = trust_publish::sign_targets_and_timestamp(
        &root_v2_auto,
        &head2,
        1024,
        None,
        4,
        rot_now,
        &[&t2],
        &[&ts4],
    )
    .unwrap();
    let v2_auto_cp4 = mk_cp(
        &root_v2_auto,
        &v2_auto_t,
        v2_auto_ts4.as_deref(),
        0,
        rot_now,
        &t2,
    );
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &keyrot_fd,
            2,
            &root_v2_auto,
            &v2_auto_t,
            v2_auto_ts4.as_deref(),
            &v2_auto_cp4,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    let (_, v2_auto_ts6) = trust_publish::sign_targets_and_timestamp(
        &root_v2_auto,
        &head2,
        1024,
        None,
        rot_seq,
        rot_now,
        &[&t2],
        &[&ts4],
    )
    .unwrap();
    let v2_auto_cp6 = mk_cp(
        &root_v2_auto,
        &v2_auto_t,
        v2_auto_ts6.as_deref(),
        5,
        rot_now,
        &t2,
    );
    trust_publish::write_origin_trust_metadata_at(
        &keyrot_fd,
        2,
        &root_v2_auto,
        &v2_auto_t,
        v2_auto_ts6.as_deref(),
        &v2_auto_cp6,
    )
    .unwrap();

    // (e) Interrupted SignedHead same-root update (after `.trust-active.2.txt` and
    // `.trust-prev-targets.2.txt` are durable, before `targets.txt` swap / cleanup):
    // replaying prior targets must fail closed, while retrying committed targets recovers.
    let sh_crash = tmp.path().join("signed-head-interrupted");
    fs::create_dir_all(&sh_crash).unwrap();
    let sh_fd = directory(CWD, &sh_crash).unwrap();
    sh_fd.lock().unwrap();
    let (sh_v1_t1, _) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        now + 20,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let (_, sh_v1_ts1) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        now + 20,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let sh_v1_cp1 = mk_cp(&root_v1, &sh_v1_t1, sh_v1_ts1.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &sh_fd,
        1,
        &root_v1,
        &sh_v1_t1,
        sh_v1_ts1.as_deref(),
        &sh_v1_cp1,
    )
    .unwrap();
    let v2_cp_s2 = mk_cp(&root_v2, &v2_t, None, 1, now + 120, &t2);
    trust_publish::write_origin_trust_metadata_at(&sh_fd, 2, &root_v2, &v2_t, None, &v2_cp_s2)
        .unwrap();
    // Simulate crash on same-root SignedHead update seq 2 -> seq 10 AFTER
    // `.trust-prev-targets.2.txt` (= seq 2) and `.trust-active.2.txt` (= seq 10)
    // are durable, BEFORE `targets.txt` swaps from seq 2 to seq 10.
    fs::write(sh_crash.join("trust/.trust-prev-targets.2.txt"), &v2_t).unwrap();
    let v2_cp10_sh = mk_cp(&root_v2, &v2_t10, None, 1, now + 150, &t2);
    atomic_replace(&sh_crash.join("trust/.trust-active.2.txt"), &v2_cp10_sh);
    // Replaying seq 2 (or seq 6) must be refused.
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(&sh_fd, 2, &root_v2, &v2_t, None, &v2_cp_s2,)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(&sh_fd, 2, &root_v2, &v2_t6, None, &v2_cp6,)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    // Retrying seq 10 completes forward recovery and cleans up `.trust-prev-targets.2.txt`.
    trust_publish::write_origin_trust_metadata_at(&sh_fd, 2, &root_v2, &v2_t10, None, &v2_cp10_sh)
        .unwrap();
    assert!(!sh_crash.join("trust/.trust-prev-targets.2.txt").exists());
    assert_eq!(
        fs::read(sh_crash.join("trust/targets.txt")).unwrap(),
        v2_t10
    );

    // (f) During unmigrated v2->v3 SignedHead rotation (`.trust-active.2.txt` present,
    // `root.3.txt` exposed), deleting `targets.txt`, forging unsigned high-seq/far-future
    // `targets.txt`, or planting a revoked-v2-key higher-seq `targets.txt` must fail closed.
    let sh_trust_fd = directory(CWD, &sh_crash.join("trust")).unwrap();
    trust_publish::write_or_sync_root_at(&sh_trust_fd, 3, &root_v3, Some(&root_v2), now + 220)
        .unwrap();
    // 1) Deleted `targets.txt` -> refused.
    fs::remove_file(sh_crash.join("trust/targets.txt")).unwrap();
    assert_eq!(
        trust_publish::origin_floor_state(&sh_fd, &root_v3, 11, now + 220)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    // 2) Unsigned / forged `targets.txt` with seq 99 and far-future `issued_at` -> refused.
    let forged_targets = format!(
        "exact-trust-v1:targets\ndomain exact.toolchain\nchannel stable\nsequence 99\nissued_at {}\nexpires_at {}\ntarget aarch64-apple-darwin\ncommit {}\nmanifest_sha256 {}\nmanifest_bytes 1024\ncore_sha256 {}\n---\nsig {} {}\n",
        now + 9_999_999,
        now + 10_086_399,
        "a".repeat(40),
        "b".repeat(64),
        "c".repeat(64),
        "1".repeat(64),
        "2".repeat(128),
    );
    fs::write(sh_crash.join("trust/targets.txt"), &forged_targets).unwrap();
    assert_eq!(
        trust_publish::origin_floor_state(&sh_fd, &root_v3, 11, now + 220)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    // 3) Revoked predecessor (`t2`) signing a higher-seq `targets.txt` (seq 15 > prev_cp 10) -> refused.
    let head15 = sample_head(15, now + 215);
    let (v2_t15_rogue, _) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head15,
        1024,
        None,
        101,
        now + 215,
        &[&t2],
        &[],
    )
    .unwrap();
    fs::write(sh_crash.join("trust/targets.txt"), &v2_t15_rogue).unwrap();
    assert_eq!(
        trust_publish::origin_floor_state(&sh_fd, &root_v3, 11, now + 220)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    // Restoring genuine `v2_t10` lets v3 rotation succeed.
    fs::write(sh_crash.join("trust/targets.txt"), &v2_t10).unwrap();
    let v3_cp_sh = mk_cp(&root_v3, &v3_t, None, 1, now + 220, &t3);
    trust_publish::write_origin_trust_metadata_at(&sh_fd, 3, &root_v3, &v3_t, None, &v3_cp_sh)
        .unwrap();

    // (g) Interrupted target-changing Automated update (targets seq 1 -> 2,
    // `.trust-prev-targets.1.txt` = targets 1, `.trust-active.1.txt` = (2, ts=2),
    // `targets.txt` = targets 2, `timestamp.txt` = ts 1 bound to targets 1) followed
    // immediately by exposing `root.2.txt` with a different timestamp key:
    // - v1 repair is refused as root downgrade,
    // - revoked v1 timestamp with `ts_seq < 2` and `issued_at > prev_cp.time_floor` is refused,
    // - v2 forward repair succeeds preserving targets floor >= 2 and timestamp floor >= 2.
    let target_rot = tmp.path().join("interrupted-target-change-rot");
    fs::create_dir_all(&target_rot).unwrap();
    let tr_fd = directory(CWD, &target_rot).unwrap();
    tr_fd.lock().unwrap();
    trust_publish::write_origin_trust_metadata_at(
        &tr_fd,
        1,
        &root_v1,
        &sh_v1_t1,
        sh_v1_ts1.as_deref(),
        &sh_v1_cp1,
    )
    .unwrap();
    // Simulate interruption during same-root targets 1 -> 2 update AFTER `.trust-prev-targets.1.txt`,
    // `.trust-active.1.txt`, and `targets.txt` (seq 2) updated, BEFORE `timestamp.txt` swapped.
    let (v1_t2, v1_ts2) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head2,
        1024,
        None,
        2,
        now + 115,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let v1_cp2 = mk_cp(&root_v1, &v1_t2, v1_ts2.as_deref(), 1, now + 20, &t1);
    fs::write(
        target_rot.join("trust/.trust-prev-targets.1.txt"),
        &sh_v1_t1,
    )
    .unwrap();
    atomic_replace(&target_rot.join("trust/.trust-active.1.txt"), &v1_cp2);
    atomic_replace(&target_rot.join("trust/targets.txt"), &v1_t2);
    // Expose `root.2.txt` (different timestamp key `ts4`).
    let tr_trust_fd = directory(CWD, &target_rot.join("trust")).unwrap();
    trust_publish::write_or_sync_root_at(&tr_trust_fd, 2, &root_v2_auto, Some(&root_v1), now + 120)
        .unwrap();
    // v1 repair is refused as downgrade.
    assert_eq!(
        trust_publish::write_origin_trust_metadata_at(
            &tr_fd,
            1,
            &root_v1,
            &v1_t2,
            v1_ts2.as_deref(),
            &v1_cp2,
        )
        .unwrap_err()
        .code,
        "toolchain.trust-refused"
    );
    // Revoked v1 timestamp at lower seq (1 < 2) with future `issued_at > cp2.time_floor`
    // must be refused rather than advancing `time_floor`.
    let (_, rogue_future_ts1) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        now + 180,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    atomic_replace(
        &target_rot.join("trust/timestamp.txt"),
        rogue_future_ts1.as_deref().unwrap(),
    );
    assert_eq!(
        trust_publish::origin_floor_state(&tr_fd, &root_v2_auto, 3, now + 180)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    // Restore legitimate pre-interruption `timestamp.txt` (seq 1, issued_at now+20 <= cp2.time_floor).
    atomic_replace(
        &target_rot.join("trust/timestamp.txt"),
        sh_v1_ts1.as_deref().unwrap(),
    );
    let tr_floor = trust_publish::origin_floor_state(&tr_fd, &root_v2_auto, 3, now + 125).unwrap();
    assert_eq!(tr_floor.prior_timestamp_seq_floor, 2);
    assert_eq!(tr_floor.next_timestamp_seq, 3);
    let head3_tr = sample_head(3, now + 125);
    let (v2_t3, v2_ts3) = trust_publish::sign_targets_and_timestamp(
        &root_v2_auto,
        &head3_tr,
        1024,
        None,
        tr_floor.next_timestamp_seq,
        tr_floor.effective_now,
        &[&t2],
        &[&ts4],
    )
    .unwrap();
    let v2_cp3 = mk_cp(
        &root_v2_auto,
        &v2_t3,
        v2_ts3.as_deref(),
        tr_floor.prior_timestamp_seq_floor,
        tr_floor.effective_now,
        &t2,
    );
    trust_publish::write_origin_trust_metadata_at(
        &tr_fd,
        2,
        &root_v2_auto,
        &v2_t3,
        v2_ts3.as_deref(),
        &v2_cp3,
    )
    .unwrap();
    assert!(!target_rot.join("trust/.trust-prev-targets.1.txt").exists());
    assert!(!target_rot.join("trust/.trust-active.1.txt").exists());
    assert!(target_rot.join("trust/.trust-active.2.txt").is_file());

    // (h) Fresh v1 interrupted after `.trust-active.1.txt` and `targets.txt`
    // (before `root.1.txt` is linked) recovers cleanly on retry without losing `.trust-active.1.txt`.
    let fresh_v1_retry = tmp.path().join("fresh-v1-retry");
    fs::create_dir_all(fresh_v1_retry.join("trust")).unwrap();
    let fv1_fd = directory(CWD, &fresh_v1_retry).unwrap();
    fv1_fd.lock().unwrap();
    fs::write(fresh_v1_retry.join("trust/.trust-active.1.txt"), &sh_v1_cp1).unwrap();
    fs::write(fresh_v1_retry.join("trust/targets.txt"), &sh_v1_t1).unwrap();
    trust_publish::write_origin_trust_metadata_at(
        &fv1_fd,
        1,
        &root_v1,
        &sh_v1_t1,
        sh_v1_ts1.as_deref(),
        &sh_v1_cp1,
    )
    .unwrap();
    assert!(fresh_v1_retry.join("trust/root.1.txt").is_file());
    assert!(fresh_v1_retry.join("trust/.trust-active.1.txt").is_file());
}
