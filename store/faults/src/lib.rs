//! The crash explorer of LLP 1172.026.004.000.
#![forbid(unsafe_code)]

mod crash;
mod disk;
mod explorer;

pub use crash::States;
pub use disk::{Call, Crash, Files, Image, UNIT};
pub use explorer::{explore, generated, replay};

use exact_store_files::{FileNumber, Refusal};

pub type Rows = Vec<(Vec<u8>, Vec<u8>)>;

#[derive(Clone, Debug)]
pub enum Edit {
    Put(Vec<u8>, Vec<u8>),
    Delete(Vec<u8>),
}

#[derive(Clone, Copy, Debug)]
pub enum Durability {
    Strict,
    Relaxed,
}

#[derive(Clone, Debug)]
pub enum Step {
    Commit(Durability, Vec<Edit>),
    Refuse(Call, Durability, Vec<Edit>),
    Takeover(u64),
    Stale(Durability, Vec<Edit>),
    Corrupt {
        commit: usize,
        file: FileNumber,
        offset: u64,
        bit: u8,
        must_refuse: bool,
    },
    /// Judge damage by whether this post-flush boundary record survives whole.
    CorruptAfterFlush {
        commit: usize,
        file: FileNumber,
        offset: u64,
        bit: u8,
        witness: std::ops::Range<usize>,
    },
}

#[derive(Debug)]
pub enum OpenError {
    CannotRecover,
    File(Refusal),
    /// The accepted prefix is intact; the attempted tail cut may persist.
    Repair(Refusal),
}

pub trait Subject: Sized {
    fn open(files: Files, epoch: u64) -> Result<Self, OpenError>;
    fn commit(&mut self, durability: Durability, edits: &[Edit]) -> Result<(), Refusal>;
    fn entries(&self) -> Rows;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rule {
    Strict,
    WholePrefix,
    Refusal,
    Fence,
    Input,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub exhaustive: usize,
    pub samples: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Report {
    pub exhaustive_points: usize,
    pub sampled_points: usize,
    pub exhaustive_states: usize,
    pub sampled_states: usize,
    pub script: Coverage,
    pub recovery: Coverage,
}

impl Report {
    fn totals(mut self) -> Self {
        self.exhaustive_points = self.script.exhaustive.0 + self.recovery.exhaustive.0;
        self.exhaustive_states = self.script.exhaustive.1 + self.recovery.exhaustive.1;
        self.sampled_points = self.script.sampled.0 + self.recovery.sampled.0;
        self.sampled_states = self.script.sampled.1 + self.recovery.sampled.1;
        self
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Coverage {
    /// (Crash points, distinct images counted once per point.)
    pub exhaustive: (usize, usize),
    pub sampled: (usize, usize),
}

#[derive(Debug)]
pub struct Finding {
    pub line: String,
    pub rule: Rule,
    pub report: Report,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.line)
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        let mut x = if self.0 == 0 {
            0x9e3779b97f4a7c15
        } else {
            self.0
        };
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545f4914f6cdd1d) % n as u64) as usize
    }
}

mod native;
pub use native::{masks, NativeCut, NativeOp};
