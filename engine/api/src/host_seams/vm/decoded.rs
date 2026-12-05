//! Instructions kept decoded for the rest of one evaluation. A `Map` or
//! `Filter` callback's body runs once per item; from its first item on, each
//! instruction read is kept, within [`CODE`] and [`KEPT`], and not decoded
//! again for the next item.

use crate::host_seams::machine::Instruction;

/// The longest code kept by either operand cache, in bytes: a plan is
/// untrusted, and each position table costs two bytes a byte.
pub(super) const CODE: usize = 1 << 16;

/// The most instructions either cache keeps; the rest decode as they are read.
pub(super) const KEPT: usize = 4096;

/// What [`super::Run::fetch`] decoded, by position, once
/// [`Decoded::start`] has been called (a callback's first item begins).
#[derive(Default)]
pub(super) struct Decoded {
    len: usize,
    /// By byte position: 1 + the instruction's index in `list`, or 0; empty
    /// until an instruction needs keeping.
    at: Vec<u16>,
    /// Each decoded instruction and the position after it.
    list: Vec<(Instruction, usize)>,
}

impl Decoded {
    /// Enable caching for code no longer than [`CODE`]. Storage is allocated
    /// only when a fetch misses the shared pool.
    #[inline]
    pub(super) fn start(&mut self, len: usize) {
        if len <= CODE {
            self.len = len;
        }
    }

    /// The instruction at `pos` and the position after it, if kept.
    #[inline]
    pub(super) fn get(&self, pos: usize) -> Option<(Instruction, usize)> {
        match self.at.get(pos) {
            Some(&k) if k != 0 => self.list.get(k as usize - 1).copied(),
            _ => None,
        }
    }

    /// Keep the instruction at `pos`, once started and while fewer than
    /// [`KEPT`] are.
    #[inline]
    pub(super) fn keep(&mut self, pos: usize, ins: Instruction, next: usize) {
        if self.list.len() >= KEPT || pos >= self.len {
            return;
        }
        if self.at.is_empty() {
            // Exact: storage reused for a longer body would otherwise double.
            self.at.reserve_exact(self.len);
            self.at.resize(self.len, 0);
        }
        self.list.push((ins, next));
        self.at[pos] = self.list.len() as u16;
    }

    /// Empty, its storage kept for the next evaluation.
    pub(super) fn clear(&mut self) {
        self.len = 0;
        self.at.clear();
        self.list.clear();
    }
}
