use crate::format::{Wide, WIDE_BYTES};
use crate::manifest::FORMAT_RUNS;
#[cfg(feature = "observe")]
use crate::observe::{span, Part};
use crate::rows::Rows;
use crate::run::{order, Cursor, HELD};
use crate::WebStore;
use exact_store_api::{validate_key, Range, Refusal, Value};
use exact_store_files::FileLayer;
use std::{cmp::Ordering, ops::RangeBounds, rc::Rc};

impl<F: FileLayer, L> WebStore<F, L> {
    pub(crate) fn read_checksum_bytes(&self) -> usize {
        if self.options.index_cache_bytes / 8 >= WIDE_BYTES {
            WIDE_BYTES
        } else {
            0
        }
    }

    fn read_checksums(&self) -> Option<Rc<Wide>> {
        #[cfg(test)]
        if self.defect == crate::checks::Defect::ReadByteAtATime {
            return None;
        }
        (!self.runs.is_empty() && self.read_checksum_bytes() != 0).then(|| {
            self.read_checksums
                .get_or_init(|| Rc::new(Wide::for_reads()))
                .clone()
        })
    }

    fn memory_row(&self, key: &[u8]) -> Option<Option<&[u8]>> {
        if let Some(value) = self.rows.get(key) {
            return Some(value);
        }
        #[cfg(test)]
        if self.defect == crate::checks::Defect::SkipFrozen {
            return None;
        }
        self.frozen.get(key)
    }

    pub(crate) fn get_row(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        if let Some(value) = self.memory_row(key) {
            return Ok(value.map(<[u8]>::to_vec));
        }
        let mut answer = [None];
        self.run_points(&mut [(key, 0)], &mut answer)?;
        #[cfg(test)]
        if self.defect == crate::checks::Defect::ExtraPointBlock {
            self.run_points(&mut [(key, 0)], &mut [None])?;
        }
        let [answer] = answer;
        Ok(answer)
    }

    /// Asks each run, newest first, for the keys no newer run held.
    fn run_points(
        &self,
        requests: &mut [(&[u8], usize)],
        answers: &mut [Option<Value>],
    ) -> Result<(), Refusal> {
        if requests.is_empty() {
            return Ok(());
        }
        let wide = self.read_checksums();
        let mut left = requests.len();
        for run in &self.runs {
            if left == 0 {
                break;
            }
            #[cfg(feature = "observe")]
            crate::observe::run();
            let mut files = self.files.try_borrow_mut().map_err(|_| Refusal::Busy)?;
            run.points(
                &mut *files,
                &mut requests[..left],
                answers,
                wide.clone(),
                #[cfg(test)]
                self.defect,
            )?;
            let mut kept = 0;
            for at in 0..left {
                if requests[at].1 != HELD {
                    requests[kept] = requests[at];
                    kept += 1;
                }
            }
            left = kept;
        }
        Ok(())
    }

    pub(crate) fn get_rows(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        #[cfg(test)]
        if self.defect == crate::checks::Defect::PerKeyBlock {
            return keys.iter().map(|key| self.get_row(key)).collect();
        }
        for key in keys {
            validate_key(key)?;
        }
        let mut answers = vec![None; keys.len()];
        let room = if self.runs.is_empty() { 0 } else { keys.len() };
        let mut requests = Vec::with_capacity(room);
        for (position, &key) in keys.iter().enumerate() {
            if let Some(value) = self.memory_row(key) {
                answers[position] = value.map(<[u8]>::to_vec);
            } else if room != 0 {
                requests.push((key, position));
            }
        }
        sort(&mut requests);
        self.run_points(&mut requests, &mut answers)?;
        Ok(answers)
    }

    pub(crate) fn scan(
        &self,
        mut range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        if !range.has_entries()? {
            return Ok(());
        }
        #[cfg(test)]
        if self.defect == crate::checks::Defect::ForwardOnly {
            range.reverse = false;
        }
        let mut live = edits(&self.rows, range).peekable();
        let mut frozen = edits(&self.frozen, range).peekable();
        let wide = self.read_checksums();
        let mut cursors: [Cursor; FORMAT_RUNS] = std::array::from_fn(|_| {
            Cursor::new(range.reverse, true, [wide.clone(), wide.clone()], 0)
        });
        let disk = &mut cursors[..self.runs.len().min(FORMAT_RUNS)];
        let bounds = (range.lo, range.hi);
        // The deletes of each run passed since the last row returned.
        let mut passed = [0; FORMAT_RUNS];
        while range.limit > 0 {
            for (run, cursor) in self.runs.iter().zip(disk.iter_mut()) {
                loop {
                    if cursor.lacks() {
                        let mut files = self.files.try_borrow_mut().map_err(|_| Refusal::Busy)?;
                        cursor.load(
                            run,
                            &mut *files,
                            bounds,
                            #[cfg(test)]
                            self.defect,
                        )?;
                    }
                    if !cursor
                        .entry()
                        .is_some_and(|(key, _)| !bounds.contains(&key))
                    {
                        break;
                    }
                    cursor.advance();
                }
            }
            #[cfg(feature = "observe")]
            let _part = span(Part::Merge);
            // Sources are in precedence order: the memtables, then the runs newest first.
            let mut entries = [None; 2 + FORMAT_RUNS];
            (entries[0], entries[1]) = (live.peek().copied(), frozen.peek().copied());
            for (entry, cursor) in entries[2..].iter_mut().zip(disk.iter()) {
                *entry = cursor.entry();
            }
            let (mut winner, mut same): (Option<Entry<'_>>, usize) = (None, 0);
            for (at, entry) in entries.into_iter().enumerate() {
                let Some((key, _)) = entry else { continue };
                let ordering = winner.map_or(Ordering::Less, |(selected, _)| {
                    if range.reverse {
                        compare_keys!(self, selected, key)
                    } else {
                        compare_keys!(self, key, selected)
                    }
                });
                match ordering {
                    Ordering::Less => (winner, same) = (entry, 1 << at),
                    Ordering::Equal => same |= 1 << at,
                    Ordering::Greater => {}
                }
            }
            let Some((key, _)) = winner else { break };
            // The first source that holds the key decides, and a delete there hides the rest.
            #[cfg(test)]
            let winner = if self.defect == crate::checks::Defect::RangePastDelete {
                entries
                    .into_iter()
                    .flatten()
                    .find(|(found, value)| *found == key && value.is_some())
            } else {
                winner
            };
            // A delete under a returned row is in no gap: neither side counts it.
            let returned = matches!(winner, Some((_, Some(_))));
            #[cfg(test)]
            let returned = returned && self.defect != crate::checks::Defect::GapCountsItsRow;
            if let Some((_, Some(value))) = winner {
                let continued = {
                    #[cfg(feature = "observe")]
                    let _part = span(Part::Visitor);
                    visit(key, value)
                };
                if !continued {
                    break;
                }
                range.limit -= 1;
                passed = [0; FORMAT_RUNS];
            }
            #[cfg(test)]
            self.stepped
                .set(self.stepped.get() + same.count_ones() as usize);
            if same & 1 != 0 {
                live.next();
            }
            if same & 2 != 0 {
                frozen.next();
            }
            for ((cursor, run), passed) in disk.iter_mut().zip(&self.runs).zip(&mut passed) {
                if same & 4 != 0 {
                    // A run whose deletes a range passes in a stretch owes its merge down.
                    if !returned && cursor.entry().is_some_and(|entry| entry.1.is_none()) {
                        *passed += 1;
                        #[cfg(test)]
                        let passed = &[*passed, 0]
                            [usize::from(self.defect == crate::checks::Defect::RangeMarksNoRun)];
                        run.adjacent.set(run.adjacent.get().max(*passed));
                    }
                    cursor.advance();
                }
                same >>= 1;
            }
        }
        Ok(())
    }
}

use crate::rows::Edit as Entry;

// Orders a batch's requests by key and position in place, in at most
// 3 n log2(n) comparisons. The library's sort costs the shipped module 1.5 KB
// after compression for this one use.
pub(crate) fn sort<T: Ord + Copy>(heap: &mut [T]) {
    let sift = |heap: &mut [T], mut at: usize| loop {
        let child = 2 * at + 1;
        let greater = (child..heap.len().min(child + 2)).max_by_key(|&index| heap[index]);
        let Some(greater) = greater.filter(|&greater| heap[greater] > heap[at]) else {
            break;
        };
        heap.swap(at, greater);
        at = greater;
    };
    for at in (0..heap.len() / 2).rev() {
        sift(heap, at);
    }
    for end in (1..heap.len()).rev() {
        heap.swap(0, end);
        sift(&mut heap[..end], 0);
    }
}

fn edits<'a>(rows: &'a Rows, range: Range<'a>) -> impl Iterator<Item = Entry<'a>> {
    let mut iter = rows.range(range.lo, range.hi);
    std::iter::from_fn(move || {
        if range.reverse {
            iter.next_back()
        } else {
            iter.next()
        }
    })
}

#[cfg(not(test))]
macro_rules! compare_keys {
    ($store:expr, $left:expr, $right:expr) => {
        order($left, $right)
    };
}

#[cfg(test)]
macro_rules! compare_keys {
    ($store:expr, $left:expr, $right:expr) => {{
        if $store.defect == crate::checks::Defect::CompareRangeTwice {
            let _ = order($left, $right);
        }
        order($left, $right)
    }};
}
use compare_keys;
