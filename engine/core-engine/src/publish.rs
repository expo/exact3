//! Revision publication (`walk_native`, `delta`) and receipt acknowledgement (`settle`).

use super::*;

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Enable or disable opt-in virtualized list row replacement pairs (`LLP 1251.000`).
    #[cfg(not(target_os = "android"))]
    pub fn set_row_pairs(&mut self, config: Option<RowPairConfig>) {
        if const { SELECT & exact_core_plan::WINDOWS != 0 } {
            self.view.row_pairs = config;
        }
    }

    #[cfg(not(target_os = "android"))]
    pub(super) fn virtualized_list_node_ids_with(
        &self,
        numbers: &exact_core::scene_names::NodeNumbers,
    ) -> Vec<u32> {
        if const { SELECT & exact_core_plan::WINDOWS == 0 } {
            return Vec::new();
        }
        let Some(session) = self.session.as_ref() else {
            return Vec::new();
        };
        session
            .virtualized_list_slots()
            .into_iter()
            .filter_map(|slot| numbers.held(slot))
            .collect()
    }

    #[cfg(not(target_os = "android"))]
    fn attach_row_pairs(
        &self,
        held: &exact_scene::Tables,
        held_rows: Option<&exact_core::scene_names::PublishedRows>,
        held_numbers: &exact_core::scene_names::NodeNumbers,
        list_parents: &[u32],
        rev: &mut Revision,
    ) {
        if const { SELECT & exact_core_plan::WINDOWS == 0 } {
            return;
        }
        let Some(config) = self.view.row_pairs else {
            return;
        };
        if rev.header.whole != 0 || rev.removals.is_empty() || list_parents.is_empty() {
            return;
        }
        rev.replaces = (config.collect)(held, held_rows, held_numbers, list_parents, rev);
    }

    pub(super) fn settle(&mut self, shown: Acknowledgement, present: bool) -> Verdict {
        if shown.session != self.view.scene.session() {
            return Verdict::WrongSession;
        }
        if shown.generation != self.view.generation {
            return Verdict::StaleGeneration;
        }
        let Some(session) = &mut self.session else {
            return Verdict::OutOfOrder;
        };
        let result = session.settle_receipt(&mut self.view.status, shown.revision, present);
        if result.is_err() {
            return Verdict::OutOfOrder;
        }
        if !present {
            self.view.scene.refused();
            #[cfg(exact_native)]
            if self.view.sites.submit {
                self.receiver.refused.push(shown.revision);
            }
            #[cfg(all(exact_native, not(exact_core_no_std)))]
            self.clear_dialog_flight(shown);
        } else if self.view.scene.acknowledge(&shown).is_err() {
            return Verdict::OutOfOrder;
        }
        // The revision builder retires the revision in flight.
        #[cfg(not(exact_native))]
        if let Some(session) = &self.session {
            session
                .core()
                .table_work()
                .count(|c| c.acknowledgement_visits += 1);
        }
        // A whole-table producer releases the tables it held as acknowledged.
        #[cfg(exact_native)]
        {
            let released = core::mem::replace(&mut self.view.held.0, self.view.held.1);
            if let Some(session) = &self.session {
                session
                    .core()
                    .table_work()
                    .count(|c| c.acknowledgement_visits += released);
            }
        }
        Verdict::Accepted
    }

    /// A revision built from the pending delta's rows (in place or structurally, updating
    /// the kept native chrome and dialogs beside the projection), or from a whole projection
    /// where only a walk can publish it, then compared against the producer's tables.
    #[cfg(exact_native)]
    pub(super) fn walk_native(&mut self, allowed: bool) -> Result<Option<Revision>, String> {
        let allowed = self.view.delta_allowed(
            allowed,
            #[cfg(test)]
            self.tests.seed,
        );
        let session = self.session.as_ref().expect("a booted session");
        // Number a staged copy: a refused publication leaves the host numbers.
        let mut numbers = self.view.numbers.clone();
        let core = &session.style_reader();
        let based = allowed && self.view.last.is_some();
        let (change, structural, stacking) =
            self.view.pending_projection::<EDITS>(core, &numbers, based);
        // Fast direct structural delta path for `exact_native` (`LLP 1250.003` D1):
        // when no native navigation bar/dialog overlays or live IME composition text modify
        // side tables, publish `built.native_change()` directly against the acknowledged base
        // and install in place — avoiding BOTH `last.clone()` AND `projection.tables.clone()`
        // AND O(N_scene) `Producer::make` `placed()` BTreeMap rebuilds!
        let direct_native_fast = based
            && structural
            && self.view.scene.based()
            && !self.view.sites.navigation
            && !self.view.sites.dialogs
            && !self.receiver.has_composing()
            && self.view.last.as_ref().is_some_and(|l| l.nav.is_none());
        if direct_native_fast {
            if let (Some(change), Some(last), Some(fresh_stacking)) =
                (change, self.view.last.as_ref(), stacking)
            {
                let removed_slots = change.removed.clone();
                if let Some(mut built) = self.view.sites.structure(
                    core,
                    &numbers,
                    last,
                    change,
                    &self.view.entries.rows,
                )? {
                    let (items, rows, removals, mut replaces) = built.native_change();
                    #[cfg(not(target_os = "android"))]
                    if self.view.row_pairs.is_none() {
                        replaces.clear();
                    }
                    let roots = last.tables.roots.clone();
                    // Clone the delta items/rows before dropping the borrow of `built` so
                    // `built.install` can mutate `self.view.last` in place with zero full-scene clone.
                    let owned_items: Vec<exact_scene::Item> = items.into_iter().cloned().collect();
                    let next_tables = {
                        let last_mut = self.view.last.as_mut().expect("the last projection");
                        built.install(core, &mut numbers, last_mut, &self.view.entries.pushed)?;
                        self.view.sites.update_stacking_inputs(
                            last_mut,
                            &removed_slots,
                            fresh_stacking,
                        );
                        last_mut.tables.clone()
                    };
                    let item_refs: Vec<&exact_scene::Item> = owned_items.iter().collect();
                    #[cfg(not(exact_core_no_std))]
                    self.resolve_dialog_commands(&numbers);
                    let next = self.view.scene.publish_delta(
                        &roots,
                        &item_refs,
                        &rows,
                        removals,
                        replaces,
                        next_tables,
                    )?;
                    #[cfg(not(exact_core_no_std))]
                    let next = match next {
                        Some(rev) => Some(rev),
                        None if self.has_resolved_dialog_commands() => {
                            self.view.scene.effect_revision().ok()
                        }
                        None => None,
                    };
                    #[cfg(not(exact_core_no_std))]
                    self.bind_dialog_revision(next.as_ref());
                    self.view.numbers = numbers;
                    let revision = next.as_ref().map(|r| r.header.revision);
                    let session = self.session.as_mut().expect("a booted session");
                    session
                        .taken(&mut self.view.status, revision)
                        .map_err(|e| format!("freeze published core epoch: {e:?}"))?;
                    if ROUTES {
                        self.view.covered.forget();
                    }
                    return Ok(next);
                }
            }
            // Fall through to full re-classification if `structure()` returned `None`.
            return self.walk_native(false);
        }
        let mut structural_replaces = Vec::new();
        let projection = match (change, &self.view.last, stacking) {
            (Some(change), Some(last), Some(fresh_stacking)) if structural => {
                let removed_slots = change.removed.clone();
                match self.view.sites.structure(
                    core,
                    &numbers,
                    last,
                    change,
                    &self.view.entries.rows,
                )? {
                    Some(mut built) => {
                        structural_replaces = core::mem::take(&mut built.replaces);
                        let mut next = last.clone();
                        core.table_work()
                            .count(|c| c.bytes_copied += publication::extent(&last.tables).1);
                        built.install(core, &mut numbers, &mut next, &self.view.entries.pushed)?;
                        if self.view.sites.navigation {
                            #[cfg(exact_canvas_images)]
                            let emit_covered = !self.view.sites.portable_symbols;
                            #[cfg(not(exact_canvas_images))]
                            let emit_covered = true;
                            crate::tab_bar::publish_tab_bars(
                                &self.plan,
                                &core.reader(),
                                &numbers,
                                &mut next.tables,
                                emit_covered,
                            );
                        }
                        self.view.sites.update_stacking_inputs(
                            &mut next,
                            &removed_slots,
                            fresh_stacking,
                        );
                        next
                    }
                    None => {
                        self.view
                            .sites
                            .project::<EDITS>(core, &self.view.entries, &mut numbers)?
                    }
                }
            }
            (Some(change), Some(last), _)
                if !structural && self.view.sites.keeps_stacking(core, last, &change.updated) =>
            {
                let frame = |row: &_| core.host_frame(row);
                self.view.sites.update(
                    core,
                    &mut numbers,
                    last,
                    change.updated,
                    frame,
                    &self.view.entries,
                )?
            }
            _ => self
                .view
                .sites
                .project::<EDITS>(core, &self.view.entries, &mut numbers)?,
        };
        if SELECT & exact_core_plan::NATIVE_BAR != 0 && self.view.sites.navigation {
            let reader = session.reader();
            let next_covered: alloc::collections::BTreeSet<exact_core::SlotId> = projection
                .tables
                .sides
                .covered
                .keys()
                .filter_map(|&node| numbers.resolve(&reader, node as u32))
                .collect();
            if next_covered != self.view.covered_headers {
                let leaving: Vec<exact_core::SlotId> = self
                    .view
                    .covered_headers
                    .difference(&next_covered)
                    .copied()
                    .collect();
                let entering: Vec<exact_core::SlotId> = next_covered
                    .difference(&self.view.covered_headers)
                    .copied()
                    .collect();
                self.view.covered_headers = next_covered;
                if let Some(session) = &mut self.session {
                    let _ = session.set_covered_headers(&leaving, &entering);
                }
                return self.walk_native(allowed);
            }
        }
        let tables = projection.tables.clone();
        let (entries, bytes) = publication::extent(&tables);
        core.table_work().count(|c| {
            c.bytes_copied += 2 * bytes;
            c.entries_compared += entries + self.view.held.0;
        });
        self.view.held.1 = entries;
        let (tables, retired) = {
            let mut tables = tables;
            #[cfg(all(test, debug_assertions))]
            if self.tests.seed == Seed::RevisitComposition {
                self.receiver.hold_text(&mut tables, &numbers, session);
            }
            let retired = self.receiver.hold_text(&mut tables, &numbers, session);
            (tables, retired)
        };
        #[cfg(not(exact_core_no_std))]
        self.resolve_dialog_commands(&numbers);
        #[allow(unused_mut)]
        let mut next = self.view.scene.walked(tables)?;
        if let Some(rev) = next.as_mut() {
            #[cfg(not(target_os = "android"))]
            let emit_pairs = self.view.row_pairs.is_some();
            #[cfg(target_os = "android")]
            let emit_pairs = true;
            if emit_pairs && rev.header.whole == 0 && !structural_replaces.is_empty() {
                rev.replaces = structural_replaces;
            }
        }
        #[cfg(not(target_os = "android"))]
        if const { SELECT & exact_core_plan::WINDOWS != 0 } {
            if self.view.row_pairs.is_some() {
                if let Some(rev) = next.as_mut() {
                    if rev.header.whole == 0 && rev.replaces.is_empty() && !rev.removals.is_empty()
                    {
                        if let Some(held) = self.view.scene.acknowledged_tables() {
                            let list_parents = self.virtualized_list_node_ids_with(&numbers);
                            self.attach_row_pairs(
                                held,
                                None,
                                &self.view.numbers,
                                &list_parents,
                                rev,
                            );
                        }
                    }
                }
            }
        }
        #[cfg(not(exact_core_no_std))]
        let next = match next {
            Some(rev) => Some(rev),
            None if self.has_resolved_dialog_commands() => self.view.scene.effect_revision().ok(),
            None => None,
        };
        #[cfg(not(exact_core_no_std))]
        self.bind_dialog_revision(next.as_ref());
        self.view.numbers = numbers;
        self.view.last = Some(projection);
        let revision = next.as_ref().map(|r| r.header.revision);
        let session = self.session.as_mut().expect("a booted session");
        session
            .taken(&mut self.view.status, revision)
            .map_err(|e| format!("freeze published core epoch: {e:?}"))?;
        if ROUTES {
            self.view.covered.forget();
        }
        self.receiver.retire(retired);
        Ok(next)
    }

    /// A revision built from the pending delta's rows: from the rows it updates when it only
    /// updates rows in place, from its records and child lists when it creates, removes or
    /// moves nodes or the route changes, and from a diff of the whole projection where only
    /// a walk can publish it.
    #[cfg(not(exact_native))]
    pub(super) fn delta(&mut self, allowed: bool) -> Result<Option<Revision>, String> {
        let allowed = self.view.delta_allowed(
            allowed,
            #[cfg(test)]
            self.tests.seed,
        );
        let session = self.session.as_ref().expect("a booted session");
        let core = &session.style_reader();
        let based = allowed && self.view.scene.based() && self.view.last.is_some();
        let (change, structural, stacking) =
            self.view
                .pending_projection::<EDITS>(core, &self.view.numbers, based);
        let (change, last) = match (change, &self.view.last, stacking) {
            (Some(change), Some(last), Some(fresh_stacking)) if structural => {
                let removed_slots = change.removed.clone();
                let rows = &self.view.entries.rows;
                let built =
                    (self.view.sites).structure(core, &self.view.numbers, last, change, rows)?;
                (
                    None,
                    built.map(|b| (b, last, removed_slots, fresh_stacking)),
                )
            }
            (change, _, _) => (change, None),
        };
        if let Some((mut built, last, removed_slots, fresh_stacking)) = last {
            #[allow(unused_mut)]
            let mut change = built.change();
            #[cfg(not(target_os = "android"))]
            if self.view.row_pairs.is_none() {
                change.replaces.clear();
            }
            #[cfg(test)]
            if self.tests.seed == Seed::Unordered {
                change.items.reverse();
            }
            #[allow(unused_mut)]
            let mut next = self.view.scene.change(&last.tables.roots, change)?;
            #[cfg(not(target_os = "android"))]
            if const { SELECT & exact_core_plan::WINDOWS != 0 } {
                if self.view.row_pairs.is_some() {
                    if let Some(rev) = next.as_mut() {
                        if rev.header.whole == 0 && !rev.removals.is_empty() {
                            let list_parents =
                                self.virtualized_list_node_ids_with(&self.view.numbers);
                            self.attach_row_pairs(
                                &last.tables,
                                Some(&last.rows),
                                &self.view.numbers,
                                &list_parents,
                                rev,
                            );
                        }
                    }
                }
            }
            #[cfg(test)]
            let held = (self.tests.check.is_some())
                .then(|| (last.tables.clone(), self.view.numbers.clone()));
            let last = self.view.last.as_mut().expect("the last projection");
            built.install(core, &mut self.view.numbers, last)?;
            self.view
                .sites
                .update_stacking_inputs(last, &removed_slots, fresh_stacking);
            #[cfg(test)]
            if let Some((held, before)) = held {
                let updated = self.view.last.as_ref().unwrap().tables.clone();
                self.compare_publication(&held, before, next.as_ref(), &updated);
            }
            return Ok(next);
        }
        let updates = change.filter(|_| !structural).map(|c| c.updated);
        if let (Some(updates), Some(last)) = (updates, &self.view.last) {
            #[cfg(test)]
            let before = self.view.numbers.clone();
            let frame = |row: &_| core.host_frame(row);
            let staged = self.view.sites.update_in_place(
                core,
                &mut self.view.numbers,
                last,
                updates,
                frame,
                EDITS,
            )?;
            if let Some(mut staged) = staged {
                #[cfg(test)]
                match self.tests.seed {
                    Seed::Unordered => staged.removals.reverse(),
                    Seed::DropRow => staged.drop_last_row(),
                    _ => {}
                }
                let change = publisher::Change {
                    items: staged.items.iter().map(|(_, item)| item).collect(),
                    rows: core::mem::take(&mut staged.rows),
                    removals: core::mem::take(&mut staged.removals),
                    replaces: Vec::new(),
                };
                let next = self.view.scene.change(&last.tables.roots, change)?;
                #[cfg(test)]
                let held =
                    (self.tests.check.is_some()).then(|| (last.tables.clone(), before.clone()));
                let last = self.view.last.as_mut().expect("the last projection");
                staged.install(last);
                #[cfg(test)]
                if let Some((held, before)) = held {
                    let updated = self.view.last.as_ref().unwrap().tables.clone();
                    self.compare_publication(&held, before, next.as_ref(), &updated);
                }
                return Ok(next);
            }
        }
        // Number a staged copy: a refused publication leaves the host numbers.
        let mut numbers = self.view.numbers.clone();
        let projection =
            self.view
                .sites
                .project::<EDITS>(core, &self.view.entries, &mut numbers)?;
        let (entries, _) = publication::extent(&projection.tables);
        let held = self.view.last.as_ref().map(|l| &l.tables);
        core.table_work().count(|c| {
            c.entries_compared += entries + held.map_or(0, |t| publication::extent(t).0);
            c.whole_projections += u64::from(self.view.scene.based() && held.is_some());
        });
        #[allow(unused_mut)]
        let mut next = self.view.scene.make(held, &projection.tables)?;
        #[cfg(not(target_os = "android"))]
        if const { SELECT & exact_core_plan::WINDOWS != 0 } {
            if self.view.row_pairs.is_some() {
                if let (Some(rev), Some(last_proj)) = (next.as_mut(), self.view.last.as_ref()) {
                    if rev.header.whole == 0 && !rev.removals.is_empty() {
                        let list_parents = self.virtualized_list_node_ids_with(&numbers);
                        self.attach_row_pairs(
                            &last_proj.tables,
                            Some(&last_proj.rows),
                            &self.view.numbers,
                            &list_parents,
                            rev,
                        );
                    }
                }
            }
        }
        self.view.numbers = numbers;
        self.view.last = Some(projection);
        Ok(next)
    }
}
