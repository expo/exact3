//! Authenticated origin checkpoint loading and monotonicity floor resolution
//! for `trust_publish_origin` (LLP 1193 S2).
use super::{
    active_marker_name, check_replaceable_regular_at, create_stage_file, list_origin_root_versions,
    prev_targets_name, ts_targets_name, validate_origin_root_chain, ValidatedOriginChain,
    ACTIVE_MARKER_PREFIX, EXPOSED_TS_PREFIX, MAX_STAGE_SCAN, MAX_TRUST_DIR_ENTRIES,
    PREV_TARGETS_PREFIX, TS_TARGETS_PREFIX,
};
use crate::local::read_confined_optional;
use crate::trust_publish::{
    verify_bundle_against_root, OriginCheckpoint, CHECKPOINT_LIMIT, TARGETS_FILE, TIMESTAMP_FILE,
    TRUST_SUBDIR,
};
use crate::{io, refuse, Result};
use exact_trust::{parse_root, parse_targets, ROOT_LIMIT, TARGETS_LIMIT, TIMESTAMP_LIMIT};
use rustix::{
    fs::{openat, renameat, statat, unlinkat, AtFlags, Dir, FileType, Mode, OFlags},
    io::Errno,
};
use std::{fs::File, path::Path};

/// Writes `bytes` to a fresh, independently fsynced inode and atomically
/// replaces `dest`, marking `*replaced = true` immediately after `renameat`
/// succeeds before calling `sync_fn` so callers never roll back after a
/// post-rename sync failure.
pub(crate) fn write_atomic_witness_with(
    trust_fd: &File,
    dest: &str,
    bytes: &[u8],
    replaced: &mut bool,
    sync_fn: &mut impl FnMut(&File, &str) -> Result<()>,
) -> Result<()> {
    let stage = create_stage_file(trust_fd, bytes)?;
    if let Err(e) = renameat(trust_fd, stage.as_str(), trust_fd, dest) {
        let _ = unlinkat(trust_fd, stage.as_str(), AtFlags::empty());
        return Err(io(e));
    }
    *replaced = true;
    sync_fn(trust_fd, dest)
}

pub(crate) fn cleanup_stale_stage_files(trust_fd: &File, active_root_version: u64) -> Result<()> {
    let dir_fd = openat(
        trust_fd,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io)?;
    let mut dir = Dir::read_from(File::from(dir_fd)).map_err(io)?;
    let keep_marker = active_marker_name(active_root_version);
    // Collect matching names first so unlinking never mutates the directory while iterating.
    // Remove obsolete stages and snapshots in Phase 1 and durably sync the directory
    // BEFORE removing superseded `.trust-active.<old>.txt` checkpoints in Phase 2, so a
    // crash during cleanup can never strand old-key snapshots without their predecessor
    // checkpoint.
    let mut stale_artifacts = Vec::new();
    let mut stale_checkpoints = Vec::new();
    let mut entries = 0usize;
    while let Some(entry) = dir.next() {
        entries += 1;
        if entries > MAX_TRUST_DIR_ENTRIES {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("origin trust directory exceeds entry cap ({MAX_TRUST_DIR_ENTRIES})"),
            ));
        }
        let entry = entry.map_err(io)?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if name.starts_with(".trust-stage-")
            || name.starts_with(".trust-restore-")
            || name.starts_with(EXPOSED_TS_PREFIX)
            || name.starts_with(PREV_TARGETS_PREFIX)
            || name.starts_with(TS_TARGETS_PREFIX)
        {
            stale_artifacts.push(name.to_owned());
        } else if name.starts_with(ACTIVE_MARKER_PREFIX) && name != keep_marker {
            stale_checkpoints.push(name.to_owned());
        }
    }
    drop(dir);
    if !stale_artifacts.is_empty() {
        for name in stale_artifacts {
            match unlinkat(trust_fd, name.as_str(), AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(e) => return Err(io(e)),
            }
        }
        trust_fd.sync_all().map_err(io)?;
    }
    if !stale_checkpoints.is_empty() {
        for name in stale_checkpoints {
            match unlinkat(trust_fd, name.as_str(), AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(e) => return Err(io(e)),
            }
        }
        trust_fd.sync_all().map_err(io)?;
    }
    Ok(())
}

pub(super) fn scan_staged_timestamps(
    trust_fd: &File,
    active_root: &exact_trust::RootMetadata,
) -> Result<Vec<(exact_trust::TimestampMetadata, Vec<u8>)>> {
    let dir_fd = openat(
        trust_fd,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io)?;
    let mut dir = Dir::read_from(File::from(dir_fd)).map_err(io)?;
    let mut out = Vec::new();
    let mut entries = 0usize;
    let mut scanned = 0usize;
    while let Some(entry) = dir.next() {
        entries += 1;
        if entries > MAX_TRUST_DIR_ENTRIES {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("origin trust directory exceeds entry cap ({MAX_TRUST_DIR_ENTRIES})"),
            ));
        }
        let entry = entry.map_err(io)?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if !name.starts_with(EXPOSED_TS_PREFIX) {
            continue;
        }
        scanned += 1;
        if scanned > MAX_STAGE_SCAN {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("origin staged trust files exceed cap ({MAX_STAGE_SCAN})"),
            ));
        }
        let st = match statat(trust_fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(Errno::NOENT) => continue,
            Err(e) => return Err(io(e)),
        };
        if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
            return Err(refuse(
                "toolchain.origin-invalid",
                format!("staged trust entry {name} must be a regular file"),
            ));
        }
        if st.st_size < 0 || (st.st_size as u64) > TIMESTAMP_LIMIT as u64 {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("exposed timestamp marker {name} exceeds limit ({TIMESTAMP_LIMIT} bytes)"),
            ));
        }
        let Some(bytes) = read_confined_optional(
            trust_fd,
            Path::new(name),
            TIMESTAMP_LIMIT as u64,
            "toolchain.trust-refused",
        )?
        else {
            continue;
        };
        // Authenticate exposure markers strictly against the active final root's
        // timestamp keys so revoked keys from prior roots can never poison floors.
        if let Some(staged_ts) = crate::trust_publish::verify_timestamp_against_roots(
            &bytes,
            std::slice::from_ref(active_root),
        ) {
            out.push((staged_ts, bytes));
        }
    }
    Ok(out)
}

pub(super) fn read_active_checkpoint(
    trust_fd: &File,
    root: &exact_trust::RootMetadata,
    root_sha256: [u8; 32],
) -> Result<Option<OriginCheckpoint>> {
    let name = active_marker_name(root.version);
    let Some(bytes) = read_confined_optional(
        trust_fd,
        Path::new(&name),
        CHECKPOINT_LIMIT as u64,
        "toolchain.trust-refused",
    )?
    else {
        return Ok(None);
    };
    Ok(Some(crate::trust_publish::verify_origin_checkpoint(
        root,
        root_sha256,
        &bytes,
    )?))
}

fn read_verified_named_targets_any(
    trust_fd: &File,
    name: &str,
    roots: &[&exact_trust::RootMetadata],
) -> Result<Option<Vec<u8>>> {
    let snap = read_confined_optional(
        trust_fd,
        Path::new(name),
        TARGETS_LIMIT as u64,
        "toolchain.trust-refused",
    )?;
    if let Some(bytes) = snap.as_deref() {
        if !roots
            .iter()
            .any(|root| crate::trust_publish::verify_targets_against_root(bytes, root))
        {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("pre-rotation targets snapshot {name} failed verification"),
            ));
        }
    }
    Ok(snap)
}

fn read_verified_prev_targets(
    trust_fd: &File,
    version: u64,
    root: &exact_trust::RootMetadata,
) -> Result<Option<Vec<u8>>> {
    read_verified_named_targets_any(trust_fd, &prev_targets_name(version), &[root])
}

fn read_verified_ts_targets(
    trust_fd: &File,
    version: u64,
    root: &exact_trust::RootMetadata,
) -> Result<Option<Vec<u8>>> {
    read_verified_named_targets_any(trust_fd, &ts_targets_name(version), &[root])
}

pub(super) struct AuthenticatedOriginFloor {
    pub migrated: bool,
    /// Authenticated targets floor `(targets_seq, targets_sha256)` that live
    /// and candidate `targets.txt` must respect.
    pub targets_floor: Option<(u64, [u8; 32])>,
    /// Authenticated `timestamp_seq_floor` and exact `timestamp_sha256` (when
    /// the floor came from an `Automated` checkpoint or live timestamp).
    pub timestamp_floor: Option<(u64, Option<[u8; 32]>)>,
    /// Authenticated monotonic `time_floor` across rotations and policy changes.
    pub time_floor: u64,
    /// Preserved timestamp-bound pre-swap targets snapshot, if present on disk.
    pub ts_targets_snapshot: Option<Vec<u8>>,
}

fn merge_targets_floor(
    current: &mut Option<(u64, [u8; 32])>,
    seq: u64,
    sha: [u8; 32],
) -> Result<()> {
    match *current {
        None => *current = Some((seq, sha)),
        Some((cur_seq, cur_sha)) => {
            if seq > cur_seq {
                *current = Some((seq, sha));
            } else if seq == cur_seq && sha != cur_sha {
                return Err(refuse(
                    "toolchain.immutable-conflict",
                    format!("origin targets equivocates at seq {seq}"),
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn merge_timestamp_floor(
    current: &mut Option<(u64, Option<[u8; 32]>)>,
    seq: u64,
    sha: Option<[u8; 32]>,
) -> Result<()> {
    if seq == 0 && sha.is_none() {
        return Ok(());
    }
    match *current {
        None => *current = Some((seq, sha)),
        Some((cur_seq, cur_sha)) => {
            if seq > cur_seq {
                *current = Some((seq, sha));
            } else if seq == cur_seq {
                match (cur_sha, sha) {
                    (Some(a), Some(b)) if a != b => {
                        return Err(refuse(
                            "toolchain.immutable-conflict",
                            format!("origin timestamp equivocates at seq {seq}"),
                        ));
                    }
                    (None, Some(b)) => *current = Some((seq, Some(b))),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn check_signer_root_header(
    active_root: &exact_trust::RootMetadata,
    chain_root_at_sf: Option<[u8; 32]>,
    sf: &OriginCheckpoint,
) -> Result<()> {
    if sf.domain != active_root.domain || sf.channel != active_root.channel {
        return Err(refuse(
            "toolchain.trust-refused",
            "signer trust floor domain/channel disagrees with active root",
        ));
    }
    if active_root.version < sf.root_version {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "refusing root downgrade below signer floor v{} (candidate v{})",
                sf.root_version, active_root.version
            ),
        ));
    }
    if chain_root_at_sf != Some(sf.root_sha256) {
        return Err(refuse(
            "toolchain.immutable-conflict",
            format!(
                "refusing root chain divergence from signer floor pinned at v{}",
                sf.root_version
            ),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn enforce_signer_floor(
    active_root: &exact_trust::RootMetadata,
    chain_root_at_sf: Option<[u8; 32]>,
    migrated: bool,
    targets_floor: &mut Option<(u64, [u8; 32])>,
    timestamp_floor: &mut Option<(u64, Option<[u8; 32]>)>,
    time_floor: &mut u64,
    signer_floor: Option<&OriginCheckpoint>,
    allow_behind_signer: bool,
) -> Result<()> {
    let Some(sf) = signer_floor else {
        return Ok(());
    };
    check_signer_root_header(active_root, chain_root_at_sf, sf)?;
    let behind_targets = match *targets_floor {
        None => true,
        Some((s, h)) => s < sf.targets_seq || (s == sf.targets_seq && h != sf.targets_sha256),
    };
    let behind_ts = match *timestamp_floor {
        None => sf.timestamp_seq_floor > 0,
        Some((s, h)) => {
            s < sf.timestamp_seq_floor
                || (s == sf.timestamp_seq_floor
                    && sf.timestamp_sha256.is_some()
                    && h.is_some()
                    && h != sf.timestamp_sha256)
        }
    };
    let behind_time = *time_floor < sf.time_floor;
    let lost_migration = active_root.version == sf.root_version && !migrated;
    if !allow_behind_signer && (behind_targets || behind_ts || behind_time || lost_migration) {
        return Err(refuse(
            "toolchain.trust-refused",
            "origin trust metadata is behind or inconsistent with signer floor; run --repair-head ... --trust-bridge to recover forward",
        ));
    }
    merge_targets_floor(targets_floor, sf.targets_seq, sf.targets_sha256)?;
    merge_timestamp_floor(timestamp_floor, sf.timestamp_seq_floor, sf.timestamp_sha256)?;
    *time_floor = (*time_floor).max(sf.time_floor);
    Ok(())
}

/// Refuses exposing `root.<next_version>.txt` in a live origin trust directory
/// when the preceding root `prev` has not finished migrating its checkpoint and
/// live metadata (preventing stacked rotations from permanently stranding an
/// origin). Standalone root-staging directories with no live metadata are allowed.
pub(super) fn ensure_predecessor_migrated_for_root_exposure(
    dir_fd: &File,
    prev: &exact_trust::RootMetadata,
    prev_sha256: [u8; 32],
    next_version: u64,
    require_migrated: bool,
) -> Result<()> {
    let live_targets = read_confined_optional(
        dir_fd,
        Path::new(TARGETS_FILE),
        TARGETS_LIMIT as u64,
        "toolchain.trust-refused",
    )?;
    let live_ts = read_confined_optional(
        dir_fd,
        Path::new(TIMESTAMP_FILE),
        TIMESTAMP_LIMIT as u64,
        "toolchain.trust-refused",
    )?;
    let scan_fd = openat(
        dir_fd,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io)?;
    let mut dir = Dir::read_from(File::from(scan_fd)).map_err(io)?;
    let prev_marker = active_marker_name(prev.version);
    let mut has_any_trust_artifact = false;
    let mut has_older_marker = false;
    let mut entries = 0usize;
    while let Some(entry) = dir.next() {
        entries += 1;
        if entries > MAX_TRUST_DIR_ENTRIES {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("origin trust directory exceeds entry cap ({MAX_TRUST_DIR_ENTRIES})"),
            ));
        }
        let entry = entry.map_err(io)?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if name.starts_with(ACTIVE_MARKER_PREFIX) {
            has_any_trust_artifact = true;
            if name != prev_marker {
                has_older_marker = true;
            }
        } else if name.starts_with(PREV_TARGETS_PREFIX)
            || name.starts_with(TS_TARGETS_PREFIX)
            || name.starts_with(EXPOSED_TS_PREFIX)
            || name.starts_with(".trust-stage-")
            || name.starts_with(".trust-restore-")
        {
            has_any_trust_artifact = true;
        }
    }
    if !require_migrated && live_targets.is_none() && live_ts.is_none() && !has_any_trust_artifact {
        return Ok(());
    }
    let Some(prev_cp) = read_active_checkpoint(dir_fd, prev, prev_sha256)? else {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "cannot expose root.{next_version}.txt before root v{} has an active checkpoint ({prev_marker}); complete v{} publication or repair first",
                prev.version, prev.version
            ),
        ));
    };
    if has_older_marker {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "cannot expose root.{next_version}.txt while predecessor root v{} still has uncleaned active checkpoints; complete v{} publication or repair first",
                prev.version, prev.version
            ),
        ));
    }
    let Some(tb) = live_targets.as_deref() else {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "cannot expose root.{next_version}.txt while origin is missing {TARGETS_FILE} for root v{}",
                prev.version
            ),
        ));
    };
    if !crate::trust_publish::verify_targets_against_root(tb, prev) {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "cannot expose root.{next_version}.txt while {TARGETS_FILE} is not migrated to root v{}; complete v{} publication or repair first",
                prev.version, prev.version
            ),
        ));
    }
    let (_, live_t) = parse_targets(tb).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("existing origin {TARGETS_FILE} invalid: {e}"),
        )
    })?;
    if live_t.sequence != prev_cp.targets_seq
        || exact_trust::sha256_bytes(tb) != prev_cp.targets_sha256
    {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "cannot expose root.{next_version}.txt while {TARGETS_FILE} disagrees with active checkpoint for root v{}; complete v{} publication or repair first",
                prev.version, prev.version
            ),
        ));
    }
    match prev.freshness {
        exact_trust::FreshnessPolicy::Automated { .. } => {
            let Some(tsb) = live_ts.as_deref() else {
                return Err(refuse(
                    "toolchain.trust-refused",
                    format!(
                        "cannot expose root.{next_version}.txt while Automated origin is missing {TIMESTAMP_FILE} for root v{}; complete v{} publication or repair first",
                        prev.version, prev.version
                    ),
                ));
            };
            let Some(ts_meta) = crate::trust_publish::verify_timestamp_against_roots(
                tsb,
                std::slice::from_ref(prev),
            ) else {
                return Err(refuse(
                    "toolchain.trust-refused",
                    format!(
                        "cannot expose root.{next_version}.txt while {TIMESTAMP_FILE} is not migrated to root v{}; complete v{} publication or repair first",
                        prev.version, prev.version
                    ),
                ));
            };
            let ts_hash = exact_trust::sha256_bytes(tsb);
            enforce_timestamp_within_checkpoint(&ts_meta, ts_hash, &prev_cp, TIMESTAMP_FILE)?;
            let bound = crate::trust_publish::targets_binds_timestamp(prev, tb, &ts_meta)
                || (ts_meta.timestamp_seq < prev_cp.timestamp_seq_floor
                    && find_bound_targets_snapshot(dir_fd, prev, &prev_cp, &ts_meta)?.is_some());
            if !bound {
                return Err(refuse(
                    "toolchain.trust-refused",
                    format!(
                        "cannot expose root.{next_version}.txt while {TIMESTAMP_FILE} does not bind live {TARGETS_FILE} or a verified predecessor snapshot for root v{}; complete v{} publication or repair first",
                        prev.version, prev.version
                    ),
                ));
            }
        }
        exact_trust::FreshnessPolicy::SignedHead { .. } => {
            if live_ts.is_some() {
                return Err(refuse(
                    "toolchain.trust-refused",
                    format!(
                        "cannot expose root.{next_version}.txt while SignedHead origin has unexpected {TIMESTAMP_FILE} for root v{}; complete v{} publication or repair first",
                        prev.version, prev.version
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn find_bound_targets_snapshot(
    trust_fd: &File,
    root: &exact_trust::RootMetadata,
    cp: &OriginCheckpoint,
    ts: &exact_trust::TimestampMetadata,
) -> Result<Option<Vec<u8>>> {
    for snap in [
        read_verified_ts_targets(trust_fd, root.version, root)?,
        read_verified_prev_targets(trust_fd, root.version, root)?,
    ]
    .into_iter()
    .flatten()
    {
        if let Ok((_, snap_t)) = parse_targets(&snap) {
            if snap_t.sequence <= cp.targets_seq
                && snap_t.issued_at <= cp.time_floor
                && crate::trust_publish::targets_binds_timestamp(root, &snap, ts)
            {
                return Ok(Some(snap));
            }
        }
    }
    Ok(None)
}

fn enforce_timestamp_within_checkpoint(
    ts: &exact_trust::TimestampMetadata,
    ts_hash: [u8; 32],
    cp: &OriginCheckpoint,
    label: &str,
) -> Result<()> {
    let refused = |msg| Err(refuse("toolchain.trust-refused", msg));
    if ts.issued_at > cp.time_floor {
        return refused(format!(
            "{label} issued_at {} exceeds targets-signed checkpoint time floor {}",
            ts.issued_at, cp.time_floor
        ));
    }
    if ts.timestamp_seq > cp.timestamp_seq_floor {
        return refused(format!(
            "{label} seq {} exceeds targets-signed checkpoint floor {}",
            ts.timestamp_seq, cp.timestamp_seq_floor
        ));
    }
    if ts.timestamp_seq == cp.timestamp_seq_floor && cp.timestamp_sha256 != Some(ts_hash) {
        return Err(refuse(
            "toolchain.immutable-conflict",
            format!(
                "{label} equivocates with targets-signed checkpoint at seq {}",
                ts.timestamp_seq
            ),
        ));
    }
    if ts.targets_sequence > cp.targets_seq {
        return refused(format!(
            "{label} targets_sequence {} exceeds targets-signed checkpoint floor {}",
            ts.targets_sequence, cp.targets_seq
        ));
    }
    if ts.targets_sequence == cp.targets_seq && ts.targets_sha256 != cp.targets_sha256 {
        return Err(refuse(
            "toolchain.immutable-conflict",
            format!("{label} targets_sha256 equivocates with targets-signed checkpoint at targets seq {}", ts.targets_sequence),
        ));
    }
    Ok(())
}

/// Validates any retained `.trust-exposed-ts-*` markers strictly against the
/// targets-signed floor without ever letting an online timestamp key advance
/// `timestamp_seq`, `targets_sequence`, or `time_floor` past the checkpoint.
pub(super) fn validate_staged_timestamps_within_floor(
    trust_fd: &File,
    active_root: &exact_trust::RootMetadata,
    floor_targets: Option<(u64, [u8; 32])>,
    floor_ts: Option<(u64, Option<[u8; 32]>)>,
    floor_time: u64,
) -> Result<Vec<(exact_trust::TimestampMetadata, Vec<u8>)>> {
    let staged = scan_staged_timestamps(trust_fd, active_root)?;
    let refused = |msg: String| Err(refuse("toolchain.trust-refused", msg));
    for (staged_ts, staged_bytes) in &staged {
        let (Some((cp_targets_seq, cp_targets_hash)), Some((cp_seq, cp_hash))) =
            (floor_targets, floor_ts)
        else {
            return refused(
                "unexpected exposed timestamp marker without targets-signed checkpoint".into(),
            );
        };
        let hash = exact_trust::sha256_bytes(staged_bytes);
        if staged_ts.timestamp_seq == cp_seq && cp_hash != Some(hash) {
            return Err(refuse(
                "toolchain.immutable-conflict",
                format!(
                    "exposed timestamp marker equivocates with checkpoint at seq {}",
                    staged_ts.timestamp_seq
                ),
            ));
        }
        if staged_ts.targets_sequence == cp_targets_seq
            && staged_ts.targets_sha256 != cp_targets_hash
        {
            return Err(refuse("toolchain.immutable-conflict", format!("exposed timestamp marker targets_sha256 equivocates with checkpoint at targets seq {}", staged_ts.targets_sequence)));
        }
        if staged_ts.issued_at > floor_time {
            return refused(format!(
                "exposed timestamp marker issued_at {} exceeds checkpoint time floor {floor_time}",
                staged_ts.issued_at
            ));
        }
        if staged_ts.timestamp_seq > cp_seq {
            return refused(format!(
                "exposed timestamp marker seq {} exceeds checkpoint floor {cp_seq}",
                staged_ts.timestamp_seq
            ));
        }
        if staged_ts.targets_sequence > cp_targets_seq {
            return refused(format!("exposed timestamp marker targets_sequence {} exceeds checkpoint floor {cp_targets_seq}", staged_ts.targets_sequence));
        }
    }
    Ok(staged)
}

pub(super) fn enforce_fresh_v1_signer_floor(
    active_root: &exact_trust::RootMetadata,
    active_root_sha256: [u8; 32],
    signer_floor: Option<&OriginCheckpoint>,
    allow_behind_signer: bool,
) -> Result<AuthenticatedOriginFloor> {
    let mut targets_floor = None;
    let mut timestamp_floor = None;
    let mut time_floor = 0u64;
    enforce_signer_floor(
        active_root,
        signer_floor
            .and_then(|sf| (active_root.version == sf.root_version).then_some(active_root_sha256)),
        false,
        &mut targets_floor,
        &mut timestamp_floor,
        &mut time_floor,
        signer_floor,
        allow_behind_signer,
    )?;
    Ok(AuthenticatedOriginFloor {
        migrated: false,
        targets_floor,
        timestamp_floor,
        time_floor,
        ts_targets_snapshot: None,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn load_authenticated_origin_floor(
    trust_fd: &File,
    chain: &ValidatedOriginChain,
    live_targets: Option<&[u8]>,
    live_ts_bytes: Option<&[u8]>,
    signer_floor: Option<&OriginCheckpoint>,
    allow_behind_signer: bool,
) -> Result<AuthenticatedOriginFloor> {
    let chain_root_at_sf = signer_floor.and_then(|sf| chain.root_digest(sf.root_version));
    if let Some(sf) = signer_floor {
        check_signer_root_header(&chain.active_root, chain_root_at_sf, sf)?;
    }
    let active_cp = read_active_checkpoint(trust_fd, &chain.active_root, chain.active_root_sha256)?;
    let prev_cp = match (&chain.prev_root, chain.prev_root_sha256) {
        (Some(prev), Some(prev_sha)) => read_active_checkpoint(trust_fd, prev, prev_sha)?,
        _ => None,
    };
    let migrated = active_cp.is_some() && prev_cp.is_none();
    let active_is_automated = matches!(
        chain.active_root.freshness,
        exact_trust::FreshnessPolicy::Automated { .. }
    );
    let mut targets_floor = None;
    let mut timestamp_floor = None;
    // Include authenticated, already-persisted root issuance timestamps so a
    // backward wall-clock jump after exposing a successor root recovers its
    // exposure time before verifying that root.
    let mut time_floor = if chain.root_exists {
        chain.active_root.issued_at
    } else {
        0u64
    };
    if let Some(prev) = &chain.prev_root {
        time_floor = time_floor.max(prev.issued_at);
    }

    if migrated {
        let cp = active_cp.expect("migrated implies active_cp");
        merge_targets_floor(&mut targets_floor, cp.targets_seq, cp.targets_sha256)?;
        merge_timestamp_floor(
            &mut timestamp_floor,
            cp.timestamp_seq_floor,
            cp.timestamp_sha256,
        )?;
        time_floor = time_floor.max(cp.time_floor);

        if chain.root_exists && live_targets.is_none() {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("migrated origin is missing {TARGETS_FILE}"),
            ));
        }
        if let Some(tb) = live_targets {
            if !crate::trust_publish::verify_targets_against_root(tb, &chain.active_root) {
                return Err(refuse(
                    "toolchain.trust-refused",
                    format!("existing origin {TARGETS_FILE} failed verification under active root"),
                ));
            }
            let (_, live_t) = parse_targets(tb).map_err(|e| {
                refuse(
                    "toolchain.trust-refused",
                    format!("existing origin {TARGETS_FILE} invalid: {e}"),
                )
            })?;
            let live_t_hash = exact_trust::sha256_bytes(tb);
            if live_t.sequence < cp.targets_seq {
                // Allow pre-swap targets ONLY when an interrupted same-root install
                // retained `.trust-prev-targets.<v>.txt` matching `live_targets`
                // byte-for-byte; `targets_floor` remains pinned to `cp`.
                let active_prev_snap = read_verified_prev_targets(
                    trust_fd,
                    chain.active_root.version,
                    &chain.active_root,
                )?;
                let interrupted_pre_swap =
                    active_prev_snap.as_deref() == Some(tb) && live_t.issued_at <= cp.time_floor;
                if !interrupted_pre_swap {
                    return Err(refuse(
                        "toolchain.trust-refused",
                        format!(
                            "origin {TARGETS_FILE} sequence {} rolled back below active checkpoint {}",
                            live_t.sequence, cp.targets_seq
                        ),
                    ));
                }
            } else if live_t.sequence == cp.targets_seq && live_t_hash != cp.targets_sha256 {
                return Err(refuse(
                    "toolchain.immutable-conflict",
                    format!(
                        "origin {TARGETS_FILE} equivocates with active checkpoint at seq {}",
                        live_t.sequence
                    ),
                ));
            } else {
                merge_targets_floor(&mut targets_floor, live_t.sequence, live_t_hash)?;
                time_floor = time_floor.max(live_t.issued_at);
            }
        }

        let mut retained_ts_snap = None;
        if active_is_automated {
            if chain.root_exists && live_ts_bytes.is_none() {
                return Err(refuse(
                    "toolchain.trust-refused",
                    format!("migrated automated origin is missing {TIMESTAMP_FILE}"),
                ));
            }
            if let Some(ts_bytes) = live_ts_bytes {
                let (live_ts, _) = crate::trust_publish::verify_live_timestamp(
                    &chain.active_root,
                    None,
                    true,
                    live_targets,
                    None,
                    None,
                    ts_bytes,
                )?;
                let live_ts_hash = exact_trust::sha256_bytes(ts_bytes);
                // Online timestamp keys must never advance `time_floor` or
                // `timestamp_seq_floor` past the targets-signed checkpoint.
                enforce_timestamp_within_checkpoint(&live_ts, live_ts_hash, &cp, TIMESTAMP_FILE)?;
                // Only preserve `.trust-ts-targets.<v>.txt` when `live_ts` is NOT yet
                // bound to `live_targets` (an interrupted target-changing swap); refuse
                // any live `timestamp.txt` that binds neither `live_targets` nor a
                // verified snapshot within `cp`.
                let ts_binds_live = live_targets.is_some_and(|tb| {
                    crate::trust_publish::targets_binds_timestamp(&chain.active_root, tb, &live_ts)
                });
                if !ts_binds_live {
                    let bound_snap = if live_ts.timestamp_seq < cp.timestamp_seq_floor {
                        find_bound_targets_snapshot(trust_fd, &chain.active_root, &cp, &live_ts)?
                    } else {
                        None
                    };
                    let Some(snap) = bound_snap else {
                        return Err(refuse(
                            "toolchain.trust-refused",
                            format!(
                                "existing origin {TIMESTAMP_FILE} does not bind live {TARGETS_FILE} or a verified snapshot"
                            ),
                        ));
                    };
                    retained_ts_snap = Some(snap);
                }
            }
        } else if live_ts_bytes.is_some() {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("migrated signed-head origin has unexpected {TIMESTAMP_FILE}"),
            ));
        }
        enforce_signer_floor(
            &chain.active_root,
            chain_root_at_sf,
            true,
            &mut targets_floor,
            &mut timestamp_floor,
            &mut time_floor,
            signer_floor,
            allow_behind_signer,
        )?;
        return Ok(AuthenticatedOriginFloor {
            migrated: true,
            targets_floor,
            timestamp_floor,
            time_floor,
            ts_targets_snapshot: retained_ts_snap,
        });
    }

    // Fresh unmigrated v1 (`active_cp.is_none()`).
    // Allow leftover `.trust-stage-*` files from an interrupted first `install()`
    // when an authoritative signer floor is present (so bridged repair/publish
    // recovers without manual deletion), while always refusing committed roots,
    // checkpoints, snapshots, restore witnesses, or unauthenticated stages.
    if chain.active_root.version == 1 {
        if chain.root_exists
            || live_targets.is_some()
            || live_ts_bytes.is_some()
            || trust_dir_has_artifacts_inner(trust_fd, signer_floor.is_none())?
        {
            return Err(refuse(
                "toolchain.trust-refused",
                format!(
                    "origin v1 has existing trust artifacts without {}",
                    active_marker_name(1)
                ),
            ));
        }
        enforce_signer_floor(
            &chain.active_root,
            chain_root_at_sf,
            false,
            &mut targets_floor,
            &mut timestamp_floor,
            &mut time_floor,
            signer_floor,
            allow_behind_signer,
        )?;
        return Ok(AuthenticatedOriginFloor {
            migrated: false,
            targets_floor,
            timestamp_floor,
            time_floor,
            ts_targets_snapshot: None,
        });
    }

    // Unmigrated or mid-migration `v > 1`: MUST carry `.trust-active.<v-1>.txt`
    // signed by `prev_root.targets`.
    let prev = chain.prev_root.as_ref().ok_or_else(|| {
        refuse(
            "toolchain.trust-refused",
            format!(
                "origin root v{} missing predecessor root",
                chain.active_root.version
            ),
        )
    })?;
    let Some(prev_cp) = prev_cp else {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "origin missing active checkpoint ({} or {})",
                active_marker_name(chain.active_root.version),
                active_marker_name(prev.version)
            ),
        ));
    };
    merge_targets_floor(
        &mut targets_floor,
        prev_cp.targets_seq,
        prev_cp.targets_sha256,
    )?;
    merge_timestamp_floor(
        &mut timestamp_floor,
        prev_cp.timestamp_seq_floor,
        prev_cp.timestamp_sha256,
    )?;
    time_floor = time_floor.max(prev_cp.time_floor);

    if let Some(cp) = &active_cp {
        if cp.targets_seq < prev_cp.targets_seq
            || (cp.targets_seq == prev_cp.targets_seq
                && cp.targets_sha256 != prev_cp.targets_sha256)
            || cp.timestamp_seq_floor < prev_cp.timestamp_seq_floor
            || cp.time_floor < prev_cp.time_floor
        {
            return Err(refuse(
                "toolchain.trust-refused",
                "in-progress active checkpoint regresses or equivocates against previous checkpoint",
            ));
        }
        merge_targets_floor(&mut targets_floor, cp.targets_seq, cp.targets_sha256)?;
        merge_timestamp_floor(
            &mut timestamp_floor,
            cp.timestamp_seq_floor,
            cp.timestamp_sha256,
        )?;
        time_floor = time_floor.max(cp.time_floor);
    }

    // Live `targets.txt` MUST exist before resolving predecessor snapshots so we
    // can distinguish genuine interrupted predecessor swaps from stale
    // pre-cleanup `<v-1>` snapshots.
    let Some(tb) = live_targets else {
        return Err(refuse(
            "toolchain.trust-refused",
            format!("origin is missing {TARGETS_FILE}"),
        ));
    };
    let (_, live_t) = parse_targets(tb).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("existing origin {TARGETS_FILE} invalid: {e}"),
        )
    })?;
    let live_t_hash = exact_trust::sha256_bytes(tb);

    // Load version-`v` snapshots unconditionally (failing closed if corrupt or
    // unauthenticated): both `.trust-prev-targets.<v>.txt` and
    // `.trust-ts-targets.<v>.txt` may legitimately carry either `prev`-signed
    // targets (initial rotation) or `active_root`-signed targets (retry after a
    // partial cleanup or second interruption).
    let active_prev_snap = read_verified_named_targets_any(
        trust_fd,
        &prev_targets_name(chain.active_root.version),
        &[&chain.active_root, prev],
    )?;
    let active_ts_snap = read_verified_named_targets_any(
        trust_fd,
        &ts_targets_name(chain.active_root.version),
        &[&chain.active_root, prev],
    )?;

    // Only consult `<v-1>` snapshots when `live_targets` does not already
    // satisfy the corresponding role (ignoring stale pre-cleanup `<v-1>` debris
    // left after a completed `<v-1>` swap or an interrupted timestamp-only repair).
    let live_targets_binds_ts = live_ts_bytes.is_some_and(|tsb| {
        exact_trust::parse_timestamp(tsb).is_ok_and(|(_, ts)| {
            crate::trust_publish::targets_binds_timestamp(&chain.active_root, tb, &ts)
                || crate::trust_publish::targets_binds_timestamp(prev, tb, &ts)
        })
    });
    let prev_snapshot = match active_prev_snap {
        Some(bytes) => Some(bytes),
        None if live_t.sequence < prev_cp.targets_seq
            || (live_ts_bytes.is_some() && !live_targets_binds_ts) =>
        {
            read_verified_prev_targets(trust_fd, prev.version, prev)?
        }
        None => None,
    };
    let ts_snapshot = match active_ts_snap {
        Some(bytes) => Some(bytes),
        None if live_ts_bytes.is_some() && !live_targets_binds_ts => {
            read_verified_ts_targets(trust_fd, prev.version, prev)?
        }
        None => None,
    };
    let ts_binding_snap = ts_snapshot.as_deref().or_else(|| {
        prev_snapshot
            .as_deref()
            .filter(|b| crate::trust_publish::verify_targets_against_root(b, prev))
    });

    // Live `targets.txt` MUST be authenticated under either `active_root`
    // (validly advancing or matching checkpoint floors) or `prev` (strictly
    // pinned to `prev_cp` or the pre-swap snapshot so a revoked predecessor key
    // can never advance `targets_floor` or `time_floor`).
    if crate::trust_publish::verify_targets_against_root(tb, &chain.active_root) {
        if live_t.sequence < prev_cp.targets_seq {
            let interrupted_prev = crate::trust_publish::verify_targets_against_root(tb, prev)
                && prev_snapshot.as_deref() == Some(tb)
                && live_t.issued_at <= prev_cp.time_floor;
            if !interrupted_prev {
                return Err(refuse(
                    "toolchain.trust-refused",
                    format!(
                        "origin {TARGETS_FILE} sequence {} rolled back below previous checkpoint {}",
                        live_t.sequence, prev_cp.targets_seq
                    ),
                ));
            }
        } else if live_t.sequence == prev_cp.targets_seq && live_t_hash != prev_cp.targets_sha256 {
            return Err(refuse(
                "toolchain.immutable-conflict",
                format!(
                    "origin {TARGETS_FILE} equivocates with previous checkpoint at seq {}",
                    live_t.sequence
                ),
            ));
        }
        if let Some(cp) = &active_cp {
            if live_t.sequence < cp.targets_seq {
                let interrupted_swap = (live_t.sequence == prev_cp.targets_seq
                    && live_t_hash == prev_cp.targets_sha256)
                    || (prev_snapshot.as_deref() == Some(tb) && live_t.issued_at <= cp.time_floor);
                if !interrupted_swap {
                    return Err(refuse(
                        "toolchain.trust-refused",
                        format!(
                            "origin {TARGETS_FILE} sequence {} rolled back below active checkpoint {}",
                            live_t.sequence, cp.targets_seq
                        ),
                    ));
                }
            } else if live_t.sequence == cp.targets_seq && live_t_hash != cp.targets_sha256 {
                return Err(refuse(
                    "toolchain.immutable-conflict",
                    format!(
                        "origin {TARGETS_FILE} equivocates with active checkpoint at seq {}",
                        live_t.sequence
                    ),
                ));
            }
        }
        if live_t.sequence >= prev_cp.targets_seq {
            merge_targets_floor(&mut targets_floor, live_t.sequence, live_t_hash)?;
            time_floor = time_floor.max(live_t.issued_at);
        }
    } else if crate::trust_publish::verify_targets_against_root(tb, prev) {
        let matches_prev_cp =
            live_t.sequence == prev_cp.targets_seq && live_t_hash == prev_cp.targets_sha256;
        let matches_prev_snap = live_t.sequence < prev_cp.targets_seq
            && live_t.issued_at <= prev_cp.time_floor
            && prev_snapshot.as_deref() == Some(tb);
        if !matches_prev_cp && !matches_prev_snap {
            return Err(refuse(
                "toolchain.trust-refused",
                format!(
                    "existing origin {TARGETS_FILE} under predecessor root disagrees with previous active checkpoint"
                ),
            ));
        }
    } else {
        return Err(refuse(
            "toolchain.trust-refused",
            format!("existing origin {TARGETS_FILE} failed signature verification"),
        ));
    }

    let mut retained_ts_snap = None;
    if let Some(ts_bytes) = live_ts_bytes {
        let (live_ts, signed_by_active) = crate::trust_publish::verify_live_timestamp(
            &chain.active_root,
            Some(prev),
            false,
            live_targets,
            ts_binding_snap,
            Some(&prev_cp),
            ts_bytes,
        )?;
        let live_ts_hash = exact_trust::sha256_bytes(ts_bytes);
        let bound_cp = if signed_by_active {
            active_cp.as_ref().unwrap_or(&prev_cp)
        } else {
            &prev_cp
        };
        // Pin live `timestamp.txt` (whether signed by active or predecessor
        // keys) to its targets-signed checkpoint (`issued_at`, `timestamp_seq`,
        // `targets_sequence`, `targets_sha256`) so neither active nor revoked
        // timestamp keys can poison any monotonic floor.
        enforce_timestamp_within_checkpoint(&live_ts, live_ts_hash, bound_cp, TIMESTAMP_FILE)?;
        if signed_by_active {
            if !live_targets_binds_ts {
                let snap_binds = ts_binding_snap.is_some_and(|snap| {
                    parse_targets(snap).is_ok_and(|(_, st)| {
                        st.sequence <= bound_cp.targets_seq
                            && st.issued_at <= bound_cp.time_floor
                            && (crate::trust_publish::targets_binds_timestamp(
                                &chain.active_root,
                                snap,
                                &live_ts,
                            ) || crate::trust_publish::targets_binds_timestamp(
                                prev, snap, &live_ts,
                            ))
                    })
                });
                let allowed_pre_swap = live_ts.timestamp_seq < bound_cp.timestamp_seq_floor
                    || prev_cp.timestamp_sha256 == Some(live_ts_hash);
                if !(snap_binds && allowed_pre_swap) {
                    return Err(refuse(
                        "toolchain.trust-refused",
                        format!(
                            "existing origin {TIMESTAMP_FILE} does not bind live {TARGETS_FILE} or a verified snapshot"
                        ),
                    ));
                }
            }
        }
        // Only carry forward `ts_binding_snap` when `live_targets` does not
        // already bind `live_ts`; otherwise let the next prepare seed
        // `.trust-ts-targets.<v>.txt` freshly from `live_targets`.
        if !live_targets_binds_ts {
            retained_ts_snap = ts_binding_snap.map(|b| b.to_vec());
        }
    }

    enforce_signer_floor(
        &chain.active_root,
        chain_root_at_sf,
        false,
        &mut targets_floor,
        &mut timestamp_floor,
        &mut time_floor,
        signer_floor,
        allow_behind_signer,
    )?;

    Ok(AuthenticatedOriginFloor {
        migrated: false,
        targets_floor,
        timestamp_floor,
        time_floor,
        ts_targets_snapshot: retained_ts_snap,
    })
}

/// Reports whether `trust_fd` holds any trust metadata, checkpoint, snapshot,
/// witness, or stage artifact so plain publish/repair never treats a partially
/// populated or checkpoint-only trust directory as a legacy origin.
pub(super) fn trust_dir_has_artifacts(trust_fd: &File) -> Result<bool> {
    trust_dir_has_artifacts_inner(trust_fd, true)
}

fn trust_dir_has_artifacts_inner(trust_fd: &File, include_stages: bool) -> Result<bool> {
    let dir_fd = openat(
        trust_fd,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io)?;
    let mut dir = Dir::read_from(File::from(dir_fd)).map_err(io)?;
    let mut entries = 0usize;
    while let Some(entry) = dir.next() {
        entries += 1;
        if entries > MAX_TRUST_DIR_ENTRIES {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("origin trust directory exceeds entry cap ({MAX_TRUST_DIR_ENTRIES})"),
            ));
        }
        let entry = entry.map_err(io)?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        let is_root = name
            .strip_prefix("root.")
            .and_then(|rest| rest.strip_suffix(".txt"))
            .is_some_and(|mid| mid.parse::<u64>().ok().is_some_and(|v| v >= 1));
        if is_root
            || name == TARGETS_FILE
            || name == TIMESTAMP_FILE
            || name.starts_with(ACTIVE_MARKER_PREFIX)
            || name.starts_with(PREV_TARGETS_PREFIX)
            || name.starts_with(TS_TARGETS_PREFIX)
            || name.starts_with(EXPOSED_TS_PREFIX)
            || (include_stages && name.starts_with(".trust-stage-"))
            || name.starts_with(".trust-restore-")
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Computes an authenticated monotonic time floor for `dir_fd` during root
/// rotation or idempotent root sync so a backward wall-clock jump past
/// `CLOCK_SKEW_SECS` cannot block rotating or re-syncing already-exposed roots,
/// while unauthenticated future-dated candidates still fail closed.
pub(super) fn authenticated_root_dir_time_floor(
    dir_fd: &File,
    root_version: u64,
    prev_root_bytes: Option<&[u8]>,
    now: u64,
) -> Result<u64> {
    let mut floor = now;
    if let Some(prev_bytes) = prev_root_bytes {
        if let Ok(prev_meta) = crate::trust_publish::verify_prior_root_self_signed(prev_bytes) {
            if let Some(prev_v) = root_version.checked_sub(1) {
                let prev_name = format!("root.{prev_v}.txt");
                if let Some(on_disk_prev) = read_confined_optional(
                    dir_fd,
                    Path::new(&prev_name),
                    ROOT_LIMIT as u64,
                    "toolchain.trust-refused",
                )? {
                    if on_disk_prev == prev_bytes {
                        floor = floor.max(prev_meta.issued_at);
                    } else if let Ok(disk_meta) =
                        crate::trust_publish::verify_prior_root_self_signed(&on_disk_prev)
                    {
                        if disk_meta.version == prev_v {
                            floor = floor.max(disk_meta.issued_at);
                        }
                    }
                }
                if let Ok(Some(prev_cp)) = read_active_checkpoint(
                    dir_fd,
                    &prev_meta,
                    exact_trust::sha256_bytes(prev_bytes),
                ) {
                    floor = floor.max(prev_cp.time_floor);
                }
            }
        }
    }
    let root_name = format!("root.{root_version}.txt");
    if let Some(existing) = read_confined_optional(
        dir_fd,
        Path::new(&root_name),
        ROOT_LIMIT as u64,
        "toolchain.trust-refused",
    )? {
        if let Ok(existing_meta) = crate::trust_publish::verify_prior_root_self_signed(&existing) {
            if existing_meta.version == root_version {
                let chain_ok = match prev_root_bytes {
                    Some(prev_bytes) => crate::trust_publish::verify_root_successor(
                        prev_bytes,
                        &existing,
                        existing_meta.issued_at.max(floor),
                    )
                    .is_ok(),
                    None => true,
                };
                if chain_ok {
                    floor = floor.max(existing_meta.issued_at);
                }
            }
        }
    }
    Ok(floor)
}

/// Reports whether `<origin>/trust` holds any trust metadata, checkpoint,
/// snapshot, witness, or stage artifact, so plain non-bridged publication
/// refuses rather than splitting an established dual-published stream.
pub fn origin_has_trust_metadata(origin_fd: &File) -> Result<bool> {
    let trust_fd = match openat(
        origin_fd,
        TRUST_SUBDIR,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(false),
        Err(e) => {
            return Err(refuse(
                "toolchain.origin-invalid",
                format!("use a real directory for {TRUST_SUBDIR}: {e}"),
            ));
        }
    };
    trust_fd.lock().map_err(io)?;
    let versions = list_origin_root_versions(&trust_fd)?;
    let has_targets = check_replaceable_regular_at(&trust_fd, TARGETS_FILE)?;
    let has_timestamp = check_replaceable_regular_at(&trust_fd, TIMESTAMP_FILE)?;
    let has_artifacts = trust_dir_has_artifacts(&trust_fd)?;
    Ok(!versions.is_empty() || has_targets || has_timestamp || has_artifacts)
}

/// Ensures an origin with existing `trust/` metadata is not left stale,
/// partially rotated, or rolled back below `signer_floor` by a plain
/// `--repair-head` without `--trust-bridge`. Pure legacy origins (no `trust/`
/// metadata and no `signer_floor`) pass untouched.
pub fn require_origin_trust_matches_head_with_signer(
    origin_fd: &File,
    head: &crate::release::ReleaseHead,
    signer_floor: Option<&OriginCheckpoint>,
) -> Result<()> {
    let fix = "origin trust metadata is incomplete or behind the ledger head; run --repair-head ORIGIN PRIVATE_KEY_DER [PACK] --trust-bridge ROOT TARGETS_KEY TIMESTAMP_KEY";
    let trust_fd = match openat(
        origin_fd,
        TRUST_SUBDIR,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => {
            if signer_floor.is_some() {
                return Err(refuse("toolchain.trust-refused", fix));
            }
            return Ok(());
        }
        Err(e) => {
            return Err(refuse(
                "toolchain.origin-invalid",
                format!("use a real directory for {TRUST_SUBDIR}: {e}"),
            ));
        }
    };
    trust_fd.lock().map_err(io)?;
    let versions = list_origin_root_versions(&trust_fd)?;
    let targets = read_confined_optional(
        &trust_fd,
        Path::new(TARGETS_FILE),
        TARGETS_LIMIT as u64,
        "toolchain.trust-refused",
    )?;
    let timestamp = read_confined_optional(
        &trust_fd,
        Path::new(TIMESTAMP_FILE),
        TIMESTAMP_LIMIT as u64,
        "toolchain.trust-refused",
    )?;
    let has_artifacts = trust_dir_has_artifacts(&trust_fd)?;
    if versions.is_empty() && targets.is_none() && timestamp.is_none() && !has_artifacts {
        if signer_floor.is_some() {
            return Err(refuse("toolchain.trust-refused", fix));
        }
        return Ok(());
    }
    let Some(&max_v) = versions.last() else {
        return Err(refuse("toolchain.trust-refused", fix));
    };
    let root_name = format!("root.{max_v}.txt");
    let Some(root_bytes) = read_confined_optional(
        &trust_fd,
        Path::new(&root_name),
        ROOT_LIMIT as u64,
        "toolchain.trust-refused",
    )?
    else {
        return Err(refuse("toolchain.trust-refused", fix));
    };
    let chain = validate_origin_root_chain(&trust_fd, max_v, &root_bytes)
        .map_err(|_| refuse("toolchain.trust-refused", fix))?;
    let Some(targets_bytes) = targets else {
        return Err(refuse("toolchain.trust-refused", fix));
    };
    let (_, root_meta) =
        parse_root(&root_bytes).map_err(|_| refuse("toolchain.trust-refused", fix))?;
    let ts_for_policy = match root_meta.freshness {
        exact_trust::FreshnessPolicy::Automated { .. } => timestamp.as_deref(),
        exact_trust::FreshnessPolicy::SignedHead { .. } => {
            if timestamp.is_some() || !scan_staged_timestamps(&trust_fd, &root_meta)?.is_empty() {
                return Err(refuse("toolchain.trust-refused", fix));
            }
            None
        }
    };
    verify_bundle_against_root(&root_bytes, &targets_bytes, ts_for_policy)
        .map_err(|_| refuse("toolchain.trust-refused", fix))?;
    let (_, targets_meta) =
        parse_targets(&targets_bytes).map_err(|_| refuse("toolchain.trust-refused", fix))?;
    let Some(cp) = read_active_checkpoint(&trust_fd, &chain.active_root, chain.active_root_sha256)
        .map_err(|_| refuse("toolchain.trust-refused", fix))?
    else {
        return Err(refuse("toolchain.trust-refused", fix));
    };
    if let (Some(prev), Some(prev_sha)) = (&chain.prev_root, chain.prev_root_sha256) {
        if read_active_checkpoint(&trust_fd, prev, prev_sha)
            .map_err(|_| refuse("toolchain.trust-refused", fix))?
            .is_some()
        {
            return Err(refuse("toolchain.trust-refused", fix));
        }
    }
    if cp.targets_seq != targets_meta.sequence
        || cp.targets_sha256 != exact_trust::sha256_bytes(&targets_bytes)
        || ts_for_policy.map(exact_trust::sha256_bytes) != cp.timestamp_sha256
    {
        return Err(refuse("toolchain.trust-refused", fix));
    }
    if matches!(
        root_meta.freshness,
        exact_trust::FreshnessPolicy::Automated { .. }
    ) {
        validate_staged_timestamps_within_floor(
            &trust_fd,
            &root_meta,
            Some((cp.targets_seq, cp.targets_sha256)),
            Some((cp.timestamp_seq_floor, cp.timestamp_sha256)),
            cp.time_floor,
        )
        .map_err(|_| refuse("toolchain.trust-refused", fix))?;
    }
    if let Some(sf) = signer_floor {
        let ts_conflict = cp.timestamp_seq_floor == sf.timestamp_seq_floor
            && sf.timestamp_sha256.is_some()
            && cp.timestamp_sha256.is_some()
            && cp.timestamp_sha256 != sf.timestamp_sha256;
        if cp.domain != sf.domain
            || cp.channel != sf.channel
            || cp.root_version < sf.root_version
            || chain.root_digest(sf.root_version) != Some(sf.root_sha256)
            || cp.targets_seq < sf.targets_seq
            || (cp.targets_seq == sf.targets_seq && cp.targets_sha256 != sf.targets_sha256)
            || cp.timestamp_seq_floor < sf.timestamp_seq_floor
            || ts_conflict
            || cp.time_floor < sf.time_floor
        {
            return Err(refuse("toolchain.trust-refused", fix));
        }
    }
    crate::trust_bridge::verify_head_against_targets(head, &targets_meta)
        .map_err(|_| refuse("toolchain.trust-refused", fix))?;
    Ok(())
}

/// Ensures an origin with existing `trust/` metadata is not left stale or
/// partially rotated by a plain `--repair-head` without `--trust-bridge`.
pub fn require_origin_trust_matches_head(
    origin_fd: &File,
    head: &crate::release::ReleaseHead,
) -> Result<()> {
    require_origin_trust_matches_head_with_signer(origin_fd, head, None)
}
