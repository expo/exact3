//! LLP 1210.007 D1 TUF-only toolchain publication and trust-root management helpers.
//!
//! Emits canonical `exact-trust-v1:{root,targets,timestamp}` signed envelopes,
//! self-verifying every generated artifact through `exact-trust` before writing
//! through descriptor-confined `openat`/`renameat` operations with immutable
//! versioned root files.
use crate::local::directory;
use crate::release::ReleaseTarget;
pub use crate::trust_publish_origin::{
    next_timestamp_floor, origin_floor_state, origin_floor_state_with_signer,
    origin_has_trust_metadata, require_origin_trust_matches_target,
    require_origin_trust_matches_target_with_signer, root_dir_time_floor_at, write_or_sync_root_at,
    write_or_sync_root_at_with_options, write_origin_trust_metadata,
    write_origin_trust_metadata_at, write_origin_trust_metadata_with_signer, OriginFloorState,
    PreparedOriginTrust,
};
use crate::{digest, io, refuse, Result};
use exact_trust::{
    verify_release, verify_root_chain, verify_root_self_signature, FreshnessPolicy,
    RingEd25519Verifier, TrustState, VerifierPolicy,
};
use ring::signature::{Ed25519KeyPair, KeyPair};
#[cfg(target_os = "macos")]
use rustix::fs::readlinkat;
use rustix::{
    fs::{mkdirat, openat, Mode, OFlags},
    io::Errno,
};
use std::{collections::BTreeMap, fs::File, path::Path};

pub const TRUST_SUBDIR: &str = "trust";
pub const TARGETS_FILE: &str = "targets.txt";
pub const TIMESTAMP_FILE: &str = "timestamp.txt";
pub const CHECKPOINT_LIMIT: usize = 64 * 1024;
const CHECKPOINT_HEADER: &str = "exact-trust-v1-origin:active";

/// Signed origin-local monotonic high-water checkpoint (domain-separated from
/// client-facing `exact-trust-v1:*` documents, signed by the active root's
/// `targets` key threshold). Commits to the latest published targets, the
/// durable `timestamp_seq_floor` (preserved across `SignedHead` transitions),
/// the latest `timestamp.txt` digest, and `time_floor`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginCheckpoint {
    pub domain: String,
    pub channel: String,
    pub root_version: u64,
    pub root_sha256: [u8; 32],
    pub targets_seq: u64,
    pub targets_sha256: [u8; 32],
    pub timestamp_seq_floor: u64,
    pub timestamp_sha256: Option<[u8; 32]>,
    pub time_floor: u64,
}

fn sync_existing_parent(parent: &File, is_root: bool) -> Result<()> {
    match parent.sync_all() {
        Ok(()) => Ok(()),
        // Read-only or synthetic root mounts (such as `/`) cannot be synced;
        // real I/O or permission errors on non-root ancestors still surface.
        Err(err)
            if is_root
                && matches!(
                    err.kind(),
                    std::io::ErrorKind::ReadOnlyFilesystem
                        | std::io::ErrorKind::PermissionDenied
                        | std::io::ErrorKind::InvalidInput
                ) =>
        {
            Ok(())
        }
        Err(err) => Err(io(err)),
    }
}

/// Traverses `path` component by component from a retained directory descriptor,
/// creating missing segments with `mkdirat` and opening each segment with
/// `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`. Rejects `..` and any non-system
/// symlinked ancestor or leaf before creating directories.
pub fn ensure_directory_confined(path: &Path) -> Result<File> {
    open_directory_confined_inner(path, true)
}

/// Opens an existing directory strictly component by component with
/// `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`, never creating missing segments and
/// rejecting `..` and non-system symlinks.
pub fn open_existing_directory_confined(path: &Path) -> Result<File> {
    open_directory_confined_inner(path, false)
}

fn open_directory_confined_inner(path: &Path, create: bool) -> Result<File> {
    use std::path::Component;
    let mut is_root = false;
    let mut current: Option<File> = None;
    for component in path.components() {
        match component {
            Component::RootDir => {
                current = Some(directory(rustix::fs::CWD, Path::new("/"))?);
                is_root = true;
            }
            Component::CurDir => {
                if current.is_none() {
                    current = Some(directory(rustix::fs::CWD, Path::new("."))?);
                }
            }
            Component::ParentDir | Component::Prefix(_) => {
                return Err(refuse(
                    "toolchain.origin-invalid",
                    format!(
                        "path must not contain parent or prefix segments: {}",
                        path.display()
                    ),
                ));
            }
            Component::Normal(part) => {
                let parent = match &current {
                    Some(fd) => fd,
                    None => {
                        current = Some(directory(rustix::fs::CWD, Path::new("."))?);
                        current.as_ref().expect("opened cwd")
                    }
                };
                let next = match openat(
                    parent,
                    part,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                ) {
                    Ok(fd) => {
                        sync_existing_parent(parent, is_root)?;
                        File::from(fd)
                    }
                    Err(Errno::NOENT) if create => {
                        match mkdirat(parent, part, Mode::from_bits_truncate(0o755)) {
                            Ok(()) | Err(Errno::EXIST) => parent.sync_all().map_err(io)?,
                            Err(e) => return Err(io(e)),
                        }
                        directory(parent, Path::new(part))?
                    }
                    Err(Errno::NOENT) => {
                        return Err(refuse(
                            "toolchain.trust-refused",
                            format!("directory does not exist: {}", path.display()),
                        ));
                    }
                    #[cfg(target_os = "macos")]
                    Err(Errno::LOOP | Errno::NOTDIR) if is_root => {
                        let name = part.to_str().unwrap_or("");
                        let expected_target = match name {
                            "var" => Some("private/var"),
                            "tmp" => Some("private/tmp"),
                            "etc" => Some("private/etc"),
                            _ => None,
                        };
                        let matches_system_link = expected_target.is_some_and(|want| {
                            readlinkat(parent, part, Vec::new())
                                .ok()
                                .and_then(|s| s.into_string().ok())
                                .as_deref()
                                == Some(want)
                        });
                        if !matches_system_link {
                            return Err(refuse(
                                "toolchain.origin-invalid",
                                format!("refusing symlink component {}", path.display()),
                            ));
                        }
                        let private_fd = directory(parent, Path::new("private"))?;
                        directory(&private_fd, Path::new(part))?
                    }
                    Err(e) => {
                        return Err(refuse(
                            "toolchain.origin-invalid",
                            format!("use a real directory for {}: {e}", path.display()),
                        ));
                    }
                };
                current = Some(next);
                is_root = false;
            }
        }
    }
    current.ok_or_else(|| refuse("toolchain.origin-invalid", "empty directory path"))
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sorted_key_lines(pubkeys: &[[u8; 32]]) -> Result<Vec<(String, String)>> {
    let mut map = BTreeMap::new();
    for pubkey in pubkeys {
        let kid = digest(pubkey);
        let pub_hex = hex_encode(pubkey);
        if map.insert(kid, pub_hex).is_some() {
            return Err(refuse(
                "toolchain.trust-refused",
                "duplicate public key in trust role key set",
            ));
        }
    }
    if map.is_empty() {
        return Err(refuse(
            "toolchain.trust-refused",
            "trust role key set must contain at least one key",
        ));
    }
    Ok(map.into_iter().collect())
}

fn sign_envelope(payload: &str, signers: &[&Ed25519KeyPair]) -> Result<Vec<u8>> {
    if signers.is_empty() {
        return Err(refuse(
            "toolchain.trust-refused",
            "at least one signer key is required",
        ));
    }
    let mut sigs = BTreeMap::new();
    for signer in signers {
        let pubkey: [u8; 32] = signer.public_key().as_ref().try_into().map_err(|_| {
            refuse(
                "toolchain.key-unavailable",
                "Ed25519 public key must be 32 bytes",
            )
        })?;
        let kid = digest(&pubkey);
        let sig = signer.sign(payload.as_bytes());
        sigs.insert(kid, hex_encode(sig.as_ref()));
    }
    let mut out = String::with_capacity(payload.len() + 256);
    out.push_str(payload);
    out.push_str("\n---\n");
    for (kid, sig_hex) in sigs {
        out.push_str(&format!("sig {kid} {sig_hex}\n"));
    }
    Ok(out.into_bytes())
}

fn format_freshness(freshness: FreshnessPolicy) -> String {
    match freshness {
        FreshnessPolicy::Automated { max_age_secs } => format!("automated:{max_age_secs}"),
        FreshnessPolicy::SignedHead { max_age_secs } => format!("signed-head:{max_age_secs}"),
    }
}

#[allow(clippy::too_many_arguments)]
fn format_root_payload(
    domain: &str,
    channel: &str,
    version: u64,
    issued_at: u64,
    expires_at: u64,
    freshness: FreshnessPolicy,
    max_targets_validity: u64,
    root_threshold: u8,
    root_pubkeys: &[[u8; 32]],
    targets_threshold: u8,
    targets_pubkeys: &[[u8; 32]],
    timestamp_threshold: u8,
    timestamp_pubkeys: &[[u8; 32]],
) -> Result<String> {
    let rk = sorted_key_lines(root_pubkeys)?;
    let tk = sorted_key_lines(targets_pubkeys)?;
    let sk = sorted_key_lines(timestamp_pubkeys)?;
    let mut out = String::new();
    out.push_str("exact-trust-v1:root\n");
    out.push_str(&format!("domain {domain}\n"));
    out.push_str(&format!("channel {channel}\n"));
    out.push_str(&format!("version {version}\n"));
    out.push_str(&format!("issued_at {issued_at}\n"));
    out.push_str(&format!("expires_at {expires_at}\n"));
    out.push_str(&format!("freshness {}\n", format_freshness(freshness)));
    out.push_str(&format!("max_targets_validity {max_targets_validity}\n"));
    out.push_str(&format!("root_threshold {root_threshold}\n"));
    out.push_str(&format!("root_keys {}\n", rk.len()));
    for (kid, pub_hex) in rk {
        out.push_str(&format!("{kid} {pub_hex}\n"));
    }
    out.push_str(&format!("targets_threshold {targets_threshold}\n"));
    out.push_str(&format!("targets_keys {}\n", tk.len()));
    for (kid, pub_hex) in tk {
        out.push_str(&format!("{kid} {pub_hex}\n"));
    }
    out.push_str(&format!("timestamp_threshold {timestamp_threshold}\n"));
    out.push_str(&format!("timestamp_keys {}\n", sk.len()));
    for (kid, pub_hex) in sk {
        out.push_str(&format!("{kid} {pub_hex}\n"));
    }
    if out.ends_with('\n') {
        out.pop();
    }
    Ok(out)
}

fn pubkeys_of(keys: &[&Ed25519KeyPair]) -> Result<Vec<[u8; 32]>> {
    keys.iter()
        .map(|kp| {
            kp.public_key().as_ref().try_into().map_err(|_| {
                refuse(
                    "toolchain.key-unavailable",
                    "Ed25519 public key must be 32 bytes",
                )
            })
        })
        .collect()
}

/// Generates and self-verifies an initial v1 `exact-trust-v1:root` envelope.
#[allow(clippy::too_many_arguments)]
pub fn init_root(
    domain: &str,
    channel: &str,
    freshness: FreshnessPolicy,
    max_targets_validity: u64,
    now: u64,
    expires_at: u64,
    root_signers: &[&Ed25519KeyPair],
    targets_pubkeys: &[[u8; 32]],
    timestamp_pubkeys: &[[u8; 32]],
    root_threshold: u8,
    targets_threshold: u8,
    timestamp_threshold: u8,
) -> Result<Vec<u8>> {
    let root_pubkeys = pubkeys_of(root_signers)?;
    let payload = format_root_payload(
        domain,
        channel,
        1,
        now,
        expires_at,
        freshness,
        max_targets_validity,
        root_threshold,
        &root_pubkeys,
        targets_threshold,
        targets_pubkeys,
        timestamp_threshold,
        timestamp_pubkeys,
    )?;
    let envelope = sign_envelope(&payload, root_signers)?;
    verify_root_self_signature(
        &envelope,
        Some(now),
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("generated root failed verification: {e}"),
        )
    })?;
    Ok(envelope)
}

/// Authenticates a previously issued root's structure and self-signature at its
/// own `issued_at`, independent of the local wall clock, so backward clock jumps
/// never block rotating a compromised or expired root.
pub fn verify_prior_root_self_signed(prev_root_bytes: &[u8]) -> Result<exact_trust::RootMetadata> {
    let (_, meta) = exact_trust::parse_root(prev_root_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("previous root invalid: {e}"),
        )
    })?;
    verify_root_self_signature(
        prev_root_bytes,
        Some(meta.issued_at),
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("previous root failed verification: {e}"),
        )
    })
}

/// Authenticates a previously issued root for rotation: verifies structure,
/// self-signature at its own `issued_at`, and rejects future-dated issuance
/// relative to `now`, while permitting an expired prior root to sign its
/// unexpired `version + 1` successor.
pub fn verify_prior_root_for_rotation(
    prev_root_bytes: &[u8],
    now: u64,
) -> Result<exact_trust::RootMetadata> {
    let meta = verify_prior_root_self_signed(prev_root_bytes)?;
    if meta.issued_at > now.saturating_add(exact_trust::CLOCK_SKEW_SECS) {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "previous root issued_at {} is ahead of clock {now}",
                meta.issued_at
            ),
        ));
    }
    Ok(meta)
}

/// Rotates an existing verified root (including an expired prior root)
/// to `version + 1` with dual-threshold signatures from both the previous root
/// signers and the new root signers, verifying the step and successor expiry
/// through `exact_trust::verify_root_chain` before returning.
#[allow(clippy::too_many_arguments)]
pub fn rotate_root(
    prev_root_bytes: &[u8],
    now: u64,
    expires_at: u64,
    freshness: FreshnessPolicy,
    max_targets_validity: u64,
    old_root_signers: &[&Ed25519KeyPair],
    new_root_signers: &[&Ed25519KeyPair],
    new_targets_pubkeys: &[[u8; 32]],
    new_timestamp_pubkeys: &[[u8; 32]],
    root_threshold: u8,
    targets_threshold: u8,
    timestamp_threshold: u8,
) -> Result<Vec<u8>> {
    let prev = verify_prior_root_self_signed(prev_root_bytes)?;
    let issued_at = now.max(prev.issued_at);
    let new_root_pubkeys = pubkeys_of(new_root_signers)?;
    let next_version = prev
        .version
        .checked_add(1)
        .ok_or_else(|| refuse("toolchain.trust-refused", "root version overflow"))?;
    let payload = format_root_payload(
        &prev.domain,
        &prev.channel,
        next_version,
        issued_at,
        expires_at,
        freshness,
        max_targets_validity,
        root_threshold,
        &new_root_pubkeys,
        targets_threshold,
        new_targets_pubkeys,
        timestamp_threshold,
        new_timestamp_pubkeys,
    )?;
    let mut combined = Vec::with_capacity(old_root_signers.len() + new_root_signers.len());
    combined.extend_from_slice(old_root_signers);
    combined.extend_from_slice(new_root_signers);
    let next_envelope = sign_envelope(&payload, &combined)?;
    let prior_state = TrustState {
        domain: prev.domain,
        channel: prev.channel,
        root_version: prev.version,
        root_bytes: prev_root_bytes.to_vec(),
        timestamp_seq_floor: 0,
        timestamp_sha256: None,
        timestamp_floor_keys: None,
        targets_seq_floor: 0,
        targets_sha256: [0u8; 32],
        time_floor: prev.issued_at.min(issued_at),
    };
    verify_root_chain(
        &prior_state,
        Some(issued_at),
        &[next_envelope.as_slice()],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("rotated root chain failed verification: {}", e.error),
        )
    })?;
    Ok(next_envelope)
}

/// Signs canonical `targets` (and `timestamp` when the root's freshness policy is
/// `Automated`) matching `target`, self-verifying the full bundle against `root_bytes`.
#[allow(clippy::too_many_arguments)]
pub fn sign_targets_and_timestamp(
    root_bytes: &[u8],
    target: &ReleaseTarget,
    record_len: u64,
    qualification_sha256: Option<&str>,
    timestamp_seq: u64,
    now: u64,
    targets_signers: &[&Ed25519KeyPair],
    timestamp_signers: &[&Ed25519KeyPair],
) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
    sign_targets_and_timestamp_with_options(
        root_bytes,
        target,
        record_len,
        qualification_sha256,
        timestamp_seq,
        now,
        targets_signers,
        timestamp_signers,
        false,
    )
}

/// Signs canonical `targets` (and `timestamp` under `Automated`), optionally
/// allowing already-committed targets whose wall-clock validity elapsed before
/// crash recovery (`allow_expired_targets`, used exclusively by `--repair-head`).
/// Root validity at `now`, timestamp freshness at `now`, signatures, and digest
/// bindings remain strictly enforced.
#[allow(clippy::too_many_arguments)]
pub fn sign_targets_and_timestamp_with_options(
    root_bytes: &[u8],
    target: &ReleaseTarget,
    record_len: u64,
    qualification_sha256: Option<&str>,
    timestamp_seq: u64,
    now: u64,
    targets_signers: &[&Ed25519KeyPair],
    timestamp_signers: &[&Ed25519KeyPair],
    allow_expired_targets: bool,
) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
    let root = verify_root_self_signature(
        root_bytes,
        Some(now),
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("trust root invalid: {e}"),
        )
    })?;
    let validity = match root.freshness {
        FreshnessPolicy::Automated { .. } => root.max_targets_validity,
        FreshnessPolicy::SignedHead { max_age_secs } => root.max_targets_validity.min(max_age_secs),
    };
    let issued_at = target.issued_at;
    let expires_at = issued_at.saturating_add(validity);
    let mut payload = format!(
        "exact-trust-v1:targets\ndomain {}\nchannel {}\nsequence {}\nissued_at {}\nexpires_at {}\ntarget {}\ncommit {}\nmanifest_sha256 {}\nmanifest_bytes {}\ncore_sha256 {}",
        root.domain,
        root.channel,
        target.sequence,
        issued_at,
        expires_at,
        target.target,
        target.commit,
        target.record_sha256,
        record_len,
        target.core_sha256,
    );
    if let Some(qhash) = qualification_sha256 {
        payload.push_str(&format!("\nqualification_sha256 {qhash}"));
    }
    let targets_bytes = sign_envelope(&payload, targets_signers)?;
    let timestamp_bytes = match root.freshness {
        FreshnessPolicy::Automated { max_age_secs } => {
            let ts_issued = now.max(issued_at);
            let ts_expires = ts_issued.saturating_add(max_age_secs);
            let targets_hash = digest(&targets_bytes);
            let ts_payload = format!(
                "exact-trust-v1:timestamp\ndomain {}\nchannel {}\ntimestamp_seq {}\nissued_at {}\nexpires_at {}\ntargets_sequence {}\ntargets_sha256 {}",
                root.domain,
                root.channel,
                timestamp_seq,
                ts_issued,
                ts_expires,
                target.sequence,
                targets_hash,
            );
            Some(sign_envelope(&ts_payload, timestamp_signers)?)
        }
        FreshnessPolicy::SignedHead { .. } => None,
    };
    let state = TrustState {
        domain: root.domain,
        channel: root.channel,
        root_version: root.version,
        root_bytes: root_bytes.to_vec(),
        timestamp_seq_floor: 0,
        timestamp_sha256: None,
        timestamp_floor_keys: None,
        targets_seq_floor: 0,
        targets_sha256: [0u8; 32],
        time_floor: root.issued_at.min(now),
    };
    let vr = verify_root_chain(
        &state,
        Some(now),
        &[],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("root check failed: {}", e.error),
        )
    })?;
    if let Err(err) = verify_release(
        &vr,
        Some(now),
        timestamp_bytes.as_deref(),
        &targets_bytes,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    ) {
        if allow_expired_targets && matches!(err, exact_trust::TrustError::TargetsExpired { .. }) {
            verify_expired_repair_bundle(
                &vr.root,
                &targets_bytes,
                timestamp_bytes.as_deref(),
                now,
            )?;
            eprintln!(
                "Warning: repaired targets at sequence {} expired at {expires_at}; publish a fresh sequence immediately",
                target.sequence
            );
        } else {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("generated targets/timestamp failed verification: {err}"),
            ));
        }
    }
    Ok((targets_bytes, timestamp_bytes))
}

fn verify_expired_repair_bundle(
    root: &exact_trust::RootMetadata,
    targets_bytes: &[u8],
    timestamp_bytes: Option<&[u8]>,
    now: u64,
) -> Result<()> {
    if !verify_targets_against_root(targets_bytes, root) {
        return Err(refuse(
            "toolchain.trust-refused",
            "repaired targets failed signature verification against root",
        ));
    }
    let (_, targets_meta) = exact_trust::parse_targets(targets_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("repaired targets invalid: {e}"),
        )
    })?;
    let validity = match root.freshness {
        FreshnessPolicy::Automated { .. } => root.max_targets_validity,
        FreshnessPolicy::SignedHead { max_age_secs } => root.max_targets_validity.min(max_age_secs),
    };
    if targets_meta.domain != root.domain
        || targets_meta.channel != root.channel
        || targets_meta.expires_at < targets_meta.issued_at
        || targets_meta.expires_at - targets_meta.issued_at > validity
    {
        return Err(refuse(
            "toolchain.trust-refused",
            "repaired targets violate root domain, channel, or validity policy",
        ));
    }
    match (root.freshness, timestamp_bytes) {
        (FreshnessPolicy::Automated { max_age_secs }, Some(tsb)) => {
            let Some(ts_meta) = verify_timestamp_against_roots(tsb, std::slice::from_ref(root))
            else {
                return Err(refuse(
                    "toolchain.trust-refused",
                    "repaired timestamp failed signature verification against root",
                ));
            };
            if !targets_binds_timestamp(root, targets_bytes, &ts_meta)
                || ts_meta.expires_at < ts_meta.issued_at
                || ts_meta.expires_at - ts_meta.issued_at > max_age_secs
                || ts_meta.issued_at > now.saturating_add(exact_trust::CLOCK_SKEW_SECS)
                || now > ts_meta.expires_at
            {
                return Err(refuse(
                    "toolchain.trust-refused",
                    "repaired timestamp failed binding or freshness verification",
                ));
            }
        }
        (FreshnessPolicy::SignedHead { .. }, None) => {}
        _ => {
            return Err(refuse(
                "toolchain.trust-refused",
                "repaired timestamp presence disagrees with root freshness policy",
            ));
        }
    }
    Ok(())
}

fn verify_role_threshold_raw(
    role: &exact_trust::RoleKeys,
    payload: &[u8],
    signatures: &[(String, [u8; 64])],
) -> bool {
    use exact_trust::Ed25519Verifier;
    let verifier = RingEd25519Verifier;
    let mut valid_ids = std::collections::BTreeSet::new();
    let mut seen_pairs = std::collections::BTreeSet::new();
    // Match `exact_trust`'s per-key round-robin schedule so bogus copies for one
    // key cannot exhaust `MAX_SIGS_PER_ROLE` before checking other trusted keys.
    let mut per_key: Vec<(&exact_trust::PublicKeyEntry, Vec<[u8; 64]>)> =
        role.keys.iter().map(|entry| (entry, Vec::new())).collect();
    for (key_id, signature) in signatures {
        if !seen_pairs.insert((key_id.as_str(), *signature)) {
            continue;
        }
        if let Some((_, list)) = per_key
            .iter_mut()
            .find(|(entry, _)| entry.key_id == *key_id)
        {
            list.push(*signature);
        }
    }
    let max_depth = per_key
        .iter()
        .map(|(_, list)| list.len())
        .max()
        .unwrap_or(0);
    let mut checks = 0usize;
    for round in 0..max_depth {
        for (entry, list) in &per_key {
            if valid_ids.contains(entry.key_id.as_str()) {
                continue;
            }
            let Some(signature) = list.get(round) else {
                continue;
            };
            if checks >= exact_trust::MAX_SIGS_PER_ROLE {
                return false;
            }
            checks += 1;
            if verifier.verify(&entry.public_key, payload, signature) {
                valid_ids.insert(entry.key_id.as_str());
                if valid_ids.len() >= usize::from(role.threshold) {
                    return true;
                }
            }
        }
    }
    false
}

fn verify_role_threshold(role: &exact_trust::RoleKeys, env: &exact_trust::Envelope<'_>) -> bool {
    let sigs: Vec<(String, [u8; 64])> = env
        .signatures
        .iter()
        .map(|s| (s.key_id.clone(), s.signature))
        .collect();
    verify_role_threshold_raw(role, env.payload.as_bytes(), &sigs)
}

fn decode_hex_array<const N: usize>(hex: &str) -> Result<[u8; N]> {
    if hex.len() != N * 2 {
        return Err(refuse("toolchain.trust-refused", "invalid hex length"));
    }
    let mut out = [0u8; N];
    let b = hex.as_bytes();
    for i in 0..N {
        let hi = (b[i * 2] as char)
            .to_digit(16)
            .ok_or_else(|| refuse("toolchain.trust-refused", "invalid hex digit"))?;
        let lo = (b[i * 2 + 1] as char)
            .to_digit(16)
            .ok_or_else(|| refuse("toolchain.trust-refused", "invalid hex digit"))?;
        if (b[i * 2] as char).is_ascii_uppercase() || (b[i * 2 + 1] as char).is_ascii_uppercase() {
            return Err(refuse("toolchain.trust-refused", "hex must be lowercase"));
        }
        out[i] = ((hi << 4) | lo) as u8;
    }
    Ok(out)
}

fn parse_canonical_u64(raw: &str, label: &str) -> Result<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(refuse(
            "toolchain.trust-refused",
            format!("invalid {label}"),
        ));
    }
    if raw.len() > 1 && raw.starts_with('0') {
        return Err(refuse(
            "toolchain.trust-refused",
            format!("non-canonical integer for {label}"),
        ));
    }
    raw.parse::<u64>()
        .map_err(|_| refuse("toolchain.trust-refused", format!("invalid {label}")))
}

pub fn format_checkpoint_payload(header: &str, cp: &OriginCheckpoint) -> String {
    let ts_hash = match cp.timestamp_sha256 {
        Some(h) => crate::release::signature_hex(&h),
        None => "none".to_owned(),
    };
    format!(
        "{header}\ndomain {}\nchannel {}\nroot_version {}\nroot_sha256 {}\ntargets_seq {}\ntargets_sha256 {}\ntimestamp_seq_floor {}\ntimestamp_sha256 {}\ntime_floor {}",
        cp.domain,
        cp.channel,
        cp.root_version,
        crate::release::signature_hex(&cp.root_sha256),
        cp.targets_seq,
        crate::release::signature_hex(&cp.targets_sha256),
        cp.timestamp_seq_floor,
        ts_hash,
        cp.time_floor,
    )
}

pub fn parse_checkpoint_with_header<'a>(
    bytes: &'a [u8],
    expected_header: &str,
) -> Result<(&'a str, OriginCheckpoint, Vec<(String, [u8; 64])>)> {
    if bytes.len() > CHECKPOINT_LIMIT {
        return Err(refuse(
            "toolchain.trust-refused",
            "origin checkpoint exceeds byte cap",
        ));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| refuse("toolchain.trust-refused", "origin checkpoint is not UTF-8"))?;
    let (payload, sig_block) = text.split_once("\n---\n").ok_or_else(|| {
        refuse(
            "toolchain.trust-refused",
            "origin checkpoint missing signature separator",
        )
    })?;
    let lines: Vec<&str> = payload.split('\n').collect();
    if lines.len() != 10 || lines[0] != expected_header {
        return Err(refuse(
            "toolchain.trust-refused",
            "origin checkpoint header or field count invalid",
        ));
    }
    let field = |idx: usize, key: &str| -> Result<&str> {
        let (k, v) = lines[idx].split_once(' ').ok_or_else(|| {
            refuse(
                "toolchain.trust-refused",
                format!("origin checkpoint missing {key}"),
            )
        })?;
        if k != key || v.is_empty() {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("origin checkpoint expected {key}"),
            ));
        }
        Ok(v)
    };
    let domain = field(1, "domain")?.to_owned();
    let channel = field(2, "channel")?.to_owned();
    let root_version = parse_canonical_u64(field(3, "root_version")?, "checkpoint root_version")?;
    let root_sha256 = decode_hex_array::<32>(field(4, "root_sha256")?)?;
    let targets_seq = parse_canonical_u64(field(5, "targets_seq")?, "checkpoint targets_seq")?;
    let targets_sha256 = decode_hex_array::<32>(field(6, "targets_sha256")?)?;
    let timestamp_seq_floor = parse_canonical_u64(
        field(7, "timestamp_seq_floor")?,
        "checkpoint timestamp_seq_floor",
    )?;
    let ts_hash_str = field(8, "timestamp_sha256")?;
    let timestamp_sha256 = if ts_hash_str == "none" {
        None
    } else {
        Some(decode_hex_array::<32>(ts_hash_str)?)
    };
    let time_floor = parse_canonical_u64(field(9, "time_floor")?, "checkpoint time_floor")?;
    let sig_lines: Vec<&str> = sig_block
        .strip_suffix('\n')
        .unwrap_or(sig_block)
        .split('\n')
        .collect();
    if sig_lines.is_empty() || sig_lines.len() > exact_trust::MAX_SIGS_PER_ROLE {
        return Err(refuse(
            "toolchain.trust-refused",
            "origin checkpoint signature count invalid",
        ));
    }
    let mut sigs = Vec::with_capacity(sig_lines.len());
    for line in sig_lines {
        let rest = line
            .strip_prefix("sig ")
            .ok_or_else(|| refuse("toolchain.trust-refused", "invalid checkpoint sig line"))?;
        let (kid, sig_hex) = rest
            .split_once(' ')
            .ok_or_else(|| refuse("toolchain.trust-refused", "invalid checkpoint sig format"))?;
        let _ = decode_hex_array::<32>(kid)?;
        let sig = decode_hex_array::<64>(sig_hex)?;
        sigs.push((kid.to_owned(), sig));
    }
    Ok((
        payload,
        OriginCheckpoint {
            domain,
            channel,
            root_version,
            root_sha256,
            targets_seq,
            targets_sha256,
            timestamp_seq_floor,
            timestamp_sha256,
            time_floor,
        },
        sigs,
    ))
}

fn parse_origin_checkpoint(
    bytes: &[u8],
) -> Result<(&str, OriginCheckpoint, Vec<(String, [u8; 64])>)> {
    parse_checkpoint_with_header(bytes, CHECKPOINT_HEADER)
}

/// Verifies a signed origin-local checkpoint against `root`'s `targets` key
/// threshold, exact root digest, and freshness policy.
pub(crate) fn verify_origin_checkpoint(
    root: &exact_trust::RootMetadata,
    root_sha256: [u8; 32],
    bytes: &[u8],
) -> Result<OriginCheckpoint> {
    let (payload, cp, sigs) = parse_origin_checkpoint(bytes)?;
    if cp.domain != root.domain
        || cp.channel != root.channel
        || cp.root_version != root.version
        || cp.root_sha256 != root_sha256
    {
        return Err(refuse(
            "toolchain.trust-refused",
            "origin checkpoint domain/channel/root mismatch",
        ));
    }
    let expects_ts = matches!(root.freshness, FreshnessPolicy::Automated { .. });
    if cp.timestamp_sha256.is_some() != expects_ts {
        return Err(refuse(
            "toolchain.trust-refused",
            "origin checkpoint timestamp digest disagrees with root freshness policy",
        ));
    }
    if !verify_role_threshold_raw(&root.targets, payload.as_bytes(), &sigs) {
        return Err(refuse(
            "toolchain.trust-refused",
            "origin checkpoint signature verification failed",
        ));
    }
    Ok(cp)
}

/// Signs and self-verifies an origin-local high-water checkpoint committing to
/// `(targets_bytes, timestamp_bytes, prior_timestamp_seq_floor, prior_time_floor)`
/// using `root_bytes`'s `targets` key threshold.
pub fn sign_origin_checkpoint(
    root_bytes: &[u8],
    targets_bytes: &[u8],
    timestamp_bytes: Option<&[u8]>,
    prior_timestamp_seq_floor: u64,
    prior_time_floor: u64,
    targets_signers: &[&Ed25519KeyPair],
) -> Result<Vec<u8>> {
    sign_origin_checkpoint_with_options(
        root_bytes,
        targets_bytes,
        timestamp_bytes,
        prior_timestamp_seq_floor,
        prior_time_floor,
        targets_signers,
        false,
    )
}

/// Signs and self-verifies an origin-local high-water checkpoint, optionally
/// permitting expired already-committed targets during `--repair-head`
/// (`allow_expired_targets = true`) while still enforcing root/timestamp freshness
/// and cryptographic bindings.
#[allow(clippy::too_many_arguments)]
pub fn sign_origin_checkpoint_with_options(
    root_bytes: &[u8],
    targets_bytes: &[u8],
    timestamp_bytes: Option<&[u8]>,
    prior_timestamp_seq_floor: u64,
    prior_time_floor: u64,
    targets_signers: &[&Ed25519KeyPair],
    allow_expired_targets: bool,
) -> Result<Vec<u8>> {
    verify_bundle_against_root_with_options(
        root_bytes,
        targets_bytes,
        timestamp_bytes,
        allow_expired_targets,
    )?;
    let (_, root_meta) = exact_trust::parse_root(root_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("candidate root invalid: {e}"),
        )
    })?;
    let (_, targets_meta) = exact_trust::parse_targets(targets_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("candidate targets invalid: {e}"),
        )
    })?;
    let (timestamp_seq_floor, time_floor) = match timestamp_bytes {
        Some(ts_bytes) => {
            let (_, ts_meta) = exact_trust::parse_timestamp(ts_bytes).map_err(|e| {
                refuse(
                    "toolchain.trust-refused",
                    format!("candidate timestamp invalid: {e}"),
                )
            })?;
            if ts_meta.timestamp_seq < prior_timestamp_seq_floor {
                return Err(refuse(
                    "toolchain.trust-refused",
                    format!(
                        "candidate timestamp_seq {} is below prior floor {}",
                        ts_meta.timestamp_seq, prior_timestamp_seq_floor
                    ),
                ));
            }
            (
                ts_meta.timestamp_seq.max(prior_timestamp_seq_floor),
                prior_time_floor
                    .max(targets_meta.issued_at)
                    .max(ts_meta.issued_at),
            )
        }
        None => (
            prior_timestamp_seq_floor,
            prior_time_floor.max(targets_meta.issued_at),
        ),
    };
    let root_hash = exact_trust::sha256_bytes(root_bytes);
    let cp = OriginCheckpoint {
        domain: root_meta.domain.clone(),
        channel: root_meta.channel.clone(),
        root_version: root_meta.version,
        root_sha256: root_hash,
        targets_seq: targets_meta.sequence,
        targets_sha256: exact_trust::sha256_bytes(targets_bytes),
        timestamp_seq_floor,
        timestamp_sha256: timestamp_bytes.map(exact_trust::sha256_bytes),
        time_floor,
    };
    let payload = format_checkpoint_payload(CHECKPOINT_HEADER, &cp);
    let envelope = sign_envelope(&payload, targets_signers)?;
    verify_origin_checkpoint(&root_meta, root_hash, &envelope)?;
    Ok(envelope)
}

/// Verifies that `bytes` is a well-formed timestamp envelope whose domain,
/// channel, and threshold Ed25519 signatures match at least one verified root.
pub(crate) fn verify_timestamp_against_roots(
    bytes: &[u8],
    roots: &[exact_trust::RootMetadata],
) -> Option<exact_trust::TimestampMetadata> {
    let (env, meta) = exact_trust::parse_timestamp(bytes).ok()?;
    for root in roots {
        if meta.domain == root.domain
            && meta.channel == root.channel
            && verify_role_threshold(&root.timestamp, &env)
        {
            return Some(meta);
        }
    }
    None
}

/// Reports whether `bytes` is a well-formed targets envelope matching `root`'s
/// domain, channel, and `targets` role signature threshold.
pub fn verify_targets_against_root(bytes: &[u8], root: &exact_trust::RootMetadata) -> bool {
    let Ok((env, meta)) = exact_trust::parse_targets(bytes) else {
        return false;
    };
    meta.domain == root.domain
        && meta.channel == root.channel
        && verify_role_threshold(&root.targets, &env)
}

pub(crate) fn targets_binds_timestamp(
    root: &exact_trust::RootMetadata,
    targets_bytes: &[u8],
    ts: &exact_trust::TimestampMetadata,
) -> bool {
    verify_targets_against_root(targets_bytes, root)
        && ts.targets_sha256 == exact_trust::sha256_bytes(targets_bytes)
        && exact_trust::parse_targets(targets_bytes)
            .is_ok_and(|(_, m)| ts.targets_sequence == m.sequence)
}

/// Authenticates an origin's live `timestamp.txt` bytes. Accepts `active_root`
/// when `active_root` is `Automated`. Predecessor-root acceptance closes
/// permanently once `active_root`'s signed checkpoint exists (`migrated == true`);
/// before migration completes, accepts `prev_root` ONLY when `prev_checkpoint`
/// (signed by `prev_root.targets`) bounds `ts.timestamp_seq` (`< floor`, or
/// `== floor` with exact `timestamp_sha256` match), `ts.issued_at <= prev_cp.time_floor`,
/// and `ts` is digest-bound to `live_targets` or `.trust-prev-targets.<v>.txt`
/// (requiring `.trust-prev-targets.<v>.txt` itself to bind `ts` whenever present).
/// Returns `(metadata, signed_by_active_root)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn verify_live_timestamp(
    active_root: &exact_trust::RootMetadata,
    prev_root: Option<&exact_trust::RootMetadata>,
    migrated: bool,
    live_targets_bytes: Option<&[u8]>,
    prev_targets_snapshot: Option<&[u8]>,
    prev_checkpoint: Option<&OriginCheckpoint>,
    ts_bytes: &[u8],
) -> Result<(exact_trust::TimestampMetadata, bool)> {
    if matches!(active_root.freshness, FreshnessPolicy::Automated { .. }) {
        if let Some(ts) =
            verify_timestamp_against_roots(ts_bytes, std::slice::from_ref(active_root))
        {
            return Ok((ts, true));
        }
    }
    if !migrated {
        if let (Some(prev), Some(prev_cp)) = (prev_root, prev_checkpoint) {
            if matches!(prev.freshness, FreshnessPolicy::Automated { .. }) {
                if let Some(ts) =
                    verify_timestamp_against_roots(ts_bytes, std::slice::from_ref(prev))
                {
                    if ts.issued_at > prev_cp.time_floor {
                        return Err(refuse(
                            "toolchain.trust-refused",
                            format!(
                                "pre-rotation {TIMESTAMP_FILE} issued_at {} exceeds previous checkpoint time floor {}",
                                ts.issued_at, prev_cp.time_floor
                            ),
                        ));
                    }
                    // Pin live predecessor timestamp to <= prev_checkpoint's targets-signed
                    // high-water marks (timestamp_seq AND targets_sequence/targets_sha256)
                    // so a revoked predecessor key can never advance or poison any floor.
                    let ts_hash = exact_trust::sha256_bytes(ts_bytes);
                    let within_checkpoint = (ts.timestamp_seq < prev_cp.timestamp_seq_floor
                        || (ts.timestamp_seq == prev_cp.timestamp_seq_floor
                            && prev_cp.timestamp_sha256 == Some(ts_hash)))
                        && (ts.targets_sequence < prev_cp.targets_seq
                            || (ts.targets_sequence == prev_cp.targets_seq
                                && ts.targets_sha256 == prev_cp.targets_sha256));
                    if !within_checkpoint {
                        return Err(refuse(
                            "toolchain.trust-refused",
                            format!(
                                "pre-rotation {TIMESTAMP_FILE} exceeds or equivocates with previous active checkpoint"
                            ),
                        ));
                    }
                    if let Some(snap) = prev_targets_snapshot {
                        if !targets_binds_timestamp(prev, snap, &ts) {
                            return Err(refuse(
                                "toolchain.trust-refused",
                                "existing pre-rotation targets snapshot does not bind live timestamp",
                            ));
                        }
                        return Ok((ts, false));
                    }
                    if let Some(live) = live_targets_bytes {
                        if targets_binds_timestamp(prev, live, &ts) {
                            return Ok((ts, false));
                        }
                    }
                }
            }
        }
    }
    Err(refuse(
        "toolchain.trust-refused",
        format!("existing origin {TIMESTAMP_FILE} failed signature verification"),
    ))
}

/// Verifies that `successor_bytes` validly chains from `prev_bytes` at `now`.
pub(crate) fn verify_root_successor(
    prev_bytes: &[u8],
    successor_bytes: &[u8],
    now: u64,
) -> std::result::Result<exact_trust::RootMetadata, String> {
    let prev = verify_prior_root_for_rotation(prev_bytes, now).map_err(|e| e.reason)?;
    let prior_state = TrustState {
        domain: prev.domain,
        channel: prev.channel,
        root_version: prev.version,
        root_bytes: prev_bytes.to_vec(),
        timestamp_seq_floor: 0,
        timestamp_sha256: None,
        timestamp_floor_keys: None,
        targets_seq_floor: 0,
        targets_sha256: [0u8; 32],
        time_floor: prev.issued_at.min(now),
    };
    verify_root_chain(
        &prior_state,
        Some(now),
        &[successor_bytes],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map(|verified| verified.root)
    .map_err(|e| e.error.to_string())
}

/// Reports whether two root metadata snapshots represent the same configuration
/// issued within clock-skew retry tolerance.
pub(crate) fn same_root_config(
    a: &exact_trust::RootMetadata,
    b: &exact_trust::RootMetadata,
) -> bool {
    a.domain == b.domain
        && a.channel == b.channel
        && a.version == b.version
        && a.issued_at.abs_diff(b.issued_at) <= exact_trust::CLOCK_SKEW_SECS
        && a.expires_at.saturating_sub(a.issued_at) == b.expires_at.saturating_sub(b.issued_at)
        && a.freshness == b.freshness
        && a.max_targets_validity == b.max_targets_validity
        && a.root == b.root
        && a.targets == b.targets
        && a.timestamp == b.timestamp
}

/// Validates that a candidate checkpoint matches the candidate `(root, targets,
/// timestamp)` bundle and strictly respects the authenticated prior origin floor.
#[allow(clippy::too_many_arguments)]
pub(crate) fn verify_candidate_checkpoint(
    active_root: &exact_trust::RootMetadata,
    active_root_sha256: [u8; 32],
    targets_bytes: &[u8],
    timestamp_bytes: Option<&[u8]>,
    checkpoint_bytes: &[u8],
    floor_targets_seq: Option<(u64, [u8; 32])>,
    floor_timestamp_seq: Option<(u64, Option<[u8; 32]>)>,
    floor_time: u64,
) -> Result<OriginCheckpoint> {
    let refused = |msg: String| Err(refuse("toolchain.trust-refused", msg));
    let conflict = |msg: String| Err(refuse("toolchain.immutable-conflict", msg));
    let cp = verify_origin_checkpoint(active_root, active_root_sha256, checkpoint_bytes)?;
    let (_, cand_targets) = exact_trust::parse_targets(targets_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("candidate targets invalid: {e}"),
        )
    })?;
    let targets_hash = exact_trust::sha256_bytes(targets_bytes);
    if cp.targets_seq != cand_targets.sequence || cp.targets_sha256 != targets_hash {
        return refused("candidate checkpoint does not match candidate targets.txt".into());
    }
    let cand_ts_meta = match timestamp_bytes {
        Some(ts_bytes) => {
            let (_, ts) = exact_trust::parse_timestamp(ts_bytes).map_err(|e| {
                refuse(
                    "toolchain.trust-refused",
                    format!("candidate timestamp invalid: {e}"),
                )
            })?;
            let ts_hash = exact_trust::sha256_bytes(ts_bytes);
            if cp.timestamp_sha256 != Some(ts_hash) || cp.timestamp_seq_floor < ts.timestamp_seq {
                return refused(
                    "candidate checkpoint does not match candidate timestamp.txt".into(),
                );
            }
            Some((ts, ts_hash))
        }
        None => {
            if cp.timestamp_sha256.is_some() {
                return refused("signed-head checkpoint must not carry a timestamp digest".into());
            }
            None
        }
    };
    if let Some((prev_seq, prev_hash)) = floor_targets_seq {
        if cand_targets.sequence < prev_seq {
            return refused(format!(
                "refusing targets sequence rollback below checkpoint floor {prev_seq} (candidate {})",
                cand_targets.sequence
            ));
        }
        if cand_targets.sequence == prev_seq && targets_hash != prev_hash {
            return conflict(format!(
                "refusing same-sequence targets equivocation against checkpoint at seq {prev_seq}"
            ));
        }
    }
    if let Some((prev_ts_floor, prev_ts_hash)) = floor_timestamp_seq {
        if cp.timestamp_seq_floor < prev_ts_floor {
            return refused(format!(
                "refusing checkpoint timestamp floor rollback: origin holds {prev_ts_floor}, candidate has {}",
                cp.timestamp_seq_floor
            ));
        }
        if let Some((ref cand_ts, cand_ts_hash)) = cand_ts_meta {
            if cand_ts.timestamp_seq < prev_ts_floor {
                return refused(format!(
                    "refusing timestamp sequence rollback below checkpoint floor {prev_ts_floor} (candidate {})",
                    cand_ts.timestamp_seq
                ));
            }
            if cand_ts.timestamp_seq == prev_ts_floor && prev_ts_hash != Some(cand_ts_hash) {
                return conflict(format!(
                    "refusing same-sequence timestamp equivocation against checkpoint floor {prev_ts_floor}"
                ));
            }
        }
    }
    let min_time_floor = floor_time
        .max(cand_targets.issued_at)
        .max(cand_ts_meta.as_ref().map_or(0, |(ts, _)| ts.issued_at));
    if cp.time_floor < min_time_floor {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "refusing checkpoint time_floor below required floor {min_time_floor} (candidate has {})",
                cp.time_floor
            ),
        ));
    }
    Ok(cp)
}

pub(crate) fn verify_bundle_against_root(
    root_bytes: &[u8],
    targets_bytes: &[u8],
    timestamp_bytes: Option<&[u8]>,
) -> Result<()> {
    verify_bundle_against_root_with_options(root_bytes, targets_bytes, timestamp_bytes, false)
}

pub(crate) fn verify_bundle_against_root_with_options(
    root_bytes: &[u8],
    targets_bytes: &[u8],
    timestamp_bytes: Option<&[u8]>,
    allow_expired_targets: bool,
) -> Result<()> {
    let (_, root_meta) = exact_trust::parse_root(root_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("candidate root invalid: {e}"),
        )
    })?;
    let (_, targets_meta) = exact_trust::parse_targets(targets_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("candidate targets invalid: {e}"),
        )
    })?;
    let mut check_now = root_meta.issued_at.max(targets_meta.issued_at);
    if let Some(ts) = timestamp_bytes {
        let (_, ts_meta) = exact_trust::parse_timestamp(ts).map_err(|e| {
            refuse(
                "toolchain.trust-refused",
                format!("candidate timestamp invalid: {e}"),
            )
        })?;
        check_now = check_now.max(ts_meta.issued_at);
    }
    let state = TrustState {
        domain: root_meta.domain,
        channel: root_meta.channel,
        root_version: root_meta.version,
        root_bytes: root_bytes.to_vec(),
        timestamp_seq_floor: 0,
        timestamp_sha256: None,
        timestamp_floor_keys: None,
        targets_seq_floor: 0,
        targets_sha256: [0u8; 32],
        time_floor: root_meta.issued_at.min(check_now),
    };
    let vr = verify_root_chain(
        &state,
        Some(check_now),
        &[],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("candidate root failed verification: {}", e.error),
        )
    })?;
    if let Err(err) = verify_release(
        &vr,
        Some(check_now),
        timestamp_bytes,
        targets_bytes,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    ) {
        if allow_expired_targets && matches!(err, exact_trust::TrustError::TargetsExpired { .. }) {
            verify_expired_repair_bundle(&vr.root, targets_bytes, timestamp_bytes, check_now)?;
        } else {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("targets/timestamp failed verification against root: {err}"),
            ));
        }
    }
    Ok(())
}

pub(crate) fn check_metadata_monotonicity(
    prev_targets_bytes: Option<&[u8]>,
    cand_targets_bytes: &[u8],
    prev_timestamp_bytes: Option<&[u8]>,
    cand_timestamp_bytes: Option<&[u8]>,
) -> Result<()> {
    let (_, cand_targets) = exact_trust::parse_targets(cand_targets_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("candidate targets invalid: {e}"),
        )
    })?;
    if let Some(prev_bytes) = prev_targets_bytes {
        let (_, prev_targets) = exact_trust::parse_targets(prev_bytes).map_err(|e| {
            refuse(
                "toolchain.trust-refused",
                format!("existing origin targets.txt invalid: {e}"),
            )
        })?;
        if cand_targets.sequence < prev_targets.sequence {
            return Err(refuse(
                "toolchain.trust-refused",
                format!(
                    "refusing targets sequence rollback: origin holds seq {}, cannot publish seq {}",
                    prev_targets.sequence, cand_targets.sequence
                ),
            ));
        }
        if cand_targets.sequence == prev_targets.sequence && cand_targets_bytes != prev_bytes {
            return Err(refuse(
                "toolchain.immutable-conflict",
                format!(
                    "refusing same-sequence targets equivocation at seq {}",
                    cand_targets.sequence
                ),
            ));
        }
    }
    if let (Some(prev_ts_bytes), Some(cand_ts_bytes)) = (prev_timestamp_bytes, cand_timestamp_bytes)
    {
        let (_, prev_ts) = exact_trust::parse_timestamp(prev_ts_bytes).map_err(|e| {
            refuse(
                "toolchain.trust-refused",
                format!("existing origin timestamp.txt invalid: {e}"),
            )
        })?;
        let (_, cand_ts) = exact_trust::parse_timestamp(cand_ts_bytes).map_err(|e| {
            refuse(
                "toolchain.trust-refused",
                format!("candidate timestamp invalid: {e}"),
            )
        })?;
        if cand_ts.timestamp_seq < prev_ts.timestamp_seq {
            return Err(refuse(
                "toolchain.trust-refused",
                format!(
                    "refusing timestamp sequence rollback: origin holds seq {}, cannot publish seq {}",
                    prev_ts.timestamp_seq, cand_ts.timestamp_seq
                ),
            ));
        }
        if cand_ts.targets_sequence < prev_ts.targets_sequence {
            return Err(refuse(
                "toolchain.trust-refused",
                format!(
                    "refusing timestamp targets_sequence rollback: origin holds seq {}, cannot publish seq {}",
                    prev_ts.targets_sequence, cand_ts.targets_sequence
                ),
            ));
        }
        if cand_ts.targets_sequence == prev_ts.targets_sequence
            && cand_ts.targets_sha256 != prev_ts.targets_sha256
        {
            return Err(refuse(
                "toolchain.immutable-conflict",
                format!(
                    "refusing timestamp equivocation on targets_sha256 at targets seq {}",
                    cand_ts.targets_sequence
                ),
            ));
        }
        if cand_ts.timestamp_seq == prev_ts.timestamp_seq && cand_ts_bytes != prev_ts_bytes {
            return Err(refuse(
                "toolchain.immutable-conflict",
                format!(
                    "refusing same-sequence timestamp equivocation at seq {}",
                    cand_ts.timestamp_seq
                ),
            ));
        }
    }
    Ok(())
}
