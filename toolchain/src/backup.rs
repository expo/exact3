use super::{refusal, Result, Signer};
use exact_toolchain::digest;
use exact_toolchain::release::{observe, read, staged_file};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Stdio},
};

const RECEIPT_BYTES: usize = 8 + 64;
// 4 u64 floors (32) + domain/channel sha (32) + root sha (32) + targets sha (32)
// + optional timestamp sha (1 + 32) + trust ledger file hex sha256 (64).
const TRUST_RECEIPT_BYTES: usize = 32 + 32 + 32 + 32 + 33 + 64;
const TRUST_BACKUP_ACK_PREFIX: &str = "exact-trust-backup ";
const TRUST_BACKUP_STDOUT_LIMIT: usize = 64 * 1024;

fn domain_channel_sha256(domain: &str, channel: &str) -> [u8; 32] {
    let mut buf = Vec::with_capacity(domain.len() + 1 + channel.len());
    buf.extend_from_slice(domain.as_bytes());
    buf.push(0);
    buf.extend_from_slice(channel.as_bytes());
    exact_trust::sha256_bytes(&buf)
}

pub(super) struct Backup {
    command: PathBuf,
    receipt: PathBuf,
    trust_receipt: PathBuf,
}

impl Backup {
    #[cfg(test)]
    pub(super) fn for_test(command: PathBuf, signer: &Signer) -> Self {
        Self {
            command,
            receipt: signer.path.with_extension("ledger.backup"),
            trust_receipt: signer.trust_path.with_extension("trust.backup"),
        }
    }

    pub(super) fn configured(signer: &Signer) -> Result<Self> {
        let command = std::env::var_os("EXACT_TOOLCHAIN_BACKUP_COMMAND")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                refusal(
                    "toolchain.backup-unconfigured",
                    "set EXACT_TOOLCHAIN_BACKUP_COMMAND to the absolute path of the signer backup executable",
                )
            })?;
        Ok(Self {
            command,
            receipt: signer.path.with_extension("ledger.backup"),
            trust_receipt: signer.trust_path.with_extension("trust.backup"),
        })
    }

    /// Checks any retained evidence even when an operator explicitly retries the backup.
    pub(super) fn covered(&self, signer: &Signer) -> Result<bool> {
        let ledger = &signer.ledger;
        let ledger_covered = if fs::symlink_metadata(&self.receipt)
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            ledger.bytes().is_empty()
        } else {
            let invalid = || {
                refusal(
                    "toolchain.backup-pending",
                    "restore the trusted signer backup receipt before backing up or publishing",
                )
            };
            let behind = || {
                refusal(
                    "toolchain.ledger-behind",
                    "restore a signer ledger that extends the last backup receipt, or retire this key and start a new stream",
                )
            };
            let receipt = read(
                &self.receipt,
                RECEIPT_BYTES as u64,
                "backup-receipt",
                "toolchain.backup-pending",
            )
            .map_err(|_| invalid())?;
            let receipt: [u8; RECEIPT_BYTES] = receipt.try_into().map_err(|_| invalid())?;
            let (length, hash) = receipt.split_at(8);
            let length = usize::try_from(u64::from_be_bytes(length.try_into().unwrap()))
                .map_err(|_| behind())?;
            let prefix = ledger.bytes().get(..length).ok_or_else(behind)?;
            observe("hash", "backed-ledger", prefix.len());
            if digest(prefix).as_bytes() != hash {
                return Err(behind());
            }
            prefix.len() == ledger.bytes().len()
        };
        let trust_covered = self.trust_covered(signer)?;
        Ok(ledger_covered && trust_covered)
    }

    fn trust_covered(&self, signer: &Signer) -> Result<bool> {
        if fs::symlink_metadata(&self.trust_receipt)
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(signer.trust_ledger.floor().is_none());
        }
        let invalid = || {
            refusal(
                "toolchain.backup-pending",
                "restore the trusted signer trust backup receipt before backing up or publishing",
            )
        };
        let behind = || {
            refusal(
                "toolchain.ledger-behind",
                "restore a signer trust floor that extends the last backup receipt, or retire this key and start a new stream",
            )
        };
        let raw_receipt = read(
            &self.trust_receipt,
            TRUST_RECEIPT_BYTES as u64,
            "trust-backup-receipt",
            "toolchain.backup-pending",
        )
        .map_err(|_| invalid())?;
        let receipt: [u8; TRUST_RECEIPT_BYTES] = raw_receipt.try_into().map_err(|_| invalid())?;
        let r_root_v = u64::from_be_bytes(receipt[0..8].try_into().unwrap());
        let r_targets_seq = u64::from_be_bytes(receipt[8..16].try_into().unwrap());
        let r_ts_seq = u64::from_be_bytes(receipt[16..24].try_into().unwrap());
        let r_time_floor = u64::from_be_bytes(receipt[24..32].try_into().unwrap());
        let r_dc_sha: [u8; 32] = receipt[32..64].try_into().unwrap();
        let r_root_sha: [u8; 32] = receipt[64..96].try_into().unwrap();
        let r_targets_sha: [u8; 32] = receipt[96..128].try_into().unwrap();
        let r_ts_sha = match receipt[128] {
            0 => {
                if receipt[129..161] != [0u8; 32] {
                    return Err(invalid());
                }
                None
            }
            1 => Some(<[u8; 32]>::try_from(&receipt[129..161]).unwrap()),
            _ => return Err(invalid()),
        };
        let r_hash = &receipt[161..TRUST_RECEIPT_BYTES];
        let (Some(floor), Some(trust_bytes)) =
            (signer.trust_ledger.floor(), signer.trust_ledger.raw_bytes())
        else {
            return Err(behind());
        };
        if domain_channel_sha256(&floor.domain, &floor.channel) != r_dc_sha
            || floor.root_version < r_root_v
            || (floor.root_version == r_root_v && floor.root_sha256 != r_root_sha)
            || floor.targets_seq < r_targets_seq
            || (floor.targets_seq == r_targets_seq && floor.targets_sha256 != r_targets_sha)
            || floor.timestamp_seq_floor < r_ts_seq
            || (floor.timestamp_seq_floor == r_ts_seq
                && floor.timestamp_sha256.is_some()
                && r_ts_sha.is_some()
                && floor.timestamp_sha256 != r_ts_sha)
            || floor.time_floor < r_time_floor
        {
            return Err(behind());
        }
        let current_hash = digest(trust_bytes);
        if floor.root_version == r_root_v
            && floor.targets_seq == r_targets_seq
            && floor.timestamp_seq_floor == r_ts_seq
            && floor.time_floor == r_time_floor
        {
            if current_hash.as_bytes() == r_hash {
                return Ok(true);
            }
            return Err(behind());
        }
        Ok(false)
    }

    pub(super) fn confirm(&self, signer: &Signer) -> Result<()> {
        if self.covered(signer)? {
            return Ok(());
        }
        Err(refusal(
            "toolchain.backup-pending",
            "complete the last signer ledger backup with --backup PRIVATE_KEY_DER before publishing or repairing the head",
        ))
    }

    pub(super) fn run(&self, signer: &Signer) -> Result<()> {
        let failed = || {
            refusal(
                "toolchain.backup-failed",
                "the signed row is durable; fix the backup executable or destination and run --backup PRIVATE_KEY_DER, then repair the head",
            )
        };
        let ledger = signer.ledger.bytes();
        let mut receipt = [0; RECEIPT_BYTES];
        receipt[..8].copy_from_slice(&(ledger.len() as u64).to_be_bytes());
        observe("hash", "backup-ledger", ledger.len());
        receipt[8..].copy_from_slice(digest(ledger).as_bytes());
        let trust_receipt = if let (Some(floor), Some(trust_bytes)) =
            (signer.trust_ledger.floor(), signer.trust_ledger.raw_bytes())
        {
            let trust_hash = digest(trust_bytes);
            let mut child = Command::new(&self.command)
                .args([&signer.path, &signer.records, &signer.trust_path])
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .map_err(|_| failed())?;
            let mut stdout_buf = Vec::new();
            let mut truncated = false;
            if let Some(mut stdout) = child.stdout.take() {
                stdout
                    .by_ref()
                    .take((TRUST_BACKUP_STDOUT_LIMIT + 1) as u64)
                    .read_to_end(&mut stdout_buf)
                    .map_err(|_| failed())?;
                if stdout_buf.len() > TRUST_BACKUP_STDOUT_LIMIT {
                    truncated = true;
                    let _ = io::copy(&mut stdout, &mut io::sink());
                }
            }
            let status = child.wait().map_err(|_| failed())?;
            if !status.success() {
                return Err(failed());
            }
            let expected_ack = format!("{TRUST_BACKUP_ACK_PREFIX}{trust_hash}");
            let confirmed = !truncated
                && std::str::from_utf8(&stdout_buf)
                    .ok()
                    .is_some_and(|stdout| stdout.lines().any(|line| line.trim() == expected_ack));
            if !confirmed {
                return Err(refusal(
                    "toolchain.backup-failed",
                    "the backup executable did not confirm backing up the signer trust floor; update it to accept the 3rd trust-floor path and emit 'exact-trust-backup <sha256>' on stdout, then run --backup PRIVATE_KEY_DER",
                ));
            }
            let mut tr = [0u8; TRUST_RECEIPT_BYTES];
            tr[0..8].copy_from_slice(&floor.root_version.to_be_bytes());
            tr[8..16].copy_from_slice(&floor.targets_seq.to_be_bytes());
            tr[16..24].copy_from_slice(&floor.timestamp_seq_floor.to_be_bytes());
            tr[24..32].copy_from_slice(&floor.time_floor.to_be_bytes());
            tr[32..64].copy_from_slice(&domain_channel_sha256(&floor.domain, &floor.channel));
            tr[64..96].copy_from_slice(&floor.root_sha256);
            tr[96..128].copy_from_slice(&floor.targets_sha256);
            if let Some(ts_sha) = floor.timestamp_sha256 {
                tr[128] = 1;
                tr[129..161].copy_from_slice(&ts_sha);
            }
            tr[161..TRUST_RECEIPT_BYTES].copy_from_slice(trust_hash.as_bytes());
            Some(tr)
        } else {
            let status = Command::new(&self.command)
                .args([&signer.path, &signer.records])
                .status()
                .map_err(|_| failed())?;
            if !status.success() {
                return Err(failed());
            }
            None
        };
        let directory = self.receipt.parent().expect("the ledger has a directory");
        staged_file(directory, &receipt, fs::Permissions::from_mode(0o600))
            .and_then(|stage| stage.persist(&self.receipt).map_err(super::io))
            .map_err(|_| failed())?;
        if let Some(tr) = trust_receipt {
            staged_file(directory, &tr, fs::Permissions::from_mode(0o600))
                .and_then(|stage| stage.persist(&self.trust_receipt).map_err(super::io))
                .map_err(|_| failed())?;
        }
        signer.directory.sync_all().map_err(|_| failed())?;
        observe("backup", "completed", 1);
        Ok(())
    }
}
