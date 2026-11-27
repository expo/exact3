//! Where a job's output parts end (LLP 1172.026.004.002.000 §2.1), and the floor under
//! which a part takes a neighbour of its family (§2.3).
//!
//! A row's charge is its marginal encoded bytes in the part being written. A moved
//! part contributes its encoded length. The floor and cap use summed charges before
//! repacking. A split is a cumulative charge in the same units. The writer starts the
//! second part at the first row whose preceding charge reaches the split. The writer
//! must check that a pair repacked as one part encodes at most 128 bytes below the sum.
//! Cutting continues using only the supplied charges.
//!
//! A small part takes its only same-family neighbour across a gap only when its
//! family already keeps a small part in the output, so a key rewritten below older
//! parts stays a part of its own and every part but one a family meets the floor. A
//! gap check reads the part lists of every run older than the output.
#[cfg(any(test, feature = "observe"))]
use super::Seed;
use super::{Families, Limits, Part};
use std::collections::VecDeque;

/// What a written part is made of, in key order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The next `.0` rows given to [`Cutter::row`] and not yet written.
    Rows(usize),
    /// A part the plan moved, (input, index), read whole and written again.
    Part(usize, usize),
}

/// A part of the output run, in key order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    /// A moved part, (input, index), listed at its address.
    Move(usize, usize),
    /// A part written from `from`. Where `split` is set it is written as two. A row goes
    /// to the first while the cumulative charge before it is under `split`.
    Write {
        from: Vec<Source>,
        split: Option<u64>,
    },
}

/// A part of the output that is not yet released.
struct Unit {
    from: Vec<Source>,
    bytes: u64,
    family: usize,
    /// Whether a part of a lower run lies wholly between this and the part before it.
    gap: bool,
    moved: bool,
    /// Left under the floor as its family's one small part.
    alone: bool,
}

impl Unit {
    fn new(from: Vec<Source>, bytes: u64, family: usize, gap: bool, moved: bool) -> Self {
        Self {
            from,
            bytes,
            family,
            gap,
            moved,
            alone: false,
        }
    }
}

/// The parts of one job's output, from its rows and moves in key order. It holds at most
/// the part being written and two before it, so the caller keeps the rows of at most
/// three parts. With R rows, M moves, L older runs and P parts in those runs, the cutter
/// counts at most (1 + L) × (R + M) + P cutting steps. Each input after the first counts
/// once for itself and once per older run, and each lower part passed counts once.
pub struct Cutter<'a> {
    limits: Limits,
    families: &'a Families,
    /// The part lists of the runs older than the output, and in each the first part
    /// above the last key of the output.
    lower: &'a [&'a [Part]],
    above: Vec<usize>,
    last: Vec<u8>,
    open: Option<Unit>,
    held: VecDeque<Unit>,
    out: VecDeque<Out>,
    /// The families that keep a small part in the output.
    kept: Vec<usize>,
    #[cfg(any(test, feature = "observe"))]
    pub(crate) seed: Seed,
    #[cfg(any(test, feature = "observe"))]
    pub(crate) work: u64,
}

impl<'a> Cutter<'a> {
    pub fn new(limits: Limits, families: &'a Families, lower: &'a [&'a [Part]]) -> Self {
        Self {
            limits,
            families,
            lower,
            above: vec![0; lower.len()],
            last: Vec::new(),
            open: None,
            held: VecDeque::new(),
            out: VecDeque::new(),
            kept: Vec::new(),
            #[cfg(any(test, feature = "observe"))]
            seed: Seed::None,
            #[cfg(any(test, feature = "observe"))]
            work: 0,
        }
    }

    /// Goes on from a previous slice of the same job, whose output ends at `last` and
    /// keeps a small part of each family in `kept`.
    pub fn resume(&mut self, last: &[u8], kept: &[usize]) {
        self.last = last.to_vec();
        self.kept = kept.to_vec();
    }

    /// The families that keep a small part in the output so far.
    pub fn kept(&self) -> Vec<usize> {
        self.kept.clone()
    }

    /// A row the job writes, adding `bytes` as its marginal encoded charge. A part ends
    /// before it at a family's end, where it would pass the cap, and where a part of a
    /// lower run lies wholly between it and the key written before it.
    pub fn row(&mut self, key: &[u8], bytes: u64) {
        let (family, gap) = (self.families.of(key), self.gap(key));
        let cut = self.open.as_ref().is_none_or(|open| {
            open.family != family || gap || open.bytes + bytes > self.limits.cap
        });
        if cut {
            let unit = Unit::new(Vec::new(), 0, family, gap, false);
            if let Some(done) = self.open.replace(unit) {
                self.held.push_back(done);
            }
            self.settle(false);
        }
        let open = self.open.as_mut().expect("a part is open");
        match open.from.last_mut() {
            Some(Source::Rows(rows)) => *rows += 1,
            _ => open.from.push(Source::Rows(1)),
        }
        open.bytes += bytes;
        self.last.clear();
        self.last.extend_from_slice(key);
    }

    /// A part the plan moves, (input, index).
    pub fn moved(&mut self, input: usize, index: usize, part: &Part) {
        let (family, gap) = (self.families.of(&part.first), self.gap(&part.first));
        self.held.extend(self.open.take());
        let bytes = u64::from(part.length);
        let from = vec![Source::Part(input, index)];
        self.held
            .push_back(Unit::new(from, bytes, family, gap, true));
        self.last.clone_from(&part.last);
        self.settle(false);
    }

    /// The end of the job's output.
    pub fn finish(&mut self) {
        self.held.extend(self.open.take());
        self.settle(true);
    }

    /// The next part of the output that is decided.
    pub fn take(&mut self) -> Option<Out> {
        self.out.pop_front()
    }

    fn gap(&mut self, key: &[u8]) -> bool {
        if self.last.is_empty() {
            return false;
        }
        let mut found = false;
        for (parts, above) in self.lower.iter().zip(&mut self.above) {
            #[cfg(any(test, feature = "observe"))]
            if self.seed == Seed::ScanGaps {
                self.work += parts.len() as u64;
                let (last, key) = (self.last.as_slice(), key);
                for part in parts.iter() {
                    found |= part.first.as_slice() > last && part.last.as_slice() < key;
                }
                continue;
            }
            while parts.get(*above).is_some_and(|p| p.first <= self.last) {
                *above += 1;
                #[cfg(any(test, feature = "observe"))]
                {
                    self.work += 1;
                }
            }
            found |= parts.get(*above).is_some_and(|p| p.last.as_slice() < key);
        }
        #[cfg(any(test, feature = "observe"))]
        {
            self.work += 1 + self.lower.len() as u64;
            found &= self.seed != Seed::NoGapCut;
        }
        found
    }

    fn small(&self, unit: &Unit) -> bool {
        unit.bytes < self.limits.floor && !unit.alone
    }

    /// The floor (§2.3): a small part takes a neighbour of its family, one whose pairing
    /// keeps a gap cut first, then the smaller, then the left; with none it stays small.
    /// One neighbour across a gap is taken only by a family already keeping a small part.
    /// Then every part is released that no small part may still take.
    fn settle(&mut self, done: bool) {
        while let Some(at) = self.held.iter().position(|unit| self.small(unit)) {
            let family = self.held[at].family;
            let same = |unit: &Unit| unit.family == family;
            #[cfg(any(test, feature = "observe"))]
            let same =
                |unit: &Unit| same(unit) && !(self.seed == Seed::FloorOnlyWritten && unit.moved);
            let left = at.checked_sub(1).filter(|&left| same(&self.held[left]));
            // A unit that waits for its right neighbour ends this pass; the units before
            // it that nothing may take are still released.
            let right = match (self.held.get(at + 1), &self.open) {
                (Some(next), _) => same(next).then_some(at + 1),
                (None, Some(open)) if open.family == family => break,
                (None, None) if !done => break,
                (None, _) => None,
            };
            let crosses = |side: usize| self.held[at.max(side)].gap;
            #[cfg(any(test, feature = "observe"))]
            let crosses = |side| crosses(side) && self.seed != Seed::LoneCrossesGap;
            let take = match (left, right) {
                (Some(side), None) | (None, Some(side))
                    if !crosses(side) || self.kept.contains(&family) =>
                {
                    side
                }
                (None, None) | (Some(_), None) | (None, Some(_)) => {
                    self.held[at].alone = true;
                    if !self.kept.contains(&family) {
                        self.kept.push(family);
                    }
                    continue;
                }
                (Some(left), Some(right)) => {
                    let (l, r) = (&self.held[at], &self.held[right]);
                    match (l.gap, r.gap) {
                        (true, false) => right,
                        (false, true) => left,
                        _ if r.bytes < self.held[left].bytes => right,
                        _ => left,
                    }
                }
            };
            let second = self.held.remove(at.max(take)).expect("a held neighbour");
            let first = &mut self.held[at.min(take)];
            for source in second.from {
                match (first.from.last_mut(), source) {
                    (Some(Source::Rows(rows)), Source::Rows(more)) => *rows += more,
                    (_, source) => first.from.push(source),
                }
            }
            first.bytes += second.bytes;
            first.moved = false;
        }
        while let Some(front) = self.held.front().filter(|unit| !self.small(unit)) {
            let free = match (self.held.get(1), &self.open) {
                (Some(next), _) => next.family != front.family || !self.small(next),
                (None, Some(open)) => open.family != front.family,
                (None, None) => done,
            };
            if !free {
                break;
            }
            let unit = self.held.pop_front().expect("a front unit");
            self.out.push_back(match unit.from[..] {
                [Source::Part(input, index)] if unit.moved => Out::Move(input, index),
                _ => Out::Write {
                    split: (unit.bytes > self.limits.cap).then_some(unit.bytes / 2),
                    from: unit.from,
                },
            });
        }
    }
}
