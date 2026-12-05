//! Sparse tables for the arena's increasing fragment ids and the tree's node keys.
//! A growing page moves at most 256 slots. Only occupied pages have a directory entry.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{FragmentId, NodeKey};

pub trait PageKey {
    fn slot(&self) -> u128;
}
impl PageKey for FragmentId {
    fn slot(&self) -> u128 {
        u128::from(self.0)
    }
}
impl PageKey for NodeKey {
    fn slot(&self) -> u128 {
        (u128::from(self.generation) << 32) | u128::from(self.index)
    }
}

impl PageKey for crate::SceneKey {
    fn slot(&self) -> u128 {
        (u128::from(self.1) << 64) | self.0.slot()
    }
}

struct Page<V> {
    slots: Vec<Option<V>>,
    live: usize,
}

/// A flat directory for the pages that have a live slot. Contiguous page
/// numbers address it directly. Sparse generations use the same sorted keys.
pub struct Pages<V> {
    /// Each page's number, in order, beside its page: the search reads no value's type,
    /// so every table shares it.
    numbers: Vec<u128>,
    pages: Vec<Page<V>>,
    live: usize,
}

impl<V> Default for Pages<V> {
    fn default() -> Self {
        Self {
            numbers: vec![],
            pages: vec![],
            live: 0,
        }
    }
}

/// The place of page `number` in a directory whose pages are not contiguous, or the
/// place it would take. Every table shares this one search.
#[inline(never)]
fn search(numbers: &[u128], number: u128) -> Result<usize, usize> {
    numbers.binary_search(&number)
}

/// The place of page `number` in a directory, or the place it would take: its offset
/// from the first page where the pages are contiguous, read without a search.
#[inline]
fn page_index(numbers: &[u128], number: u128) -> Result<usize, usize> {
    let Some(&first) = numbers.first() else {
        return Err(0);
    };
    if let Some(index) = number
        .checked_sub(first)
        .and_then(|n| usize::try_from(n).ok())
    {
        if numbers.get(index) == Some(&number) {
            return Ok(index);
        }
    }
    search(numbers, number)
}

/// The page and the slot in it that hold `key`, when its page is in the directory.
#[inline]
fn place(numbers: &[u128], slot: u128) -> Option<(usize, usize)> {
    Some((page_index(numbers, slot >> 8).ok()?, (slot & 255) as usize))
}

impl<V> Pages<V> {
    #[inline]
    pub fn get(&self, key: &impl PageKey) -> Option<&V> {
        let (i, at) = place(&self.numbers, key.slot())?;
        self.pages[i].slots.get(at)?.as_ref()
    }

    #[inline]
    pub fn get_mut(&mut self, key: &impl PageKey) -> Option<&mut V> {
        let (i, at) = place(&self.numbers, key.slot())?;
        self.pages[i].slots.get_mut(at)?.as_mut()
    }

    /// `get` as one body for each table and key: for a caller off a solver's path, which
    /// then holds a call and not the lookup.
    #[inline(never)]
    pub fn find(&self, key: &impl PageKey) -> Option<&V> {
        self.get(key)
    }

    /// `get_mut` as one body for each table and key.
    #[inline(never)]
    pub fn find_mut(&mut self, key: &impl PageKey) -> Option<&mut V> {
        self.get_mut(key)
    }

    fn entry(&mut self, slot: u128) -> &mut Option<V> {
        let number = slot >> 8;
        let i = match page_index(&self.numbers, number) {
            Ok(i) => i,
            Err(i) => {
                self.numbers.insert(i, number);
                self.pages.insert(
                    i,
                    Page {
                        slots: Vec::new(),
                        live: 0,
                    },
                );
                i
            }
        };
        let page = &mut self.pages[i];
        let at = (slot & 255) as usize;
        if at >= page.slots.len() {
            page.slots.resize_with(at + 1, || None);
        }
        if page.slots[at].is_none() {
            page.live += 1;
            self.live += 1;
        }
        &mut page.slots[at]
    }

    pub fn get_or_insert_with(&mut self, key: impl PageKey, make: impl FnOnce() -> V) -> &mut V {
        let slot = key.slot();
        if let Some((i, at)) = place(&self.numbers, slot) {
            if self.pages[i].slots.get(at).is_some_and(Option::is_some) {
                return self.pages[i].slots[at].as_mut().unwrap();
            }
        }
        let value = make();
        self.entry(slot).insert(value)
    }
    pub fn contains_key(&self, key: &impl PageKey) -> bool {
        self.get(key).is_some()
    }
    pub fn insert(&mut self, key: impl PageKey, value: V) -> Option<V> {
        self.entry(key.slot()).replace(value)
    }

    pub fn remove(&mut self, key: &impl PageKey) -> Option<V> {
        let (i, at) = place(&self.numbers, key.slot())?;
        let page = &mut self.pages[i];
        let value = page.slots.get_mut(at)?.take()?;
        self.live -= 1;
        page.live -= 1;
        if page.live == 0 {
            self.numbers.remove(i);
            self.pages.remove(i);
        }
        Some(value)
    }

    pub fn pop(&mut self) -> Option<V> {
        let page = self.pages.last_mut()?;
        let value = loop {
            if let Some(value) = page.slots.pop().unwrap() {
                break value;
            }
        };
        self.live -= 1;
        page.live -= 1;
        if page.live == 0 {
            self.numbers.pop();
            self.pages.pop();
        }
        Some(value)
    }
    pub fn iter(&self) -> impl Iterator<Item = (u128, &V)> {
        self.numbers.iter().zip(&self.pages).flat_map(|(&n, page)| {
            page.slots
                .iter()
                .enumerate()
                .filter_map(move |(i, slot)| Some((n * 256 + i as u128, slot.as_ref()?)))
        })
    }
    pub(crate) fn nodes(&self) -> impl Iterator<Item = (NodeKey, &V)> {
        self.iter().map(|(bits, v)| {
            (
                NodeKey {
                    index: bits as u32,
                    generation: (bits >> 32) as u32,
                },
                v,
            )
        })
    }
    pub fn len(&self) -> usize {
        self.live
    }
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }
}

/// Membership marks for a turn. Dense neighbouring keys share a word, and
/// clearing a turn gives back its directory after a bulk edit.
#[derive(Default)]
pub struct NodeMarks {
    words: crate::no_std_collections::HashMap<u64, u64>,
    count: usize,
}

impl NodeMarks {
    pub fn insert(&mut self, key: NodeKey) -> bool {
        let slot = key.slot() as u64;
        let bit = 1 << (slot % 64);
        let word = self.words.entry(slot / 64).or_default();
        if *word & bit != 0 {
            return false;
        }
        *word |= bit;
        self.count += 1;
        true
    }

    pub fn contains(&self, key: &NodeKey) -> bool {
        let slot = key.slot() as u64;
        self.words
            .get(&(slot / 64))
            .is_some_and(|w| w & (1 << (slot % 64)) != 0)
    }

    pub fn len(&self) -> usize {
        self.count
    }
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn clear(&mut self) {
        self.count = 0;
        if self.words.capacity() > 64 {
            self.words = Default::default();
        } else {
            self.words.clear();
        }
    }
}

/// A table's pages, freed from the last: a step drops one slot.
struct Slots<V>(Vec<Page<V>>);
impl<V> Iterator for Slots<V> {
    type Item = ();
    fn next(&mut self) -> Option<()> {
        loop {
            if self.0.last_mut()?.slots.pop().is_some() {
                return Some(());
            }
            self.0.pop();
        }
    }
}

impl<V: 'static> Pages<V> {
    /// Each release advances one owned slot, or frees a whole page of plain values.
    pub fn retire(self, arena: &crate::FragmentArena) {
        if !core::mem::needs_drop::<V>() {
            arena.retire_values(self.pages);
        } else if !self.pages.is_empty() {
            arena.retire_steps(Slots(self.pages));
        }
    }
}
