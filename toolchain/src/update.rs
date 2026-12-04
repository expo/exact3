use crate::cache_update::CacheUpdate;
use crate::fetch::{Deadline, Origin};
use crate::local::{keep, located, read_app, separate};
use crate::release::{
    commit_path, signature_hex, staged_file, sync_after_replace, unix_time, CommitRecord,
    ReleaseReceipt,
};
use crate::{digest, io, pin_from, refuse, Result, TARGET};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::{
    fs::{File, Metadata},
    path::Path,
    sync::Arc,
};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Current,
    Available,
    Updated,
}

#[derive(Serialize)]
pub struct Update {
    pub status: Status,
    pub previous: String,
    pub toolchain: String,
    pub commit: String,
    pub sequence: u64,
    pub head_age_seconds: u64,
    pub head_future_seconds: u64,
    pub head_age_warning: bool,
}

const HEAD_WARNING_SECONDS: u64 = 3 * 24 * 60 * 60;
const FUTURE_ALLOWANCE_SECONDS: u64 = 5 * 60;

#[derive(Deserialize)]
struct SavedRelease {
    #[serde(
        default,
        rename = "toolchainRelease",
        deserialize_with = "present_receipt"
    )]
    release: Option<ReleaseReceipt>,
}

fn present_receipt<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<ReleaseReceipt>, D::Error> {
    ReleaseReceipt::deserialize(deserializer).map(Some)
}

fn validate_and_match_receipt(saved: &ReleaseReceipt, candidate: &ReleaseReceipt) -> Result<bool> {
    if saved.sequence == 0
        || saved.root_version == 0
        || saved.channel.is_empty()
        || !crate::hex(&saved.targets_sha256, 64)
    {
        return Err(invalid_receipt());
    }
    if saved.channel != candidate.channel {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "origin channel {} disagrees with saved receipt channel {}",
                candidate.channel, saved.channel
            ),
        ));
    }
    if candidate.root_version < saved.root_version {
        return Err(stale(saved.sequence));
    }
    let same =
        saved.sequence == candidate.sequence && saved.targets_sha256 == candidate.targets_sha256;
    if candidate.sequence < saved.sequence || (candidate.sequence == saved.sequence && !same) {
        return Err(stale(saved.sequence));
    }
    Ok(same)
}

impl Update {
    pub fn text(&self) -> String {
        let status = match self.status {
            Status::Current => format!("Toolchain {} is current", self.toolchain),
            Status::Available => format!(
                "Toolchain {} is available; retaining {}",
                self.toolchain, self.previous
            ),
            Status::Updated => format!("Updated toolchain to {}", self.toolchain),
        };
        let ahead = self.head_future_seconds;
        if ahead > 0 {
            let far = ahead > FUTURE_ALLOWANCE_SECONDS;
            let check = far.then_some("; check this clock and the signer's");
            let check = check.unwrap_or_default();
            return format!(
                "{status}\nThe targets' signed time is {ahead} s ahead of this clock{check}."
            );
        }
        let age = self.head_age_seconds;
        if self.head_age_warning {
            format!("{status}\nWARNING: the origin targets' signed time is {age} s old (older than three days). The origin may be withholding newer releases. Contact the release operator to confirm the current release.")
        } else {
            format!("{status}\nThe targets' signed time is {age} s old.")
        }
    }
}

fn invalid_receipt() -> crate::Refusal {
    refuse(
        "toolchain.receipt-invalid",
        "repair the saved toolchainRelease receipt",
    )
}

fn stale(sequence: u64) -> crate::Refusal {
    refuse(
        "toolchain.head-stale",
        format!(
            "expected a targets release above sequence {sequence} or the same verified targets"
        ),
    )
}

/// Development only (compiled out unless `--features dev-authority`): announces a point
/// and waits there until the FIFO named by `EXACT_TOOLCHAIN_HOLD` has a reader, so a test
/// acts at that point and nowhere else. The name is opened for writing as it is: nothing is
/// created or truncated, and anything there that is not a pipe is left unwritten.
pub fn hold(point: &str) {
    #[cfg(feature = "dev-authority")]
    {
        if let Some(fifo) = std::env::var_os("EXACT_TOOLCHAIN_HOLD") {
            eprintln!("toolchain-hold {point}");
            use std::{io::Write, os::unix::fs::FileTypeExt};
            let pipe = std::fs::OpenOptions::new().write(true).open(fifo).ok();
            let pipe = pipe.filter(|file| file.metadata().is_ok_and(|m| m.file_type().is_fifo()));
            let _ = pipe.map(|mut pipe| pipe.write_all(point.as_bytes()));
        }
    }
    #[cfg(not(feature = "dev-authority"))]
    {
        let _ = point;
    }
}

pub fn update(app: &Path, origin: &Path, check: bool) -> Result<Update> {
    let cache = std::env::var_os("EXACT_TOOLCHAIN_CACHE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| app.join(".exact/toolchain"));
    update_in_cache(app, origin, &cache, check)
}

pub fn update_in_cache(app: &Path, origin: &Path, cache: &Path, check: bool) -> Result<Update> {
    let deadline = Deadline::new()?;
    let url = origin.to_str().is_some_and(located);
    let (places, cache_index, spelt) = if url {
        (separate(&[cache, app], Some((1, 0)))?, 0, origin.to_owned())
    } else {
        let spelt = std::path::absolute(origin).map_err(io)?;
        let (origin, cache, app) = (origin.to_owned(), cache.to_owned(), app.to_owned());
        (
            deadline.run("origin directory", move || {
                separate(&[&origin, &cache, &app], Some((2, 1)))
            })?,
            1,
            spelt,
        )
    };
    let places = Arc::new(places);
    let confirm_places = || {
        if url {
            places.confirm()
        } else {
            let places = places.clone();
            deadline.run("origin directory", move || places.confirm())
        }
    };
    let keep = || {
        keep(
            &spelt,
            places.path(cache_index),
            places.path(cache_index + 1),
        )
    };
    let (cache, app) = (
        places.path(cache_index).to_owned(),
        places.path(cache_index + 1),
    );
    let source = if cache_index == 0 {
        origin
    } else {
        places.path(0)
    };
    let source = Origin::open(source, "toolchain.offline", deadline)?;
    let path = app.join("app.json");
    let (original, config_init, previous, saved_receipt) = {
        let lock = File::open(app).map_err(io)?;
        #[cfg(feature = "dev-authority")]
        if std::env::var_os("EXACT_TOOLCHAIN_WORK_COUNTS").is_some() {
            eprintln!("toolchain-app-lock");
        }
        lock.lock().map_err(io)?;
        let (original, _) = read_app(&path)?;
        let config: Value = serde_json::from_slice(&original)
            .map_err(|_| refuse("toolchain.app-invalid", "repair app.json: it is not JSON"))?;
        let previous = pin_from(&config)?;
        let saved: SavedRelease =
            serde_json::from_slice(&original).map_err(|_| invalid_receipt())?;
        (original, config, previous, saved.release)
    };
    let mut config = config_init;
    let now = unix_time()?;
    let prepared_trust =
        crate::trust::verify_origin_prepare(app, &source, now, saved_receipt.is_some())?;
    let targets = &prepared_trust.outcome.targets;
    if targets.target != TARGET {
        return Err(refuse(
            "toolchain.head-target",
            format!("use an origin for {TARGET}"),
        ));
    }
    let core_sha256 = targets
        .core_sha256
        .map(|bytes| signature_hex(&bytes))
        .ok_or_else(|| {
            refuse(
                "toolchain.trust-refused",
                "targets metadata omitted core_sha256",
            )
        })?;
    let record_sha256 = signature_hex(&targets.manifest_sha256);
    let receipt = ReleaseReceipt {
        sequence: targets.sequence,
        targets_sha256: digest(&prepared_trust.targets),
        root_version: prepared_trust.outcome.next_state.root_version,
        channel: targets.channel.clone(),
    };
    let current = match &saved_receipt {
        Some(saved) => validate_and_match_receipt(saved, &receipt)?,
        None => false,
    };
    if current && previous != core_sha256 {
        return Err(stale(targets.sequence));
    }
    let head_age_seconds = now.saturating_sub(targets.issued_at);
    let mut result = Update {
        status: if current {
            Status::Current
        } else {
            Status::Available
        },
        previous: format!("sha256:{previous}"),
        toolchain: format!("sha256:{core_sha256}"),
        commit: targets.commit.clone(),
        sequence: targets.sequence,
        head_age_seconds,
        head_future_seconds: targets.issued_at.saturating_sub(now),
        head_age_warning: head_age_seconds > HEAD_WARNING_SECONDS,
    };
    if check {
        let lock = File::open(app).map_err(io)?;
        lock.lock().map_err(io)?;
        crate::trust::confirm_and_persist_activation(
            &lock,
            app,
            &prepared_trust,
            unix_time()?,
            saved_receipt.is_some(),
        )?;
        return Ok(result);
    }
    if current {
        let lock = File::open(app).map_err(io)?;
        lock.lock().map_err(io)?;
        crate::trust::confirm_and_persist_activation(
            &lock,
            app,
            &prepared_trust,
            unix_time()?,
            saved_receipt.is_some(),
        )?;
        keep();
        return Ok(result);
    }
    let record = source.record(&commit_path(&result.commit)?)?;
    if digest(&record) != record_sha256 {
        return Err(refuse(
            "toolchain.hash-mismatch",
            "commit record differs from the signed targets metadata",
        ));
    }
    let record = CommitRecord::parse(&record, &result.commit, Some(&targets.target))?;
    if record.core_hash() != core_sha256 {
        return Err(refuse(
            "toolchain.hash-mismatch",
            "core pin differs from the signed targets metadata",
        ));
    }
    let mut cache = CacheUpdate::new(cache)?;
    record.verify_archives(
        |hash, size| source.archive(hash, Some(size)),
        |archive| cache.stage(archive),
    )?;
    let lock = File::open(app).map_err(io)?;
    lock.lock().map_err(io)?;
    let metadata = confirm_app(&path, &original)?;
    let confirmed = crate::trust::confirm_and_persist_activation(
        &lock,
        app,
        &prepared_trust,
        unix_time()?,
        saved_receipt.is_some(),
    )?;
    let final_receipt = ReleaseReceipt {
        sequence: confirmed.targets.sequence,
        targets_sha256: digest(&prepared_trust.targets),
        root_version: confirmed.next_state.root_version,
        channel: confirmed.targets.channel,
    };
    config["toolchain"] = Value::from(result.toolchain.clone());
    config["toolchainRelease"] = serde_json::to_value(final_receipt).map_err(io)?;
    let stage = stage_app(app, &config, metadata)?;
    cache.publish()?;
    hold("pin");
    confirm_app(&path, &original)?;
    confirm_places()?;
    cache.confirm()?;
    stage.persist(&path).map_err(io)?;
    cache.commit();
    keep();
    sync_after_replace(&lock, "app.json")?;
    result.status = Status::Updated;
    Ok(result)
}

fn stage_app(app: &Path, config: &Value, metadata: Metadata) -> Result<tempfile::NamedTempFile> {
    let mut next = serde_json::to_vec_pretty(config).map_err(io)?;
    next.push(b'\n');
    staged_file(app, &next, metadata.permissions())
}

fn confirm_app(path: &Path, original: &[u8]) -> Result<Metadata> {
    let (current, metadata) =
        read_app(path).map_err(|e| refuse("toolchain.app-changed", e.reason))?;
    if current != original {
        return Err(refuse(
            "toolchain.app-changed",
            "retry from an unchanged regular app.json",
        ));
    }
    Ok(metadata)
}
