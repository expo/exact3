//! A solver may resume the placements it proved independent in its last layout.
//! The bookmark owns no fragment. The accepted observation must still own that
//! exact answer, and the new question must have the same canonical space.
use super::ObservedNode;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::pages::Pages;
use crate::*;
use alloc::collections::BTreeSet;

pub(crate) struct Bookmark {
    pub fragment: FragmentId,
    pub serial: u64,
    first: usize,
    end: usize,
    pub overlays: BTreeSet<usize>,
}

/// A job's bookmarks by box: none until a solver keeps a finished layout.
/// The table is behind a trait object made only where one is kept, so a job
/// whose solvers keep none links none of the table's code. It is the page table every
/// job already holds for its boxes, a bookmark held apart from its slot: a job that
/// keeps bookmarks links one more instance of it and no second kind of table, and the
/// table is freed a bookmark and an overlay a step.
#[derive(Default)]
pub(crate) struct Bookmarks(Option<Box<dyn Marks>>);

/// What one call reads of a bookmark's overlays: so many of them, the first in each
/// chunk of the list, which may be the write that copies it, counting as five.
const OVERLAYS: usize = 256;

/// The placements a kept layout saved, as they are read: its fragment's list, with the
/// current layout of each retained overlay before `next` in its place.
struct Saved {
    children: ChildList,
    first: usize,
    end: usize,
    next: usize,
}

trait Marks {
    fn get(&self, node: &NodeKey) -> Option<&Bookmark>;
    fn get_mut(&mut self, node: &NodeKey) -> Option<&mut Bookmark>;
    fn insert(&mut self, node: NodeKey, mark: Bookmark) -> Option<Bookmark>;
    fn overlay(&mut self, node: &NodeKey, child: usize);
    fn remove(&mut self, node: &NodeKey) -> Option<Bookmark>;
    fn retire(self: Box<Self>, arena: &FragmentArena);
    fn is_empty(&self) -> bool;
}
impl Marks for Pages<Box<Bookmark>> {
    fn get(&self, node: &NodeKey) -> Option<&Bookmark> {
        self.find(node).map(|mark| &**mark)
    }
    fn get_mut(&mut self, node: &NodeKey) -> Option<&mut Bookmark> {
        self.find_mut(node).map(|mark| &mut **mark)
    }
    fn insert(&mut self, node: NodeKey, mark: Bookmark) -> Option<Bookmark> {
        Pages::insert(self, node, Box::new(mark)).map(|old| *old)
    }
    fn overlay(&mut self, node: &NodeKey, child: usize) {
        if let Some(mark) = self.find_mut(node) {
            mark.overlays.insert(child);
        }
    }
    fn remove(&mut self, node: &NodeKey) -> Option<Bookmark> {
        Pages::remove(self, node).map(|mark| *mark)
    }
    fn retire(self: Box<Self>, arena: &FragmentArena) {
        let mut table = *self;
        if !Pages::is_empty(&table) {
            arena.retire_steps(
                core::iter::from_fn(move || table.pop()).flat_map(|mark| {
                    core::iter::once(()).chain(mark.overlays.into_iter().map(drop))
                }),
            );
        }
    }
    fn is_empty(&self) -> bool {
        Pages::is_empty(self)
    }
}

impl Bookmarks {
    pub fn get(&self, node: &NodeKey) -> Option<&Bookmark> {
        self.0.as_ref()?.get(node)
    }
    pub fn get_mut(&mut self, node: &NodeKey) -> Option<&mut Bookmark> {
        self.0.as_mut()?.get_mut(node)
    }
    /// Only a solver that keeps a layout reaches this: it makes the table.
    pub(crate) fn keep(
        &mut self,
        arena: &FragmentArena,
        node: NodeKey,
        fragment: FragmentId,
        serial: u64,
    ) {
        self.insert(arena, node, Bookmark::new(fragment, serial));
    }
    fn insert(&mut self, arena: &FragmentArena, node: NodeKey, mark: Bookmark) {
        if let Some(old) = self
            .0
            .get_or_insert_with(|| Box::<Pages<Box<Bookmark>>>::default())
            .insert(node, mark)
        {
            arena.retire_values(old.overlays);
        }
    }
    /// The child at `child` of `node` holds a patched layout.
    pub fn overlay(&mut self, node: &NodeKey, child: usize) {
        if let Some(table) = &mut self.0 {
            table.overlay(node, child)
        }
    }
    pub fn remove(&mut self, arena: &FragmentArena, node: &NodeKey) {
        if let Some(mark) = self.0.as_mut().and_then(|table| table.remove(node)) {
            arena.retire_values(mark.overlays)
        }
    }
    pub fn clear(&mut self, arena: &FragmentArena) {
        if let Some(table) = self.0.take() {
            table.retire(arena)
        }
    }
    pub fn is_empty(&self) -> bool {
        self.0.as_ref().is_none_or(|table| table.is_empty())
    }
}

impl Bookmark {
    pub fn new(fragment: FragmentId, serial: u64) -> Self {
        Self {
            fragment,
            serial,
            first: usize::MAX,
            end: 0,
            overlays: BTreeSet::new(),
        }
    }
    pub fn changed(&mut self, first: usize, end: usize) {
        self.first = self.first.min(first);
        self.end = self.end.max(end);
    }
    /// Raw `(first, end)` dirty child range recorded on this bookmark (excluding overlays).
    #[inline]
    pub fn dirty_range(&self) -> (usize, usize) {
        (self.first, self.end)
    }
}

pub struct ChildResume<'a> {
    pub tree: &'a dyn LayoutTree,
    pub arena: &'a FragmentArena,
    pub node: NodeKey,
    pub children: ChildList,
    /// The unchanged prefix, and the end of the edited range in the new list.
    pub first: usize,
    pub end: usize,
}

/// A completed child layout can be kept when its solver proved independence.
pub struct CompletedChildren<'a> {
    arena: &'a FragmentArena,
    bookmarks: &'a mut Bookmarks,
    node: NodeKey,
    fragment: FragmentId,
    serial: u64,
}
impl CompletedChildren<'_> {
    pub fn keep(self) {
        self.bookmarks.insert(
            self.arena,
            self.node,
            Bookmark::new(self.fragment, self.serial),
        );
    }
}

impl crate::job::ActiveFrame {
    pub(crate) fn finished_children(
        &self,
        bookmarks: &mut Bookmarks,
        arena: &FragmentArena,
        fragment: FragmentId,
    ) {
        if self.run_serial != 0 {
            self.solver.finished_children(CompletedChildren {
                arena,
                bookmarks,
                node: self.node,
                fragment,
                serial: self.run_serial,
            });
        }
    }
}

pub struct ChildAnswers<'a> {
    pub(crate) serial: u64,
    pub(crate) caches: &'a crate::pages::Pages<crate::NodeCache>,
}
impl StepContext<'_> {
    /// The layout the same run accepted from this child, if its inputs still
    /// stand. The solver proves its own offer independent of the other rows.
    pub fn previous_child(&self, child: NodeKey) -> Option<FragmentId> {
        let prior = self.prior.as_ref()?;
        let obs = prior.caches.observation(&child)?;
        if obs.parent != Some(self.node)
            || obs.parent_run != prior.serial
            || obs.has_patched_descendant
            || obs.ineligible
            || obs.standing != 0
        {
            return None;
        }
        let id = obs.accepted?;
        (self.arena.with(id, |f| f.key.1) == self.tree.epoch(child)).then_some(id)
    }
}

/// The last independent run. Only a solver that resumes reads its placements, so a job
/// whose solvers resume nothing links none of what reads them.
pub struct SavedChildren<'a> {
    tree: &'a dyn LayoutTree,
    state: &'a crate::job::JobState,
    mark: &'a Bookmark,
    node: NodeKey,
    space: SpaceId,
    /// What earlier calls read, and what this one leaves to be read.
    read: &'a core::cell::Cell<Option<Box<dyn core::any::Any>>>,
}

impl SavedChildren<'_> {
    /// The placements the run saved, if they answer the box's question now. A call reads
    /// a bounded part of the bookmark's overlays and answers none where more are left:
    /// the frame then waits, and its solver asks again in the polls that follow.
    pub fn placements(&self) -> Option<ChildResume<'_>> {
        let mut saved = match self.read.take() {
            Some(read) => read.downcast().expect("placements being read"),
            None => self.begin()?,
        };
        if !self.read_part(&mut saved)? {
            self.read.set(Some(saved));
            return None;
        }
        Some(ChildResume {
            tree: self.tree,
            arena: &self.state.arena,
            node: self.node,
            children: core::mem::take(&mut saved.children),
            first: saved.first,
            end: saved.end,
        })
    }

    fn begin(&self) -> Option<Box<Saved>> {
        let mark = self.mark;
        let arena = &self.state.arena;
        let obs = self.state.caches.observation(&self.node)?;
        if obs.accepted != Some(mark.fragment)
            || obs.run_serial != mark.serial
            || arena.with(mark.fragment, |f| f.key.0) != self.space
            || mark.first == usize::MAX
        {
            return None;
        }
        let len = self.tree.children(self.node).len();
        let first = mark.first.min(len);
        let old_children = arena.with(mark.fragment, |old| old.children.clone());
        // With as many children as it had, a column is written over its kept list, and
        // otherwise after the children that stand before its first change.
        let children = if len == old_children.len() {
            old_children
        } else {
            old_children.prefix(arena, first.min(old_children.len()))
        };
        Some(Box::new(Saved {
            children,
            first,
            end: mark.end.min(len),
            next: 0,
        }))
    }

    /// Reads a part of the retained overlays. Whether none is left; none where one is no
    /// child the layout placed there.
    fn read_part(&self, saved: &mut Saved) -> Option<bool> {
        let state = self.state;
        let old_children = state.arena.with(self.mark.fragment, |f| f.children.clone());
        let children = self.tree.children(self.node);
        let len = children.len();
        let suffix = if len == old_children.len() {
            saved.end
        } else {
            len
        };
        let next = saved.next;
        let overlays = &self.mark.overlays;
        let retained = overlays
            .range(next..saved.first.max(next))
            .chain(overlays.range(suffix.max(next)..len.max(next)));
        let (mut left, mut chunk) = (OVERLAYS, usize::MAX);
        for &i in retained {
            if left == 0 {
                saved.next = i;
                return Some(false);
            }
            let begun = core::mem::replace(&mut chunk, i / CHUNK_SIZE) != chunk;
            left = left.saturating_sub(if begun { 5 } else { 1 });
            let placed = *old_children.get(i)?;
            let key = children[i];
            if state.arena.with(placed.fragment, |f| f.node) != key {
                return None;
            }
            let current = state.patched_live.get(&key).map(|p| p.0).or_else(|| {
                state
                    .caches
                    .observation(&key)
                    .filter(|obs| obs.parent == Some(self.node))
                    .filter(|obs| obs.parent_run == self.mark.serial)
                    .and_then(|obs| obs.accepted)
            });
            if let Some(fragment) = current {
                let current = PlacedChild { fragment, ..placed };
                saved.children.replace(&state.arena, i, current);
            }
        }
        Some(true)
    }
}

impl crate::job::JobState {
    /// Enters the frame on top of the stack. The frame of a layout question in a
    /// recording layout is resumed from what its box saved, under the serial of the run
    /// that saved it, where its solver takes it. One with more to read waits: it is
    /// entered by the poll that reads the last of it (LLP 1186 §3.3).
    pub(crate) fn enter(&mut self, tree: &dyn LayoutTree, work: &mut crate::job::Work) {
        let frame = work.stack.last_mut().expect("a frame to enter");
        let node = frame.node;
        if work.record_observations {
            if let crate::job::CacheInput::Box(CacheKind::Layout, space, _) = frame.input {
                let serial = self.bookmarks.get(&node).and_then(|mark| {
                    let saved = SavedChildren {
                        tree,
                        state: self,
                        mark,
                        node,
                        space,
                        read: &work.resuming,
                    };
                    frame.solver.resume(&saved).then_some(mark.serial)
                });
                if work.resuming.get_mut().is_some() {
                    return;
                }
                frame.run_serial = serial.unwrap_or_else(|| {
                    self.pass_serial = self.pass_serial.wrapping_add(1).max(1);
                    self.pass_serial
                });
            }
        }
        self.bookmarks.remove(&self.arena, &node);
        self.txn.isolated.remove(&node);
    }
}
impl ObservedNode {
    // Descendants record the questions of the accepted layout. An answer at
    // another width can change even when the accepted layout's answer holds.
    fn covers_descendants(&self) -> bool {
        !self.ineligible
            && (self.questions.len() <= 1
                || self.questions.iter().all(|(_, answer)| match answer {
                    super::ObservedAnswer::Layout { fragment, .. } => {
                        Some(*fragment) == self.accepted
                    }
                    _ => true,
                }))
    }
}
impl LayoutJob {
    /// Whether a box's recorded questions are those of the layout now accepted: each
    /// box from its parent to the root last ran when the accepted run of the box above
    /// asked it. A box answered from its cache with another fragment takes a serial no
    /// child holds, and the boxes below its children were not visited: only the walk
    /// to the root finds that their questions belong to a layout no longer accepted.
    pub(super) fn asked_by_accepted_layout<'a>(
        &'a self,
        mut node: NodeKey,
        mut obs: &'a ObservedNode,
        isolating: bool,
    ) -> bool {
        loop {
            match self.asked_above(node, obs, isolating) {
                Ok(above) => (node, obs) = above,
                Err(asked) => return asked,
            }
        }
    }

    /// That walk for a box a revalidation would isolate, a charge for each `LEVELS`
    /// levels of it.
    pub(super) async fn isolates(&self, mut node: NodeKey, slices: &LayoutCheckpoints) -> bool {
        let Some(mut obs) = self.state.caches.observation(&node) else {
            return false;
        };
        let mut walked = 0;
        loop {
            match self.asked_above(node, obs, true) {
                Ok(above) => (node, obs) = above,
                Err(asked) => return asked,
            }
            walked += 1;
            if walked % super::LEVELS == 0 {
                slices.charge().await;
            }
        }
    }

    /// One level of the walk: the box above `node` and its record, where `node` last
    /// ran when the accepted run of that box asked it, or the walk's answer where it
    /// ends.
    fn asked_above<'a>(
        &'a self,
        node: NodeKey,
        obs: &'a ObservedNode,
        isolating: bool,
    ) -> Result<(NodeKey, &'a ObservedNode), bool> {
        let Some(parent) = obs.parent else {
            return Err(self.state.accepted_roots.contains_key(&node));
        };
        if isolating && !obs.covers_descendants() {
            return Err(false);
        }
        let Some(above) = self.state.caches.observation(&parent) else {
            return Err(false);
        };
        if !self.tree.contains(parent)
            || (self.tree.epoch(parent) != obs.parent_epoch
                && !(obs.parent_run != 0
                    && above.accepted.is_some_and(|id| {
                        self.state.arena.with(id, |f| f.key.1) == self.tree.epoch(parent)
                    })))
            || above.run_serial != obs.parent_run
        {
            return Err(false);
        }
        Ok((parent, above))
    }

    // A containing block can ask a positioned descendant directly. Only a
    // change of tree parent severs the moved box's link to its previous caller.
    pub(super) fn forget_parent_run(&mut self, node: NodeKey) {
        if self.state.caches.observation(&node).is_some() {
            self.save_observed_for_txn(node);
            let obs = self.state.caches.observation_mut(&node).unwrap();
            obs.parent = None;
            obs.parent_run = 0;
        }
    }

    /// The first measured leaf adds the available block size to each ancestor's
    /// canonical space. Recover the full offer from the nearest unchanged parent.
    pub(crate) fn changed_leaf_membership(&mut self, mut child: NodeKey, added: bool) {
        while let Some(p) = self.tree.parent(child) {
            self.child_changed(child);
            self.touch_local_with_undo(p);
            self.state.txn.mark_dirty(p);
            if self.tree.deps(p).available_block != u64::from(added) {
                break;
            }
            child = p;
        }
    }

    pub(crate) fn child_changed(&mut self, child: NodeKey) {
        if self.state.bookmarks.is_empty() || !self.tree.contains(child) {
            return;
        }
        if let Some(parent) = self.tree.parent(child) {
            if let Some(mark) = self.state.bookmarks.get_mut(&parent) {
                let i = self.tree.child_index(child).unwrap();
                mark.changed(i, i + 1);
            }
        }
    }
}

impl crate::job::JobState {
    /// The work in progress, taken to be given up. A frame of it that waits was asked, and
    /// what its box saved is used once: its bookmark is consumed as its entry would.
    pub(crate) fn abandoned(&mut self) -> Option<Box<crate::job::Work>> {
        let mut work = self.current.take()?;
        if work.resuming.get_mut().is_some() {
            let node = work.stack.last().expect("a frame that waits").node;
            self.bookmarks.remove(&self.arena, &node);
        }
        Some(work)
    }
}
