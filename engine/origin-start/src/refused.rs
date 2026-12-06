//! Why a start was refused: the sentence a host shows, and whether a retry may succeed.
//!
//! The store says why it refused through `Refusal`. A lease another writer holds is
//! `Busy`, on the native directory and on SQLite alike. A file the system will not let the
//! store touch is `AccessDenied` (a device locked since it restarted), which may succeed once
//! access is allowed. Any other I/O failure is `HostFailure` with the platform's text, which
//! may succeed later. Rows another app or
//! collection wrote are the native directory's `DifferentPartition`, which no retry changes.

use exact_collection_api::origin::StoreWhy;
use exact_collection_door::OriginRefusal;
use exact_partition_writer::Refused;
use exact_store_api::Refusal;
use std::fmt;
use std::path::{Path, PathBuf};

/// A start refused: the collection's name (empty when the envelope does not decode), the
/// partition's directory, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct StartRefused {
    pub name: String,
    pub path: PathBuf,
    pub why: Why,
}

/// Why a start was refused.
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// The envelope does not decode as a collection plan.
    Envelope(String),
    /// The plan states no app id, under which a collection is kept.
    NoAppId,
    /// The host's catalog refused the plan.
    Catalog(String),
    /// The host's engine refused to open at the writer's epoch.
    Engine(String),
    /// An account origin requires a directory selected for the account.
    AccountDirectory,
    /// An executable account source requires an account partition.
    AccountSource(String),
    /// The store or the writer refused the launch or the start's open.
    Store(Refused),
    /// Another declaration of the collection's shape wrote its rows.
    Descriptor,
    /// The rows are another app's collection: the app id and the collection name the
    /// store's catalog holds.
    OtherApp { app: Box<str>, name: Box<str> },
    /// The partition's directory is not an absolute path.
    Relative,
    /// The account key cannot name a directory.
    AccountKey,
    /// No report came within the host's bound.
    Silent,
}

/// Whether a start refused may succeed if it is tried again unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    /// The store may open later: its files are locked or held, it is full, or it did not
    /// answer in time.
    Later,
    /// The same build on the same files is refused again.
    Never,
}

impl Why {
    /// Report a collection whose product links do not match its admitted plan.
    pub fn product_links(name: &str) -> Self {
        Self::Store(Refused::Partition(OriginRefusal::ProductLinks {
            name: name.into(),
        }))
    }
}

impl StartRefused {
    /// Report a failure to decode a collection before startup.
    pub fn envelope(path: &Path, error: exact_plan::collection::Error) -> Self {
        let (name, why) = match error {
            exact_plan::collection::Error::ProductLinks { name } => {
                let why = Why::product_links(&name);
                (name, why)
            }
            error => (String::new(), Why::Envelope(error.to_string())),
        };
        Self {
            name,
            why,
            path: path.into(),
        }
    }

    /// The sentence a host shows. It names the collection and no file: not the partition's
    /// directory, which on a device is a container path no person is shown (`path` stays
    /// for the host's log), and no development file (a host adds its remedy). A catalog's,
    /// an engine's and the store's reasons are passed through as their own text.
    pub fn message(&self) -> String {
        let Self { name, why, .. } = self;
        match why {
            Why::Envelope(e) => format!("the app's collection envelope does not open: {e}"),
            Why::NoAppId => {
                format!(
                    "the collection `{name}` is kept under the app's id, and the app states none"
                )
            }
            Why::Catalog(e) | Why::Engine(e) => format!("the collection `{name}` cannot open: {e}"),
            Why::AccountDirectory => format!(
                "the collection `{name}` requires an account-capable directory. Select a host with account support."
            ),
            Why::AccountSource(source) => format!(
                "the collection `{name}` uses `{source}`. Declare `partition account keep-sealed` and select a host with account support."
            ),
            Why::Store(why @ Refused::Partition(OriginRefusal::ProductLinks { .. })) => {
                why.to_string()
            }
            #[cfg(not(target_arch = "wasm32"))]
            // The system's text can name a file, so it stays in `why` for the host's log.
            Why::Store(Refused::Store(Refusal::AccessDenied(_))) => format!(
                "the collection `{name}` cannot open while the system denies access to its files, \
                 as on a device locked since it restarted; it opens once access is allowed"
            ),
            Why::Store(why) => format!("the collection `{name}` cannot open: {why}"),
            Why::Descriptor => format!(
                "the collection `{name}` was written by another declaration of its shape, and \
                 this build has no migration yet"
            ),
            Why::OtherApp { app, name: stored } => format!(
                "the rows of the collection `{name}` are the collection `{stored}` of the app \
                 with id `{app}`"
            ),
            Why::Relative => format!(
                "the collection `{name}`'s directory is not absolute: a host gives an absolute \
                 path"
            ),
            Why::AccountKey => format!(
                "the collection `{name}` needs an account key of 64 lowercase hexadecimal digits"
            ),
            Why::Silent => format!("the collection `{name}`'s writer did not answer in time"),
        }
    }

    /// Whether trying the start again may succeed.
    pub fn retry(&self) -> Retry {
        match &self.why {
            Why::Envelope(_)
            | Why::NoAppId
            | Why::Catalog(_)
            | Why::Engine(_)
            | Why::AccountDirectory
            | Why::AccountSource(_)
            | Why::Descriptor
            | Why::OtherApp { .. }
            | Why::AccountKey
            | Why::Relative => Retry::Never,
            Why::Silent => Retry::Later,
            Why::Store(why) => writer(why),
        }
    }
}

impl fmt::Display for StartRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

/// A writer's refusal: the store's, the origin's, or the writer's own. A writer that
/// stopped or was full is a new writer away; a read over its limit is a defect.
fn writer(why: &Refused) -> Retry {
    match why {
        Refused::Store(why) => store(why),
        Refused::Partition(why) | Refused::Origin(why) => origin(why),
        Refused::Ended | Refused::Full => Retry::Later,
        Refused::ReadLimit(_) => Retry::Never,
        _ => Retry::Never,
    }
}

fn store(why: &Refusal) -> Retry {
    match why {
        // A file the system will not let the store touch: a device locked since it restarted
        // allows it once unlocked.
        #[cfg(not(target_arch = "wasm32"))]
        Refusal::AccessDenied(_) => Retry::Later,
        Refusal::Busy | Refusal::Full | Refusal::HostFailure(_) | Refusal::Superseded { .. } => {
            Retry::Later
        }
        Refusal::KeyOutOfBounds { .. }
        | Refusal::ReservedKey
        | Refusal::BatchOutOfBounds
        | Refusal::NotAByteStore
        | Refusal::UnsupportedFormat { .. }
        | Refusal::DifferentPartition
        | Refusal::CannotRecover(_) => Retry::Never,
        #[cfg(not(target_arch = "wasm32"))]
        Refusal::DifferentStoreKind { .. } => Retry::Never,
    }
}

/// The origin's refusal at its open: a store that was busy, full or failed may open later,
/// and so may one a new writer recovers; the rest describe the files or the plan.
fn origin(why: &OriginRefusal) -> Retry {
    match why {
        OriginRefusal::RecoveryRequired => Retry::Later,
        OriginRefusal::Store(why) => match why {
            StoreWhy::OpenAsCurrentWriter
            | StoreWhy::RetryWhenAvailable
            | StoreWhy::FreeSpaceAndRetry
            | StoreWhy::ReopenStore => Retry::Later,
            StoreWhy::CorrectKeySize
            | StoreWhy::UseApplicationKey
            | StoreWhy::ReduceBatch
            | StoreWhy::UseByteStoreDirectory
            | StoreWhy::UseCompatibleBuild
            | StoreWhy::RestoreIntactStore => Retry::Never,
        },
        OriginRefusal::SourceAssigned
        | OriginRefusal::ProductLinks { .. }
        | OriginRefusal::IdCollision
        | OriginRefusal::InvalidCatalog
        | OriginRefusal::Descriptor
        | OriginRefusal::OtherApp { .. }
        | OriginRefusal::NotOpen
        | OriginRefusal::Damaged
        | OriginRefusal::EditSize(_)
        | OriginRefusal::KeyPresent { .. }
        | OriginRefusal::KeyMissing { .. }
        | OriginRefusal::InvalidWrite { .. }
        | OriginRefusal::InvalidWindow(_) => Retry::Never,
    }
}
