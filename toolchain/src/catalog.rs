//! Immutable per-head, hash-chained signed release catalog (`LLP 1242` D5).
//!
//! Reuses `exact-trust`'s canonical envelope format and `Ed25519Verifier` without
//! touching `trust/` (`exact-trust`), `exact-trust-v1:targets`, `TrustState`, or
//! `backup.rs` (`P9`: zero bytes added to app OTA binaries).
#![forbid(unsafe_code)]

use crate::cohort::{CatalogPartPin, CatalogReleasePin, CatalogReleaseStatus};
use crate::fetch::{Deadline, Origin};
#[cfg(unix)]
use crate::local::{directory, read_confined_optional};
use crate::release::{
    is_valid_semver_label, read_initial_root, signature_hex, unix_time, CommitRecord, ReleaseHead,
};
use crate::{digest, hex, refuse, Result, ALLOWED_PARTS, LIMIT};
#[cfg(unix)]
use crate::{io, release::sync_after_replace};
use exact_trust::{
    encode_envelope, key_id, parse_envelope, sha256_bytes, sha256_hex, verify_release,
    verify_root_chain, verify_root_self_signature, Ed25519Verifier, RingEd25519Verifier,
    RootMetadata, SignatureEntry, TargetsMetadata, TrustState, VerifierPolicy, CLOCK_SKEW_SECS,
    MAX_ROOT_STEPS, MAX_SIGS_PER_ROLE, ROOT_LIMIT, TARGETS_LIMIT, TIMESTAMP_LIMIT,
};
#[cfg(unix)]
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};
#[cfg(unix)]
use rustix::{
    fs::{linkat, mkdirat, openat, renameat, unlinkat, AtFlags, Mode, OFlags},
    io::Errno,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
#[cfg(unix)]
use std::{fs::File, io::Write};

pub const CATALOG_DOMAIN: &str = "exact-trust-v1:catalog";
pub const CATALOG_PAGE_DOMAIN: &str = "exact-trust-v1:catalog-page";
pub const CATALOG_FILE: &str = "catalog.txt";
pub const CATALOG_DIR: &str = "catalog";
pub const PAGE_LIMIT: usize = 128 * 1024;
pub const ROWS_PER_PAGE: usize = 64;
pub const MAX_PAGES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogPage {
    pub domain: String,
    pub channel: String,
    pub target: String,
    pub head_sequence: Option<u64>,
    pub head_targets_sha256: Option<[u8; 32]>,
    pub min_sequence: u64,
    pub max_sequence: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub prev_page_sha256: Option<String>,
    pub rows: Vec<CatalogReleasePin>,
}

/// Verified read-only catalog output returned by `exact update --check --releases`
/// and `exact-bootstrap --releases` (`LLP 1242` D5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedCatalog {
    pub domain: String,
    pub channel: String,
    pub target: String,
    pub root_version: u64,
    pub head_sequence: u64,
    pub head_targets_sha256: String,
    pub issued_at: u64,
    pub expires_at: u64,
    pub pages_fetched: usize,
    pub has_more_pages: bool,
    pub releases: Vec<CatalogReleasePin>,
}

impl VerifiedCatalog {
    pub fn text(&self) -> String {
        let mut out = format!(
            "Verified {} release(s) for {}/{} ({}) at sequence {} (pages={}, more={}):",
            self.releases.len(),
            self.domain,
            self.channel,
            self.target,
            self.head_sequence,
            self.pages_fetched,
            self.has_more_pages
        );
        for row in &self.releases {
            let ver = row.version.as_deref().unwrap_or("-");
            let commit_short: String = row.commit.chars().take(12).collect();
            let core_short: String = row.core_sha256.chars().take(12).collect();
            out.push_str(&format!(
                "\n  #{} {} {} {} core=sha256:{}",
                row.sequence,
                row.status.as_str(),
                commit_short,
                ver,
                core_short,
            ));
        }
        out
    }
}

/// Prepared signed head catalog (`trust/catalog.txt`) and immutable frozen history
/// pages (`catalog/<sha256>.txt`), self-verified before installation.
#[derive(Clone, Debug)]
pub struct PreparedCatalog {
    pub head_bytes: Vec<u8>,
    pub history_pages: Vec<(String, Vec<u8>)>,
}

#[cfg(unix)]
impl PreparedCatalog {
    /// Installs immutable history pages (`catalog/<sha256>.txt`) first, then atomically
    /// replaces `trust/catalog.txt` under the locked origin descriptor. Never deletes
    /// previously published catalog pages (`LLP 1172.025.001`).
    pub fn install(&self, origin: &File) -> Result<()> {
        if !self.history_pages.is_empty() {
            let catalog_dir = ensure_subdir(origin, CATALOG_DIR)?;
            for (hash, bytes) in &self.history_pages {
                let name = format!("{hash}.txt");
                install_immutable_file(&catalog_dir, &name, bytes)?;
            }
        }
        let trust_dir = ensure_subdir(origin, crate::trust_publish::TRUST_SUBDIR)?;
        install_atomic_file(&trust_dir, CATALOG_FILE, &self.head_bytes)?;
        Ok(())
    }
}

/// Deterministically derives all catalog rows from existing backed-up signer state
/// (`heads` in sequence order `1..=N` and their verified commit records).
///
/// Whenever a later sequence `j` re-publishes an earlier commit `c` originally
/// published at `k < j` (i.e. `--withdraw`), every intervening sequence `k < s < j`
/// with `heads[s].commit != c` is marked `Withdrawn`.
pub fn derive_rows(
    heads: &[ReleaseHead],
    mut record_of: impl FnMut(&ReleaseHead) -> Result<Vec<u8>>,
) -> Result<Vec<CatalogReleasePin>> {
    let mut rows = Vec::with_capacity(heads.len());
    let mut statuses = vec![CatalogReleaseStatus::Active; heads.len()];
    for j in 0..heads.len() {
        let commit = &heads[j].commit;
        if let Some(k) = (0..j).rev().find(|&i| &heads[i].commit == commit) {
            for s in (k + 1)..j {
                if &heads[s].commit != commit {
                    statuses[s] = CatalogReleaseStatus::Withdrawn;
                }
            }
        }
    }
    for (idx, head) in heads.iter().enumerate() {
        let expected_seq = idx as u64 + 1;
        if head.sequence != expected_seq {
            return Err(refuse(
                "toolchain.ledger-invalid",
                format!(
                    "expected contiguous sequence {expected_seq}, found {}",
                    head.sequence
                ),
            ));
        }
        let record_bytes = record_of(head)?;
        if digest(&record_bytes) != head.record_sha256 {
            return Err(refuse(
                "toolchain.record-invalid",
                format!(
                    "commit record digest mismatch for sequence {}",
                    head.sequence
                ),
            ));
        }
        let parsed = CommitRecord::parse(&record_bytes, &head.commit, Some(&head.target))?;
        if parsed.core_hash() != head.core_sha256 {
            return Err(refuse(
                "toolchain.record-invalid",
                format!("core hash mismatch for sequence {}", head.sequence),
            ));
        }
        let parts = parsed
            .parts_map()
            .into_iter()
            .map(|(name, (sha256, archive_bytes))| {
                (
                    name,
                    CatalogPartPin {
                        sha256,
                        archive_bytes,
                    },
                )
            })
            .collect();
        rows.push(CatalogReleasePin {
            sequence: head.sequence,
            signed_at: head.signed_at,
            commit: head.commit.clone(),
            version: parsed.version().map(str::to_owned),
            status: statuses[idx],
            record_sha256: head.record_sha256.clone(),
            core_sha256: head.core_sha256.clone(),
            core_bytes: parsed.core_bytes(),
            parts,
        });
    }
    Ok(rows)
}

/// Builds, signs, and self-verifies the head catalog (`trust/catalog.txt`) and any
/// frozen immutable history pages (`catalog/<sha256>.txt`) for `(targets_seq, targets_sha256)`.
#[allow(clippy::too_many_arguments)]
pub fn build_signed_catalog(
    rows: &[CatalogReleasePin],
    root: &RootMetadata,
    targets_bytes: &[u8],
    targets_keys: &[&Ed25519KeyPair],
) -> Result<PreparedCatalog> {
    let (_, targets) = exact_trust::parse_targets(targets_bytes).map_err(|e| {
        refuse(
            "toolchain.trust-invalid",
            format!("invalid catalog targets: {e}"),
        )
    })?;
    let (issued_at, expires_at) = (targets.issued_at, targets.expires_at);
    let target = targets.target.as_str();
    let head_sequence = targets.sequence;
    let head_targets_sha256 = targets_digest(targets_bytes);
    if rows.is_empty() {
        return Err(refuse(
            "toolchain.trust-refused",
            "cannot build signed catalog with zero releases",
        ));
    }
    if rows.last().map(|r| r.sequence) != Some(head_sequence) {
        return Err(refuse(
            "toolchain.trust-refused",
            format!("catalog rows do not end at head_sequence {head_sequence}"),
        ));
    }
    if expires_at <= issued_at || expires_at - issued_at > root.max_targets_validity {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "catalog validity window exceeds root.max_targets_validity ({})",
                root.max_targets_validity
            ),
        ));
    }
    let chunks: Vec<&[CatalogReleasePin]> = rows.chunks(ROWS_PER_PAGE).collect();
    let (frozen_chunks, head_chunk) = chunks.split_at(chunks.len() - 1);
    let mut history_pages: Vec<(String, Vec<u8>)> = Vec::with_capacity(frozen_chunks.len());
    let mut prev_sha: Option<String> = None;

    for chunk in frozen_chunks {
        let min_seq = chunk.first().expect("non-empty chunk").sequence;
        let max_seq = chunk.last().expect("non-empty chunk").sequence;
        let page_time = chunk.last().expect("non-empty chunk").signed_at;
        let payload = format_history_payload(
            &root.domain,
            &root.channel,
            target,
            min_seq,
            max_seq,
            page_time,
            page_time.saturating_add(root.max_targets_validity),
            prev_sha.as_deref(),
            chunk,
        )?;
        let bytes = sign_envelope(&payload, targets_keys)?;
        if bytes.len() > PAGE_LIMIT {
            return Err(refuse(
                "toolchain.trust-invalid",
                format!(
                    "catalog history page exceeds {PAGE_LIMIT} bytes ({})",
                    bytes.len()
                ),
            ));
        }
        let hash = sha256_hex(&bytes);
        verify_history_page(
            &bytes,
            &hash,
            root,
            target,
            max_seq.saturating_add(1),
            &RingEd25519Verifier,
        )?;
        prev_sha = Some(hash.clone());
        history_pages.push((hash, bytes));
    }

    let head_rows = head_chunk[0];
    let head_payload = format_head_payload(
        &root.domain,
        &root.channel,
        target,
        head_sequence,
        &head_targets_sha256,
        issued_at,
        expires_at,
        prev_sha.as_deref(),
        head_rows,
    )?;
    let head_bytes = sign_envelope(&head_payload, targets_keys)?;
    if head_bytes.len() > PAGE_LIMIT {
        return Err(refuse(
            "toolchain.trust-invalid",
            format!(
                "trust/catalog.txt exceeds {PAGE_LIMIT} bytes ({})",
                head_bytes.len()
            ),
        ));
    }
    verify_catalog(
        &head_bytes,
        root,
        &targets,
        &head_targets_sha256,
        Some(issued_at),
        &RingEd25519Verifier,
    )?;

    Ok(PreparedCatalog {
        head_bytes,
        history_pages,
    })
}

/// Verifies `trust/catalog.txt` (`exact-trust-v1:catalog`) against the already-verified
/// `(root, targets, targets_sha256, now)` (`LLP 1242` D5).
pub fn verify_catalog(
    bytes: &[u8],
    root: &RootMetadata,
    targets: &TargetsMetadata,
    targets_sha256: &[u8; 32],
    now: Option<u64>,
    verifier: &dyn Ed25519Verifier,
) -> Result<CatalogPage> {
    if bytes.len() > PAGE_LIMIT {
        return Err(refuse(
            "toolchain.trust-invalid",
            format!("catalog exceeds {PAGE_LIMIT} byte limit"),
        ));
    }
    let env = parse_envelope(bytes, "catalog", PAGE_LIMIT).map_err(|e| {
        refuse(
            "toolchain.trust-invalid",
            format!("catalog envelope invalid: {e}"),
        )
    })?;
    verify_role_signatures(
        env.payload.as_bytes(),
        &env.signatures,
        &root.targets,
        verifier,
    )?;
    let page = parse_payload(env.payload, true)?;
    if page.domain != root.domain || page.channel != root.channel {
        return Err(refuse(
            "toolchain.trust-refused",
            "catalog domain or channel disagrees with trusted root",
        ));
    }
    if page.target != targets.target {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "catalog target {} disagrees with targets {}",
                page.target, targets.target
            ),
        ));
    }
    if page.head_sequence != Some(targets.sequence) {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "catalog head_sequence {:?} disagrees with verified targets sequence {}",
                page.head_sequence, targets.sequence
            ),
        ));
    }
    if page.head_targets_sha256 != Some(*targets_sha256) {
        return Err(refuse(
            "toolchain.trust-refused",
            "catalog head_targets_sha256 disagrees with verified targets.txt digest",
        ));
    }
    check_validity(page.issued_at, page.expires_at, root, now)?;
    if page.max_sequence != targets.sequence {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "catalog newest row sequence {} disagrees with head_sequence {}",
                page.max_sequence, targets.sequence
            ),
        ));
    }
    let newest = page.rows.last().expect("parse_payload requires a row");
    if newest.commit != targets.commit
        || newest.record_sha256 != signature_hex(&targets.manifest_sha256)
        || targets
            .core_sha256
            .is_some_and(|digest| newest.core_sha256 != signature_hex(&digest))
    {
        return Err(refuse(
            "toolchain.trust-refused",
            "catalog newest release pins disagree with verified targets",
        ));
    }
    Ok(page)
}

/// Verifies a frozen immutable history page `catalog/<sha256>.txt` (`exact-trust-v1:catalog-page`)
/// linked by `prev_page_sha256`.
pub fn verify_history_page(
    bytes: &[u8],
    expected_sha256: &str,
    root: &RootMetadata,
    expected_target: &str,
    upper_seq_exclusive: u64,
    verifier: &dyn Ed25519Verifier,
) -> Result<CatalogPage> {
    if bytes.len() > PAGE_LIMIT {
        return Err(refuse(
            "toolchain.trust-invalid",
            format!("catalog history page exceeds {PAGE_LIMIT} byte limit"),
        ));
    }
    if sha256_hex(bytes) != expected_sha256 {
        return Err(refuse(
            "toolchain.hash-mismatch",
            format!(
                "catalog history page digest disagrees with prev_page_sha256 {expected_sha256}"
            ),
        ));
    }
    let env = parse_envelope(bytes, "catalog-page", PAGE_LIMIT).map_err(|e| {
        refuse(
            "toolchain.trust-invalid",
            format!("catalog history page envelope invalid: {e}"),
        )
    })?;
    verify_role_signatures(
        env.payload.as_bytes(),
        &env.signatures,
        &root.targets,
        verifier,
    )?;
    let page = parse_payload(env.payload, false)?;
    if page.domain != root.domain || page.channel != root.channel {
        return Err(refuse(
            "toolchain.trust-refused",
            "catalog history page domain or channel disagrees with trusted root",
        ));
    }
    if page.target != expected_target {
        return Err(refuse(
            "toolchain.trust-refused",
            "catalog history page target disagrees with catalog head",
        ));
    }
    if page.expires_at <= page.issued_at
        || page.expires_at - page.issued_at > root.max_targets_validity
    {
        return Err(refuse(
            "toolchain.trust-refused",
            "catalog history page validity window exceeds root.max_targets_validity",
        ));
    }
    if page.max_sequence.checked_add(1) != Some(upper_seq_exclusive) {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "catalog history page max_sequence {} does not immediately precede {}",
                page.max_sequence, upper_seq_exclusive
            ),
        ));
    }
    Ok(page)
}

/// Read-only, app-less verified release listing (`exact update --check --releases`,
/// `exact-bootstrap --releases`, `LLP 1242` D5). Requires enrolled trust (either a
/// root file path or a directory holding `.exact/trust-state.json`), writes nothing to
/// `app.json` or `.exact/`, verifies `timestamp.txt` + `targets.txt` first, then
/// verifies `trust/catalog.txt` (and optional chained `catalog/<sha256>.txt` pages).
pub fn list_releases(
    origin_path: &Path,
    trust_anchor: &Path,
    all_pages: bool,
    airgapped: bool,
) -> Result<VerifiedCatalog> {
    let now = unix_time()?;
    list_releases_at(origin_path, trust_anchor, all_pages, airgapped, now)
}

pub fn list_releases_at(
    origin_path: &Path,
    trust_anchor: &Path,
    all_pages: bool,
    airgapped: bool,
    now: u64,
) -> Result<VerifiedCatalog> {
    let state = load_readonly_trust_anchor(trust_anchor, now)?;
    let deadline = Deadline::new()?;
    let origin = Origin::open(origin_path, "toolchain.offline", deadline, airgapped)?;

    let mut root_chain_owned: Vec<Vec<u8>> = Vec::new();
    for step in 1..=(MAX_ROOT_STEPS as u64) {
        let Some(ver) = state.root_version.checked_add(step) else {
            break;
        };
        let name = format!("root.{ver}.txt");
        match origin.optional_trust(&name, ROOT_LIMIT as u64)? {
            Some(bytes) => root_chain_owned.push(bytes),
            None => break,
        }
    }
    let root_refs: Vec<&[u8]> = root_chain_owned.iter().map(Vec::as_slice).collect();
    let verified_root = verify_root_chain(
        &state,
        Some(now),
        &root_refs,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|err| {
        refuse(
            "toolchain.trust-refused",
            format!("root verification failed: {}", err.error),
        )
    })?;

    let timestamp = origin.optional_trust("timestamp.txt", TIMESTAMP_LIMIT as u64)?;
    let targets = origin
        .optional_trust("targets.txt", TARGETS_LIMIT as u64)?
        .ok_or_else(|| {
            refuse(
                "toolchain.trust-refused",
                "origin omitted trust/targets.txt; cannot verify release catalog",
            )
        })?;
    let outcome = verify_release(
        &verified_root,
        Some(now),
        timestamp.as_deref(),
        &targets,
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("release trust verification failed: {e}"),
        )
    })?;
    let targets_sha256 = outcome.next_state.targets_sha256;

    let catalog_bytes = origin
        .optional_trust(CATALOG_FILE, PAGE_LIMIT as u64)?
        .ok_or_else(|| {
            refuse(
                "toolchain.trust-refused",
                "origin omitted trust/catalog.txt",
            )
        })?;
    let head_page = verify_catalog(
        &catalog_bytes,
        &verified_root.root,
        &outcome.targets,
        &targets_sha256,
        Some(now),
        &RingEd25519Verifier,
    )?;

    let mut pages = vec![head_page];
    if all_pages {
        let mut seen = BTreeSet::new();
        while let Some(prev_hash) = pages.last().and_then(|p| p.prev_page_sha256.clone()) {
            if pages.len() >= MAX_PAGES {
                return Err(refuse(
                    "toolchain.trust-invalid",
                    format!("catalog history chain exceeds {MAX_PAGES} pages"),
                ));
            }
            if !seen.insert(prev_hash.clone()) {
                return Err(refuse(
                    "toolchain.trust-invalid",
                    "catalog history chain contains a cycle",
                ));
            }
            let upper = pages.last().expect("non-empty").min_sequence;
            let page_bytes = origin
                .optional_catalog_page(&prev_hash, PAGE_LIMIT as u64)?
                .ok_or_else(|| {
                    refuse(
                        "toolchain.trust-refused",
                        format!("origin omitted catalog/{prev_hash}.txt"),
                    )
                })?;
            let older = verify_history_page(
                &page_bytes,
                &prev_hash,
                &verified_root.root,
                &outcome.targets.target,
                upper,
                &RingEd25519Verifier,
            )?;
            pages.push(older);
        }
    }

    let pages_fetched = pages.len();
    let has_more_pages = pages.last().is_some_and(|p| p.prev_page_sha256.is_some());
    let first = &pages[0];
    let mut releases: Vec<CatalogReleasePin> = pages
        .iter()
        .rev()
        .flat_map(|p| p.rows.iter().cloned())
        .collect();
    releases.sort_by(|a, b| b.sequence.cmp(&a.sequence));

    Ok(VerifiedCatalog {
        domain: first.domain.clone(),
        channel: first.channel.clone(),
        target: first.target.clone(),
        root_version: verified_root.root.version,
        head_sequence: outcome.targets.sequence,
        head_targets_sha256: signature_hex(&targets_sha256),
        issued_at: first.issued_at,
        expires_at: first.expires_at,
        pages_fetched,
        has_more_pages,
        releases,
    })
}

fn load_readonly_trust_anchor(anchor: &Path, now: u64) -> Result<TrustState> {
    let meta = std::fs::symlink_metadata(anchor).map_err(|_| {
        refuse(
            "toolchain.trust-refused",
            format!(
                "trust anchor `{}` is missing; enroll a trust root or pass --trust-root",
                anchor.display()
            ),
        )
    })?;
    if meta.file_type().is_symlink() {
        return Err(refuse(
            "toolchain.trust-refused",
            format!("trust anchor `{}` must not be a symlink", anchor.display()),
        ));
    }
    if meta.is_dir() {
        let app = crate::local::open_app_dir(anchor)?;
        return crate::trust_state::load_state(&app)?.ok_or_else(|| {
            refuse(
                "toolchain.trust-refused",
                format!(
                    "no enrolled trust state in `{}`; use an enrolled app directory or pass --trust-root",
                    anchor.display()
                ),
            )
        });
    }
    let resolved = anchor.canonicalize().map_err(|_| {
        refuse(
            "toolchain.trust-refused",
            format!("cannot resolve trust root `{}`", anchor.display()),
        )
    })?;
    let root_bytes = read_initial_root(&resolved)?;
    let root_meta = verify_root_self_signature(
        &root_bytes,
        Some(now),
        &RingEd25519Verifier,
        VerifierPolicy::default(),
    )
    .map_err(|e| {
        refuse(
            "toolchain.trust-refused",
            format!("trust root failed verification: {e}"),
        )
    })?;
    Ok(TrustState {
        domain: root_meta.domain,
        channel: root_meta.channel,
        root_version: root_meta.version,
        root_bytes,
        timestamp_seq_floor: 0,
        timestamp_sha256: None,
        timestamp_floor_keys: None,
        targets_seq_floor: 0,
        targets_sha256: [0u8; 32],
        time_floor: root_meta.issued_at.min(now),
    })
}

fn check_validity(
    issued_at: u64,
    expires_at: u64,
    root: &RootMetadata,
    now: Option<u64>,
) -> Result<()> {
    if expires_at <= issued_at {
        return Err(refuse(
            "toolchain.trust-refused",
            "catalog expires_at must be after issued_at",
        ));
    }
    if expires_at - issued_at > root.max_targets_validity {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "catalog validity window {} exceeds root.max_targets_validity {}",
                expires_at - issued_at,
                root.max_targets_validity
            ),
        ));
    }
    if let Some(now) = now {
        if now > expires_at.saturating_add(CLOCK_SKEW_SECS) {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("catalog expired at {expires_at} (now {now})"),
            ));
        }
        if issued_at > now.saturating_add(CLOCK_SKEW_SECS) {
            return Err(refuse(
                "toolchain.trust-refused",
                format!("catalog issued_at {issued_at} is ahead of clock {now}"),
            ));
        }
    }
    Ok(())
}

fn verify_role_signatures(
    payload: &[u8],
    signatures: &[SignatureEntry],
    role: &exact_trust::RoleKeys,
    verifier: &dyn Ed25519Verifier,
) -> Result<()> {
    if signatures.len() > MAX_SIGS_PER_ROLE {
        return Err(refuse(
            "toolchain.trust-invalid",
            "too many signatures on catalog",
        ));
    }
    let mut valid_keys = BTreeSet::new();
    for sig in signatures {
        if let Some(key) = role.keys.iter().find(|k| k.key_id == sig.key_id) {
            if valid_keys.contains(&sig.key_id) {
                return Err(refuse(
                    "toolchain.trust-invalid",
                    "duplicate signature key id on catalog",
                ));
            }
            if verifier.verify(&key.public_key, payload, &sig.signature) {
                valid_keys.insert(sig.key_id.clone());
            }
        }
    }
    if valid_keys.len() < role.threshold as usize {
        return Err(refuse(
            "toolchain.trust-refused",
            format!(
                "catalog signature threshold not met ({}/{})",
                valid_keys.len(),
                role.threshold
            ),
        ));
    }
    Ok(())
}

fn sign_envelope(payload: &str, keys: &[&Ed25519KeyPair]) -> Result<Vec<u8>> {
    let mut sigs: Vec<SignatureEntry> = Vec::with_capacity(keys.len());
    let mut seen = BTreeSet::new();
    for key in keys {
        let pub_bytes: [u8; 32] = key
            .public_key()
            .as_ref()
            .try_into()
            .map_err(|_| refuse("toolchain.key-unavailable", "invalid Ed25519 public key"))?;
        let id = key_id(&pub_bytes);
        if !seen.insert(id.clone()) {
            continue;
        }
        let sig = key.sign(payload.as_bytes());
        let sig_bytes: [u8; 64] = sig
            .as_ref()
            .try_into()
            .map_err(|_| refuse("toolchain.key-unavailable", "invalid Ed25519 signature"))?;
        sigs.push(SignatureEntry {
            key_id: id,
            signature: sig_bytes,
        });
    }
    sigs.sort_by(|a, b| a.key_id.cmp(&b.key_id));
    Ok(encode_envelope(payload, &sigs).into_bytes())
}

#[allow(clippy::too_many_arguments)]
fn format_head_payload(
    domain: &str,
    channel: &str,
    target: &str,
    head_sequence: u64,
    head_targets_sha256: &[u8; 32],
    issued_at: u64,
    expires_at: u64,
    prev_page_sha256: Option<&str>,
    rows: &[CatalogReleasePin],
) -> Result<String> {
    let mut out = format!(
        "{CATALOG_DOMAIN}\ndomain {domain}\nchannel {channel}\ntarget {target}\nhead_sequence {head_sequence}\nhead_targets_sha256 {}\nissued_at {issued_at}\nexpires_at {expires_at}\nprev_page_sha256 {}",
        signature_hex(head_targets_sha256),
        prev_page_sha256.unwrap_or("none"),
    );
    append_rows(&mut out, rows)?;
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn format_history_payload(
    domain: &str,
    channel: &str,
    target: &str,
    min_sequence: u64,
    max_sequence: u64,
    issued_at: u64,
    expires_at: u64,
    prev_page_sha256: Option<&str>,
    rows: &[CatalogReleasePin],
) -> Result<String> {
    let mut out = format!(
        "{CATALOG_PAGE_DOMAIN}\ndomain {domain}\nchannel {channel}\ntarget {target}\nmin_sequence {min_sequence}\nmax_sequence {max_sequence}\nissued_at {issued_at}\nexpires_at {expires_at}\nprev_page_sha256 {}",
        prev_page_sha256.unwrap_or("none"),
    );
    append_rows(&mut out, rows)?;
    Ok(out)
}

fn append_rows(out: &mut String, rows: &[CatalogReleasePin]) -> Result<()> {
    for row in rows {
        let ver = row.version.as_deref().unwrap_or("-");
        if row.version.is_some() && !is_valid_semver_label(ver) {
            return Err(refuse(
                "toolchain.record-invalid",
                format!("invalid version label `{ver}`"),
            ));
        }
        let parts = if row.parts.is_empty() {
            "-".to_string()
        } else {
            row.parts
                .iter()
                .map(|(name, pin)| format!("{name}={}:{}", pin.sha256, pin.archive_bytes))
                .collect::<Vec<_>>()
                .join(",")
        };
        out.push_str(&format!(
            "\nrow {} {} {} {} {} {} {} {} {}",
            row.sequence,
            row.signed_at,
            row.commit,
            ver,
            row.status.as_str(),
            row.record_sha256,
            row.core_sha256,
            row.core_bytes,
            parts
        ));
    }
    Ok(())
}

fn parse_u64_strict(raw: &str, label: &str) -> Result<u64> {
    if raw.is_empty()
        || !raw.bytes().all(|b| b.is_ascii_digit())
        || (raw.len() > 1 && raw.starts_with('0'))
    {
        return Err(refuse(
            "toolchain.trust-invalid",
            format!("invalid {label}"),
        ));
    }
    raw.parse::<u64>()
        .map_err(|_| refuse("toolchain.trust-invalid", format!("invalid {label}")))
}

fn decode_sha256(raw: &str, label: &str) -> Result<[u8; 32]> {
    if !hex(raw, 64) {
        return Err(refuse(
            "toolchain.trust-invalid",
            format!("invalid {label}"),
        ));
    }
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(raw.as_bytes().chunks_exact(2)) {
        let s = std::str::from_utf8(pair)
            .map_err(|_| refuse("toolchain.trust-invalid", format!("invalid {label}")))?;
        *byte = u8::from_str_radix(s, 16)
            .map_err(|_| refuse("toolchain.trust-invalid", format!("invalid {label}")))?;
    }
    Ok(out)
}

fn parse_payload(text: &str, is_head: bool) -> Result<CatalogPage> {
    let mut lines = text.lines();
    let expected_header = if is_head {
        CATALOG_DOMAIN
    } else {
        CATALOG_PAGE_DOMAIN
    };
    let header = lines
        .next()
        .ok_or_else(|| refuse("toolchain.trust-invalid", "empty catalog payload"))?;
    if header != expected_header {
        return Err(refuse(
            "toolchain.trust-refused",
            format!("wrong catalog domain tag `{header}`; expected `{expected_header}`"),
        ));
    }

    let next_kv = |lines: &mut std::str::Lines<'_>, key: &str| -> Result<String> {
        let line = lines
            .next()
            .ok_or_else(|| refuse("toolchain.trust-invalid", format!("missing `{key}` header")))?;
        let Some((k, v)) = line.split_once(' ') else {
            return Err(refuse(
                "toolchain.trust-invalid",
                format!("malformed `{key}` header"),
            ));
        };
        if k != key || v.is_empty() || v.bytes().any(|b| b.is_ascii_whitespace()) {
            return Err(refuse(
                "toolchain.trust-invalid",
                format!("invalid `{key}` header"),
            ));
        }
        Ok(v.to_string())
    };

    let domain = next_kv(&mut lines, "domain")?;
    let channel = next_kv(&mut lines, "channel")?;
    let target = next_kv(&mut lines, "target")?;
    let (head_sequence, head_targets_sha256, declared_min, declared_max) = if is_head {
        let seq = parse_u64_strict(&next_kv(&mut lines, "head_sequence")?, "head_sequence")?;
        let sha = decode_sha256(
            &next_kv(&mut lines, "head_targets_sha256")?,
            "head_targets_sha256",
        )?;
        (Some(seq), Some(sha), None, None)
    } else {
        let min_s = parse_u64_strict(&next_kv(&mut lines, "min_sequence")?, "min_sequence")?;
        let max_s = parse_u64_strict(&next_kv(&mut lines, "max_sequence")?, "max_sequence")?;
        (None, None, Some(min_s), Some(max_s))
    };
    let issued_at = parse_u64_strict(&next_kv(&mut lines, "issued_at")?, "issued_at")?;
    let expires_at = parse_u64_strict(&next_kv(&mut lines, "expires_at")?, "expires_at")?;
    let prev_raw = next_kv(&mut lines, "prev_page_sha256")?;
    let prev_page_sha256 = if prev_raw == "none" {
        None
    } else if hex(&prev_raw, 64) {
        Some(prev_raw)
    } else {
        return Err(refuse(
            "toolchain.trust-invalid",
            "invalid prev_page_sha256",
        ));
    };

    let mut rows: Vec<CatalogReleasePin> = Vec::new();
    for line in lines {
        let cols: Vec<&str> = line.split(' ').collect();
        if cols.len() != 10 || cols[0] != "row" {
            return Err(refuse("toolchain.trust-invalid", "malformed catalog row"));
        }
        if rows.len() >= ROWS_PER_PAGE {
            return Err(refuse(
                "toolchain.trust-invalid",
                format!("catalog page exceeds {ROWS_PER_PAGE} rows"),
            ));
        }
        let sequence = parse_u64_strict(cols[1], "row sequence")?;
        let signed_at = parse_u64_strict(cols[2], "row signed_at")?;
        let commit = cols[3];
        if !hex(commit, 40) {
            return Err(refuse("toolchain.trust-invalid", "invalid row commit"));
        }
        let version = if cols[4] == "-" {
            None
        } else if is_valid_semver_label(cols[4]) {
            Some(cols[4].to_string())
        } else {
            return Err(refuse("toolchain.trust-invalid", "invalid row version"));
        };
        let status = match cols[5] {
            "active" => CatalogReleaseStatus::Active,
            "withdrawn" => CatalogReleaseStatus::Withdrawn,
            _ => return Err(refuse("toolchain.trust-invalid", "invalid row status")),
        };
        let record_sha256 = cols[6];
        let core_sha256 = cols[7];
        if !hex(record_sha256, 64) || !hex(core_sha256, 64) {
            return Err(refuse("toolchain.trust-invalid", "invalid row digest"));
        }
        let core_bytes = parse_u64_strict(cols[8], "row core_bytes")?;
        if !(1..=LIMIT).contains(&core_bytes) {
            return Err(refuse("toolchain.trust-invalid", "invalid row core_bytes"));
        }
        let mut parts = BTreeMap::new();
        if cols[9] != "-" {
            for item in cols[9].split(',') {
                let Some((name, rest)) = item.split_once('=') else {
                    return Err(refuse("toolchain.trust-invalid", "malformed part entry"));
                };
                let Some((sha, size_s)) = rest.split_once(':') else {
                    return Err(refuse("toolchain.trust-invalid", "malformed part pin"));
                };
                if !ALLOWED_PARTS.contains(&name) || !hex(sha, 64) {
                    return Err(refuse("toolchain.trust-invalid", "invalid part pin"));
                }
                let archive_bytes = parse_u64_strict(size_s, "part archive_bytes")?;
                if !(1..=LIMIT).contains(&archive_bytes) {
                    return Err(refuse("toolchain.trust-invalid", "invalid part size"));
                }
                if parts
                    .insert(
                        name.to_string(),
                        CatalogPartPin {
                            sha256: sha.to_string(),
                            archive_bytes,
                        },
                    )
                    .is_some()
                {
                    return Err(refuse("toolchain.trust-invalid", "duplicate part name"));
                }
            }
        }
        if let Some(prev) = rows.last() {
            if prev.sequence.checked_add(1) != Some(sequence) {
                return Err(refuse(
                    "toolchain.trust-invalid",
                    "catalog rows must have contiguous sequences",
                ));
            }
        }
        rows.push(CatalogReleasePin {
            sequence,
            signed_at,
            commit: commit.to_string(),
            version,
            status,
            record_sha256: record_sha256.to_string(),
            core_sha256: core_sha256.to_string(),
            core_bytes,
            parts,
        });
    }
    if rows.is_empty() {
        return Err(refuse(
            "toolchain.trust-invalid",
            "catalog page has no rows",
        ));
    }
    let min_sequence = rows.first().unwrap().sequence;
    let max_sequence = rows.last().unwrap().sequence;
    if min_sequence == 0 || (min_sequence > 1) != prev_page_sha256.is_some() {
        return Err(refuse(
            "toolchain.trust-invalid",
            "catalog history must chain back to sequence 1",
        ));
    }
    if let (Some(dmin), Some(dmax)) = (declared_min, declared_max) {
        if dmin != min_sequence || dmax != max_sequence {
            return Err(refuse(
                "toolchain.trust-invalid",
                "history page min/max sequence disagrees with rows",
            ));
        }
    }
    Ok(CatalogPage {
        domain,
        channel,
        target,
        head_sequence,
        head_targets_sha256,
        min_sequence,
        max_sequence,
        issued_at,
        expires_at,
        prev_page_sha256,
        rows,
    })
}

#[cfg(unix)]
fn ensure_subdir(parent: &File, name: &str) -> Result<File> {
    match mkdirat(parent, name, Mode::from_bits_truncate(0o755)) {
        Ok(()) => {
            sync_after_replace(parent, name)?;
        }
        Err(Errno::EXIST) => {}
        Err(err) => return Err(io(err)),
    }
    directory(parent, Path::new(name))
}

#[cfg(unix)]
fn write_stage(dir: &File, bytes: &[u8]) -> Result<String> {
    let mut id = [0u8; 16];
    SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| io("cannot name catalog stage file"))?;
    let name = format!(".catalog-stage-{}", signature_hex(&id));
    let mut file = File::from(
        openat(
            dir,
            name.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_bits_truncate(0o644),
        )
        .map_err(io)?,
    );
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = unlinkat(dir, name.as_str(), AtFlags::empty());
        return Err(io(err));
    }
    Ok(name)
}

#[cfg(unix)]
fn install_immutable_file(dir: &File, name: &str, bytes: &[u8]) -> Result<()> {
    let stage = write_stage(dir, bytes)?;
    match linkat(dir, stage.as_str(), dir, name, AtFlags::empty()) {
        Ok(()) => {
            sync_after_replace(dir, name)?;
            let _ = unlinkat(dir, stage.as_str(), AtFlags::empty());
            sync_after_replace(dir, name)
        }
        Err(Errno::EXIST) => {
            let _ = unlinkat(dir, stage.as_str(), AtFlags::empty());
            let existing = read_confined_optional(
                dir,
                Path::new(name),
                PAGE_LIMIT as u64,
                "toolchain.immutable-conflict",
            )?;
            if existing.as_deref() != Some(bytes) {
                return Err(refuse(
                    "toolchain.immutable-conflict",
                    format!("immutable catalog page {name} already exists with different bytes"),
                ));
            }
            Ok(())
        }
        Err(err) => {
            let _ = unlinkat(dir, stage.as_str(), AtFlags::empty());
            Err(io(err))
        }
    }
}

#[cfg(unix)]
fn install_atomic_file(dir: &File, name: &str, bytes: &[u8]) -> Result<()> {
    let stage = write_stage(dir, bytes)?;
    if let Err(err) = renameat(dir, stage.as_str(), dir, name) {
        let _ = unlinkat(dir, stage.as_str(), AtFlags::empty());
        return Err(io(err));
    }
    sync_after_replace(dir, name)
}

/// Helper computing sha256 bytes of `targets.txt` for catalog binding.
pub fn targets_digest(targets_bytes: &[u8]) -> [u8; 32] {
    sha256_bytes(targets_bytes)
}

#[cfg(all(test, unix))]
#[path = "catalog_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "catalog_anchor_tests.rs"]
mod anchor_tests;
