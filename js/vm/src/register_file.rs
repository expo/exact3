//! The frame stack exposes only live words to the collector and generators.
//! One variant borrows a fixed array at any frame base using an initialized
//! tail. The other masks absolute indices into a power-of-two backing file.

use super::V;
use std::ops::{Deref, DerefMut, Range};

#[cfg(not(feature = "masked-registers"))]
pub(super) const PACKED: usize = 1 << 12;

/// The file size is a power of two. Every verifier-approved frame slot is
/// already in its live prefix, so masking the absolute index preserves it.
/// For every other index the mask still bounds the access in safe Rust.
#[cfg(feature = "masked-registers")]
pub(super) struct Masked<'a> {
    words: &'a mut [V],
    base: usize,
    end: usize,
}

#[cfg(all(test, feature = "masked-registers"))]
#[test]
fn masked_frames_use_ordinary_growth_and_only_expose_live_words() {
    let mut file = RegisterFile::default();
    for count in [1, 3, 8, 31, 129, 511, 4097] {
        file.resize(count, V::UNDEFINED);
        assert_eq!(file.words.len(), count.next_power_of_two());
        let base = count / 3;
        let marker = V::int(count as i32);
        file.masked(base, count - base)[count - base - 1] = marker;
        assert_eq!(file[count - 1], marker);
        assert_eq!(file.masked(base, count - base).frame().len(), count - base);
    }
    file.truncate(1);
    assert_eq!(file.len(), 1);
}

#[cfg(feature = "masked-registers")]
impl Masked<'_> {
    pub(super) fn frame(&self) -> &[V] {
        &self.words[self.base..self.end]
    }
}

#[cfg(feature = "masked-registers")]
impl std::ops::Index<usize> for Masked<'_> {
    type Output = V;
    #[inline(always)]
    fn index(&self, index: usize) -> &V {
        &self.words[self.base.wrapping_add(index) & (self.words.len() - 1)]
    }
}

#[cfg(feature = "masked-registers")]
impl std::ops::IndexMut<usize> for Masked<'_> {
    #[inline(always)]
    fn index_mut(&mut self, index: usize) -> &mut V {
        let mask = self.words.len() - 1;
        &mut self.words[self.base.wrapping_add(index) & mask]
    }
}

#[derive(Default)]
pub(super) struct RegisterFile {
    words: Vec<V>,
    live: usize,
}

impl Deref for RegisterFile {
    type Target = [V];
    fn deref(&self) -> &[V] {
        &self.words[..self.live]
    }
}
impl DerefMut for RegisterFile {
    fn deref_mut(&mut self) -> &mut [V] {
        &mut self.words[..self.live]
    }
}

impl RegisterFile {
    #[cfg(feature = "masked-registers")]
    pub(super) fn masked(&mut self, base: usize, count: usize) -> Masked<'_> {
        let end = base + count;
        assert!(end <= self.live && !self.words.is_empty());
        Masked {
            words: &mut self.words,
            base,
            end,
        }
    }

    #[cfg(not(feature = "masked-registers"))]
    pub(super) fn window(&mut self, base: usize) -> &mut [V; PACKED] {
        self.words[base..].first_chunk_mut().unwrap()
    }

    #[cfg(feature = "masked-registers")]
    pub(super) fn reserve(&mut self, additional: usize) {
        let needed = self.live + additional;
        if self.words.len() < needed {
            self.words.resize(needed.next_power_of_two(), V::UNDEFINED);
        }
    }

    #[cfg(not(feature = "masked-registers"))]
    pub(super) fn reserve(&mut self, additional: usize) {
        let needed = self.live + additional + PACKED;
        if self.words.len() < needed {
            self.words.reserve(needed - self.words.len());
            self.words.resize(self.words.capacity(), V::UNDEFINED);
        }
    }

    pub(super) fn truncate(&mut self, len: usize) {
        self.live = self.live.min(len);
    }

    #[cfg(test)]
    pub(super) fn clear(&mut self) {
        self.live = 0;
    }

    pub(super) fn resize(&mut self, len: usize, value: V) {
        if len > self.live {
            self.reserve(len - self.live);
            self.words[self.live..len].fill(value);
        }
        self.live = len;
    }

    pub(super) fn push(&mut self, word: V) {
        self.reserve(1);
        self.words[self.live] = word;
        self.live += 1;
    }

    pub(super) fn extend_from_within(&mut self, from: Range<usize>) {
        assert!(from.end <= self.live);
        let n = from.len();
        self.reserve(n);
        self.words.copy_within(from, self.live);
        self.live += n;
    }

    pub(super) fn extend_from_slice(&mut self, values: &[V]) {
        self.reserve(values.len());
        self.words[self.live..self.live + values.len()].copy_from_slice(values);
        self.live += values.len();
    }

    pub(super) fn extend(&mut self, values: impl Iterator<Item = V>) {
        self.reserve(values.size_hint().0);
        for value in values {
            self.push(value);
        }
    }
}
