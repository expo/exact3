use super::*;

impl Present<'_> {
    /// Visits only marks of the union, then follows the recorded readers.
    pub(super) fn targets(&mut self, w: &Read, group: usize) -> Vec<u32> {
        let mut targets = std::mem::take(&mut self.scopes.targets);
        if self.scopes.fault(PresentFault::AllocateScratch) {
            targets = Vec::new();
        }
        let before = targets.capacity();
        targets.clear();
        #[cfg(debug_assertions)]
        {
            let fault = if self.scopes.fault(PresentFault::AllocateResourceWalk) {
                crate::data::IndexFault::AllocatingWalk
            } else {
                crate::data::IndexFault::None
            };
            self.scopes.groups[group].users.set_fault(fault);
        }
        let g = &self.scopes.groups[group];
        let member = w
            .world
            .schema
            .columns
            .iter()
            .position(|c| c.id == g.component)
            .filter(|_| !self.scopes.fault(PresentFault::MissMembership));
        let old_rule = self.scopes.fault(PresentFault::AnyOwnerMark)
            || self.scopes.fault(PresentFault::GatherBySort);
        let unrelated = self.scopes.fault(PresentFault::GatherUnrelated);
        let wrong = self.scopes.seeded(PresentSeed::WrongMembers);
        for slot in 0..w.world.store.columns().len() {
            let [own, cross, whole] = g.columns[slot];
            if own + cross + whole == 0
                && member != Some(slot)
                && !old_rule
                && !unrelated
                && !self.scopes.fault(PresentFault::WalkUnread)
            {
                continue;
            }
            if self.work.fault(Fault::PresentSkipsDerived)
                && w.world.schema.columns[slot].class == Class::Derived
            {
                continue;
            }
            self.scopes.count(|c| c.visited += 1);
            // A column read only by members, of their own rows: when the members
            // are on under a quarter of the world's pages, and the column has more
            // marked pages than they are on, their rows are tested and the marks
            // are not walked.
            let pages = g.scopes.pages.len();
            let since = self.scopes.since;
            if cross + whole == 0
                && member != Some(slot)
                && !(old_rule || unrelated || self.scopes.seeded(PresentSeed::WalkEveryMark))
                && pages * 4 < w.world.len().div_ceil(512)
                && w.world
                    .store
                    .column_marked_pages(slot, since.0)
                    .nth(pages)
                    .is_some()
            {
                for index in g
                    .scopes
                    .pages
                    .iter()
                    .flat_map(|page| page * 512..page * 512 + 512)
                {
                    if g.scopes.get(index).is_some_and(|s| s.reads.has(slot)) {
                        self.scopes.count(|c| c.visited += 1);
                        if w.world.store.column_row_marked(slot, index, since) {
                            targets.push(index + 10 * u32::from(wrong));
                        }
                    }
                }
                continue;
            }
            let mut marked = w
                .world
                .store
                .column_marked(slot, self.scopes.since.0)
                .peekable();
            if whole > 0 && marked.peek().is_some() {
                self.users(g, Dep::Column(slot), &mut targets);
            }
            for (index, _) in marked {
                self.scopes.count(|c| c.visited += 1);
                let scope = g.scopes.get(index);
                if member == Some(slot)
                    || unrelated
                    || scope.is_some_and(|s| old_rule || s.reads.has(slot))
                {
                    targets.push(index);
                }
                if cross > 0 {
                    self.users(g, Dep::Row(slot, index), &mut targets);
                }
            }
        }
        if g.kinds[3] + g.kinds[4] > 0 {
            self.scopes.count(|c| c.visited += 1);
            let mut marks = w.world.store.marked_entities(self.scopes.since).peekable();
            if marks.peek().is_some() && g.kinds[4] > 0 {
                self.users(g, Dep::Lives, &mut targets);
            }
            if g.kinds[3] > 0 {
                for (index, _) in marks {
                    self.scopes.count(|c| c.visited += 1);
                    self.users(g, Dep::Life(index), &mut targets);
                }
            }
        }
        if g.kinds[5] > 0 {
            for e in self.read.world.breaks.borrow().iter() {
                self.scopes.count(|c| c.visited += 1);
                self.users(g, Dep::Epoch(e.index), &mut targets);
            }
        }
        if g.kinds[2] > 0 {
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            for &(row, key) in &self.scopes.look_changed {
                self.scopes.count(|c| c.visited += 1);
                self.users(g, Dep::Look(row, key), &mut targets);
            }
            for slot in 0..w.world.schema.resources.len() {
                if (g.kinds[9 + slot] > 0 || self.scopes.fault(PresentFault::ScanResourceUsers))
                    && w.world.resources.marked(slot, self.scopes.since)
                {
                    self.users(g, Dep::Resource(slot), &mut targets);
                }
            }
        }
        if g.kinds[6] > 0 && self.scopes.tick != w.world.tick() {
            self.users(g, Dep::Tick, &mut targets);
        }
        if self.scopes.tick != w.world.tick() {
            if let Some(wake) = self.scopes.wake {
                wake(self.scopes, w, Some(group), &mut targets);
            }
        }
        if g.kinds[8] > 0
            && w.epochs.started != self.scopes.reset
            && !self.scopes.fault(PresentFault::MissReset)
        {
            self.users(g, Dep::Reset, &mut targets);
        }
        if g.kinds[7] > 0 && self.scopes.since != w.world.store.revision() {
            self.users(g, Dep::Revision, &mut targets);
        }
        if self.scopes.fault(PresentFault::RebuildMembers) {
            for page in &g.scopes.pages {
                for index in page * 512..page * 512 + 512 {
                    if g.scopes.get(index).is_some() {
                        self.scopes.count(|c| c.membership += 1);
                    }
                }
            }
        }
        self.order(&mut targets);
        self.scopes.count(|c| {
            c.gathered += targets.len() as u64;
            c.copied += targets.len() as u64;
            c.allocated += targets.capacity().saturating_sub(before) as u64;
        });
        targets
    }

    fn users(&self, g: &Group, dep: Dep, targets: &mut Vec<u32>) {
        #[cfg(debug_assertions)]
        let before = g.users.comparisons();
        let count = targets.len();
        if self.scopes.fault(PresentFault::ScanResourceUsers) {
            for (d, key) in g.users.keys() {
                self.scopes.count(|c| c.user_steps += 1);
                if *d == dep {
                    targets.push(*key);
                }
            }
        } else {
            targets.extend(
                g.users
                    .range_from(&(dep, 0))
                    .take_while(|((d, _), _)| *d == dep)
                    .map(|((_, k), _)| *k),
            );
        }
        #[cfg(debug_assertions)]
        self.scopes
            .count(|c| c.user_steps += g.users.comparisons() - before);
        self.scopes
            .count(|c| c.user_steps += (targets.len() - count) as u64);
    }

    pub(super) fn order(&mut self, targets: &mut Vec<u32>) {
        #[cfg(debug_assertions)]
        self.scopes
            .sort
            .set_fault(if self.scopes.fault(PresentFault::AllocateSort) {
                crate::data::SortFault::Allocate
            } else {
                crate::data::SortFault::None
            });
        let force = self.scopes.fault(PresentFault::GatherBySort)
            || self.scopes.fault(PresentFault::AllocateSort);
        if force || !targets.windows(2).all(|w| w[0] <= w[1]) {
            let mut comparisons = 0;
            crate::data::shared_sort_by_with(targets, &mut self.scopes.sort, |a, b| {
                comparisons += 1;
                a.cmp(b)
            });
            self.scopes.count(|c| c.comparisons += comparisons);
        }
        self.scopes.count(|c| c.visited += 2 * targets.len() as u64);
        targets.dedup();
    }
}
