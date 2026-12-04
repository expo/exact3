//! TUF-only trust verification, pinned root bootstrap, atomic `.exact/trust-state.json`
//! persistence, and root-first rotation enforcement for `exact-toolchain` (LLP 1210.007 D1).
use crate::local::{directory, read_confined_optional};
use crate::release::{staged_file, sync_after_replace};
use crate::{io, refuse, Result};
use exact_trust::{
    verify_release, verify_root_chain, verify_root_self_signature, RingEd25519Verifier, TrustState,
    VerifiedOutcome, VerifierPolicy, MAX_ROOT_STEPS, ROOT_LIMIT, TARGETS_LIMIT, TIMESTAMP_LIMIT,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Permissions},
    os::unix::fs::PermissionsExt,
    path::Path,
};

pub const TRUST_STATE_REL: &str = ".exact/trust-state.json";
const TRUST_STATE_LIMIT: u64 = 32 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredTrustState {
    domain: String,
    channel: String,
    root_version: u64,
    root_text: String,
    timestamp_seq_floor: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timestamp_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timestamp_floor_keys: Option<Vec<String>>,
    targets_seq_floor: u64,
    targets_sha256: String,
    time_floor: u64,
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_decode_32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !crate::hex(s, 64) {
        return None;
    }
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(s.as_bytes().chunks_exact(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

/// Returns the pinned TUF `root.1` envelope compiled into the build
/// (`EXACT_TOOLCHAIN_ROOT_ENVELOPE`), or under opt-in `dev-authority` builds,
/// read from `EXACT_TOOLCHAIN_DEV_ROOT_PATH`.
pub fn pinned_root() -> Result<Vec<u8>> {
    if let Some(embedded) = option_env!("EXACT_TOOLCHAIN_ROOT_ENVELOPE") {
        if !embedded.is_empty() {
            return Ok(embedded.as_bytes().to_vec());
        }
    }
    #[cfg(feature = "dev-authority")]
    {
        if let Some(path) = std::env::var_os("EXACT_TOOLCHAIN_DEV_ROOT_PATH") {
            return crate::release::read(
                Path::new(&path),
                ROOT_LIMIT as u64,
                "trust root",
                "toolchain.trust-unavailable",
            );
        }
    }
    Err(refuse(
        "toolchain.trust-unavailable",
        "use a build with a pinned TUF root envelope or bootstrap .exact/trust-state.json",
    ))
}

fn initial_state_from_root(initial_root: &[u8], now: u64) -> Result<TrustState> {
    let meta = verify_root_self_signature(
        initial_root,
        Some(now),
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("initial trust root failed self-signature verification: {e}"),
        )
    })?;
    let state = TrustState {
        domain: meta.domain,
        channel: meta.channel,
        root_version: meta.version,
        root_bytes: initial_root.to_vec(),
        timestamp_seq_floor: 0,
        timestamp_sha256: None,
        timestamp_floor_keys: None,
        targets_seq_floor: 0,
        targets_sha256: [0u8; 32],
        time_floor: meta.issued_at.min(now),
    };
    verify_root_chain(
        &state,
        Some(now),
        &[],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("initial trust root failed verification: {e}"),
        )
    })?;
    Ok(state)
}

/// Explicit trust bootstrap entry point: acquires the app directory advisory lock,
/// validates an authenticated TUF root envelope, and atomically persists
/// `.exact/trust-state.json` before releasing the lock.
pub fn bootstrap_trust(app_path: &Path, initial_root: &[u8], now: u64) -> Result<TrustState> {
    let lock = File::open(app_path).map_err(io)?;
    lock.lock().map_err(io)?;
    let state = initial_state_from_root(initial_root, now)?;
    save_state(app_path, &state)?;
    Ok(state)
}

/// Loads persisted `.exact/trust-state.json` confined beneath `app_dir`.
/// Returns `Ok(None)` ONLY on genuine `ENOENT`; permission errors, symlinks,
/// I/O errors, or malformed JSON fail closed with `Err(...)`.
pub fn load_state(app_dir: &File) -> Result<Option<TrustState>> {
    let Some(bytes) = read_confined_optional(
        app_dir,
        Path::new(TRUST_STATE_REL),
        TRUST_STATE_LIMIT,
        "toolchain.trust-state-invalid",
    )?
    else {
        return Ok(None);
    };
    let stored: StoredTrustState = serde_json::from_slice(&bytes).map_err(|_| {
        refuse(
            "toolchain.trust-state-invalid",
            "repair .exact/trust-state.json: malformed trust state JSON",
        )
    })?;
    let timestamp_sha256 = match stored.timestamp_sha256.as_deref() {
        Some(hex) => Some(hex_decode_32(hex).ok_or_else(|| {
            refuse(
                "toolchain.trust-state-invalid",
                "repair .exact/trust-state.json: invalid timestamp_sha256 hex",
            )
        })?),
        None => None,
    };
    let root_bytes = stored.root_text.into_bytes();
    // Missing `timestamp_floor_keys` ALWAYS stays `None` (fail closed against resetting
    // `timestamp_seq_floor` on future root rotations).
    let timestamp_floor_keys = match stored.timestamp_floor_keys {
        Some(keys) => {
            if keys.len() > exact_trust::MAX_ROLE_KEYS * 4
                || (stored.timestamp_seq_floor > 0 && keys.is_empty())
                || keys.iter().any(|k| hex_decode_32(k).is_none())
            {
                return Err(refuse(
                    "toolchain.trust-state-invalid",
                    "repair .exact/trust-state.json: invalid timestamp_floor_keys",
                ));
            }
            Some(keys)
        }
        None => None,
    };
    let targets_sha256 = hex_decode_32(&stored.targets_sha256).ok_or_else(|| {
        refuse(
            "toolchain.trust-state-invalid",
            "repair .exact/trust-state.json: invalid targets_sha256 hex",
        )
    })?;
    Ok(Some(TrustState {
        domain: stored.domain,
        channel: stored.channel,
        root_version: stored.root_version,
        root_bytes,
        timestamp_seq_floor: stored.timestamp_seq_floor,
        timestamp_sha256,
        timestamp_floor_keys,
        targets_seq_floor: stored.targets_seq_floor,
        targets_sha256,
        time_floor: stored.time_floor,
    }))
}

/// Atomically persists `state` into `<app_path>/.exact/trust-state.json` via
/// write + fsync + rename + directory fsync.
pub fn save_state(app_path: &Path, state: &TrustState) -> Result<()> {
    let exact_dir = app_path.join(".exact");
    fs::create_dir_all(&exact_dir).map_err(io)?;
    let dir_fd = directory(rustix::fs::CWD, &exact_dir)?;
    let root_text = String::from_utf8(state.root_bytes.clone()).map_err(|_| {
        refuse(
            "toolchain.trust-state-invalid",
            "root envelope must be UTF-8",
        )
    })?;
    let stored = StoredTrustState {
        domain: state.domain.clone(),
        channel: state.channel.clone(),
        root_version: state.root_version,
        root_text,
        timestamp_seq_floor: state.timestamp_seq_floor,
        timestamp_sha256: state.timestamp_sha256.map(|h| hex_encode(&h)),
        timestamp_floor_keys: state.timestamp_floor_keys.clone(),
        targets_seq_floor: state.targets_seq_floor,
        targets_sha256: hex_encode(&state.targets_sha256),
        time_floor: state.time_floor,
    };
    let mut bytes = serde_json::to_vec_pretty(&stored).map_err(io)?;
    bytes.push(b'\n');
    let stage = staged_file(&exact_dir, &bytes, Permissions::from_mode(0o600))?;
    stage
        .persist(exact_dir.join("trust-state.json"))
        .map_err(io)?;
    sync_after_replace(&dir_fd, TRUST_STATE_REL)
}

/// Two-stage TUF update verification with mandatory atomic root-state persistence
/// BEFORE timestamp and targets verification (and on partial root chain failure)
/// so revoked keys cannot survive a later metadata refusal.
pub fn verify_and_persist_update(
    app_path: &Path,
    current: &TrustState,
    now: Option<u64>,
    root_chain: &[&[u8]],
    timestamp_bytes: Option<&[u8]>,
    targets_bytes: &[u8],
) -> Result<VerifiedOutcome> {
    let verified_root = match verify_root_chain(
        current,
        now,
        root_chain,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    ) {
        Ok(vr) => {
            if vr.rotated {
                // Persist (root.N, time_floor') atomically BEFORE judging timestamp/targets.
                save_state(app_path, &vr.next_state)?;
            }
            vr
        }
        Err(err) => {
            if let Some(prefix_state) = err.rotated_root.as_deref() {
                save_state(app_path, prefix_state)?;
            }
            return Err(refuse(
                "toolchain.trust-refused",
                format!("root verification failed: {}", err.error),
            ));
        }
    };

    let outcome = verify_release(
        &verified_root,
        now,
        timestamp_bytes,
        targets_bytes,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("release trust verification failed: {e}"),
        )
    })?;

    save_state(app_path, &outcome.next_state)?;
    Ok(outcome)
}

/// Verified TUF trust artifacts held across archive download so the final activation
/// lock can re-verify against the latest on-disk trust state before activating.
pub(crate) struct PreparedTrustUpdate {
    pub(crate) timestamp: Option<Vec<u8>>,
    pub(crate) targets: Vec<u8>,
    pub(crate) outcome: VerifiedOutcome,
    pub(crate) state_persisted: bool,
}

fn load_or_bootstrap_state(
    app_dir: &File,
    now: u64,
    has_saved_receipt: bool,
) -> Result<(TrustState, bool)> {
    match load_state(app_dir)? {
        Some(state) => Ok((state, true)),
        None if has_saved_receipt => Err(refuse(
            "toolchain.trust-downgrade",
            "app holds a saved toolchainRelease receipt but .exact/trust-state.json is missing; refusing trust reset",
        )),
        None => {
            let root_bytes = pinned_root()?;
            let state = initial_state_from_root(&root_bytes, now)?;
            Ok((state, false))
        }
    }
}

/// Stage 1+2 live TUF verification without holding the app directory lock across
/// origin network reads:
/// 1. Loads `.exact/trust-state.json` (or bootstraps from `pinned_root()` for a
///    fresh app without a saved `toolchainRelease` receipt).
/// 2. Fetches root rotations (`trust/root.<v>.txt`), then acquires the app lock to
///    verify and durably persist any rotated root (or authenticated prefix on fetch/chain
///    error) BEFORE requesting `timestamp.txt` or `targets.txt`.
/// 3. Fetches and verifies `timestamp.txt` (optional) + `targets.txt` (required) against
///    the verified root, returning `PreparedTrustUpdate` without advancing
///    `targets_seq_floor` until check or activation commits.
pub(crate) fn verify_origin_prepare(
    app_path: &Path,
    origin: &crate::fetch::Origin<'_>,
    now: u64,
    has_saved_receipt: bool,
) -> Result<PreparedTrustUpdate> {
    let (state, _persisted_initially) = {
        let lock = File::open(app_path).map_err(io)?;
        lock.lock().map_err(io)?;
        load_or_bootstrap_state(&lock, now, has_saved_receipt)?
    };

    // PHASE 1: Fetch root rotations while unlocked, then verify and durably persist
    // under the app lock BEFORE requesting timestamp or targets metadata.
    let mut root_chain_owned: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut root_fetch_err: Option<crate::Refusal> = None;
    for step in 1..=(MAX_ROOT_STEPS as u64) {
        let Some(ver) = state.root_version.checked_add(step) else {
            break;
        };
        let name = format!("root.{ver}.txt");
        match origin.optional_trust(&name, ROOT_LIMIT as u64) {
            Ok(Some(bytes)) => root_chain_owned.push((ver, bytes)),
            Ok(None) => break,
            Err(err) => {
                root_fetch_err = Some(err);
                break;
            }
        }
    }

    let (verified_root, state_persisted) = {
        let lock = File::open(app_path).map_err(io)?;
        lock.lock().map_err(io)?;
        let (latest_state, latest_persisted) =
            load_or_bootstrap_state(&lock, now, has_saved_receipt)?;
        let root_refs: Vec<&[u8]> = root_chain_owned
            .iter()
            .filter(|(ver, _)| *ver > latest_state.root_version)
            .map(|(_, bytes)| bytes.as_slice())
            .collect();
        match verify_root_chain(
            &latest_state,
            Some(now),
            &root_refs,
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        ) {
            Ok(vr) => {
                let mut persisted = latest_persisted;
                if vr.rotated {
                    save_state(app_path, &vr.next_state)?;
                    persisted = true;
                }
                if let Some(err) = root_fetch_err {
                    return Err(err);
                }
                (vr, persisted)
            }
            Err(err) => {
                if let Some(prefix_state) = err.rotated_root.as_deref() {
                    save_state(app_path, prefix_state)?;
                }
                return Err(refuse(
                    "toolchain.trust-refused",
                    format!("root verification failed: {}", err.error),
                ));
            }
        }
    };

    // PHASE 2: Only after authenticated roots are durable on disk, fetch and verify
    // timestamp and targets metadata while unlocked.
    let timestamp = origin.optional_trust("timestamp.txt", TIMESTAMP_LIMIT as u64)?;
    let targets = origin
        .optional_trust("targets.txt", TARGETS_LIMIT as u64)?
        .ok_or_else(|| {
            refuse(
                "toolchain.offline",
                "origin is missing trust/targets.txt; publish TUF trust metadata",
            )
        })?;
    let outcome = verify_release(
        &verified_root,
        Some(now),
        timestamp.as_deref(),
        &targets,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("release trust verification failed: {e}"),
        )
    })?;

    Ok(PreparedTrustUpdate {
        timestamp,
        targets,
        outcome,
        state_persisted,
    })
}

/// Re-verifies a prepared candidate against the CURRENT persisted `.exact/trust-state.json`
/// under the final activation lock so a concurrent root revocation or floor advance
/// cannot be bypassed during activation, then atomically persists the updated trust state.
pub(crate) fn confirm_and_persist_activation(
    app_dir: &File,
    app_path: &Path,
    prepared: &PreparedTrustUpdate,
    now: u64,
    has_saved_receipt: bool,
) -> Result<VerifiedOutcome> {
    let current = match load_state(app_dir)? {
        Some(state) => state,
        None if prepared.state_persisted || has_saved_receipt => {
            return Err(refuse(
                "toolchain.trust-downgrade",
                "trust state vanished before activation; refusing update",
            ));
        }
        None => initial_state_from_root(&pinned_root()?, now)?,
    };
    let verified_root = verify_root_chain(
        &current,
        Some(now),
        &[],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("activation root re-verification failed: {}", e.error),
        )
    })?;
    let outcome = verify_release(
        &verified_root,
        Some(now),
        prepared.timestamp.as_deref(),
        &prepared.targets,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("activation trust re-verification failed: {e}"),
        )
    })?;
    save_state(app_path, &outcome.next_state)?;
    Ok(outcome)
}
