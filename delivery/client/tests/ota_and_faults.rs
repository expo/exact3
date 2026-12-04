//! Unit and seeded fault tests for `exact-delivery-client` (LLP 1210.007 D1).
use exact_delivery_client::{
    DeliveryClient, DeliveryError, Ed25519Verifier, ExitReason, FileTrustStore, FreshnessPolicy,
    HealthDecision, MemoryTrustStore, PureEd25519Verifier, RootMetadata, TargetsMetadata,
    TimestampMetadata, TrustError, TrustStore, UpdateCheck, DEFAULT_HEALTH_WINDOW_SECS,
};
use exact_trust::{
    encode_envelope, key_id, serialize_root, serialize_targets, serialize_timestamp, sha256_bytes,
    PublicKeyEntry, RoleKeys, SignatureEntry, DEFAULT_AUTOMATED_MAX_AGE, MAX_SIGNED_HEAD_AGE,
};
use ring::signature::{Ed25519KeyPair, KeyPair};

fn kp(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}

fn pub_entry(k: &Ed25519KeyPair) -> PublicKeyEntry {
    let raw: [u8; 32] = k.public_key().as_ref().try_into().unwrap();
    PublicKeyEntry {
        key_id: key_id(&raw),
        public_key: raw,
    }
}

fn role_keys(threshold: u8, keys: &[&Ed25519KeyPair]) -> RoleKeys {
    let mut entries: Vec<PublicKeyEntry> = keys.iter().map(|k| pub_entry(k)).collect();
    entries.sort_by(|a, b| a.key_id.cmp(&b.key_id));
    RoleKeys {
        threshold,
        keys: entries,
    }
}

fn sign_payload(payload: &str, signers: &[&Ed25519KeyPair]) -> Vec<u8> {
    let sigs: Vec<SignatureEntry> = signers
        .iter()
        .map(|k| {
            let entry = pub_entry(k);
            let signature: [u8; 64] = k.sign(payload.as_bytes()).as_ref().try_into().unwrap();
            SignatureEntry {
                key_id: entry.key_id,
                signature,
            }
        })
        .collect();
    encode_envelope(payload, &sigs).into_bytes()
}

fn decode_hex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0);
    s.as_bytes()
        .chunks_exact(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn make_root(
    version: u64,
    issued_at: u64,
    expires_at: u64,
    freshness: FreshnessPolicy,
    root_k: &[&Ed25519KeyPair],
    targets_k: &[&Ed25519KeyPair],
    ts_k: &[&Ed25519KeyPair],
    signers: &[&Ed25519KeyPair],
) -> Vec<u8> {
    let meta = RootMetadata {
        domain: "com.exact.demo".into(),
        channel: "stable".into(),
        version,
        issued_at,
        expires_at,
        freshness,
        max_targets_validity: MAX_SIGNED_HEAD_AGE,
        root: role_keys(1, root_k),
        targets: role_keys(1, targets_k),
        timestamp: role_keys(1, ts_k),
    };
    sign_payload(&serialize_root(&meta), signers)
}

fn make_targets(
    sequence: u64,
    issued_at: u64,
    expires_at: u64,
    commit: &str,
    manifest: &[u8],
    signers: &[&Ed25519KeyPair],
) -> Vec<u8> {
    let meta = TargetsMetadata {
        domain: "com.exact.demo".into(),
        channel: "stable".into(),
        sequence,
        issued_at,
        expires_at,
        target: "ios-arm64".into(),
        commit: commit.into(),
        manifest_sha256: sha256_bytes(manifest),
        manifest_bytes: manifest.len() as u64,
        core_sha256: None,
        qualification_sha256: None,
    };
    sign_payload(&serialize_targets(&meta), signers)
}

fn make_timestamp(
    timestamp_seq: u64,
    issued_at: u64,
    expires_at: u64,
    targets_sequence: u64,
    targets_bytes: &[u8],
    signers: &[&Ed25519KeyPair],
) -> Vec<u8> {
    let meta = TimestampMetadata {
        domain: "com.exact.demo".into(),
        channel: "stable".into(),
        timestamp_seq,
        issued_at,
        expires_at,
        targets_sequence,
        targets_sha256: sha256_bytes(targets_bytes),
    };
    sign_payload(&serialize_timestamp(&meta), signers)
}

#[test]
fn pure_ed25519_matches_rfc8032_vectors_and_ring_and_rejects_malleability() {
    let v = PureEd25519Verifier;
    // RFC 8032 Section 7.1 Test 1 (empty message)
    let pk1: [u8; 32] =
        decode_hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
            .try_into()
            .unwrap();
    let sig1: [u8; 64] = decode_hex(
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155\
         5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
    )
    .try_into()
    .unwrap();
    assert!(v.verify(&pk1, b"", &sig1));
    let mut bad_sig = sig1;
    bad_sig[0] ^= 1;
    assert!(!v.verify(&pk1, b"", &bad_sig));
    assert!(!v.verify(&pk1, b"x", &sig1));

    // RFC 8032 Section 7.1 Test 2 (1-byte message 0x72)
    let pk2: [u8; 32] =
        decode_hex("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c")
            .try_into()
            .unwrap();
    let sig2: [u8; 64] = decode_hex(
        "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da\
         085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
    )
    .try_into()
    .unwrap();
    assert!(v.verify(&pk2, &[0x72], &sig2));

    // RFC 8032 Section 7.1 Test 3 (2-byte message 0xaf82)
    let pk3: [u8; 32] =
        decode_hex("fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025")
            .try_into()
            .unwrap();
    let sig3: [u8; 64] = decode_hex(
        "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac\
         18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
    )
    .try_into()
    .unwrap();
    assert!(v.verify(&pk3, &[0xaf, 0x82], &sig3));

    // Non-canonical S >= L must be refused!
    let mut non_canonical_s = sig1;
    non_canonical_s[32..].copy_from_slice(&[
        0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde,
        0x14, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x10,
    ]);
    assert!(!v.verify(&pk1, b"", &non_canonical_s));

    // Non-canonical y >= p in public key must be refused!
    let mut non_canonical_pk = [0xffu8; 32];
    non_canonical_pk[31] = 0x7f;
    assert!(!v.verify(&non_canonical_pk, b"", &sig1));

    // Cross-check against 32 distinct ring-signed messages.
    for seed in 1u8..=32 {
        let pair = kp(seed);
        let msg = format!("exact-delivery-ota-message-{seed}");
        let pk: [u8; 32] = pair.public_key().as_ref().try_into().unwrap();
        let sig: [u8; 64] = pair.sign(msg.as_bytes()).as_ref().try_into().unwrap();
        assert!(v.verify(&pk, msg.as_bytes(), &sig));
        let mut flipped = sig;
        flipped[(seed as usize) % 64] ^= 0x80;
        assert!(!v.verify(&pk, msg.as_bytes(), &flipped));
    }
}

#[test]
fn end_to_end_tuf_ota_with_file_store_persistence_and_healthy_promotion() {
    let tmp = tempfile::tempdir().unwrap();
    let (r1, t1, ts1) = (kp(1), kp(2), kp(3));
    let now = 1_800_000_000u64;
    let root1 = make_root(
        1,
        now - 60,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1],
        &[&t1],
        &[&ts1],
        &[&r1],
    );
    let store = FileTrustStore::open(tmp.path()).unwrap();
    let mut client = DeliveryClient::bootstrap(store, &root1, now).unwrap();

    let manifest1 = br#"{"release":1,"bundle":"hello-v1"}"#;
    let targets1 = make_targets(1, now, now + 7 * 86_400, &"1".repeat(40), manifest1, &[&t1]);
    let ts_env1 = make_timestamp(1, now, now + 3600, 1, &targets1, &[&ts1]);

    let check = client
        .check_update(now + 1, &[], Some(&ts_env1), &targets1)
        .unwrap();
    let UpdateCheck::Available {
        targets,
        root_version,
        ..
    } = check
    else {
        panic!("expected Available");
    };
    assert_eq!(root_version, 1);

    let artifact = b"compiled-plan-bytes";
    let artifact_sha = sha256_bytes(artifact);
    client
        .stage_update(
            &targets,
            root_version,
            manifest1,
            &[(&artifact_sha, artifact)],
        )
        .unwrap();
    let activated = client.activate_staged(now + 2, 100).unwrap();
    assert_eq!(activated.active.sequence, 1);
    assert!(activated.crash_marker.armed);

    // Reload from disk in a fresh DeliveryClient instance.
    let reopened = FileTrustStore::open(tmp.path()).unwrap();
    let mut client2 = DeliveryClient::new(reopened);
    client2.record_first_pixel(now + 3).unwrap();
    // Before 30s elapsed, still armed.
    assert_eq!(
        client2.confirm_healthy(now + 20).unwrap(),
        HealthDecision::Armed {
            consecutive_crashes: 0
        }
    );
    // At +30s post-first-pixel, promotes to healthy and clears crash marker!
    assert_eq!(
        client2
            .confirm_healthy(now + 3 + DEFAULT_HEALTH_WINDOW_SECS)
            .unwrap(),
        HealthDecision::Healthy
    );
    assert!(client2.store().load_crash_marker().unwrap().is_none());
    assert_eq!(client2.slots().unwrap().previous_good.unwrap().sequence, 1);

    // Re-checking the same targets reports UpToDate.
    assert_eq!(
        client2
            .check_update(now + 40, &[], Some(&ts_env1), &targets1)
            .unwrap(),
        UpdateCheck::UpToDate {
            sequence: 1,
            root_version: 1
        }
    );
}

#[test]
fn seeded_rollback_refused() {
    let (r1, t1, ts1) = (kp(11), kp(12), kp(13));
    let now = 1_800_000_000u64;
    let root1 = make_root(
        1,
        now - 60,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1],
        &[&t1],
        &[&ts1],
        &[&r1],
    );
    let mut client = DeliveryClient::bootstrap(MemoryTrustStore::default(), &root1, now).unwrap();

    let m2 = b"manifest-seq-2";
    let t_seq2 = make_targets(2, now, now + 7 * 86_400, &"2".repeat(40), m2, &[&t1]);
    let ts_seq2 = make_timestamp(2, now, now + 3600, 2, &t_seq2, &[&ts1]);
    client
        .check_update(now + 1, &[], Some(&ts_seq2), &t_seq2)
        .unwrap();

    // Seeded rollback to sequence 1 (even with higher timestamp_seq 3) MUST fail!
    let m1 = b"manifest-seq-1";
    let t_seq1 = make_targets(1, now, now + 7 * 86_400, &"1".repeat(40), m1, &[&t1]);
    let ts_seq3 = make_timestamp(3, now + 2, now + 3600, 1, &t_seq1, &[&ts1]);
    let err = client
        .check_update(now + 3, &[], Some(&ts_seq3), &t_seq1)
        .unwrap_err();
    assert_eq!(
        err,
        DeliveryError::Trust(TrustError::TargetsRollback { seq: 1, floor: 2 })
    );

    // Seeded timestamp rollback MUST fail!
    let ts_old = make_timestamp(1, now, now + 3600, 2, &t_seq2, &[&ts1]);
    let err_ts = client
        .check_update(now + 4, &[], Some(&ts_old), &t_seq2)
        .unwrap_err();
    assert_eq!(
        err_ts,
        DeliveryError::Trust(TrustError::TimestampRollback { seq: 1, floor: 2 })
    );
}

#[test]
fn seeded_expired_timestamp_refused_and_root_rotation_persists_before_failure() {
    let (r1, r2, t_old, t_new, ts1) = (kp(21), kp(22), kp(23), kp(24), kp(25));
    let now = 1_800_000_000u64;
    let root1 = make_root(
        1,
        now - 120,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1],
        &[&t_old],
        &[&ts1],
        &[&r1],
    );
    let root2 = make_root(
        2,
        now - 60,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r2],
        &[&t_new],
        &[&ts1],
        &[&r1, &r2],
    );
    let mut client = DeliveryClient::bootstrap(MemoryTrustStore::default(), &root1, now).unwrap();

    let m1 = b"manifest-expired-ts";
    let t1 = make_targets(
        1,
        now - 100,
        now + 7 * 86_400,
        &"a".repeat(40),
        m1,
        &[&t_new],
    );
    let expired_ts = make_timestamp(1, now - 100, now - 10, 1, &t1, &[&ts1]);

    let err = client
        .check_update(now, &[root2.as_slice()], Some(&expired_ts), &t1)
        .unwrap_err();
    assert!(matches!(
        err,
        DeliveryError::Trust(TrustError::TimestampExpired { .. })
    ));
    // Root rotation to v2 MUST ALREADY be persisted despite expired timestamp refusal!
    assert_eq!(client.trust_state().unwrap().root_version, 2);

    // Revoked old targets key MUST now be refused even with a fresh timestamp.
    let revoked_t = make_targets(1, now, now + 7 * 86_400, &"b".repeat(40), m1, &[&t_old]);
    let fresh_ts = make_timestamp(2, now, now + 3600, 1, &revoked_t, &[&ts1]);
    let err_revoked = client
        .check_update(now + 1, &[], Some(&fresh_ts), &revoked_t)
        .unwrap_err();
    assert!(matches!(
        err_revoked,
        DeliveryError::Trust(TrustError::InsufficientSignatures {
            role: "targets",
            ..
        })
    ));
}

#[test]
fn seeded_two_crash_demotion_and_rollback_and_jetsam_exclusion() {
    let (r1, t1, ts1) = (kp(31), kp(32), kp(33));
    let now = 1_800_000_000u64;
    let root1 = make_root(
        1,
        now - 60,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1],
        &[&t1],
        &[&ts1],
        &[&r1],
    );
    let mut client = DeliveryClient::bootstrap(MemoryTrustStore::default(), &root1, now).unwrap();

    // Install & confirm release 1 as last-known-good.
    let m1 = b"good-release-1";
    let t_v1 = make_targets(1, now, now + 7 * 86_400, &"1".repeat(40), m1, &[&t1]);
    let ts_v1 = make_timestamp(1, now, now + 3600, 1, &t_v1, &[&ts1]);
    let UpdateCheck::Available {
        targets: tm1,
        root_version: rv1,
        ..
    } = client
        .check_update(now + 1, &[], Some(&ts_v1), &t_v1)
        .unwrap()
    else {
        panic!("expected v1");
    };
    client.stage_update(&tm1, rv1, m1, &[]).unwrap();
    client.activate_staged(now + 2, 1).unwrap();
    client.record_first_pixel(now + 3).unwrap();
    assert_eq!(
        client.confirm_healthy(now + 3 + 30).unwrap(),
        HealthDecision::Healthy
    );

    // Stage & activate buggy release 2.
    let m2 = b"buggy-release-2";
    let t_v2 = make_targets(2, now + 40, now + 7 * 86_400, &"2".repeat(40), m2, &[&t1]);
    let ts_v2 = make_timestamp(2, now + 40, now + 3600, 2, &t_v2, &[&ts1]);
    let UpdateCheck::Available {
        targets: tm2,
        root_version: rv2,
        ..
    } = client
        .check_update(now + 41, &[], Some(&ts_v2), &t_v2)
        .unwrap()
    else {
        panic!("expected v2");
    };
    client.stage_update(&tm2, rv2, m2, &[]).unwrap();
    client.activate_staged(now + 42, 2).unwrap();
    client.record_first_pixel(now + 43).unwrap();

    // OS Jetsam and user swipe-kill MUST NOT count as crashes or demote!
    assert_eq!(
        client.record_exit(ExitReason::OsJetsam, now + 45).unwrap(),
        HealthDecision::IgnoredExit {
            reason: ExitReason::OsJetsam
        }
    );
    assert_eq!(client.slots().unwrap().active.unwrap().sequence, 2);

    // Relaunching after Jetsam re-arms with consecutive_crashes still 0; test UserSwipeKill too.
    assert_eq!(
        client.on_boot(3, now + 50).unwrap(),
        HealthDecision::Armed {
            consecutive_crashes: 0
        }
    );
    client.record_first_pixel(now + 51).unwrap();
    assert_eq!(
        client
            .record_exit(ExitReason::UserSwipeKill, now + 55)
            .unwrap(),
        HealthDecision::IgnoredExit {
            reason: ExitReason::UserSwipeKill
        }
    );
    assert_eq!(client.slots().unwrap().active.unwrap().sequence, 2);

    // Now simulate two real crashes within 30s post-first-pixel:
    // Boot 4: Crash 1 (Panic at +5s) -> still armed with consecutive_crashes = 1.
    assert_eq!(
        client.on_boot(4, now + 60).unwrap(),
        HealthDecision::Armed {
            consecutive_crashes: 0
        }
    );
    client.record_first_pixel(now + 61).unwrap();
    assert_eq!(
        client.record_exit(ExitReason::Panic, now + 66).unwrap(),
        HealthDecision::Armed {
            consecutive_crashes: 1
        }
    );
    // Crash 2 (Signal at +8s) -> demotes release 2 and rolls back to release 1!
    let decision = client.record_exit(ExitReason::Signal, now + 69).unwrap();
    match decision {
        HealthDecision::Demoted {
            demoted,
            rolled_back_to,
            ..
        } => {
            assert_eq!(demoted.sequence, 2);
            assert_eq!(rolled_back_to.unwrap().sequence, 1);
        }
        other => panic!("expected Demoted, got {other:?}"),
    }
    assert_eq!(client.slots().unwrap().active.unwrap().sequence, 1);

    // Re-checking the demoted release 2 MUST be refused!
    let err = client
        .check_update(now + 75, &[], Some(&ts_v2), &t_v2)
        .unwrap_err();
    assert!(matches!(
        err,
        DeliveryError::DemotedRelease { sequence: 2, .. }
    ));
}

#[test]
fn seeded_report_unhealthy_and_tampered_manifest_refused() {
    let (r1, t1, ts1) = (kp(41), kp(42), kp(43));
    let now = 1_800_000_000u64;
    let root1 = make_root(
        1,
        now - 60,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1],
        &[&t1],
        &[&ts1],
        &[&r1],
    );
    let mut client = DeliveryClient::bootstrap(MemoryTrustStore::default(), &root1, now).unwrap();

    // Activate v1, promote healthy.
    let m1 = b"v1-manifest";
    let t_v1 = make_targets(1, now, now + 7 * 86_400, &"1".repeat(40), m1, &[&t1]);
    let ts_v1 = make_timestamp(1, now, now + 3600, 1, &t_v1, &[&ts1]);
    let UpdateCheck::Available {
        targets: tm1,
        root_version: rv1,
        ..
    } = client
        .check_update(now + 1, &[], Some(&ts_v1), &t_v1)
        .unwrap()
    else {
        panic!("expected v1");
    };
    // Seeded tampered manifest bytes MUST be refused before staging!
    assert!(matches!(
        client.stage_update(&tm1, rv1, b"v1-tampered", &[]),
        Err(DeliveryError::InvalidDigest(_))
    ));
    client.stage_update(&tm1, rv1, m1, &[]).unwrap();
    client.activate_staged(now + 2, 10).unwrap();
    client.record_first_pixel(now + 3).unwrap();
    client.confirm_healthy(now + 40).unwrap();

    // Activate v2, then explicitly call `report_unhealthy`.
    let m2 = b"v2-manifest";
    let t_v2 = make_targets(2, now + 50, now + 7 * 86_400, &"2".repeat(40), m2, &[&t1]);
    let ts_v2 = make_timestamp(2, now + 50, now + 3600, 2, &t_v2, &[&ts1]);
    let UpdateCheck::Available {
        targets: tm2,
        root_version: rv2,
        ..
    } = client
        .check_update(now + 51, &[], Some(&ts_v2), &t_v2)
        .unwrap()
    else {
        panic!("expected v2");
    };
    client.stage_update(&tm2, rv2, m2, &[]).unwrap();
    client.activate_staged(now + 52, 11).unwrap();

    let decision = client
        .report_unhealthy("contract schema migration failed on boot")
        .unwrap();
    match decision {
        HealthDecision::Demoted {
            demoted,
            rolled_back_to,
            reason,
        } => {
            assert_eq!(demoted.sequence, 2);
            assert_eq!(rolled_back_to.unwrap().sequence, 1);
            assert!(reason.contains("migration failed"));
        }
        other => panic!("expected Demoted, got {other:?}"),
    }
    assert_eq!(client.slots().unwrap().active.unwrap().sequence, 1);
}
