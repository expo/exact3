use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;

impl<const DATA: bool, const SELECT: u32> Session<DATA, SELECT> {
    /// What the session retains beyond its slots, as text two sessions of the same state
    /// agree on: each binding's reads and its readers, the mounted region's reads and its
    /// kept occurrences with their items, reads and bytes. Development builds only.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn retained(&self) -> String {
        use core::fmt::Write;
        let mut out = String::new();
        let Some(state) = self.state.as_ref() else {
            return out;
        };
        for (i, b) in state.graph.bindings.iter().enumerate() {
            writeln!(out, "binding {i} reads {:?}", b.reads).unwrap();
        }
        for (i, r) in state.graph.readers.iter().enumerate() {
            writeln!(out, "source {i} readers {:?}", r.iter().collect::<Vec<_>>()).unwrap();
        }
        if let Some(region) = &state.region {
            match &region.rows {
                Some((k, rows)) => (k.fns.describe)(rows.as_ref(), &mut out),
                None => writeln!(out, "region reads {:?}", region.reads).unwrap(),
            }
            if let Some(windows) = self.windows() {
                windows.describe(&mut out);
            }
        }
        out
    }
    pub fn style_reader(&self) -> crate::paint::Reader<'_> {
        crate::paint::Reader {
            list_generations: self.list_generations(),
            windows: self.windows(),
            core: &self.core,
            paint: self.styles.as_ref().and_then(|s| s.paint()),
        }
    }
    /// Read the admitted router through Contract's settled router slot.
    pub fn route(&self) -> Option<(&exact_core_eval::routes::Routes, &Value)> {
        Some((
            self.state.as_ref()?.routes.as_ref()?,
            self.slot(self.plan.router?)?,
        ))
    }
    /// Whether the mounted region's rows are kept one occurrence at a time, and not
    /// rendered whole; `None` without a region.
    #[doc(hidden)]
    pub fn keeps_rows(&self) -> Option<bool> {
        Some(self.state.as_ref()?.region.as_ref()?.rows.is_some())
    }
    /// Return the linked PIC [`crate::frames::FrameArena`] when this session booted a
    /// component-frame plan (`None` on root-only plans; zero symbols linked when unused, `P9`).
    pub fn frames(&self) -> Option<&crate::frames::FrameArena> {
        self.state.as_ref()?.frames.as_ref()?.1.downcast_ref()
    }
    /// Return a mutable reference to the linked PIC [`crate::frames::FrameArena`].
    pub fn frames_mut(&mut self) -> Option<&mut crate::frames::FrameArena> {
        self.state.as_mut()?.frames.as_mut()?.1.downcast_mut()
    }
    /// Number of mounted component frames via the erased link pointer.
    pub fn mounted_frame_count(&self) -> usize {
        self.state
            .as_ref()
            .and_then(|s| s.frames.as_ref())
            .map_or(0, |(link, arena)| (link.mounted_count)(arena.as_ref()))
    }
    /// Anchor a `SubArenaId` (for `<widget>` or `<remote>`) to a parent `SlotId` (`LLP 1210.000` D2.1).
    pub fn anchor_sub_arena(&mut self, parent: SlotId, sub_arena_id: u32) -> bool {
        let Some(state) = self.state.as_mut() else {
            return false;
        };
        state.anchored_sub_arenas.insert(parent, sub_arena_id);
        true
    }
    /// Look up the `SubArenaId` anchored at `parent`, if any.
    pub fn anchored_sub_arena(&self, parent: SlotId) -> Option<u32> {
        self.state
            .as_ref()?
            .anchored_sub_arenas
            .get(&parent)
            .copied()
    }
    /// Detach a `SubArenaId` anchored at `parent` (e.g. on chat-list eviction).
    pub fn unanchor_sub_arena(&mut self, parent: SlotId) -> Option<u32> {
        self.state.as_mut()?.anchored_sub_arenas.remove(&parent)
    }
    /// The fields the mounted region caches for a row, as its last render evaluated them.
    #[doc(hidden)]
    pub fn row_fields(&self, id: SlotId) -> &[(Field, Option<Value>)] {
        let region = self.state.as_ref().and_then(|s| s.region.as_ref());
        region.map_or(&[], |r| self.instances(r, id).fields(id))
    }
    pub fn slot(&self, id: SlotsId) -> Option<&Value> {
        if self.plan.slots.get(id.0 as usize)?.owner.is_some() {
            return None;
        }
        let state = self.state.as_ref()?;
        #[cfg(not(exact_core_no_std))]
        if let Some((_, value)) = state
            .pending_direct_slots
            .iter()
            .find(|(slot, _)| *slot == id)
        {
            return Some(value);
        }
        Some(&state.graph.slots.get(id.0 as usize)?.value)
    }
    pub fn derive(&self, id: DerivesId) -> Option<&Value> {
        let state = self.state.as_ref()?;
        Some(&state.graph.slots[state.derives.get(id.0 as usize)?.as_ref()?.slot.0 as usize].value)
    }
    pub fn role(&self, id: SlotId) -> Option<(bool, Option<&str>)> {
        let role = self
            .mounted
            .names
            .role(id)
            .or_else(|| self.core.repeated_row(id)?.text_role());
        let has_live_time = self
            .state
            .as_ref()
            .and_then(|s| s.live_times.as_deref())
            .is_some_and(|lt| lt.has_text(id));
        match role {
            Some((shown, name)) => Some((shown || has_live_time, name)),
            None if has_live_time => Some((true, None)),
            None => None,
        }
    }
    pub fn journal(&self) -> &[String] {
        &self.journal
    }
    /// Dialog IDs currently opened via `showModal(...)` commands.
    pub fn open_modals(&self) -> Option<&[String]> {
        Some(&self.state.as_ref()?.open_modals)
    }
    /// Commands executed by committed actions (`(name, args)`).
    pub fn commands(&self) -> &[(String, Vec<Value>)] {
        self.state.as_ref().map_or(&[], |s| s.commands.as_slice())
    }
    /// Drain pending host commands executed by committed actions.
    pub fn drain_commands(&mut self) -> Vec<(String, Vec<Value>)> {
        self.state
            .as_mut()
            .map(|s| core::mem::take(&mut s.commands))
            .unwrap_or_default()
    }
    /// Drain only pending host commands matching `target`, preserving all other commands
    /// (such as `close`) for the host to consume.
    pub fn drain_named_commands(&mut self, target: &str) -> Vec<Vec<Value>> {
        let Some(state) = self.state.as_mut() else {
            return Vec::new();
        };
        let mut matched = Vec::new();
        let mut kept = Vec::new();
        for (name, args) in core::mem::take(&mut state.commands) {
            if name == target {
                matched.push(args);
            } else {
                kept.push((name, args));
            }
        }
        state.commands = kept;
        matched
    }
    /// Refuse `showModal` / `close` commands whose target is absent or not a dialog/popover.
    pub fn set_validate_dialog_commands(&mut self, enabled: bool) {
        if let Some(state) = self.state.as_mut() {
            state.validate_dialog_commands = enabled;
        }
    }
    /// Whether the most recently committed turn executed a `reset` on `plan.router`
    /// (`LLP 1212.000` D4).
    pub fn take_did_reset(&mut self) -> bool {
        self.state
            .as_mut()
            .map(|s| core::mem::take(&mut s.last_turn_reset))
            .unwrap_or(false)
    }
    /// Evaluate `route_guards` against `router` across ALL visits on ALL retained tabs
    /// (`LLP 1212.000` D4, `LLP 1212.001` D1/D2).
    pub fn check_guards_all_tabs(
        &self,
        router: &exact_core_eval::routes::Router,
    ) -> TabGuardVerdict {
        let Some(state) = self.state.as_ref() else {
            return TabGuardVerdict::Allow;
        };
        let empty = BTreeMap::new();
        guards::check_all_tabs::<DATA>(
            &self.plan,
            state,
            &empty,
            &state.settled_guard_resources,
            router,
        )
    }
    /// Whether synchronous `route_guards` allow every retained visit on every tab.
    pub fn guards_allow_all_tabs(&self, router: &exact_core_eval::routes::Router) -> bool {
        self.check_guards_all_tabs(router) == TabGuardVerdict::Allow
    }
    /// Update or clear a replaced image box's host-reported natural size in points.
    pub fn set_intrinsic_size(
        &mut self,
        id: SlotId,
        size: Option<(f32, f32)>,
    ) -> Result<(), exact_core::CoreVerdict> {
        self.core.turn(|t| t.set_intrinsic_size(id, size))?;
        Ok(())
    }
    /// Update adaptive split viewport/hinge geometry and re-apply per-column layout
    /// constraints in a single layout turn (`LLP 1212.003` D1, `P1`). No-op when the plan
    /// declares no `route_splits` or the geometry is unchanged.
    pub fn set_split_geometry(
        &mut self,
        geom: exact_core_eval::routes::ViewportGeometry,
    ) -> Result<(), exact_core::CoreVerdict> {
        if self.plan.route_splits.is_empty() {
            return Ok(());
        }
        let Some(state) = self.state.as_mut() else {
            return Ok(());
        };
        if state.split_geometry == Some(geom) {
            return Ok(());
        }
        let prev = state.split_geometry;
        state.split_geometry = Some(geom);
        let plan = &self.plan;
        let result = self
            .core
            .turn(|turn| splits::apply_column_styles(plan, state, None, turn, geom));
        if result.is_err() {
            state.split_geometry = prev;
        }
        result
    }
    /// Cover or uncover native route headers in layout without mutating authored styles.
    pub fn set_covered_headers(
        &mut self,
        leaving: &[SlotId],
        entering: &[SlotId],
    ) -> Result<(), exact_core::CoreVerdict> {
        self.core.turn(|t| {
            for &id in leaving {
                t.set_covered(id, false)?;
            }
            for &id in entering {
                t.set_covered(id, true)?;
            }
            Ok(())
        })?;
        Ok(())
    }
    /// Close an open modal dialog by `id` (for host-driven Escape / backdrop dismiss).
    pub fn close_modal(&mut self, id: &str) -> bool {
        let Some(state) = self.state.as_mut() else {
            return false;
        };
        let before = state.open_modals.len();
        state.open_modals.retain(|m| m != id);
        state.open_modals.len() != before
    }
    fn position(&self) -> Option<RegionPosition> {
        Some(self.state.as_ref()?.region.as_ref()?.position)
    }
    pub fn observed_views(
        &self,
    ) -> impl Iterator<Item = (&str, Option<exact_core::scene_delta::Text>)> {
        self.mounted.names.views(&self.core, self.position())
    }
    pub fn target(&self, name: &str) -> Option<SlotId> {
        self.mounted.names.target(&self.core, self.position(), name)
    }
    pub fn for_each_test_identifier(&self, mut f: impl FnMut(SlotId, &str)) {
        for (id, name, _) in self.mounted.names.iter() {
            f(id, name);
        }
        if let Some(region) = self.position() {
            for (id, name, _) in exact_core::keyed::text::named(&self.core, region.parent) {
                f(id, name);
            }
        }
    }
    pub fn handler(&self, target: SlotId, kind: EventKind) -> Option<ActionsId> {
        let site = self
            .occurrence(target)
            .map(|(id, _)| exact_plan::NodesId(*id));
        self.mounted
            .handler(&self.plan, target, site, kind)
            .ok()
            .map(|h| h.action)
    }
    pub(super) fn occurrence(&self, id: SlotId) -> Option<&(u32, Context<Value>)> {
        let r = self.state.as_ref()?.region.as_ref()?;
        let key = self.core.repeated_row(id)?.fields().first()?;
        let exact_core::keyed::Scalar::Utf8(key) = key else {
            return None;
        };
        self.instances(r, id).site(key)
    }
    fn instances<'a>(&'a self, region: &'a MountedRegion, id: SlotId) -> &'a Instances<Value> {
        self.windows()
            .and_then(|windows| windows.instances(&self.core, id))
            .unwrap_or(&region.live)
    }
    pub fn dispatch(
        &mut self,
        target: SlotId,
        kind: EventKind,
        payload: Option<Value>,
    ) -> Result<(), ActionError> {
        self.dispatch_at(target, kind, payload, None)
            .map(drop)
            .map_err(|e| match e {
                ActionError::Event(EventError::Argument(trap)) => ActionError::Trap(trap),
                other => other,
            })
    }
    /// Sample live time for this delivery and return the root slots its commit changed.
    pub fn dispatch_at(
        &mut self,
        target: SlotId,
        kind: EventKind,
        payload: Option<Value>,
        now: Option<f64>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        let missing = ActionError::Event(EventError::UnknownTarget(target));
        self.sampled(now, missing, |s| {
            let (action, args, context) = s.invocation(target, kind, payload)?;
            s.invoke(action, &args, context, |_, _| Ok(()))
        })
    }

    /// Sample live time for a multi-argument event delivery (`LLP 1215.003` D3).
    pub fn dispatch_at_args(
        &mut self,
        target: SlotId,
        kind: EventKind,
        extra_args: &[Value],
        now: Option<f64>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        let missing = ActionError::Event(EventError::UnknownTarget(target));
        self.sampled(now, missing, |s| {
            let (action, mut args, context) = s.invocation(target, kind, None)?;
            args.extend_from_slice(extra_args);
            s.invoke(action, &args, context, |_, _| Ok(()))
        })
    }

    /// Dispatches `reorderdrop`, appending `(item, before)` and optionally `ReorderEvent`
    /// only when the handler action declares the trailing record parameter (`LLP 1215.004` D3).
    pub fn dispatch_reorder_drop(
        &mut self,
        target: SlotId,
        item: Value,
        before: Value,
        record: Value,
        now: Option<f64>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        let missing = ActionError::Event(EventError::UnknownTarget(target));
        self.sampled(now, missing, |s| {
            let (action, mut args, context) = s.invocation(target, EventKind::Reorderdrop, None)?;
            args.push(item);
            args.push(before);
            let declared = s.plan.action(action).params.len as usize;
            if declared > args.len() {
                args.push(record);
            }
            s.invoke(action, &args, context, |_, _| Ok(()))
        })
    }
    /// Run one turn at the sampled live time; a refused turn keeps the earlier time.
    pub(super) fn sampled<T>(
        &mut self,
        now: Option<f64>,
        missing: ActionError,
        turn: impl FnOnce(&mut Self) -> Result<T, ActionError>,
    ) -> Result<T, ActionError> {
        let old = self.now_ms;
        let sampled = now.filter(|t| (old..=MAX_CLOCK).contains(t)).unwrap_or(old);
        self.state.as_mut().ok_or(missing)?.now_ms = sampled;
        let result = turn(self);
        if result.is_ok() {
            self.now_ms = sampled;
        } else {
            self.state.as_mut().unwrap().now_ms = old;
        }
        result
    }
    pub(super) fn invocation(
        &self,
        target: SlotId,
        kind: EventKind,
        payload: Option<Value>,
    ) -> Result<(ActionsId, Vec<Value>, Context<Value>), ActionError> {
        let state = self
            .state
            .as_ref()
            .ok_or(ActionError::Event(EventError::UnknownTarget(target)))?;
        let changes = BTreeMap::new();
        let mut snapshot = Image::<DATA>::new(state, &changes);
        let site = self.occurrence(target).map(|(id, f)| {
            snapshot.context = f.clone();
            exact_plan::NodesId(*id)
        });
        let (action, args) = self
            .mounted
            .invocation(
                &self.plan,
                target,
                site,
                kind,
                payload,
                &mut snapshot,
                state.run,
            )
            .map_err(ActionError::Event)?;
        Ok((action, args, snapshot.context))
    }

    /// The session clock, in milliseconds.
    pub fn now(&self) -> f64 {
        self.now_ms
    }
    /// Set the explicit arrival key inherited by any `change(...)` timer opened during the
    /// current turn.
    pub fn set_change_key(&mut self, key: Option<f64>) {
        if let Some(state) = self.state.as_mut() {
            state.change_key = key;
        }
    }
    /// Reschedule a repeating live timer or polled source after a live completion sample.
    pub fn reschedule_live_due(&mut self, due: crate::Due, nominal: f64, done: f64, cutoff: f64) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        match due {
            crate::Due::Poll(index) if DATA => {
                if let Some(data) = state.data.as_mut() {
                    data.reschedule_poll(index, nominal, done, cutoff);
                }
            }
            crate::Due::Timer(index) => {
                let row = &self.plan.timers[index];
                if !(row.once || row.change) {
                    if let Some(slot) = state.timers.get_mut(index) {
                        if slot.armed {
                            slot.next_ms = timers::beat_after(
                                nominal,
                                row.interval_ms as f64,
                                done.max(cutoff),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
    /// Advance the session clock. Schedulers run current-time work through the data book.
    pub fn advance(&mut self, delta: f64) -> Result<(), ActionError> {
        if !delta.is_finite() {
            return Err(ActionError::NonFiniteClock);
        }
        let now = self.now_ms + delta.max(0.);
        if now > MAX_CLOCK {
            return Err(ActionError::ClockOutOfRange);
        }
        self.now_ms = now;
        if let Some(state) = self.state.as_mut() {
            state.now_ms = now;
        }
        Ok(())
    }

    /// Apply a host's next router value to the already mounted document, at the live time
    /// sampled when the turn began.
    pub fn set_route(&mut self, value: Value, now: Option<f64>) -> Result<(), ActionError> {
        let slot = self.plan.router.ok_or(ActionError::MissingRouter)?;
        self.sampled(now, ActionError::MissingRouter, |s| {
            s.settle(
                &Context::default(),
                |_, _| {
                    Ok(ActionIntents {
                        writes: vec![(slot, value)],
                        ..ActionIntents::default()
                    })
                },
                |_, _| Ok(()),
            )
            .map(drop)
        })
    }
}
