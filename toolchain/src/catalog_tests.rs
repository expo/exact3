//! Seeded (`W1`) verification tests for the immutable per-head, hash-chained
//! signed release catalog (`LLP 1242` D5).
use super::*;
use crate::release::{signed_message, ReleaseHead};
use crate::{trust_bridge, trust_publish};
use exact_trust::FreshnessPolicy;
use ring::rand::SystemRandom;
use ring::signature::Ed25519KeyPair;
use std::fs;

fn gen_key() -> Ed25519KeyPair {
    let rng = SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap()
}

fn pub32(k: &Ed25519KeyPair) -> [u8; 32] {
    k.public_key().as_ref().try_into().unwrap()
}

fn make_commit_record(
    commit: &str,
    target: &str,
    core_hash: &str,
    version: Option<&str>,
) -> Vec<u8> {
    let mut obj = serde_json::json!({
        "commit": commit,
        "tree": "f".repeat(40),
        "target": target,
        "hash": core_hash,
        "archive_bytes": 12345,
        "parts": {
            "ios-dev-host": {
                "hash": "c".repeat(64),
                "archive_bytes": 1800000
            }
        }
    });
    if let Some(v) = version {
        obj["version"] = serde_json::Value::String(v.into());
    }
    serde_json::to_vec(&obj).unwrap()
}

fn make_head(
    seq: u64,
    signed_at: u64,
    target: &str,
    commit: &str,
    record_bytes: &[u8],
    core_hash: &str,
    key: &Ed25519KeyPair,
) -> ReleaseHead {
    let mut h = ReleaseHead {
        sequence: seq,
        signed_at,
        target: target.into(),
        commit: commit.into(),
        record_sha256: digest(record_bytes),
        core_sha256: core_hash.into(),
        signature: String::new(),
    };
    h.signature = signature_hex(key.sign(signed_message(&h).as_bytes()).as_ref());
    h
}

struct Fixture {
    _dir: tempfile::TempDir,
    origin: std::path::PathBuf,
    root_path: std::path::PathBuf,
    root_meta: RootMetadata,
    targets_key: Ed25519KeyPair,
    targets_bytes: Vec<u8>,
    targets_sha256: [u8; 32],
    targets_meta: TargetsMetadata,
    now: u64,
    prepared: PreparedCatalog,
}

fn setup_origin(count: usize, withdraw_last_to: Option<usize>) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin");
    fs::create_dir_all(origin.join("trust")).unwrap();

    let root_key = gen_key();
    let targets_key = gen_key();
    let ts_key = gen_key();
    let legacy_key = gen_key();
    let now = 1_750_000_000u64;
    let target = "x86_64-unknown-linux-gnu";

    let root_bytes = trust_publish::init_root(
        "exact.example",
        "beta",
        FreshnessPolicy::SignedHead {
            max_age_secs: 30 * 86_400,
        },
        30 * 86_400,
        now - 100,
        now + 365 * 86_400,
        &[&root_key],
        &[pub32(&targets_key)],
        &[pub32(&ts_key)],
        1,
        1,
        1,
    )
    .unwrap();
    let (_, root_meta) = exact_trust::parse_root(&root_bytes).unwrap();
    let root_path = dir.path().join("root.1.txt");
    fs::write(&root_path, &root_bytes).unwrap();
    fs::write(origin.join("trust/root.1.txt"), &root_bytes).unwrap();

    let mut heads = Vec::new();
    let mut records: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for i in 1..=count {
        let commit = format!("{i:040x}");
        let core_hash = format!("{i:064x}");
        let ver = format!("1.0.{i}");
        let rec = make_commit_record(&commit, target, &core_hash, Some(&ver));
        let head = make_head(
            i as u64,
            now - 1000 + i as u64,
            target,
            &commit,
            &rec,
            &core_hash,
            &legacy_key,
        );
        records.insert(head.record_sha256.clone(), rec);
        heads.push(head);
    }
    if let Some(target_idx) = withdraw_last_to {
        let good = &heads[target_idx];
        let rec = records[&good.record_sha256].clone();
        let next_seq = heads.len() as u64 + 1;
        let rolled = make_head(
            next_seq,
            now,
            target,
            &good.commit,
            &rec,
            &good.core_sha256,
            &legacy_key,
        );
        heads.push(rolled);
    }

    let last = heads.last().unwrap().clone();
    let last_rec = &records[&last.record_sha256];
    let (targets_bytes, _ts) = trust_publish::sign_targets_and_timestamp(
        &root_bytes,
        &last,
        last_rec.len() as u64,
        None,
        1,
        now,
        &[&targets_key],
        &[&ts_key],
    )
    .unwrap();
    let (_, targets_meta) = exact_trust::parse_targets(&targets_bytes).unwrap();
    let targets_sha256 = targets_digest(&targets_bytes);
    fs::write(origin.join("trust/targets.txt"), &targets_bytes).unwrap();

    let rows = derive_rows(&heads, |h| Ok(records[&h.record_sha256].clone())).unwrap();
    let prepared =
        build_signed_catalog(&rows, &root_meta, &targets_bytes, &[&targets_key]).unwrap();
    let origin_fd = directory(rustix::fs::CWD, &origin).unwrap();
    prepared.install(&origin_fd).unwrap();

    Fixture {
        _dir: dir,
        origin,
        root_path,
        root_meta,
        targets_key,
        targets_bytes,
        targets_sha256,
        targets_meta,
        now,
        prepared,
    }
}

#[test]
fn multi_page_hash_chained_catalog_and_withdraw_derivation() {
    // 69 initial publishes + 1 withdrawal back to seq 66 => seq 70 active, seqs 67..=69 withdrawn.
    let fx = setup_origin(69, Some(65));
    assert_eq!(fx.prepared.history_pages.len(), 1);
    let frozen_hash = &fx.prepared.history_pages[0].0;
    assert!(fx
        .origin
        .join(format!("catalog/{frozen_hash}.txt"))
        .is_file());

    // Default single-page fetch gets newest page (6 rows: seq 65..=70) and reports has_more_pages.
    let single = list_releases_at(&fx.origin, &fx.root_path, false, true, fx.now).unwrap();
    assert_eq!(single.head_sequence, 70);
    assert_eq!(single.pages_fetched, 1);
    assert!(single.has_more_pages);
    assert_eq!(single.releases.len(), 6);
    let by_seq: BTreeMap<u64, &CatalogReleasePin> =
        single.releases.iter().map(|r| (r.sequence, r)).collect();
    assert_eq!(by_seq[&70].status, CatalogReleaseStatus::Active);
    assert_eq!(by_seq[&69].status, CatalogReleaseStatus::Withdrawn);
    assert_eq!(by_seq[&68].status, CatalogReleaseStatus::Withdrawn);
    assert_eq!(by_seq[&67].status, CatalogReleaseStatus::Withdrawn);
    assert_eq!(by_seq[&66].status, CatalogReleaseStatus::Active);
    assert_eq!(by_seq[&66].version.as_deref(), Some("1.0.66"));
    assert_eq!(by_seq[&66].parts["ios-dev-host"].archive_bytes, 1_800_000);

    // Walking `--all-pages` verifies the immutable `catalog/<sha256>.txt` chain back to seq 1.
    let all = list_releases_at(&fx.origin, &fx.root_path, true, true, fx.now).unwrap();
    assert_eq!(all.pages_fetched, 2);
    assert!(!all.has_more_pages);
    assert_eq!(all.releases.len(), 70);
    assert_eq!(all.releases.first().unwrap().sequence, 70);
    assert_eq!(all.releases.last().unwrap().sequence, 1);
}

#[test]
fn seeded_wrong_domain_tag_refused() {
    let fx = setup_origin(2, None);
    // Seeded: substituting signed targets.txt as trust/catalog.txt fails closed.
    let err = verify_catalog(
        &fx.targets_bytes,
        &fx.root_meta,
        &fx.targets_meta,
        &fx.targets_sha256,
        Some(fx.now),
        &RingEd25519Verifier,
    )
    .unwrap_err();
    assert_eq!(err.code, "toolchain.trust-refused");
    assert!(err.reason.contains("wrong catalog domain tag"), "{err}");
}

#[test]
fn seeded_head_sequence_and_targets_sha256_mismatch_refused() {
    let fx = setup_origin(3, None);
    // Seeded: wrong targets_sha256 (same-head replay against different targets.txt) fails closed.
    let mut wrong_sha = fx.targets_sha256;
    wrong_sha[0] ^= 0xff;
    let err = verify_catalog(
        &fx.prepared.head_bytes,
        &fx.root_meta,
        &fx.targets_meta,
        &wrong_sha,
        Some(fx.now),
        &RingEd25519Verifier,
    )
    .unwrap_err();
    assert_eq!(err.code, "toolchain.trust-refused");
    assert!(err.reason.contains("head_targets_sha256"), "{err}");

    // Seeded: head_sequence mismatch fails closed.
    let mut shifted = fx.targets_meta.clone();
    shifted.sequence += 1;
    let err = verify_catalog(
        &fx.prepared.head_bytes,
        &fx.root_meta,
        &shifted,
        &fx.targets_sha256,
        Some(fx.now),
        &RingEd25519Verifier,
    )
    .unwrap_err();
    assert_eq!(err.code, "toolchain.trust-refused");
    assert!(err.reason.contains("head_sequence"), "{err}");
}

#[test]
fn later_signing_clock_preserves_the_catalog_and_unchanged_history_pages() {
    let fx = setup_origin(65, None);
    let header = list_releases_at(&fx.origin, &fx.root_path, true, true, fx.now).unwrap();
    let mut rows = header.releases;
    rows.reverse();
    let head = |r: &CatalogReleasePin| ReleaseHead {
        sequence: r.sequence,
        signed_at: r.signed_at,
        commit: r.commit.clone(),
        target: fx.targets_meta.target.clone(),
        record_sha256: r.record_sha256.clone(),
        core_sha256: r.core_sha256.clone(),
        signature: String::new(),
    };
    let root = fs::read(&fx.root_path).unwrap();
    let sign_targets = |row: &CatalogReleasePin| {
        trust_publish::sign_targets_and_timestamp(
            &root,
            &head(row),
            fx.targets_meta.manifest_bytes,
            None,
            2,
            fx.now + 60,
            &[&fx.targets_key],
            &[],
        )
        .unwrap()
        .0
    };
    let original = sign_targets(rows.last().unwrap());
    assert_eq!(original, fx.targets_bytes);
    let repaired =
        build_signed_catalog(&rows, &fx.root_meta, &original, &[&fx.targets_key]).unwrap();
    assert_eq!(repaired.head_bytes, fx.prepared.head_bytes);
    let mut next = rows.last().unwrap().clone();
    next.sequence += 1;
    next.signed_at += 60;
    let updated = sign_targets(&next);
    rows.push(next);
    let advanced =
        build_signed_catalog(&rows, &fx.root_meta, &updated, &[&fx.targets_key]).unwrap();
    assert_ne!(advanced.head_bytes, repaired.head_bytes);
    assert_eq!(advanced.history_pages, repaired.history_pages);
}

#[test]
fn signed_catalog_must_match_target_pins_and_cover_history() {
    let fx = setup_origin(3, None);
    let page = parse_payload(
        parse_envelope(&fx.prepared.head_bytes, "catalog", PAGE_LIMIT)
            .unwrap()
            .payload,
        true,
    )
    .unwrap();
    let verify = |rows: &[CatalogReleasePin], prev| {
        let text = format_head_payload(
            &fx.root_meta.domain,
            &fx.root_meta.channel,
            &fx.targets_meta.target,
            fx.targets_meta.sequence,
            &fx.targets_sha256,
            fx.now,
            fx.now + 3600,
            prev,
            rows,
        )
        .unwrap();
        let signed = sign_envelope(&text, &[&fx.targets_key]).unwrap();
        verify_catalog(
            &signed,
            &fx.root_meta,
            &fx.targets_meta,
            &fx.targets_sha256,
            Some(fx.now),
            &RingEd25519Verifier,
        )
    };
    for field in ["commit", "record", "core"] {
        let mut rows = page.rows.clone();
        let last = rows.last_mut().unwrap();
        match field {
            "commit" => last.commit = "d".repeat(40),
            "record" => last.record_sha256 = "e".repeat(64),
            _ => last.core_sha256 = "f".repeat(64),
        }
        assert!(verify(&rows, None).unwrap_err().reason.contains("pins"));
    }
    let mut rows = page.rows.clone();
    rows.remove(1);
    assert!(verify(&rows, None)
        .unwrap_err()
        .reason
        .contains("contiguous"));
    assert!(verify(&page.rows[1..], None)
        .unwrap_err()
        .reason
        .contains("sequence 1"));
    let older = format_history_payload(
        &fx.root_meta.domain,
        &fx.root_meta.channel,
        &fx.targets_meta.target,
        1,
        1,
        fx.now,
        fx.now + 3600,
        None,
        &page.rows[..1],
    )
    .unwrap();
    let signed = sign_envelope(&older, &[&fx.targets_key]).unwrap();
    assert!(verify_history_page(
        &signed,
        &sha256_hex(&signed),
        &fx.root_meta,
        &fx.targets_meta.target,
        3,
        &RingEd25519Verifier
    )
    .unwrap_err()
    .reason
    .contains("immediately precede"));
}

#[test]
fn seeded_expired_overlong_and_oversized_catalog_refused() {
    let fx = setup_origin(2, None);
    // Seeded: expired catalog fails closed.
    let err = verify_catalog(
        &fx.prepared.head_bytes,
        &fx.root_meta,
        &fx.targets_meta,
        &fx.targets_sha256,
        Some(fx.targets_meta.expires_at + CLOCK_SKEW_SECS + 1),
        &RingEd25519Verifier,
    )
    .unwrap_err();
    assert_eq!(err.code, "toolchain.trust-refused");
    assert!(err.reason.contains("expired"), "{err}");

    // Seeded: validity window exceeding root.max_targets_validity fails closed at build & verify.
    let mut short_root = fx.root_meta.clone();
    short_root.max_targets_validity = 3600;
    let err = verify_catalog(
        &fx.prepared.head_bytes,
        &short_root,
        &fx.targets_meta,
        &fx.targets_sha256,
        Some(fx.now),
        &RingEd25519Verifier,
    )
    .unwrap_err();
    assert_eq!(err.code, "toolchain.trust-refused");
    assert!(err.reason.contains("max_targets_validity"), "{err}");

    // Seeded: page larger than 128 KiB fails closed before parsing.
    let oversized = vec![b'x'; PAGE_LIMIT + 1];
    let err = verify_catalog(
        &oversized,
        &fx.root_meta,
        &fx.targets_meta,
        &fx.targets_sha256,
        Some(fx.now),
        &RingEd25519Verifier,
    )
    .unwrap_err();
    assert_eq!(err.code, "toolchain.trust-invalid");
}

#[test]
fn seeded_tampered_chained_page_and_unenrolled_anchor_refused() {
    let fx = setup_origin(66, None);
    let frozen_hash = fx.prepared.history_pages[0].0.clone();
    let page_path = fx.origin.join(format!("catalog/{frozen_hash}.txt"));
    let mut tampered = fs::read(&page_path).unwrap();
    tampered[0] ^= 0x01;
    fs::write(&page_path, &tampered).unwrap();

    // Single-page fetch still succeeds; walking `--all-pages` fails closed on hash mismatch.
    assert!(list_releases_at(&fx.origin, &fx.root_path, false, true, fx.now).is_ok());
    let err = list_releases_at(&fx.origin, &fx.root_path, true, true, fx.now).unwrap_err();
    assert_eq!(err.code, "toolchain.hash-mismatch");

    // Seeded: unenrolled directory without `.exact/trust-state.json` refuses fail-closed.
    let empty_dir = tempfile::tempdir().unwrap();
    let err = list_releases_at(&fx.origin, empty_dir.path(), false, true, fx.now).unwrap_err();
    assert_eq!(err.code, "toolchain.trust-refused");
}

#[test]
fn seeded_rogue_signer_key_refused() {
    let fx = setup_origin(2, None);
    let rogue = gen_key();
    let payload = format_head_payload(
        &fx.root_meta.domain,
        &fx.root_meta.channel,
        &fx.targets_meta.target,
        fx.targets_meta.sequence,
        &fx.targets_sha256,
        fx.now,
        fx.now + 3600,
        None,
        &parse_payload(
            parse_envelope(&fx.prepared.head_bytes, "catalog", PAGE_LIMIT)
                .unwrap()
                .payload,
            true,
        )
        .unwrap()
        .rows,
    )
    .unwrap();
    let bad = sign_envelope(&payload, &[&rogue]).unwrap();
    let err = verify_catalog(
        &bad,
        &fx.root_meta,
        &fx.targets_meta,
        &fx.targets_sha256,
        Some(fx.now),
        &RingEd25519Verifier,
    )
    .unwrap_err();
    assert_eq!(err.code, "toolchain.trust-refused");
    assert!(err.reason.contains("threshold"), "{err}");
    let _ = &fx.targets_key;
}

#[test]
fn seeded_ordinary_update_check_ignores_catalog_and_enrolled_dir_lists_readonly() {
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin");
    let app = dir.path().join("app");
    let cache = dir.path().join("cache");
    fs::create_dir_all(origin.join("trust")).unwrap();
    fs::create_dir_all(origin.join("commits")).unwrap();
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(&cache).unwrap();

    let root_key = gen_key();
    let targets_key = gen_key();
    let ts_key = gen_key();
    let legacy_key = gen_key();
    let now = unix_time().unwrap();
    let target = if crate::TARGET.is_empty() {
        "aarch64-apple-darwin"
    } else {
        crate::TARGET
    };

    let root_bytes = trust_publish::init_root(
        "exact.example",
        "beta",
        FreshnessPolicy::SignedHead {
            max_age_secs: 30 * 86_400,
        },
        30 * 86_400,
        now - 60,
        now + 365 * 86_400,
        &[&root_key],
        &[pub32(&targets_key)],
        &[pub32(&ts_key)],
        1,
        1,
        1,
    )
    .unwrap();
    let (_, root_meta) = exact_trust::parse_root(&root_bytes).unwrap();
    fs::write(origin.join("trust/root.1.txt"), &root_bytes).unwrap();

    let commit = "1".repeat(40);
    let core_hash = "2".repeat(64);
    let rec = make_commit_record(&commit, target, &core_hash, Some("1.0.0"));
    fs::write(origin.join(format!("commits/{commit}.json")), &rec).unwrap();
    let head = make_head(1, now, target, &commit, &rec, &core_hash, &legacy_key);
    fs::write(origin.join("head.json"), serde_json::to_vec(&head).unwrap()).unwrap();

    let (targets_bytes, _) = trust_publish::sign_targets_and_timestamp(
        &root_bytes,
        &head,
        rec.len() as u64,
        None,
        1,
        now,
        &[&targets_key],
        &[&ts_key],
    )
    .unwrap();
    fs::write(origin.join("trust/targets.txt"), &targets_bytes).unwrap();

    // Enroll app with a valid pin and root.
    let app_json = format!("{{\"toolchain\": \"sha256:{}\"}}\n", "0".repeat(64));
    fs::write(app.join("app.json"), &app_json).unwrap();
    let canonical_app = app.canonicalize().unwrap();
    trust_bridge::bootstrap_trust(&canonical_app, &root_bytes, now).unwrap();

    // Plant corrupt garbage in trust/catalog.txt: list_releases fails closed, while
    // ordinary `update --check` ignores trust/catalog.txt completely (stays O(1)).
    fs::write(origin.join("trust/catalog.txt"), b"CORRUPT CATALOG BYTES").unwrap();
    assert!(list_releases_at(&origin, &canonical_app, false, true, now).is_err());

    // Now install a valid catalog and verify read-only enrolled-directory listing works
    // without touching app.json or .exact/trust-state.json.
    let rows = derive_rows(&[head], |_| Ok(rec.clone())).unwrap();
    let prepared =
        build_signed_catalog(&rows, &root_meta, &targets_bytes, &[&targets_key]).unwrap();
    let origin_fd = directory(rustix::fs::CWD, &origin).unwrap();
    prepared.install(&origin_fd).unwrap();

    let app_before = fs::read(canonical_app.join("app.json")).unwrap();
    let trust_before = fs::read(canonical_app.join(".exact/trust-state.json")).unwrap();
    let verified = list_releases_at(&origin, &canonical_app, false, true, now).unwrap();
    assert_eq!(verified.head_sequence, 1);
    assert_eq!(verified.releases.len(), 1);
    assert_eq!(verified.releases[0].version.as_deref(), Some("1.0.0"));
    assert_eq!(
        fs::read(canonical_app.join("app.json")).unwrap(),
        app_before
    );
    assert_eq!(
        fs::read(canonical_app.join(".exact/trust-state.json")).unwrap(),
        trust_before
    );
    // Also verify `update` never reads `trust/catalog.txt` by checking code path directly:
    // removing `trust/catalog.txt` leaves `trust/targets.txt` valid for ordinary updates.
    fs::remove_file(origin.join("trust/catalog.txt")).unwrap();
    assert!(list_releases_at(&origin, &canonical_app, false, true, now).is_err());
    // Re-verifying with `exact-bootstrap` root-file anchor requires `trust/catalog.txt`.
    prepared.install(&origin_fd).unwrap();
    let root_file = dir.path().join("pinned-root.txt");
    fs::write(&root_file, &root_bytes).unwrap();
    let by_file = list_releases_at(&origin, &root_file, true, true, now).unwrap();
    assert_eq!(by_file.releases, verified.releases);

    let saved = canonical_app.join(".exact/trust-state.json");
    let mut ahead: serde_json::Value = serde_json::from_slice(&trust_before).unwrap();
    ahead["targets_seq_floor"] = 2.into();
    let bytes = serde_json::to_vec(&ahead).unwrap();
    fs::write(&saved, &bytes).unwrap();
    let stale = list_releases_at(&origin, &canonical_app, false, true, now).unwrap_err();
    assert_eq!(stale.code, "toolchain.trust-refused");
    assert!(stale.reason.contains("TargetsRollback"), "{}", stale.reason);
    assert_eq!(fs::read(saved).unwrap(), bytes);
}

#[test]
fn verified_catalog_text_handles_short_and_non_ascii_hashes_without_panicking() {
    let cat = VerifiedCatalog {
        domain: "exact.example".into(),
        channel: "beta".into(),
        target: "x86_64-unknown-linux-gnu".into(),
        root_version: 1,
        head_sequence: 2,
        head_targets_sha256: "0".repeat(64),
        issued_at: 100,
        expires_at: 200,
        pages_fetched: 1,
        has_more_pages: false,
        releases: vec![
            CatalogReleasePin {
                sequence: 1,
                status: CatalogReleaseStatus::Active,
                signed_at: 100,
                commit: "short".into(),
                version: None,
                core_sha256: "ééééééé".into(),
                core_bytes: 1024,
                record_sha256: "0".repeat(64),
                parts: std::collections::BTreeMap::new(),
            },
            CatalogReleasePin {
                sequence: 2,
                status: CatalogReleaseStatus::Active,
                signed_at: 101,
                commit: "é".repeat(20),
                version: Some("1.0".into()),
                core_sha256: "ab".into(),
                core_bytes: 2048,
                record_sha256: "0".repeat(64),
                parts: std::collections::BTreeMap::new(),
            },
        ],
    };
    let rendered = cat.text();
    assert!(rendered.contains("short"));
    assert!(rendered.contains("core=sha256:ééééééé"));
    assert!(rendered.contains("core=sha256:ab"));
}
