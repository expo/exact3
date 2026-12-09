//! Synchronization, advance, view retirement, and device rebuild on [`Renderer`].

use super::*;

/// A view's seat while its read runs. It is put back when the read returns; when
/// the read unwinds, it is put back as it was found, and its next read starts over.
struct Seated<'r> {
    renderer: &'r mut Renderer,
    id: ViewId,
    seat: Seat,
    presentation: Option<Lifetime>,
    had_seat: bool,
    read: bool,
}

impl Drop for Seated<'_> {
    fn drop(&mut self) {
        let mut seat = std::mem::take(&mut self.seat);
        // Only a build whose panics unwind reaches here with the read unfinished.
        if cfg!(panic = "unwind") && !self.read {
            seat.presentation = self.presentation.take();
            if !(self.had_seat
                || !seat.known.is_empty()
                || !seat.schedule.is_empty()
                || seat.serial.is_some())
            {
                return;
            }
            // The seat keeps what it was given, and its next read starts
            // over: the view shown next may hold another store.
            seat.serial = None;
        }
        self.renderer.seats.set(ViewKey(self.id), seat);
    }
}

impl Renderer {
    /// Whether the simulation is another, or its look store started over (a
    /// restore, a load), since the renderer last read it.
    #[inline(always)]
    fn starts_over(&self, sim: &Sim) -> bool {
        self.lifetime.as_ref() != Some(sim.lifetime()) || sim.looks().starts_over(self.serial)
    }

    /// After each present, and after each run of a view: reads what changed since
    /// the last sync (poses by marks, looks by their stores' changes, breaks) and
    /// marks the uploads, which the next frame carries. Its work is in proportion
    /// to what changed. A sync with nothing presented and no view run since the
    /// last does nothing.
    ///
    /// A new tick turns the upload buffers; a same-tick present replaces only
    /// the current buffer. Breaks write both. Logical poses remain independent
    /// of that rotation, so comparisons and producer reads see the latest value.
    /// Changed owners are routed to their record subscriptions and retained per
    /// producer and scope until consumed. Each supplied view has run `Sim::view`.
    ///
    /// # Panics
    /// When the simulation presented twice since the last sync, so the pose
    /// before would be an older tick's; nothing is read then.
    pub fn sync(&mut self, sim: &Sim, views: &[&View]) {
        self.read(sim, &mut views.iter().copied(), None);
    }

    pub(super) fn read(
        &mut self,
        sim: &Sim,
        views: &mut dyn Iterator<Item = &View>,
        mut affected: Option<&mut Vec<ViewId>>,
    ) {
        let over = self.starts_over(sim);
        let looks = sim.looks();
        let same = self.lifetime.as_ref() == Some(sim.lifetime());
        // An emptied store is read from its start; any other second present was missed.
        let restored = looks.starts_over(looks.serial().saturating_sub(2));
        if same && looks.serial() > self.serial + 1 && !restored {
            crate::refusal::missed_present(looks.serial() - self.serial);
        }
        let before = self.counters;
        self.moved_entities.clear();
        if self.fault(RenderFault::SharedPoseList) {
            for slot in &mut self.slots {
                slot.moved.clear();
                slot.store.clear_pending();
            }
        }
        #[cfg(debug_assertions)]
        let replay = self.fault(RenderFault::ArrivalReadsWorld)
            && self.waiting.as_ref().is_some_and(|w| w.ready());
        #[cfg(not(debug_assertions))]
        let replay = false;
        if !same || looks.serial() != self.serial || replay {
            self.read_world(sim, same, affected.as_deref_mut());
        }
        let world = self.counters;
        for view in views {
            self.read_view(sim, view, over, affected.as_deref_mut());
        }
        let views = self.counters;
        #[cfg(debug_assertions)]
        {
            self.arrival_work[0] += 1;
            if self.fault(RenderFault::ArrivalIdleScan) {
                for slot in &self.slots {
                    std::hint::black_box(slot.registered.owner);
                    self.arrival_work[1] += 1;
                }
            }
        }
        if let Some(waiting) = self.waiting.take() {
            waiting.sync(self);
        }
        self.counters.bytes_uploaded += self.poses.finish(
            self.fault(RenderFault::StalePose),
            self.fault(RenderFault::PoseRunSlotBySlot),
        );
        if let Some(hooks) = self.culling {
            (hooks.sync)(self);
        }
        self.last_sync = self.counters.bytes_uploaded - before.bytes_uploaded;
        // A record removed marks no byte of its own and still changes the picture.
        if world != before || self.counters != views {
            self.epoch += 1;
        }
    }

    fn observed(&self, slot: u32) -> Pose {
        if self.fault(RenderFault::PhysicalPoseComparison) {
            self.poses.pair(slot).1
        } else {
            self.state.get(slot)
        }
    }

    pub(super) fn write_pose(&mut self, slot: u32, pose: Pose, breaks: bool) {
        if self.state.used(slot) {
            self.state.set(slot, pose);
            if cfg!(debug_assertions) {
                self.counters.logical_pose_writes += 1;
            }
        }
        self.counters.bytes_uploaded += self.poses.write(slot, &pose, breaks);
    }

    pub(super) fn moved(&mut self, slot: u32, pose: &Pose, equal: bool) {
        if self.fault(RenderFault::ProbeEveryMover) {
            self.moved_entities.push(slot);
        }
        (self.notify_pose)(
            &self.state,
            (slot, equal),
            pose,
            &mut self.slots,
            &mut self.counters,
            self.faults,
        );
    }

    pub(super) fn write_entity_pose(
        &mut self,
        index: u32,
        pose: Pose,
        breaks: bool,
        check_moved: bool,
    ) {
        if check_moved {
            let equal = self.observed(index) == pose;
            if breaks || !equal {
                self.moved(index, &pose, equal);
            }
        }
        self.write_pose(index, pose, breaks);
        self.counters.poses_written += 1;
    }

    // The marked-page loop keeps break-only reads out of its instruction path.
    #[inline(never)]
    pub(super) fn settle_breaks(
        &mut self,
        pages: &exact_game_core::Pages<'_, WorldPose>,
        pending: &mut &[u32],
        marked: Option<(usize, &[u64; 8])>,
        wants_poses: bool,
    ) {
        while let Some((&index, rest)) = pending.split_first() {
            if let Some((number, words)) = marked {
                let per = pages.rows();
                let start = number * per;
                if index as usize >= start + per {
                    break;
                }
                let row = (index as usize).wrapping_sub(start);
                if row < per && words[row / 64] >> (row % 64) & 1 != 0 {
                    *pending = rest;
                    continue;
                }
            }
            if cfg!(debug_assertions) {
                self.counters.pose_rows_visited += 1;
            }
            if let Some(pose) = pages.get(index) {
                self.write_entity_pose(index, pose.0, true, wants_poses);
            }
            *pending = rest;
        }
    }

    /// Reads one view's changed overlay, size and camera.
    fn read_view(
        &mut self,
        sim: &Sim,
        view: &View,
        over: bool,
        affected: Option<&mut Vec<ViewId>>,
    ) {
        let id = self.id(view);
        let existing = self.seats.remove(ViewKey(id));
        let had_seat = existing.is_some();
        let seat = existing.unwrap_or_default();
        // A read that unwinds leaves the seat it found, not a half-read one.
        let seated = &mut Seated {
            presentation: seat.presentation.clone(),
            renderer: self,
            id,
            seat,
            had_seat,
            read: false,
        };
        seated
            .renderer
            .read_seat(sim, view, over, id, (&mut seated.seat, affected));
        seated.read = true;
    }

    /// Reads a view into its seat, taken out of the renderer while it is read.
    pub(super) fn reorder_scope(&mut self, scope: Scope) {
        let to_end = self.fault(RenderFault::OrderToItsEnd);
        let state = &self.state;
        for slot in &mut self.slots {
            let (bytes, writes) = (slot.store.edits.reorder)(slot, scope, state, to_end);
            self.counters.bytes_uploaded += bytes;
            self.counters.records_written += writes;
            #[cfg(debug_assertions)]
            {
                self.counters.order_entries_written += bytes / 4;
            }
        }
    }

    /// Has each row's producer turn it into records, then places the instances.
    pub(super) fn draw_looks<'a>(
        &mut self,
        scope: Scope,
        looks: &'a Looks,
        rows: Rows<'a>,
        breaks: bool,
        state: (bool, bool, crate::producer::RestartRead<'a>),
        source: (
            Tick,
            Option<Tick>,
            Option<&exact_game_core::Read>,
            Option<&mut Vec<ViewId>>,
        ),
    ) {
        let (tick, previous_tick, world, mut affected) = source;
        let (gone, starts_over, restart) = state;
        let Rows { mut by, mut placed } = rows;
        by.resize_with(self.slots.len(), Vec::new);
        for owner in &placed {
            if let Some(slot) = self.poses.slot(&(scope, owner.clone())) {
                let now = looks
                    .row::<Place>(owner)
                    .filter(|_| !gone)
                    .map_or(Pose::IDENTITY, |(place, _)| place.0);
                if self.observed(slot) != now {
                    self.moved(slot, &now, false);
                }
            }
        }
        let faults = [
            RenderFault::Unsorted,
            RenderFault::OrderToItsEnd,
            RenderFault::OwnPosesSnap,
            RenderFault::UncheckedAllocation,
        ];
        let faults = faults.map(|fault| self.fault(fault));
        let tie_by_slot = self.fault(RenderFault::TieBySlot);
        let scan = self.fault(RenderFault::PoseScan);
        #[cfg(debug_assertions)]
        let physical = self.fault(RenderFault::PhysicalPoseComparison);
        #[cfg(debug_assertions)]
        let probe_all = self.fault(RenderFault::ProbeEveryMover);
        let search = self.fault(RenderFault::SearchChangedLook);
        let cached = self.fault(RenderFault::CachedOwnerPose);
        let stale_owner = self.fault(RenderFault::StaleOwnerGeneration);
        // Bounded by the world's scope plus the renderer's attached views.
        let mut shared = KeySet::new();
        for (producer, (slot, rows)) in self.slots.iter_mut().zip(&by).enumerate() {
            #[cfg(debug_assertions)]
            let stale: Vec<_> = rows
                .iter()
                .filter(|_| physical)
                .filter_map(|row| match row.key().0 {
                    Owner::Entity(e) => Some((e.index, self.poses.pair(e.index).1)),
                    _ => None,
                })
                .collect();
            let reader = crate::producer::PoseRead {
                state: &self.state,
                poses: &self.poses.entities,
                world,
                looks,
                gone,
                cached,
                stale_owner,
                #[cfg(debug_assertions)]
                stale: &stale,
            };
            let pose = |owner: &Owner| reader.get(owner);
            let mut moved = Vec::new();
            if slot.registered.wants_poses
                || !slot.moved.is_empty()
                || slot.registered.pose_order.is_some()
            {
                #[cfg(debug_assertions)]
                if probe_all {
                    for index in &self.moved_entities {
                        std::hint::black_box(slot.store.get(&(
                            scope,
                            Owner::Entity(exact_game_core::Entity {
                                index: *index,
                                generation: 0,
                            }),
                            0,
                        )));
                        self.counters.producer_pose_probes += 1;
                    }
                }
                let start = slot.moved.partition_point(|m| m.0 < scope);
                let end = slot.moved.partition_point(|m| m.0 <= scope);
                moved.extend(
                    slot.moved
                        .drain(start..end)
                        .map(|(_, owner)| (owner.clone(), pose(&owner))),
                );
                if cfg!(debug_assertions) {
                    self.counters.producer_pose_visits += moved.len() as u64;
                    if scan && !moved.is_empty() {
                        for _ in slot.store.drawn(scope) {
                            self.counters.producer_pose_visits += 1;
                        }
                    }
                }
            }
            if rows.is_empty()
                && moved.is_empty()
                // A post producer hears a view's last sync too: it takes the view down there.
                && !(scope.is_some() && slot.registered.post.is_some())
            {
                continue;
            }
            slot.store.tie_by_slot = tie_by_slot;
            let changes = Changes {
                looks,
                rows,
                gone,
                search,
                moved: &moved,
                pose: Some(&reader),
                tick,
                previous_tick,
                starts_over,
                restart,
            };
            let mut records = Records {
                waiting: &mut self.waiting,
                store: &mut slot.store,
                scope,
                poses: &mut self.poses.instances,
                geometry: &mut slot.registered.geometry,
                counters: &mut self.counters,
                producer: slot.registered.name,
                owner: slot.registered.owner,
                renderer: self.identity,
                payload: slot.registered.payload,
                faults,
                shared: &mut shared,
                world_views: self.world_views.as_deref(),
            };
            slot.producer.sync(&changes, &mut records);
            self.state
                .update(producer, &mut slot.store, &self.poses, &mut self.counters);
        }
        if !self.fault(RenderFault::SharedAsleep) {
            if !shared.is_empty() && self.fault(RenderFault::OverlayWakesAll) {
                shared.insert(ScopeKey(None));
            }
            for scope in shared.iter() {
                match scope.0 {
                    None => self.epoch = self.epoch.wrapping_add(1),
                    Some(id) => {
                        if let Some(seat) = self.seats.get_mut(ViewKey(id)) {
                            seat.epoch += 1;
                            if let Some(affected) = &mut affected {
                                affected.push(id);
                            }
                        }
                    }
                }
            }
        }
        // An instance's slot holds its `Place`: written when the place changes,
        // and when a record first takes the slot. One that has no place, or lost
        // it, holds the identity.
        placed.extend(self.poses.taken().into_iter().map(|(_, owner)| owner));
        exact_game_core::data::shared_sort_by_with(&mut placed, &mut self.sort, Ord::cmp);
        placed.dedup();
        for owner in placed {
            let Some(slot) = self.poses.slot(&(scope, owner.clone())) else {
                continue;
            };
            match looks.row::<Place>(&owner).filter(|_| !gone) {
                Some((place, _)) => self.write_pose(slot, place.0, breaks),
                None if self.fault(RenderFault::KeepsRemovedPose) => {}
                None => self.write_pose(slot, Pose::IDENTITY, true),
            }
        }
    }

    /// What a host calls: steps the simulation `n` ticks, and after each of the
    /// two presents runs each view's `view` (`Sim::view`) and syncs, so both
    /// generations of every pose and camera are the last two ticks'. A host then
    /// calls [`Renderer::frame`] for each view; nothing else is needed to draw.
    /// With `n` zero it presents the simulation as it is, which changes nothing
    /// when nothing was edited.
    ///
    /// A restarted simulation is presented and read before stepping, preserving
    /// interpolation from the restored poses.
    pub fn advance(
        &mut self,
        sim: &mut Sim,
        views: &mut [&mut View],
        n: u64,
        settings: &Settings,
    ) -> PresentReport {
        let over = self.starts_over(sim) && !self.fault(RenderFault::AdvanceUnread);
        if over {
            if self.lifetime.is_some() && sim.looks().serial() == sim.looks().reset_serial() {
                sim.present(settings);
            }
            for view in views.iter_mut() {
                sim.prepare_view(view, settings);
            }
            self.read(sim, &mut views.iter().map(|view| &**view), None);
        }
        let last = sim.tick().0 + n;
        let mut read = |sim: &Sim, views: &mut [&mut View]| {
            let skipped = sim.tick().0 != last && self.fault(RenderFault::ViewsRunOnce);
            for view in views.iter_mut().filter(|_| !skipped) {
                sim.view(view, settings);
            }
            self.read(sim, &mut views.iter().map(|view| &**view), None);
        };
        sim.advance_views(views, n, settings, &mut read)
    }

    /// As [`Renderer::advance`], with `around` called before and after each tick
    /// ([`Sim::advance_around`]): a host with a tape presents what one without presents.
    /// It is apart from `advance`, and generic over `around`, so a host with no tape
    /// compiles none of it.
    pub fn advance_around(
        &mut self,
        sim: &mut Sim,
        views: &mut [&mut View],
        n: u64,
        settings: &Settings,
        around: &mut impl FnMut(&mut Sim, bool) -> bool,
    ) -> PresentReport {
        let over = self.starts_over(sim) && !self.fault(RenderFault::AdvanceUnread);
        if over {
            if self.lifetime.is_some() && sim.looks().serial() == sim.looks().reset_serial() {
                sim.present(settings);
            }
            for view in views.iter_mut() {
                sim.prepare_view(view, settings);
            }
            self.read(sim, &mut views.iter().map(|view| &**view), None);
        }
        let last = sim.tick().0 + n;
        let mut read = |sim: &Sim, views: &mut [&mut View]| {
            let skipped = sim.tick().0 != last && self.fault(RenderFault::ViewsRunOnce);
            for view in views.iter_mut().filter(|_| !skipped) {
                sim.view(view, settings);
            }
            self.read(sim, &mut views.iter().map(|view| &**view), None);
        };
        sim.advance_around(views, n, settings, &mut read, around)
    }

    /// Forgets a view: its overlay's records, their payloads and pose slots, and
    /// what was kept under its id. A host calls it when the view is gone, after
    /// submitting [`Renderer::retire_view_target`] for its last target: only that
    /// frame destroys the device resources the view's schedules named.
    pub fn forget(&mut self, view: ViewId) {
        self.forget_view(view, None);
    }

    /// Also records the peers whose overlays changed as a result.
    #[doc(hidden)]
    pub fn forget_with_changes(&mut self, view: ViewId, affected: &mut Vec<ViewId>) {
        self.forget_view(view, Some(affected));
    }

    fn forget_view(&mut self, view: ViewId, affected: Option<&mut Vec<ViewId>>) {
        if let Some(pixel) = &mut self.pixel {
            pixel.forget(view);
        }
        if let Some(step) = self.frame_step {
            step(self, None, view, 0.0);
        }
        let seat = self.seats.remove(ViewKey(view));
        let Some(seat) = seat.filter(|_| !self.fault(RenderFault::ForgetKeeps)) else {
            return;
        };
        // Before the producers take the view down: the hook gives back what
        // the seat scheduled, and the last sync below frees what was shown.
        if let Some((_, hooks)) = self.post {
            (hooks.forget)(self, view, &seat);
        }
        for slot in &mut self.slots {
            for geometry in &mut slot.registered.geometry {
                geometry.scopes.remove(ScopeKey(Some(view)));
            }
            slot.producer.forget_view(view);
        }
        let keep = self.fault(RenderFault::GeometryUserSetKept);
        if let Some(views) = &mut self.world_views {
            views.forget(ViewKey(view), keep, &mut self.counters);
        }
        let walk = self.fault(RenderFault::ForgetWalksPeers);
        if let Some((_, blended)) = &mut self.blended {
            let _visits = blended.forget(view.0, walk);
            #[cfg(debug_assertions)]
            {
                self.counters.forget_visits += _visits;
            }
        }
        let mut rows = Rows::new();
        for (owner, look) in seat.known.iter() {
            rows.push(&self.producer_of, LookRow::Known(owner, *look));
        }
        self.draw_looks(
            Some(view),
            &Looks::default(),
            rows,
            false,
            (true, true, crate::producer::RestartRead::default()),
            (self.tick, seat.tick, None, affected),
        );
        if let Some(waiting) = self.waiting.take() {
            self.waiting = waiting.retire(Some(view));
        }
        // What a producer left of the view goes too.
        for (producer, slot) in self.slots.iter_mut().enumerate() {
            let mut _visits = 0;
            for key in slot.store.view_keys(view, walk, &mut _visits) {
                slot.store.remove(&key, &mut self.poses.instances, false);
            }
            #[cfg(debug_assertions)]
            {
                self.counters.forget_visits += _visits;
            }
            self.state
                .update(producer, &mut slot.store, &self.poses, &mut self.counters);
            slot.store.pending.erase(ScopeKey(Some(view)));
        }
        self.counters.bytes_uploaded += self.poses.finish(false, false);
    }

    /// After a lost device: forgets every handle and rebuilds in `generation`. The
    /// next frame makes everything again and writes every buffer whole. A later
    /// [`Self::rebuild_for`] counts from the newest generation held, not this one.
    pub fn rebuild(&mut self, generation: u32) {
        if self.fault(RenderFault::RebuildKeepsHandles) {
            return;
        }
        let bound = self.gpu.bound;
        #[cfg(debug_assertions)]
        {
            self.counters.layer_bytes += self.gpu.layer_bytes;
        }
        let (globals_bytes, transient, has_lit_post) = (
            self.gpu.globals_bytes,
            self.gpu.transient,
            self.gpu.has_lit_post,
        );
        self.target_format_fixed |= self.gpu.made_any();
        let msaa = self.gpu.next_samples();
        self.gpu = self.gpu.after(generation, transient);
        self.gpu.keep_samples(msaa);
        self.gpu.has_lit_post = has_lit_post;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let pixel = self.keys.as_ref().and_then(|k| k.0.get(&pixel_clear()));
            self.gpu.pixel_key = pixel.map(|row| row.key);
        }
        self.gpu.globals_bytes = globals_bytes;
        self.gpu.external = self.arrival;
        (self.gpu.faults, self.gpu.bound) = (self.faults, bound);
        // The producers keep what was written: every layer is written again, in
        // rectangles whose rows fit the bound.
        if let Some(hooks) = self
            .layers
            .filter(|_| !self.fault(RenderFault::RebuildAsksNobody))
        {
            (hooks.rebuild)(&mut self.gpu, &self.slots);
        }
        if let Some(pixel) = &mut self.pixel {
            pixel.rebuild();
        }
        self.seats.for_each_mut(|_, seat| seat.stamp = None);
        self.epoch += 1;
    }
}

pub(super) fn break_search(breaks: &[u32], index: u32, linear: bool) -> (bool, u64) {
    if linear {
        let mut comparisons = 0;
        let found = breaks.iter().any(|value| {
            comparisons += 1;
            *value == index
        });
        return (found, comparisons);
    }
    let (mut low, mut high, mut comparisons) = (0, breaks.len(), 0);
    while low < high {
        let mid = low + (high - low) / 2;
        comparisons += 1;
        match breaks[mid].cmp(&index) {
            std::cmp::Ordering::Less => low = mid + 1,
            std::cmp::Ordering::Greater => high = mid,
            std::cmp::Ordering::Equal => return (true, comparisons),
        }
    }
    (false, comparisons)
}
