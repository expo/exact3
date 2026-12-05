//! Whether a covered navigation entry holds a scroller.
//!
//! In each outlet the top entry of the selected tab's stack takes input, and the content of
//! every other entry is covered. The engine keeps no coverage between scrolls. With a
//! revision pending a scroll is judged by the live scene, projected for that scroll, so a
//! navigation, a row or a bar mode not yet presented covers its list or uncovers it. With
//! none pending the presented scene answers, and what is read beside it is the entry that
//! holds the scroller and those over it in its stack, to the first in its outlet.
use super::*;

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Whether a covered entry holds a scroller, given its host node.
    pub(super) fn covers(&self, node: u32) -> bool {
        if !self.navigates() {
            return self.scene.snapshot().inert(node);
        }
        #[cfg(test)]
        if self.seed == Seed::PresentedScroll {
            return self.scene.snapshot().inert(node);
        }
        if self.publication.dirty() {
            // Where no live scene can be made, none takes the scroll.
            return self.live_covers(node).unwrap_or(true);
        }
        let scene = self.scene.snapshot();
        #[cfg(not(exact_native))]
        if let Some(last) = &self.last {
            return self.covered_in(&scene, last, node);
        }
        scene.inert(node)
    }

    /// Whether a change may cover an entry or uncover it: the plan has a router, or in a
    /// native catalogue a bar. A product whose links select neither holds none of what
    /// answers.
    fn navigates(&self) -> bool {
        #[cfg(exact_native)]
        if SELECT & exact_core_plan::NATIVE_BAR != 0 && self.sites.navigation {
            return true;
        }
        ROUTES && self.plan.router.is_some()
    }

    /// The same by the live scene, projected for the one answer. The native scene's own
    /// rule is of the selected stack.
    fn live_covers(&self, node: u32) -> Option<bool> {
        let core = self.session.as_ref()?.style_reader();
        let mut numbers = self.numbers.clone();
        let projection = self
            .sites
            .project::<EDITS>(&core, &self.entries, &mut numbers);
        let projection = projection.ok()?;
        let mut live = Scene::new(self.scene.session(), self.generation).ok()?;
        #[cfg(exact_native)]
        {
            live.walked(projection.tables).ok()?;
            Some(live.snapshot().inert(node))
        }
        #[cfg(not(exact_native))]
        {
            live.make(None, &projection.tables).ok()?;
            let covered = self.covered_in(&live.snapshot(), &projection, node);
            Some(covered)
        }
    }

    /// Whether a covered entry holds a node of `scene`, whose projection is `last`. Where a
    /// declared tab is selected, the entries of its stack are covered by the entries over
    /// them there, and every other entry is; an entry not mounted keeps the outlet of the
    /// one under it. The scene's own rule, which numbers the visits of every tab in one
    /// order, stands for a router with none, and is asked at once where the product's links
    /// select no tab.
    #[cfg(not(exact_native))]
    fn covered_in(
        &self,
        scene: &exact_scene::Snapshot,
        last: &publication::Projection,
        node: u32,
    ) -> bool {
        let tabs = SELECT & self.links.property_mask & exact_core_plan::TABS != 0;
        #[cfg(test)]
        let tabs = tabs || self.seed == Seed::ScannedRoutes;
        if !tabs {
            return scene.inert(node);
        }
        let route = self.session.as_ref().and_then(Session::route);
        let read = || {
            #[cfg(test)]
            self.declarations_read.set(self.declarations_read.get() + 1);
        };
        let selected = route.and_then(|(routes, value)| routes.selected(value, read));
        #[cfg(test)]
        let selected = selected.filter(|_| self.seed != Seed::FlatTabs);
        let Some(selected) = selected else {
            return scene.inert(node);
        };
        let entry = |visit: u64| {
            #[cfg(test)]
            self.entries_read.set(self.entries_read.get() + 1);
            Some(last.tables.sides.entries.get(&visit)?.0)
        };
        let covered = |node: u32| {
            let keyed = last.keyed.nodes.get(&node);
            let held = keyed.and_then(|(visit, _)| entry(*visit));
            let Some(held) = held.filter(|held| held.node == node) else {
                return false;
            };
            let Some(mut over) = selected.over(held.order) else {
                return true;
            };
            let mut outlet = held.outlet;
            over.any(|visit| {
                if let Some(over) = entry(visit).filter(|over| over.node != 0) {
                    outlet = over.outlet;
                }
                outlet == held.outlet
            })
        };
        core::iter::successors(Some(node), |node| scene.parent(*node)).any(covered)
    }
}
