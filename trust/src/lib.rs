//! Zero-IO root-chained metadata verification shared by toolchain publishing
//! and app delivery (LLP 1193 D1).
#![forbid(unsafe_code)]

mod parse;
mod verify;

pub use parse::{
    encode_envelope, parse_envelope, parse_root, parse_targets, parse_timestamp, serialize_root,
    serialize_targets, serialize_timestamp, Envelope, SignatureEntry,
};
pub use verify::{
    verify_release, verify_root_chain, verify_root_self_signature, verify_update, UpdateError,
    VerificationCounts, VerifiedOutcome, VerifiedRoot, VerifierPolicy,
};

use sha2::{Digest, Sha256};

pub const ROOT_LIMIT: usize = 8_192;
pub const TARGETS_LIMIT: usize = 16_384;
pub const TIMESTAMP_LIMIT: usize = 2_048;

pub const MAX_ROLE_KEYS: usize = 8;
pub const MAX_SIGS_PER_ROLE: usize = MAX_ROLE_KEYS * 2;
pub const MAX_ROOT_STEPS: usize = 16;
pub const CLOCK_SKEW_SECS: u64 = 300;
pub const DEFAULT_AUTOMATED_MAX_AGE: u64 = 86_400;
pub const DEFAULT_SIGNED_HEAD_MAX_AGE: u64 = 30 * 86_400;
pub const MAX_SIGNED_HEAD_AGE: u64 = 90 * 86_400;

/// Portable Ed25519 signature verifier abstraction so callers may plug in
/// `ring` or a pure-Rust verify-only implementation without changing policy.
pub trait Ed25519Verifier {
    fn verify(&self, public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool;
}

/// Default verifier backed by `ring::signature::ED25519`.
#[cfg(feature = "ring")]
#[derive(Clone, Copy, Debug, Default)]
pub struct RingEd25519Verifier;

#[cfg(feature = "ring")]
impl Ed25519Verifier for RingEd25519Verifier {
    fn verify(&self, public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
            .verify(message, signature)
            .is_ok()
    }
}

/// Key identifier: lowercase hex SHA-256 of the 32-byte Ed25519 public key.
pub fn key_id(public_key: &[u8; 32]) -> String {
    sha256_hex(public_key)
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(data);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&sha256_bytes(data))
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub(crate) fn hex_decode<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != N * 2 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = [0u8; N];
    for i in 0..N {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

/// Freshness policy owned strictly by `Root` (targets keys cannot downgrade it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreshnessPolicy {
    Automated { max_age_secs: u64 },
    SignedHead { max_age_secs: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicKeyEntry {
    pub key_id: String,
    pub public_key: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleKeys {
    pub threshold: u8,
    pub keys: Vec<PublicKeyEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootMetadata {
    pub domain: String,
    pub channel: String,
    pub version: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub freshness: FreshnessPolicy,
    pub max_targets_validity: u64,
    pub root: RoleKeys,
    pub targets: RoleKeys,
    pub timestamp: RoleKeys,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetsMetadata {
    pub domain: String,
    pub channel: String,
    pub sequence: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub target: String,
    pub commit: String,
    pub manifest_sha256: [u8; 32],
    pub manifest_bytes: u64,
    pub core_sha256: Option<[u8; 32]>,
    pub qualification_sha256: Option<[u8; 32]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimestampMetadata {
    pub domain: String,
    pub channel: String,
    pub timestamp_seq: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub targets_sequence: u64,
    pub targets_sha256: [u8; 32],
}

/// Persisted trust anchor and anti-rollback state per `(domain, channel)`.
/// `timestamp_sha256` is `None` until an `Automated` timestamp is verified
/// (or after a disjoint timestamp-key rotation starts a fresh epoch).
/// `timestamp_floor_keys` records the key IDs trusted during the active
/// timestamp epoch so a root rotation resets the client timestamp floor ONLY
/// when the replacement timestamp key set is completely disjoint from every key
/// that participated in that epoch (`None` when unknown or virgin).
/// `targets_sha256` is all-zero only when `targets_seq_floor == 0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustState {
    pub domain: String,
    pub channel: String,
    pub root_version: u64,
    pub root_bytes: Vec<u8>,
    pub timestamp_seq_floor: u64,
    pub timestamp_sha256: Option<[u8; 32]>,
    pub timestamp_floor_keys: Option<Vec<String>>,
    pub targets_seq_floor: u64,
    pub targets_sha256: [u8; 32],
    pub time_floor: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrustError {
    Oversized {
        role: &'static str,
        limit: usize,
    },
    Malformed {
        role: &'static str,
        detail: &'static str,
    },
    InvalidPolicy {
        detail: &'static str,
    },
    ClockUnavailable,
    ClockRollback {
        now: u64,
        time_floor: u64,
    },
    FutureTimestamp {
        role: &'static str,
        issued_at: u64,
        now: u64,
    },
    ChainTooLong {
        steps: usize,
        max: usize,
    },
    VersionJump {
        expected: u64,
        got: u64,
    },
    DomainMismatch {
        expected: String,
        got: String,
    },
    ChannelMismatch {
        expected: String,
        got: String,
    },
    InsufficientSignatures {
        role: &'static str,
        valid: usize,
        required: usize,
    },
    RootExpired {
        version: u64,
        expires_at: u64,
        now: u64,
    },
    TimestampRequired,
    TimestampExpired {
        expires_at: u64,
        now: u64,
    },
    TimestampRollback {
        seq: u64,
        floor: u64,
    },
    TimestampBindingMismatch {
        detail: &'static str,
    },
    TargetsExpired {
        expires_at: u64,
        now: u64,
    },
    TargetsRollback {
        seq: u64,
        floor: u64,
    },
    ImmutableConflict {
        seq: u64,
    },
    ValidityExceedsPolicy {
        role: &'static str,
        span: u64,
        max: u64,
    },
    WorkBoundExceeded {
        checks: usize,
        max: usize,
    },
}

impl std::fmt::Display for TrustError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for TrustError {}
