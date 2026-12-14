#[cfg(unix)]
use crate::{
    app_exchange::{self, Stage, APP_NAME},
    cache_update::CacheUpdate,
    digest,
    fetch::{Deadline, Origin},
    io,
    local::{keep, located, read_app_at, require_origin, separate},
    pin_from,
    release::{
        commit_name, signed_message, trusted_key, unix_time, verify_head, CommitRecord,
        ReleaseReceipt,
    },
    TARGET,
};
use crate::{refuse, Result, Use};
use serde::Serialize;
#[cfg(unix)]
use serde::{Deserialize, Deserializer};
#[cfg(unix)]
use serde_json::Value;
use std::path::Path;
#[cfg(unix)]
use std::{
    fs::{File, Metadata},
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

#[cfg(unix)]
const HEAD_WARNING_SECONDS: u64 = 3 * 24 * 60 * 60;
const FUTURE_ALLOWANCE_SECONDS: u64 = 5 * 60;

#[cfg(unix)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedReceipt {
    sequence: u64,
    head_sha256: String,
    signed_at: Option<u64>,
}

#[cfg(unix)]
impl SavedReceipt {
    fn matches(&self, receipt: &ReleaseReceipt) -> Result<bool> {
        if self.sequence == 0 || !crate::hex(&self.head_sha256, 64) {
            return Err(invalid_receipt());
        }
        let same = self.sequence == receipt.sequence
            && self.signed_at == Some(receipt.signed_at)
            && self.head_sha256 == receipt.head_sha256;
        if receipt.sequence < self.sequence || receipt.sequence == self.sequence && !same {
            return Err(stale(self.sequence));
        }
        Ok(same)
    }
}

#[cfg(unix)]
#[derive(Deserialize)]
struct SavedRelease {
    #[serde(
        default,
        rename = "toolchainRelease",
        deserialize_with = "present_receipt"
    )]
    applied: Option<SavedReceipt>,
    #[serde(
        default,
        rename = "toolchainVerifiedRelease",
        deserialize_with = "present_receipt"
    )]
    verified: Option<SavedReceipt>,
    #[serde(default, rename = "toolchainTrustMigrated")]
    trust_migrated: bool,
}

#[cfg(unix)]
fn present_receipt<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<SavedReceipt>, D::Error> {
    SavedReceipt::deserialize(deserializer).map(Some)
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
        // A signed time ahead of this clock has no age: it is said to be ahead, and past the
        // allowance the clocks are named as what to check.
        let ahead = self.head_future_seconds;
        if ahead > 0 {
            let far = ahead > FUTURE_ALLOWANCE_SECONDS;
            let check = far.then_some("; check this clock and the signer's");
            let check = check.unwrap_or_default();
            return format!(
                "{status}\nThe head's signed time is {ahead} s ahead of this clock{check}."
            );
        }
        let age = self.head_age_seconds;
        if self.head_age_warning {
            format!("{status}\nWARNING: the origin head's signed time is {age} s old (older than three days). The origin may be withholding newer releases. Contact the release operator to confirm the current head.")
        } else {
            format!("{status}\nThe head's signed time is {age} s old.")
        }
    }
}

#[cfg(unix)]
fn invalid_receipt() -> crate::Refusal {
    refuse("toolchain.receipt-invalid", "repair the saved head receipt")
}

#[cfg(unix)]
fn stale(sequence: u64) -> crate::Refusal {
    refuse(
        "toolchain.head-stale",
        format!("expected a head above sequence {sequence} or the same verified head"),
    )
}

/// Development only: announces a point and waits there until the FIFO named by
/// `EXACT_TOOLCHAIN_HOLD` has a reader, so a test acts at that point and nowhere else. The
/// name is opened for writing as it is: nothing is created or truncated, and anything there
/// that is not a pipe is left unwritten.
#[cfg(unix)]
pub fn hold(point: &str) {
    let named = cfg!(debug_assertions).then(|| std::env::var_os("EXACT_TOOLCHAIN_HOLD"));
    if let Some(fifo) = named.flatten() {
        eprintln!("toolchain-hold {point}");
        use std::{io::Write, os::unix::fs::FileTypeExt};
        let pipe = std::fs::OpenOptions::new().write(true).open(fifo).ok();
        let pipe = pipe.filter(|file| file.metadata().is_ok_and(|m| m.file_type().is_fifo()));
        let _ = pipe.map(|mut pipe| pipe.write_all(point.as_bytes()));
    }
}

pub fn update(app: &Path, origin: &Path, check: bool) -> Result<Update> {
    let cache = std::env::var_os("EXACT_TOOLCHAIN_CACHE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| app.join(".exact/toolchain"));
    update_in_cache(app, origin, &cache, check)
}

pub fn update_in_cache(app: &Path, origin: &Path, cache: &Path, check: bool) -> Result<Update> {
    update_in_cache_with_airgap(app, origin, cache, check, false)
}

pub fn update_in_cache_with_airgap(
    app: &Path,
    origin: &Path,
    cache: &Path,
    check: bool,
    airgapped: bool,
) -> Result<Update> {
    update_selected(app, origin, cache, check, None, airgapped)
}

pub fn update_core_in_cache(app: &Path, origin: &Path, cache: &Path) -> Result<Update> {
    update_core_in_cache_with_airgap(app, origin, cache, false)
}

pub fn update_core_in_cache_with_airgap(
    app: &Path,
    origin: &Path,
    cache: &Path,
    airgapped: bool,
) -> Result<Update> {
    update_selected(app, origin, cache, false, Some(Use::WebBuild), airgapped)
}

// A launch installs the existing pin. Changing it also requires a durable
// exchange of app.json and the corresponding update records.
#[cfg(windows)]
fn update_selected(
    _app: &Path,
    _origin: &Path,
    _cache: &Path,
    _check: bool,
    _usage: Option<Use>,
    _airgapped: bool,
) -> Result<Update> {
    Err(refuse(
        "toolchain.unsupported-host",
        "Run the toolchain update on Linux or macOS before launching the pinned app on Windows",
    ))
}

#[cfg(unix)]
fn update_selected(
    app: &Path,
    origin: &Path,
    cache: &Path,
    check: bool,
    usage: Option<Use>,
    airgapped: bool,
) -> Result<Update> {
    require_origin(origin, airgapped)?;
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
    let source = Origin::open(source, "toolchain.offline", deadline, airgapped)?;
    let bytes = source.head()?;
    let head = verify_head(&bytes, &trusted_key()?)?;
    if head.target != TARGET {
        return Err(refuse(
            "toolchain.head-target",
            format!("use an origin for {TARGET}"),
        ));
    }
    let lock = crate::local::open_app_dir(app)?;
    // The head read can take long; the workspace opened now must be the one checked.
    places.holds(cache_index + 1, &lock)?;
    if cfg!(debug_assertions) && std::env::var_os("EXACT_TOOLCHAIN_WORK_COUNTS").is_some() {
        eprintln!("toolchain-app-lock");
    }
    lock.lock().map_err(io)?;
    app_exchange::reconcile(&lock)?;
    let now = unix_time()?;
    let (original, metadata) = read_app_at(&lock, Path::new(APP_NAME))?;
    let confirm_app = || app_exchange::confirm_unchanged(&lock, &original, &metadata);
    let mut config: Value = serde_json::from_slice(&original)
        .map_err(|_| refuse("toolchain.app-invalid", "repair app.json: it is not JSON"))?;
    let previous = pin_from(&config)?;
    let saved: SavedRelease = serde_json::from_slice(&original).map_err(|_| invalid_receipt())?;
    let prepared_trust = crate::trust_bridge::verify_origin_prepare(
        &lock,
        &source,
        &head,
        now,
        saved.trust_migrated,
    )?;
    let receipt = ReleaseReceipt {
        sequence: head.sequence,
        head_sha256: digest(signed_message(&head).as_bytes()),
        signed_at: head.signed_at,
    };
    let same = |saved: Option<SavedReceipt>| saved.map_or(Ok(false), |row| row.matches(&receipt));
    let verified = same(saved.verified)?;
    let current = same(saved.applied)?;
    if current && previous != head.core_sha256 {
        return Err(stale(head.sequence));
    }
    let head_age_seconds = now.saturating_sub(head.signed_at);
    let mut result = Update {
        status: if current {
            Status::Current
        } else {
            Status::Available
        },
        previous: format!("sha256:{previous}"),
        toolchain: format!("sha256:{}", head.core_sha256),
        commit: head.commit,
        sequence: head.sequence,
        head_age_seconds,
        head_future_seconds: head.signed_at.saturating_sub(now),
        head_age_warning: head_age_seconds > HEAD_WARNING_SECONDS,
    };
    let stamp_migrated = prepared_trust.is_some() && !saved.trust_migrated;
    if check {
        if let Some(prepared) = &prepared_trust {
            crate::trust_bridge::save_state(&lock, &prepared.outcome.next_state)?;
        }
        if (!current && !verified) || stamp_migrated {
            if !current && !verified {
                config["toolchainVerifiedRelease"] = serde_json::to_value(&receipt).map_err(io)?;
            }
            if prepared_trust.is_some() {
                config["toolchainTrustMigrated"] = Value::Bool(true);
            }
            let stage = stage_app(&lock, &config, &metadata)?;
            confirm_places()?;
            app_exchange::replace(stage, &original, &metadata, None, || {})?;
        }
        return Ok(result);
    }
    let warm = if current && usage.is_some() {
        CacheUpdate::current_core(cache.as_path(), &head.core_sha256)?
    } else {
        None
    };
    if current && (usage.is_none() || warm.is_some()) {
        confirm_app()?;
        confirm_places()?;
        if let Some(prepared) = &prepared_trust {
            crate::trust_bridge::save_state(&lock, &prepared.outcome.next_state)?;
            if stamp_migrated {
                config["toolchainTrustMigrated"] = Value::Bool(true);
                let stage = stage_app(&lock, &config, &metadata)?;
                app_exchange::replace(stage, &original, &metadata, None, || {})?;
            }
        }
        keep();
        return Ok(result);
    }
    lock.unlock().map_err(io)?;
    let record = source.record(&commit_name(&result.commit)?)?;
    if digest(&record) != head.record_sha256 {
        return Err(refuse(
            "toolchain.hash-mismatch",
            "commit record differs from the signed head",
        ));
    }
    let record = CommitRecord::parse(&record, &result.commit, Some(&head.target))?;
    if record.core_hash() != head.core_sha256 {
        return Err(refuse(
            "toolchain.hash-mismatch",
            "core pin differs from the signed head",
        ));
    }
    let mut cache = CacheUpdate::new(cache)?;
    record.verify_selected_archives(
        usage,
        |hash, size| source.archive(hash, Some(size)),
        |archive| cache.stage(archive),
    )?;
    lock.lock().map_err(io)?;
    app_exchange::reconcile(&lock)?;
    confirm_app()?;
    confirm_places()?;
    if let Some(prepared) = &prepared_trust {
        crate::trust_bridge::confirm_and_persist_activation(&lock, prepared, unix_time()?)?;
        config["toolchainTrustMigrated"] = Value::Bool(true);
    } else if crate::trust_bridge::load_state(&lock)?.is_some() {
        return Err(refuse(
            "toolchain.trust-downgrade",
            "trust state was installed while this legacy update ran; retry under trust verification",
        ));
    }
    if !current {
        config["toolchain"] = Value::from(result.toolchain.clone());
        config["toolchainRelease"] = serde_json::to_value(receipt).map_err(io)?;
        config
            .as_object_mut()
            .expect("a pin is an object")
            .remove("toolchainVerifiedRelease");
        result.status = Status::Updated;
    }
    let stage = (!current || stamp_migrated)
        .then(|| stage_app(&lock, &config, &metadata))
        .transpose()?;
    cache.publish()?;
    hold("pin");
    confirm_app()?;
    confirm_places()?;
    cache.confirm()?;
    if let Some(stage) = stage {
        app_exchange::replace(stage, &original, &metadata, None, || cache.commit())?;
    } else {
        cache.commit();
    }
    keep();
    Ok(result)
}

#[cfg(unix)]
fn stage_app<'a>(app: &'a File, config: &Value, metadata: &Metadata) -> Result<Stage<'a>> {
    let mut next = serde_json::to_vec_pretty(config).map_err(io)?;
    next.push(b'\n');
    Stage::new(app, &next, metadata.permissions())
}
