//! Opt-in TUF-verified app OTA client over `exact-trust` (LLP 1210.007 D1).
//!
//! Zero `unsafe` code, zero `ring` dependency (`default-features = false` on
//! `exact-trust` plus a pure-Rust verify-only Ed25519 verifier), atomic
//! `TrustState` persistence, synchronous crash-marker two-exit demotion within
//! 30 s post-first-pixel (excluding OS Jetsam and user swipe-kill), and
//! `report_unhealthy` rollback.
#![forbid(unsafe_code)]

mod ed25519;
mod ota;
mod storage;

pub use ed25519::PureEd25519Verifier;
pub use exact_trust::{
    Ed25519Verifier, FreshnessPolicy, RootMetadata, TargetsMetadata, TimestampMetadata, TrustError,
    TrustState, VerifierPolicy,
};
pub use ota::{ActivationOutcome, DeliveryClient, HealthDecision, UpdateCheck};
#[cfg(not(target_arch = "wasm32"))]
pub use storage::FileTrustStore;
pub use storage::{
    CrashMarker, DeliverySlots, ExitReason, MemoryTrustStore, ReleaseSlot, TrustStore,
    DEFAULT_HEALTH_WINDOW_SECS, DEMOTION_CRASH_THRESHOLD,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryError {
    NotBootstrapped,
    NothingStaged,
    NoActiveRelease,
    Trust(TrustError),
    InvalidDigest(String),
    DemotedRelease {
        manifest_sha256: String,
        sequence: u64,
    },
    Storage(String),
}

impl std::fmt::Display for DeliveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotBootstrapped => write!(f, "delivery client has no bootstrapped trust state"),
            Self::NothingStaged => write!(f, "no verified OTA release is staged for activation"),
            Self::NoActiveRelease => write!(f, "no active OTA release to demote"),
            Self::Trust(err) => write!(f, "TUF trust verification failed: {err}"),
            Self::InvalidDigest(msg) => write!(f, "release integrity error: {msg}"),
            Self::DemotedRelease {
                manifest_sha256,
                sequence,
            } => write!(
                f,
                "release sequence {sequence} ({manifest_sha256}) was demoted as unhealthy"
            ),
            Self::Storage(msg) => write!(f, "delivery storage error: {msg}"),
        }
    }
}

impl std::error::Error for DeliveryError {}

pub type Result<T> = std::result::Result<T, DeliveryError>;
