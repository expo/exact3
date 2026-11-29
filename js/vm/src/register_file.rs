//! The frame stack exposes only live words to the collector and generators.
//! One initialized tail lets the packed interpreter borrow a fixed array at
//! any active frame base, regardless of that function's register count.

use super::V;
use std::ops::{Deref, DerefMut, Range};

pub(super) const PACKED: usize = 1 << 12;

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
    pub(super) fn window(&mut self, base: usize) -> &mut [V; PACKED] {
        self.words[base..].first_chunk_mut().unwrap()
    }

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
