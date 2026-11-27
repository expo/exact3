//! The plan of a job (LLP 1172.026.004.002.000 §2.2): its inputs joined into connected
//! components by inclusive key intervals, each moved or rewritten, in key order.
#[cfg(any(test, feature = "observe"))]
use super::Seed;
use super::{Families, Part};
use std::ops::Range;

/// The frozen log's keys, ascending and each once.
pub trait Keys {
    fn count(&self) -> usize;
    fn key(&self, at: usize) -> &[u8];
}

/// One component of a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Input `.0`'s part `.1`, listed in the output at its address, unwritten.
    Move(usize, usize),
    /// The log's keys `log` and the parts `parts`, as (input, index) with the newest
    /// input first, read together and written with the newest version of a key winning.
    Rewrite {
        log: Range<usize>,
        parts: Vec<(usize, usize)>,
    },
}

enum Item {
    Log(Range<usize>),
    Part(usize, usize),
}

/// A job's components, produced one a call. Each input part is visited once, and each
/// log key once with a step of a pointer an input: the work is in proportion to the log's
/// keys times the inputs, plus the inputs' parts.
pub struct Plan<'a> {
    log: Option<&'a dyn Keys>,
    inputs: &'a [&'a [Part]],
    families: &'a Families,
    /// The next log key and the next part of each input the sweep takes.
    at: usize,
    next: Vec<usize>,
    /// For the log's split: each input's first part above the last log key taken.
    above: Vec<usize>,
    /// Parts, by file and offset, that are rewritten wherever they lie: a merge in
    /// progress narrowed them, so their bytes hold rows below their interval.
    pub fixed: Vec<(u32, u64)>,
    #[cfg(any(test, feature = "observe"))]
    pub(crate) seed: Seed,
    #[cfg(any(test, feature = "observe"))]
    pub(crate) work: u64,
}

impl<'a> Plan<'a> {
    /// `inputs` are the part lists of the runs the job takes, newest first.
    pub fn new(
        log: Option<&'a dyn Keys>,
        inputs: &'a [&'a [Part]],
        families: &'a Families,
    ) -> Self {
        Self {
            log,
            inputs,
            families,
            at: 0,
            next: vec![0; inputs.len()],
            above: vec![0; inputs.len()],
            fixed: Vec::new(),
            #[cfg(any(test, feature = "observe"))]
            seed: Seed::None,
            #[cfg(any(test, feature = "observe"))]
            work: 0,
        }
    }

    /// The next component. `remain` is asked of a lone part holding deletes, which moves
    /// only where each of them may remain: never in the oldest run.
    pub fn next(&mut self, mut remain: impl FnMut(&Part) -> bool) -> Option<Step> {
        let (item, first, last) = self.take()?;
        let mut high = last;
        #[cfg(any(test, feature = "observe"))]
        if self.seed == Seed::FirstKeyOnly {
            high = first;
        }
        let _ = first;
        let mut items = vec![item];
        while let Some(first) = self.head().map(|(first, _)| first) {
            let joins = first <= high;
            #[cfg(any(test, feature = "observe"))]
            let joins = match self.seed {
                Seed::TouchMoves => first < high,
                Seed::RewriteAll => true,
                _ => joins,
            };
            if !joins {
                break;
            }
            let (item, first, last) = self.take()?;
            let _ = first;
            #[cfg(any(test, feature = "observe"))]
            let last = if self.seed == Seed::FirstKeyOnly {
                first
            } else {
                last
            };
            high = high.max(last);
            items.push(item);
        }
        if let [Item::Part(input, index)] = items[..] {
            let part = &self.inputs[input][index];
            let fixed = self.fixed.contains(&(part.file, part.offset));
            if !fixed && (part.deletes == 0 || remain(part)) {
                return Some(Step::Move(input, index));
            }
        }
        let (mut log, mut parts) = (0..0, Vec::new());
        for item in items {
            match item {
                Item::Log(keys) if log.is_empty() => log = keys,
                Item::Log(keys) => log.end = keys.end,
                Item::Part(input, index) => parts.push((input, index)),
            }
        }
        parts.sort_unstable();
        Some(Step::Rewrite { log, parts })
    }

    /// The least first key among the inputs' next intervals, and whose it is: the log's
    /// where `None`.
    fn head(&self) -> Option<(&'a [u8], Option<usize>)> {
        let log = self.log.filter(|log| self.at < log.count());
        let mut head = log.map(|log| (log.key(self.at), None));
        for (input, parts) in self.inputs.iter().enumerate() {
            if let Some(part) = parts.get(self.next[input]) {
                if head.is_none_or(|(first, _)| part.first.as_slice() < first) {
                    head = Some((&part.first, Some(input)));
                }
            }
        }
        head
    }

    /// The next interval in key order, with its first and last keys. A stretch of the log
    /// ends at a family's end and before a key where some input's part lies wholly
    /// between it and the key before it.
    fn take(&mut self) -> Option<(Item, &'a [u8], &'a [u8])> {
        let (first, whose) = self.head()?;
        if let Some(input) = whose {
            let index = self.next[input];
            self.next[input] += 1;
            self.count(1);
            return Some((
                Item::Part(input, index),
                first,
                &self.inputs[input][index].last,
            ));
        }
        let log = self.log?;
        let (start, family) = (self.at, self.families.of(first));
        self.at += 1;
        while self.at < log.count() {
            let (before, key) = (log.key(self.at - 1), log.key(self.at));
            if self.families.of(key) != family || self.between(before, key) {
                break;
            }
            self.at += 1;
        }
        Some((Item::Log(start..self.at), first, log.key(self.at - 1)))
    }

    /// Whether a part of an input lies wholly between two consecutive log keys.
    fn between(&mut self, before: &[u8], key: &[u8]) -> bool {
        let mut found = false;
        for (input, parts) in self.inputs.iter().enumerate() {
            #[cfg(any(test, feature = "observe"))]
            if self.seed == Seed::ScanGaps {
                self.work += parts.len() as u64;
                found |= parts
                    .iter()
                    .any(|p| p.first.as_slice() > before && p.last.as_slice() < key);
                continue;
            }
            let above = &mut self.above[input];
            while parts
                .get(*above)
                .is_some_and(|p| p.first.as_slice() <= before)
            {
                *above += 1;
            }
            found |= parts.get(*above).is_some_and(|p| p.last.as_slice() < key);
        }
        self.count(1 + self.inputs.len() as u64);
        found
    }

    #[inline]
    fn count(&mut self, _steps: u64) {
        #[cfg(any(test, feature = "observe"))]
        {
            self.work += _steps;
        }
    }
}
