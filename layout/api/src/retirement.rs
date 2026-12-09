//! A live job borrows its release owner or carries that owner with it.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;
use alloc::collections::LinkedList;
use core::{
    borrow::Borrow,
    cell::RefCell,
    mem,
    ops::{Deref, DerefMut},
};

#[must_use = "poll the release owner to reclaim queued layout storage at checkpoints"]
pub struct LayoutReleases<T: LayoutTree = SimpleTree> {
    waiting: RefCell<LinkedList<Box<LayoutJob<T>>>>,
    active: RefCell<Option<Box<LayoutJob<T>>>>,
}

impl<T: LayoutTree> Default for LayoutReleases<T> {
    fn default() -> Self {
        Self {
            waiting: Default::default(),
            active: Default::default(),
        }
    }
}

/// A movable host that owns both its job and its release queue.
pub type LayoutSession<T = SimpleTree> = LiveJob<T, LayoutReleases<T>>;

pub struct LiveJob<T: LayoutTree, O: Borrow<LayoutReleases<T>>> {
    job: Option<Box<LayoutJob<T>>>,
    owner: O,
}

impl<T: LayoutTree> LayoutReleases<T> {
    /// The owner remains pollable after the last job ends, including on unwind.
    /// A job cannot outlive a borrowed owner.
    ///
    /// ```compile_fail
    /// use exact_layout::*;
    /// fn escape(tree: SimpleTree, registry: SolverRegistry) {
    ///     let job;
    ///     {
    ///         let releases = LayoutReleases::default();
    ///         job = releases.job(1, 1, tree, registry);
    ///     }
    ///     drop(job);
    /// }
    /// ```
    pub fn job(
        &self,
        session: u64,
        generation: u64,
        tree: T,
        registry: SolverRegistry,
    ) -> LiveJob<T, &Self> {
        LiveJob::new(self, session, generation, tree, registry)
    }

    /// Transfer ownership of this queue to the session. Closing the job returns it.
    pub fn into_job(
        self,
        session: u64,
        generation: u64,
        tree: T,
        registry: SolverRegistry,
    ) -> LayoutSession<T> {
        LiveJob::new(self, session, generation, tree, registry)
    }

    pub fn step(&self, budget: &mut Budget) -> bool {
        let mut active = self.active.borrow_mut();
        loop {
            if active.is_none() && self.waiting.borrow().is_empty() {
                return true;
            }
            if !budget.charge(1) {
                return false;
            }
            let job = active.get_or_insert_with(|| {
                let mut next = self.waiting.borrow_mut().pop_front().unwrap();
                next.begin_release();
                next
            });
            if job.release_batch() {
                *active = None;
            }
        }
    }
}

impl<T: LayoutTree> Drop for LayoutReleases<T> {
    fn drop(&mut self) {
        // The last owner is the one synchronous shutdown boundary.
        while !self.step(&mut Budget::new(u32::MAX)) {}
    }
}

impl<T: LayoutTree, O: Borrow<LayoutReleases<T>>> LiveJob<T, O> {
    fn new(owner: O, session: u64, generation: u64, tree: T, registry: SolverRegistry) -> Self {
        Self {
            owner,
            job: Some(Box::new(LayoutJob::new(
                session, generation, tree, registry,
            ))),
        }
    }

    fn handoff(&mut self) {
        if let Some(job) = self.job.take() {
            self.owner.borrow().waiting.borrow_mut().push_back(job);
        }
    }

    pub fn releases(&self) -> &LayoutReleases<T> {
        self.owner.borrow()
    }
}

impl<T: LayoutTree> LayoutSession<T> {
    pub fn retire(mut self) -> LayoutReleases<T> {
        self.handoff();
        mem::take(&mut self.owner)
    }
}

impl<T: LayoutTree, O: Borrow<LayoutReleases<T>>> Deref for LiveJob<T, O> {
    type Target = LayoutJob<T>;
    fn deref(&self) -> &Self::Target {
        self.job.as_deref().unwrap()
    }
}
impl<T: LayoutTree, O: Borrow<LayoutReleases<T>>> DerefMut for LiveJob<T, O> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.job.as_deref_mut().unwrap()
    }
}
impl<T: LayoutTree, O: Borrow<LayoutReleases<T>>> Drop for LiveJob<T, O> {
    fn drop(&mut self) {
        self.handoff();
    }
}

impl<T: LayoutTree> LayoutJob<T> {
    fn begin_release(&mut self) {
        self.cancel();
        let state = &mut self.state;
        if let Some(work) = state.spare_work.take() {
            state.retire(work);
        }
        state.bookmarks.clear(&state.arena);
        if let Some(root) = state.accepted.take() {
            state.arena.release(root);
        }
        if let Some(shaping) = state.shaping.take() {
            shaping.close(&state.arena);
        }
        state.inline_cache.close(&state.arena);
        // What a revalidation abandoned with its job kept.
        mem::take(&mut state.txn.isolated).retire(&state.arena);
        state.txn.reclaim_marks(&state.arena);
        // A removal abandoned with its job: its box's record is released with the turn's.
        state.txn.abandon_removal();
    }

    fn release_batch(&mut self) -> bool {
        const RECORDS: usize = 32;
        let state = &mut self.state;
        if state.drain_releases(RECORDS) != 0 {
            return false;
        }
        let arena = &state.arena;
        for _ in 0..RECORDS {
            if let Some(item) = state.txn.undo.pop() {
                item.release(arena);
            } else if let Some(walk) = state.txn.retiring.pop() {
                walk.release(arena);
            } else if let Some((space, _, fragment)) = state.accepted_roots.pop() {
                arena.release_space(space);
                arena.release(fragment);
            } else if let Some((fragment, _)) = state.patched_live.pop() {
                arena.release(fragment);
            } else if state.patched_above.pop().is_some()
                || state.txn.dirty.pop().is_some()
                || state.caches.pop().is_some()
                || arena.retire_column_record()
                || arena.retire_natural_flag()
                || self.tree.retire_slot()
            {
                continue;
            } else if self.writes.pop_front().is_none() {
                return arena.release_queue().is_empty();
            }
        }
        false
    }
}
