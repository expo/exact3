//! Parent-observed answers and per-node observation recording for incremental revalidation.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

/// One question a parent solver asked a child during the parent's most recent run,
/// together with the answer the parent observed. An intrinsic question is held apart:
/// most boxes are asked none, and in place it would make every entry 64 bytes, not 24.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ObservedAnswer {
    Layout {
        space: SpaceId,
        fragment: FragmentId,
    },
    Measure {
        space: SpaceId,
        fragment: FragmentId,
    },
    Intrinsic(alloc::rc::Rc<IntrinsicAnswer>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IntrinsicAnswer {
    pub(super) input: IntrinsicInput,
    pub(super) sizes: MinMaxSizes,
}

// A ceiling, read on a 64-bit target: a 32-bit one holds the pair in 16 bytes.
const _: () = assert!(core::mem::size_of::<(Solver, ObservedAnswer)>() <= 24);

impl ObservedAnswer {
    pub(super) fn retain(&self, arena: &FragmentArena) {
        match *self {
            Self::Layout { space, fragment } | Self::Measure { space, fragment } => {
                arena.retain_space(space);
                arena.retain(fragment);
            }
            Self::Intrinsic(_) => {}
        }
    }
    pub(super) fn release(&self, arena: &FragmentArena) {
        match *self {
            Self::Layout { space, fragment } | Self::Measure { space, fragment } => {
                arena.release_space(space);
                arena.release(fragment);
            }
            Self::Intrinsic(_) => {}
        }
    }
}

#[derive(Default)]
pub(crate) struct ObservedNode {
    pub(crate) parent: Option<NodeKey>,
    pub(crate) parent_epoch: Epoch,
    pub(crate) parent_run: u64,
    pub(crate) run_serial: u64,
    pub(crate) pending_epoch: Epoch,
    pub(crate) pending_run: u64,
    pub(crate) pending_matched: u8,
    pub(crate) ineligible: bool,
    pub(crate) has_patched_descendant: bool,
    /// What the parent asked at its epoch: first the `standing` questions of its
    /// measuring frames, whose answers it holds across layout runs, then those of
    /// its last layout run.
    pub(crate) questions: Vec<(Solver, ObservedAnswer)>,
    pub(crate) standing: usize,
    /// A standing question went unrecorded, so the list never becomes complete.
    pub(crate) lost: bool,
    pub(crate) accepted: Option<FragmentId>,
}

impl ObservedNode {
    pub(super) fn clone_retaining(&self, arena: &FragmentArena) -> Self {
        for (_, ans) in &self.questions {
            ans.retain(arena);
        }
        if let Some(id) = self.accepted {
            arena.retain(id);
        }
        Self {
            parent: self.parent,
            parent_epoch: self.parent_epoch,
            parent_run: self.parent_run,
            run_serial: self.run_serial,
            pending_epoch: Epoch(0),
            pending_run: 0,
            pending_matched: 0,
            ineligible: self.ineligible,
            has_patched_descendant: self.has_patched_descendant,
            questions: self.questions.clone(),
            standing: self.standing,
            lost: self.lost,
            accepted: self.accepted,
        }
    }
    pub(crate) fn clear_questions(&mut self, arena: &FragmentArena) {
        self.end_run(arena);
        for (_, ans) in self.questions.drain(..) {
            ans.release(arena);
        }
        self.standing = 0;
        self.pending_matched = 0;
    }
    /// Drop the questions of the parent's last layout run and keep the standing ones.
    pub(super) fn end_run(&mut self, arena: &FragmentArena) {
        for (_, ans) in self.questions.drain(self.standing..) {
            ans.release(arena);
        }
        self.pending_matched = 0;
    }
    pub(crate) fn release_all(&mut self, arena: &FragmentArena) {
        self.clear_questions(arena);
        if let Some(id) = self.accepted.take() {
            arena.release(id);
        }
    }
}

/// Every fragment field a parent solver can observe from a child's layout or measure answer.
pub(crate) fn parent_summary_eq(style: &BoxStyle, a: &Fragment, b: &Fragment) -> bool {
    let edges_observable = style.leaf_sizing == LeafSizing::Button
        || (style.display == Display::Block
            && style.overflow[0] == Overflow::Visible
            && style.overflow[1] == Overflow::Visible)
        || a.break_token.is_some()
        || b.break_token.is_some();
    a.index == b.index
        && a.size == b.size
        && a.overflow_for_parent(style) == b.overflow_for_parent(style)
        && a.baselines == b.baselines
        && (!edges_observable || (a.padding == b.padding && a.border == b.border))
        && a.bfc_block_offset == b.bfc_block_offset
        && a.self_collapsing == b.self_collapsing
        && a.end_margin_strut == b.end_margin_strut
        && a.exclusions_out == b.exclusions_out
        && a.break_token == b.break_token
        && a.out_of_flow == b.out_of_flow
        && a.proof == b.proof
        && a.provisional == b.provisional
}

impl<T: LayoutTree> LayoutJob<T> {
    /// Record an answer observed by `caller` (or layout root when `None`) for `node`.
    #[inline(never)]
    pub(crate) fn record_observation(
        &mut self,
        caller: Option<(NodeKey, Solver, Epoch, u64)>,
        node: NodeKey,
        solver: Solver,
        kind: CacheInput,
        answer: FrameAnswer,
        node_run: Option<u64>,
    ) {
        self.record_observation_inner(caller, node, solver, kind, answer, node_run, false);
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_observation_inner(
        &mut self,
        caller: Option<(NodeKey, Solver, Epoch, u64)>,
        node: NodeKey,
        solver: Solver,
        kind: CacheInput,
        answer: FrameAnswer,
        node_run: Option<u64>,
        force_ineligible: bool,
    ) {
        if node.is_anonymous_text() {
            return;
        }
        if let Some((parent, _, _, _)) = caller {
            if parent == node {
                return;
            }
        }
        let style_ineligible = |ps: Solver, s: &BoxStyle| {
            s.display == Display::Contents
                || (s.display == Display::Inline
                    && !matches!(s.position, Position::Absolute | Position::Fixed)
                    && !matches!(ps, Solver::Flex | Solver::Grid))
        };
        // Fast path for unchanged single- or multi-question siblings during a parent re-run:
        // match questions in order against `obs.questions` and only advance
        // `(parent_epoch, parent_run)` via `TxnUndo::ObservedHeader` once all match,
        // avoiding `ObservedNode` cloning, arena refcount churn, and Vec reallocations.
        if node_run.is_none() && !force_ineligible {
            if let Some((parent, parent_solver, parent_epoch, parent_run)) = caller {
                if parent_run != 0
                    && parent_solver != Solver::Columns
                    && !style_ineligible(parent_solver, self.tree.style(node))
                {
                    let serial_unchanged = match (kind, answer) {
                        (CacheInput::Box(CacheKind::Layout, _, _), FrameAnswer::Layout(frag)) => {
                            !self
                                .state
                                .bookmarks
                                .get(&node)
                                .is_some_and(|m| m.fragment == frag)
                                && !self
                                    .state
                                    .txn
                                    .isolated
                                    .get(&node)
                                    .is_some_and(|&(id, _)| id == frag)
                        }
                        _ => true,
                    };
                    if serial_unchanged {
                        let matches_entry =
                            |accepted: Option<FragmentId>, entry: &(Solver, ObservedAnswer)| {
                                entry.0 == solver
                                    && match (kind, answer, &entry.1) {
                                        (
                                            CacheInput::Box(CacheKind::Layout, space, _),
                                            FrameAnswer::Layout(frag),
                                            ObservedAnswer::Layout {
                                                space: os,
                                                fragment: of,
                                            },
                                        ) => *os == space && *of == frag && accepted == Some(frag),
                                        (
                                            CacheInput::Box(CacheKind::Measure, space, _),
                                            FrameAnswer::Layout(frag),
                                            ObservedAnswer::Measure {
                                                space: os,
                                                fragment: of,
                                            },
                                        ) => *os == space && *of == frag,
                                        (
                                            CacheInput::Intrinsic(input),
                                            FrameAnswer::Intrinsic(sizes),
                                            ObservedAnswer::Intrinsic(ia),
                                        ) => ia.input == input && ia.sizes == sizes,
                                        _ => false,
                                    }
                            };
                        if let Some(obs) = self.state.caches.observation_mut(&node) {
                            if obs.parent == Some(parent)
                                && !obs.ineligible
                                && !obs.lost
                                && obs.standing == 0
                                && !obs.questions.is_empty()
                            {
                                let accepted = obs.accepted;
                                if obs.parent_epoch == parent_epoch && obs.parent_run == parent_run
                                {
                                    if obs.questions.iter().any(|e| matches_entry(accepted, e)) {
                                        return;
                                    }
                                } else {
                                    let matched = if obs.pending_epoch == parent_epoch
                                        && obs.pending_run == parent_run
                                    {
                                        usize::from(obs.pending_matched)
                                    } else {
                                        0
                                    };
                                    if matched < obs.questions.len()
                                        && matches_entry(accepted, &obs.questions[matched])
                                    {
                                        let next = matched + 1;
                                        if next == obs.questions.len() {
                                            let old_epoch = obs.parent_epoch;
                                            let old_run = obs.parent_run;
                                            obs.parent_epoch = parent_epoch;
                                            obs.parent_run = parent_run;
                                            obs.pending_matched = 0;
                                            if self.state.txn.active
                                                && (node.index as usize)
                                                    < self.state.txn.initial_slots
                                                && !self.state.txn.observed_saved.contains(&node)
                                            {
                                                self.state.txn.undo.push(TxnUndo::ObservedHeader {
                                                    key: node,
                                                    parent_epoch: old_epoch,
                                                    parent_run: old_run,
                                                });
                                            }
                                        } else {
                                            obs.pending_epoch = parent_epoch;
                                            obs.pending_run = parent_run;
                                            obs.pending_matched = next as u8;
                                        }
                                        return;
                                    } else if matched > 0
                                        && obs.questions[..matched]
                                            .iter()
                                            .any(|e| matches_entry(accepted, e))
                                    {
                                        return;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        self.save_observed_for_txn(node);
        let switched_serial = if node_run.is_none() {
            if let FrameAnswer::Layout(frag) = answer {
                let prev = self
                    .state
                    .caches
                    .observation(&node)
                    .and_then(|o| o.accepted);
                if let Some(mark) = self
                    .state
                    .bookmarks
                    .get(&node)
                    .filter(|m| m.fragment == frag)
                {
                    Some(mark.serial)
                } else if let Some(&(_, serial)) = self
                    .state
                    .txn
                    .isolated
                    .get(&node)
                    .filter(|(id, _)| *id == frag)
                {
                    Some(serial)
                } else if prev != Some(frag) {
                    self.state.pass_serial = self.state.pass_serial.wrapping_add(1).max(1);
                    Some(self.state.pass_serial)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            node_run
        };
        let arena = &self.state.arena;
        let tree = &self.tree;
        let obs = self
            .state
            .caches
            .cache_for(&self.state.arena, node)
            .observed
            .get_or_insert_with(Box::default);
        if let Some(serial) = switched_serial {
            if matches!(kind, CacheInput::Box(CacheKind::Layout, _, _)) {
                obs.run_serial = serial;
            }
        }
        match caller {
            None => {
                obs.parent = None;
                obs.parent_epoch = Epoch(0);
                obs.parent_run = 0;
                obs.clear_questions(arena);
                obs.ineligible = false;
                if let FrameAnswer::Layout(frag) = answer {
                    if obs.accepted != Some(frag) {
                        arena.retain(frag);
                        if let Some(old) = obs.accepted.replace(frag) {
                            arena.release(old);
                        }
                    }
                }
            }
            Some((parent, parent_solver, parent_epoch, parent_run)) => {
                if obs.parent == Some(parent)
                    && obs.pending_matched > 0
                    && obs.pending_epoch == parent_epoch
                    && obs.pending_run == parent_run
                {
                    let keep = usize::from(obs.pending_matched).min(obs.questions.len());
                    for (_, ans) in obs.questions.drain(keep..) {
                        ans.release(arena);
                    }
                    obs.standing = obs.standing.min(keep);
                    obs.parent_epoch = parent_epoch;
                    obs.parent_run = parent_run;
                    obs.pending_matched = 0;
                    obs.ineligible = false;
                    obs.lost = false;
                } else if obs.parent != Some(parent) || obs.parent_epoch != parent_epoch {
                    obs.clear_questions(arena);
                    obs.parent = Some(parent);
                    obs.parent_epoch = parent_epoch;
                    obs.parent_run = parent_run;
                    obs.ineligible = false;
                    obs.lost = false;
                } else if parent_run != 0 && obs.parent_run != parent_run {
                    // Another layout run of the same parent at the same epoch. What its
                    // measuring frames asked still stands: the answers they gave the
                    // boxes above are held there, and a changed one moves them.
                    obs.end_run(arena);
                    obs.parent_run = parent_run;
                    obs.ineligible = obs.lost;
                }
                let style = tree.style(node);
                if force_ineligible
                    || parent_solver == Solver::Columns
                    || style_ineligible(parent_solver, style)
                {
                    obs.ineligible = true;
                }
                let entry = match (kind, answer) {
                    (CacheInput::Box(CacheKind::Layout, space, _), FrameAnswer::Layout(frag)) => {
                        if obs.accepted != Some(frag) {
                            arena.retain(frag);
                            if let Some(old) = obs.accepted.replace(frag) {
                                arena.release(old);
                            }
                        }
                        ObservedAnswer::Layout {
                            space,
                            fragment: frag,
                        }
                    }
                    (CacheInput::Box(CacheKind::Measure, space, _), FrameAnswer::Layout(frag)) => {
                        ObservedAnswer::Measure {
                            space,
                            fragment: frag,
                        }
                    }
                    (CacheInput::Intrinsic(input), FrameAnswer::Intrinsic(sizes)) => {
                        ObservedAnswer::Intrinsic(alloc::rc::Rc::new(IntrinsicAnswer {
                            input,
                            sizes,
                        }))
                    }
                    _ => return,
                };
                let stands = parent_run == 0;
                if obs.ineligible {
                    obs.lost |= stands;
                } else {
                    let already = obs.questions.iter().position(|(s, a)| {
                        *s == solver
                            && match (a, &entry) {
                                (
                                    ObservedAnswer::Layout { space: a, .. },
                                    ObservedAnswer::Layout { space: b, .. },
                                ) => a == b,
                                (
                                    ObservedAnswer::Measure { space: a, .. },
                                    ObservedAnswer::Measure { space: b, .. },
                                ) => a == b,
                                (ObservedAnswer::Intrinsic(a), ObservedAnswer::Intrinsic(b)) => {
                                    a.input == b.input
                                }
                                _ => false,
                            }
                    });
                    if already.is_none() && obs.questions.len() >= 6 {
                        obs.ineligible = true;
                        obs.lost |= stands;
                        return;
                    }
                    entry.retain(arena);
                    let at = already.unwrap_or(obs.questions.len());
                    if let Some(idx) = already {
                        let old = core::mem::replace(&mut obs.questions[idx].1, entry);
                        old.release(arena);
                    } else {
                        // A box is asked one question or two: the list holds no more
                        // than it has.
                        obs.questions.reserve_exact(1);
                        obs.questions.push((solver, entry));
                    }
                    if stands && at >= obs.standing {
                        let asked = obs.questions.remove(at);
                        obs.questions.insert(obs.standing, asked);
                        obs.standing += 1;
                    }
                }
            }
        }
    }
}
