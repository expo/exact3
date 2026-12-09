//! Presence occupancy vocabulary for store entries (LLP 1133.010 D5).

pub use exact_grants::{Policy, Presence};

/// What the store knows of a presence name (D5): never its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occupancy {
    /// Nothing is kept.
    Absent,
    /// Kept in the plain store: an `optional` name the person left unlocked.
    Plain,
    /// Awaiting reconciliation or a plain copy's move to locked (D4): its
    /// bytes are kept out of the store as a locked value's are.
    Pending,
    /// Kept under the name's policy.
    Locked,
}

impl Occupancy {
    /// The word the store's snapshot and inspection state use.
    pub fn word(self) -> &'static str {
        match self {
            Occupancy::Absent => "absent",
            Occupancy::Plain => "plain",
            Occupancy::Pending => "pending",
            Occupancy::Locked => "locked",
        }
    }

    /// The occupancy a snapshot entry names.
    pub fn from_word(word: &[u8]) -> Option<Occupancy> {
        [
            Occupancy::Absent,
            Occupancy::Plain,
            Occupancy::Pending,
            Occupancy::Locked,
        ]
        .into_iter()
        .find(|o| o.word().as_bytes() == word)
    }

    /// Locked or awaiting the move to it: `store.locked` is true, and the
    /// value never enters the store.
    pub fn locked(self) -> bool {
        matches!(self, Occupancy::Locked | Occupancy::Pending)
    }
}
