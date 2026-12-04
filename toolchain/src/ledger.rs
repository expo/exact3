use super::{io, refusal, Durable};
use exact_toolchain::release::{
    commit_path, observe, staged_file, sync_after_replace, ReleaseTarget,
};
use exact_toolchain::{Result, Target};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Permissions},
    os::unix::fs::PermissionsExt,
    path::Path,
};

const LEDGER_ROW_LIMIT: usize = 1024;

/// Verified TUF `targets` ledger entry recording the envelope digest and root
/// version for each published sequence (LLP 1210.007 D1).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct LedgerEntry {
    pub(super) sequence: u64,
    pub(super) root_version: u64,
    pub(super) channel: String,
    pub(super) issued_at: u64,
    pub(super) target: String,
    pub(super) commit: String,
    pub(super) record_sha256: String,
    pub(super) core_sha256: String,
    pub(super) targets_sha256: String,
}

impl LedgerEntry {
    pub(super) fn as_release_target(&self) -> ReleaseTarget {
        ReleaseTarget {
            sequence: self.sequence,
            issued_at: self.issued_at,
            target: self.target.clone(),
            commit: self.commit.clone(),
            record_sha256: self.record_sha256.clone(),
            core_sha256: self.core_sha256.clone(),
        }
    }
}

fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate_entry(entry: &LedgerEntry) -> bool {
    entry.sequence > 0
        && entry.root_version > 0
        && !entry.channel.is_empty()
        && Target::parse(&entry.target).is_ok()
        && commit_path(&entry.commit).is_ok()
        && is_lower_hex(&entry.record_sha256, 64)
        && is_lower_hex(&entry.core_sha256, 64)
        && is_lower_hex(&entry.targets_sha256, 64)
}

#[derive(Debug)]
pub(super) struct Ledger {
    bytes: Vec<u8>,
    /// Row `n` holds sequence `n + 1`: `load` admits no other order.
    pub(super) entries: Vec<LedgerEntry>,
}

impl Ledger {
    pub(super) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(super) fn load(path: &Path) -> Result<Self> {
        let invalid = || {
            refusal(
                "toolchain.ledger-invalid",
                "restore the complete signer ledger from its trusted backup",
            )
        };
        let unavailable = || {
            refusal(
                "toolchain.ledger-unavailable",
                "restore a signer ledger from its trusted backup; initialize an empty ledger only for a new key and origin",
            )
        };
        let bytes = match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => fs::read(path).map_err(|_| unavailable())?,
            Ok(_) => return Err(invalid()),
            Err(_) => return Err(unavailable()),
        };
        let mut entries: Vec<LedgerEntry> = Vec::new();
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            let line = line.strip_suffix(b"\n").ok_or_else(invalid)?;
            if line.len() > LEDGER_ROW_LIMIT {
                return Err(invalid());
            }
            let entry: LedgerEntry = serde_json::from_slice(line).map_err(|_| invalid())?;
            if !validate_entry(&entry)
                || entry.sequence != entries.len() as u64 + 1
                || entries.last().is_some_and(|prev| {
                    prev.target != entry.target
                        || prev.channel != entry.channel
                        || entry.root_version < prev.root_version
                })
            {
                return Err(invalid());
            }
            entries.push(entry);
        }
        Ok(Self { bytes, entries })
    }

    pub(super) fn last(&self) -> Option<&LedgerEntry> {
        self.entries.last()
    }

    pub(super) fn next_sequence(&self) -> Result<u64> {
        next_sequence(self.last().map_or(0, |entry| entry.sequence))
    }

    pub(super) fn recorded(&self, commit: &str) -> Option<&LedgerEntry> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.commit == commit)
    }

    pub(super) fn append(
        &mut self,
        path: &Path,
        home: &File,
        entry: &LedgerEntry,
    ) -> Result<Durable> {
        let row = serde_json::to_vec(entry).map_err(io)?;
        if !validate_entry(entry)
            || row.len() > LEDGER_ROW_LIMIT
            || entry.sequence != self.entries.len() as u64 + 1
        {
            return Err(refusal(
                "toolchain.ledger-invalid",
                "cannot append invalid TUF targets ledger row",
            ));
        }
        self.bytes.extend_from_slice(&row);
        self.bytes.push(b'\n');
        self.entries.push(entry.clone());
        observe("write", "ledger", self.bytes.len());
        let parent = path
            .parent()
            .ok_or_else(|| io("signer ledger needs a directory"))?;
        staged_file(parent, &self.bytes, Permissions::from_mode(0o600))?
            .persist(path)
            .map_err(io)?;
        sync_after_replace(home, "the signer ledger").map(|()| Durable)
    }
}

fn next_sequence(sequence: u64) -> Result<u64> {
    sequence.checked_add(1).ok_or_else(|| {
        refusal(
            "toolchain.sequence-exhausted",
            "the signing sequence is exhausted; use a new stream",
        )
    })
}

#[cfg(test)]
#[path = "ledger_tests.rs"]
mod tests;
