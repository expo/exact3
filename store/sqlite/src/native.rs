use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use exact_store_api::{
    validate_key, Admission, Batch, Bound, Durability, EmptyStore, Epoch, OpenDecision, Range,
    Refusal, Space, Store, StoreDirectory, StoreRead, Value, MAX_KEY_BYTES,
    RESERVED_PREFIX as EPOCH_KEY,
};
use rusqlite::types::ValueRef;
use rusqlite::TransactionBehavior::Immediate;
use rusqlite::{
    params, Connection, ErrorCode, FileControl, OpenFlags, OptionalExtension, Params, Row,
    Statement, Transaction, TransactionState,
};

mod kind;

const FILE: &str = "store.sqlite";
const LOCK: &str = "store.sqlite-lock";
const STAGED_JOURNAL: &str = "store.sqlite-new-journal";
const JOURNAL_MAGIC: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];
const STAGED: [&str; 4] = [
    "store.sqlite-new",
    "store.sqlite-new-wal",
    "store.sqlite-new-shm",
    STAGED_JOURNAL,
];
const WAL: &str = "store.sqlite-wal";
const SIDECARS: [&str; 3] = [WAL, "store.sqlite-shm", "store.sqlite-journal"];
// Rusqlite's Connection is not Sync, so the handle needs no per-connection mutex.
const RW: OpenFlags = OpenFlags::SQLITE_OPEN_READ_WRITE.union(OpenFlags::SQLITE_OPEN_NO_MUTEX);
const CREATE_KEYS: &str = "CREATE TABLE kv (k BLOB PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID";
const CREATE_BODIES: &str = "CREATE TABLE bodies (id INTEGER PRIMARY KEY, v BLOB NOT NULL)";
const KEY_GET: &str = "SELECT v FROM kv WHERE k = ?1";
const BODY_GET: &str = "SELECT v FROM bodies WHERE id = ?1";
const PUT: &str = "INSERT OR REPLACE INTO kv (k,v) VALUES (?1,?2)";
const PUT_INLINE: &str = "INSERT INTO kv (k,v) VALUES (?1,?2)
    ON CONFLICT(k) DO UPDATE SET v=excluded.v WHERE typeof(kv.v)='blob'";
const OLD_ID: &str = "SELECT CASE WHEN typeof(v)='blob' THEN NULL ELSE v END FROM kv WHERE k=?1";
const DELETE: &str =
    "DELETE FROM kv WHERE k=?1 RETURNING CASE WHEN typeof(v)='blob' THEN NULL ELSE v END";
const BODY_INSERT: &str = "INSERT INTO bodies (v) VALUES (?1)";
const BODY_UPDATE: &str = "UPDATE bodies SET v=?2 WHERE id=?1";
const BODY_DELETE: &str = "DELETE FROM bodies WHERE id=?1";
const APPLICATION_ID: u32 = u32::from_be_bytes(*b"EXST");
const FORMAT: u32 = 2;
const MAX_WAL_PAGES: u64 = 256;
const EDIT_RESERVE_PAGES: u64 = 4_096;
const EDIT_ENTRIES: usize = 32;
const EDIT_BYTES: usize = 64 * 1_024;
const WAL_HEADER: u64 = 32;
const FRAME_HEADER: u64 = 24;
const PASSIVE: &str = "PRAGMA wal_checkpoint(PASSIVE)";
const TRUNCATE: &str = "PRAGMA wal_checkpoint(TRUNCATE)";

pub struct Sqlite {
    // Drop the database before releasing the directory lease.
    db: Connection,
    epoch: Epoch,
    durability: Durability,
    failure: Option<Refusal>,
    wal_limit: u64,
    edit_limit: u64,
    local_payload: usize,
    dir: PathBuf,
    lease: Lease,
}

pub struct SqliteDirectory;

impl SqliteDirectory {
    /// Opens a store as the sole handle to its directory.
    /// Returns Busy while any other handle holds the directory lease.
    pub fn open_exclusive(dir: &Path, epoch: Epoch) -> Result<Sqlite, Refusal> {
        open_selected(dir, Some(epoch), OpenMode::Reserved, |_| {})
    }

    /// As `open_next_when`, with the room `open_exclusive` reserves for edits, the
    /// returned handle keeping the lease the check ran under.
    pub fn open_next_reserved_when(
        dir: &Path,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(Sqlite, Epoch)>, Refusal> {
        open_next_checked(dir, OpenMode::Reserved, admit)
    }

    /// Opens a shareable connection for callers that need concurrent SQLite snapshots.
    /// An exclusive directory lease, including one from `open_next`, still returns Busy.
    pub fn open_shared(dir: &Path, epoch: Epoch) -> Result<Sqlite, Refusal> {
        open_selected(dir, Some(epoch), OpenMode::Shared, |_| {})
    }
}

impl StoreDirectory for SqliteDirectory {
    type Handle = Sqlite;

    /// Refuses Busy while any other handle holds the directory lease.
    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Sqlite, Refusal> {
        open_selected(dir, Some(epoch), OpenMode::Exclusive, |_| {})
    }

    /// Refuses Busy before opening the database and keeps the lease in the returned handle.
    fn open_next(&self, dir: &Path) -> Result<(Sqlite, Epoch), Refusal> {
        let store = open_selected(dir, None, OpenMode::Exclusive, |_| {})?;
        let epoch = store.epoch;
        Ok((store, epoch))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(Sqlite, Epoch)>, Refusal> {
        open_next_checked(dir, OpenMode::Exclusive, admit)
    }

    fn close(&self, store: Sqlite) -> Result<(), Refusal> {
        let Sqlite { db, mut lease, .. } = store;
        close(db).and(lease.release())
    }

    /// The caller closes all handles before destroying the directory.
    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        kind::before_sqlite(dir)?;
        let mut lease = match Lease::open(dir, true) {
            Ok(lease) => lease,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_refusal(error)),
        };
        lease.claim(LeaseMode::Exclusive)?;
        let outcome = (|| {
            let path = dir.join(FILE);
            validate_staging(dir)?;
            match store_version(&path).and_then(|version| match version {
                None => Ok(()),
                Some(1 | FORMAT) => leave_wal(&path),
                Some(version) => Err(Refusal::UnsupportedFormat { version }),
            }) {
                Ok(()) | Err(Refusal::CannotRecover(_)) => {}
                Err(error) => return Err(error),
            }
            remove_files(dir, STAGED.into_iter().rev())?;
            remove_files(dir, SIDECARS.into_iter().chain([FILE]))?;
            sync_directory(dir)
        })();
        outcome.and(lease.release())
    }
}

fn leave_wal(path: &Path) -> Result<(), Refusal> {
    let db = connect(path, RW)?;
    set_journal(&db, "PRAGMA journal_mode=DELETE", "delete").and_then(|()| close(db))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenMode {
    Shared,
    Exclusive,
    Reserved,
}

fn open_selected(
    dir: &Path,
    requested: Option<Epoch>,
    mode: OpenMode,
    stage: impl Fn(&str),
) -> Result<Sqlite, Refusal> {
    open_with_reserve(dir, requested, mode, stage, reserved)
}

fn open_next_checked(
    dir: &Path,
    mode: OpenMode,
    admit: &mut Admission<'_>,
) -> Result<Option<(Sqlite, Epoch)>, Refusal> {
    let opened = open_admitted(dir, None, mode, |_| {}, reserved, Some(admit))?;
    Ok(opened.map(|store| {
        let epoch = store.epoch;
        (store, epoch)
    }))
}

fn reserved(db: &Connection) -> Result<i32, Refusal> {
    let mut reserved = -1;
    db.file_control(Some("main"), FileControl::ReserveBytes(&mut reserved))
        .refusal()?;
    Ok(reserved)
}

fn open_with_reserve(
    dir: &Path,
    requested: Option<Epoch>,
    mode: OpenMode,
    stage: impl Fn(&str),
    reserve: impl FnOnce(&Connection) -> Result<i32, Refusal>,
) -> Result<Sqlite, Refusal> {
    open_admitted(dir, requested, mode, stage, reserve, None)
        .map(|opened| opened.expect("an unchecked open cannot decline"))
}

fn open_admitted(
    dir: &Path,
    requested: Option<Epoch>,
    mode: OpenMode,
    stage: impl Fn(&str),
    reserve: impl FnOnce(&Connection) -> Result<i32, Refusal>,
    mut admit: Option<&mut Admission<'_>>,
) -> Result<Option<Sqlite>, Refusal> {
    let stage = |name: &str| {
        #[cfg(test)]
        tests::opening::observe_stage(name);
        stage(name);
    };
    kind::before_sqlite(dir)?;
    let path = dir.join(FILE);
    let mut empty = None;
    let mut lease = match Lease::open(dir, false) {
        Ok(lease) => lease,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Some(check) = admit.as_mut() {
                stage("lease absent");
                if !path.try_exists().map_err(io_refusal)? {
                    let decision = check(&EmptyStore);
                    if matches!(decision, OpenDecision::Reject)
                        && !path.try_exists().map_err(io_refusal)?
                    {
                        return Ok(None);
                    }
                    empty = Some(decision);
                }
            }
            Lease::create(dir)?
        }
        Err(error) => return Err(io_refusal(error)),
    };
    let mut layout = None;
    let mut prepare = || {
        let version = store_version(&path)?;
        if let Some(version) = version {
            check_format(APPLICATION_ID, version)?;
        }
        let exists = version.is_some();
        if !exists {
            for name in SIDECARS {
                if dir.join(name).try_exists().map_err(io_refusal)? {
                    return Err(damaged("database missing with a sidecar present"));
                }
            }
        }
        validate_staging(dir)?;
        if let Some(check) = admit.as_mut() {
            let decision = if exists {
                // The check reads a store whose tables and epoch the open accepts.
                let reader = admission_reader(&path)?;
                check_schema(&reader)?;
                let (recorded, _) = read_epoch(&reader)?;
                if requested.is_none() {
                    next_epoch(recorded)?;
                }
                check(&SqliteRead(&reader))
            } else {
                empty.take().unwrap_or_else(|| check(&EmptyStore))
            };
            match decision {
                OpenDecision::Reject => return Ok(None),
                OpenDecision::Accept => {}
                OpenDecision::Commit(batch) => layout = Some(batch),
            }
        }
        // For an exclusive existing store, settle the epoch before changing any files.
        if exists && mode != OpenMode::Shared {
            return Ok(Some(false));
        }
        remove_files(dir, STAGED.into_iter().rev())?;
        if !exists {
            // Another opener may have made directories before acquiring the lease.
            // Stop climbing once an ancestor denies a directory handle: open cannot
            // have created it or any directory above it.
            let absolute = std::path::absolute(dir).map_err(io_refusal)?;
            for parent in absolute.ancestors().skip(1) {
                let directory = open_directory(parent);
                #[cfg(target_os = "android")]
                if directory
                    .as_ref()
                    .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
                    && rustix::fs::access(parent, rustix::fs::Access::WRITE_OK)
                        == Err(rustix::io::Errno::ACCESS)
                {
                    // Android lets the caller traverse system-owned parents
                    // where it cannot create directory entries.
                    break;
                }
                match directory.and_then(|file| file.sync_all()) {
                    Ok(()) => stage("parent synced"),
                    // Elsewhere, stop climbing once an ancestor denies a directory
                    // handle: open cannot have created it or any directory above it.
                    #[cfg(not(target_os = "android"))]
                    Err(error) if error.kind() == io::ErrorKind::PermissionDenied => break,
                    Err(error) => return Err(io_refusal(error)),
                }
            }
            let staged = connect(&dir.join(STAGED[0]), RW | OpenFlags::SQLITE_OPEN_CREATE)?;
            create(staged, dir, requested.unwrap_or(1), layout.take(), &stage)?;
            sync_published(dir)?;
        } else {
            sync_directory(dir)?;
        }
        Ok(Some(!exists))
    };
    let created = if mode == OpenMode::Shared {
        let created = match lease.claim(LeaseMode::Exclusive) {
            Ok(()) => {
                let result = prepare();
                lease.release()?;
                result?.expect("a shared open has no admission check")
            }
            Err(Refusal::Busy) => false,
            Err(error) => return Err(error),
        };
        lease.claim(LeaseMode::Shared)?;
        created
    } else {
        lease.claim(LeaseMode::Exclusive)?;
        let Some(created) = prepare()? else {
            return Ok(None);
        };
        created
    };
    if !path.try_exists().map_err(io_refusal)? {
        return Err(Refusal::Busy);
    }
    let opened = attach(
        dir,
        &path,
        (requested, mode, created),
        &stage,
        reserve,
        layout,
        lease,
    );
    // A store this open published is found by a reopen: running out of space now is no
    // definite refusal.
    match opened {
        Err(error) if created => Err(published(error)),
        opened => opened.map(Some),
    }
}

/// The open past its lease and preparation: the database checked, its epoch advanced.
fn attach(
    dir: &Path,
    path: &Path,
    (requested, mode, created): (Option<Epoch>, OpenMode, bool),
    stage: &impl Fn(&str),
    reserve: impl FnOnce(&Connection) -> Result<i32, Refusal>,
    layout: Option<Batch>,
    lease: Lease,
) -> Result<Sqlite, Refusal> {
    let mut db = connect(path, RW)?;
    // Closing a raw descriptor on POSIX can drop SQLite's locks in this process.
    let application = scalar::<i32>(&db, "PRAGMA application_id")? as u32;
    let version = scalar::<i32>(&db, "PRAGMA user_version")? as u32;
    check_format(application, version)?;
    check_schema(&db)?;
    let page_size = scalar::<u32>(&db, "PRAGMA page_size")?;
    let frame = FRAME_HEADER + u64::from(page_size);
    let wal_limit = WAL_HEADER + MAX_WAL_PAGES * frame;
    let edit_limit = if mode == OpenMode::Reserved {
        WAL_HEADER + EDIT_RESERVE_PAGES * frame
    } else {
        0
    };
    let local_payload = local_payload(page_size, reserve(&db)?)?;
    stage("reading recorded epoch");
    let (recorded, _) = read_epoch(&db)?;
    stage("recorded epoch read");
    let epoch = match (requested, created) {
        (Some(epoch), _) => epoch,
        (None, true) => 1,
        (None, false) => next_epoch(recorded)?,
    };
    let advance = advancing(epoch, recorded)?;
    if mode != OpenMode::Shared && !created {
        for name in STAGED.into_iter().rev() {
            stage("removing staged name");
            remove_files(dir, [name])?;
        }
        stage("syncing directory");
        sync_directory(dir)?;
    }
    stage("selecting journal");
    set_journal(&db, "PRAGMA journal_mode=WAL", "wal")?;
    if advance {
        stage("admitting epoch write");
        let (limit, edit) = match &layout {
            Some(batch) => (wal_limit, Some((edit_limit, batch))),
            None => (wal_limit.max(edit_limit), None),
        };
        let tx = admitted(&mut db, dir, limit, edit)?;
        stage("rereading recorded epoch");
        let (recorded, stamp) = read_epoch(&tx)?;
        if advancing(epoch, recorded)? {
            if let Some(batch) = layout {
                write_entries(&tx, &batch, local_payload)?;
            }
            stage("writing next epoch");
            write_epoch(&tx, epoch, stamp)?;
        }
        stage("committing next epoch");
        tx.commit().refusal()?;
    }
    stage("returning handle");
    Ok(Sqlite {
        db,
        epoch,
        durability: Durability::Strict,
        failure: None,
        wal_limit,
        edit_limit,
        local_payload,
        dir: dir.to_owned(),
        lease,
    })
}

/// The store's two tables, as this format makes them.
fn check_schema(db: &Connection) -> Result<(), Refusal> {
    const SCHEMA: &str = "SELECT count(*)=2 AND count(CASE WHEN type='table' AND
        ((name='kv' AND sql=?1) OR (name='bodies' AND sql=?2)) THEN 1 END)=2 FROM sqlite_schema";
    let valid: bool = db
        .query_row(SCHEMA, [CREATE_KEYS, CREATE_BODIES], |row| row.get(0))
        .refusal()?;
    match valid {
        true => Ok(()),
        false => Err(damaged("store schema is missing or damaged")),
    }
}

fn next_epoch(recorded: Epoch) -> Result<Epoch, Refusal> {
    recorded
        .checked_add(1)
        .ok_or_else(|| damaged("the epoch cannot advance"))
}

/// A refusal once a reopen may find the store: space is no longer a definite answer, and
/// the outcome is unknown.
fn published(error: Refusal) -> Refusal {
    match error {
        Refusal::Full => Refusal::HostFailure(
            "the store's name is published and the store may be found on reopen: out of space"
                .into(),
        ),
        error => error,
    }
}

fn admission_reader(path: &Path) -> Result<Connection, Refusal> {
    // The directory lease excludes writers. This VFS and exclusive locking mode
    // keep the WAL index in memory, even when the last writer left no index file.
    let vfs = if cfg!(windows) {
        "win32-none"
    } else {
        "unix-none"
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = Connection::open_with_flags_and_vfs(path, flags, vfs).refusal()?;
    db.execute_batch("PRAGMA locking_mode=EXCLUSIVE")
        .refusal()?;
    Ok(db)
}

fn connect(path: &Path, flags: OpenFlags) -> Result<Connection, Refusal> {
    let db = Connection::open_with_flags(path, flags).refusal()?;
    db.busy_timeout(std::time::Duration::ZERO).refusal()?;
    // SQLite can reuse a backfilled WAL on the next write. Defer shrinking it
    // to maintenance rather than truncating it when a writer starts to reuse it.
    const SETTINGS: &str = "PRAGMA synchronous=FULL; PRAGMA fullfsync=ON; PRAGMA checkpoint_fullfsync=ON; PRAGMA wal_autocheckpoint=0; PRAGMA journal_size_limit=-1";
    db.execute_batch(SETTINGS).refusal()?;
    Ok(db)
}

fn local_payload(page_size: u32, reserved: i32) -> Result<usize, Refusal> {
    let usable = i64::from(page_size) - i64::from(reserved);
    if reserved < 0 || usable <= 0 {
        return Err(damaged("store page has invalid reserved bytes"));
    }
    // SQLite database file format §1.6, index b-tree leaf and interior cells.
    let payload = (usable - 12) * 64 / 255 - 23;
    usize::try_from(payload)
        .ok()
        .filter(|&bytes| bytes > 0)
        .ok_or_else(|| damaged("store page has no local payload"))
}

/// Makes the staged database a store and publishes it.
fn create(
    db: Connection,
    dir: &Path,
    epoch: Epoch,
    layout: Option<Batch>,
    stage: impl Fn(&str),
) -> Result<(), Refusal> {
    stage("created");
    let tx = db.unchecked_transaction().refusal()?;
    tx.execute_batch(CREATE_KEYS).refusal()?;
    tx.execute_batch(CREATE_BODIES).refusal()?;
    // Not `pragma_update`: rusqlite first looks the name up, in two statements more,
    // wherever any crate of the build turns its `extra_check` feature on.
    let identity = format!("PRAGMA application_id={APPLICATION_ID}");
    tx.execute_batch(&identity).refusal()?;
    let format = format!("PRAGMA user_version={FORMAT}");
    tx.execute_batch(&format).refusal()?;
    write_epoch(&tx, epoch, 0)?;
    if let Some(batch) = layout {
        let page_size = scalar::<u32>(&tx, "PRAGMA page_size")?;
        write_entries(&tx, &batch, local_payload(page_size, reserved(&tx)?)?)?;
    }
    stage("uncommitted");
    tx.commit().refusal()?;
    stage("committed");
    close(db)?;
    stage("closed");
    let renamed = fs::rename(dir.join(STAGED[0]), dir.join(FILE));
    renamed.map(|()| stage("renamed")).map_err(io_refusal)
}

fn set_journal(db: &Connection, pragma: &str, mode: &str) -> Result<(), Refusal> {
    let current: String = scalar(db, pragma)?;
    (current == mode).then_some(()).ok_or(Refusal::Busy)
}

fn close(db: Connection) -> Result<(), Refusal> {
    db.close().map_err(|(_, error)| sqlite_refusal(error))
}

fn advancing(requested: Epoch, recorded: Epoch) -> Result<bool, Refusal> {
    let stale = Refusal::Superseded {
        requested,
        recorded,
    };
    (requested >= recorded)
        .then_some(requested > recorded)
        .ok_or(stale)
}

struct Lease {
    file: File,
    held: bool,
}

impl Lease {
    fn create(dir: &Path) -> Result<Self, Refusal> {
        fs::create_dir_all(dir).map_err(io_refusal)?;
        Self::open(dir, true).map_err(io_refusal)
    }

    fn open(dir: &Path, create: bool) -> io::Result<Self> {
        // Keep the lease inode across destroy and across successive writers.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(create)
            .truncate(false)
            .open(dir.join(LOCK))?;
        Ok(Self { file, held: false })
    }

    fn claim(&mut self, mode: LeaseMode) -> Result<(), Refusal> {
        claim_lease(&self.file, mode)?;
        self.held = true;
        Ok(())
    }

    fn release(&mut self) -> Result<(), Refusal> {
        self.held = false;
        release_lease(&self.file)?;
        #[cfg(test)]
        tests::opening::observe_stage("lease released");
        Ok(())
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // A child can still hold a copy of the description before exec.
        if self.held {
            let _ = self.release();
        }
    }
}

enum LeaseMode {
    Exclusive,
    Shared,
}

#[cfg(target_os = "android")]
fn claim_lease(lease: &File, mode: LeaseMode) -> Result<(), Refusal> {
    use rustix::fs::{flock, FlockOperation};

    let operation = match mode {
        LeaseMode::Exclusive => FlockOperation::NonBlockingLockExclusive,
        LeaseMode::Shared => FlockOperation::NonBlockingLockShared,
    };
    flock(lease, operation).map_err(|error| io_refusal(error.into()))
}

#[cfg(not(target_os = "android"))]
fn claim_lease(lease: &File, mode: LeaseMode) -> Result<(), Refusal> {
    let result = match mode {
        LeaseMode::Exclusive => lease.try_lock(),
        LeaseMode::Shared => lease.try_lock_shared(),
    };
    result.map_err(|error| io_refusal(error.into()))
}

#[cfg(target_os = "android")]
fn release_lease(lease: &File) -> Result<(), Refusal> {
    use rustix::fs::{flock, FlockOperation};

    flock(lease, FlockOperation::Unlock).map_err(|error| io_refusal(error.into()))
}

#[cfg(not(target_os = "android"))]
fn release_lease(lease: &File) -> Result<(), Refusal> {
    lease.unlock().map_err(io_refusal)
}

fn sync_directory(dir: &Path) -> Result<(), Refusal> {
    open_directory(dir)
        .and_then(|file| file.sync_all())
        .map_err(io_refusal)
}

/// The directory sync after the staged database's rename: the store may be found on
/// reopen whatever it answers, so running out of space is of unknown outcome.
fn sync_published(dir: &Path) -> Result<(), Refusal> {
    #[cfg(test)]
    if let Some(error) = tests::opening::published_sync_fault() {
        return Err(unknown_outcome(error));
    }
    open_directory(dir)
        .and_then(|file| file.sync_all())
        .map_err(unknown_outcome)
}

/// Running out of space once the store may be found is of unknown outcome; every other
/// failure keeps its own refusal.
fn unknown_outcome(error: io::Error) -> Refusal {
    let reason =
        format!("the store's name is published and the store may be found on reopen: {error}");
    match io_refusal(error) {
        Refusal::Full => Refusal::HostFailure(reason),
        refusal => refusal,
    }
}

fn open_directory(dir: &Path) -> io::Result<File> {
    #[cfg(not(windows))]
    {
        File::open(dir)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let mut options = OpenOptions::new();
        options.write(true).custom_flags(BACKUP_SEMANTICS);
        options.open(dir)
    }
}

fn remove_files(dir: &Path, names: impl IntoIterator<Item = &'static str>) -> Result<(), Refusal> {
    names
        .into_iter()
        .try_for_each(|name| match fs::remove_file(dir.join(name)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_refusal(error)),
        })
}

fn header(path: &Path) -> Result<Option<Vec<u8>>, Refusal> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => return Err(Refusal::NotAByteStore),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_refusal(error)),
    }
    let mut bytes = Vec::with_capacity(100);
    let file = File::open(path).map_err(io_refusal)?;
    file.take(100).read_to_end(&mut bytes).map_err(io_refusal)?;
    Ok(Some(bytes))
}

fn identified(bytes: &[u8]) -> bool {
    bytes.get(68..72) == Some(&APPLICATION_ID.to_be_bytes())
}

fn store_version(path: &Path) -> Result<Option<u32>, Refusal> {
    let Some(bytes) = header(path)? else {
        return Ok(None);
    };
    if !identified(&bytes) {
        return Err(Refusal::NotAByteStore);
    }
    if bytes.len() != 100 || !bytes.starts_with(b"SQLite format 3\0") {
        return Err(damaged("invalid SQLite store header"));
    }
    let version = u32::from_be_bytes([bytes[60], bytes[61], bytes[62], bytes[63]]);
    Ok(Some(version))
}

fn validate_staging(dir: &Path) -> Result<(), Refusal> {
    for name in STAGED {
        let Some(bytes) = header(&dir.join(name))? else {
            continue;
        };
        // The staged journal can reach disk independently of the staged database.
        let tag = bytes.starts_with(&[0; 8]) || bytes.starts_with(&JOURNAL_MAGIC);
        let sector = bytes.get(20..24).and_then(|size| size.try_into().ok());
        let sector_ok = sector.is_some_and(|size| u32::from_be_bytes(size).is_power_of_two());
        let journal = name == STAGED_JOURNAL && tag && sector_ok;
        if !bytes.is_empty() && !identified(&bytes) && !journal {
            return Err(Refusal::NotAByteStore);
        }
    }
    Ok(())
}

fn check_format(application: u32, version: u32) -> Result<(), Refusal> {
    match (application, version) {
        (APPLICATION_ID, FORMAT) => Ok(()),
        (APPLICATION_ID, version) => Err(Refusal::UnsupportedFormat { version }),
        _ => Err(Refusal::NotAByteStore),
    }
}

struct SqliteRead<'a>(&'a Connection);

impl StoreRead for SqliteRead<'_> {
    fn read(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        validate_key(key).and_then(|()| read(self.0, key))
    }

    fn read_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        keys.iter().try_for_each(|key| validate_key(key))?;
        if self.0.transaction_state(Some("main")).refusal()? != TransactionState::None {
            return read_many(self.0, keys);
        }
        let tx = self.0.unchecked_transaction().refusal()?;
        let values = read_many(&tx, keys)?;
        tx.commit().refusal()?;
        Ok(values)
    }

    fn visit(&self, range: Range<'_>, visit: &mut Visitor<'_>) -> Result<(), Refusal> {
        if !range.has_entries()? {
            return Ok(());
        }
        let sql = RANGE_SQL[usize::from(range.reverse)];
        visit_rows(self.0, sql, range, visit)
    }
}

impl Store for Sqlite {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        SqliteRead(&self.db).read(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        SqliteRead(&self.db).read_many(keys)
    }

    fn range(&self, range: Range<'_>, visit: &mut Visitor<'_>) -> Result<(), Refusal> {
        SqliteRead(&self.db).visit(range, visit)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        if let Some(error) = &self.failure {
            return Err(error.clone());
        }
        let outcome = self.write_batch(batch, durability);
        if let Err(error @ Refusal::HostFailure(_)) = &outcome {
            self.failure = Some(error.clone());
        }
        outcome
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        let bytes = file_bytes(&self.dir, WAL)?;
        if bytes <= WAL_HEADER {
            return Ok(false);
        }
        checkpoint(
            &self.db,
            if bytes > self.wal_limit {
                TRUNCATE
            } else {
                PASSIVE
            },
        )
    }

    fn space(&self) -> Result<Space, Refusal> {
        let reclaimable = file_bytes(&self.dir, WAL)?;
        let disk = reclaimable
            .saturating_add(file_bytes(&self.dir, FILE)?)
            .saturating_add(file_bytes(&self.dir, SIDECARS[1])?)
            .saturating_add(file_bytes(&self.dir, SIDECARS[2])?);
        Ok(Space {
            disk,
            reclaimable,
            allowance: None,
        })
    }
}

impl Sqlite {
    fn write_batch(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        if self.durability != durability {
            let mode = match durability {
                Durability::Strict => "PRAGMA synchronous=FULL",
                Durability::Relaxed => "PRAGMA synchronous=NORMAL",
            };
            // As at creation: one statement in every build.
            self.db.execute_batch(mode).refusal()?;
            self.durability = durability;
        }
        let edit = (durability == Durability::Strict).then_some((self.edit_limit, batch));
        let tx = admitted(&mut self.db, &self.dir, self.wal_limit, edit)?;
        let (recorded, stamp) = read_epoch(&tx)?;
        let requested = self.epoch;
        if requested != recorded {
            return Err(Refusal::Superseded {
                requested,
                recorded,
            });
        }
        write_entries(&tx, batch, self.local_payload)?;
        if durability == Durability::Strict {
            write_epoch(&tx, self.epoch, stamp)?;
        }
        tx.commit().refusal()
    }
}

fn write_entries(tx: &Transaction<'_>, batch: &Batch, local_payload: usize) -> Result<(), Refusal> {
    let mut inline = tx.prepare_cached(PUT_INLINE).refusal()?;
    let mut delete = tx.prepare_cached(DELETE).refusal()?;
    for (key, value) in batch.entries() {
        match value {
            // A long key may spill even with a reference. Empty values stay inline.
            Some(value)
                if value.is_empty() || record_bytes(key.len(), value.len()) <= local_payload =>
            {
                // Check the old cell under the write lock, including writes
                // from other handles at the same epoch.
                if inline.execute(params![key, value]).refusal()? == 0 {
                    let id =
                        old_id(tx, key)?.ok_or_else(|| damaged("expected a body reference"))?;
                    execute(tx, PUT, params![key, value])?;
                    retire_body(tx, id)?;
                }
            }
            Some(value) => write_body(tx, key, value)?,
            None => {
                if let Some(id) = delete_key(&mut delete, key)? {
                    retire_body(tx, id)?;
                }
            }
        }
    }
    Ok(())
}

fn write_body(tx: &Transaction<'_>, key: &[u8], value: &[u8]) -> Result<(), Refusal> {
    if let Some(id) = old_id(tx, key)? {
        return body_changed(execute(tx, BODY_UPDATE, params![id, value])?);
    }
    execute(tx, BODY_INSERT, [value])?;
    execute(tx, PUT, params![key, tx.last_insert_rowid()])?;
    Ok(())
}

fn delete_key(delete: &mut Statement<'_>, key: &[u8]) -> Result<Option<i64>, Refusal> {
    let mut rows = delete.query([key]).refusal()?;
    let id = rows
        .next()
        .refusal()?
        .map(|row| row.get(0))
        .transpose()
        .refusal()?
        .flatten();
    // Finish the statement so a failure after RETURNING also refuses the batch.
    rows.next().refusal()?;
    Ok(id)
}

fn retire_body(tx: &Transaction<'_>, id: i64) -> Result<(), Refusal> {
    body_changed(execute(tx, BODY_DELETE, [id])?)
}

fn execute(db: &Connection, sql: &str, bindings: impl Params) -> Result<usize, Refusal> {
    db.prepare_cached(sql)
        .refusal()?
        .execute(bindings)
        .refusal()
}

fn record_bytes(key: usize, value: usize) -> usize {
    // SQLite database file format §2.1. The header size fits in one byte;
    // each BLOB's serial type is a varint of 12 + twice its length.
    let serial_bytes = |length: usize| (12 + 2 * length).ilog2() as usize / 7 + 1;
    1 + serial_bytes(key) + serial_bytes(value) + key + value
}

fn old_id(db: &Connection, key: &[u8]) -> Result<Option<i64>, Refusal> {
    db.prepare_cached(OLD_ID)
        .refusal()?
        .query_row([key], |row| row.get(0))
        .optional()
        .refusal()
        .map(Option::flatten)
}

fn body_changed(changed: usize) -> Result<(), Refusal> {
    (changed == 1)
        .then_some(())
        .ok_or_else(|| damaged("referenced body is missing"))
}

fn admitted<'a>(
    db: &'a mut Connection,
    dir: &Path,
    limit: u64,
    edit: Option<(u64, &Batch)>,
) -> Result<Transaction<'a>, Refusal> {
    // A whole transaction can cross the threshold. Small strict writes on the
    // exclusive handle have room to run before the next maintenance slice.
    let tx = db.transaction_with_behavior(Immediate).refusal()?;
    let bytes = file_bytes(dir, WAL)?;
    if bytes > limit && !edit.is_some_and(|(limit, batch)| bytes <= limit && small_edit(batch)) {
        return Err(Refusal::Busy);
    }
    Ok(tx)
}

fn small_edit(batch: &Batch) -> bool {
    let mut bytes = 0;
    for (index, (key, value)) in batch.entries().take(EDIT_ENTRIES + 1).enumerate() {
        bytes += key.len() + value.map_or(0, <[u8]>::len);
        if index == EDIT_ENTRIES || bytes > EDIT_BYTES {
            return false;
        }
    }
    true
}

fn checkpoint(db: &Connection, pragma: &str) -> Result<bool, Refusal> {
    let mut query = db.prepare_cached(pragma).refusal()?;
    query
        .query_row([], |row| {
            let busy: bool = row.get(0)?;
            Ok(busy || row.get::<_, i64>(1)? > row.get::<_, i64>(2)?)
        })
        .refusal()
}

fn file_bytes(dir: &Path, name: &str) -> Result<u64, Refusal> {
    match fs::metadata(dir.join(name)) {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == io::ErrorKind::NotFound && name != FILE => Ok(0),
        Err(error) => Err(io_refusal(error)),
    }
}

fn bound<'a>(bound: Bound<&'a [u8]>, open: &'a [u8]) -> (&'a [u8], bool) {
    match bound {
        Bound::Included(key) => (key, false),
        Bound::Excluded(key) => (key, true),
        Bound::Unbounded => (open, false),
    }
}

const GET: &str =
    "SELECT CASE WHEN typeof(kv.v)='integer' THEN (SELECT v FROM bodies WHERE id=kv.v)
    ELSE kv.v END FROM kv WHERE k = ?1";

macro_rules! range_query {
    ($order:literal, $value:literal) => {
        concat!(
            "SELECT k,",
            $value,
            " FROM kv WHERE k BETWEEN ?1 AND ?2 AND k <> ?3 ",
            "AND (?4 OR k <> ?1) AND (?5 OR k <> ?2) ORDER BY ",
            $order,
            " LIMIT ?6"
        )
    };
    ($order:literal) => {
        range_query!($order, "v")
    };
}

const RANGE_SQL: [&str; 2] = [range_query!("k ASC"), range_query!("k DESC")];

type Visitor<'a> = dyn FnMut(&[u8], &[u8]) -> bool + 'a;

fn visit_rows(
    db: &Connection,
    sql: &str,
    range: Range<'_>,
    visit: &mut Visitor<'_>,
) -> Result<(), Refusal> {
    let lo = bound(range.lo, &[]);
    let hi = bound(range.hi, &[255; MAX_KEY_BYTES + 1]);
    let limit = range.limit.min(i64::MAX as usize) as i64;
    let mut stmt = db.prepare_cached(sql).refusal()?;
    let args = params![lo.0, hi.0, EPOCH_KEY, !lo.1, !hi.1, limit];
    let mut rows = stmt.query(args).refusal()?;
    let mut body = None;
    while let Some(row) = rows.next().refusal()? {
        let key = blob(row, 0)?;
        let more = match row.get_ref(1).refusal()? {
            ValueRef::Blob(value) => visit(key, value),
            ValueRef::Integer(id) => {
                // The paused key cursor keeps its read transaction open, including
                // while the visitor reads on this connection.
                let stmt = match &mut body {
                    Some(stmt) => stmt,
                    slot @ None => slot.insert(db.prepare_cached(BODY_GET).refusal()?),
                };
                let mut bodies = stmt.query([id]).refusal()?;
                let row = bodies
                    .next()
                    .refusal()?
                    .ok_or_else(|| damaged("referenced body is missing"))?;
                visit(key, blob(row, 0)?)
            }
            _ => return Err(damaged("store value has an invalid cell type")),
        };
        if !more {
            break;
        }
    }
    Ok(())
}

fn blob<'a>(row: &'a Row<'_>, column: usize) -> Result<&'a [u8], Refusal> {
    let value = row.get_ref(column).refusal()?;
    value
        .as_blob()
        .map_err(|_| damaged("store row is not a blob"))
}

fn read(db: &Connection, key: &[u8]) -> Result<Option<Value>, Refusal> {
    let mut get = db.prepare_cached(GET).refusal()?;
    get.query_row([key], |row| row.get(0)).optional().refusal()
}

fn read_many(db: &Connection, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
    let mut get = db.prepare_cached(GET).refusal()?;
    let lookup = |key: &&[u8]| get.query_row([key], |row| row.get(0)).optional().refusal();
    keys.iter().map(lookup).collect()
}

fn read_epoch(db: &Connection) -> Result<(Epoch, u8), Refusal> {
    let mut get = db.prepare_cached(KEY_GET).refusal()?;
    let value: Option<Value> = get
        .query_row([EPOCH_KEY], |row| row.get(0))
        .optional()
        .refusal()?;
    if let Some([bytes @ .., stamp @ (0 | 1)]) = value.as_deref() {
        if let Ok(bytes) = bytes.try_into() {
            return Ok((Epoch::from_be_bytes(bytes), *stamp));
        }
    }
    Err(damaged("writer epoch is missing or damaged"))
}

fn write_epoch(db: &Connection, epoch: Epoch, stamp: u8) -> Result<(), Refusal> {
    let mut value = [0; 9];
    value[..8].copy_from_slice(&epoch.to_be_bytes());
    // A strict commit must produce a WAL frame even if the batch changes no user key.
    value[8] = stamp ^ 1;
    let mut put = db.prepare_cached(PUT).refusal()?;
    put.execute(params![EPOCH_KEY, value]).refusal().map(|_| ())
}

fn scalar<T: rusqlite::types::FromSql>(db: &Connection, sql: &str) -> Result<T, Refusal> {
    db.query_row(sql, [], |row| row.get(0)).refusal()
}

trait Checked<T> {
    fn refusal(self) -> Result<T, Refusal>;
}

impl<T> Checked<T> for rusqlite::Result<T> {
    fn refusal(self) -> Result<T, Refusal> {
        self.map_err(sqlite_refusal)
    }
}

fn damaged(reason: &str) -> Refusal {
    Refusal::CannotRecover(reason.into())
}

fn sqlite_refusal(error: rusqlite::Error) -> Refusal {
    use ErrorCode::*;
    match error.sqlite_error_code() {
        Some(DiskFull) => Refusal::Full,
        Some(DatabaseBusy | DatabaseLocked | OperationInterrupted) => Refusal::Busy,
        Some(SystemIoFailure | CannotOpen | PermissionDenied | ReadOnly) => {
            Refusal::HostFailure(error.to_string())
        }
        _ => Refusal::CannotRecover(error.to_string()),
    }
}

fn io_refusal(error: io::Error) -> Refusal {
    match error.kind() {
        io::ErrorKind::QuotaExceeded | io::ErrorKind::StorageFull => Refusal::Full,
        io::ErrorKind::WouldBlock => Refusal::Busy,
        io::ErrorKind::PermissionDenied => Refusal::AccessDenied(error.to_string()),
        _ => Refusal::HostFailure(error.to_string()),
    }
}

// The file host's size example includes this file by path, so the tests name theirs.
#[cfg(test)]
#[path = "native/tests/mod.rs"]
mod tests;

#[cfg(test)]
#[test]
fn checked_open_reads_committed_wal_without_touching_files() {
    use rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE;

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (mut store, epoch) = SqliteDirectory.open_next(dir).unwrap();
    store
        .db
        .set_db_config(SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .unwrap();
    let batch = Batch::new([exact_store_api::Operation::Put(
        b"key".to_vec(),
        b"value".to_vec(),
    )])
    .unwrap();
    store.commit(&batch, Durability::Strict).unwrap();
    drop(store);
    fs::remove_file(dir.join(SIDECARS[1])).unwrap();
    let snapshot = || {
        fs::read_dir(dir)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (entry.file_name(), fs::read(entry.path()).unwrap())
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let before = snapshot();
    assert!(dir.join(WAL).exists());
    let mut called = false;
    let refused = SqliteDirectory
        .open_next_when(dir, &mut |store| {
            called = true;
            assert_eq!(
                store.read(b"key").unwrap().as_deref(),
                Some(b"value".as_slice())
            );
            assert_eq!(SqliteDirectory.open_next(dir).err(), Some(Refusal::Busy));
            OpenDecision::Reject
        })
        .unwrap();
    assert!(called && refused.is_none());
    assert_eq!(snapshot(), before);
    let (store, next) = SqliteDirectory
        .open_next_when(dir, &mut |store| {
            assert_eq!(store.read(b"key").unwrap(), Some(b"value".to_vec()));
            OpenDecision::Accept
        })
        .unwrap()
        .unwrap();
    assert_eq!(next, epoch + 1);
    assert_eq!(
        store.get(b"key").unwrap().as_deref(),
        Some(b"value".as_slice())
    );
}
