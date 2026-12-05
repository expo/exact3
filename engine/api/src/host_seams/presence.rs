//! Presence secret occupancy shared by the store seam (LLP 1210.000 D1).

/// What the runner knows of a presence name (D5): never its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occupancy {
    /// Nothing is kept.
    Absent,
    /// Kept in the plain store: an `optional` name the person left unlocked.
    Plain,
    /// Awaiting reconciliation or a plain copy's move to locked (D4): its
    /// bytes are kept out of the runner as a locked value's are.
    Pending,
    /// Kept under the name's policy.
    Locked,
}

impl Occupancy {
    /// The word the store's snapshot and the agent's `state` use.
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
    /// value never enters the runner.
    pub fn locked(self) -> bool {
        matches!(self, Occupancy::Locked | Occupancy::Pending)
    }
}
