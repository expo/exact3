use crate::local::read_confined_optional;
use crate::release::decode;
use crate::{refuse, Result};
use exact_trust::TrustState;
use serde::{Deserialize, Serialize};
use std::{fs::File, path::Path};

pub const TRUST_STATE_REL: &str = ".exact/trust-state.json";
pub(crate) const TRUST_STATE_LIMIT: u64 = 32 * 1024;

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

/// Reads the saved floors from an enrolled app directory without taking a write lock.
pub fn load_state(app: &File) -> Result<Option<TrustState>> {
    read_confined_optional(
        app,
        Path::new(TRUST_STATE_REL),
        TRUST_STATE_LIMIT,
        "toolchain.trust-state-invalid",
    )?
    .as_deref()
    .map(decode_state)
    .transpose()
}

pub(crate) fn decode_state(bytes: &[u8]) -> Result<TrustState> {
    let stored: StoredTrustState = serde_json::from_slice(bytes).map_err(|_| {
        refuse(
            "toolchain.trust-state-invalid",
            "repair .exact/trust-state.json: malformed trust state JSON",
        )
    })?;
    let timestamp_sha256 = match stored.timestamp_sha256.as_deref() {
        Some(hex) => Some(decode::<32>(hex).ok_or_else(|| {
            refuse(
                "toolchain.trust-state-invalid",
                "repair .exact/trust-state.json: invalid timestamp_sha256 hex",
            )
        })?),
        None => None,
    };
    let root_bytes = stored.root_text.into_bytes();
    // Older states can lack the key history needed to reset the timestamp floor on rotation.
    let timestamp_floor_keys = match stored.timestamp_floor_keys {
        Some(keys) => {
            if keys.len() > exact_trust::MAX_ROLE_KEYS * 4
                || (stored.timestamp_seq_floor > 0 && keys.is_empty())
                || keys.iter().any(|k| decode::<32>(k).is_none())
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
    let targets_sha256 = decode::<32>(&stored.targets_sha256).ok_or_else(|| {
        refuse(
            "toolchain.trust-state-invalid",
            "repair .exact/trust-state.json: invalid targets_sha256 hex",
        )
    })?;
    Ok(TrustState {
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
    })
}

#[cfg(unix)]
pub(crate) fn encode_state(state: &TrustState) -> Result<Vec<u8>> {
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
        timestamp_sha256: state
            .timestamp_sha256
            .map(|h| crate::release::signature_hex(&h)),
        timestamp_floor_keys: state.timestamp_floor_keys.clone(),
        targets_seq_floor: state.targets_seq_floor,
        targets_sha256: crate::release::signature_hex(&state.targets_sha256),
        time_floor: state.time_floor,
    };
    let mut bytes = serde_json::to_vec_pretty(&stored).map_err(crate::io)?;
    bytes.push(b'\n');
    Ok(bytes)
}
