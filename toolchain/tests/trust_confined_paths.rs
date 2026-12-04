//! Confined destination and symlink-ancestor refusal tests for origin trust
//! metadata installation (LLP 1193 S2).
use exact_toolchain::{local::directory, release::ReleaseTarget, trust_publish};
use exact_trust::FreshnessPolicy;
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use rustix::fs::CWD;
use std::fs;

fn make_key() -> (Ed25519KeyPair, [u8; 32]) {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let pub32: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
    (kp, pub32)
}

fn sample_head(seq: u64, issued_at: u64) -> ReleaseTarget {
    ReleaseTarget {
        sequence: seq,
        issued_at,
        target: "aarch64-apple-darwin".into(),
        commit: format!("{seq:040x}"),
        record_sha256: "b".repeat(64),
        core_sha256: "c".repeat(64),
    }
}

#[test]
fn confined_origin_destinations_and_symlink_ancestors_refuse() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 1_800_000_000u64;
    let (r1, _) = make_key();
    let (t1, t1_pub) = make_key();
    let (ts1, ts1_pub) = make_key();
    let root1 = trust_publish::init_root(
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
    let head = sample_head(1, now);
    let (targets1, ts_bytes1) = trust_publish::sign_targets_and_timestamp(
        &root1,
        &head,
        512,
        None,
        1,
        now,
        &[&t1],
        &[&ts1],
    )
    .unwrap();
    let cp1 = trust_publish::sign_origin_checkpoint(
        &root1,
        &targets1,
        ts_bytes1.as_deref(),
        0,
        0,
        &[&t1],
    )
    .unwrap();

    // Non-directory `origin/trust` must refuse before head exposure.
    let bad_origin = tmp.path().join("bad-origin");
    fs::create_dir_all(&bad_origin).unwrap();
    fs::write(bad_origin.join("trust"), b"not-a-dir").unwrap();
    let bad_fd = directory(CWD, &bad_origin).unwrap();
    assert_eq!(
        trust_publish::PreparedOriginTrust::prepare(
            &bad_fd,
            1,
            root1.clone(),
            &targets1,
            ts_bytes1.as_deref(),
            &cp1,
        )
        .err()
        .expect("regular file trust destination must refuse")
        .code,
        "toolchain.origin-invalid"
    );

    // Non-regular targets.txt or timestamp.txt destinations must refuse during preparation.
    let dir_dest_origin = tmp.path().join("dir-dest-origin");
    fs::create_dir_all(dir_dest_origin.join("trust/targets.txt")).unwrap();
    let dir_dest_fd = directory(CWD, &dir_dest_origin).unwrap();
    assert_eq!(
        trust_publish::PreparedOriginTrust::prepare(
            &dir_dest_fd,
            1,
            root1.clone(),
            &targets1,
            ts_bytes1.as_deref(),
            &cp1,
        )
        .err()
        .expect("directory at targets.txt must refuse")
        .code,
        "toolchain.origin-invalid"
    );
    fs::remove_dir(dir_dest_origin.join("trust/targets.txt")).unwrap();
    fs::create_dir_all(dir_dest_origin.join("trust/timestamp.txt")).unwrap();
    assert_eq!(
        trust_publish::PreparedOriginTrust::prepare(
            &dir_dest_fd,
            1,
            root1.clone(),
            &targets1,
            ts_bytes1.as_deref(),
            &cp1,
        )
        .err()
        .expect("directory at timestamp.txt must refuse")
        .code,
        "toolchain.origin-invalid"
    );

    // Symlinked ancestor must refuse before creating subdirectories outside target.
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let link = tmp.path().join("sym-ancestor");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert_eq!(
        trust_publish::ensure_directory_confined(&link.join("nested"))
            .unwrap_err()
            .code,
        "toolchain.origin-invalid"
    );
    assert!(!outside.join("nested").exists());
}
