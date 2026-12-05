//! Opt-in release fault capture, offline sidecar symbolication, and bounded RUM/game field
//! telemetry (`LLP 1209.004` D1–D3, recorded Beta waiver 2026-12-04; 0 B when unconfigured, P9).

use crate::RollbackEvent;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

/// E8 release identity tuple attached to every fault envelope and sidecar symbol archive.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseIdentity {
    pub release_id: String,
    pub binary_digest: String,
    pub bundle_digest: String,
    pub platform: String,
    pub target_arch: String,
}

/// Compact release fault payload carrying ONLY numeric site IDs / bytecode offsets
/// (zero source paths or provenance strings in release binaries, `P9`/`P19`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum FaultKind {
    ContractPlanSite {
        site_id: u32,
        refusal_code: String,
    },
    IbexBytecode {
        module_id: u32,
        bytecode_offsets: Vec<u32>,
        error_code: String,
    },
    RustPanic {
        file_id: u32,
        line: u32,
        column: u32,
    },
    GameFatal {
        frame: u64,
        site_id: u32,
        code: String,
    },
    OtaRollback(RollbackEvent),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FaultRecord {
    pub identity: ReleaseIdentity,
    pub timestamp_ms: u64,
    pub fault: FaultKind,
}

/// Session-scoped bounded fault sink queue (drops oldest beyond capacity; zero global state, P12).
#[derive(Clone, Debug)]
pub struct FaultSinkQueue {
    capacity: usize,
    records: VecDeque<FaultRecord>,
}

impl FaultSinkQueue {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            records: VecDeque::new(),
        }
    }

    pub fn push(&mut self, record: FaultRecord) {
        if self.records.len() >= self.capacity {
            self.records.pop_front();
        }
        self.records.push_back(record);
    }

    pub fn drain(&mut self) -> Vec<FaultRecord> {
        self.records.drain(..).collect()
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

/// Resolved source location in the build-time sidecar archive (`exact-symbols-<digest>.tar.zst`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SymbolLocation {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub symbol: Option<String>,
}

/// Build-time sidecar symbol map kept strictly out of release user binaries (`P9`/`P19`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SymbolArchive {
    pub bundle_digest: String,
    pub binary_digest: String,
    pub plan_sites: BTreeMap<u32, SymbolLocation>,
    pub ibex_offsets: BTreeMap<String, SymbolLocation>,
    pub rust_files: BTreeMap<u32, String>,
    pub game_sites: BTreeMap<u32, SymbolLocation>,
}

impl SymbolArchive {
    pub fn ibex_key(module_id: u32, offset: u32) -> String {
        format!("{module_id}:{offset}")
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SymbolicatedFault {
    pub release_id: String,
    pub summary: String,
    pub frames: Vec<SymbolLocation>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SymbolicationError {
    BundleDigestMismatch { expected: String, got: String },
    BinaryDigestMismatch { expected: String, got: String },
    UnknownSite(String),
}

/// Resolves a compact release [`FaultRecord`] offline against a digest-matched [`SymbolArchive`]
/// (`exact symbolicate`, `LLP 1209.004` D1).
pub fn symbolicate(
    record: &FaultRecord,
    archive: &SymbolArchive,
) -> Result<SymbolicatedFault, SymbolicationError> {
    if record.identity.bundle_digest != archive.bundle_digest {
        return Err(SymbolicationError::BundleDigestMismatch {
            expected: archive.bundle_digest.clone(),
            got: record.identity.bundle_digest.clone(),
        });
    }
    if record.identity.binary_digest != archive.binary_digest {
        return Err(SymbolicationError::BinaryDigestMismatch {
            expected: archive.binary_digest.clone(),
            got: record.identity.binary_digest.clone(),
        });
    }
    let (summary, frames) =
        match &record.fault {
            FaultKind::ContractPlanSite {
                site_id,
                refusal_code,
            } => {
                let loc = archive.plan_sites.get(site_id).cloned().ok_or_else(|| {
                    SymbolicationError::UnknownSite(format!("plan site {site_id}"))
                })?;
                (format!("contract refusal {refusal_code}"), vec![loc])
            }
            FaultKind::IbexBytecode {
                module_id,
                bytecode_offsets,
                error_code,
            } => {
                let mut frames = Vec::with_capacity(bytecode_offsets.len());
                for &offset in bytecode_offsets {
                    let key = SymbolArchive::ibex_key(*module_id, offset);
                    let loc = archive.ibex_offsets.get(&key).cloned().ok_or_else(|| {
                        SymbolicationError::UnknownSite(format!("ibex offset {key}"))
                    })?;
                    frames.push(loc);
                }
                (format!("ibex3 exception {error_code}"), frames)
            }
            FaultKind::RustPanic {
                file_id,
                line,
                column,
            } => {
                let file = archive.rust_files.get(file_id).cloned().ok_or_else(|| {
                    SymbolicationError::UnknownSite(format!("rust file {file_id}"))
                })?;
                (
                    "rust panic".into(),
                    vec![SymbolLocation {
                        file,
                        line: *line,
                        column: *column,
                        symbol: None,
                    }],
                )
            }
            FaultKind::GameFatal {
                frame,
                site_id,
                code,
            } => {
                let loc = archive.game_sites.get(site_id).cloned().ok_or_else(|| {
                    SymbolicationError::UnknownSite(format!("game site {site_id}"))
                })?;
                (format!("game fatal {code} at frame {frame}"), vec![loc])
            }
            FaultKind::OtaRollback(ev) => (
                format!(
                    "ota rollback of seq {} ({:?}, {} exits)",
                    ev.demoted_release.sequence, ev.reason, ev.abnormal_exit_count
                ),
                vec![],
            ),
        };
    Ok(SymbolicatedFault {
        release_id: record.identity.release_id.clone(),
        summary,
        frames,
    })
}

/// Opt-in 1.0 RUM & game field performance sample (`LLP 1209.004` D3, `LLP 1079.000`, `LLP 1183.008.009`).
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TelemetrySample {
    pub release_id: String,
    pub cold_start_ms: u32,
    pub hitch_ratio_ppm: u32,
    pub memory_pressure_level: u8,
    pub ota_rollbacks: u32,
    pub game_late_frame_ppm: Option<u32>,
    pub game_thermal_transitions: Option<u32>,
    pub game_gpu_stalls: Option<u32>,
    pub game_asset_load_p95_ms: Option<u32>,
}

/// Rejects telemetry attribute keys that could carry PII (`LLP 1209.004` D3).
pub fn validate_telemetry_tag_key(key: &str) -> Result<(), &'static str> {
    let lower = key.to_ascii_lowercase();
    for forbidden in [
        "email", "phone", "token", "secret", "password", "cookie", "ip", "user_id",
    ] {
        if lower.contains(forbidden) {
            return Err("telemetry attribute key forbidden by schema PII exclusion");
        }
    }
    Ok(())
}

/// Bounded opt-in telemetry ring buffer (`LLP 1209.004` D3).
#[derive(Clone, Debug)]
pub struct TelemetryRing {
    capacity: usize,
    samples: VecDeque<TelemetrySample>,
}

impl TelemetryRing {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            samples: VecDeque::new(),
        }
    }

    pub fn record(&mut self, sample: TelemetrySample) {
        if self.samples.len() >= self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    pub fn flush(&mut self) -> Vec<TelemetrySample> {
        self.samples.drain(..).collect()
    }
}
