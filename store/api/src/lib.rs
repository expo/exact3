//! The synchronous byte-store interface in LLP 1172.026.004 §2.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;
pub use std::ops::Bound;
use std::path::Path;

pub const MAX_KEY_BYTES: usize = 1_024;
pub const ENTRY_HEADER_BYTES: usize = 6;
pub const MAX_BATCH_BYTES: usize = 4 * 1_024 * 1_024;

/// Keys beginning with this prefix belong to the store's metadata.
pub const RESERVED_PREFIX: &[u8] = b"\0exact-store\0";

pub type Epoch = u64;
pub type Value = Vec<u8>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Durability {
    Strict,
    Relaxed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Space {
    pub disk: u64,
    pub reclaimable: u64,
    pub allowance: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    KeyOutOfBounds {
        bytes: usize,
    },
    ReservedKey,
    BatchOutOfBounds,
    Superseded {
        requested: Epoch,
        recorded: Epoch,
    },
    Busy,
    Full,
    HostFailure(String),
    /// The system denied access to a store file. The caller decides whether waiting helps.
    #[cfg(not(target_arch = "wasm32"))]
    AccessDenied(String),
    NotAByteStore,
    UnsupportedFormat {
        version: u32,
    },
    #[cfg(not(target_arch = "wasm32"))]
    DifferentStoreKind {
        found: StoreKind,
    },
    #[cfg(not(target_arch = "wasm32"))]
    DifferentPartition,
    CannotRecover(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoreKind {
    NumberedFiles,
    NativeFileDirectory,
    Sqlite,
}

impl fmt::Display for StoreKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NumberedFiles => "numbered files of format 1",
            Self::NativeFileDirectory => "the native file directory of format 2",
            Self::Sqlite => "a SQLite store",
        })
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeyOutOfBounds { bytes } => {
                write!(f, "key has {bytes} bytes; use 1 to {MAX_KEY_BYTES} bytes")
            }
            Self::ReservedKey => f.write_str("key has the store metadata prefix; use another key"),
            Self::BatchOutOfBounds => {
                write!(f, "batch exceeds {MAX_BATCH_BYTES} bytes; reduce the batch")
            }
            Self::Superseded {
                requested,
                recorded,
            } => {
                write!(
                    f,
                    "epoch {requested} was superseded by {recorded}; open as the current writer"
                )
            }
            Self::Busy => f.write_str("store is busy; retry"),
            Self::Full => f.write_str("store is full; make space before retrying"),
            Self::HostFailure(reason) => write!(f, "store I/O failed: {reason}"),
            #[cfg(not(target_arch = "wasm32"))]
            Self::AccessDenied(reason) => write!(f, "store I/O failed: {reason}"),
            Self::NotAByteStore => f.write_str("file is not a byte store; use another directory"),
            Self::UnsupportedFormat { version } => {
                write!(
                    f,
                    "store format {version} is unsupported; use a compatible build"
                )
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::DifferentStoreKind { found } => {
                write!(
                    f,
                    "Directory holds {found}. Open it with that kind of store."
                )
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::DifferentPartition => f.write_str("the directory holds another partition"),
            Self::CannotRecover(reason) => write!(f, "store cannot recover: {reason}"),
        }
    }
}

impl std::error::Error for Refusal {}

pub fn validate_key(key: &[u8]) -> Result<(), Refusal> {
    if !(1..=MAX_KEY_BYTES).contains(&key.len()) {
        return Err(Refusal::KeyOutOfBounds { bytes: key.len() });
    }
    if key.starts_with(RESERVED_PREFIX) {
        return Err(Refusal::ReservedKey);
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Operation {
    Put(Vec<u8>, Value),
    Delete(Vec<u8>),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Batch(BTreeMap<Vec<u8>, Option<Value>>);

impl Batch {
    /// Charges each submitted entry's header, key and value, including overwritten operations.
    pub fn new(operations: impl IntoIterator<Item = Operation>) -> Result<Self, Refusal> {
        let mut batch = Self::default();
        let mut remaining = MAX_BATCH_BYTES;
        for operation in operations {
            let (key, value) = match operation {
                Operation::Put(key, value) => (key, Some(value)),
                Operation::Delete(key) => (key, None),
            };
            validate_key(&key)?;
            remaining = remaining
                .checked_sub(ENTRY_HEADER_BYTES + key.len())
                .and_then(|bytes| bytes.checked_sub(value.as_ref().map_or(0, Vec::len)))
                .ok_or(Refusal::BatchOutOfBounds)?;
            batch.0.insert(key, value);
        }
        Ok(batch)
    }

    pub fn entries(&self) -> impl Iterator<Item = (&[u8], Option<&[u8]>)> {
        self.0
            .iter()
            .map(|(key, value)| (key.as_slice(), value.as_deref()))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Range<'a> {
    pub lo: Bound<&'a [u8]>,
    pub hi: Bound<&'a [u8]>,
    pub limit: usize,
    pub reverse: bool,
}

impl Range<'_> {
    /// Validates both bounds and reports whether the range can contain entries.
    pub fn has_entries(self) -> Result<bool, Refusal> {
        for bound in [self.lo, self.hi] {
            if let Bound::Included(key) | Bound::Excluded(key) = bound {
                validate_key(key)?;
            }
        }
        let ordered = match (self.lo, self.hi) {
            (Bound::Unbounded, _) | (_, Bound::Unbounded) => true,
            (Bound::Included(lo), Bound::Included(hi)) => lo <= hi,
            (
                Bound::Included(lo) | Bound::Excluded(lo),
                Bound::Included(hi) | Bound::Excluded(hi),
            ) => lo < hi,
        };
        Ok(self.limit > 0 && ordered)
    }
}

pub trait Store {
    /// True when every entry this handle read at open is held as a strict commit that
    /// returned is held: no power cut after the open returned takes any of it back.
    /// False is always a correct answer.
    fn opened_durable(&self) -> bool {
        false
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal>;
    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal>;
    /// Visits borrowed entries. Returning false stops the range after this entry.
    /// The visitor may call `get`, `get_many`, `range` and `space` on this handle.
    /// Those reads see the same committed state as the outer range.
    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal>;
    /// A failure at or after the first visible write may leave the batch committed or absent.
    /// The handle refuses later commits with the same failure until reopened.
    /// A refusal before the first visible write leaves the batch absent and the handle usable.
    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal>;
    /// Runs one bounded maintenance slice. True means more work is owed.
    fn maintain(&mut self) -> Result<bool, Refusal>;
    /// Inspects storage without reading any key or value.
    fn space(&self) -> Result<Space, Refusal>;
}

/// Byte reads available to an admission check under an exclusive directory lease.
pub trait StoreRead {
    fn read(&self, key: &[u8]) -> Result<Option<Value>, Refusal>;
    fn read_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal>;
    fn visit(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal>;
}

impl<S: Store> StoreRead for S {
    fn read(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.get(key)
    }

    fn read_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.get_many(keys)
    }

    fn visit(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.range(range, visit)
    }
}

/// A directory with no committed store reads as empty during admission.
pub struct EmptyStore;

impl StoreRead for EmptyStore {
    fn read(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        validate_key(key).map(|()| None)
    }

    fn read_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        keys.iter().map(|key| self.read(key)).collect()
    }

    fn visit(
        &self,
        range: Range<'_>,
        _: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        range.has_entries().map(|_| ())
    }
}

pub enum OpenDecision {
    Reject,
    Accept,
    Commit(Batch),
}

pub type Admission<'a> = dyn FnMut(&dyn StoreRead) -> OpenDecision + 'a;

/// A directory can belong to the filesystem or to a caller-owned registry.
pub trait StoreDirectory {
    /// Drop and `close` release this handle's directory lease before returning,
    /// even during a concurrent process spawn. An exclusive open can then take
    /// the lease immediately if no other handle holds it.
    type Handle: Store;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Self::Handle, Refusal>;
    /// Opens as the directory's next writer. Under one exclusive lease: reads the recorded
    /// epoch, claims its successor and returns the handle with the epoch claimed. A
    /// directory with no store is created at epoch 1.
    ///
    /// The epoch returned is above every epoch an earlier `open_next` returned and every
    /// epoch any `open` recorded since the directory's store was created or last
    /// destroyed. That is the whole guarantee: an `open` at the epoch returned is, to the
    /// store, the same writer opening again, whoever calls it. A destroy starts the
    /// epochs again, so its caller has ended every writer of the directory first.
    fn open_next(&self, dir: &Path) -> Result<(Self::Handle, Epoch), Refusal>;

    /// Like `open_next`, but checks the existing store under the same exclusive lease
    /// before writing anything. A rejected admission returns `Ok(None)` and leaves
    /// the store and its epoch unchanged. A supplied batch is committed strictly
    /// before the next epoch is recorded or together with it.
    /// If another opener installs a store before the first lease is acquired, an
    /// admission of the empty directory is checked again on that store.
    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal>;

    fn close(&self, store: Self::Handle) -> Result<(), Refusal>;
    fn destroy(&self, dir: &Path) -> Result<(), Refusal>;
}
