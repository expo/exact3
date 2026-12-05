//! Optional mutation services. A read-only layout tree supplies its document directly.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;

/// The writes of one session advance epochs and journal removed nodes.
pub trait TreeMutations {
    /// Removal journal drained by the job after writes.
    fn removed_nodes(&mut self) -> &mut Vec<NodeKey>;
    fn begin_turn(&mut self) -> Epoch;
    fn turn(&self) -> Epoch;
    fn touch_local(&mut self, node: NodeKey);
}

impl TreeMutations for SimpleTree {
    fn removed_nodes(&mut self) -> &mut Vec<NodeKey> {
        self.removed.get_or_insert_with(Vec::new)
    }
    fn begin_turn(&mut self) -> Epoch {
        self.begin_turn()
    }
    fn turn(&self) -> Epoch {
        self.turn()
    }
    fn touch_local(&mut self, node: NodeKey) {
        self.touch_local(node)
    }
}
