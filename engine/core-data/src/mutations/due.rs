//! One leaf per mutation. Each parent keeps the earlier of its two children, so
//! arming or withdrawing a row needs no allocation after the book opens.
use super::Due;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

type Key = (u64, Due);

#[derive(Default)]
pub(crate) struct Deadlines {
    tree: Box<[Option<Key>]>,
}

impl Deadlines {
    pub(crate) fn new(rows: usize) -> Self {
        Self {
            tree: vec![None; rows * 2].into_boxed_slice(),
        }
    }

    pub(crate) fn first(&self) -> Option<Key> {
        self.tree.get(1).copied().flatten()
    }

    pub(crate) fn set(&mut self, index: usize, key: Option<Key>) {
        let mut at = self.tree.len() / 2 + index;
        self.tree[at] = key;
        while at > 1 {
            at /= 2;
            let a = self.tree[at * 2];
            let b = self.tree[at * 2 + 1];
            let first = match (a, b) {
                (Some(a), Some(b)) => Some(a.min(b)),
                _ => a.or(b),
            };
            if self.tree[at] == first {
                break;
            }
            self.tree[at] = first;
        }
    }
}
