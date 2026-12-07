//! Session-scoped cold inline dispatch across registered solvers.
use super::*;

/// Mutable session context for synchronous cold inline fast paths.
/// Uses the job's existing `SolverRegistry` and `Work::frame_pool`, so unused
/// solvers link no code (P9).
pub struct ColdContext<'a> {
    pub leaf_memos: &'a mut Pages<LeafMemo>,
    pub prev: Option<FragmentId>,
    cold_declined: &'a mut NodeMarks,
    transient_decline: bool,
    pool: &'a mut [Vec<Box<dyn SolverFrame>>; 3],
    builtin: &'a mut [u8; 3],
    registry: &'a SolverRegistry,
}

impl<'a> ColdContext<'a> {
    #[inline]
    pub(crate) fn new(
        leaf_memos: &'a mut Pages<LeafMemo>,
        prev: Option<FragmentId>,
        cold_declined: &'a mut NodeMarks,
        pool: &'a mut [Vec<Box<dyn SolverFrame>>; 3],
        builtin: &'a mut [u8; 3],
        registry: &'a SolverRegistry,
    ) -> Self {
        Self {
            leaf_memos,
            prev,
            cold_declined,
            transient_decline: false,
            pool,
            builtin,
            registry,
        }
    }

    /// True if `node` already dynamically declined cold-inline during this layout run.
    #[inline]
    pub fn is_declined(&self, node: NodeKey) -> bool {
        self.cold_declined.contains(&node)
    }

    /// Record that `node` dynamically declined cold-inline during this layout run.
    #[inline]
    pub fn mark_declined(&mut self, node: NodeKey) {
        self.cold_declined.insert(node);
    }

    /// Signal that the current cold decline was transient (budget or recursion depth),
    /// so the caller should not mark this node declined for the rest of the run.
    #[inline]
    pub fn mark_transient_decline(&mut self) {
        self.transient_decline = true;
    }

    #[inline]
    pub fn take_transient_decline(&mut self) -> bool {
        core::mem::replace(&mut self.transient_decline, false)
    }

    /// True iff `solver` is registered with a built-in frame that permits
    /// synchronous inline child evaluation (never true for custom, reference,
    /// configured, or unlinked solvers).
    #[inline]
    pub fn has_builtin(&mut self, solver: Solver) -> bool {
        if !self.registry.is_default() {
            return false;
        }
        let Some(slot) = Work::pool_slot(solver) else {
            return false;
        };
        let state = self.builtin[slot];
        if state != 0 {
            return state == 2;
        }
        self.probe_builtin(solver, slot)
    }

    #[cold]
    #[inline(never)]
    fn probe_builtin(&mut self, solver: Solver, slot: usize) -> bool {
        if let Some(f) = self.pool[slot].last() {
            let ok = f.allows_cold_inline_dispatch();
            self.builtin[slot] = if ok { 2 } else { 1 };
            return ok;
        }
        let q = Question {
            solver,
            node: NodeKey::default(),
            kind: QuestionKind::Layout(ConstraintSpace::default()),
        };
        let ok = match self.registry.frame_non_leaf(&q) {
            Ok(mut f) => {
                let allowed = f.allows_cold_inline_dispatch();
                if allowed && self.pool[slot].len() < MAX_POOLED_FRAMES && f.prepare_for_pool() {
                    self.pool[slot].push(f);
                }
                allowed
            }
            Err(_) => false,
        };
        self.builtin[slot] = if ok { 2 } else { 1 };
        ok
    }

    /// True iff default measured leaves are registered with no configured
    /// per-job override.
    #[inline]
    pub fn has_builtin_leaf(&self) -> bool {
        self.registry.is_default() && self.registry.has_leaf_factory()
    }

    /// Ask `solver` to answer `kind` synchronously via its cold inline fast path,
    /// optionally reusing clean children from `prev`.
    /// Returns `None` when the solver declines or is not registered.
    #[inline]
    pub fn try_answer(
        &mut self,
        solver: Solver,
        kind: &QuestionKind,
        ctx: &StepContext<'_>,
        prev: Option<FragmentId>,
        budget: &mut Budget,
    ) -> Option<Result<FrameAnswer, LayoutRefusal>> {
        if ctx.provisional.is_some()
            || !self.has_builtin(solver)
            || self.cold_declined.contains(&ctx.node)
        {
            return None;
        }
        let slot = Work::pool_slot(solver)?;
        let frame = match self.pool[slot].pop() {
            Some(f) => f,
            None => {
                let q = Question {
                    solver,
                    node: ctx.node,
                    kind: kind.clone(),
                };
                let mut f = self.registry.frame_non_leaf(&q).ok()?;
                if !f.allows_cold_inline_dispatch() || !f.prepare_for_pool() {
                    return None;
                }
                f
            }
        };
        let saved_prev = core::mem::replace(&mut self.prev, prev);
        let saved_transient = core::mem::replace(&mut self.transient_decline, false);
        let res = frame.try_answer_cold_inline(kind, ctx, self, budget);
        let transient = core::mem::replace(&mut self.transient_decline, saved_transient);
        self.prev = saved_prev;
        if res.is_none() && !transient && can_memo_decline(kind) {
            self.cold_declined.insert(ctx.node);
        }
        if self.pool[slot].len() < MAX_POOLED_FRAMES {
            self.pool[slot].push(frame);
        }
        res
    }
}

#[inline]
fn can_memo_decline(kind: &QuestionKind) -> bool {
    matches!(
        kind,
        QuestionKind::Layout(sp) | QuestionKind::Measure(sp)
            if sp.available[0] != Available::MinContent
                && sp.available[1] != Available::MinContent
    )
}

pub(crate) enum InlineOutcome {
    Answered(Result<FrameAnswer, LayoutRefusal>),
    Fallback(Option<Box<dyn SolverFrame>>),
}

impl<T: LayoutTree> LayoutJob<T> {
    #[inline]
    pub(crate) fn has_builtin_solver(&self, work: &mut Work, solver: Solver) -> bool {
        if !self.registry.is_default() {
            return false;
        }
        let Some(slot) = Work::pool_slot(solver) else {
            return false;
        };
        let state = work.builtin_solvers[slot];
        if state != 0 {
            return state == 2;
        }
        let mut dummy = Pages::default();
        let mut dummy_marks = NodeMarks::default();
        let mut cold = ColdContext::new(
            &mut dummy,
            None,
            &mut dummy_marks,
            &mut work.frame_pool,
            &mut work.builtin_solvers,
            &self.registry,
        );
        cold.has_builtin(solver)
    }

    #[inline]
    pub(crate) fn try_ask_inline(
        &mut self,
        work: &mut Work,
        q: &Question,
        input: CacheInput,
        budget: &mut Budget,
    ) -> Result<InlineOutcome, LayoutRefusal> {
        let Some(slot) = Work::pool_slot(q.solver) else {
            return Ok(InlineOutcome::Fallback(None));
        };
        let key = match input {
            CacheInput::Box(_, s, e) => Some((s, e)),
            _ => None,
        };
        let prev_for_node = if work.dirty_prev.is_empty() {
            None
        } else {
            work.dirty_prev
                .iter()
                .find(|(n, _)| *n == q.node)
                .map(|(_, id)| *id)
        };
        let allow_cold = !work.record_observations && !work.cold_declined.contains(&q.node);
        let ctx = StepContext {
            prior: None,
            tree: &self.tree,
            arena: &self.state.arena,
            node: q.node,
            key,
            child: None,
            child_proof: None,
            provisional: None,
            shaping: &[],
        };
        if let Some(frame) = work.frame_pool[slot].pop() {
            let allow_cold = allow_cold && frame.allows_cold_inline_dispatch();
            let mut cold = ColdContext::new(
                &mut self.state.leaf_memos,
                prev_for_node,
                &mut work.cold_declined,
                &mut work.frame_pool,
                &mut work.builtin_solvers,
                &self.registry,
            );
            let mut used_cold = false;
            let inline_res = frame.try_answer_inline(&q.kind, &ctx, budget).or_else(|| {
                if !allow_cold {
                    return None;
                }
                let res = frame.try_answer_cold_inline(&q.kind, &ctx, &mut cold, budget);
                let transient = cold.take_transient_decline();
                match &res {
                    Some(Ok(_)) => used_cold = true,
                    None if !transient && can_memo_decline(&q.kind) => cold.mark_declined(q.node),
                    _ => {}
                }
                res
            });
            work.frame_pool[slot].push(frame);
            if used_cold {
                work.used_cold = true;
            }
            return Ok(match inline_res {
                Some(res) => InlineOutcome::Answered(res),
                None => InlineOutcome::Fallback(None),
            });
        }
        let frame = self.registry.frame_non_leaf(q)?;
        let allow_cold = allow_cold && frame.allows_cold_inline_dispatch();
        let mut cold = ColdContext::new(
            &mut self.state.leaf_memos,
            prev_for_node,
            &mut work.cold_declined,
            &mut work.frame_pool,
            &mut work.builtin_solvers,
            &self.registry,
        );
        let mut used_cold = false;
        let inline_res = frame.try_answer_inline(&q.kind, &ctx, budget).or_else(|| {
            if !allow_cold {
                return None;
            }
            let res = frame.try_answer_cold_inline(&q.kind, &ctx, &mut cold, budget);
            let transient = cold.take_transient_decline();
            match &res {
                Some(Ok(_)) => used_cold = true,
                None if !transient && can_memo_decline(&q.kind) => cold.mark_declined(q.node),
                _ => {}
            }
            res
        });
        if let Some(res) = inline_res {
            if used_cold {
                work.used_cold = true;
            }
            work.recycle_frame(q.solver, frame);
            Ok(InlineOutcome::Answered(res))
        } else {
            Ok(InlineOutcome::Fallback(Some(frame)))
        }
    }

    #[cold]
    #[inline(never)]
    fn seed_caches_along_dirty_path(
        &mut self,
        root_frag: FragmentId,
        seed_caches: bool,
        dirty_prev: &mut Vec<(NodeKey, FragmentId)>,
    ) {
        let mut stack = Vec::with_capacity(8);
        let mut children = Vec::new();
        stack.push(root_frag);
        while let Some(fid) = stack.pop() {
            children.clear();
            self.state.arena.with(fid, |f| {
                children.extend(f.children.iter().map(|c| c.fragment));
            });
            for &cid in &children {
                let (cnode, cspace, cepoch, cprov, has_children) =
                    self.state.arena.with(cid, |f| {
                        (
                            f.node,
                            f.key.0,
                            f.key.1,
                            f.provisional,
                            !f.children.is_empty(),
                        )
                    });
                if !self.tree.contains(cnode) || cprov.is_some() || cspace == SpaceId::default() {
                    continue;
                }
                if self.tree.epoch(cnode) != cepoch {
                    if has_children {
                        if dirty_prev.len() < 64 {
                            dirty_prev.push((cnode, cid));
                        }
                        stack.push(cid);
                    }
                    continue;
                }
                if !seed_caches {
                    continue;
                }
                let cs = self.tree.style(cnode);
                if cs.position == Position::Sticky || cs.establishes_columns() {
                    continue;
                }
                let solver = match cs.display {
                    Display::Flex | Display::InlineFlex => Solver::Flex,
                    Display::Grid | Display::InlineGrid => Solver::Grid,
                    Display::Block => Solver::Block,
                    _ => continue,
                };
                let cache = self.state.caches.cache_for(&self.state.arena, cnode);
                if cache
                    .lookup(solver, CacheKind::Layout, (cspace, cepoch))
                    .is_none()
                {
                    cache.store(solver, CacheKind::Layout, cid);
                }
            }
        }
    }

    #[inline(never)]
    pub(crate) fn try_root_cold(
        &mut self,
        w: &mut Work,
        kind: QuestionKind,
        budget: &mut Budget,
    ) -> Option<Result<(), LayoutRefusal>> {
        if w.record_observations || !self.registry.is_default() || budget.remaining <= 1 {
            return None;
        }
        let top = w.stack.pop()?;
        if top.provisional.is_some() || !top.solver.allows_cold_inline_dispatch() {
            w.stack.push(top);
            return None;
        }
        let key = match top.input {
            CacheInput::Box(_, s, e) => Some((s, e)),
            _ => None,
        };
        let prev_root = if !self.state.txn.active && !self.state.any_patched_descendant {
            self.state
                .accepted
                .filter(|&p| self.state.arena.with(p, |f| f.node == top.node))
        } else {
            None
        };
        let ctx = StepContext {
            prior: None,
            tree: &self.tree,
            arena: &self.state.arena,
            node: top.node,
            key,
            child: None,
            child_proof: None,
            provisional: top.provisional,
            shaping: &[],
        };
        let mut cold = ColdContext::new(
            &mut self.state.leaf_memos,
            prev_root,
            &mut w.cold_declined,
            &mut w.frame_pool,
            &mut w.builtin_solvers,
            &self.registry,
        );
        let res = top
            .solver
            .try_answer_cold_inline(&kind, &ctx, &mut cold, budget);
        match res {
            Some(Ok(answer)) => {
                w.used_cold = true;
                w.recycle_frame(top.solver_id, top.solver);
                self.finish_inline_answer(
                    w,
                    top.caller,
                    top.node,
                    top.solver_id,
                    top.input,
                    answer,
                );
                Some(Ok(()))
            }
            Some(Err(e)) => {
                if let CacheInput::Box(_, id, _) = top.input {
                    self.state.arena.release_space(id);
                }
                Some(Err(e))
            }
            None => {
                if budget.remaining > 1 {
                    w.cold_declined.insert(top.node);
                }
                if let Some(prev) = prev_root {
                    let (prev_space, prev_epoch) =
                        self.state.arena.with(prev, |f| (f.key.0, f.key.1));
                    if key.is_some_and(|(s, e)| s == prev_space && e != prev_epoch) {
                        w.warm_same_space = true;
                        let seed_caches = self.state.last_layout_used_cold;
                        self.seed_caches_along_dirty_path(prev, seed_caches, &mut w.dirty_prev);
                        if seed_caches {
                            self.state.last_layout_used_cold = false;
                        }
                    }
                }
                w.stack.push(top);
                None
            }
        }
    }
}
