//! O(1) identity-to-position index for kept occurrences.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use core::ops::Index;

#[inline]
fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

pub(super) struct PositionMap {
    entries: Vec<Option<(u64, String, usize)>>,
    len: usize,
}

impl PositionMap {
    pub(super) fn with_capacity(cap: usize) -> Self {
        let slots = if cap == 0 {
            0
        } else {
            (cap * 10 / 7 + 1).next_power_of_two().max(4)
        };
        let mut entries = Vec::with_capacity(slots);
        entries.resize_with(slots, || None);
        Self { entries, len: 0 }
    }

    #[cfg(debug_assertions)]
    pub(super) fn len(&self) -> usize {
        self.len
    }

    fn grow(&mut self, new_cap: usize) {
        let mut next = Vec::with_capacity(new_cap);
        next.resize_with(new_cap, || None);
        let mask = new_cap - 1;
        for entry in self.entries.drain(..).flatten() {
            let mut idx = (entry.0 as usize) & mask;
            while next[idx].is_some() {
                idx = (idx + 1) & mask;
            }
            next[idx] = Some(entry);
        }
        self.entries = next;
    }

    pub(super) fn get(&self, key: &str) -> Option<&usize> {
        if self.len == 0 {
            return None;
        }
        let hash = fnv1a(key);
        let mask = self.entries.len() - 1;
        let mut idx = (hash as usize) & mask;
        loop {
            match &self.entries[idx] {
                Some((h, k, v)) if *h == hash && k == key => return Some(v),
                Some(_) => idx = (idx + 1) & mask,
                None => return None,
            }
        }
    }

    pub(super) fn get_mut(&mut self, key: &str) -> Option<&mut usize> {
        if self.len == 0 {
            return None;
        }
        let hash = fnv1a(key);
        let mask = self.entries.len() - 1;
        let mut idx = (hash as usize) & mask;
        loop {
            match &self.entries[idx] {
                Some((h, k, _)) if *h == hash && k == key => {
                    return self.entries[idx].as_mut().map(|(_, _, v)| v);
                }
                Some(_) => idx = (idx + 1) & mask,
                None => return None,
            }
        }
    }

    pub(super) fn insert(&mut self, key: String, value: usize) {
        if self.entries.is_empty() {
            self.grow(4);
        } else if (self.len + 1) * 10 > self.entries.len() * 7 {
            self.grow(self.entries.len() * 2);
        }
        let hash = fnv1a(&key);
        let mask = self.entries.len() - 1;
        let mut idx = (hash as usize) & mask;
        loop {
            match &mut self.entries[idx] {
                Some((h, k, v)) if *h == hash && *k == key => {
                    *v = value;
                    return;
                }
                Some(_) => idx = (idx + 1) & mask,
                slot @ None => {
                    *slot = Some((hash, key, value));
                    self.len += 1;
                    return;
                }
            }
        }
    }

    pub(super) fn remove(&mut self, key: &str) {
        if self.len == 0 {
            return;
        }
        let hash = fnv1a(key);
        let mask = self.entries.len() - 1;
        let mut hole = (hash as usize) & mask;
        loop {
            match &self.entries[hole] {
                Some((h, k, _)) if *h == hash && k == key => break,
                Some(_) => hole = (hole + 1) & mask,
                None => return,
            }
        }
        self.entries[hole] = None;
        self.len -= 1;
        let mut next = (hole + 1) & mask;
        while let Some((h, _, _)) = &self.entries[next] {
            let home = (*h as usize) & mask;
            if (hole.wrapping_sub(home) & mask) < (next.wrapping_sub(home) & mask) {
                self.entries[hole] = self.entries[next].take();
                hole = next;
            }
            next = (next + 1) & mask;
        }
    }
}

impl Index<&str> for PositionMap {
    type Output = usize;
    fn index(&self, key: &str) -> &usize {
        self.get(key).expect("indexed occurrence")
    }
}

impl Index<&String> for PositionMap {
    type Output = usize;
    fn index(&self, key: &String) -> &usize {
        self.get(key.as_str()).expect("indexed occurrence")
    }
}
