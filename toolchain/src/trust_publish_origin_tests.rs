use super::*;
use crate::release::ReleaseTarget;
use crate::trust_publish::{init_root, sign_origin_checkpoint, sign_targets_and_timestamp};
use exact_trust::FreshnessPolicy;
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustix::fs::CWD;
use std::fs;

#[test]
fn checkpoint_fsync_failure_after_rename_preserves_forward_recovery_and_refuses_rollback() {
    let tmp = tempfile::tempdir().unwrap();
    let origin = tmp.path().join("origin");
    fs::create_dir_all(&origin).unwrap();
    let origin_fd = directory(CWD, &origin).unwrap();
    origin_fd.lock().unwrap();
    let rng = SystemRandom::new();
    let mk = || {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pub32: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
        (kp, pub32)
    };
    let (r1, _) = mk();
    let (t1, t1_pub) = mk();
    let (ts1, ts1_pub) = mk();
    let now = 1_800_000_000u64;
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
        &[t1_pub],
        &[ts1_pub],
        1,
        1,
        1,
    )
    .unwrap();
    let mk_head = |seq: u64, issued_at: u64| ReleaseTarget {
        sequence: seq,
        issued_at,
        target: "aarch64-apple-darwin".into(),
        commit: format!("{seq:040x}"),
        record_sha256: "b".repeat(64),
        core_sha256: "c".repeat(64),
    };
    let head1 = mk_head(1, now + 10);
    let (t_seq1, ts_seq1) =
        sign_targets_and_timestamp(&root1, &head1, 1024, None, 1, now + 10, &[&t1], &[&ts1])
            .unwrap();
    let cp1 = sign_origin_checkpoint(&root1, &t_seq1, ts_seq1.as_deref(), 0, 0, &[&t1]).unwrap();
    write_origin_trust_metadata_at(&origin_fd, 1, &root1, &t_seq1, ts_seq1.as_deref(), &cp1)
        .unwrap();

    // Advance to targets seq 2 / ts seq 2, injecting a `sync_after_replace`
    // failure immediately after `.trust-active.1.txt` rename succeeds.
    let head2 = mk_head(2, now + 20);
    let (t_seq2, ts_seq2) =
        sign_targets_and_timestamp(&root1, &head2, 1024, None, 2, now + 20, &[&t1], &[&ts1])
            .unwrap();
    let cp2 =
        sign_origin_checkpoint(&root1, &t_seq2, ts_seq2.as_deref(), 1, now + 10, &[&t1]).unwrap();
    let prepared2 = PreparedOriginTrust::prepare(
        &origin_fd,
        1,
        root1.clone(),
        &t_seq2,
        ts_seq2.as_deref(),
        &cp2,
    )
    .unwrap();
    let mut injected = false;
    let err = prepared2
        .install_with_sync_hook(&origin_fd, |dir, obj| {
            if obj == ".trust-active.1.txt" {
                injected = true;
                return Err(refuse(
                    "toolchain.durability-uncertain",
                    "injected checkpoint fsync failure",
                ));
            }
            sync_after_replace(dir, obj)
        })
        .unwrap_err();
    assert!(injected);
    assert_eq!(err.code, "toolchain.io");
    // Checkpoint is already at seq 2 while `targets.txt` remained at seq 1
    // (with `.trust-prev-targets.1.txt` preserving seq 1).
    assert_eq!(
        fs::read(origin.join("trust/.trust-active.1.txt")).unwrap(),
        cp2
    );
    assert_eq!(fs::read(origin.join("trust/targets.txt")).unwrap(), t_seq1);
    assert!(origin.join("trust/.trust-prev-targets.1.txt").is_file());

    // Attempting to roll back to targets seq 1 / ts seq 1 must be refused.
    assert_eq!(
        write_origin_trust_metadata_at(&origin_fd, 1, &root1, &t_seq1, ts_seq1.as_deref(), &cp1)
            .unwrap_err()
            .code,
        "toolchain.trust-refused"
    );

    // Retrying seq 2 (exact same targets/timestamp) recovers forward cleanly.
    write_origin_trust_metadata_at(&origin_fd, 1, &root1, &t_seq2, ts_seq2.as_deref(), &cp2)
        .unwrap();
    assert_eq!(fs::read(origin.join("trust/targets.txt")).unwrap(), t_seq2);
    assert_eq!(
        fs::read(origin.join("trust/timestamp.txt")).unwrap(),
        ts_seq2.as_deref().unwrap()
    );
    assert!(!origin.join("trust/.trust-prev-targets.1.txt").exists());
}
