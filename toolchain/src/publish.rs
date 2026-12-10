use exact_toolchain::catalog::{self, PreparedCatalog};
use exact_toolchain::local::{directory, separate, Places};
use exact_toolchain::release::{
    blob_path, commit_path, observe, read, read_at, read_blob, read_record, signature_hex,
    signed_message, staged_file, trusted_key, unix_time, verify_head, CommitRecord, ReleaseHead,
    HEAD_FILE, HEAD_LIMIT, RECORD_LIMIT,
};
use exact_toolchain::trust_publish;
use exact_toolchain::{digest, hold, Refusal, Result};
use exact_trust::FreshnessPolicy;
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustix::fs::CWD;
use std::{
    ffi::OsString,
    fs::{self, File, Permissions},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
mod backup;
mod ledger;
mod origin;
mod qualification;
mod trust_ledger;
use backup::Backup;
use ledger::Ledger;
use origin::{create_commits, look, Held, Staged};
use qualification::qualify;
use trust_ledger::TrustLedger;

fn refusal(code: &'static str, reason: impl ToString) -> Refusal {
    Refusal::new(code, reason)
}

fn io(reason: impl ToString) -> Refusal {
    refusal("toolchain.io", reason)
}

const STRAY_HEAD: &str = "remove head.json from the origin: this signer's ledger is empty and the file there does not verify under this key";
const REPAIR: &str =
    "republish the last signer ledger head with --repair-head ORIGIN PRIVATE_KEY_DER";
const LEDGER_FORK: &str = "restore the signer ledger that signed the origin's head, or retire this key and start a new stream: the origin serves a head this key signed that disagrees with the ledger's row at its sequence";
const LEDGER_BEHIND: &str = "restore a signer ledger that contains the origin head's sequence, or retire this key and start a new stream: the origin serves a head this key signed that the ledger does not hold";

const HEAD_UNREAD: &str = "the origin's head.json was not read whole and stable, so what this key signed there is not known: nothing is advised and nothing was written";

/// What is at the head's name, read once: nothing, or a regular file within the head's size
/// that was read whole and stable. Anything else is neither, since this key may have signed
/// what was there: one refusal, whatever stopped the read.
fn served(origin: &File) -> Result<Option<Vec<u8>>> {
    let path = Path::new(HEAD_FILE);
    if matches!(look(origin, path), Ok(Held::Nothing)) {
        return Ok(None);
    }
    let read = read_at(origin, path, HEAD_LIMIT, "head", "toolchain.io");
    read.map(Some)
        .map_err(|_| refusal("toolchain.io", HEAD_UNREAD))
}

/// Whether the origin's bytes are the ledger's last row. A head this key signed at a
/// sequence the ledger does not hold (past its last row, or over an empty ledger), or with
/// another message than the row at its sequence, is refused: nothing moves a stream back or
/// signs a sequence twice, and nothing adopts the origin's head.
fn agrees(served: &[u8], key: &[u8; 32], ledger: &Ledger) -> Result<bool> {
    let Ok(head) = verify_head(served, key) else {
        return Ok(false);
    };
    let row = ledger.heads.get((head.sequence as usize).wrapping_sub(1));
    if row.map(signed_message) != Some(signed_message(&head)) {
        let reason = row.map_or(LEDGER_BEHIND, |_| LEDGER_FORK);
        return Err(refusal("toolchain.ledger-behind", reason));
    }
    Ok(ledger.last() == Some(&head))
}

fn precondition(origin: &File, expected: &str, signer: &Signer, backup: &Backup) -> Result<()> {
    // Whatever is at the name and is no head of this key differs from the ledger: repair it,
    // or with no row to repair from, remove it.
    let current = served(origin)?;
    let (held, last) = (
        |bytes| agrees(bytes, &signer.trusted, &signer.ledger),
        signer.ledger.last(),
    );
    let matches = current.as_deref().map_or(Ok(last.is_none()), held)?;
    backup.confirm(signer)?;
    if !matches {
        let fix = if last.is_some() { REPAIR } else { STRAY_HEAD };
        return Err(refusal("toolchain.head-ledger-mismatch", fix));
    }
    let tag = current.as_deref().map_or_else(|| "absent".into(), digest);
    if tag != expected {
        return Err(refusal(
            "toolchain.head-conflict",
            "read the current head and retry the conditional publish",
        ));
    }
    Ok(())
}

/// The verified objects of one commit record, staged where the origin does not hold them.
struct Objects<'a> {
    origin: &'a File,
    path: PathBuf,
    record: &'a [u8],
    archives: Vec<Pending<'a>>,
}

/// Verified bytes staged for a name the origin lacks or holds with something else: the name,
/// the stage, its size, and what this run saw there: bytes it read, or an object it did not.
struct Pending<'a>(PathBuf, Staged<'a>, usize, Option<&'static str>);

impl<'a> Pending<'a> {
    fn new(origin: &'a File, held: &File, path: PathBuf, bytes: &[u8]) -> Result<Option<Self>> {
        let size = bytes.len();
        let read = || read_at(held, &path, size as u64, "immutable", "toolchain.io");
        // Other bytes are known from a size or a comparison; nothing else is said of bytes.
        let seen = match look(held, &path)? {
            Held::Nothing => None,
            Held::File(held) if held != size as u64 => Some("other bytes"),
            Held::File(_) => match read() {
                Ok(held) if held == bytes => return Ok(None),
                Ok(_) => Some("other bytes"),
                Err(_) => Some("something else"),
            },
            Held::Other => Some("something else"),
        };
        let staged = Staged::new(origin, bytes)?;
        Ok(Some(Self(path, staged, size, seen)))
    }

    /// The operator is told of each object this run saw holding something else. One planted
    /// between that look and the rename is replaced without a line.
    fn install(self, directory: &File, shown: &str) -> Result<()> {
        let Self(path, staged, size, seen) = self;
        observe("write", "immutable", size);
        staged.install(directory, &path)?;
        if let Some(seen) = seen {
            println!("Replaced {shown}{}: the origin held {seen}", path.display());
        }
        Ok(())
    }
}

/// Verifies each archive against the authenticated record, size first, from the pack when
/// one is given and from the origin otherwise. Nothing under a published name changes here.
fn prepare<'a>(
    origin: &'a File,
    pack: Option<&File>,
    record: &'a [u8],
    parsed: &CommitRecord,
) -> Result<Objects<'a>> {
    let mut archives = Vec::new();
    let fetch = |hash: &str, size| read_blob(pack.unwrap_or(origin), hash, Some(size));
    parsed.verify_archives(fetch, |archive| {
        let name = blob_path(&archive.hash);
        if pack.is_some() {
            archives.extend(Pending::new(origin, origin, name, &archive.bytes)?);
        }
        Ok(())
    })?;
    Ok(Objects {
        origin,
        path: commit_path(&parsed.commit)?,
        record,
        archives,
    })
}

impl Objects<'_> {
    /// A missing or changed object is replaced by its verified bytes.
    fn install(self) -> Result<()> {
        let commits = create_commits(self.origin)?;
        let record = Pending::new(self.origin, &commits, self.path, self.record)?;
        for archive in self.archives {
            archive.install(self.origin, "")?;
        }
        if let Some(record) = record {
            record.install(&commits, "commits/")?;
        }
        commits.sync_all().map_err(io)?;
        self.origin.sync_all().map_err(io)
    }
}

/// The last ledger row is durable. A signed head is written under the origin only against
/// one, and only the ledger's append and the signer's settling make one.
struct Durable;

fn expose(origin: &File, head: &[u8], _row: Durable) -> Result<()> {
    observe("write", "head", head.len());
    let path = Path::new(HEAD_FILE);
    let odd = matches!(look(origin, path)?, Held::Other);
    Staged::new(origin, head)?.replace(path)?;
    if odd {
        println!("Replaced {HEAD_FILE}: the origin held something else");
    }
    Ok(())
}

fn sync(path: &Path) -> Result<()> {
    observe("sync", &path.to_string_lossy(), 1);
    let file = File::open(path).map_err(io)?;
    file.sync_all().map_err(io)
}

struct Signer {
    directory: File,
    path: PathBuf,
    records: PathBuf,
    trust_path: PathBuf,
    key: Ed25519KeyPair,
    trusted: [u8; 32],
    ledger: Ledger,
    trust_ledger: TrustLedger,
}

impl Signer {
    fn record_path(&self, hash: &str) -> PathBuf {
        self.records.join(format!("{hash}.json"))
    }

    /// The record a ledger row signed, from the signer's own copy.
    fn record(&self, row: &ReleaseHead) -> Result<Vec<u8>> {
        let path = self.record_path(&row.record_sha256);
        let lost = || {
            format!("restore {} from the backup kept with the signer ledger, or publish the commit's pack again", path.display())
        };
        read(&path, RECORD_LIMIT, "signer record", "toolchain.io")
            .ok()
            .filter(|bytes| digest(bytes) == row.record_sha256)
            .ok_or_else(|| refusal("toolchain.signer-record", lost()))
    }

    /// A copy found equal is synced like a new one: a stopped attempt may have left it.
    fn keep(&self, hash: &str, record: &[u8]) -> Result<()> {
        let path = self.record_path(hash);
        if !fs::read(&path).is_ok_and(|kept| kept == record) {
            fs::create_dir_all(&self.records).map_err(io)?;
            staged_file(&self.records, record, Permissions::from_mode(0o600))?
                .persist(&path)
                .map_err(io)?;
        }
        self.settle(&path).map(|_| ())
    }

    /// Syncs a signer file and the names it is reached by: a stopped publisher may have
    /// left any of them visible and not durable.
    fn settle(&self, file: &Path) -> Result<Durable> {
        let home = self.path.parent().expect("the ledger has a directory");
        [file, &self.records, home].into_iter().try_for_each(sync)?;
        Ok(Durable)
    }
}

/// Resolves the origin, the signer's directory and the others, refusing any that overlap.
fn places(origin: &Path, key: &Path, others: &[Option<&Path>]) -> Result<(PathBuf, Places)> {
    let key = fs::canonicalize(key).map_err(io)?;
    let key_dir = key
        .parent()
        .ok_or_else(|| io("signing key needs a directory"))?;
    let mut directories = vec![origin, key_dir];
    directories.extend(others.iter().flatten());
    let places = separate(&directories, None)?;
    Ok((key, places))
}

/// Locks the signer's directory, then the origin, through the paths that were checked.
fn open_signer(places: &Places, key: &Path) -> Result<(Signer, File)> {
    let root = directory(CWD, places.path(0))?;
    let signer = load_signer(places.path(1), key)?;
    root.lock().map_err(io)?;
    Ok((signer, root))
}

fn load_signer(key_dir: &Path, key: &Path) -> Result<Signer> {
    let signer_lock = File::open(key_dir).map_err(io)?;
    signer_lock.lock().map_err(io)?;
    let mut name: OsString = key
        .file_name()
        .ok_or_else(|| io("name the signing key file"))?
        .into();
    let mut records = name.clone();
    let mut trust_name = name.clone();
    name.push(".ledger");
    records.push(".records");
    trust_name.push(".trust");
    let ledger_path = key_dir.join(name);
    let trust_path = key_dir.join(&trust_name);
    let trusted = trusted_key()?;
    let key_bytes = read(key, 4096, "signing key", "toolchain.key-unavailable")?;
    let key = Ed25519KeyPair::from_pkcs8_maybe_unchecked(&key_bytes).map_err(|_| {
        refusal(
            "toolchain.key-unavailable",
            "use an Ed25519 PKCS#8 private key",
        )
    })?;
    if key.public_key().as_ref() != trusted {
        return Err(refusal(
            "toolchain.key-mismatch",
            "use the private key that matches the pinned public key",
        ));
    }
    let ledger = Ledger::load(&ledger_path, &trusted)?;
    let trust_ledger = TrustLedger::load(&signer_lock, Path::new(&trust_name), &trusted)?;
    Ok(Signer {
        directory: signer_lock,
        path: ledger_path,
        records: key_dir.join(records),
        trust_path,
        key,
        trusted,
        ledger,
        trust_ledger,
    })
}

struct TrustBridgeArgs<'a> {
    root_path: &'a Path,
    targets_key_path: &'a Path,
    timestamp_key_path: &'a Path,
}

fn prepare_trust_bridge(
    origin_lock: &File,
    head: &ReleaseHead,
    record_len: u64,
    now: u64,
    bridge: &TrustBridgeArgs<'_>,
    signer_floor: Option<&trust_publish::OriginCheckpoint>,
    allow_behind_signer: bool,
) -> Result<trust_publish::PreparedOriginTrust> {
    let root_bytes = read(
        bridge.root_path,
        exact_trust::ROOT_LIMIT as u64,
        "trust root",
        "toolchain.trust-refused",
    )?;
    // Recover the persisted timestamp time floor BEFORE root verification so a
    // backward wall-clock jump after bridging an older legacy head with a newly
    // issued root cannot reject the root before reading the persisted floor.
    let (_, _parsed_root) = exact_trust::parse_root(&root_bytes).map_err(|e| {
        refusal(
            "toolchain.trust-refused",
            format!("trust root invalid: {e}"),
        )
    })?;
    let bridge_now = now.max(head.signed_at);
    let floor = trust_publish::origin_floor_state_with_signer(
        origin_lock,
        &root_bytes,
        head.sequence,
        bridge_now,
        signer_floor,
        allow_behind_signer,
    )?;
    let root_meta = exact_trust::verify_root_self_signature(
        &root_bytes,
        Some(floor.effective_now),
        &exact_trust::RingEd25519Verifier,
        exact_trust::VerifierPolicy::default(),
    )
    .map_err(|e| {
        refusal(
            "toolchain.trust-refused",
            format!("trust root invalid: {e}"),
        )
    })?;
    let targets_key = load_ed25519_key(bridge.targets_key_path)?;
    let timestamp_key = load_ed25519_key(bridge.timestamp_key_path)?;
    let (targets_bytes, timestamp_bytes) = trust_publish::sign_targets_and_timestamp_with_options(
        &root_bytes,
        head,
        record_len,
        None,
        floor.next_timestamp_seq,
        floor.effective_now,
        &[&targets_key],
        &[&timestamp_key],
        allow_behind_signer,
    )?;
    let checkpoint_bytes = trust_publish::sign_origin_checkpoint_with_options(
        &root_bytes,
        &targets_bytes,
        timestamp_bytes.as_deref(),
        floor.prior_timestamp_seq_floor,
        floor.effective_now,
        &[&targets_key],
        allow_behind_signer,
    )?;
    trust_publish::PreparedOriginTrust::prepare_with_signer(
        origin_lock,
        root_meta.version,
        root_bytes,
        &targets_bytes,
        timestamp_bytes.as_deref(),
        &checkpoint_bytes,
        signer_floor,
        allow_behind_signer,
    )
}

fn publish(
    pack: Option<&Path>,
    qualifications: &Path,
    origin: &Path,
    commit: &str,
    expected: &str,
    key: &Path,
    bridge: Option<&TrustBridgeArgs<'_>>,
) -> Result<ReleaseHead> {
    let path = commit_path(commit)?;
    let (key, places) = places(origin, key, &[Some(qualifications), pack])?;
    let qualified = qualify(places.path(2), &path, commit)?;
    let (mut signer, lock) = open_signer(&places, &key)?;
    let backup = Backup::configured(&signer)?;
    precondition(&lock, expected, &signer, &backup)?;
    let last = signer.ledger.last();
    let sequence = signer.ledger.next_sequence()?;
    let known = signer.ledger.recorded(commit);
    let pack = pack.map(|_| directory(CWD, places.path(3))).transpose()?;
    let record = match (&pack, known) {
        (Some(pack), _) => read_record(pack, &path)?,
        (None, Some(row)) => signer.record(row)?,
        (None, None) => {
            return Err(refusal(
                "toolchain.withdrawal-unauthenticated",
                "this signer never published that commit: publish its trusted pack",
            ))
        }
    };
    let record_hash = digest(&record);
    if known.is_some_and(|row| row.record_sha256 != record_hash) {
        return Err(refusal(
            "toolchain.immutable-conflict",
            "this commit already has a signed record with other bytes",
        ));
    }
    if qualified.record_sha256 != record_hash {
        return Err(refusal(
            "toolchain.qualification-record",
            format!("{commit}: supply the pack whose commit record the hourly qualification names"),
        ));
    }
    let parsed = CommitRecord::parse(&record, commit, last.map(|head| head.target.as_str()))?;
    if parsed.tree() != Some(qualified.tree.as_str()) {
        return Err(refusal(
            "toolchain.qualification-revision",
            format!("{commit}: supply hourly evidence for the Git tree recorded in the pack"),
        ));
    }
    let objects = prepare(&lock, pack.as_ref(), &record, &parsed)?;
    // Refuse plain publication once an origin or signer has adopted dual-published
    // trust metadata so head.json can never silently split ahead of trust/.
    let origin_has_trust = trust_publish::origin_has_trust_metadata(&lock)?;
    if bridge.is_none() && (origin_has_trust || signer.trust_ledger.floor().is_some()) {
        return Err(refusal(
            "toolchain.trust-refused",
            "origin or signer already publishes trust metadata; pass --trust-bridge ROOT TARGETS_KEY TIMESTAMP_KEY",
        ));
    }
    if bridge.is_some() && origin_has_trust && signer.trust_ledger.floor().is_none() {
        return Err(refusal(
            "toolchain.ledger-behind",
            "restore the signer trust floor from its trusted backup; origin already holds trust metadata",
        ));
    }
    // A clock that once ran ahead does not lock the signer out: time repeats, never goes back.
    // Incorporate any authenticated origin/root trust time floor before signing `head` so
    // backward-clock recovery after exposing a successor root issues non-expired targets.
    let now = unix_time()?;
    let mut signed_at = last.map_or(now, |last| now.max(last.signed_at));
    if let Some(sf) = signer.trust_ledger.floor() {
        signed_at = signed_at.max(sf.time_floor);
    }
    if let Some(b) = bridge {
        let root_bytes = read(
            b.root_path,
            exact_trust::ROOT_LIMIT as u64,
            "trust root",
            "toolchain.trust-refused",
        )?;
        let floor = trust_publish::origin_floor_state_with_signer(
            &lock,
            &root_bytes,
            sequence,
            signed_at,
            signer.trust_ledger.floor(),
            false,
        )?;
        signed_at = signed_at.max(floor.effective_now);
    }
    if signed_at > now {
        eprintln!("Warning: the signer's clock reads {now}, earlier than the persisted floor {signed_at}; signing {signed_at}");
    }
    let mut head = ReleaseHead {
        sequence,
        signed_at,
        target: parsed.target().into(),
        commit: commit.into(),
        record_sha256: record_hash,
        core_sha256: parsed.core_hash().into(),
        signature: String::new(),
    };
    head.signature = signature_hex(signer.key.sign(signed_message(&head).as_bytes()).as_ref());
    let bytes = serde_json::to_vec(&head).map_err(io)?;
    verify_head(&bytes, &signer.trusted)?;
    if bytes.len() as u64 > HEAD_LIMIT {
        return Err(refusal(
            "toolchain.head-invalid",
            "keep the signed head within 512 bytes",
        ));
    }
    // Prepare and self-verify dual-published trust metadata BEFORE mutating the
    // ledger or exposing head.json, while holding both signer and origin locks.
    let prepared_trust = bridge
        .map(|b| {
            let trust = prepare_trust_bridge(
                &lock,
                &head,
                record.len() as u64,
                signed_at,
                b,
                signer.trust_ledger.floor(),
                false,
            )?;
            let catalog = prepare_catalog_bridge(&signer, Some(&head), &record, &trust, b)?;
            Ok::<_, Refusal>((trust, catalog))
        })
        .transpose()?;
    signer.keep(&head.record_sha256, &record)?;
    objects.install()?;
    places.confirm()?;
    // No signed head exists outside the signer's directory before its ledger row is durable.
    let durable = signer
        .ledger
        .append(&signer.path, &signer.directory, &bytes)?;
    if let Some((trust, catalog)) = prepared_trust {
        // Persist the signer-local monotonic trust floor BEFORE running backup and
        // exposing new trust metadata on the origin so backups always include `<key>.trust`.
        signer.trust_ledger.commit(
            &signer.trust_path,
            &signer.directory,
            &signer.key,
            &signer.trusted,
            trust.checkpoint(),
        )?;
        backup.run(&signer)?;
        trust.install(&lock)?;
        catalog.install(&lock)?;
    } else {
        backup.run(&signer)?;
    }
    expose(&lock, &bytes, durable)?;
    Ok(head)
}

/// Restores the last ledger row's head (and optional dual-published trust metadata)
/// after authenticating the objects it names, under both signer and origin locks.
fn repair(
    origin: &Path,
    key: &Path,
    pack: Option<&Path>,
    bridge: Option<&TrustBridgeArgs<'_>>,
) -> Result<ReleaseHead> {
    let (key, places) = places(origin, key, &[pack])?;
    let (mut signer, lock) = open_signer(&places, &key)?;
    let last = signer.ledger.last();
    if let Some(bytes) = served(&lock)? {
        agrees(&bytes, &signer.trusted, &signer.ledger)?;
    }
    let mut head = last
        .ok_or_else(|| {
            refusal(
                "toolchain.ledger-empty",
                "publish a trusted pack before repairing the head",
            )
        })?
        .clone();
    let backup = Backup::configured(&signer)?;
    backup.confirm(&signer)?;
    let record = signer.record(&head)?;
    // The row may be one whose rename a stopped publisher never made durable.
    let durable = signer.settle(&signer.path)?;
    let pack = pack.map(|_| directory(CWD, places.path(2))).transpose()?;
    let parsed = CommitRecord::parse(&record, &head.commit, Some(&head.target))?;
    let now = unix_time()?;
    let origin_has_trust = trust_publish::origin_has_trust_metadata(&lock)?;
    if origin_has_trust && signer.trust_ledger.floor().is_none() {
        return Err(refusal(
            "toolchain.ledger-behind",
            "restore the signer trust floor from its trusted backup; origin already holds trust metadata",
        ));
    }
    if bridge.is_none() {
        trust_publish::require_origin_trust_matches_head_with_signer(
            &lock,
            &head,
            signer.trust_ledger.floor(),
        )?;
    }
    let mut append_head = false;
    let prepared_trust = match bridge {
        Some(b) => match prepare_trust_bridge(
            &lock,
            &head,
            record.len() as u64,
            now,
            b,
            signer.trust_ledger.floor(),
            true,
        ) {
            Ok(trust) => Some(trust),
            Err(err) if err.code == "toolchain.immutable-conflict" => {
                let root_bytes = read(
                    b.root_path,
                    exact_trust::ROOT_LIMIT as u64,
                    "trust root",
                    "toolchain.trust-refused",
                )?;
                let (_, root_meta) = exact_trust::parse_root(&root_bytes).map_err(|e| {
                    refusal(
                        "toolchain.trust-refused",
                        format!("trust root invalid: {e}"),
                    )
                })?;
                let rotated_past_floor = signer
                    .trust_ledger
                    .floor()
                    .is_some_and(|sf| root_meta.version > sf.root_version);
                if !rotated_past_floor {
                    return Err(err);
                }
                // A targets-key or validity-policy rotation across roots prevents
                // re-signing the committed sequence under the new root without
                // same-sequence equivocation; supersede cleanly at sequence + 1.
                let next_seq = signer.ledger.next_sequence()?;
                let floor = trust_publish::origin_floor_state_with_signer(
                    &lock,
                    &root_bytes,
                    next_seq,
                    now.max(head.signed_at),
                    signer.trust_ledger.floor(),
                    true,
                )?;
                let signed_at = now.max(head.signed_at).max(floor.effective_now);
                let mut next_head = ReleaseHead {
                    sequence: next_seq,
                    signed_at,
                    target: head.target.clone(),
                    commit: head.commit.clone(),
                    record_sha256: head.record_sha256.clone(),
                    core_sha256: head.core_sha256.clone(),
                    signature: String::new(),
                };
                next_head.signature = signature_hex(
                    signer
                        .key
                        .sign(signed_message(&next_head).as_bytes())
                        .as_ref(),
                );
                let next_bytes = serde_json::to_vec(&next_head).map_err(io)?;
                verify_head(&next_bytes, &signer.trusted)?;
                if next_bytes.len() as u64 > HEAD_LIMIT {
                    return Err(refusal(
                        "toolchain.head-invalid",
                        "keep the signed head within 512 bytes",
                    ));
                }
                let trust = prepare_trust_bridge(
                    &lock,
                    &next_head,
                    record.len() as u64,
                    signed_at,
                    b,
                    signer.trust_ledger.floor(),
                    true,
                )?;
                head = next_head;
                append_head = true;
                Some(trust)
            }
            Err(err) => return Err(err),
        },
        None => None,
    };
    prepare(&lock, pack.as_ref(), &record, &parsed)?.install()?;
    hold("head");
    places.confirm()?;
    let bytes = serde_json::to_vec(&head).map_err(io)?;
    let durable = if append_head {
        signer
            .ledger
            .append(&signer.path, &signer.directory, &bytes)?
    } else {
        durable
    };
    if let Some(trust) = prepared_trust {
        let catalog = bridge
            .map(|b| prepare_catalog_bridge(&signer, None, &record, &trust, b))
            .transpose()?;
        signer.trust_ledger.commit(
            &signer.trust_path,
            &signer.directory,
            &signer.key,
            &signer.trusted,
            trust.checkpoint(),
        )?;
        backup.run(&signer)?;
        trust.install(&lock)?;
        if let Some(catalog) = catalog {
            catalog.install(&lock)?;
        }
    }
    expose(&lock, &bytes, durable)?;
    Ok(head)
}

fn prepare_catalog_bridge(
    signer: &Signer,
    pending_head: Option<&ReleaseHead>,
    current_record: &[u8],
    trust: &trust_publish::PreparedOriginTrust,
    bridge: &TrustBridgeArgs<'_>,
) -> Result<PreparedCatalog> {
    let root_bytes = read(
        bridge.root_path,
        exact_trust::ROOT_LIMIT as u64,
        "trust root",
        "toolchain.trust-refused",
    )?;
    let (_, root_meta) = exact_trust::parse_root(&root_bytes).map_err(|e| {
        refusal(
            "toolchain.trust-refused",
            format!("trust root invalid: {e}"),
        )
    })?;
    let targets_key = load_ed25519_key(bridge.targets_key_path)?;
    let mut heads = signer.ledger.heads.clone();
    if let Some(head) = pending_head {
        heads.push(head.clone());
    }
    let current_hash = digest(current_record);
    let rows = catalog::derive_rows(&heads, |h| {
        if h.record_sha256 == current_hash {
            Ok(current_record.to_vec())
        } else {
            signer.record(h)
        }
    })?;
    catalog::build_signed_catalog(&rows, &root_meta, trust.targets_bytes(), &[&targets_key])
}

fn load_ed25519_key(path: &Path) -> Result<Ed25519KeyPair> {
    let bytes = read(path, 4096, "signing key", "toolchain.key-unavailable")?;
    Ed25519KeyPair::from_pkcs8_maybe_unchecked(&bytes).map_err(|_| {
        refusal(
            "toolchain.key-unavailable",
            "use an Ed25519 PKCS#8 private key",
        )
    })
}

fn parse_positive_canonical_u64(raw: &str, label: &str) -> Result<u64> {
    if raw.is_empty() || raw.starts_with('0') || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(refusal("toolchain.usage", format!("invalid {label}")));
    }
    let val = raw
        .parse::<u64>()
        .map_err(|_| refusal("toolchain.usage", format!("invalid {label}")))?;
    if val == 0 {
        return Err(refusal("toolchain.usage", format!("invalid {label}")));
    }
    Ok(val)
}

fn parse_freshness(raw: &str) -> Result<FreshnessPolicy> {
    if let Some(secs) = raw.strip_prefix("automated:") {
        let max_age_secs = parse_positive_canonical_u64(secs, "automated freshness seconds")?;
        return Ok(FreshnessPolicy::Automated { max_age_secs });
    }
    if let Some(secs) = raw.strip_prefix("signed-head:") {
        let max_age_secs = parse_positive_canonical_u64(secs, "signed-head freshness seconds")?;
        return Ok(FreshnessPolicy::SignedHead { max_age_secs });
    }
    Err(refusal(
        "toolchain.usage",
        "freshness must be automated:<secs> or signed-head:<secs>",
    ))
}

/// Normalizes `.` components against the current working directory without
/// following symlinks, unconditionally rejecting `..` and prefix segments so
/// lexical normalization can never diverge from confined `O_NOFOLLOW` opens.
fn normalized_target_path(path: &Path) -> Result<PathBuf> {
    if path.components().any(|c| {
        matches!(
            c,
            std::path::Component::ParentDir | std::path::Component::Prefix(_)
        )
    }) {
        return Err(refusal(
            "toolchain.origin-invalid",
            format!(
                "path must not contain parent or prefix segments: {}",
                path.display()
            ),
        ));
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_err(io)?.join(path)
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        if comp != std::path::Component::CurDir {
            out.push(comp.as_os_str());
        }
    }
    Ok(out)
}

fn is_trust_subdir_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(trust_publish::TRUST_SUBDIR))
}

fn trust_init(
    out_dir: &Path,
    domain: &str,
    channel: &str,
    root_key_path: &Path,
    targets_key_path: &Path,
    timestamp_key_path: &Path,
    freshness: FreshnessPolicy,
) -> Result<String> {
    let normalized = normalized_target_path(out_dir)?;
    if is_trust_subdir_name(&normalized) {
        return Err(refusal(
            "toolchain.trust-refused",
            "initialize root v1 in a separate staging directory (not an origin 'trust' directory) and adopt it on the origin via --trust-bridge",
        ));
    }
    let root_key = load_ed25519_key(root_key_path)?;
    let targets_key = load_ed25519_key(targets_key_path)?;
    let timestamp_key = load_ed25519_key(timestamp_key_path)?;
    let t_pub: [u8; 32] = targets_key
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| refusal("toolchain.key-unavailable", "invalid Ed25519 public key"))?;
    let s_pub: [u8; 32] = timestamp_key
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| refusal("toolchain.key-unavailable", "invalid Ed25519 public key"))?;
    let now = unix_time()?;
    let expires_at = now.saturating_add(365 * 86_400);
    let max_targets_validity = match freshness {
        FreshnessPolicy::Automated { .. } => 30 * 86_400,
        FreshnessPolicy::SignedHead { max_age_secs } => max_age_secs,
    };
    let root_bytes = trust_publish::init_root(
        domain,
        channel,
        freshness,
        max_targets_validity,
        now,
        expires_at,
        &[&root_key],
        &[t_pub],
        &[s_pub],
        1,
        1,
        1,
    )?;
    let dir_fd = trust_publish::ensure_directory_confined(out_dir)?;
    dir_fd.lock().map_err(io)?;
    trust_publish::write_or_sync_root_at(&dir_fd, 1, &root_bytes, None, now)?;
    Ok(format!(
        "Initialized trust root v1 in {}",
        out_dir.display()
    ))
}

fn trust_rotate_root(
    trust_dir: &Path,
    prev_root_path: &Path,
    old_root_key_path: &Path,
    new_root_key_path: &Path,
    targets_key_path: &Path,
    timestamp_key_path: &Path,
    freshness: Option<FreshnessPolicy>,
) -> Result<String> {
    let prev_bytes = read(
        prev_root_path,
        exact_trust::ROOT_LIMIT as u64,
        "previous root",
        "toolchain.trust-refused",
    )?;
    let old_key = load_ed25519_key(old_root_key_path)?;
    let new_key = load_ed25519_key(new_root_key_path)?;
    let targets_key = load_ed25519_key(targets_key_path)?;
    let timestamp_key = load_ed25519_key(timestamp_key_path)?;
    let t_pub: [u8; 32] = targets_key
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| refusal("toolchain.key-unavailable", "invalid Ed25519 public key"))?;
    let s_pub: [u8; 32] = timestamp_key
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| refusal("toolchain.key-unavailable", "invalid Ed25519 public key"))?;
    let now = unix_time()?;
    let prev_meta = trust_publish::verify_prior_root_self_signed(&prev_bytes)?;
    let next_version = prev_meta
        .version
        .checked_add(1)
        .ok_or_else(|| refusal("toolchain.trust-refused", "root version overflow"))?;
    // When rotating directly inside a live `<origin>/trust` directory (including
    // `.`, `trust/.`, or case-folded names on case-insensitive volumes), lock the
    // parent origin first (matching publish/repair lock order) and require an
    // authenticated `head.json` matching live `trust/targets.txt` before
    // exposing the new root.
    let normalized_trust = normalized_target_path(trust_dir)?;
    let (origin_lock, dir_fd) = if is_trust_subdir_name(&normalized_trust) {
        let parent = normalized_trust
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("/"));
        let leaf = normalized_trust.file_name().ok_or_else(|| {
            refusal(
                "toolchain.origin-invalid",
                "trust path needs a directory name",
            )
        })?;
        let origin_fd = trust_publish::open_existing_directory_confined(parent)?;
        origin_fd.lock().map_err(io)?;
        // Open the live trust leaf strictly relative to the locked parent fd
        // with `O_DIRECTORY | O_NOFOLLOW` and zero `mkdirat` so rotation never
        // diverges from the guarded origin and never creates `<origin>/Trust`.
        let dir_fd = directory(&origin_fd, Path::new(leaf)).map_err(|_| {
            refusal(
                "toolchain.trust-refused",
                format!(
                    "cannot expose root.{next_version}.txt: live origin trust directory is missing; run --repair-head --trust-bridge first"
                ),
            )
        })?;
        (Some(origin_fd), dir_fd)
    } else {
        (None, trust_publish::ensure_directory_confined(trust_dir)?)
    };
    dir_fd.lock().map_err(io)?;
    let mut require_migrated = false;
    if let Some(origin_fd) = origin_lock.as_ref() {
        require_migrated = true;
        let head_bytes = served(origin_fd)?;
        let targets_bytes = exact_toolchain::local::read_confined_optional(
            &dir_fd,
            Path::new(trust_publish::TARGETS_FILE),
            exact_trust::TARGETS_LIMIT as u64,
            "toolchain.trust-refused",
        )?;
        let targets_bytes = targets_bytes.ok_or_else(|| {
            refusal(
                "toolchain.trust-refused",
                format!(
                    "cannot expose root.{next_version}.txt while origin is missing {}; run --repair-head --trust-bridge first",
                    trust_publish::TARGETS_FILE
                ),
            )
        })?;
        let head_bytes = head_bytes.ok_or_else(|| {
            refusal(
                "toolchain.trust-refused",
                format!(
                    "cannot expose root.{next_version}.txt while origin {HEAD_FILE} is absent; run --repair-head first"
                ),
            )
        })?;
        let pinned_key = trusted_key()?;
        let head = verify_head(&head_bytes, &pinned_key)?;
        if !trust_publish::verify_targets_against_root(&targets_bytes, &prev_meta) {
            return Err(refusal(
                "toolchain.trust-refused",
                format!(
                    "cannot expose root.{next_version}.txt while {} does not verify under root v{}; run --repair-head --trust-bridge first",
                    trust_publish::TARGETS_FILE, prev_meta.version
                ),
            ));
        }
        let (_, targets_meta) = exact_trust::parse_targets(&targets_bytes).map_err(|e| {
            refusal(
                "toolchain.trust-refused",
                format!("origin {} invalid: {e}", trust_publish::TARGETS_FILE),
            )
        })?;
        exact_toolchain::trust_bridge::verify_head_against_targets(&head, &targets_meta).map_err(
            |_| {
                refusal(
                    "toolchain.trust-refused",
                    format!(
                        "cannot expose root.{next_version}.txt while origin {HEAD_FILE} does not match live {}; run --repair-head first",
                        trust_publish::TARGETS_FILE
                    ),
                )
            },
        )?;
    }
    let effective_now = trust_publish::root_dir_time_floor_at(
        &dir_fd,
        next_version,
        Some(&prev_bytes),
        now.max(prev_meta.issued_at),
    )?;
    if effective_now > now {
        eprintln!(
            "Warning: the signer's clock reads {now}, earlier than the persisted root floor {effective_now}; signing {effective_now}"
        );
    }
    let expires_at = effective_now.saturating_add(365 * 86_400);
    let (next_freshness, max_targets_validity) = match freshness {
        Some(policy) => (
            policy,
            match policy {
                FreshnessPolicy::Automated { .. } => 30 * 86_400,
                FreshnessPolicy::SignedHead { max_age_secs } => max_age_secs,
            },
        ),
        None => (prev_meta.freshness, prev_meta.max_targets_validity),
    };
    let next_bytes = trust_publish::rotate_root(
        &prev_bytes,
        effective_now,
        expires_at,
        next_freshness,
        max_targets_validity,
        &[&old_key],
        &[&new_key],
        &[t_pub],
        &[s_pub],
        1,
        1,
        1,
    )?;
    trust_publish::write_or_sync_root_at_with_options(
        &dir_fd,
        next_version,
        &next_bytes,
        Some(&prev_bytes),
        effective_now,
        require_migrated,
    )?;
    Ok(format!(
        "Rotated trust root to v{next_version} in {}",
        trust_dir.display()
    ))
}

fn run() -> Result<String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run_args(&args)
}

fn run_args(args: &[String]) -> Result<String> {
    match args {
        [flag, out_dir, domain, channel, root_k, targets_k, ts_k] if flag == "--trust-init" => {
            trust_init(
                out_dir.as_ref(),
                domain,
                channel,
                root_k.as_ref(),
                targets_k.as_ref(),
                ts_k.as_ref(),
                FreshnessPolicy::Automated {
                    max_age_secs: 86_400,
                },
            )
        }
        [flag, out_dir, domain, channel, root_k, targets_k, ts_k, freshness]
            if flag == "--trust-init" =>
        {
            trust_init(
                out_dir.as_ref(),
                domain,
                channel,
                root_k.as_ref(),
                targets_k.as_ref(),
                ts_k.as_ref(),
                parse_freshness(freshness)?,
            )
        }
        [flag, trust_dir, prev_root, old_k, new_k, targets_k, ts_k]
            if flag == "--trust-rotate-root" =>
        {
            trust_rotate_root(
                trust_dir.as_ref(),
                prev_root.as_ref(),
                old_k.as_ref(),
                new_k.as_ref(),
                targets_k.as_ref(),
                ts_k.as_ref(),
                None,
            )
        }
        [flag, trust_dir, prev_root, old_k, new_k, targets_k, ts_k, freshness]
            if flag == "--trust-rotate-root" =>
        {
            trust_rotate_root(
                trust_dir.as_ref(),
                prev_root.as_ref(),
                old_k.as_ref(),
                new_k.as_ref(),
                targets_k.as_ref(),
                ts_k.as_ref(),
                Some(parse_freshness(freshness)?),
            )
        }
        [flag, key] if flag == "--backup" => {
            let key = fs::canonicalize(key).map_err(io)?;
            let home = key
                .parent()
                .ok_or_else(|| io("signing key needs a directory"))?;
            let signer = load_signer(home, &key)?;
            let head = signer.ledger.last().ok_or_else(|| {
                refusal(
                    "toolchain.ledger-empty",
                    "publish a trusted pack before retrying its backup",
                )
            })?;
            let backup = Backup::configured(&signer)?;
            backup.covered(&signer)?;
            signer.record(head)?;
            signer.settle(&signer.path)?;
            backup.run(&signer)?;
            Ok(format!(
                "Backed up the signer ledger at sequence {}",
                head.sequence
            ))
        }
        [flag, origin, key, pack @ ..]
            if flag == "--repair-head"
                && pack.len() <= 1
                && !pack.first().is_some_and(|p| p == "--trust-bridge") =>
        {
            repair(
                origin.as_ref(),
                key.as_ref(),
                pack.first().map(Path::new),
                None,
            )
            .map(published)
        }
        [flag, origin, key, bflag, root_path, targets_k, ts_k]
            if flag == "--repair-head" && bflag == "--trust-bridge" =>
        {
            let bridge = TrustBridgeArgs {
                root_path: root_path.as_ref(),
                targets_key_path: targets_k.as_ref(),
                timestamp_key_path: ts_k.as_ref(),
            };
            repair(origin.as_ref(), key.as_ref(), None, Some(&bridge)).map(published)
        }
        [flag, origin, key, pack, bflag, root_path, targets_k, ts_k]
            if flag == "--repair-head" && bflag == "--trust-bridge" =>
        {
            let bridge = TrustBridgeArgs {
                root_path: root_path.as_ref(),
                targets_key_path: targets_k.as_ref(),
                timestamp_key_path: ts_k.as_ref(),
            };
            repair(
                origin.as_ref(),
                key.as_ref(),
                Some(Path::new(pack)),
                Some(&bridge),
            )
            .map(published)
        }
        [pack, qualifications, origin, commit, expected, private] => publish(
            (pack != "--withdraw").then(|| Path::new(pack)),
            qualifications.as_ref(),
            origin.as_ref(),
            commit,
            expected,
            private.as_ref(),
            None,
        )
        .map(published),
        [pack, qualifications, origin, commit, expected, private, flag, root_path, targets_k, ts_k]
            if flag == "--trust-bridge" =>
        {
            let bridge = TrustBridgeArgs {
                root_path: root_path.as_ref(),
                targets_key_path: targets_k.as_ref(),
                timestamp_key_path: ts_k.as_ref(),
            };
            publish(
                (pack != "--withdraw").then(|| Path::new(pack)),
                qualifications.as_ref(),
                origin.as_ref(),
                commit,
                expected,
                private.as_ref(),
                Some(&bridge),
            )
            .map(published)
        }
        _ => Err(refusal(
            "toolchain.usage",
            "use PACK_OR_--withdraw QUALIFICATIONS ORIGIN COMMIT HEAD_SHA256_OR_ABSENT PRIVATE_KEY_DER [--trust-bridge ROOT TARGETS_KEY TIMESTAMP_KEY], --repair-head ORIGIN PRIVATE_KEY_DER [PACK] [--trust-bridge ROOT TARGETS_KEY TIMESTAMP_KEY], --backup PRIVATE_KEY_DER, --trust-init ..., or --trust-rotate-root ...",
        )),
    }
}

fn published(head: ReleaseHead) -> String {
    format!("Published {} at sequence {}", head.commit, head.sequence)
}

fn main() {
    match run() {
        Ok(message) => println!("{message}"),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(3);
        }
    }
}

#[cfg(test)]
#[path = "publish_tests.rs"]
mod tests;
