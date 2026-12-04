//! Multi-interruption rotation, stale pre-cleanup timestamp snapshot,
//! partial cleanup, and fresh v1 rename-failure recovery tests (LLP 1193 S2).
use exact_toolchain::local::directory;
use exact_toolchain::release::ReleaseTarget;
use exact_toolchain::trust_publish;
use exact_trust::FreshnessPolicy;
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

fn sample_head(sequence: u64, issued_at: u64) -> ReleaseTarget {
    ReleaseTarget {
        sequence,
        issued_at,
        target: "aarch64-apple-darwin".into(),
        commit: format!("{sequence:040x}"),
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

fn atomic_replace(dest: &Path, bytes: &[u8]) {
    let tmp = dest.with_extension("tmp-replace");
    fs::write(&tmp, bytes).unwrap();
    fs::rename(&tmp, dest).unwrap();
}

#[test]
fn double_interruption_during_targets_key_rotation_recovers_forward() {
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
        &[t2_pub],
        &[ts2_pub],
        1,
        1,
        1,
    )
    .unwrap();

    let origin = tmp.path().join("double-interrupt-rot");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();

    let head1 = sample_head(1, now + 10);
    let (v1_t1, v1_ts1) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        now + 10,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let v1_cp1 = mk_cp(&root_v1, &v1_t1, v1_ts1.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &v1_t1,
        v1_ts1.as_deref(),
        &v1_cp1,
    )
    .unwrap();

    // First interruption: v2 exposes root.2.txt, writes `.trust-ts-targets.2.txt` = v1_t1,
    // `.trust-prev-targets.2.txt` = v1_t1, `.trust-active.2.txt` = v2_cp2, swaps `targets.txt`
    // to new-key `v2_t2`, and interrupts BEFORE replacing `timestamp.txt`.
    let head2 = sample_head(2, now + 110);
    let (v2_t2, v2_ts2) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head2,
        1024,
        None,
        2,
        now + 110,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let v2_cp2 = mk_cp(&root_v2, &v2_t2, v2_ts2.as_deref(), 1, now + 10, &t2);
    let trust_fd = directory(CWD, &origin.join("trust")).unwrap();
    trust_publish::write_or_sync_root_at(&trust_fd, 2, &root_v2, Some(&root_v1), now + 110)
        .unwrap();
    fs::write(origin.join("trust/.trust-ts-targets.2.txt"), &v1_t1).unwrap();
    fs::write(origin.join("trust/.trust-prev-targets.2.txt"), &v1_t1).unwrap();
    fs::write(origin.join("trust/.trust-active.2.txt"), &v2_cp2).unwrap();
    atomic_replace(&origin.join("trust/targets.txt"), &v2_t2);

    // Second interruption: retry prepares for v2 seq 3, atomically replaces
    // `.trust-prev-targets.2.txt` with live new-key `v2_t2` (keeping `.trust-ts-targets.2.txt`
    // = `v1_t1`), updates `.trust-active.2.txt` to seq 3, and interrupts BEFORE swapping
    // `targets.txt` or `timestamp.txt`!
    let head3 = sample_head(3, now + 120);
    let (v2_t3, v2_ts3) = trust_publish::sign_targets_and_timestamp(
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
    let v2_cp3 = mk_cp(&root_v2, &v2_t3, v2_ts3.as_deref(), 2, now + 110, &t2);
    atomic_replace(&origin.join("trust/.trust-prev-targets.2.txt"), &v2_t2);
    atomic_replace(&origin.join("trust/.trust-active.2.txt"), &v2_cp3);

    // Third attempt MUST authenticate the new-key `.trust-prev-targets.2.txt` against
    // `active_root` while binding `timestamp.txt` against `.trust-ts-targets.2.txt`,
    // and finish forward recovery cleanly!
    let floor = trust_publish::origin_floor_state(&origin_fd, &root_v2, 3, now + 130).unwrap();
    assert_eq!(floor.prior_timestamp_seq_floor, 3);
    let (_, v2_ts4) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head3,
        1024,
        None,
        floor.next_timestamp_seq,
        floor.effective_now,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let v2_cp4 = mk_cp(
        &root_v2,
        &v2_t3,
        v2_ts4.as_deref(),
        floor.prior_timestamp_seq_floor,
        floor.effective_now,
        &t2,
    );
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        2,
        &root_v2,
        &v2_t3,
        v2_ts4.as_deref(),
        &v2_cp4,
    )
    .unwrap();
    assert!(!origin.join("trust/.trust-prev-targets.2.txt").exists());
    assert!(!origin.join("trust/.trust-ts-targets.2.txt").exists());
    assert!(!origin.join("trust/.trust-active.1.txt").exists());
    assert!(origin.join("trust/.trust-active.2.txt").is_file());
}

#[test]
fn stale_pre_cleanup_ts_snapshot_does_not_block_rotation_and_partial_cleanup_recovers() {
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
    let head1 = sample_head(1, now + 10);
    let head2 = sample_head(2, now + 20);
    let head3 = sample_head(3, now + 120);
    let (t_a, ts_a) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        now + 10,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp_a = mk_cp(&root_v1, &t_a, ts_a.as_deref(), 0, 0, &t1);
    let (t_b, ts_b) = trust_publish::sign_targets_and_timestamp(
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
    let cp_b = mk_cp(&root_v1, &t_b, ts_b.as_deref(), 1, now + 10, &t1);

    // Test ALL three successor rotation variants after a completed same-root A -> B
    // update that crashed BEFORE cleanup (leaving stale `.trust-ts-targets.1.txt` = A
    // and `.trust-prev-targets.1.txt` = A alongside completed B `targets.txt`,
    // `timestamp.txt`, and `.trust-active.1.txt`):
    //   1. Different timestamp key (Automated),
    //   2. Same timestamp key (Automated),
    //   3. SignedHead rotation.
    let cases = [
        (
            "diff-ts-key",
            FreshnessPolicy::Automated {
                max_age_secs: 86_400,
            },
            ts2_pub,
            Some(&ts2),
        ),
        (
            "same-ts-key",
            FreshnessPolicy::Automated {
                max_age_secs: 86_400,
            },
            ts1_pub,
            Some(&ts1),
        ),
        (
            "signed-head",
            FreshnessPolicy::SignedHead {
                max_age_secs: 30 * 86_400,
            },
            ts2_pub,
            None,
        ),
    ];
    for (name, policy, next_ts_pub, next_ts_kp) in cases {
        let root_v2 = trust_publish::rotate_root(
            &root_v1,
            now + 100,
            now + 365 * 86_400,
            policy,
            30 * 86_400,
            &[&r1],
            &[&r2],
            &[t2_pub],
            &[next_ts_pub],
            1,
            1,
            1,
        )
        .unwrap();
        let origin = tmp.path().join(format!("stale-ts-snap-{name}"));
        fs::create_dir_all(&origin).unwrap();
        let origin_fd = directory(CWD, &origin).unwrap();
        origin_fd.lock().unwrap();
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd,
            1,
            &root_v1,
            &t_a,
            ts_a.as_deref(),
            &cp_a,
        )
        .unwrap();
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd,
            1,
            &root_v1,
            &t_b,
            ts_b.as_deref(),
            &cp_b,
        )
        .unwrap();
        // Simulate crash right after `timestamp.txt` switched to B, BEFORE cleanup removed
        // `.trust-ts-targets.1.txt` (= A) and `.trust-prev-targets.1.txt` (= A).
        fs::write(origin.join("trust/.trust-ts-targets.1.txt"), &t_a).unwrap();
        fs::write(origin.join("trust/.trust-prev-targets.1.txt"), &t_a).unwrap();
        // Expose `root.2.txt` (`--trust-rotate-root`).
        let trust_fd = directory(CWD, &origin.join("trust")).unwrap();
        trust_publish::write_or_sync_root_at(&trust_fd, 2, &root_v2, Some(&root_v1), now + 110)
            .unwrap();

        let floor =
            trust_publish::origin_floor_state(&origin_fd, &root_v2, head3.sequence, now + 120)
                .expect(name);
        assert_eq!(floor.prior_timestamp_seq_floor, 2, "{name}");
        let ts_signers: Vec<&Ed25519KeyPair> = next_ts_kp.into_iter().collect();
        let (v2_t3, v2_ts3) = trust_publish::sign_targets_and_timestamp(
            &root_v2,
            &head3,
            1024,
            None,
            floor.next_timestamp_seq,
            floor.effective_now,
            &[&t2],
            &ts_signers,
        )
        .unwrap();
        let v2_cp3 = mk_cp(
            &root_v2,
            &v2_t3,
            v2_ts3.as_deref(),
            floor.prior_timestamp_seq_floor,
            floor.effective_now,
            &t2,
        );
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd,
            2,
            &root_v2,
            &v2_t3,
            v2_ts3.as_deref(),
            &v2_cp3,
        )
        .expect(name);
        assert!(!origin.join("trust/.trust-ts-targets.1.txt").exists());
        assert!(!origin.join("trust/.trust-prev-targets.1.txt").exists());
        assert!(!origin.join("trust/.trust-active.1.txt").exists());
        assert!(origin.join("trust/.trust-active.2.txt").is_file());

        // Partial cleanup resilience: even if obsolete old-key `.trust-prev-targets.2.txt`
        // and `.trust-ts-targets.2.txt` somehow remained on disk after `.trust-active.1.txt`
        // was removed on a completed v2 release, subsequent v2 updates still succeed and reap them!
        fs::write(origin.join("trust/.trust-prev-targets.2.txt"), &t_b).unwrap();
        fs::write(origin.join("trust/.trust-ts-targets.2.txt"), &t_b).unwrap();
        let head4 = sample_head(4, now + 140);
        let floor4 =
            trust_publish::origin_floor_state(&origin_fd, &root_v2, head4.sequence, now + 140)
                .expect(name);
        let (v2_t4, v2_ts4) = trust_publish::sign_targets_and_timestamp(
            &root_v2,
            &head4,
            1024,
            None,
            floor4.next_timestamp_seq,
            floor4.effective_now,
            &[&t2],
            &ts_signers,
        )
        .unwrap();
        let v2_cp4 = mk_cp(
            &root_v2,
            &v2_t4,
            v2_ts4.as_deref(),
            floor4.prior_timestamp_seq_floor,
            floor4.effective_now,
            &t2,
        );
        trust_publish::write_origin_trust_metadata_at(
            &origin_fd,
            2,
            &root_v2,
            &v2_t4,
            v2_ts4.as_deref(),
            &v2_cp4,
        )
        .expect(name);
        assert!(!origin.join("trust/.trust-prev-targets.2.txt").exists());
        assert!(!origin.join("trust/.trust-ts-targets.2.txt").exists());
    }
}

#[test]
fn fresh_v1_targets_rename_failure_preserves_synced_checkpoint_for_forward_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 1_800_000_000u64;
    let (r1, _) = make_key();
    let (t1, t1_pub) = make_key();
    let (ts1, ts1_pub) = make_key();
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
    let head1 = sample_head(1, now + 10);
    let (t1_bytes, ts1_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        now + 10,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1 = mk_cp(&root_v1, &t1_bytes, ts1_bytes.as_deref(), 0, 0, &t1);

    let origin = tmp.path().join("fresh-v1-rename-fail");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();
    let prepared = trust_publish::PreparedOriginTrust::prepare(
        &origin_fd,
        1,
        root_v1.clone(),
        &t1_bytes,
        ts1_bytes.as_deref(),
        &cp1,
    )
    .unwrap();
    // Inject EISDIR on fresh v1 `targets.txt` rename AFTER prepare succeeded.
    fs::create_dir_all(origin.join("trust/targets.txt")).unwrap();
    let err = prepared.install(&origin_fd).unwrap_err();
    assert_eq!(err.code, "toolchain.io");
    assert!(
        err.reason.contains(".trust-active.1.txt is committed"),
        "fresh v1 failure before root exposure should name checkpoint, not root: {}",
        err.reason
    );
    // `.trust-active.1.txt` MUST stay preserved on disk rather than being unlinked!
    assert_eq!(
        fs::read(origin.join("trust/.trust-active.1.txt")).unwrap(),
        cp1
    );
    // Clear injected fault and retry: completes cleanly!
    fs::remove_dir(origin.join("trust/targets.txt")).unwrap();
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &t1_bytes,
        ts1_bytes.as_deref(),
        &cp1,
    )
    .unwrap();
    assert!(origin.join("trust/root.1.txt").is_file());
    assert!(origin.join("trust/targets.txt").is_file());
    assert!(origin.join("trust/timestamp.txt").is_file());
    assert!(origin.join("trust/.trust-active.1.txt").is_file());
}

#[test]
fn stale_ts_snapshot_after_timestamp_only_repair_interruption_does_not_block_rotation() {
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
        now + 2 * 365 * 86_400,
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

    let origin = tmp.path().join("ts-repair-then-rotate");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();

    // Release A (seq 1), then B (seq 2) under v1.
    let head1 = sample_head(1, now + 10);
    let (t1_a, ts1_a) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        now + 10,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1_a = mk_cp(&root_v1, &t1_a, ts1_a.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &t1_a,
        ts1_a.as_deref(),
        &cp1_a,
    )
    .unwrap();

    let head2 = sample_head(2, now + 20);
    let (t1_b, ts1_b) = trust_publish::sign_targets_and_timestamp(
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
    let cp1_b = mk_cp(&root_v1, &t1_b, ts1_b.as_deref(), 1, now + 10, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &t1_b,
        ts1_b.as_deref(),
        &cp1_b,
    )
    .unwrap();

    // Simulate interruption of B before cleanup (stale `.trust-ts-targets.1.txt` = A)
    // followed by a timestamp-only repair of B whose checkpoint advanced to ts_seq=3
    // before `timestamp.txt` was replaced (still ts_seq=2, bound to live `targets.txt` B).
    let (_, ts1_b_repaired) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head2,
        1024,
        None,
        3,
        now + 40,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1_b_repaired = mk_cp(&root_v1, &t1_b, ts1_b_repaired.as_deref(), 2, now + 20, &t1);
    fs::write(origin.join("trust/.trust-prev-targets.1.txt"), &t1_a).unwrap();
    fs::write(origin.join("trust/.trust-ts-targets.1.txt"), &t1_a).unwrap();
    fs::write(origin.join("trust/.trust-active.1.txt"), &cp1_b_repaired).unwrap();
    // Expose root v2 with a different timestamp key: rotation must succeed using
    // live `targets.txt` (B) to authenticate `timestamp.txt` (B), ignoring stale A.
    fs::write(origin.join("trust/root.2.txt"), &root_v2).unwrap();

    let (next_ts, next_now) =
        trust_publish::next_timestamp_floor(&origin_fd, &root_v2, head2.sequence, now + 110)
            .unwrap();
    assert_eq!(next_ts, 4);
    let head3 = sample_head(3, next_now);
    let (t2_c, ts2_c) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head3,
        1024,
        None,
        next_ts,
        next_now,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let cp2_c = mk_cp(&root_v2, &t2_c, ts2_c.as_deref(), 3, next_now, &t2);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        2,
        &root_v2,
        &t2_c,
        ts2_c.as_deref(),
        &cp2_c,
    )
    .unwrap();
    assert!(!origin.join("trust/.trust-active.1.txt").exists());
    assert!(!origin.join("trust/.trust-ts-targets.1.txt").exists());
}

#[test]
fn retry_after_partial_cleanup_with_active_signed_ts_snapshot_recovers_and_rotates() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 1_800_000_000u64;
    let (r1, _) = make_key();
    let (r2, _) = make_key();
    let (r3, _) = make_key();
    let (t1, t1_pub) = make_key();
    let (t2, t2_pub) = make_key();
    let (t3, t3_pub) = make_key();
    let (ts1, ts1_pub) = make_key();
    let (ts2, ts2_pub) = make_key();
    let (ts3, ts3_pub) = make_key();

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
        now + 50,
        now + 2 * 365 * 86_400,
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
    let root_v3 = trust_publish::rotate_root(
        &root_v2,
        now + 200,
        now + 3 * 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r2],
        &[&r3],
        &[t3_pub],
        &[ts3_pub],
        1,
        1,
        1,
    )
    .unwrap();

    let origin = tmp.path().join("partial-cleanup-active-ts-snap");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();

    let head1 = sample_head(1, now + 10);
    let (t1_bytes, ts1_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        now + 10,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1 = mk_cp(&root_v1, &t1_bytes, ts1_bytes.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &t1_bytes,
        ts1_bytes.as_deref(),
        &cp1,
    )
    .unwrap();

    // Rotate automated v1 -> v2 with different targets/timestamp keys.
    let head2 = sample_head(2, now + 60);
    let (t2_bytes, ts2_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head2,
        1024,
        None,
        2,
        now + 60,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let cp2 = mk_cp(&root_v2, &t2_bytes, ts2_bytes.as_deref(), 1, now + 10, &t2);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        2,
        &root_v2,
        &t2_bytes,
        ts2_bytes.as_deref(),
        &cp2,
    )
    .unwrap();

    // Simulate cleanup interrupted between Phase 1 (snapshots deleted) and Phase 2
    // (`.trust-active.1.txt` still present), followed by a retry under v2 that wrote
    // v2-signed `.trust-ts-targets.2.txt` and `.trust-prev-targets.2.txt` and crashed
    // before cleanup finished.
    fs::write(origin.join("trust/.trust-active.1.txt"), &cp1).unwrap();
    fs::write(origin.join("trust/.trust-ts-targets.2.txt"), &t2_bytes).unwrap();
    fs::write(origin.join("trust/.trust-prev-targets.2.txt"), &t2_bytes).unwrap();

    let (next_ts, next_now) =
        trust_publish::next_timestamp_floor(&origin_fd, &root_v2, head2.sequence, now + 100)
            .unwrap();
    assert_eq!(next_ts, 3);
    let head3 = sample_head(3, next_now);
    let (t2_3, ts2_3) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head3,
        1024,
        None,
        next_ts,
        next_now,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let cp2_3 = mk_cp(&root_v2, &t2_3, ts2_3.as_deref(), 2, next_now, &t2);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        2,
        &root_v2,
        &t2_3,
        ts2_3.as_deref(),
        &cp2_3,
    )
    .unwrap();
    assert!(!origin.join("trust/.trust-active.1.txt").exists());
    assert!(!origin.join("trust/.trust-ts-targets.2.txt").exists());

    // Also verify stale v1 `.trust-ts-targets.2.txt` left before Phase 1 cleanup is
    // atomically refreshed on a v2 retry so a subsequent interrupted target swap +
    // immediate v2 -> v3 rotation keeps valid v2 timestamp binding.
    fs::write(origin.join("trust/.trust-active.1.txt"), &cp1).unwrap();
    fs::write(origin.join("trust/.trust-ts-targets.2.txt"), &t1_bytes).unwrap();
    let head4 = sample_head(4, now + 150);
    let (t2_4, ts2_4) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head4,
        1024,
        None,
        4,
        now + 150,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let cp2_4 = mk_cp(&root_v2, &t2_4, ts2_4.as_deref(), 3, now + 150, &t2);
    // Inject failure on `timestamp.txt` rename so `targets.txt` becomes `t2_4` while
    // `timestamp.txt` remains `ts2_3` (bound to `t2_3`), verifying `.trust-ts-targets.2.txt`
    // was atomically updated from stale `t1_bytes` to `t2_3`.
    let prepared = trust_publish::PreparedOriginTrust::prepare(
        &origin_fd,
        2,
        root_v2.clone(),
        &t2_4,
        ts2_4.as_deref(),
        &cp2_4,
    )
    .unwrap();
    fs::remove_file(origin.join("trust/timestamp.txt")).unwrap();
    fs::create_dir(origin.join("trust/timestamp.txt")).unwrap();
    assert_eq!(
        prepared.install(&origin_fd).unwrap_err().code,
        "toolchain.io"
    );
    fs::remove_dir(origin.join("trust/timestamp.txt")).unwrap();
    fs::write(
        origin.join("trust/timestamp.txt"),
        ts2_3.as_deref().unwrap(),
    )
    .unwrap();
    assert_eq!(
        fs::read(origin.join("trust/.trust-ts-targets.2.txt")).unwrap(),
        t2_3
    );

    // Rotate immediately to v3: v3 must authenticate `ts2_3` via refreshed `.trust-ts-targets.2.txt`.
    let (v3_ts_seq, v3_now) =
        trust_publish::next_timestamp_floor(&origin_fd, &root_v3, head4.sequence, now + 220)
            .unwrap();
    assert_eq!(v3_ts_seq, 5);
    let head5 = sample_head(5, v3_now);
    let (t3_5, ts3_5) = trust_publish::sign_targets_and_timestamp(
        &root_v3,
        &head5,
        1024,
        None,
        v3_ts_seq,
        v3_now,
        &[&t3],
        &[&ts3],
    )
    .unwrap();
    let cp3_5 = mk_cp(&root_v3, &t3_5, ts3_5.as_deref(), 4, v3_now, &t3);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        3,
        &root_v3,
        &t3_5,
        ts3_5.as_deref(),
        &cp3_5,
    )
    .unwrap();
    assert!(!origin.join("trust/.trust-active.2.txt").exists());
    assert!(!origin.join("trust/.trust-active.1.txt").exists());
    assert!(!origin.join("trust/.trust-ts-targets.2.txt").exists());
}

#[test]
fn stacked_root_rotation_without_intervening_migration_is_refused_before_exposure() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 1_800_000_000u64;
    let (r1, _) = make_key();
    let (r2, _) = make_key();
    let (r3, _) = make_key();
    let (t1, t1_pub) = make_key();
    let (t2, t2_pub) = make_key();
    let (_t3, t3_pub) = make_key();
    let (ts1, ts1_pub) = make_key();
    let (ts2, ts2_pub) = make_key();
    let (_ts3, ts3_pub) = make_key();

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
        now + 50,
        now + 2 * 365 * 86_400,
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
    let root_v3 = trust_publish::rotate_root(
        &root_v2,
        now + 100,
        now + 3 * 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r2],
        &[&r3],
        &[t3_pub],
        &[ts3_pub],
        1,
        1,
        1,
    )
    .unwrap();

    // 1. Standalone offline root-staging directory (no live metadata) allows staging v1 -> v2 -> v3.
    let staging = tmp.path().join("offline-roots");
    fs::create_dir_all(&staging).unwrap();
    let staging_fd = directory(CWD, &staging).unwrap();
    trust_publish::write_or_sync_root_at(&staging_fd, 1, &root_v1, None, now).unwrap();
    trust_publish::write_or_sync_root_at(&staging_fd, 2, &root_v2, Some(&root_v1), now + 50)
        .unwrap();
    trust_publish::write_or_sync_root_at(&staging_fd, 3, &root_v3, Some(&root_v2), now + 100)
        .unwrap();

    // 2. Live origin published under v1: exposing v2 succeeds, but immediately exposing
    // v3 without publishing v2 metadata must refuse BEFORE writing root.3.txt.
    let origin = tmp.path().join("live-stacked-rotation");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();
    let head1 = sample_head(1, now + 10);
    let (t1_bytes, ts1_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        1,
        now + 10,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1 = mk_cp(&root_v1, &t1_bytes, ts1_bytes.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &t1_bytes,
        ts1_bytes.as_deref(),
        &cp1,
    )
    .unwrap();

    let trust_fd = directory(CWD, &origin.join("trust")).unwrap();
    trust_publish::write_or_sync_root_at(&trust_fd, 2, &root_v2, Some(&root_v1), now + 50).unwrap();
    assert_eq!(
        trust_publish::write_or_sync_root_at(&trust_fd, 3, &root_v3, Some(&root_v2), now + 100)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );
    assert!(
        !origin.join("trust/root.3.txt").exists(),
        "root.3.txt must not be exposed when v2 has not migrated"
    );

    // Completing v2 publication succeeds because root.3.txt was never exposed.
    let head2 = sample_head(2, now + 80);
    let (t2_bytes, ts2_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head2,
        1024,
        None,
        2,
        now + 80,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let cp2 = mk_cp(&root_v2, &t2_bytes, ts2_bytes.as_deref(), 1, now + 10, &t2);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        2,
        &root_v2,
        &t2_bytes,
        ts2_bytes.as_deref(),
        &cp2,
    )
    .unwrap();

    // Once v2 migration completes, exposing root.3.txt succeeds.
    trust_publish::write_or_sync_root_at(&trust_fd, 3, &root_v3, Some(&root_v2), now + 100)
        .unwrap();
    assert!(origin.join("trust/root.3.txt").is_file());
}

#[test]
fn backward_clock_recovery_with_changed_timestamp_key_recovers_floor() {
    let tmp = tempfile::tempdir().unwrap();
    let t0 = 1_800_000_000u64;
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
        t0 + 7200,
        t0 + 2 * 365 * 86_400,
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

    let origin = tmp.path().join("backward-clock-rotation");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();

    // Publish head at T, then refresh its timestamp at T+7200.
    let head1 = sample_head(1, t0 + 10);
    let (t1_bytes, ts1_a) = trust_publish::sign_targets_and_timestamp(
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
    let cp1_a = mk_cp(&root_v1, &t1_bytes, ts1_a.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &t1_bytes,
        ts1_a.as_deref(),
        &cp1_a,
    )
    .unwrap();

    let (_, ts1_b) = trust_publish::sign_targets_and_timestamp(
        &root_v1,
        &head1,
        1024,
        None,
        2,
        t0 + 7200,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1_b = mk_cp(&root_v1, &t1_bytes, ts1_b.as_deref(), 1, t0 + 10, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &t1_bytes,
        ts1_b.as_deref(),
        &cp1_b,
    )
    .unwrap();

    // Expose root v2 with a different timestamp key (`ts2`), then step clock BACK to T+3600.
    let trust_fd = directory(CWD, &origin.join("trust")).unwrap();
    trust_publish::write_or_sync_root_at(&trust_fd, 2, &root_v2, Some(&root_v1), t0 + 7200)
        .unwrap();

    let floor =
        trust_publish::origin_floor_state(&origin_fd, &root_v2, head1.sequence, t0 + 3600).unwrap();
    assert_eq!(floor.prior_timestamp_seq_floor, 2);
    assert_eq!(floor.next_timestamp_seq, 3);
    assert_eq!(floor.effective_now, t0 + 7200);

    // Repairing `head1` (unchanged targets seq 1, refreshed timestamp under `ts2`) recovers cleanly.
    let (t2_bytes, ts2_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head1,
        1024,
        None,
        floor.next_timestamp_seq,
        floor.effective_now,
        &[&t1],
        &[&ts2],
    )
    .unwrap();
    assert_eq!(t2_bytes, t1_bytes);
    let cp2 = mk_cp(
        &root_v2,
        &t2_bytes,
        ts2_bytes.as_deref(),
        floor.prior_timestamp_seq_floor,
        floor.effective_now,
        &t1,
    );
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        2,
        &root_v2,
        &t2_bytes,
        ts2_bytes.as_deref(),
        &cp2,
    )
    .unwrap();
    assert!(!origin.join("trust/.trust-active.1.txt").exists());
    assert!(origin.join("trust/.trust-active.2.txt").is_file());

    // Also verify rotating both targets (`t2`) and timestamp (`ts2`) on a new head2
    // under a backward clock succeeds cleanly and verifies end-to-end.
    let (r3, _) = make_key();
    let root_v3 = trust_publish::rotate_root(
        &root_v2,
        t0 + 3600,
        t0 + 7200 + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: 86_400,
        },
        30 * 86_400,
        &[&r2],
        &[&r3],
        &[t2_pub],
        &[ts2_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let (_, r3_meta) = exact_trust::parse_root(&root_v3).unwrap();
    assert_eq!(r3_meta.issued_at, t0 + 7200);
    trust_publish::write_or_sync_root_at(&trust_fd, 3, &root_v3, Some(&root_v2), t0 + 3600)
        .unwrap();
    let floor3 = trust_publish::origin_floor_state(&origin_fd, &root_v3, 2, t0 + 3600).unwrap();
    assert_eq!(floor3.effective_now, t0 + 7200);
    let head2 = sample_head(2, floor3.effective_now);
    let (t3_bytes, ts3_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v3,
        &head2,
        1024,
        None,
        floor3.next_timestamp_seq,
        floor3.effective_now,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let cp3 = mk_cp(
        &root_v3,
        &t3_bytes,
        ts3_bytes.as_deref(),
        floor3.prior_timestamp_seq_floor,
        floor3.effective_now,
        &t2,
    );
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        3,
        &root_v3,
        &t3_bytes,
        ts3_bytes.as_deref(),
        &cp3,
    )
    .unwrap();
    assert!(!origin.join("trust/.trust-active.2.txt").exists());
    assert!(origin.join("trust/.trust-active.3.txt").is_file());
}

#[test]
fn backward_clock_recovery_honors_exposed_root_issued_at_without_ts_refresh() {
    let tmp = tempfile::tempdir().unwrap();
    let t0 = 1_800_000_000u64;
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
    // Expose root v2 at T+7200 WITHOUT refreshing v1's timestamp.
    let root_v2 = trust_publish::rotate_root(
        &root_v1,
        t0 + 7200,
        t0 + 2 * 365 * 86_400,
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

    let origin = tmp.path().join("backward-clock-exposed-root");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();

    let head1 = sample_head(1, t0 + 10);
    let (t1_bytes, ts1_bytes) = trust_publish::sign_targets_and_timestamp(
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
    let cp1 = mk_cp(&root_v1, &t1_bytes, ts1_bytes.as_deref(), 0, 0, &t1);
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        1,
        &root_v1,
        &t1_bytes,
        ts1_bytes.as_deref(),
        &cp1,
    )
    .unwrap();

    let trust_fd = directory(CWD, &origin.join("trust")).unwrap();
    trust_publish::write_or_sync_root_at(&trust_fd, 2, &root_v2, Some(&root_v1), t0 + 7200)
        .unwrap();

    // Move wall clock back to T+3600 (more than CLOCK_SKEW_SECS before root_v2.issued_at).
    let floor =
        trust_publish::origin_floor_state(&origin_fd, &root_v2, head1.sequence, t0 + 3600).unwrap();
    assert_eq!(floor.effective_now, t0 + 7200);
    assert_eq!(floor.next_timestamp_seq, 2);

    // Self-verification of exposed root v2 at `floor.effective_now` MUST succeed.
    exact_trust::verify_root_self_signature(
        &root_v2,
        Some(floor.effective_now),
        &exact_trust::RingEd25519Verifier,
        exact_trust::VerifierPolicy::default(),
    )
    .unwrap();

    // Publish head2 cleanly at `floor.effective_now`.
    let head2 = sample_head(2, floor.effective_now);
    let (t2_bytes, ts2_bytes) = trust_publish::sign_targets_and_timestamp(
        &root_v2,
        &head2,
        1024,
        None,
        floor.next_timestamp_seq,
        floor.effective_now,
        &[&t2],
        &[&ts2],
    )
    .unwrap();
    let cp2 = mk_cp(
        &root_v2,
        &t2_bytes,
        ts2_bytes.as_deref(),
        floor.prior_timestamp_seq_floor,
        floor.effective_now,
        &t2,
    );
    trust_publish::write_origin_trust_metadata_at(
        &origin_fd,
        2,
        &root_v2,
        &t2_bytes,
        ts2_bytes.as_deref(),
        &cp2,
    )
    .unwrap();
    assert!(!origin.join("trust/.trust-active.1.txt").exists());
    assert!(origin.join("trust/.trust-active.2.txt").is_file());
}
