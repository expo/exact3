//! Hostless fault explorer, RFC 8032 vectors, seeded-fault self-tests, and W10
//! scaling check for `exact-trust` (LLP 1193 S1).
use exact_trust::*;
use ring::signature::{Ed25519KeyPair, KeyPair};

fn kp(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).expect("32-byte Ed25519 seed")
}

fn pub_entry(k: &Ed25519KeyPair) -> PublicKeyEntry {
    let mut raw = [0u8; 32];
    raw.copy_from_slice(k.public_key().as_ref());
    PublicKeyEntry {
        key_id: key_id(&raw),
        public_key: raw,
    }
}

fn role_keys(threshold: u8, pairs: &[&Ed25519KeyPair]) -> RoleKeys {
    let mut keys: Vec<PublicKeyEntry> = pairs.iter().map(|k| pub_entry(k)).collect();
    keys.sort_by(|a, b| a.key_id.cmp(&b.key_id));
    RoleKeys { threshold, keys }
}

fn sign_payload(payload: &str, signers: &[&Ed25519KeyPair]) -> Vec<u8> {
    let sigs: Vec<SignatureEntry> = signers
        .iter()
        .map(|k| {
            let entry = pub_entry(k);
            let sig_bytes = k.sign(payload.as_bytes());
            let mut signature = [0u8; 64];
            signature.copy_from_slice(sig_bytes.as_ref());
            SignatureEntry {
                key_id: entry.key_id,
                signature,
            }
        })
        .collect();
    encode_envelope(payload, &sigs).into_bytes()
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
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        version,
        issued_at,
        expires_at,
        freshness,
        max_targets_validity: MAX_SIGNED_HEAD_AGE,
        root: role_keys(2, root_k),
        targets: role_keys(1, targets_k),
        timestamp: if ts_k.is_empty() {
            RoleKeys {
                threshold: 0,
                keys: vec![],
            }
        } else {
            role_keys(1, ts_k)
        },
    };
    sign_payload(&serialize_root(&meta), signers)
}

fn make_targets(
    seq: u64,
    issued_at: u64,
    expires_at: u64,
    commit: &str,
    signers: &[&Ed25519KeyPair],
) -> Vec<u8> {
    let meta = TargetsMetadata {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        sequence: seq,
        issued_at,
        expires_at,
        target: "aarch64-apple-darwin".into(),
        commit: commit.into(),
        manifest_sha256: sha256_bytes(commit.as_bytes()),
        manifest_bytes: 1024,
        core_sha256: Some(sha256_bytes(b"core")),
        qualification_sha256: Some(sha256_bytes(b"qual")),
    };
    sign_payload(&serialize_targets(&meta), signers)
}

fn make_timestamp(
    ts_seq: u64,
    issued_at: u64,
    expires_at: u64,
    targets_seq: u64,
    targets_bytes: &[u8],
    signers: &[&Ed25519KeyPair],
) -> Vec<u8> {
    let meta = TimestampMetadata {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        timestamp_seq: ts_seq,
        issued_at,
        expires_at,
        targets_sequence: targets_seq,
        targets_sha256: sha256_bytes(targets_bytes),
    };
    sign_payload(&serialize_timestamp(&meta), signers)
}

fn initial_state(root_bytes: Vec<u8>, now: u64) -> TrustState {
    TrustState {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        root_version: 1,
        root_bytes,
        timestamp_seq_floor: 0,
        timestamp_sha256: None,
        timestamp_floor_keys: None,
        targets_seq_floor: 0,
        targets_sha256: [0u8; 32],
        time_floor: now,
    }
}

#[test]
fn rfc8032_test_vector_1_verifies_and_rejects_bitflip() {
    let pk: [u8; 32] = [
        0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64, 0x07,
        0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68, 0xf7, 0x07,
        0x51, 0x1a,
    ];
    let mut sig: [u8; 64] = [
        0xe5, 0x56, 0x43, 0x00, 0xc3, 0x60, 0xac, 0x72, 0x90, 0x86, 0xe2, 0xcc, 0x80, 0x6e, 0x82,
        0x8a, 0x84, 0x87, 0x7f, 0x1e, 0xb8, 0xe5, 0xd9, 0x74, 0xd8, 0x73, 0xe0, 0x65, 0x22, 0x49,
        0x01, 0x55, 0x5f, 0xb8, 0x82, 0x15, 0x90, 0xa3, 0x3b, 0xac, 0xc6, 0x1e, 0x39, 0x70, 0x1c,
        0xf9, 0xb4, 0x6b, 0xd2, 0x5b, 0xf5, 0xf0, 0x59, 0x5b, 0xbe, 0x24, 0x65, 0x51, 0x41, 0x43,
        0x8e, 0x7a, 0x10, 0x0b,
    ];
    let v = RingEd25519Verifier;
    assert!(v.verify(&pk, b"", &sig));
    sig[0] ^= 0x01;
    assert!(!v.verify(&pk, b"", &sig));
}

#[test]
fn explorer_rotation_revocation_expired_renewal_and_floors() {
    let (r1, r2, r3, r4) = (kp(1), kp(2), kp(3), kp(4));
    let (t1, t2) = (kp(10), kp(11));
    let ts1 = kp(20);
    let now = 1_700_000_000u64;
    let year = 365 * 86_400;

    let root1 = make_root(
        1,
        now,
        now + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r2, &r3],
        &[&t1],
        &[&ts1],
        &[&r1, &r2],
    );
    let state = initial_state(root1, now);

    // 1. Valid automated update succeeds and advances floors using issued_at (never expires_at).
    let targets1 = make_targets(
        1,
        now,
        now + 30 * 86_400,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        &[&t1],
    );
    let ts_meta1 = make_timestamp(1, now, now + 86_400, 1, &targets1, &[&ts1]);
    let out = verify_update(
        &state,
        Some(now + 10),
        &[],
        Some(&ts_meta1),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("valid automated update");
    assert_eq!(out.next_state.targets_seq_floor, 1);
    assert_eq!(out.next_state.timestamp_seq_floor, 1);
    assert_eq!(out.next_state.time_floor, now);

    // 2. Same sequence with different bytes is refused (ImmutableConflict).
    let targets1_alt = make_targets(
        1,
        now,
        now + 30 * 86_400,
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        &[&t1],
    );
    let ts_meta1_alt = make_timestamp(2, now + 5, now + 86_400, 1, &targets1_alt, &[&ts1]);
    assert_eq!(
        verify_update(
            &out.next_state,
            Some(now + 20),
            &[],
            Some(&ts_meta1_alt),
            &targets1_alt,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::ImmutableConflict { seq: 1 }
    );

    // 2b. Non-zero floor with zeroed targets_sha256 fails closed as ImmutableConflict.
    let mut zero_hash_state = out.next_state.clone();
    zero_hash_state.targets_sha256 = [0u8; 32];
    assert_eq!(
        verify_update(
            &zero_hash_state,
            Some(now + 20),
            &[],
            Some(&ts_meta1),
            &targets1,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::ImmutableConflict { seq: 1 }
    );

    // 2c. Sequence 0 is accepted once on virgin state, then a different sequence-0
    // targets envelope is refused as ImmutableConflict (even in SignedHead mode).
    let root_sh = make_root(
        1,
        now,
        now + year,
        FreshnessPolicy::SignedHead {
            max_age_secs: DEFAULT_SIGNED_HEAD_MAX_AGE,
        },
        &[&r1, &r2, &r3],
        &[&t1],
        &[],
        &[&r1, &r2],
    );
    let sh_state = initial_state(root_sh, now);
    let targets0_a = make_targets(
        0,
        now,
        now + 10 * 86_400,
        "0000000000000000000000000000000000000001",
        &[&t1],
    );
    let sh_after_0 = verify_update(
        &sh_state,
        Some(now + 1),
        &[],
        None,
        &targets0_a,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("first sequence-0 targets accepted on virgin state");
    let targets0_b = make_targets(
        0,
        now,
        now + 10 * 86_400,
        "0000000000000000000000000000000000000002",
        &[&t1],
    );
    assert_eq!(
        verify_update(
            &sh_after_0.next_state,
            Some(now + 2),
            &[],
            None,
            &targets0_b,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::ImmutableConflict { seq: 0 }
    );

    // 2d. Partial root chain failure (root2 valid, root3 malformed) preserves root2 in rotated_root.
    let root2_prefix = make_root(
        2,
        now + 5,
        now + year,
        FreshnessPolicy::SignedHead {
            max_age_secs: DEFAULT_SIGNED_HEAD_MAX_AGE,
        },
        &[&r1, &r2, &r3],
        &[&t2],
        &[],
        &[&r1, &r2],
    );
    let prefix_err = verify_root_chain(
        &sh_state,
        Some(now + 10),
        &[root2_prefix.as_slice(), b"not-a-valid-root"],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap_err();
    let kept_prefix = prefix_err
        .rotated_root
        .expect("valid prefix root2 must survive later malformed root3");
    assert_eq!(kept_prefix.root_version, 2);
    assert_eq!(kept_prefix.time_floor, now + 5);

    // 3. Mixed timestamp + targets refused (timestamp bound to targets1, fed targets2).
    let targets2 = make_targets(
        2,
        now + 10,
        now + 30 * 86_400,
        "cccccccccccccccccccccccccccccccccccccccc",
        &[&t1],
    );
    assert!(matches!(
        verify_update(
            &out.next_state,
            Some(now + 20),
            &[],
            Some(&ts_meta1),
            &targets2,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::TimestampBindingMismatch { .. }
    ));

    // 4. Timestamp expiry refuses adoption.
    assert!(matches!(
        verify_update(
            &out.next_state,
            Some(now + 86_401),
            &[],
            Some(&ts_meta1),
            &targets1,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::TimestampExpired { .. }
    ));

    // 5. Expired-root renewal + atomic root persistence on later targets failure.
    let later = now + year + 1000;
    assert!(matches!(
        verify_update(
            &out.next_state,
            Some(later),
            &[],
            Some(&ts_meta1),
            &targets1,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::RootExpired { version: 1, .. }
    ));
    let root2 = make_root(
        2,
        later,
        later + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r2, &r3, &r4],
        &[&t2],
        &[&ts1],
        &[&r1, &r2, &r4],
    );
    let targets_old_key = make_targets(
        2,
        later,
        later + 10 * 86_400,
        "dddddddddddddddddddddddddddddddddddddddd",
        &[&t1],
    );
    let ts_old_key = make_timestamp(2, later, later + 86_400, 2, &targets_old_key, &[&ts1]);

    // When root2 succeeds and targets fails (signed by revoked t1), UpdateError MUST preserve
    // the rotated root state so callers persist root2 and reject revoked keys on the next poll.
    let err = verify_update(
        &out.next_state,
        Some(later + 10),
        &[&root2],
        Some(&ts_old_key),
        &targets_old_key,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap_err();
    assert!(matches!(
        err.error,
        TrustError::InsufficientSignatures {
            role: "targets",
            ..
        }
    ));
    let persisted_root2 = err
        .rotated_root
        .expect("authenticated root rotation must survive targets refusal");
    assert_eq!(persisted_root2.root_version, 2);
    assert_eq!(persisted_root2.time_floor, later);

    // Persisting root2 first ensures revoked t1 is still refused without re-sending root2.
    let err_again = verify_update(
        &persisted_root2,
        Some(later + 15),
        &[],
        Some(&ts_old_key),
        &targets_old_key,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap_err();
    assert!(err_again.rotated_root.is_none());
    assert!(matches!(
        err_again.error,
        TrustError::InsufficientSignatures {
            role: "targets",
            ..
        }
    ));

    // Two-stage explicit API: verify_root_chain then verify_release.
    let targets_new_key = make_targets(
        2,
        later,
        later + 10 * 86_400,
        "dddddddddddddddddddddddddddddddddddddddd",
        &[&t2],
    );
    let ts_new_key = make_timestamp(2, later, later + 86_400, 2, &targets_new_key, &[&ts1]);
    let verified_root = verify_root_chain(
        &out.next_state,
        Some(later + 10),
        &[&root2],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("root rotation verified");
    assert!(verified_root.rotated);
    assert_eq!(verified_root.next_state.root_version, 2);
    let rotated = verify_release(
        &verified_root,
        Some(later + 10),
        Some(&ts_new_key),
        &targets_new_key,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("release verified against rotated root");
    assert_eq!(rotated.next_state.root_version, 2);
    assert_eq!(rotated.next_state.targets_seq_floor, 2);

    // 6. Rollback of targets sequence or timestamp sequence refused.
    let targets_rb = make_targets(
        1,
        later + 20,
        later + 10 * 86_400,
        "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
        &[&t2],
    );
    let ts_rb = make_timestamp(3, later + 20, later + 86_400, 1, &targets_rb, &[&ts1]);
    assert_eq!(
        verify_update(
            &rotated.next_state,
            Some(later + 25),
            &[],
            Some(&ts_rb),
            &targets_rb,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::TargetsRollback { seq: 1, floor: 2 }
    );
    let ts_seq_rb = make_timestamp(1, later + 20, later + 86_400, 2, &targets_new_key, &[&ts1]);
    assert_eq!(
        verify_update(
            &rotated.next_state,
            Some(later + 25),
            &[],
            Some(&ts_seq_rb),
            &targets_new_key,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::TimestampRollback { seq: 1, floor: 2 }
    );

    // 7. Clock unavailable, clock rollback, and future timestamp refused.
    assert_eq!(
        verify_update(
            &rotated.next_state,
            None,
            &[],
            Some(&ts_new_key),
            &targets_new_key,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::ClockUnavailable
    );
    assert!(matches!(
        verify_update(
            &rotated.next_state,
            Some(later - CLOCK_SKEW_SECS - 1),
            &[],
            Some(&ts_new_key),
            &targets_new_key,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::ClockRollback { .. }
    ));
    let future_targets = make_targets(
        3,
        later + CLOCK_SKEW_SECS + 100,
        later + 10 * 86_400,
        "ffffffffffffffffffffffffffffffffffffffff",
        &[&t2],
    );
    let future_ts = make_timestamp(3, later + 20, later + 86_400, 3, &future_targets, &[&ts1]);
    assert!(matches!(
        verify_update(
            &rotated.next_state,
            Some(later + 20),
            &[],
            Some(&future_ts),
            &future_targets,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::FutureTimestamp {
            role: "targets",
            ..
        }
    ));
}

#[test]
fn signed_head_static_origin_bounds_and_duplicate_key_defense() {
    let (r1, r2, r3, t1) = (kp(31), kp(32), kp(33), kp(34));
    let now = 1_700_000_000u64;
    let dup_root = make_root(
        1,
        now,
        now + 365 * 86_400,
        FreshnessPolicy::SignedHead {
            max_age_secs: DEFAULT_SIGNED_HEAD_MAX_AGE,
        },
        &[&r1, &r2, &r3],
        &[&t1],
        &[],
        &[&r1, &r2],
    );
    let dup_root2 = make_root(
        2,
        now,
        now + 365 * 86_400,
        FreshnessPolicy::SignedHead {
            max_age_secs: DEFAULT_SIGNED_HEAD_MAX_AGE,
        },
        &[&r1, &r2, &r3],
        &[&t1],
        &[],
        &[&r1, &r1],
    );
    let root = std::str::from_utf8(&dup_root).unwrap();
    let oversized = root.replace("timestamp_keys 0", "timestamp_keys 4294967296");
    assert!(parse_root(oversized.as_bytes()).is_err());
    let state = initial_state(dup_root, now);
    let targets = make_targets(
        1,
        now,
        now + 30 * 86_400,
        "1111111111111111111111111111111111111111",
        &[&t1],
    );
    assert!(matches!(
        verify_update(
            &state,
            Some(now + 5),
            &[&dup_root2],
            None,
            &targets,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::InsufficientSignatures {
            role: "root-prev",
            valid: 1,
            required: 2
        }
    ));

    // Multiple distinct bogus earlier signatures for key_id must not shadow a valid later copy.
    let target_meta = TargetsMetadata {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        sequence: 1,
        issued_at: now,
        expires_at: now + 10 * 86_400,
        target: "aarch64-apple-darwin".into(),
        commit: "1111111111111111111111111111111111111111".into(),
        manifest_sha256: sha256_bytes(b"1111111111111111111111111111111111111111"),
        manifest_bytes: 1024,
        core_sha256: None,
        qualification_sha256: None,
    };
    let payload = serialize_targets(&target_meta);
    let entry = pub_entry(&t1);
    let valid_sig: [u8; 64] = t1.sign(payload.as_bytes()).as_ref().try_into().unwrap();
    let bogus_then_valid = encode_envelope(
        &payload,
        &[
            SignatureEntry {
                key_id: entry.key_id.clone(),
                signature: [0u8; 64],
            },
            SignatureEntry {
                key_id: entry.key_id.clone(),
                signature: [1u8; 64],
            },
            SignatureEntry {
                key_id: entry.key_id.clone(),
                signature: [2u8; 64],
            },
            SignatureEntry {
                key_id: entry.key_id,
                signature: valid_sig,
            },
        ],
    )
    .into_bytes();
    assert!(verify_update(
        &state,
        Some(now + 5),
        &[],
        None,
        &bogus_then_valid,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .is_ok());

    // 8 bogus copies of r1 followed by valid r1 + r2 must NOT exhaust cap and DoS updates.
    let root2_payload = serialize_root(&RootMetadata {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        version: 2,
        issued_at: now + 1,
        expires_at: now + 365 * 86_400,
        freshness: FreshnessPolicy::SignedHead {
            max_age_secs: DEFAULT_SIGNED_HEAD_MAX_AGE,
        },
        max_targets_validity: MAX_SIGNED_HEAD_AGE,
        root: role_keys(2, &[&r1, &r2, &r3]),
        targets: role_keys(1, &[&t1]),
        timestamp: RoleKeys {
            threshold: 0,
            keys: vec![],
        },
    });
    let r1_entry = pub_entry(&r1);
    let r2_entry = pub_entry(&r2);
    let r1_valid: [u8; 64] = r1
        .sign(root2_payload.as_bytes())
        .as_ref()
        .try_into()
        .unwrap();
    let r2_valid: [u8; 64] = r2
        .sign(root2_payload.as_bytes())
        .as_ref()
        .try_into()
        .unwrap();
    let mut padded_sigs: Vec<SignatureEntry> = (0..8u8)
        .map(|i| SignatureEntry {
            key_id: r1_entry.key_id.clone(),
            signature: [i.wrapping_add(1); 64],
        })
        .collect();
    padded_sigs.push(SignatureEntry {
        key_id: r2_entry.key_id.clone(),
        signature: r2_valid,
    });
    padded_sigs.push(SignatureEntry {
        key_id: r1_entry.key_id,
        signature: r1_valid,
    });
    let padded_root2 = encode_envelope(&root2_payload, &padded_sigs).into_bytes();
    assert!(
        verify_root_chain(
            &state,
            Some(now + 5),
            &[padded_root2.as_slice()],
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .is_ok(),
        "bogus copies of one key must not starve a later valid signature for the same key"
    );

    // Automated freshness > 86,400 s is rejected by policy.
    let bad_automated = make_root(
        1,
        now,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE + 1,
        },
        &[&r1, &r2, &r3],
        &[&t1],
        &[&r3],
        &[&r1, &r2],
    );
    assert!(matches!(
        parse_root(&bad_automated),
        Err(TrustError::InvalidPolicy { .. })
    ));

    // Static origin with 45-day targets succeeds with warning under 90-day policy;
    // 91-day targets is refused.
    let root_90 = make_root(
        1,
        now,
        now + 365 * 86_400,
        FreshnessPolicy::SignedHead {
            max_age_secs: MAX_SIGNED_HEAD_AGE,
        },
        &[&r1, &r2, &r3],
        &[&t1],
        &[],
        &[&r1, &r2],
    );
    let state_90 = initial_state(root_90, now);
    let targets_45 = make_targets(
        1,
        now,
        now + 45 * 86_400,
        "2222222222222222222222222222222222222222",
        &[&t1],
    );
    let ok = verify_update(
        &state_90,
        Some(now + 1),
        &[],
        None,
        &targets_45,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("45d allowed under 90d policy");
    assert_eq!(ok.warnings.len(), 1);

    let targets_91 = make_targets(
        2,
        now,
        now + 91 * 86_400,
        "3333333333333333333333333333333333333333",
        &[&t1],
    );
    assert!(matches!(
        verify_update(
            &ok.next_state,
            Some(now + 1),
            &[],
            None,
            &targets_91,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::ValidityExceedsPolicy {
            role: "targets",
            ..
        }
    ));
}

#[test]
fn seeded_faults_are_refused_unconditionally() {
    let (r1, r2, r3, t1, ts1) = (kp(41), kp(42), kp(43), kp(44), kp(45));
    let now = 1_700_000_000u64;
    let root = make_root(
        1,
        now,
        now + 365 * 86_400,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r2, &r3],
        &[&t1],
        &[&ts1],
        &[&r1, &r2],
    );
    let state = initial_state(root, now);
    let targets1 = make_targets(
        1,
        now,
        now + 10 * 86_400,
        "1111111111111111111111111111111111111111",
        &[&t1],
    );
    let ts1_bytes = make_timestamp(1, now, now + 86_400, 1, &targets1, &[&ts1]);
    let state1 = verify_update(
        &state,
        Some(now + 1),
        &[],
        Some(&ts1_bytes),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap()
    .next_state;

    // Seed 1: conflicting head at equal sequence must be refused.
    let conflict = make_targets(
        1,
        now,
        now + 10 * 86_400,
        "9999999999999999999999999999999999999999",
        &[&t1],
    );
    let ts_conflict = make_timestamp(2, now + 1, now + 86_400, 1, &conflict, &[&ts1]);
    assert_eq!(
        verify_update(
            &state1,
            Some(now + 2),
            &[],
            Some(&ts_conflict),
            &conflict,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::ImmutableConflict { seq: 1 }
    );

    // Seed 2: timestamp bound to seq 1 paired with targets seq 2 must be refused.
    let targets2 = make_targets(
        2,
        now + 2,
        now + 10 * 86_400,
        "8888888888888888888888888888888888888888",
        &[&t1],
    );
    assert!(matches!(
        verify_update(
            &state1,
            Some(now + 3),
            &[],
            Some(&ts1_bytes),
            &targets2,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::TimestampBindingMismatch { .. }
    ));

    // Seed 3: missing timestamp under automated root must be refused.
    assert_eq!(
        verify_update(
            &state1,
            Some(now + 3),
            &[],
            None,
            &targets2,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .unwrap_err()
        .error,
        TrustError::TimestampRequired
    );
}

#[test]
fn w10_root_rotation_signature_work_is_bounded_at_1_and_8_steps() {
    let (r1, r2, r3, t1) = (kp(51), kp(52), kp(53), kp(54));
    let now = 1_700_000_000u64;
    let run_steps = |steps: usize, max_per_role: usize| {
        let root1 = make_root(
            1,
            now,
            now + 365 * 86_400,
            FreshnessPolicy::SignedHead {
                max_age_secs: DEFAULT_SIGNED_HEAD_MAX_AGE,
            },
            &[&r1, &r2, &r3],
            &[&t1],
            &[],
            &[&r1, &r2],
        );
        let state = initial_state(root1, now);
        let chain_owned: Vec<Vec<u8>> = (2..=(steps as u64 + 1))
            .map(|v| {
                make_root(
                    v,
                    now + v,
                    now + 365 * 86_400,
                    FreshnessPolicy::SignedHead {
                        max_age_secs: DEFAULT_SIGNED_HEAD_MAX_AGE,
                    },
                    &[&r1, &r2, &r3],
                    &[&t1],
                    &[],
                    &[&r1, &r2],
                )
            })
            .collect();
        let chain_refs: Vec<&[u8]> = chain_owned.iter().map(|b| b.as_slice()).collect();
        let targets = make_targets(
            1,
            now + 10,
            now + 30 * 86_400,
            "abababababababababababababababababababab",
            &[&t1],
        );
        verify_update(
            &state,
            Some(now + 20),
            &chain_refs,
            None,
            &targets,
            &RingEd25519Verifier,
            VerifierPolicy {
                max_sig_checks_per_role: max_per_role,
            },
        )
    };
    let one = run_steps(1, MAX_SIGS_PER_ROLE).expect("1 step");
    let eight = run_steps(8, MAX_SIGS_PER_ROLE).expect("8 steps");
    assert_eq!(one.counts.root_steps, 1);
    assert_eq!(eight.counts.root_steps, 8);
    assert!(one.counts.root_sig_checks <= 2 * MAX_SIGS_PER_ROLE);
    assert!(eight.counts.root_sig_checks <= 2 * MAX_SIGS_PER_ROLE * 8);
    assert_eq!(eight.counts.root_sig_checks, one.counts.root_sig_checks * 8);
    assert!(matches!(
        run_steps(1, 1).unwrap_err().error,
        TrustError::WorkBoundExceeded { .. }
    ));

    // Prepending 14 distinct bogus signatures (7 per root key) before the 2 valid
    // threshold-2 signatures (16 total == MAX_SIGS_PER_ROLE) MUST still verify and
    // never freeze revocation.
    let (r_solo1, r_solo2, t_solo) = (kp(91), kp(92), kp(93));
    let root1_solo = make_root(
        1,
        now,
        now + 365 * 86_400,
        FreshnessPolicy::SignedHead {
            max_age_secs: DEFAULT_SIGNED_HEAD_MAX_AGE,
        },
        &[&r_solo1, &r_solo2],
        &[&t_solo],
        &[],
        &[&r_solo1, &r_solo2],
    );
    let r2_payload = serialize_root(&RootMetadata {
        domain: "exact.toolchain".into(),
        channel: "stable".into(),
        version: 2,
        issued_at: now + 10,
        expires_at: now + 365 * 86_400,
        freshness: FreshnessPolicy::SignedHead {
            max_age_secs: DEFAULT_SIGNED_HEAD_MAX_AGE,
        },
        max_targets_validity: MAX_SIGNED_HEAD_AGE,
        root: role_keys(2, &[&r_solo1, &r_solo2]),
        targets: role_keys(1, &[&t_solo]),
        timestamp: RoleKeys {
            threshold: 0,
            keys: vec![],
        },
    });
    let kid1 = pub_entry(&r_solo1).key_id;
    let kid2 = pub_entry(&r_solo2).key_id;
    let mut padded_sigs: Vec<SignatureEntry> = Vec::new();
    for i in 1u8..=7 {
        padded_sigs.push(SignatureEntry {
            key_id: kid1.clone(),
            signature: [i; 64],
        });
        padded_sigs.push(SignatureEntry {
            key_id: kid2.clone(),
            signature: [i.wrapping_add(100); 64],
        });
    }
    let mut good1 = [0u8; 64];
    good1.copy_from_slice(r_solo1.sign(r2_payload.as_bytes()).as_ref());
    let mut good2 = [0u8; 64];
    good2.copy_from_slice(r_solo2.sign(r2_payload.as_bytes()).as_ref());
    padded_sigs.push(SignatureEntry {
        key_id: kid1,
        signature: good1,
    });
    padded_sigs.push(SignatureEntry {
        key_id: kid2,
        signature: good2,
    });
    let root2_padded = encode_envelope(&r2_payload, &padded_sigs).into_bytes();
    let state_solo = initial_state(root1_solo, now);
    let rotated = verify_root_chain(
        &state_solo,
        Some(now + 20),
        &[root2_padded.as_slice()],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("14 bogus signatures before 2 valid signatures must not freeze revocation");
    assert_eq!(rotated.next_state.root_version, 2);
}

#[test]
fn same_sequence_timestamp_equivocation_and_u64_max_root_refused() {
    let (r1, r2) = (kp(71), kp(74));
    let t1 = kp(72);
    let ts1 = kp(73);
    let now = 1_750_000_000u64;
    let year = 365 * 86_400;

    let root1 = make_root(
        1,
        now,
        now + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r2],
        &[&t1],
        &[&ts1],
        &[&r1, &r2],
    );
    let targets1 = make_targets(1, now, now + 30 * 86_400, "rev1", &[&t1]);
    let ts_a = make_timestamp(
        1,
        now,
        now + DEFAULT_AUTOMATED_MAX_AGE,
        1,
        &targets1,
        &[&ts1],
    );
    let ts_b = make_timestamp(
        1,
        now + 10,
        now + 10 + DEFAULT_AUTOMATED_MAX_AGE,
        1,
        &targets1,
        &[&ts1],
    );

    let init = initial_state(root1, now);
    let out1 = verify_update(
        &init,
        Some(now + 20),
        &[],
        Some(&ts_a),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("first timestamp at seq 1 must verify");
    assert_eq!(out1.next_state.timestamp_seq_floor, 1);
    assert_eq!(out1.next_state.timestamp_sha256, Some(sha256_bytes(&ts_a)));

    // Identical bytes at same timestamp_seq still verify idempotently.
    let idem = verify_update(
        &out1.next_state,
        Some(now + 20),
        &[],
        Some(&ts_a),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("identical timestamp bytes at same seq must verify");
    assert_eq!(idem.next_state.timestamp_sha256, Some(sha256_bytes(&ts_a)));

    // Different timestamp bytes at the same timestamp_seq (even with identical targets binding)
    // MUST be refused as ImmutableConflict.
    let equiv = verify_update(
        &out1.next_state,
        Some(now + 20),
        &[],
        Some(&ts_b),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap_err();
    assert_eq!(equiv.error, TrustError::ImmutableConflict { seq: 1 });

    // Pre-patch upgraded state (non-zero floor with `timestamp_sha256: None`) succeeds on
    // steady-state verification, adopts the pin, and refuses subsequent equivocation.
    let mut upgraded_state = out1.next_state.clone();
    upgraded_state.timestamp_sha256 = None;
    let adopted = verify_update(
        &upgraded_state,
        Some(now + 20),
        &[],
        Some(&ts_a),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("pre-patch state with None timestamp_sha256 must adopt steady-state pin");
    assert_eq!(
        adopted.next_state.timestamp_sha256,
        Some(sha256_bytes(&ts_a))
    );
    let after_adopt_equiv = verify_update(
        &adopted.next_state,
        Some(now + 20),
        &[],
        Some(&ts_b),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap_err();
    assert_eq!(
        after_adopt_equiv.error,
        TrustError::ImmutableConflict { seq: 1 }
    );

    // Compromised online timestamp key signing `timestamp_seq = u64::MAX` must NOT
    // permanently freeze clients once root rotation replaces the timestamp key set;
    // rotating root WITHOUT changing the timestamp key still preserves the floor.
    let ts_poison = make_timestamp(
        u64::MAX,
        now + 15,
        now + 15 + DEFAULT_AUTOMATED_MAX_AGE,
        1,
        &targets1,
        &[&ts1],
    );
    let poisoned = verify_update(
        &out1.next_state,
        Some(now + 20),
        &[],
        Some(&ts_poison),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("valid ts1-signed u64::MAX timestamp verifies before key revocation");
    assert_eq!(poisoned.next_state.timestamp_seq_floor, u64::MAX);

    let (r3, ts2) = (kp(75), kp(76));
    let root2_same_ts = make_root(
        2,
        now + 25,
        now + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r3],
        &[&t1],
        &[&ts1],
        &[&r1, &r2, &r3],
    );
    let same_ts_rot = verify_root_chain(
        &poisoned.next_state,
        Some(now + 30),
        &[root2_same_ts.as_slice()],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap();
    assert_eq!(same_ts_rot.next_state.timestamp_seq_floor, u64::MAX);

    // Attack: rotating `{ts1}` -> empty (`SignedHead`) -> `{ts1}` OR `{ts1}` -> `{ts1, ts2}`
    // MUST NOT reset the floor because burned key `ts1` still meets the role!
    let root2_empty_ts = make_root(
        2,
        now + 25,
        now + year,
        FreshnessPolicy::SignedHead {
            max_age_secs: DEFAULT_SIGNED_HEAD_MAX_AGE,
        },
        &[&r1, &r3],
        &[&t1],
        &[],
        &[&r1, &r2, &r3],
    );
    let root3_back_to_ts1 = make_root(
        3,
        now + 26,
        now + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r3],
        &[&t1],
        &[&ts1],
        &[&r1, &r3],
    );
    let ts1_replay_seq1 = make_timestamp(
        1,
        now + 30,
        now + 30 + DEFAULT_AUTOMATED_MAX_AGE,
        1,
        &targets1,
        &[&ts1],
    );
    let roundtrip_err = verify_update(
        &poisoned.next_state,
        Some(now + 35),
        &[root2_empty_ts.as_slice(), root3_back_to_ts1.as_slice()],
        Some(&ts1_replay_seq1),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap_err();
    assert_eq!(
        roundtrip_err.error,
        TrustError::TimestampRollback {
            seq: 1,
            floor: u64::MAX,
        }
    );

    let root2_overlap_ts = make_root(
        2,
        now + 25,
        now + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r3],
        &[&t1],
        &[&ts1, &ts2],
        &[&r1, &r2, &r3],
    );
    let overlap_err = verify_update(
        &poisoned.next_state,
        Some(now + 35),
        &[root2_overlap_ts.as_slice()],
        Some(&ts1_replay_seq1),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap_err();
    assert_eq!(
        overlap_err.error,
        TrustError::TimestampRollback {
            seq: 1,
            floor: u64::MAX,
        }
    );

    // Legitimate recovery across empty SignedHead step to a DISJOINT key `{ts2}` DOES recover!
    let root3_disjoint_ts2 = make_root(
        3,
        now + 26,
        now + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r3],
        &[&t1],
        &[&ts2],
        &[&r1, &r3],
    );
    let ts2_fresh = make_timestamp(
        1,
        now + 30,
        now + 30 + DEFAULT_AUTOMATED_MAX_AGE,
        1,
        &targets1,
        &[&ts2],
    );
    let recovered_via_sh = verify_update(
        &poisoned.next_state,
        Some(now + 35),
        &[root2_empty_ts.as_slice(), root3_disjoint_ts2.as_slice()],
        Some(&ts2_fresh),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("disjoint timestamp key rotation across SignedHead must recover");
    assert_eq!(recovered_via_sh.next_state.timestamp_seq_floor, 1);

    let root2_new_ts = make_root(
        2,
        now + 25,
        now + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r3],
        &[&t1],
        &[&ts2],
        &[&r1, &r2, &r3],
    );
    let recovered = verify_update(
        &poisoned.next_state,
        Some(now + 35),
        &[root2_new_ts.as_slice()],
        Some(&ts2_fresh),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .expect("rotating timestamp key must reset client timestamp epoch and recover from u64::MAX");
    assert_eq!(recovered.next_state.timestamp_seq_floor, 1);
    assert_eq!(
        recovered.next_state.timestamp_sha256,
        Some(sha256_bytes(&ts2_fresh))
    );

    // A crafted root at version u64::MAX cannot chain to another u64::MAX root.
    let max_root_a = make_root(
        u64::MAX,
        now,
        now + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r2],
        &[&t1],
        &[&ts1],
        &[&r1, &r2],
    );
    let max_root_b = make_root(
        u64::MAX,
        now + 10,
        now + 10 + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r2],
        &[&t1],
        &[&ts1],
        &[&r1, &r2],
    );
    let mut max_state = initial_state(max_root_a, now);
    max_state.root_version = u64::MAX;
    let overflow = verify_root_chain(
        &max_state,
        Some(now + 20),
        &[max_root_b.as_slice()],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap_err();
    assert_eq!(
        overflow.error,
        TrustError::InvalidPolicy {
            detail: "root version overflow",
        }
    );

    // Batched root chain `{ts1} -> {ts1, ts2} -> {ts2}` in a single update MUST
    // union `ts2` during step 1 so step 2 is NOT disjoint and CANNOT reset the
    // burned `u64::MAX` timestamp floor.
    let root2_union = make_root(
        2,
        now + 22,
        now + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r3],
        &[&t1],
        &[&ts1, &ts2],
        &[&r1, &r2, &r3],
    );
    let root3_drop_ts1 = make_root(
        3,
        now + 24,
        now + year,
        FreshnessPolicy::Automated {
            max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
        },
        &[&r1, &r3],
        &[&t1],
        &[&ts2],
        &[&r1, &r3],
    );
    let batched_err = verify_update(
        &poisoned.next_state,
        Some(now + 35),
        &[root2_union.as_slice(), root3_drop_ts1.as_slice()],
        Some(&ts2_fresh),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap_err();
    assert_eq!(
        batched_err.error,
        TrustError::TimestampRollback {
            seq: 1,
            floor: u64::MAX,
        }
    );
    let batched_state = batched_err
        .rotated_root
        .expect("rotated root state persisted");
    assert_eq!(batched_state.timestamp_seq_floor, u64::MAX);
    assert_eq!(
        batched_state.timestamp_floor_keys.as_ref().map(Vec::len),
        Some(2)
    );

    // Batched AND multi-fetch `{ts1} -> {ts2} -> {ts1}` MUST NOT launder the
    // burned key `ts1` back into a fresh sequence space.
    let auto = FreshnessPolicy::Automated {
        max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
    };
    let root3_back_to_ts1 = make_root(
        3,
        now + 28,
        now + year,
        auto,
        &[&r1, &r3],
        &[&t1],
        &[&ts1],
        &[&r1, &r3],
    );
    let ts1_low = make_timestamp(1, now + 30, now + 3600, 1, &targets1, &[&ts1]);
    let launder_batch = verify_update(
        &poisoned.next_state,
        Some(now + 35),
        &[root2_new_ts.as_slice(), root3_back_to_ts1.as_slice()],
        Some(&ts1_low),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap_err();
    assert_eq!(
        launder_batch.error,
        TrustError::TimestampRollback {
            seq: 1,
            floor: u64::MAX
        }
    );
    let step1_only = verify_root_chain(
        &poisoned.next_state,
        Some(now + 35),
        &[root2_new_ts.as_slice()],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap();
    let launder_two_fetch = verify_update(
        &step1_only.next_state,
        Some(now + 35),
        &[root3_back_to_ts1.as_slice()],
        Some(&ts1_low),
        &targets1,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .unwrap_err();
    assert_eq!(
        launder_two_fetch.error,
        TrustError::TimestampRollback {
            seq: 1,
            floor: u64::MAX
        }
    );
}
