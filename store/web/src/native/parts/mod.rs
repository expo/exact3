//! Runs as lists of key-range parts (LLP 1172.026.004.002.000 K1 to K3): the plan of a job,
//! the cutter of its output and the paged table of a run's parts. Nothing here reads or
//! writes a file: rows, parts and pages are handed in and out by the caller.
//!
//! A job is planned and written in one pass, a component at a time:
//!
//! - [`Plan`] takes the frozen log's keys (or none) and the part lists of the job's
//!   input runs, newest first, and yields [`Step`]s in key order: a part that meets no
//!   other input moves, and each connected component of the rest is read together.
//! - [`Cutter`] takes, in key order, each row the job writes and each part it moves,
//!   with the part lists of the runs older than the output, and yields [`Out`]s: the
//!   parts of the output run, written or moved, with the floor of §2.3 applied.
//! - [`table`] encodes a run's list as a tree of 4 KiB pages and rewrites the pages a
//!   job changes.
//!
//! The writer's contract is in `INTERFACE.md`.
mod cut;
mod plan;
pub mod table;

pub use cut::{Cutter, Out, Source};
pub use plan::{Keys, Plan, Step};

/// A part as its run's table lists it (§2.4): where it lies, its footer's checksum, its
/// inclusive key interval, and what the level rules sum.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub file: u32,
    pub offset: u64,
    pub length: u32,
    pub checksum: u32,
    pub first: Vec<u8>,
    pub last: Vec<u8>,
    pub rows: u64,
    pub deletes: u64,
    /// The longest stretch of deletes one after another in the part.
    pub stretch: u64,
    /// The stretches at the first and last rows. `rows == deletes` means all deletes.
    pub leading_deletes: u64,
    pub trailing_deletes: u64,
}

/// Limits on summed charges: the `cap` (256 KiB), and the `floor` under which a part
/// takes a neighbour of its family (53 KiB).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub cap: u64,
    pub floor: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            cap: 256 << 10,
            floor: 53 << 10,
        }
    }
}

/// The key families a store is told at open, as the first key of each: a key belongs to
/// the last family whose first key is at or below it, and keys below every first key to
/// family 0. The collection's prefixes `C7/01`, `C7/02`, `C7/03` to `C7/05` and `S3` are
/// the starts `C7/01`, `C7/02`, `C7/03`, `C7/06`, `S3` and `S4`. No start is one family.
#[derive(Clone, Debug, Default)]
pub struct Families(Vec<Vec<u8>>);

impl Families {
    /// `starts` in ascending order.
    pub fn new(starts: Vec<Vec<u8>>) -> Self {
        debug_assert!(starts.windows(2).all(|w| w[0] < w[1]));
        Self(starts)
    }

    pub fn of(&self, key: &[u8]) -> usize {
        self.0.partition_point(|start| start.as_slice() <= key)
    }
}

/// The mutations each check refuses (LLP 1177.010 W1), compiled only into checks.
#[cfg(any(test, feature = "observe"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Seed {
    #[default]
    None,
    /// Overlap decided by a part's first key only.
    FirstKeyOnly,
    /// A part that touches a component at one key moves.
    TouchMoves,
    /// A lookup that takes the part before one whose first key it asks for.
    NextAtBoundary,
    /// Every input of a job in one component.
    RewriteAll,
    /// The log's split and the gap cut scan every part of every run at each key.
    ScanGaps,
    /// No gap cut.
    NoGapCut,
    /// A small part takes only a neighbour that is already written.
    FloorOnlyWritten,
    /// A small part with one neighbour of its family takes it across a gap.
    LoneCrossesGap,
    /// A table rewrite writes every page.
    WholeTable,
    /// A lookup reads every leaf before the one it wants.
    ScanLeaves,
    /// The longest stretch counts only deletes within an entry.
    PartStretchOnly,
    /// The test writer applies the split in raw bytes.
    SplitRawBytes,
}

#[cfg(test)]
#[path = "../../../tests/native_parts/mod.rs"]
mod checks;
