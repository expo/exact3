//! Confined origin directory staging, root-chain validation, and transactional
//! installation for `exact-trust-v1` release metadata (LLP 1193 D1/S2).
use crate::local::{directory, read_confined_optional};
use crate::release::{signature_hex, sync_after_replace};
use crate::trust_publish::{
    check_metadata_monotonicity, verify_bundle_against_root_with_options, TARGETS_FILE,
    TIMESTAMP_FILE, TRUST_SUBDIR,
};
use crate::{io, refuse, Refusal, Result};
use exact_trust::{
    parse_root, verify_root_chain, verify_root_self_signature, RingEd25519Verifier, TrustState,
    VerifierPolicy, ROOT_LIMIT, TARGETS_LIMIT, TIMESTAMP_LIMIT,
};
use ring::rand::{SecureRandom, SystemRandom};
use rustix::{
    fs::{
        fstat, linkat, mkdirat, openat, renameat, statat, unlinkat, AtFlags, Dir, FileType, Mode,
        OFlags,
    },
    io::Errno,
};
use std::{fs::File, io::Write, path::Path};

pub(super) fn create_stage_file(dir_fd: &File, bytes: &[u8]) -> Result<String> {
    let mut id = [0u8; 16];
    SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| io("cannot name trust metadata stage"))?;
    let temp_name = format!(".trust-stage-{}", signature_hex(&id));
    let mut file = File::from(
        openat(
            dir_fd,
            temp_name.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_bits_truncate(0o644),
        )
        .map_err(io)?,
    );
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = unlinkat(dir_fd, temp_name.as_str(), AtFlags::empty());
        return Err(io(err));
    }
    Ok(temp_name)
}

fn sync_existing_file_and_dir(dir_fd: &File, name: &str) -> Result<()> {
    let fd = openat(
        dir_fd,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map_err(io)?;
    let st = fstat(&fd).map_err(io)?;
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
        return Err(refuse(
            "toolchain.origin-invalid",
            format!("trust file {name} must be a regular file"),
        ));
    }
    let file = File::from(fd);
    file.sync_all().map_err(io)?;
    sync_after_replace(dir_fd, name)
}

fn install_immutable_stage(
    dir_fd: &File,
    temp_name: &str,
    root_version: u64,
    root_bytes: &[u8],
    exposed: &mut bool,
) -> Result<()> {
    let root_name = format!("root.{root_version}.txt");
    match linkat(
        dir_fd,
        temp_name,
        dir_fd,
        root_name.as_str(),
        AtFlags::empty(),
    ) {
        Ok(()) => {
            // Once linked, concurrent clients may fetch and permanently pin this root version.
            // Sync the new directory entry BEFORE unlinking the stage name so a crash can
            // never persist the unlink while dropping the only permanent link to the inode.
            *exposed = true;
            sync_after_replace(dir_fd, &root_name)?;
            match unlinkat(dir_fd, temp_name, AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(e) => return Err(io(e)),
            }
            sync_after_replace(dir_fd, &root_name)
        }
        Err(Errno::EXIST) => {
            if !check_immutable_root_at(dir_fd, root_version, root_bytes)? {
                let _ = unlinkat(dir_fd, temp_name, AtFlags::empty());
                return Err(refuse(
                    "toolchain.immutable-conflict",
                    format!("{root_name} raced with another writer"),
                ));
            }
            *exposed = true;
            match unlinkat(dir_fd, temp_name, AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(e) => return Err(io(e)),
            }
            sync_existing_file_and_dir(dir_fd, &root_name)
        }
        Err(e) => {
            let _ = unlinkat(dir_fd, temp_name, AtFlags::empty());
            Err(io(e))
        }
    }
}

struct StagedAt<'a> {
    dir_fd: &'a File,
    temp_name: String,
    active: bool,
}

impl<'a> StagedAt<'a> {
    fn create(dir_fd: &'a File, bytes: &[u8]) -> Result<Self> {
        let temp_name = create_stage_file(dir_fd, bytes)?;
        Ok(Self {
            dir_fd,
            temp_name,
            active: true,
        })
    }

    fn install_immutable(mut self, root_version: u64, root_bytes: &[u8]) -> Result<()> {
        self.active = false;
        let mut exposed = false;
        install_immutable_stage(
            self.dir_fd,
            &self.temp_name,
            root_version,
            root_bytes,
            &mut exposed,
        )
    }
}

impl Drop for StagedAt<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = unlinkat(self.dir_fd, self.temp_name.as_str(), AtFlags::empty());
        }
    }
}

/// Opens or creates `<parent>/trust` through the parent directory descriptor
/// with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`.
fn open_trust_subdir(origin_fd: &File) -> Result<File> {
    let name = Path::new(TRUST_SUBDIR);
    match mkdirat(origin_fd, name, Mode::from_bits_truncate(0o755)) {
        Ok(()) | Err(Errno::EXIST) => directory(origin_fd, name),
        Err(e) => Err(io(e)),
    }
}

/// Checks that `root.<version>.txt` beneath `dir_fd` is either absent or
/// byte-identical to `root_bytes`. Refuses overwriting an existing versioned
/// root with different bytes (`toolchain.immutable-conflict`).
fn check_immutable_root_at(dir_fd: &File, root_version: u64, root_bytes: &[u8]) -> Result<bool> {
    let root_name = format!("root.{root_version}.txt");
    match read_confined_optional(
        dir_fd,
        Path::new(&root_name),
        ROOT_LIMIT as u64,
        "toolchain.trust-refused",
    )? {
        Some(existing) if existing == root_bytes => Ok(true),
        Some(_) => Err(refuse(
            "toolchain.immutable-conflict",
            format!(
                "{root_name} already exists with different bytes; increment root version instead"
            ),
        )),
        None => Ok(false),
    }
}

/// Writes `root.<version>.txt` if absent, or idempotently syncs an already-linked
/// root for the same requested configuration across clock-second retries.
/// Refuses differing or unverified existing roots with `toolchain.immutable-conflict`.
pub fn write_or_sync_root_at(
    dir_fd: &File,
    root_version: u64,
    candidate_bytes: &[u8],
    prev_root_bytes: Option<&[u8]>,
    now: u64,
) -> Result<()> {
    write_or_sync_root_at_with_options(
        dir_fd,
        root_version,
        candidate_bytes,
        prev_root_bytes,
        now,
        false,
    )
}

/// Returns the authenticated monotonic time floor for `dir_fd` during root
/// rotation or sync, incorporating already-exposed authenticated roots and
/// active checkpoints so backward clock jumps never block rotation.
pub fn root_dir_time_floor_at(
    dir_fd: &File,
    root_version: u64,
    prev_root_bytes: Option<&[u8]>,
    now: u64,
) -> Result<u64> {
    authenticated_root_dir_time_floor(dir_fd, root_version, prev_root_bytes, now)
}

/// Variant of [`write_or_sync_root_at`] that enforces predecessor migration even
/// if all metadata files were wiped from a live origin (`require_migrated = true`).
pub fn write_or_sync_root_at_with_options(
    dir_fd: &File,
    root_version: u64,
    candidate_bytes: &[u8],
    prev_root_bytes: Option<&[u8]>,
    now: u64,
    require_migrated: bool,
) -> Result<()> {
    let effective_now =
        authenticated_root_dir_time_floor(dir_fd, root_version, prev_root_bytes, now)?;
    let candidate_meta = verify_root_self_signature(
        candidate_bytes,
        Some(effective_now),
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("candidate root invalid: {e}"),
        )
    })?;
    if candidate_meta.version != root_version {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "supplied root version {root_version} does not match root metadata version {}",
                candidate_meta.version
            ),
        ));
    }
    if root_version > MAX_ORIGIN_ROOT_HISTORY as u64 {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "origin trust root version {root_version} exceeds cap ({MAX_ORIGIN_ROOT_HISTORY})"
            ),
        ));
    }
    if let Some(prev_bytes) = prev_root_bytes {
        crate::trust_publish::verify_root_successor(prev_bytes, candidate_bytes, effective_now)
            .map_err(|detail| {
                refuse(
                    "toolchain.trust-refused",
                    format!(
                        "candidate root.{root_version}.txt failed chain verification: {detail}"
                    ),
                )
            })?;
    }
    let root_name = format!("root.{root_version}.txt");
    if let Some(existing) = read_confined_optional(
        dir_fd,
        Path::new(&root_name),
        ROOT_LIMIT as u64,
        "toolchain.trust-refused",
    )? {
        // Always validate the destination's full contiguous chain from root.1.txt
        // before accepting any idempotent retry (refuses lone root.N.txt or A1+B2).
        let chain = validate_origin_root_chain(dir_fd, root_version, &existing)?;
        let matches = existing == candidate_bytes || {
            let existing_meta = match prev_root_bytes {
                Some(prev_bytes) => crate::trust_publish::verify_root_successor(
                    prev_bytes,
                    &existing,
                    effective_now,
                ),
                None => verify_root_self_signature(
                    &existing,
                    Some(effective_now),
                    &RingEd25519Verifier,
                    VerifierPolicy::default(),
                )
                .map_err(|e| e.to_string()),
            }
            .map_err(|detail| {
                refuse(
                    "toolchain.immutable-conflict",
                    format!("{root_name} already exists and failed verification: {detail}"),
                )
            })?;
            crate::trust_publish::same_root_config(&existing_meta, &candidate_meta)
        };
        if !matches {
            return Err(refuse(
                "toolchain.immutable-conflict",
                format!(
                    "{root_name} already exists with different root configuration; increment root version instead"
                ),
            ));
        }
        // Enforce predecessor (or already-migrated active) migration invariants
        // on idempotent retries too so copying a staged `root.<n>.txt` into a
        // live Automated origin with missing/unbound `timestamp.txt` cannot
        // report a successful rotation.
        if read_active_checkpoint(dir_fd, &chain.active_root, chain.active_root_sha256)?.is_some() {
            ensure_predecessor_migrated_for_root_exposure(
                dir_fd,
                &chain.active_root,
                chain.active_root_sha256,
                root_version,
                require_migrated,
            )?;
        } else if let (Some(prev), Some(prev_sha)) =
            (chain.prev_root.as_ref(), chain.prev_root_sha256)
        {
            ensure_predecessor_migrated_for_root_exposure(
                dir_fd,
                prev,
                prev_sha,
                root_version,
                require_migrated,
            )?;
        }
        return sync_existing_file_and_dir(dir_fd, &root_name);
    }
    // Always require a contiguous chain starting at root.1.txt in the destination directory.
    let chain = validate_origin_root_chain(dir_fd, root_version, candidate_bytes)?;
    if let (Some(prev), Some(prev_sha)) = (chain.prev_root.as_ref(), chain.prev_root_sha256) {
        ensure_predecessor_migrated_for_root_exposure(
            dir_fd,
            prev,
            prev_sha,
            root_version,
            require_migrated,
        )?;
    }
    StagedAt::create(dir_fd, candidate_bytes)?.install_immutable(root_version, candidate_bytes)
}

pub(super) fn check_replaceable_regular_at(dir_fd: &File, name: &str) -> Result<bool> {
    match statat(dir_fd, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) if FileType::from_raw_mode(st.st_mode) == FileType::RegularFile => Ok(true),
        Ok(_) => Err(refuse(
            "toolchain.origin-invalid",
            format!("trust destination {name} must be a regular file or absent"),
        )),
        Err(Errno::NOENT) => Ok(false),
        Err(e) => Err(io(e)),
    }
}

pub(super) const MAX_ORIGIN_ROOT_HISTORY: usize = 4_096;
pub(super) const MAX_STAGE_SCAN: usize = 4_096;
pub(super) const MAX_TRUST_DIR_ENTRIES: usize = 8_192;
pub(super) const EXPOSED_TS_PREFIX: &str = ".trust-exposed-ts-";
pub(super) const ACTIVE_MARKER_PREFIX: &str = ".trust-active.";
pub(super) const PREV_TARGETS_PREFIX: &str = ".trust-prev-targets.";
pub(super) const TS_TARGETS_PREFIX: &str = ".trust-ts-targets.";

pub(super) fn active_marker_name(root_version: u64) -> String {
    format!("{ACTIVE_MARKER_PREFIX}{root_version}.txt")
}

pub(super) fn prev_targets_name(root_version: u64) -> String {
    format!("{PREV_TARGETS_PREFIX}{root_version}.txt")
}

pub(super) fn ts_targets_name(root_version: u64) -> String {
    format!("{TS_TARGETS_PREFIX}{root_version}.txt")
}

pub(super) fn list_origin_root_versions(trust_fd: &File) -> Result<Vec<u64>> {
    let dir_fd = openat(
        trust_fd,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io)?;
    let mut dir = Dir::read_from(File::from(dir_fd)).map_err(io)?;
    let mut versions = Vec::new();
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
        if let Some(mid) = name
            .strip_prefix("root.")
            .and_then(|rest| rest.strip_suffix(".txt"))
        {
            if let Ok(v) = mid.parse::<u64>() {
                if v >= 1 && format!("root.{v}.txt") == name {
                    if versions.len() >= MAX_ORIGIN_ROOT_HISTORY {
                        return Err(refuse(
                            "toolchain.trust-refused",
                            format!(
                                "origin trust root history exceeds cap ({MAX_ORIGIN_ROOT_HISTORY})"
                            ),
                        ));
                    }
                    versions.push(v);
                }
            }
        }
    }
    versions.sort_unstable();
    Ok(versions)
}

pub(super) struct ValidatedOriginChain {
    pub root_exists: bool,
    pub active_root: exact_trust::RootMetadata,
    pub active_root_sha256: [u8; 32],
    /// Immediate predecessor root (`v - 1`), used only while migrating `v - 1 -> v`.
    pub prev_root: Option<exact_trust::RootMetadata>,
    pub prev_root_sha256: Option<[u8; 32]>,
    /// Verified SHA-256 digests of every root in the chain `1..=active_root.version`.
    pub root_digests: Vec<[u8; 32]>,
}

impl ValidatedOriginChain {
    pub(super) fn root_digest(&self, version: u64) -> Option<[u8; 32]> {
        version
            .checked_sub(1)
            .and_then(|idx| self.root_digests.get(idx as usize))
            .copied()
    }
}

pub(super) fn validate_origin_root_chain(
    trust_fd: &File,
    root_version: u64,
    root_bytes: &[u8],
) -> Result<ValidatedOriginChain> {
    let (_, candidate_meta) = parse_root(root_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("candidate root invalid: {e}"),
        )
    })?;
    if candidate_meta.version != root_version {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "supplied root version {root_version} does not match root metadata version {}",
                candidate_meta.version
            ),
        ));
    }
    if root_version > MAX_ORIGIN_ROOT_HISTORY as u64 {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "origin trust root version {root_version} exceeds cap ({MAX_ORIGIN_ROOT_HISTORY})"
            ),
        ));
    }
    verify_root_self_signature(
        root_bytes,
        Some(candidate_meta.issued_at),
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("candidate root self-signature invalid: {e}"),
        )
    })?;

    let existing = list_origin_root_versions(trust_fd)?;
    if existing.is_empty() {
        if root_version != 1 {
            return Err(refuse(
                "toolchain.trust-refused",
                format!(
                    "fresh origin must publish root.1.txt first (refusing root.{root_version}.txt)"
                ),
            ));
        }
        let digest = exact_trust::sha256_bytes(root_bytes);
        return Ok(ValidatedOriginChain {
            root_exists: false,
            active_root: candidate_meta,
            active_root_sha256: digest,
            prev_root: None,
            prev_root_sha256: None,
            root_digests: vec![digest],
        });
    }

    let max_existing = *existing.last().expect("non-empty");
    if existing.first().copied() != Some(1) || existing.len() as u64 != max_existing {
        return Err(refuse(
            "toolchain.trust-refused",
            format!("origin trust chain is missing an intervening root file below v{max_existing}"),
        ));
    }
    if root_version < max_existing {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "refusing root downgrade: origin already holds root.{max_existing}.txt, cannot publish root.{root_version}.txt"
            ),
        ));
    }
    if root_version > max_existing + 1 {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "cannot publish root.{root_version}.txt without intervening root.{}.txt on origin",
                max_existing + 1
            ),
        ));
    }

    // Verify the complete existing origin root chain 1..=max_existing before accepting
    // either an unchanged root version or a new rotation.
    let read_root = |v: u64| -> Result<Vec<u8>> {
        let name = format!("root.{v}.txt");
        read_confined_optional(
            trust_fd,
            Path::new(&name),
            ROOT_LIMIT as u64,
            "toolchain.trust-refused",
        )?
        .ok_or_else(|| {
            refuse(
                "toolchain.trust-refused",
                format!("origin trust chain missing {name}"),
            )
        })
    };
    let root1_bytes = read_root(1)?;
    let (_, root1_meta) = parse_root(&root1_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("origin root.1.txt invalid: {e}"),
        )
    })?;
    verify_root_self_signature(
        &root1_bytes,
        Some(root1_meta.issued_at),
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("origin root.1.txt self-signature invalid: {e}"),
        )
    })?;
    let mut verified_roots = vec![(root1_meta.clone(), exact_trust::sha256_bytes(&root1_bytes))];
    let mut state = TrustState {
        domain: root1_meta.domain,
        channel: root1_meta.channel,
        root_version: root1_meta.version,
        root_bytes: root1_bytes,
        timestamp_seq_floor: 0,
        timestamp_sha256: None,
        timestamp_floor_keys: None,
        targets_seq_floor: 0,
        targets_sha256: [0u8; 32],
        time_floor: root1_meta.issued_at,
    };
    for v in 2..=max_existing {
        let step_bytes = read_root(v)?;
        let (_, step_meta) = parse_root(&step_bytes).map_err(|e| {
            refuse(
                "toolchain.trust-refused",
                format!("origin root.{v}.txt invalid: {e}"),
            )
        })?;
        let step_now = step_meta.issued_at.max(state.time_floor);
        let vr = verify_root_chain(
            &state,
            Some(step_now),
            &[step_bytes.as_slice()],
            &RingEd25519Verifier,
            VerifierPolicy::default(),
        )
        .map_err(|e| {
            refuse(
                "toolchain.trust-refused",
                format!("origin root chain invalid at v{v}: {}", e.error),
            )
        })?;
        verified_roots.push((vr.root, exact_trust::sha256_bytes(&step_bytes)));
        state = vr.next_state;
    }
    if root_version == max_existing {
        let exists = check_immutable_root_at(trust_fd, root_version, root_bytes)?;
        let root_digests: Vec<[u8; 32]> = verified_roots.iter().map(|(_, h)| *h).collect();
        let (active_root, active_root_sha256) = verified_roots.pop().expect("non-empty");
        let (prev_root, prev_root_sha256) = match verified_roots.pop() {
            Some((r, h)) => (Some(r), Some(h)),
            None => (None, None),
        };
        return Ok(ValidatedOriginChain {
            root_exists: exists,
            active_root,
            active_root_sha256,
            prev_root,
            prev_root_sha256,
            root_digests,
        });
    }
    let candidate_now = candidate_meta.issued_at.max(state.time_floor);
    let vr = verify_root_chain(
        &state,
        Some(candidate_now),
        &[root_bytes],
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!(
                "candidate root.{root_version}.txt does not chain from origin root.{max_existing}.txt: {}",
                e.error
            ),
        )
    })?;
    let active_root_sha256 = exact_trust::sha256_bytes(root_bytes);
    let mut root_digests: Vec<[u8; 32]> = verified_roots.iter().map(|(_, h)| *h).collect();
    root_digests.push(active_root_sha256);
    let (prev_root, prev_root_sha256) = match verified_roots.pop() {
        Some((r, h)) => (Some(r), Some(h)),
        None => (None, None),
    };
    Ok(ValidatedOriginChain {
        root_exists: false,
        active_root: vr.root,
        active_root_sha256,
        prev_root,
        prev_root_sha256,
        root_digests,
    })
}

#[path = "trust_publish_floor.rs"]
mod floor;
use floor::{
    authenticated_root_dir_time_floor, cleanup_stale_stage_files, enforce_fresh_v1_signer_floor,
    ensure_predecessor_migrated_for_root_exposure, load_authenticated_origin_floor,
    read_active_checkpoint, validate_staged_timestamps_within_floor, write_atomic_witness_with,
};
pub use floor::{
    origin_has_trust_metadata, require_origin_trust_matches_head,
    require_origin_trust_matches_head_with_signer,
};

/// Monotonic timestamp and time floors recovered from an origin's signed
/// checkpoint, live metadata, and active-root exposure markers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OriginFloorState {
    pub next_timestamp_seq: u64,
    pub prior_timestamp_seq_floor: u64,
    pub effective_now: u64,
}

/// Returns the authenticated monotonic timestamp and time floors for an origin
/// under the caller's locked `origin_fd` descriptor, enforcing an optional
/// signer-local durable floor.
pub fn origin_floor_state_with_signer(
    origin_fd: &File,
    active_root_bytes: &[u8],
    head_sequence: u64,
    now: u64,
    signer_floor: Option<&crate::trust_publish::OriginCheckpoint>,
    allow_behind_signer: bool,
) -> Result<OriginFloorState> {
    let trust_fd = match openat(
        origin_fd,
        TRUST_SUBDIR,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => {
            if let Some(sf) = signer_floor {
                let (_, active_meta) = parse_root(active_root_bytes).map_err(|e| {
                    refuse(
                        "toolchain.trust-refused",
                        format!("trust root invalid: {e}"),
                    )
                })?;
                if sf.domain != active_meta.domain
                    || sf.channel != active_meta.channel
                    || active_meta.version < sf.root_version
                {
                    return Err(refuse(
                        "toolchain.trust-refused",
                        "origin root disagrees with or regresses below signer floor",
                    ));
                }
                if !allow_behind_signer {
                    return Err(refuse(
                        "toolchain.trust-refused",
                        "origin trust directory missing while signer floor exists; run --repair-head ... --trust-bridge",
                    ));
                }
                let next_timestamp_seq = if sf.timestamp_seq_floor > 0 {
                    sf.timestamp_seq_floor
                        .checked_add(1)
                        .ok_or_else(|| {
                            refuse("toolchain.trust-refused", "timestamp sequence overflow")
                        })?
                        .max(head_sequence)
                } else {
                    head_sequence
                };
                return Ok(OriginFloorState {
                    next_timestamp_seq,
                    prior_timestamp_seq_floor: sf.timestamp_seq_floor,
                    effective_now: now.max(sf.time_floor),
                });
            }
            return Ok(OriginFloorState {
                next_timestamp_seq: head_sequence,
                prior_timestamp_seq_floor: 0,
                effective_now: now,
            });
        }
        Err(e) => {
            return Err(refuse(
                "toolchain.origin-invalid",
                format!("use a real directory for {TRUST_SUBDIR}: {e}"),
            ));
        }
    };
    trust_fd.lock().map_err(io)?;
    let (_, active_meta) = parse_root(active_root_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("trust root invalid: {e}"),
        )
    })?;
    let chain = validate_origin_root_chain(&trust_fd, active_meta.version, active_root_bytes)?;
    let live_targets = read_confined_optional(
        &trust_fd,
        Path::new(TARGETS_FILE),
        TARGETS_LIMIT as u64,
        "toolchain.trust-refused",
    )?;
    let live_ts = read_confined_optional(
        &trust_fd,
        Path::new(TIMESTAMP_FILE),
        TIMESTAMP_LIMIT as u64,
        "toolchain.trust-refused",
    )?;
    let floor = load_authenticated_origin_floor(
        &trust_fd,
        &chain,
        live_targets.as_deref(),
        live_ts.as_deref(),
        signer_floor,
        allow_behind_signer,
    )?;
    validate_staged_timestamps_within_floor(
        &trust_fd,
        &chain.active_root,
        floor.targets_floor,
        floor.timestamp_floor,
        floor.time_floor,
    )?;
    let max_seq = floor.timestamp_floor.map(|(s, _)| s);
    let effective_now = now.max(floor.time_floor);
    let next_timestamp_seq = match max_seq {
        Some(prev) => prev
            .checked_add(1)
            .ok_or_else(|| refuse("toolchain.trust-refused", "timestamp sequence overflow"))?
            .max(head_sequence),
        None => head_sequence,
    };
    Ok(OriginFloorState {
        next_timestamp_seq,
        prior_timestamp_seq_floor: max_seq.unwrap_or(0),
        effective_now,
    })
}

/// Returns the authenticated monotonic timestamp and time floors for an origin
/// under the caller's locked `origin_fd` descriptor.
pub fn origin_floor_state(
    origin_fd: &File,
    active_root_bytes: &[u8],
    head_sequence: u64,
    now: u64,
) -> Result<OriginFloorState> {
    origin_floor_state_with_signer(
        origin_fd,
        active_root_bytes,
        head_sequence,
        now,
        None,
        false,
    )
}

/// Returns the next strictly monotonic `(timestamp_seq, effective_now)` for an
/// origin under the caller's locked `origin_fd` descriptor.
pub fn next_timestamp_floor(
    origin_fd: &File,
    active_root_bytes: &[u8],
    head_sequence: u64,
    now: u64,
) -> Result<(u64, u64)> {
    let state = origin_floor_state(origin_fd, active_root_bytes, head_sequence, now)?;
    Ok((state.next_timestamp_seq, state.effective_now))
}

/// Pre-validated origin trust metadata handle.
/// Holding this value validates `<origin>/trust` (read-only: zero signed bytes
/// or stage files are written to the origin before `install()` runs), acquires
/// its lock when present (after the caller's origin lock), checks root
/// immutability and chain continuity, verifies targets/timestamp/checkpoint
/// against the root and monotonic floors, and retains validated bytes in memory
/// until the signer's ledger, `<key>.trust` floor, and backup are durable.
pub struct PreparedOriginTrust {
    trust_fd: Option<File>,
    root_version: u64,
    root_exists: bool,
    root_bytes: Vec<u8>,
    targets_bytes: Vec<u8>,
    timestamp_bytes: Option<Vec<u8>>,
    root_stage: Option<String>,
    targets_stage: Option<String>,
    prev_targets_to_write: Option<Vec<u8>>,
    ts_targets_to_write: Option<Vec<u8>>,
    timestamp_stage: Option<String>,
    had_prev_timestamp: bool,
    checkpoint: crate::trust_publish::OriginCheckpoint,
    checkpoint_bytes: Vec<u8>,
}

impl PreparedOriginTrust {
    pub fn targets_bytes(&self) -> &[u8] {
        &self.targets_bytes
    }

    pub fn checkpoint(&self) -> &crate::trust_publish::OriginCheckpoint {
        &self.checkpoint
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_with_signer(
        origin_fd: &File,
        root_version: u64,
        root_bytes: Vec<u8>,
        targets_bytes: &[u8],
        timestamp_bytes: Option<&[u8]>,
        checkpoint_bytes: &[u8],
        signer_floor: Option<&crate::trust_publish::OriginCheckpoint>,
        allow_behind_signer: bool,
    ) -> Result<Self> {
        let trust_fd = match openat(
            origin_fd,
            TRUST_SUBDIR,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => {
                let f = File::from(fd);
                f.lock().map_err(io)?;
                Some(f)
            }
            Err(Errno::NOENT) => None,
            Err(e) => {
                return Err(refuse(
                    "toolchain.origin-invalid",
                    format!("use a real directory for {TRUST_SUBDIR}: {e}"),
                ));
            }
        };
        verify_bundle_against_root_with_options(
            &root_bytes,
            targets_bytes,
            timestamp_bytes,
            allow_behind_signer,
        )?;
        let Some(trust_fd) = trust_fd else {
            if root_version != 1 {
                return Err(refuse(
                    "toolchain.trust-refused",
                    format!(
                        "cannot expose root.{root_version}.txt without an existing origin root chain"
                    ),
                ));
            }
            let (_, active_meta) = parse_root(&root_bytes).map_err(|e| {
                refuse(
                    "toolchain.trust-refused",
                    format!("candidate root.1.txt invalid: {e}"),
                )
            })?;
            if active_meta.version != root_version {
                return Err(refuse(
                    "toolchain.trust-refused",
                    format!(
                        "supplied root version {root_version} does not match root metadata version {}",
                        active_meta.version
                    ),
                ));
            }
            verify_root_self_signature(
                &root_bytes,
                Some(active_meta.issued_at),
                &RingEd25519Verifier,
                VerifierPolicy::default(),
            )
            .map_err(|e| {
                refuse(
                    "toolchain.trust-refused",
                    format!("candidate root.1.txt self-signature invalid: {e}"),
                )
            })?;
            let active_root_sha256 = exact_trust::sha256_bytes(&root_bytes);
            let floor = enforce_fresh_v1_signer_floor(
                &active_meta,
                active_root_sha256,
                signer_floor,
                allow_behind_signer,
            )?;
            let verified_cp = crate::trust_publish::verify_candidate_checkpoint(
                &active_meta,
                active_root_sha256,
                targets_bytes,
                timestamp_bytes,
                checkpoint_bytes,
                floor.targets_floor,
                floor.timestamp_floor,
                floor.time_floor,
            )?;
            return Ok(Self {
                trust_fd: None,
                root_version,
                root_exists: false,
                root_bytes,
                targets_bytes: targets_bytes.to_vec(),
                timestamp_bytes: timestamp_bytes.map(|b| b.to_vec()),
                root_stage: None,
                targets_stage: None,
                prev_targets_to_write: None,
                ts_targets_to_write: None,
                timestamp_stage: None,
                had_prev_timestamp: false,
                checkpoint: verified_cp,
                checkpoint_bytes: checkpoint_bytes.to_vec(),
            });
        };
        let had_prev_targets = check_replaceable_regular_at(&trust_fd, TARGETS_FILE)?;
        // Validate timestamp.txt destination unconditionally, even for SignedHead
        // publications where no replacement timestamp is supplied.
        let had_prev_timestamp = check_replaceable_regular_at(&trust_fd, TIMESTAMP_FILE)?;
        let chain = validate_origin_root_chain(&trust_fd, root_version, &root_bytes)?;
        let root_exists = chain.root_exists;
        let prev_targets_bytes = if had_prev_targets {
            Some(
                read_confined_optional(
                    &trust_fd,
                    Path::new(TARGETS_FILE),
                    TARGETS_LIMIT as u64,
                    "toolchain.trust-refused",
                )?
                .ok_or_else(|| {
                    io(format!(
                        "{TARGETS_FILE} disappeared while reading previous metadata"
                    ))
                })?,
            )
        } else {
            None
        };
        let prev_timestamp_bytes = if had_prev_timestamp {
            Some(
                read_confined_optional(
                    &trust_fd,
                    Path::new(TIMESTAMP_FILE),
                    TIMESTAMP_LIMIT as u64,
                    "toolchain.trust-refused",
                )?
                .ok_or_else(|| {
                    io(format!(
                        "{TIMESTAMP_FILE} disappeared while reading previous metadata"
                    ))
                })?,
            )
        } else {
            None
        };
        let floor = load_authenticated_origin_floor(
            &trust_fd,
            &chain,
            prev_targets_bytes.as_deref(),
            prev_timestamp_bytes.as_deref(),
            signer_floor,
            allow_behind_signer,
        )?;
        let need_prev_targets_snapshot = had_prev_targets
            && (!floor.migrated || prev_targets_bytes.as_deref() != Some(targets_bytes));
        let need_ts_targets_snapshot = need_prev_targets_snapshot && had_prev_timestamp;
        if need_prev_targets_snapshot {
            check_replaceable_regular_at(&trust_fd, &prev_targets_name(root_version))?;
        }
        if need_ts_targets_snapshot {
            check_replaceable_regular_at(&trust_fd, &ts_targets_name(root_version))?;
        }
        let staged_timestamps = validate_staged_timestamps_within_floor(
            &trust_fd,
            &chain.active_root,
            floor.targets_floor,
            floor.timestamp_floor,
            floor.time_floor,
        )?;
        for (_, staged_ts_bytes) in &staged_timestamps {
            check_metadata_monotonicity(
                None,
                targets_bytes,
                Some(staged_ts_bytes),
                timestamp_bytes,
            )?;
        }
        check_metadata_monotonicity(
            prev_targets_bytes.as_deref(),
            targets_bytes,
            prev_timestamp_bytes.as_deref(),
            timestamp_bytes,
        )?;
        let verified_cp = crate::trust_publish::verify_candidate_checkpoint(
            &chain.active_root,
            chain.active_root_sha256,
            targets_bytes,
            timestamp_bytes,
            checkpoint_bytes,
            floor.targets_floor,
            floor.timestamp_floor,
            floor.time_floor,
        )?;
        let prev_targets_to_write = if need_prev_targets_snapshot {
            prev_targets_bytes.clone()
        } else {
            None
        };
        let ts_targets_to_write = if need_ts_targets_snapshot {
            floor.ts_targets_snapshot.or_else(|| {
                prev_targets_bytes.filter(|tb| {
                    prev_timestamp_bytes.as_deref().is_some_and(|tsb| {
                        exact_trust::parse_timestamp(tsb)
                            .is_ok_and(|(_, ts)| ts.targets_sha256 == exact_trust::sha256_bytes(tb))
                    })
                })
            })
        } else {
            None
        };
        Ok(Self {
            trust_fd: Some(trust_fd),
            root_version,
            root_exists,
            root_bytes,
            targets_bytes: targets_bytes.to_vec(),
            timestamp_bytes: timestamp_bytes.map(|b| b.to_vec()),
            root_stage: None,
            targets_stage: None,
            prev_targets_to_write,
            ts_targets_to_write,
            timestamp_stage: None,
            had_prev_timestamp,
            checkpoint: verified_cp,
            checkpoint_bytes: checkpoint_bytes.to_vec(),
        })
    }

    pub fn prepare(
        origin_fd: &File,
        root_version: u64,
        root_bytes: Vec<u8>,
        targets_bytes: &[u8],
        timestamp_bytes: Option<&[u8]>,
        checkpoint_bytes: &[u8],
    ) -> Result<Self> {
        Self::prepare_with_signer(
            origin_fd,
            root_version,
            root_bytes,
            targets_bytes,
            timestamp_bytes,
            checkpoint_bytes,
            None,
            false,
        )
    }

    /// Root exposure or checkpoint advancement is irreversible: clients may
    /// already have fetched the new root or the checkpoint has committed to the
    /// candidate floor. Never retract the root or roll back metadata; instead,
    /// disarm `Drop` on fsynced staged files so publication recovers forward on
    /// retry.
    fn preserve_for_forward_recovery(
        &mut self,
        cause: Refusal,
        failed_targets: Option<String>,
        failed_timestamp: Option<String>,
        root_exposed: bool,
    ) -> Refusal {
        let mut preserved = Vec::new();
        for name in [
            failed_targets,
            self.targets_stage.take(),
            failed_timestamp,
            self.timestamp_stage.take(),
        ]
        .into_iter()
        .flatten()
        {
            preserved.push(name);
        }
        let anchor = if root_exposed {
            format!("root.{}.txt is exposed and irreversible", self.root_version)
        } else {
            format!(
                "trust checkpoint {} is committed and irreversible",
                active_marker_name(self.root_version)
            )
        };
        let detail = if preserved.is_empty() {
            format!(
                "{anchor}; retry publication or run --repair-head ... --trust-bridge with root v{} to complete forward recovery",
                self.root_version
            )
        } else {
            format!(
                "{anchor}; preserved staged metadata [{}] for forward recovery (retry publication or run --repair-head ... --trust-bridge with root v{} to complete)",
                preserved.join(", "),
                self.root_version
            )
        };
        refuse("toolchain.io", format!("{}; {detail}", cause.reason))
    }

    pub fn install(self, origin_fd: &File) -> Result<()> {
        self.install_inner(origin_fd, sync_after_replace)
    }

    #[cfg(test)]
    pub(crate) fn install_with_sync_hook(
        self,
        origin_fd: &File,
        sync_fn: impl FnMut(&File, &str) -> Result<()>,
    ) -> Result<()> {
        self.install_inner(origin_fd, sync_fn)
    }

    fn install_inner(
        mut self,
        origin_fd: &File,
        mut sync_fn: impl FnMut(&File, &str) -> Result<()>,
    ) -> Result<()> {
        if self.trust_fd.is_none() {
            let fd = open_trust_subdir(origin_fd)?;
            fd.lock().map_err(io)?;
            self.trust_fd = Some(fd);
        }
        {
            let trust_fd = self.trust_fd.as_ref().expect("trust_fd opened above");
            if !self.root_exists {
                self.root_stage = Some(create_stage_file(trust_fd, &self.root_bytes)?);
            }
            self.targets_stage = Some(create_stage_file(trust_fd, &self.targets_bytes)?);
            if let Some(ts) = self.timestamp_bytes.as_deref() {
                self.timestamp_stage = Some(create_stage_file(trust_fd, ts)?);
            }
            trust_fd.sync_all().map_err(io)?;
            origin_fd.sync_all().map_err(io)?;
        }
        let marker = active_marker_name(self.root_version);

        // Fresh v1 origin (`root.1.txt` not yet exposed): persist `.trust-active.1.txt`,
        // `targets.txt`, and optional `timestamp.txt` BEFORE linking `root.1.txt` so
        // `root.1.txt` can never exist on disk without its signed checkpoint and metadata.
        if self.root_version == 1 && self.root_stage.is_some() {
            let mut checkpoint_replaced = false;
            if let Err(err) = write_atomic_witness_with(
                self.trust_fd.as_ref().unwrap(),
                &marker,
                &self.checkpoint_bytes,
                &mut checkpoint_replaced,
                &mut sync_fn,
            ) {
                return Err(if checkpoint_replaced {
                    self.preserve_for_forward_recovery(err, None, None, false)
                } else {
                    err
                });
            }
            if let Some(stage) = self.targets_stage.take() {
                if let Err(e) = renameat(
                    self.trust_fd.as_ref().unwrap(),
                    stage.as_str(),
                    self.trust_fd.as_ref().unwrap(),
                    TARGETS_FILE,
                ) {
                    return Err(self.preserve_for_forward_recovery(
                        io(e),
                        Some(stage),
                        None,
                        false,
                    ));
                }
                if let Err(err) = sync_fn(self.trust_fd.as_ref().unwrap(), TARGETS_FILE) {
                    return Err(self.preserve_for_forward_recovery(err, None, None, false));
                }
            }
            if let Some(stage) = self.timestamp_stage.take() {
                if let Err(e) = renameat(
                    self.trust_fd.as_ref().unwrap(),
                    stage.as_str(),
                    self.trust_fd.as_ref().unwrap(),
                    TIMESTAMP_FILE,
                ) {
                    return Err(self.preserve_for_forward_recovery(
                        io(e),
                        None,
                        Some(stage),
                        false,
                    ));
                }
                if let Err(err) = sync_fn(self.trust_fd.as_ref().unwrap(), TIMESTAMP_FILE) {
                    return Err(self.preserve_for_forward_recovery(err, None, None, false));
                }
            }
            let mut root_exposed = false;
            if let Some(stage) = self.root_stage.take() {
                if let Err(err) = install_immutable_stage(
                    self.trust_fd.as_ref().unwrap(),
                    &stage,
                    self.root_version,
                    &self.root_bytes,
                    &mut root_exposed,
                ) {
                    return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
                }
            }
            if let Err(err) = sync_fn(origin_fd, TRUST_SUBDIR) {
                return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
            }
            if let Err(err) =
                cleanup_stale_stage_files(self.trust_fd.as_ref().unwrap(), self.root_version)
            {
                return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
            }
            return Ok(());
        }

        let mut root_exposed = self.root_exists;
        if let Some(stage) = self.root_stage.take() {
            if let Err(err) = install_immutable_stage(
                self.trust_fd.as_ref().unwrap(),
                &stage,
                self.root_version,
                &self.root_bytes,
                &mut root_exposed,
            ) {
                return Err(if root_exposed {
                    self.preserve_for_forward_recovery(err, None, None, true)
                } else {
                    err
                });
            }
        } else {
            let root_name = format!("root.{}.txt", self.root_version);
            sync_existing_file_and_dir(self.trust_fd.as_ref().unwrap(), &root_name)?;
        }
        // By here `root.<v>.txt` is unconditionally linked and durable on disk
        // (either pre-existing or newly exposed above), so any later failure
        // preserves staged recovery artifacts for forward repair.
        if let Some(snap_bytes) = self.ts_targets_to_write.take() {
            let tt = ts_targets_name(self.root_version);
            let mut ts_replaced = false;
            if let Err(err) = write_atomic_witness_with(
                self.trust_fd.as_ref().unwrap(),
                &tt,
                &snap_bytes,
                &mut ts_replaced,
                &mut sync_fn,
            ) {
                return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
            }
        }
        if let Some(prev_bytes) = self.prev_targets_to_write.take() {
            let pt = prev_targets_name(self.root_version);
            let mut prev_replaced = false;
            if let Err(err) = write_atomic_witness_with(
                self.trust_fd.as_ref().unwrap(),
                &pt,
                &prev_bytes,
                &mut prev_replaced,
                &mut sync_fn,
            ) {
                return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
            }
        }

        let mut checkpoint_replaced = false;
        if let Err(err) = write_atomic_witness_with(
            self.trust_fd.as_ref().unwrap(),
            &marker,
            &self.checkpoint_bytes,
            &mut checkpoint_replaced,
            &mut sync_fn,
        ) {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }

        if let Some(stage) = self.targets_stage.take() {
            if let Err(e) = renameat(
                self.trust_fd.as_ref().unwrap(),
                stage.as_str(),
                self.trust_fd.as_ref().unwrap(),
                TARGETS_FILE,
            ) {
                return Err(self.preserve_for_forward_recovery(
                    io(e),
                    Some(stage),
                    None,
                    root_exposed,
                ));
            }
            if let Err(err) = sync_fn(self.trust_fd.as_ref().unwrap(), TARGETS_FILE) {
                return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
            }
        }
        if let Some(stage) = self.timestamp_stage.take() {
            if let Err(e) = renameat(
                self.trust_fd.as_ref().unwrap(),
                stage.as_str(),
                self.trust_fd.as_ref().unwrap(),
                TIMESTAMP_FILE,
            ) {
                return Err(self.preserve_for_forward_recovery(
                    io(e),
                    None,
                    Some(stage),
                    root_exposed,
                ));
            }
            if let Err(err) = sync_fn(self.trust_fd.as_ref().unwrap(), TIMESTAMP_FILE) {
                return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
            }
        } else if self.had_prev_timestamp {
            match unlinkat(
                self.trust_fd.as_ref().unwrap(),
                TIMESTAMP_FILE,
                AtFlags::empty(),
            ) {
                Ok(()) | Err(Errno::NOENT) => {
                    if let Err(err) = self.trust_fd.as_ref().unwrap().sync_all().map_err(io) {
                        return Err(self.preserve_for_forward_recovery(
                            err,
                            None,
                            None,
                            root_exposed,
                        ));
                    }
                }
                Err(e) => {
                    return Err(self.preserve_for_forward_recovery(
                        io(e),
                        None,
                        None,
                        root_exposed,
                    ));
                }
            }
        }
        if let Err(err) = sync_fn(origin_fd, TRUST_SUBDIR) {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }
        if let Err(err) =
            cleanup_stale_stage_files(self.trust_fd.as_ref().unwrap(), self.root_version)
        {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }
        Ok(())
    }
}

impl Drop for PreparedOriginTrust {
    fn drop(&mut self) {
        let Some(trust_fd) = self.trust_fd.as_ref() else {
            return;
        };
        for stage in [
            self.root_stage.take(),
            self.targets_stage.take(),
            self.timestamp_stage.take(),
        ]
        .into_iter()
        .flatten()
        {
            let _ = unlinkat(trust_fd, stage.as_str(), AtFlags::empty());
        }
    }
}

/// Atomically installs `trust/root.<v>.txt` (immutable), `trust/targets.txt`,
/// optional `trust/timestamp.txt`, and signed active checkpoint through the
/// caller's locked `origin_fd` descriptor, enforcing an optional signer floor.
#[allow(clippy::too_many_arguments)]
pub fn write_origin_trust_metadata_with_signer(
    origin_fd: &File,
    root_version: u64,
    root_bytes: &[u8],
    targets_bytes: &[u8],
    timestamp_bytes: Option<&[u8]>,
    checkpoint_bytes: &[u8],
    signer_floor: Option<&crate::trust_publish::OriginCheckpoint>,
    allow_behind_signer: bool,
) -> Result<()> {
    PreparedOriginTrust::prepare_with_signer(
        origin_fd,
        root_version,
        root_bytes.to_vec(),
        targets_bytes,
        timestamp_bytes,
        checkpoint_bytes,
        signer_floor,
        allow_behind_signer,
    )?
    .install(origin_fd)
}

/// Atomically installs `trust/root.<v>.txt` (immutable), `trust/targets.txt`,
/// optional `trust/timestamp.txt`, and signed active checkpoint through the
/// caller's locked `origin_fd` descriptor (zero path-based staging).
pub fn write_origin_trust_metadata_at(
    origin_fd: &File,
    root_version: u64,
    root_bytes: &[u8],
    targets_bytes: &[u8],
    timestamp_bytes: Option<&[u8]>,
    checkpoint_bytes: &[u8],
) -> Result<()> {
    write_origin_trust_metadata_with_signer(
        origin_fd,
        root_version,
        root_bytes,
        targets_bytes,
        timestamp_bytes,
        checkpoint_bytes,
        None,
        false,
    )
}

/// Convenience wrapper opening and locking `origin_path` as a confined
/// directory descriptor before calling [`write_origin_trust_metadata_at`].
pub fn write_origin_trust_metadata(
    origin_path: &Path,
    root_version: u64,
    root_bytes: &[u8],
    targets_bytes: &[u8],
    timestamp_bytes: Option<&[u8]>,
    checkpoint_bytes: &[u8],
) -> Result<()> {
    let origin_fd = directory(rustix::fs::CWD, origin_path)?;
    origin_fd.lock().map_err(io)?;
    write_origin_trust_metadata_at(
        &origin_fd,
        root_version,
        root_bytes,
        targets_bytes,
        timestamp_bytes,
        checkpoint_bytes,
    )
}

#[cfg(test)]
#[path = "trust_publish_origin_tests.rs"]
mod tests;
