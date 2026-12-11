use crate::{ActiveRelease, ReleaseId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Format-7 plan ABI admission contract carried by an OTA host binary envelope and
/// verified against each signed update's required optional tables and digests (`LLP 1248` D4).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlanFormatContract {
    pub format_version: u32,
    pub core_digest: String,
    pub admitted_tables_mask: String,
    #[serde(default)]
    pub optional_table_digests: BTreeMap<String, String>,
}

/// Format-7 plan table requirements declared by a signed OTA bundle manifest (`LLP 1248` D4).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlanTableRequirements {
    pub format_version: u32,
    pub core_digest: String,
    pub required_tables_mask: String,
    #[serde(default)]
    pub optional_table_digests: BTreeMap<String, String>,
}

/// Fail-closed Format-7 OTA admission check (`LLP 1248` D4): verifies that the host's
/// `PlanFormatContract` matches the update's `format_version` and `core_digest`, admits
/// every bit in `required_tables_mask`, and matches every required optional table's digest.
pub fn check_plan_format_contract(
    host: &PlanFormatContract,
    bundle: &PlanTableRequirements,
) -> std::result::Result<(), String> {
    if bundle.format_version != host.format_version {
        return Err(format!(
            "plan format version {} != host {}",
            bundle.format_version, host.format_version
        ));
    }
    if bundle.core_digest != host.core_digest {
        return Err(format!(
            "plan core digest {} != host {}",
            bundle.core_digest, host.core_digest
        ));
    }
    let admitted = u128::from_str_radix(&host.admitted_tables_mask, 16).map_err(|_| {
        format!(
            "invalid host admitted_tables_mask {:?}",
            host.admitted_tables_mask
        )
    })?;
    let required = u128::from_str_radix(&bundle.required_tables_mask, 16).map_err(|_| {
        format!(
            "invalid bundle required_tables_mask {:?}",
            bundle.required_tables_mask
        )
    })?;
    let missing = required & !admitted;
    if missing != 0 {
        let tid = missing.trailing_zeros();
        return Err(format!("unadmitted Format-7 table id {tid}"));
    }
    for (table, digest) in &bundle.optional_table_digests {
        if host.optional_table_digests.get(table) != Some(digest) {
            return Err(format!("optional table {table} digest mismatch ({digest})"));
        }
    }
    Ok(())
}

/// Directional `(min_reader_version, written_version)` persisted-state version range
/// (LLP 1209.000 D3, LLP 1172.014 E2/E4).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VersionRange {
    pub min_reader_version: u32,
    pub written_version: u32,
}

impl VersionRange {
    pub const fn new(min_reader_version: u32, written_version: u32) -> Self {
        Self {
            min_reader_version,
            written_version,
        }
    }

    pub const fn is_valid(self) -> bool {
        self.min_reader_version >= 1 && self.min_reader_version <= self.written_version
    }

    pub const fn reads(self, version: u32) -> bool {
        self.is_valid() && version >= self.min_reader_version && version <= self.written_version
    }
}

/// Evolution metadata for one declared collection (LLP 1209.000 D3).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionEvolutionEntry {
    pub sourced: bool,
    pub shape_digest: u64,
    pub shape: VersionRange,
    pub outbox_ops: Option<VersionRange>,
}

/// Directional evolution manifest across all four persisted state classes
/// (collections, outbox operations, byte store, and game saves).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EvolutionManifest {
    pub collections: BTreeMap<String, CollectionEvolutionEntry>,
    pub byte_store: VersionRange,
    pub game_save: Option<VersionRange>,
}

/// Verdict returned by `exact push` evolution admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OtaEvolutionVerdict {
    /// Recovery generation can read all state written by the candidate directly.
    RollbackSafe,
    /// Irreversible local migration admitted because a verified recovery generation
    /// reading both active and candidate versions is already staged on disk (E4 1.0 GA).
    AdmittedWithStagedRecovery,
}

/// Reason `exact push` refuses an OTA release under LLP 1209.000 D3 / LLP 1172.014 E4.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EvolutionRefusal {
    InvalidRange {
        surface: String,
    },
    /// Beta rule (LLP 1209.000 D3, LLP 1209.004 D2): refuse any OTA changing a sourced
    /// collection's shape or outbox op encoding while an older recovery candidate exists.
    BetaSourcedCollectionChange {
        collection: String,
    },
    /// Irreversible persisted-state migration without a pre-staged compatible recovery generation.
    RequiresStagedRecovery {
        surface: String,
        recovery_max_reader: u32,
        candidate_written: u32,
    },
    /// Removed a previously persisted collection or game save surface without migration bridge.
    RemovedPersistedSurface {
        surface: String,
    },
}

/// Structured rollback event emitted on next healthy launch when the optional fault sink
/// is linked (LLP 1209.004 D2).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RollbackEvent {
    pub demoted_release: ReleaseId,
    pub recovered_to: ActiveRelease,
    pub reason: RollbackReason,
    pub abnormal_exit_count: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RollbackReason {
    RepeatedAbnormalExitWithinStabilityWindow,
    ExplicitReportUnhealthy,
    SchemaIncompatibility,
}

/// Fail-closed safe-mode refusal screen payload if a corrupted bundle ever violates E4
/// (LLP 1209.004 D2 — never fetches a hotfix at failure time).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SafeModeRefusal {
    pub on_disk_schema: u32,
    pub embedded_min_read: u32,
    pub embedded_max_read: u32,
    pub remediation: String,
}

impl SafeModeRefusal {
    pub fn check_embedded(
        on_disk_schema: u32,
        embedded_min_read: u32,
        embedded_max_read: u32,
    ) -> Option<Self> {
        if (embedded_min_read..=embedded_max_read).contains(&on_disk_schema) {
            return None;
        }
        Some(Self {
            on_disk_schema,
            embedded_min_read,
            embedded_max_read,
            remediation: format!(
                "installed app binary reads schema {embedded_min_read}..={embedded_max_read} but persisted state is at version {on_disk_schema}; install a store binary update without fetching an online hotfix"
            ),
        })
    }
}

fn validate_manifest(m: &EvolutionManifest) -> Result<(), EvolutionRefusal> {
    if !m.byte_store.is_valid() {
        return Err(EvolutionRefusal::InvalidRange {
            surface: "byte_store".into(),
        });
    }
    if let Some(save) = m.game_save {
        if !save.is_valid() {
            return Err(EvolutionRefusal::InvalidRange {
                surface: "game_save".into(),
            });
        }
    }
    for (name, entry) in &m.collections {
        if !entry.shape.is_valid() {
            return Err(EvolutionRefusal::InvalidRange {
                surface: format!("collection.{name}.shape"),
            });
        }
        if let Some(ops) = entry.outbox_ops {
            if !ops.is_valid() {
                return Err(EvolutionRefusal::InvalidRange {
                    surface: format!("collection.{name}.outbox_ops"),
                });
            }
        }
    }
    Ok(())
}

/// Beta OTA publish admission rule (LLP 1209.000 D3, LLP 1209.004 D2):
/// Refuses any OTA changing a sourced collection's shape or op encoding while an older
/// recovery candidate exists, and checks directional readability for byte store and game saves.
pub fn check_beta_ota_evolution(
    recovery: &EvolutionManifest,
    candidate: &EvolutionManifest,
) -> Result<OtaEvolutionVerdict, EvolutionRefusal> {
    validate_manifest(recovery)?;
    validate_manifest(candidate)?;
    check_range("byte_store", recovery.byte_store, candidate.byte_store)?;
    check_optional_range("game_save", recovery.game_save, candidate.game_save)?;
    for (name, rec_col) in &recovery.collections {
        let Some(cand_col) = candidate.collections.get(name) else {
            return Err(EvolutionRefusal::RemovedPersistedSurface {
                surface: format!("collection.{name}"),
            });
        };
        if rec_col.sourced || cand_col.sourced {
            if rec_col.shape_digest != cand_col.shape_digest
                || rec_col.shape != cand_col.shape
                || rec_col.outbox_ops != cand_col.outbox_ops
            {
                return Err(EvolutionRefusal::BetaSourcedCollectionChange {
                    collection: name.clone(),
                });
            }
        } else {
            check_range(
                &format!("collection.{name}.shape"),
                rec_col.shape,
                cand_col.shape,
            )?;
            check_optional_range(
                &format!("collection.{name}.outbox_ops"),
                rec_col.outbox_ops,
                cand_col.outbox_ops,
            )?;
        }
    }
    Ok(OtaEvolutionVerdict::RollbackSafe)
}

/// 1.0 GA OTA publish admission rule (LLP 1172.014 E4, LLP 1209.000 D3):
/// Allows irreversible local migration only if `staged_recovery` can read both active and candidate.
pub fn check_ga_ota_evolution(
    staged_recovery: Option<&EvolutionManifest>,
    active: &EvolutionManifest,
    candidate: &EvolutionManifest,
) -> Result<OtaEvolutionVerdict, EvolutionRefusal> {
    validate_manifest(active)?;
    validate_manifest(candidate)?;
    if let Some(staged) = staged_recovery {
        validate_manifest(staged)?;
    }
    let direct = check_pair_readable(active, candidate);
    if direct.is_ok() {
        return Ok(OtaEvolutionVerdict::RollbackSafe);
    }
    let Some(staged) = staged_recovery else {
        return Err(direct.unwrap_err());
    };
    check_pair_readable(staged, active)?;
    check_pair_readable(staged, candidate)?;
    Ok(OtaEvolutionVerdict::AdmittedWithStagedRecovery)
}

fn check_pair_readable(
    reader: &EvolutionManifest,
    writer: &EvolutionManifest,
) -> Result<(), EvolutionRefusal> {
    check_range("byte_store", reader.byte_store, writer.byte_store)?;
    check_optional_range("game_save", reader.game_save, writer.game_save)?;
    for (name, r_col) in &reader.collections {
        let Some(w_col) = writer.collections.get(name) else {
            return Err(EvolutionRefusal::RemovedPersistedSurface {
                surface: format!("collection.{name}"),
            });
        };
        check_range(
            &format!("collection.{name}.shape"),
            r_col.shape,
            w_col.shape,
        )?;
        check_optional_range(
            &format!("collection.{name}.outbox_ops"),
            r_col.outbox_ops,
            w_col.outbox_ops,
        )?;
    }
    Ok(())
}

fn check_optional_range(
    surface: &str,
    reader: Option<VersionRange>,
    writer: Option<VersionRange>,
) -> Result<(), EvolutionRefusal> {
    match (reader, writer) {
        (None, None) => Ok(()),
        (Some(r), Some(w)) => check_range(surface, r, w),
        (Some(_), None) => Err(EvolutionRefusal::RemovedPersistedSurface {
            surface: surface.into(),
        }),
        (None, Some(w)) => Err(EvolutionRefusal::RequiresStagedRecovery {
            surface: surface.into(),
            recovery_max_reader: 0,
            candidate_written: w.written_version,
        }),
    }
}

fn check_range(
    surface: &str,
    reader: VersionRange,
    writer: VersionRange,
) -> Result<(), EvolutionRefusal> {
    if !reader.reads(writer.written_version) {
        return Err(EvolutionRefusal::RequiresStagedRecovery {
            surface: surface.into(),
            recovery_max_reader: reader.written_version,
            candidate_written: writer.written_version,
        });
    }
    Ok(())
}
