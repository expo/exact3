use super::*;

impl Present<'_> {
    fn finish_scope(&mut self, index: usize) {
        #[cfg(debug_assertions)]
        let bulk = self.scopes.seeded(PresentSeed::BulkRetirement);
        let (group, key) = self.scopes.staging[index].scope;
        let group = group as usize;
        let retain = self.scopes.fault(PresentFault::RetainDeclarations);
        let run = &mut self.scopes.staging[index];
        let g = &mut self.scopes.groups[group];
        let entry = if key == u32::MAX {
            &mut g.world
        } else {
            g.scopes.entry(key)
        };
        let old = entry.as_mut().unwrap();
        if run.reads_changed {
            change_reads(&mut g.columns, &mut g.kinds, &old.reads, false);
            if run.live {
                change_reads(&mut g.columns, &mut g.kinds, &run.reads, true);
            }
            std::mem::swap(&mut old.reads, &mut run.reads);
        }
        if !run.keys.is_empty() || run.used == 0 {
            std::mem::swap(&mut old.rows, &mut run.keys);
        }
        run.published = run.live;
        if !retain {
            let (own, other) = match run.live {
                true => (old.reads.own.len(), old.reads.other.len()),
                false => (0, 0),
            };
            run.reads.clear();
            run.reads.contract(own, other);
            run.keys.clear();
            contract(&mut run.keys, run.used);
        }
        let removed = !run.live;
        if removed {
            *entry = None;
            #[cfg(debug_assertions)]
            if bulk {
                self.scopes.staging.release(index);
            }
        }
        if key != u32::MAX {
            if removed {
                g.scopes.resize(key, false, true);
            }
            self.scopes.count(|c| {
                c.scope_slots = if self.scopes.fault(PresentFault::CheckedCounters) {
                    c.scope_slots + 1
                } else {
                    c.scope_slots.saturating_add(1)
                };
            });
            #[cfg(debug_assertions)]
            self.scopes.seed_scope_work(group, key);
        }
    }

    pub(super) fn judge_publish(&mut self) {
        self.looks.prepare(self.looks.serial() + 1);
        let reuse = !self.scopes.fault(PresentFault::SecondLookup);
        #[cfg(all(test, debug_assertions))]
        let reuse = reuse && !self.looks.rejudge_retained;
        let retain = self.scopes.fault(PresentFault::RetainDeclarations);
        let keep = self.read.world.schema.tracks.first();
        #[cfg(not(debug_assertions))]
        let all_retained = reuse
            && !retain
            && !self.scopes.active.is_empty()
            && self.scopes.active.iter().all(|&i| {
                let run = &self.scopes.staging[i];
                run.live
                    && run.retains_keys()
                    && run.rows[..run.used]
                        .iter()
                        .all(|(_, _, r)| r.same.is_some())
            });
        #[cfg(not(debug_assertions))]
        if all_retained {
            self.judge_publish_retained();
            return;
        }
        let (judging, kept) = self.scopes.staging.ordered(
            &self.scopes.active,
            |run| run.used,
            |run, r| {
                #[cfg(all(test, debug_assertions))]
                self.scopes
                    .ordering_reads
                    .set(self.scopes.ordering_reads.get() + 1);
                &run.rows[r].0
            },
            |run, r| reuse && run.retains_keys() && run.rows[r].2.same.is_some(),
            retain,
        );
        let (retained_rows, sorted) = judging.split_at(kept);
        let late = self.scopes.fault(PresentFault::CloneDuringPublish);
        for &(i, r) in retained_rows {
            let run = &mut self.scopes.staging[i];
            self.looks.prepare_retained(
                &mut run.rows[r].2,
                late,
                (!sorted.is_empty()).then_some(run.scope),
            );
        }
        let matched = self.looks.dense_arrival(sorted.len())
            && self.prejudges()
            && !self.scopes.fault(PresentFault::AllowDuplicate)
            && !self.scopes.fault(PresentFault::StaleLookSlot)
            && self
                .looks
                .match_arrivals(sorted.iter().filter_map(|&(i, r)| {
                    let (key, _, resolved) = &self.scopes.staging[i].rows[r];
                    resolved.same.is_none().then_some(key)
                }));
        let mut cursor = 0;
        let mut previous: Option<(usize, usize)> = None;
        for &(i, r) in sorted {
            self.scopes.count(|c| c.judgments += 1);
            let run = &self.scopes.staging[i];
            let retained = reuse && run.retains_keys();
            let (key, value, resolved) = &run.rows[r];
            let arrival = (matched && resolved.same.is_none()).then(|| {
                let found = self.looks.arrival(cursor);
                cursor += 1;
                found
            });
            let slot = match (resolved.same, arrival) {
                (Some(_), _) => Some(resolved.slot),
                (_, Some(found)) => found.exists.then_some(found.slot),
                _ => self.looks.resolve(
                    key,
                    resolved,
                    self.scopes.fault(PresentFault::StaleLookSlot),
                    self.scopes.fault(PresentFault::SearchRetainedSlot),
                ),
            };
            if self.scopes.fault(PresentFault::SecondLookup) {
                std::hint::black_box(self.looks.locate(key));
            }
            let (owner, changed) = match (slot, resolved.same) {
                (Some(slot), Some(same)) => (self.looks.judge(slot, None).0, !same),
                (slot, _) => {
                    slot.map_or((None, true), |slot| self.looks.judge(slot, Some(&**value)))
                }
            };
            let instance = matches!(key.0, Owner::Instance { .. });
            let owner = if instance && owner.is_none() {
                arrival.map_or_else(|| self.looks.instance_scope(&key.0), |found| found.owner)
            } else {
                owner
            };
            if !retained && !self.scopes.fault(PresentFault::AllowDuplicate) {
                if let Some(other) = slot
                    .and_then(|slot| self.looks.claimed(slot))
                    .filter(|other| *other != run.scope)
                {
                    self.conflict(other, run.scope, key);
                }
                if let Some(other) = owner.filter(|other| *other != run.scope) {
                    let old = &self.scopes.groups[other.0 as usize];
                    let retains = old.scope(other.1).is_some_and(|s| {
                        s.epoch != self.scopes.epoch
                            || reuse && self.scopes.staging[s.stage].retains_keys()
                            || self.scopes.fault(PresentFault::ScanHandoff)
                                && self.scopes.staging[s.stage].rows
                                    [..self.scopes.staging[s.stage].used]
                                    .iter()
                                    .any(|(row, _, _)| {
                                        self.scopes.count(|c| c.judgments += 1);
                                        if instance {
                                            row.0 == key.0
                                        } else {
                                            row == key
                                        }
                                    })
                    });
                    if retains || self.scopes.fault(PresentFault::JudgeEarly) {
                        self.conflict(other, run.scope, key);
                    }
                }
                if let Some((pi, pr)) = previous {
                    let prior = &self.scopes.staging[pi];
                    let previous_key = &prior.rows[pr].0;
                    self.scopes.count(|c| c.judgments += 1);
                    let equal = |same| {
                        self.scopes.count(|c| c.judgments += 1);
                        same
                    };
                    if prior.scope != run.scope
                        && (equal(previous_key == key)
                            || (instance && equal(previous_key.0 == key.0)))
                    {
                        self.conflict(prior.scope, run.scope, key);
                    }
                }
            }
            #[cfg(debug_assertions)]
            let serial_birth = self.scopes.fault(PresentFault::PublicationSerialBirth);
            let run = &mut self.scopes.staging[i];
            run.rows[r].2 = self.looks.prepare_row(
                &run.rows[r].0,
                &*run.rows[r].1,
                (slot, changed, arrival.map(|found| found.slot)),
                Some(run.scope),
                late,
            );
            #[cfg(debug_assertions)]
            if serial_birth {
                self.looks.seed_publication_birth(&mut run.rows[r].2);
            }
            previous = Some((i, r));
        }
        let mut departures = 0;
        let retain = self.scopes.fault(PresentFault::RetainDeclarations);
        let assume_same = self.scopes.seeded(PresentSeed::AssumeSameKeys);
        for &i in &self.scopes.active {
            let run = &mut self.scopes.staging[i];
            let mut delta = Delta::default();
            departures += usize::from(!run.live);
            for r in 0..run.used {
                let (key, _, resolved) = &run.rows[r];
                self.looks.record_declaration(
                    key,
                    resolved,
                    &mut delta,
                    self.work.fault(Fault::LogKeptLooks),
                );
            }
            self.report.added += delta.added;
            self.report.changed += delta.changed;
            self.report.kept += delta.kept;
            let g = &mut self.scopes.groups[run.scope.0 as usize];
            let old = if run.scope.1 == u32::MAX {
                g.world.as_ref()
            } else {
                g.scopes.get(run.scope.1)
            }
            .unwrap();
            let same = run.same && run.used == run.declared || assume_same;
            if !same
                && !old
                    .rows
                    .iter()
                    .eq(run.rows[..run.used].iter().map(|(key, _, _)| key))
            {
                run.keys
                    .extend(run.rows[..run.used].iter().map(|(key, _, _)| key.clone()));
                for key in &old.rows {
                    self.looks.remove(key, Some(run.scope), &mut delta);
                }
            }
            run.reads_changed = old.reads != run.reads || !run.live;
            if run.reads_changed {
                let mut before = old.reads.other.as_slice();
                let mut after = if run.live {
                    run.reads.other.as_slice()
                } else {
                    &[]
                };
                let delta = true;
                #[cfg(all(test, debug_assertions))]
                let delta = delta && !self.scopes.repeat_reads;
                if delta {
                    let prefix = before.iter().zip(after).take_while(|(a, b)| a == b).count();
                    before = &before[prefix..];
                    after = &after[prefix..];
                    let suffix = before
                        .iter()
                        .rev()
                        .zip(after.iter().rev())
                        .take_while(|(a, b)| a == b)
                        .count();
                    before = &before[..before.len() - suffix];
                    after = &after[..after.len() - suffix];
                }
                for dep in before {
                    if !delta || !after.contains(dep) {
                        g.users.remove(self.scopes.epoch, &(*dep, run.scope.1));
                    }
                }
                for dep in after {
                    if !delta || !before.contains(dep) {
                        g.users
                            .stage_insert(self.scopes.epoch, (*dep, run.scope.1), ());
                    }
                }
            }
            self.report.removed += delta.removed;
            if !retain {
                if run.key_peak > 4 * run.key_used.max(1) {
                    run.writer = Writer::default();
                    run.key_peak = 0;
                }
                contract(&mut run.keys, run.used);
                let (own, other) = (run.reads.own.len(), run.reads.other.len());
                run.reads.contract(own, other);
            }
        }
        // A tracked list's keeper reads the deadlines before anything publishes.
        let registration = &self.read.world.schema.registration;
        #[cfg(debug_assertions)]
        let keep = keep.filter(|_| !self.work.fault(Fault::LookSkipsUntil));
        #[cfg(debug_assertions)]
        let late = registration.deadline_fault == Some(crate::DeadlineFault::ReadAfterPublication);
        #[cfg(not(debug_assertions))]
        let late = false;
        if let Some(keep) = keep.filter(|_| !late) {
            (keep.stage)(self.scopes, self.looks, &judging, registration);
        }
        let retain = self.scopes.fault(PresentFault::RetainStorage);
        let mut arrival_sort = Default::default();
        for g in &mut self.scopes.groups {
            g.scopes
                .reserve_removals(departures.min(g.scopes.pages.len()));
            g.users
                .finish_inserts(self.scopes.epoch, Some(&mut arrival_sort));
            g.users.contract(self.scopes.epoch, retain);
        }
        self.scopes.staging.reserve_releases(departures);
        self.looks.reserve_publish();
        if !self.scopes.groups.is_empty()
            || !self
                .read
                .recorder
                .unwrap()
                .outside
                .borrow()
                .other
                .is_empty()
        {
            self.read.world.store.close_marks();
            self.scopes
                .count(|c| c.watermarks += self.read.world.store.columns().len() as u64 + 1);
        }
        self.looks.begin(
            self.proof_breaks
                .take()
                .unwrap_or_else(|| self.read.world.breaks.take()),
        );
        for &(i, r) in &judging {
            let run = &mut self.scopes.staging[i];
            let (_, value, resolved) = &mut run.rows[r];
            #[cfg(not(debug_assertions))]
            if resolved.same == Some(true) {
                continue;
            }
            self.looks.publish(value, resolved, Some(run.scope));
        }
        self.looks.publish_tail();
        #[cfg(debug_assertions)]
        self.work
            .add(Count::LookRowsPublished, self.looks.publication_writes);
        if let Some(keep) = keep {
            if late {
                (keep.stage)(self.scopes, self.looks, &judging, registration);
            }
            (keep.publish)(self.scopes, self.looks);
        }
        self.scopes.staging.recycle_order(judging);
        for at in 0..self.scopes.active.len() {
            self.finish_scope(self.scopes.active[at]);
        }
        // Each group's users commit, and every spare index replays the batch it
        // missed now, not at its next edit.
        self.settle();
    }

    fn conflict(&self, a: (u32, u32), b: (u32, u32), row: &RowKey) -> ! {
        panic!(
            "scopes {:?} and {:?} declare owner {:?}, look {}; declare it in one scope",
            self.scopes.groups[a.0 as usize].at,
            self.scopes.groups[b.0 as usize].at,
            row.0,
            self.read
                .world
                .schema
                .name(row.1)
                .unwrap_or("unregistered look")
        );
    }

    /// Commits each group's users and settles every spare index ([`PreparedMap::settle`]).
    pub(super) fn settle(&mut self) {
        let settle = !self.scopes.fault(PresentFault::SpareAtNextEdit);
        let mut replayed = self.looks.settle(settle);
        for g in &mut self.scopes.groups {
            g.users.commit(self.scopes.epoch);
            if settle {
                g.users.settle();
            }
            replayed += g.users.take_replayed();
        }
        self.scopes.count(|c| c.replayed += replayed);
    }
}
