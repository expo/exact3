//! The tree written out whole, for a check that compares it before and after a turn.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::fmt::Write;

impl SimpleTree {
    /// Every slot, its generation and its node's fields, the free list and each
    /// measured leaf by the address of its source. The turn counter is left out: it
    /// only advances.
    pub fn state_text(&self, out: &mut String) {
        for (index, (generation, node)) in self.slots.iter().enumerate() {
            let _ = write!(out, "slot {index} generation {generation}");
            let Some(n) = node else {
                out.push_str(" free\n");
                continue;
            };
            let key = NodeKey {
                index: index as u32,
                generation: *generation,
            };
            let leaf = self.leaves.as_ref().and_then(|table| table.get(key));
            let leaf = leaf.map(|source| source.map(|s| alloc::rc::Rc::as_ptr(s).cast::<()>()));
            let refusing: Vec<_> = n.refusing_children.indices().collect();
            let _ = writeln!(
                out,
                " parent {:?} ordinal {:?} children {:?} epoch {:?} style_epoch {:?} deps {:?} keywords {:?} unsupported {} refusal {:?} refusing children {} {refusing:?} leaf {leaf:?} text {:?} limit {:?}\n  {:?}\n  {:?}",
                n.parent, self.child_index(key), n.children, n.epoch, n.style_epoch, n.deps, n.keyword_children, n.unsupported_boxes, n.refusal, n.refusing_children.count(), n.text(),
                n.paragraph_limit, n.style, n.text_style,
            );
        }
        let _ = writeln!(out, "free list {:?}", self.free);
    }
}
