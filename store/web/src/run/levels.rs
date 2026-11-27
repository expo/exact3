//! A part of native format 2 is format 1's run whose pages are read `LIFT` levels up: a
//! leaf entry there holds the CRC-32C of the block it names after its filter, 34 bytes
//! before its key, and a read compares it with the block's own (LLP 1172.026.004.002.001
//! §5). Every test of a page's level is one of these macros, so a build without the native
//! store reads a run exactly as format 1 alone does.
#[cfg(unix)]
use super::*;

#[cfg(not(unix))]
mod format1 {
    /// Whether a page of `level` holds leaf entries.
    macro_rules! leaf {
        ($level:expr) => {
            ($level == 1)
        };
    }
    macro_rules! upper {
        ($level:expr) => {
            ($level > 1)
        };
    }
    /// The bytes before the key of an entry of a page of `level`, and of its children.
    macro_rules! head {
        ($level:expr) => {
            if $level > 1 {
                UPPER
            } else {
                LEAF
            }
        };
    }
    macro_rules! child {
        ($level:expr) => {
            if $level > 2 {
                UPPER
            } else {
                LEAF
            }
        };
    }
    /// Where an entry's checksum begins, and where its filter ends.
    macro_rules! sum_at {
        ($level:expr) => {
            14
        };
    }
    macro_rules! filter_end {
        ($level:expr, $head:expr) => {
            $head
        };
    }
    /// What an open is told of the run, and the level its root reads at.
    macro_rules! order {
        ($newer:ident, $oldest:ident, $lift:ident) => {
            ($newer, $oldest)
        };
    }
    macro_rules! lifted {
        ($depth:expr, $lift:ident) => {
            $depth
        };
    }
    /// Whether a block read is the one its leaf entry names.
    macro_rules! same {
        ($filters:expr, $run:expr, $block:expr, $bytes:expr) => {
            $filters
        };
    }
    /// What a tree being written puts before a leaf entry's key, the level its leaves read
    /// at, and its depth as the footer states it.
    macro_rules! before {
        ($named:expr) => {
            LEAF
        };
    }
    macro_rules! bottom {
        ($depth:expr) => {
            1
        };
    }
    macro_rules! real {
        ($depth:expr) => {
            $depth
        };
    }
    pub(crate) use {
        before, bottom, child, filter_end, head, leaf, lifted, order, real, same, sum_at, upper,
    };
    pub(crate) type Order = (Result<u64, u64>, bool);
}
#[cfg(not(unix))]
pub(crate) use format1::*;

/// How far up a part's pages are read. A run's depth is at most `MAX_DEPTH`, below it.
#[cfg(unix)]
pub(crate) const LIFT: usize = 64;

#[cfg(unix)]
mod parts {
    macro_rules! leaf {
        ($level:expr) => {
            ($level % LIFT == 1)
        };
    }
    macro_rules! upper {
        ($level:expr) => {
            ($level % LIFT > 1)
        };
    }
    macro_rules! head {
        ($level:expr) => {
            if $level % LIFT > 1 {
                UPPER
            } else if $level > LIFT {
                LEAF + CHECKSUM
            } else {
                LEAF
            }
        };
    }
    macro_rules! child {
        ($level:expr) => {
            if $level % LIFT > 2 {
                UPPER
            } else if $level > LIFT {
                LEAF + CHECKSUM
            } else {
                LEAF
            }
        };
    }
    macro_rules! sum_at {
        ($level:expr) => {
            if $level % LIFT == 1 {
                LEAF
            } else {
                14
            }
        };
    }
    macro_rules! filter_end {
        ($level:expr, $head:expr) => {
            if $level % LIFT == 1 {
                LEAF
            } else {
                $head
            }
        };
    }
    macro_rules! order {
        ($newer:ident, $oldest:ident, $lift:ident) => {
            ($newer, $oldest, $lift)
        };
    }
    macro_rules! lifted {
        ($depth:expr, $lift:ident) => {
            $depth + $lift
        };
    }
    macro_rules! same {
        ($filters:expr, $run:expr, $block:expr, $bytes:expr) => {
            $filters && bound($run, $block, $bytes)
        };
    }
    macro_rules! before {
        ($named:expr) => {
            14 + $named.len()
        };
    }
    macro_rules! bottom {
        ($depth:expr) => {
            $depth + 1
        };
    }
    macro_rules! real {
        ($depth:expr) => {
            $depth % LIFT
        };
    }
    pub(crate) use {
        before, bottom, child, filter_end, head, leaf, lifted, order, real, same, sum_at, upper,
    };
    /// What an open is told: the newer run's last commit or the logs' first, whether the
    /// run is the oldest, and how far up its pages are read: zero for format 1's run.
    pub(crate) type Order = (Result<u64, u64>, bool, usize);
}
#[cfg(unix)]
pub(crate) use parts::*;

/// A part's leaf entry states the checksum its block closes with. A part read twice `LIFT`
/// up is a seeded reader that does not compare them.
#[cfg(unix)]
pub(crate) fn bound(run: &Run, block: &Entry<'_>, bytes: &[u8]) -> bool {
    let lift = run.root.level / LIFT * LIFT;
    let stated = bytes
        .len()
        .checked_sub(CHECKSUM)
        .and_then(|end| u32_at(bytes, end));
    lift == 0 || (cfg!(feature = "observe") && lift == 2 * LIFT) || stated == Some(block.sum)
}

#[cfg(unix)]
impl Tree {
    /// The index of a part being written, whose leaf entries carry their blocks' sums.
    pub(crate) fn part(wide: Rc<Wide>) -> Self {
        Self {
            depth: LIFT,
            wide: Some(wide),
            ..Self::default()
        }
    }
}

#[cfg(unix)]
impl BlockBuilder {
    /// As `finish`, for a part: the leaf entry holds the block's checksum after its filter.
    pub(crate) fn finish_part(
        mut self,
        at: u64,
        tree: &mut Tree,
        wide: Option<&Wide>,
    ) -> Result<Vec<u8>, Refusal> {
        let sum = append_checksum(&mut self.bytes, wide);
        let (first, _) = decode_entry(&mut self.bytes.as_slice())
            .ok_or_else(|| damage("missing first run block entry"))?;
        let mut named = self.filter.to_vec();
        named.extend(sum.to_le_bytes());
        tree.push(first, at, self.bytes.len(), &named);
        Ok(self.bytes)
    }
}
