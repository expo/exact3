//! A measured leaf can answer an already interned box question without a solver stack.
use super::*;

impl<T: LayoutTree> LayoutJob<T> {
    #[inline]
    pub(super) fn measure_inline(
        &mut self,
        leaf: &LeafFactory,
        node: NodeKey,
        kind: &QuestionKind,
        input: CacheInput,
        epoch: Epoch,
        budget: &mut Budget,
    ) -> Result<FrameAnswer, LayoutRefusal> {
        debug_assert_ne!(budget.remaining, 0);
        budget.charge(1);
        let key = match input {
            CacheInput::Box(_, s, e) => Some((s, e)),
            _ => None,
        };
        let ctx = StepContext {
            prior: None,
            tree: &self.tree,
            arena: &self.state.arena,
            node,
            key,
            child: None,
            child_proof: None,
            provisional: None,
            shaping: &[],
            inline_cache: None,
        };
        (leaf.answer)(
            kind,
            self.tree.leaf_source(node).unwrap().map(Rc::as_ref),
            &ctx,
            epoch,
            &mut self.state.leaf_memos,
            budget,
        )
    }

    /// The observation owns the space until all its answers have been checked.
    /// A changed offer, a pending patch or a possible cache hit uses ordinary dispatch.
    pub(crate) fn held_leaf(
        &mut self,
        node: NodeKey,
        solver: Solver,
        question: &QuestionKind,
        previous: &ObservedAnswer,
        budget: &mut Budget,
    ) -> Option<Result<FrameAnswer, LayoutRefusal>> {
        let leaf = self.registry.leaf?;
        if !matches!(solver, Solver::Block | Solver::Flex | Solver::Grid)
            || solver == Solver::Block && self.tree.style(node).establishes_columns()
            || self.state.bookmarks.get(&node).is_some()
            || self.state.txn.isolated.contains_key(&node)
            || self.state.caches.observation(&node)?.has_patched_descendant
        {
            return None;
        }
        let (kind, id, original) = match (previous, question) {
            (ObservedAnswer::Layout { space, .. }, QuestionKind::Layout(s)) => {
                (CacheKind::Layout, *space, s)
            }
            (ObservedAnswer::Measure { space, .. }, QuestionKind::Measure(s)) => {
                (CacheKind::Measure, *space, s)
            }
            _ => return None,
        };
        debug_assert_eq!(self.state.arena.space(id), *original);
        self.validate_question(node, question, true).ok()?;
        let mut space = *original;
        (leaf.apply_offer)(&self.tree, node, &mut space).ok()?;
        if self.normalize_box(node, solver, &space) != *original {
            return None;
        }
        let epoch = self.tree.epoch(node);
        let cache = self.state.caches.get(&node)?;
        if cache.lookup(solver, kind, (id, epoch)).is_some()
            || kind == CacheKind::Measure
                && solver == Solver::Flex
                && cache
                    .lookup(solver, CacheKind::Layout, (id, epoch))
                    .is_some()
        {
            return None;
        }
        let input = CacheInput::Box(kind, id, epoch);
        let answer = self.measure_inline(leaf, node, question, input, epoch, budget);
        self.state.last_root_run_serial = 0;
        if let Ok(FrameAnswer::Layout(fragment)) = answer {
            self.state
                .caches
                .cache_for(&self.state.arena, node)
                .store(solver, kind, fragment);
            if kind == CacheKind::Layout {
                self.state.pass_serial = self.state.pass_serial.wrapping_add(1).max(1);
                self.state.last_root_run_serial = self.state.pass_serial;
            }
        }
        Some(answer)
    }
}
