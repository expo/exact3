use exact_toolchain::local::{directory, read_confined_optional, separate, Places};
use exact_toolchain::release::{
    blob_path, commit_path, observe, read, read_at, read_blob, read_record, staged_file, unix_time,
    CommitRecord, ReleaseTarget, RECORD_LIMIT,
};
use exact_toolchain::trust_publish;
use exact_toolchain::{digest, hold, Refusal, Result};
use exact_trust::{FreshnessPolicy, TARGETS_LIMIT};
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
use ledger::{Ledger, LedgerEntry};
use origin::{create_commits, look, Held, Staged};
use qualification::qualify;
use trust_ledger::TrustLedger;

fn refusal(code: &'static str, reason: impl ToString) -> Refusal {
    Refusal::new(code, reason)
}

fn io(reason: impl ToString) -> Refusal {
    refusal("toolchain.io", reason)
}

const REPAIR: &str =
    "republish the last signer ledger release with --repair-head ORIGIN ROOT TARGETS_KEY TIMESTAMP_KEY";

fn served_targets(origin: &File) -> Result<Option<Vec<u8>>> {
    let trust_path = Path::new(trust_publish::TRUST_SUBDIR).join(trust_publish::TARGETS_FILE);
    read_confined_optional(
        origin,
        &trust_path,
        TARGETS_LIMIT as u64,
        "toolchain.trust-refused",
    )
}

fn precondition(origin: &File, expected: &str, signer: &Signer, backup: &Backup) -> Result<()> {
    let current = served_targets(origin)?;
    backup.confirm(signer)?;
    let last = signer.ledger.last();
    let matches = match (current.as_deref(), last) {
        (None, None) => true,
        (Some(bytes), Some(entry)) => digest(bytes) == entry.targets_sha256,
        _ => false,
    };
    if !matches {
        return Err(refusal("toolchain.head-ledger-mismatch", REPAIR));
    }
    let tag = current.as_deref().map_or_else(|| "absent".into(), digest);
    if tag != expected {
        return Err(refusal(
            "toolchain.head-conflict",
            "read the current trust/targets.txt digest and retry the conditional publish",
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

/// Verified bytes staged for a name the origin lacks or holds with something else.
struct Pending<'a>(PathBuf, Staged<'a>, usize, Option<&'static str>);

impl<'a> Pending<'a> {
    fn new(origin: &'a File, held: &File, path: PathBuf, bytes: &[u8]) -> Result<Option<Self>> {
        let size = bytes.len();
        let read = || read_at(held, &path, size as u64, "immutable", "toolchain.io");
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

/// The last ledger row is durable.
struct Durable;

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

    fn record(&self, row: &LedgerEntry) -> Result<Vec<u8>> {
        let path = self.record_path(&row.record_sha256);
        let lost = || {
            format!(
                "restore {} from the backup kept with the signer ledger, or publish the commit's pack again",
                path.display()
            )
        };
        read(&path, RECORD_LIMIT, "signer record", "toolchain.io")
            .ok()
            .filter(|bytes| digest(bytes) == row.record_sha256)
            .ok_or_else(|| refusal("toolchain.signer-record", lost()))
    }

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

    fn settle(&self, file: &Path) -> Result<Durable> {
        let home = self.path.parent().expect("the ledger has a directory");
        [file, &self.records, home].into_iter().try_for_each(sync)?;
        Ok(Durable)
    }
}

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
    let key = load_ed25519_key(key)?;
    let trusted: [u8; 32] = key.public_key().as_ref().try_into().map_err(|_| {
        refusal(
            "toolchain.key-unavailable",
            "Ed25519 public key must be 32 bytes",
        )
    })?;
    let ledger = Ledger::load(&ledger_path)?;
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

struct TrustSignArgs<'a> {
    root_path: &'a Path,
    targets_key_path: &'a Path,
    timestamp_key_path: &'a Path,
}

fn prepare_trust(
    origin_lock: &File,
    target: &ReleaseTarget,
    record_len: u64,
    now: u64,
    args: &TrustSignArgs<'_>,
    signer_floor: Option<&trust_publish::OriginCheckpoint>,
    allow_behind_signer: bool,
) -> Result<(trust_publish::PreparedOriginTrust, u64, String, String)> {
    let root_bytes = read(
        args.root_path,
        exact_trust::ROOT_LIMIT as u64,
        "trust root",
        "toolchain.trust-refused",
    )?;
    let (_, _parsed_root) = exact_trust::parse_root(&root_bytes).map_err(|e| {
        refusal(
            "toolchain.trust-refused",
            format!("trust root invalid: {e}"),
        )
    })?;
    let effective_input_now = now.max(target.issued_at);
    let floor = trust_publish::origin_floor_state_with_signer(
        origin_lock,
        &root_bytes,
        target.sequence,
        effective_input_now,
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
    let targets_key = load_ed25519_key(args.targets_key_path)?;
    let timestamp_key = load_ed25519_key(args.timestamp_key_path)?;
    let (targets_bytes, timestamp_bytes) = trust_publish::sign_targets_and_timestamp_with_options(
        &root_bytes,
        target,
        record_len,
        None,
        floor.next_timestamp_seq,
        floor.effective_now,
        &[&targets_key],
        &[&timestamp_key],
        allow_behind_signer,
    )?;
    let targets_sha256 = digest(&targets_bytes);
    let checkpoint_bytes = trust_publish::sign_origin_checkpoint_with_options(
        &root_bytes,
        &targets_bytes,
        timestamp_bytes.as_deref(),
        floor.prior_timestamp_seq_floor,
        floor.effective_now,
        &[&targets_key],
        allow_behind_signer,
    )?;
    let prepared = trust_publish::PreparedOriginTrust::prepare_with_signer(
        origin_lock,
        root_meta.version,
        root_bytes,
        &targets_bytes,
        timestamp_bytes.as_deref(),
        &checkpoint_bytes,
        signer_floor,
        allow_behind_signer,
    )?;
    Ok((
        prepared,
        root_meta.version,
        root_meta.channel,
        targets_sha256,
    ))
}

#[allow(clippy::too_many_arguments)]
fn publish(
    pack: Option<&Path>,
    qualifications: &Path,
    origin: &Path,
    commit: &str,
    expected: &str,
    args: &TrustSignArgs<'_>,
) -> Result<LedgerEntry> {
    let path = commit_path(commit)?;
    let (key, places) = places(origin, args.targets_key_path, &[Some(qualifications), pack])?;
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
    let parsed = CommitRecord::parse(&record, commit, last.map(|entry| entry.target.as_str()))?;
    if parsed.tree() != Some(qualified.tree.as_str()) {
        return Err(refusal(
            "toolchain.qualification-revision",
            format!("{commit}: supply hourly evidence for the Git tree recorded in the pack"),
        ));
    }
    let objects = prepare(&lock, pack.as_ref(), &record, &parsed)?;
    let origin_has_trust = trust_publish::origin_has_trust_metadata(&lock)?;
    if origin_has_trust && signer.trust_ledger.floor().is_none() {
        return Err(refusal(
            "toolchain.ledger-behind",
            "restore the signer trust floor from its trusted backup; origin already holds trust metadata",
        ));
    }
    let now = unix_time()?;
    let mut issued_at = last.map_or(now, |last| now.max(last.issued_at));
    if let Some(sf) = signer.trust_ledger.floor() {
        issued_at = issued_at.max(sf.time_floor);
    }
    let root_bytes = read(
        args.root_path,
        exact_trust::ROOT_LIMIT as u64,
        "trust root",
        "toolchain.trust-refused",
    )?;
    let floor = trust_publish::origin_floor_state_with_signer(
        &lock,
        &root_bytes,
        sequence,
        issued_at,
        signer.trust_ledger.floor(),
        false,
    )?;
    issued_at = issued_at.max(floor.effective_now);
    if issued_at > now {
        eprintln!(
            "Warning: the signer's clock reads {now}, earlier than the persisted floor {issued_at}; signing {issued_at}"
        );
    }
    let target = ReleaseTarget {
        sequence,
        issued_at,
        target: parsed.target().into(),
        commit: commit.into(),
        record_sha256: record_hash,
        core_sha256: parsed.core_hash().into(),
    };
    let (prepared_trust, root_version, channel, targets_sha256) = prepare_trust(
        &lock,
        &target,
        record.len() as u64,
        issued_at,
        args,
        signer.trust_ledger.floor(),
        false,
    )?;
    let entry = LedgerEntry {
        sequence: target.sequence,
        root_version,
        channel,
        issued_at: target.issued_at,
        target: target.target,
        commit: target.commit,
        record_sha256: target.record_sha256,
        core_sha256: target.core_sha256,
        targets_sha256,
    };
    signer.keep(&entry.record_sha256, &record)?;
    objects.install()?;
    places.confirm()?;
    let _durable = signer
        .ledger
        .append(&signer.path, &signer.directory, &entry)?;
    signer.trust_ledger.commit(
        &signer.trust_path,
        &signer.directory,
        &signer.key,
        &signer.trusted,
        prepared_trust.checkpoint(),
    )?;
    backup.run(&signer)?;
    prepared_trust.install(&lock)?;
    Ok(entry)
}

/// Restores the last ledger row's TUF `targets` and optional `timestamp` metadata
/// after authenticating the objects it names, under both signer and origin locks.
fn repair(origin: &Path, args: &TrustSignArgs<'_>, pack: Option<&Path>) -> Result<LedgerEntry> {
    let (key, places) = places(origin, args.targets_key_path, &[pack])?;
    let (mut signer, lock) = open_signer(&places, &key)?;
    let mut entry = signer
        .ledger
        .last()
        .ok_or_else(|| {
            refusal(
                "toolchain.ledger-empty",
                "publish a trusted pack before repairing the origin",
            )
        })?
        .clone();
    let backup = Backup::configured(&signer)?;
    backup.confirm(&signer)?;
    let record = signer.record(&entry)?;
    let _durable = signer.settle(&signer.path)?;
    let pack = pack.map(|_| directory(CWD, places.path(2))).transpose()?;
    let parsed = CommitRecord::parse(&record, &entry.commit, Some(&entry.target))?;
    let now = unix_time()?;
    let origin_has_trust = trust_publish::origin_has_trust_metadata(&lock)?;
    if origin_has_trust && signer.trust_ledger.floor().is_none() {
        return Err(refusal(
            "toolchain.ledger-behind",
            "restore the signer trust floor from its trusted backup; origin already holds trust metadata",
        ));
    }
    let mut append_entry = false;
    let target = entry.as_release_target();
    let prepared_trust = match prepare_trust(
        &lock,
        &target,
        record.len() as u64,
        now,
        args,
        signer.trust_ledger.floor(),
        true,
    ) {
        Ok((trust, root_version, channel, targets_sha256)) => {
            entry.root_version = root_version;
            entry.channel = channel;
            entry.targets_sha256 = targets_sha256;
            trust
        }
        Err(err) if err.code == "toolchain.immutable-conflict" => {
            let root_bytes = read(
                args.root_path,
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
            let next_seq = signer.ledger.next_sequence()?;
            let floor = trust_publish::origin_floor_state_with_signer(
                &lock,
                &root_bytes,
                next_seq,
                now.max(entry.issued_at),
                signer.trust_ledger.floor(),
                true,
            )?;
            let issued_at = now.max(entry.issued_at).max(floor.effective_now);
            let next_target = ReleaseTarget {
                sequence: next_seq,
                issued_at,
                target: entry.target.clone(),
                commit: entry.commit.clone(),
                record_sha256: entry.record_sha256.clone(),
                core_sha256: entry.core_sha256.clone(),
            };
            let (trust, root_version, channel, targets_sha256) = prepare_trust(
                &lock,
                &next_target,
                record.len() as u64,
                issued_at,
                args,
                signer.trust_ledger.floor(),
                true,
            )?;
            entry = LedgerEntry {
                sequence: next_target.sequence,
                root_version,
                channel,
                issued_at: next_target.issued_at,
                target: next_target.target,
                commit: next_target.commit,
                record_sha256: next_target.record_sha256,
                core_sha256: next_target.core_sha256,
                targets_sha256,
            };
            append_entry = true;
            trust
        }
        Err(err) => return Err(err),
    };
    prepare(&lock, pack.as_ref(), &record, &parsed)?.install()?;
    hold("head");
    places.confirm()?;
    if append_entry {
        signer
            .ledger
            .append(&signer.path, &signer.directory, &entry)?;
    }
    signer.trust_ledger.commit(
        &signer.trust_path,
        &signer.directory,
        &signer.key,
        &signer.trusted,
        prepared_trust.checkpoint(),
    )?;
    backup.run(&signer)?;
    prepared_trust.install(&lock)?;
    Ok(entry)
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
            "initialize root v1 in a separate staging directory (not an origin 'trust' directory) and adopt it on the origin via publish",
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
        let dir_fd = directory(&origin_fd, Path::new(leaf)).map_err(|_| {
            refusal(
                "toolchain.trust-refused",
                format!(
                    "cannot expose root.{next_version}.txt: live origin trust directory is missing; run --repair-head first"
                ),
            )
        })?;
        (Some(origin_fd), dir_fd)
    } else {
        (None, trust_publish::ensure_directory_confined(trust_dir)?)
    };
    dir_fd.lock().map_err(io)?;
    let mut require_migrated = false;
    if origin_lock.is_some() {
        require_migrated = true;
        let targets_bytes = read_confined_optional(
            &dir_fd,
            Path::new(trust_publish::TARGETS_FILE),
            TARGETS_LIMIT as u64,
            "toolchain.trust-refused",
        )?;
        let targets_bytes = targets_bytes.ok_or_else(|| {
            refusal(
                "toolchain.trust-refused",
                format!(
                    "cannot expose root.{next_version}.txt while origin is missing {}; run --repair-head first",
                    trust_publish::TARGETS_FILE
                ),
            )
        })?;
        if !trust_publish::verify_targets_against_root(&targets_bytes, &prev_meta) {
            return Err(refusal(
                "toolchain.trust-refused",
                format!(
                    "cannot expose root.{next_version}.txt while {} does not verify under root v{}; run --repair-head first",
                    trust_publish::TARGETS_FILE, prev_meta.version
                ),
            ));
        }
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
            let entry = signer.ledger.last().ok_or_else(|| {
                refusal(
                    "toolchain.ledger-empty",
                    "publish a trusted pack before retrying its backup",
                )
            })?;
            let backup = Backup::configured(&signer)?;
            backup.covered(&signer)?;
            signer.record(entry)?;
            signer.settle(&signer.path)?;
            backup.run(&signer)?;
            Ok(format!(
                "Backed up the signer ledger at sequence {}",
                entry.sequence
            ))
        }
        [flag, origin, root_path, targets_k, ts_k, pack @ ..]
            if flag == "--repair-head" && pack.len() <= 1 =>
        {
            let trust_args = TrustSignArgs {
                root_path: root_path.as_ref(),
                targets_key_path: targets_k.as_ref(),
                timestamp_key_path: ts_k.as_ref(),
            };
            repair(origin.as_ref(), &trust_args, pack.first().map(Path::new)).map(published)
        }
        [pack, qualifications, origin, commit, expected, root_path, targets_k, ts_k] => {
            let trust_args = TrustSignArgs {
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
                &trust_args,
            )
            .map(published)
        }
        _ => Err(refusal(
            "toolchain.usage",
            "use PACK_OR_--withdraw QUALIFICATIONS ORIGIN COMMIT TARGETS_SHA256_OR_ABSENT ROOT TARGETS_KEY TIMESTAMP_KEY, --repair-head ORIGIN ROOT TARGETS_KEY TIMESTAMP_KEY [PACK], --backup TARGETS_KEY, --trust-init ..., or --trust-rotate-root ...",
        )),
    }
}

fn published(entry: LedgerEntry) -> String {
    format!(
        "Published {} at sequence {} (root v{})",
        entry.commit, entry.sequence, entry.root_version
    )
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
