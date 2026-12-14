//! The draw order of one list of records, kept in chunks of bounded size, so one
//! record added, removed or moved rewrites a chunk and not the list.
//!
//! A chunk owns [`CHUNK`] consecutive entries of its producer's order buffer, and
//! holds its records' indexes from the first of them. A list is its chunks in
//! order; it is drawn one draw a chunk, whose instances are the chunk's entries.

use crate::mirror::Mirror;
use exact_game_core::data::KeySet;
use exact_game_core::Owner;
use std::ops::Range;

/// The entries of one chunk.
pub(crate) const CHUNK: u32 = 512;

/// A semantic order key and its record address. Addresses never break ties.
#[derive(Clone, Debug)]
pub(crate) struct Entry(pub (u64, Owner, u16), pub u32);
impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for Entry {}
impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Entry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.cmp(&other.0)
    }
}

struct Chunk {
    /// Which run of the order buffer it owns.
    id: u32,
    entries: Vec<Entry>,
}

/// The chunks of one order buffer: the lowest free one is taken first.
#[derive(Default)]
pub(crate) struct Chunks {
    free: KeySet<u32>,
    high: u32,
}

impl Chunks {
    fn take(&mut self, order: &mut Mirror) -> u32 {
        let id = self.free.pop_first().unwrap_or(self.high);
        self.high = self.high.max(id + 1);
        order.reserve(self.high * CHUNK);
        id
    }

    fn give(&mut self, id: u32) {
        self.free.insert(id);
        while self.high > 0 && self.free.remove(self.high - 1) {
            self.high -= 1;
        }
    }

    /// One more than the highest chunk in use.
    pub fn high(&self) -> u32 {
        self.high
    }
}

pub(crate) trait Observer {
    fn install(&self, _renderer: &mut crate::Renderer, _store: &mut crate::records::Store) {}
    fn touch(&mut self, _chunk: u32, _entries: &[Entry]) {}
    fn changed(&mut self, _index: u32, _new: bool) {}
    fn moved(&mut self, _index: u32, _pose: &exact_game_core::math::Pose) {}
    fn spatial(&self) -> Option<&crate::spatial::Spatial> {
        None
    }
    fn spatial_mut(&mut self) -> Option<&mut crate::spatial::Spatial> {
        None
    }
}

impl Observer for () {}

/// The records of one scope, in the order drawn.
#[derive(Default)]
pub(crate) struct List {
    chunks: Vec<Chunk>,
    len: u32,
    #[cfg(debug_assertions)]
    span_searches: std::cell::Cell<u64>,
    #[cfg(all(test, debug_assertions))]
    pub(crate) directory_moves: u64,
    #[cfg(debug_assertions)]
    planning_steps: std::cell::Cell<u64>,
    #[cfg(test)]
    search_full_chunks: bool,
}

/// Writes a chunk's entries from `from` to its end. Returns the bytes marked.
fn write(chunk: &Chunk, from: usize, order: &mut Mirror) -> u64 {
    let mut marked = 0;
    for (at, entry) in chunk.entries.iter().enumerate().skip(from) {
        marked += order.set(chunk.id * CHUNK + at as u32, &entry.1.to_le_bytes());
    }
    marked
}

impl List {
    #[cfg(all(test, debug_assertions))]
    pub fn planning_work(&self) -> u64 {
        self.planning_steps.get()
    }
    #[inline]
    fn planning_step(&self) {
        #[cfg(debug_assertions)]
        self.planning_steps.set(self.planning_steps.get() + 1);
    }

    pub fn len(&self) -> u32 {
        self.len
    }

    /// The index of each record, in the order drawn.
    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        let chunks = self.chunks.iter();
        chunks.flat_map(|chunk| chunk.entries.iter().map(|entry| entry.1))
    }

    /// The chunk an entry is in, or belongs in.
    fn chunk_of(&self, entry: &Entry) -> usize {
        let before = |chunk: &Chunk| {
            self.planning_step();
            chunk.entries.first().is_some_and(|first| first <= entry)
        };
        self.chunks.partition_point(before).saturating_sub(1)
    }

    pub fn bucket(&self, entry: &Entry) -> (u32, &[Entry]) {
        let chunk = &self.chunks[self.chunk_of(entry)];
        (chunk.id, &chunk.entries)
    }

    pub fn position(&self, entry: &Entry) -> u32 {
        let chunk = &self.chunks[self.chunk_of(entry)];
        chunk.id * CHUNK
            + chunk
                .entries
                .binary_search_by(|candidate| {
                    self.planning_step();
                    candidate.cmp(entry)
                })
                .expect("an ordered record") as u32
    }

    /// Writes every chunk from `from` on, whole (a seeded fault).
    fn rewrite(&self, from: usize, order: &mut Mirror) -> u64 {
        let rest = self.chunks.iter().skip(from);
        rest.map(|chunk| write(chunk, 0, order)).sum()
    }

    /// Adds an entry. Returns the bytes marked: its chunk from its place to the
    /// chunk's end, and half a chunk more when the chunk was full and is split.
    /// `to_end` rewrites every chunk after it as well (a seeded fault).
    pub fn insert(
        &mut self,
        entry: Entry,
        chunks: &mut Chunks,
        edits: &mut impl Observer,
        order: &mut Mirror,
        to_end: bool,
    ) -> u64 {
        self.len += 1;
        if self.chunks.is_empty() {
            let (id, entries) = (chunks.take(order), Vec::new());
            self.chunks.push(Chunk { id, entries });
        }
        let mut at = self.chunk_of(&entry);
        let found = self.chunks[at].entries.binary_search(&entry);
        let (mut place, mut marked) = (found.expect_err("a row ordered twice"), 0);
        let mut from = place;
        if self.chunks[at].entries.len() == CHUNK as usize {
            // An entry past a full chunk's end starts the next chunk; any other
            // splits the chunk in half.
            let cut = match place == CHUNK as usize {
                true => place,
                false => CHUNK as usize / 2,
            };
            let entries = self.chunks[at].entries.split_off(cut);
            let id = chunks.take(order);
            #[cfg(all(test, debug_assertions))]
            {
                self.directory_moves += (self.chunks.len() - at - 1) as u64;
            }
            self.chunks.insert(at + 1, Chunk { id, entries });
            if place >= cut {
                edits.touch(self.chunks[at].id, &self.chunks[at].entries);
                (at, place, from) = (at + 1, place - cut, 0);
            } else {
                edits.touch(self.chunks[at + 1].id, &self.chunks[at + 1].entries);
                marked += write(&self.chunks[at + 1], 0, order);
            }
        }
        self.chunks[at].entries.insert(place, entry);
        edits.touch(self.chunks[at].id, &self.chunks[at].entries);
        marked += write(&self.chunks[at], from, order);
        if to_end {
            marked += self.rewrite(at + 1, order);
        }
        marked
    }

    /// Keeps the address in place when the new key still lies between its neighbours.
    pub fn rekey(
        &mut self,
        mut entry: Entry,
        sort: u64,
        chunks: &mut Chunks,
        edits: &mut impl Observer,
        order: &mut Mirror,
        to_end: bool,
    ) -> u64 {
        let at = self.chunk_of(&entry);
        let place = self.chunks[at]
            .entries
            .binary_search(&entry)
            .expect("an ordered row");
        entry.0 .0 = sort;
        let previous = if place > 0 {
            self.chunks[at].entries.get(place - 1)
        } else {
            at.checked_sub(1)
                .and_then(|i| self.chunks[i].entries.last())
        };
        let next = self.chunks[at]
            .entries
            .get(place + 1)
            .or_else(|| self.chunks.get(at + 1).and_then(|c| c.entries.first()));
        if !to_end && previous.is_none_or(|p| p < &entry) && next.is_none_or(|n| &entry < n) {
            self.chunks[at].entries[place].0 .0 = sort;
            edits.touch(self.chunks[at].id, &self.chunks[at].entries);
            return 0;
        }
        self.remove_at(at, place, chunks, edits, order, to_end)
            + self.insert(entry, chunks, edits, order, to_end)
    }

    /// Removes an entry. Returns the bytes marked: its chunk from its place to
    /// the chunk's end, and the next chunk's entries when the two are joined.
    pub fn remove(
        &mut self,
        entry: Entry,
        chunks: &mut Chunks,
        edits: &mut impl Observer,
        order: &mut Mirror,
        to_end: bool,
    ) -> u64 {
        let at = self.chunk_of(&entry);
        let found = self.chunks[at].entries.binary_search(&entry);
        let place = found.expect("an ordered row");
        self.remove_at(at, place, chunks, edits, order, to_end)
    }

    fn remove_at(
        &mut self,
        at: usize,
        place: usize,
        chunks: &mut Chunks,
        edits: &mut impl Observer,
        order: &mut Mirror,
        to_end: bool,
    ) -> u64 {
        self.chunks[at].entries.remove(place);
        self.len -= 1;
        let mut marked = write(&self.chunks[at], place, order);
        let left = self.chunks[at].entries.len();
        let next = self.chunks.get(at + 1).map(|next| next.entries.len());
        if left == 0 {
            #[cfg(all(test, debug_assertions))]
            {
                self.directory_moves += (self.chunks.len() - at - 1) as u64;
            }
            let gone = self.chunks.remove(at).id;
            edits.touch(gone, &[]);
            chunks.give(gone);
        } else if next.is_some_and(|next| left + next <= CHUNK as usize / 2) {
            // Two sparse neighbours become one, so a list that shrinks is not
            // left as a draw for each record.
            #[cfg(all(test, debug_assertions))]
            {
                self.directory_moves += (self.chunks.len() - at - 2) as u64;
            }
            let next = self.chunks.remove(at + 1);
            self.chunks[at].entries.extend(next.entries);
            edits.touch(next.id, &[]);
            chunks.give(next.id);
            marked += write(&self.chunks[at], left, order);
        }
        if left != 0 {
            edits.touch(self.chunks[at].id, &self.chunks[at].entries);
        }
        if to_end {
            marked += self.rewrite(at + (left > 0) as usize, order);
        }
        marked
    }

    #[inline]
    fn first_chunk(&self, key: u64) -> usize {
        self.chunks.partition_point(|chunk| {
            self.planning_step();
            chunk.entries.last().unwrap().0 .0 < key
        })
    }

    fn lower_bound(&self, chunk: &Chunk, key: u64) -> usize {
        #[cfg(test)]
        let search = self.search_full_chunks;
        #[cfg(not(test))]
        let search = false;
        if !search {
            if chunk.entries[0].0 .0 >= key {
                return 0;
            }
            if chunk.entries.last().unwrap().0 .0 < key {
                return chunk.entries.len();
            }
        }
        chunk.entries.partition_point(|entry| {
            self.planning_step();
            #[cfg(debug_assertions)]
            self.span_searches.set(self.span_searches.get() + 1);
            entry.0 .0 < key
        })
    }

    /// Seek past each run with the same two searches that locate a batch.
    pub fn prefixes(list: Option<&Self>) -> impl Iterator<Item = u32> + '_ {
        let mut next = Some(0u32);
        std::iter::from_fn(move || {
            let list = list?;
            let key = u64::from(next?) << 32;
            let chunk = list.chunks.get(list.first_chunk(key))?;
            let entry = &chunk.entries[list.lower_bound(chunk, key)];
            let prefix = (entry.0 .0 >> 32) as u32;
            next = prefix.checked_add(1);
            Some(prefix)
        })
    }

    /// The instances that draw the records whose keys are in `keys`: one span a
    /// chunk, in order.
    pub fn spans(&self, keys: &Range<u64>) -> Vec<(u32, u32)> {
        let first = self.first_chunk(keys.start);
        let mut spans = Vec::new();
        for chunk in &self.chunks[first..] {
            self.planning_step();
            if chunk.entries[0].0 .0 >= keys.end {
                break;
            }
            let start = self.lower_bound(chunk, keys.start) as u32;
            let end = self.lower_bound(chunk, keys.end) as u32;
            if start < end {
                spans.push((chunk.id * CHUNK + start, chunk.id * CHUNK + end));
            }
        }
        spans
    }
}

#[cfg(test)]
#[path = "../tests/unit/span_bounds.rs"]
mod tests;
