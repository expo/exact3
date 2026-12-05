//! The synced collection owner and its typed store boundary (LLP 1203.000 §3).

mod outbox;
mod owner;
mod pace;
mod records;
mod session;
mod stored;

pub use outbox::*;
pub use owner::*;
pub use pace::*;
pub use records::*;
pub use session::*;
pub use stored::*;

pub type Installation = [u8; 16];

/// The limits of LLP 1203.000 §5.1, and PENDING: pending actions and kept refusals together
/// (64 in version 1). The search runs small values. A store is opened with the same limits
/// every time, each is at least 1, and `pending` is at most `kept`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Limits {
    pub run: u16,
    pub kept: u16,
    pub rows: u16,
    pub gone: u16,
    pub pending: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Handle {
    pub installation: Installation,
    pub number: u64,
}

/// An edit to a device-only collection: a key, and its new value or its removal.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Edit {
    pub key: Vec<u8>,
    pub value: Option<Vec<u8>>,
}

/// What an app asks for. The caller supplies the key of a new row.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Intent {
    Add { key: Vec<u8>, title: Vec<u8> },
    Replace { key: Vec<u8>, title: Vec<u8> },
    Remove { key: Vec<u8> },
    Append { key: Vec<u8>, text: Vec<u8> },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ViewRow {
    pub key: Vec<u8>,
    /// The row in the collection's codec.
    pub row: Vec<u8>,
    pub pending: bool,
}

/// Where a read of the view starts, in key order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start<'a> {
    /// The first row.
    Low,
    /// The first row whose key is these bytes or sorts after them.
    At(&'a [u8]),
    /// The first row whose key sorts after these bytes.
    After(&'a [u8]),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Poll {
    NotThisStores,
    NotSaved,
    Pending,
    Refused(u8),
    Settled,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Write {
    pub handle: Handle,
    /// `None` while pending; the reason once refused.
    pub refused: Option<u8>,
    pub operation: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotSaved {
    NotAnOperation,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotInstalled {
    NothingNew,
    RefusedByServer(u8),
    WrongPeer,
    CopiedStore,
    NotAReply,
}
