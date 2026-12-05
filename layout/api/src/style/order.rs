//! A child's index in its direct parent's source order. Inserting or removing
//! adjusts the displaced suffix. A move adjusts only the interval it crosses.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

impl SimpleTree {
    pub fn child_index(&self, child: NodeKey) -> Option<usize> {
        let row = self.node(child);
        row.parent.map(|_| row.ordinal as usize)
    }
    fn number_children(&mut self, parent: NodeKey, from: usize, end: usize) {
        for i in from..end {
            let child = self.children(parent)[i];
            self.node_mut(child).ordinal = i as u32;
        }
    }
    pub(super) fn detach_at(&mut self, parent: NodeKey, child: NodeKey) {
        let i = self.node(child).ordinal as usize;
        let removed = self.node_mut(parent).children.remove(i);
        debug_assert_eq!(removed, child);
        self.number_children(parent, i, self.children(parent).len());
    }
    pub(super) fn insert_at(&mut self, parent: NodeKey, i: usize, child: NodeKey) {
        self.node_mut(parent).children.insert(i, child);
        self.number_children(parent, i, self.children(parent).len());
    }
    pub(super) fn move_at(&mut self, parent: NodeKey, child: NodeKey, to: usize) {
        let from = self.node(child).ordinal as usize;
        if from == to {
            return;
        }
        let (start, end) = (from.min(to), from.max(to) + 1);
        let items = &mut self.node_mut(parent).children[start..end];
        if from < to {
            items.rotate_left(1);
        } else {
            items.rotate_right(1);
        }
        self.number_children(parent, start, end);
    }
}
