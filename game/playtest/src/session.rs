use crate::types::{
    AdvanceOutcome, AudioProbe, Cmp, FactValue, FactsDelta, FrameCapture, LookFilter, LookProvider,
    LookSnapshot, Observation, ObserveMask, PlaytestAdapter, PlaytestError, RecordedDrive,
    RecordedInput, RecordedPin, ResetInputOutcome, StopOn, StopReason, DEFAULT_MAX_STEP_BUDGET,
    MAX_CHECKPOINTS, MAX_EVENTS_RETAINED, MAX_GESTURE_ID_BYTES, MAX_RETIRED_GESTURES,
};
use exact_game_core::{
    data, Checkpoint, Delivery, Game, Identity, Inbound, InputEvent, InputKind, Owner, Player,
    Pointer, PointerPhase, Policy, Settings, Sim, Tick, ViewId,
};
use exact_game_data::{shared_sort_by, OrderedMap, OrderedSet};
use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ActivePointer {
    pub(crate) pos_px: [f32; 2],
    pub(crate) view_size_px: [u32; 2],
    pub(crate) scale: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GestureLease {
    id: String,
    held_actions: BTreeSet<String>,
    held_views: BTreeSet<u32>,
}

struct CheckpointSlot<A> {
    checkpoint: Checkpoint,
    pub(crate) adapter: A,
    settings: Settings,
    input_log_len: usize,
    total_ticks_run: u64,
    active_pointers: BTreeMap<(u8, u32), ActivePointer>,
    active_gestures: BTreeMap<u8, GestureLease>,
    retired_gestures: Vec<String>,
}

/// Interactive frozen-by-default agent playtest session (LLP 1183.027, LLP 1214.000).
pub struct PlaytestSession<G: Game, A: PlaytestAdapter<G>> {
    pub(crate) sim: Sim,
    pub(crate) initial_save: Vec<u8>,
    pub(crate) args_bytes: Vec<u8>,
    pub(crate) seed: u64,
    pub(crate) identity: Identity,
    delivery: Delivery,
    settings: Settings,
    pub(crate) adapter: A,
    pub(crate) max_step_budget: u64,
    max_checkpoints: usize,
    pub(crate) input_log: Vec<RecordedInput>,
    pub(crate) total_ticks_run: u64,
    events_ring: Vec<(Tick, String)>,
    dropped_events: u64,
    last_observed_facts: Option<(Tick, OrderedMap<String, FactValue>)>,
    checkpoints: OrderedMap<String, CheckpointSlot<A>>,
    pub(crate) active_pointers: BTreeMap<(u8, u32), ActivePointer>,
    active_gestures: BTreeMap<u8, GestureLease>,
    retired_gestures: Vec<String>,
    look_provider: Option<Box<dyn LookProvider>>,
    audio_probe: Option<Box<dyn AudioProbe>>,
    frame_capture: Option<Box<dyn FrameCapture>>,
    looks_need_reset: bool,
    looks_dirty: bool,
    #[cfg(debug_assertions)]
    seed_skip_log_truncate: bool,
    #[cfg(test)]
    seed_fail_admit_at: Option<usize>,
    _game: PhantomData<G>,
}

impl<G: Game, A: PlaytestAdapter<G>> PlaytestSession<G, A> {
    /// Creates a new frozen playtest session starting at `Tick(0)`.
    pub fn new(
        args: G::Args,
        seed: u64,
        identity: Identity,
        adapter: A,
    ) -> Result<Self, PlaytestError> {
        let args_bytes = data::encode(&args);
        let sim = Sim::new::<G>(args, seed, identity)
            .map_err(|e| PlaytestError::InitFailed(format!("{e:?}")))?;
        let initial_save = sim.save();
        let delivery = Delivery::new(sim.lifetime());
        Ok(Self {
            sim,
            initial_save,
            args_bytes,
            seed,
            identity,
            delivery,
            settings: Settings::default(),
            adapter,
            max_step_budget: DEFAULT_MAX_STEP_BUDGET,
            max_checkpoints: MAX_CHECKPOINTS,
            input_log: Vec::new(),
            total_ticks_run: 0,
            events_ring: Vec::new(),
            dropped_events: 0,
            last_observed_facts: None,
            checkpoints: OrderedMap::new(),
            active_pointers: BTreeMap::new(),
            active_gestures: BTreeMap::new(),
            retired_gestures: Vec::new(),
            look_provider: None,
            audio_probe: None,
            frame_capture: None,
            looks_need_reset: true,
            looks_dirty: true,
            #[cfg(debug_assertions)]
            seed_skip_log_truncate: false,
            #[cfg(test)]
            seed_fail_admit_at: None,
            _game: PhantomData,
        })
    }

    pub fn with_look_provider(mut self, provider: Box<dyn LookProvider>) -> Self {
        self.look_provider = Some(provider);
        self.looks_need_reset = true;
        self.looks_dirty = true;
        self
    }

    pub fn with_audio_probe(mut self, probe: Box<dyn AudioProbe>) -> Self {
        self.audio_probe = Some(probe);
        self
    }

    pub fn with_frame_capture(mut self, capture: Box<dyn FrameCapture>) -> Self {
        self.frame_capture = Some(capture);
        self
    }

    pub fn set_max_step_budget(&mut self, limit: u64) -> Result<(), PlaytestError> {
        if limit == 0 {
            return Err(PlaytestError::BudgetExceeded {
                requested: 0,
                limit: 1,
            });
        }
        self.max_step_budget = limit;
        Ok(())
    }

    pub fn set_max_checkpoints(&mut self, limit: usize) -> Result<(), PlaytestError> {
        if limit == 0 {
            return Err(PlaytestError::CheckpointLimitReached { limit: 0 });
        }
        self.max_checkpoints = limit;
        Ok(())
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn seed_skip_log_truncate(&mut self) {
        self.seed_skip_log_truncate = true;
    }

    #[cfg(test)]
    pub(crate) fn seed_fail_admit_at(&mut self, index: Option<usize>) {
        self.seed_fail_admit_at = index;
    }

    pub fn active_gesture(&self, player: Player) -> Option<&str> {
        self.active_gestures.get(&player.0).map(|g| g.id.as_str())
    }

    pub fn sim(&self) -> &Sim {
        &self.sim
    }

    pub fn tick(&self) -> Tick {
        self.sim.tick()
    }

    pub fn world_hash(&self) -> u64 {
        self.sim.hash()
    }

    pub fn is_paused(&self) -> bool {
        self.sim.is_paused()
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: Settings) {
        self.settings = settings;
        self.looks_dirty = true;
    }

    pub fn max_step_budget(&self) -> u64 {
        self.max_step_budget
    }

    /// Advances exactly `ticks` ticks (stopping early with [`StopReason::Paused`] if paused).
    pub fn step(&mut self, ticks: u64) -> Result<AdvanceOutcome, PlaytestError> {
        if ticks == 0 || ticks > self.max_step_budget {
            return Err(PlaytestError::BudgetExceeded {
                requested: ticks,
                limit: self.max_step_budget,
            });
        }
        let start_tick = self.sim.tick();
        for _ in 0..ticks {
            if self.sim.is_paused() {
                let end_tick = self.sim.tick();
                return Ok(AdvanceOutcome {
                    start_tick,
                    end_tick,
                    ticks_run: end_tick.0.saturating_sub(start_tick.0),
                    stopped_by: StopReason::Paused,
                    world_hash: self.sim.hash(),
                });
            }
            let _ = self.step_one_tick();
        }
        let end_tick = self.sim.tick();
        Ok(AdvanceOutcome {
            start_tick,
            end_tick,
            ticks_run: end_tick.0.saturating_sub(start_tick.0),
            stopped_by: StopReason::CompletedSteps,
            world_hash: self.sim.hash(),
        })
    }

    /// Advances tick-by-tick up to `max_ticks` until `stop` triggers (or world pauses).
    pub fn run_until(
        &mut self,
        stop: &StopOn,
        max_ticks: u64,
    ) -> Result<AdvanceOutcome, PlaytestError> {
        if max_ticks == 0 || max_ticks > self.max_step_budget {
            return Err(PlaytestError::BudgetExceeded {
                requested: max_ticks,
                limit: self.max_step_budget,
            });
        }
        stop.validate(self.max_step_budget)?;
        let start_tick = self.sim.tick();
        let needs_facts = stop.needs_facts();
        let baseline = if needs_facts {
            let mut m = OrderedMap::new();
            self.adapter.observe_facts(&self.sim.world(), &mut m);
            Some(m)
        } else {
            None
        };

        // Level predicates (`PausedIs`, typed `FactThreshold`) are checked before stepping.
        if let Some(reason) = eval_level_stop(stop, self.sim.is_paused(), baseline.as_ref()) {
            return Ok(AdvanceOutcome {
                start_tick,
                end_tick: start_tick,
                ticks_run: 0,
                stopped_by: reason,
                world_hash: self.sim.hash(),
            });
        }

        let mut facts_now = OrderedMap::new();
        for stepped in 1..=max_ticks {
            if self.sim.is_paused() {
                let end_tick = self.sim.tick();
                return Ok(AdvanceOutcome {
                    start_tick,
                    end_tick,
                    ticks_run: end_tick.0.saturating_sub(start_tick.0),
                    stopped_by: StopReason::Paused,
                    world_hash: self.sim.hash(),
                });
            }
            let tick_events = self.step_one_tick();
            let now_tick = self.sim.tick();
            if needs_facts {
                facts_now = OrderedMap::new();
                self.adapter
                    .observe_facts(&self.sim.world(), &mut facts_now);
            }
            // Evaluate post-tick StopOn BEFORE looping to next tick's paused guard so
            // `StopOn::PausedIs(true)` wins on the tick the world transitions to paused.
            if let Some(reason) = eval_post_tick_stop(
                stop,
                stepped,
                now_tick,
                self.sim.is_paused(),
                &tick_events,
                baseline.as_ref(),
                if needs_facts { Some(&facts_now) } else { None },
            ) {
                return Ok(AdvanceOutcome {
                    start_tick,
                    end_tick: now_tick,
                    ticks_run: now_tick.0.saturating_sub(start_tick.0),
                    stopped_by: reason,
                    world_hash: self.sim.hash(),
                });
            }
        }
        let end_tick = self.sim.tick();
        Ok(AdvanceOutcome {
            start_tick,
            end_tick,
            ticks_run: end_tick.0.saturating_sub(start_tick.0),
            stopped_by: StopReason::BudgetReached { max_ticks },
            world_hash: self.sim.hash(),
        })
    }

    fn step_one_tick(&mut self) -> Vec<String> {
        self.sim.step(1);
        self.total_ticks_run = self.total_ticks_run.saturating_add(1);
        self.looks_dirty = true;
        let now_tick = self.sim.tick();
        let outbound = self
            .sim
            .deliver(&mut self.delivery, Policy::Live)
            .unwrap_or_default();
        let mut tick_events = Vec::new();
        self.adapter
            .tick_events(&self.sim.world(), now_tick, &outbound, &mut tick_events);
        for ev in &tick_events {
            if self.events_ring.len() >= MAX_EVENTS_RETAINED {
                self.events_ring.remove(0);
                self.dropped_events = self.dropped_events.saturating_add(1);
            }
            self.events_ring.push((now_tick, ev.clone()));
        }
        tick_events
    }

    pub(crate) fn admit_events(&mut self, events: Vec<InputEvent>) -> Result<(), PlaytestError> {
        if events.is_empty() {
            return Ok(());
        }
        let cp = self.sim.checkpoint();
        let prior_log_len = self.input_log.len();
        let enqueue = self.sim.tick();
        #[cfg_attr(not(test), allow(clippy::unused_enumerate_index))]
        for (_idx, event) in events.into_iter().enumerate() {
            #[cfg(test)]
            if self.seed_fail_admit_at == Some(_idx) {
                self.seed_fail_admit_at = None;
                let _ = self.sim.restore(&cp);
                self.input_log.truncate(prior_log_len);
                self.looks_dirty = true;
                return Err(PlaytestError::InputRefused(format!(
                    "seeded mid-sequence admit refusal at event {_idx}"
                )));
            }
            if let Err(e) = self.sim.input(event.clone()) {
                let _ = self.sim.restore(&cp);
                self.input_log.truncate(prior_log_len);
                self.looks_dirty = true;
                return Err(PlaytestError::InputRefused(format!("{e:?}")));
            }
            self.input_log.push(RecordedInput { enqueue, event });
        }
        Ok(())
    }

    fn admit_event(&mut self, event: InputEvent) -> Result<(), PlaytestError> {
        self.admit_events(vec![event])
    }

    fn validate_gesture_id(gesture_id: Option<&str>) -> Result<Option<&str>, PlaytestError> {
        match gesture_id {
            None => Ok(None),
            Some("") => Err(PlaytestError::InvalidGestureId("must be non-empty".into())),
            Some(id) if id.len() > MAX_GESTURE_ID_BYTES => Err(PlaytestError::InvalidGestureId(
                format!("length {} exceeds {MAX_GESTURE_ID_BYTES} bytes", id.len()),
            )),
            Some(id) => Ok(Some(id)),
        }
    }

    pub(crate) fn authorize_gesture<'a>(
        &self,
        player: Player,
        gesture_id: Option<&'a str>,
    ) -> Result<Option<&'a str>, PlaytestError> {
        let gid = Self::validate_gesture_id(gesture_id)?;
        if let Some(id) = gid {
            if self.retired_gestures.iter().any(|r| r == id) {
                return Err(PlaytestError::GestureRetired(id.to_string()));
            }
        }
        if let Some(active) = self.active_gestures.get(&player.0) {
            if gid != Some(active.id.as_str()) {
                return Err(PlaytestError::GestureOwned {
                    player: player.0,
                    owner: active.id.clone(),
                });
            }
        }
        Ok(gid)
    }

    fn retire_gesture_id(&mut self, id: String) {
        if self.retired_gestures.iter().any(|r| r == &id) {
            return;
        }
        if self.retired_gestures.len() >= MAX_RETIRED_GESTURES {
            self.retired_gestures.remove(0);
        }
        self.retired_gestures.push(id);
    }

    pub(crate) fn finish_self_completing_gesture(&mut self, player: Player, gid: Option<&str>) {
        if let Some(id) = gid {
            if !self.active_gestures.contains_key(&player.0) {
                self.retire_gesture_id(id.to_string());
            }
        }
    }

    fn settle_gesture_if_empty(&mut self, player: Player) {
        let should_close = self
            .active_gestures
            .get(&player.0)
            .is_some_and(|g| g.held_actions.is_empty() && g.held_views.is_empty());
        if should_close {
            if let Some(lease) = self.active_gestures.remove(&player.0) {
                self.retire_gesture_id(lease.id);
            }
        }
    }

    fn record_action_hold(&mut self, player: Player, gid: Option<&str>, action: &str) {
        if let Some(id) = gid {
            if let Some(lease) = self.active_gestures.get_mut(&player.0) {
                lease.held_actions.insert(action.to_string());
            } else {
                let mut held_actions = BTreeSet::new();
                held_actions.insert(action.to_string());
                self.active_gestures.insert(
                    player.0,
                    GestureLease {
                        id: id.to_string(),
                        held_actions,
                        held_views: BTreeSet::new(),
                    },
                );
            }
        }
    }

    fn release_action_hold(&mut self, player: Player, action: &str) {
        if let Some(lease) = self.active_gestures.get_mut(&player.0) {
            lease.held_actions.remove(action);
        }
        self.settle_gesture_if_empty(player);
    }

    pub(crate) fn record_pointer_hold(&mut self, player: Player, gid: Option<&str>, view: ViewId) {
        if let Some(id) = gid {
            if let Some(lease) = self.active_gestures.get_mut(&player.0) {
                lease.held_views.insert(view.0);
            } else {
                let mut held_views = BTreeSet::new();
                held_views.insert(view.0);
                self.active_gestures.insert(
                    player.0,
                    GestureLease {
                        id: id.to_string(),
                        held_actions: BTreeSet::new(),
                        held_views,
                    },
                );
            }
        }
    }

    fn release_pointer_hold(&mut self, player: Player, view: ViewId) {
        if let Some(lease) = self.active_gestures.get_mut(&player.0) {
            lease.held_views.remove(&view.0);
        }
        self.settle_gesture_if_empty(player);
    }

    pub fn press(
        &mut self,
        player: Player,
        action: impl Into<String>,
    ) -> Result<(), PlaytestError> {
        self.press_leased(player, action, None)
    }

    pub fn press_leased(
        &mut self,
        player: Player,
        action: impl Into<String>,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        let name = action.into();
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player,
            kind: InputKind::Pressed(name.clone()),
        })?;
        self.record_action_hold(player, gid.as_deref(), &name);
        Ok(())
    }

    pub fn release(
        &mut self,
        player: Player,
        action: impl Into<String>,
    ) -> Result<(), PlaytestError> {
        self.release_leased(player, action, None)
    }

    pub fn release_leased(
        &mut self,
        player: Player,
        action: impl Into<String>,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        let name = action.into();
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player,
            kind: InputKind::Released(name.clone()),
        })?;
        self.release_action_hold(player, &name);
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(())
    }

    /// Releases every action currently held by `player` (from authoritative `Sim::holding()`)
    /// in canonical sorted order.
    pub fn release_all(&mut self, player: Player) -> Result<usize, PlaytestError> {
        self.release_all_leased(player, None)
    }

    pub fn release_all_leased(
        &mut self,
        player: Player,
        gesture_id: Option<&str>,
    ) -> Result<usize, PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        let actions = self.held_actions_for_player(player);
        let at = self.sim.tick();
        let events: Vec<InputEvent> = actions
            .iter()
            .map(|name| InputEvent {
                at,
                player,
                kind: InputKind::Released(name.clone()),
            })
            .collect();
        self.admit_events(events)?;
        if let Some(lease) = self.active_gestures.get_mut(&player.0) {
            lease.held_actions.clear();
        }
        self.settle_gesture_if_empty(player);
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(actions.len())
    }

    fn held_actions_for_player(&self, player: Player) -> Vec<String> {
        let mut held = OrderedSet::new();
        for ev in self.sim.holding() {
            if ev.player == player {
                if let InputKind::Pressed(name) = ev.kind {
                    held.insert(name);
                }
            }
        }
        held.iter().cloned().collect()
    }

    /// Cancels every active pointer for `player`, releases every held action, and retires
    /// any active gesture lease atomically (`LLP 1214.000` D1, D2).
    pub fn reset_input(&mut self, player: Player) -> Result<ResetInputOutcome, PlaytestError> {
        let at = self.sim.tick();
        let pointers: Vec<(ViewId, ActivePointer)> = self
            .active_pointers
            .iter()
            .filter_map(|((p, v), ap)| (*p == player.0).then_some((ViewId(*v), *ap)))
            .collect();
        let actions = self.held_actions_for_player(player);
        let mut events = Vec::with_capacity(pointers.len() + actions.len());
        for (view, ap) in &pointers {
            let ptr = make_pointer(
                *view,
                PointerPhase::Cancel,
                ap.pos_px[0],
                ap.pos_px[1],
                ap.view_size_px,
                ap.scale,
            )?;
            events.push(InputEvent {
                at,
                player,
                kind: InputKind::Pointer(ptr),
            });
        }
        for name in &actions {
            events.push(InputEvent {
                at,
                player,
                kind: InputKind::Released(name.clone()),
            });
        }
        self.admit_events(events)?;
        for (view, _) in &pointers {
            self.active_pointers.remove(&(player.0, view.0));
        }
        let retired_gesture = self.active_gestures.remove(&player.0).map(|lease| {
            let id = lease.id;
            self.retire_gesture_id(id.clone());
            id
        });
        Ok(ResetInputOutcome {
            canceled_pointers: pointers.len(),
            released_actions: actions.len(),
            retired_gesture,
        })
    }

    /// Queues `Pressed` at current tick and `Released` at `now + hold_ticks` (both with
    /// `enqueue: now`) so `Sim::hash()` and exported `Drive` stay identical mid-tap.
    pub fn tap(
        &mut self,
        player: Player,
        action: impl Into<String>,
        hold_ticks: u64,
    ) -> Result<(), PlaytestError> {
        self.tap_leased(player, action, hold_ticks, None)
    }

    pub fn tap_leased(
        &mut self,
        player: Player,
        action: impl Into<String>,
        hold_ticks: u64,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        if hold_ticks == 0 || hold_ticks > self.max_step_budget {
            return Err(PlaytestError::BudgetExceeded {
                requested: hold_ticks,
                limit: self.max_step_budget,
            });
        }
        let name = action.into();
        let now = self.sim.tick();
        self.admit_events(vec![
            InputEvent {
                at: now,
                player,
                kind: InputKind::Pressed(name.clone()),
            },
            InputEvent {
                at: Tick(now.0.saturating_add(hold_ticks)),
                player,
                kind: InputKind::Released(name),
            },
        ])?;
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(())
    }

    pub fn axis(
        &mut self,
        player: Player,
        name: impl Into<String>,
        value: [f32; 2],
    ) -> Result<(), PlaytestError> {
        self.axis_leased(player, name, value, None)
    }

    pub fn axis_leased(
        &mut self,
        player: Player,
        name: impl Into<String>,
        value: [f32; 2],
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        if !value[0].is_finite() || !value[1].is_finite() {
            return Err(PlaytestError::NonFiniteInput("axis"));
        }
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player,
            kind: InputKind::Axis(name.into(), value),
        })?;
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pointer(
        &mut self,
        player: Player,
        view: ViewId,
        phase: PointerPhase,
        x_px: f32,
        y_px: f32,
        view_size_px: [u32; 2],
        scale: f32,
    ) -> Result<(), PlaytestError> {
        self.pointer_leased(player, view, phase, x_px, y_px, view_size_px, scale, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pointer_leased(
        &mut self,
        player: Player,
        view: ViewId,
        phase: PointerPhase,
        x_px: f32,
        y_px: f32,
        view_size_px: [u32; 2],
        scale: f32,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        let ptr = make_pointer(view, phase, x_px, y_px, view_size_px, scale)?;
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player,
            kind: InputKind::Pointer(ptr),
        })?;
        match phase {
            PointerPhase::Down => {
                self.active_pointers.insert(
                    (player.0, view.0),
                    ActivePointer {
                        pos_px: [x_px, y_px],
                        view_size_px,
                        scale,
                    },
                );
                self.record_pointer_hold(player, gid.as_deref(), view);
            }
            PointerPhase::Move => {
                if let Some(ap) = self.active_pointers.get_mut(&(player.0, view.0)) {
                    ap.pos_px = [x_px, y_px];
                    ap.view_size_px = view_size_px;
                    ap.scale = scale;
                }
            }
            PointerPhase::Up | PointerPhase::Cancel => {
                self.active_pointers.remove(&(player.0, view.0));
                self.release_pointer_hold(player, view);
                self.finish_self_completing_gesture(player, gid.as_deref());
            }
        }
        Ok(())
    }

    /// Clicks the visible screen pixel of `target` from the attached [`LookProvider`],
    /// refusing absent, offscreen, zero-extent, or `IdBuffer`-occluded owners.
    pub fn click_owner(
        &mut self,
        player: Player,
        target: &Owner,
        view: ViewId,
        hold_ticks: u64,
    ) -> Result<[f32; 2], PlaytestError> {
        self.click_owner_leased(player, target, view, hold_ticks, None)
    }

    pub fn click_owner_leased(
        &mut self,
        player: Player,
        target: &Owner,
        view: ViewId,
        hold_ticks: u64,
        gesture_id: Option<&str>,
    ) -> Result<[f32; 2], PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        if hold_ticks == 0 || hold_ticks > self.max_step_budget {
            return Err(PlaytestError::BudgetExceeded {
                requested: hold_ticks,
                limit: self.max_step_budget,
            });
        }
        let snap = self.snapshot_looks(view)?;
        let Some(info) = crate::actionability::resolve_owner_actionability(&snap, target) else {
            return Err(PlaytestError::OwnerNotVisible(format!("{target:?}")));
        };
        if info.occluded {
            return Err(PlaytestError::OwnerOccluded {
                occluders: info.occluded_by,
            });
        }
        let pt = info
            .action_point_px
            .ok_or_else(|| PlaytestError::OwnerNotVisible(format!("{target:?} clipped empty")))?;
        self.enqueue_click(
            player,
            view,
            pt,
            snap.view_size_px,
            snap.view_scale,
            hold_ticks,
        )?;
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(pt)
    }

    fn enqueue_click(
        &mut self,
        player: Player,
        view: ViewId,
        pt: [f32; 2],
        view_size_px: [u32; 2],
        scale: f32,
        hold_ticks: u64,
    ) -> Result<(), PlaytestError> {
        let down = make_pointer(view, PointerPhase::Down, pt[0], pt[1], view_size_px, scale)?;
        let up = make_pointer(view, PointerPhase::Up, pt[0], pt[1], view_size_px, scale)?;
        let now = self.sim.tick();
        self.admit_events(vec![
            InputEvent {
                at: now,
                player,
                kind: InputKind::Pointer(down),
            },
            InputEvent {
                at: Tick(now.0.saturating_add(hold_ticks)),
                player,
                kind: InputKind::Pointer(up),
            },
        ])
    }

    /// Enqueues a deterministic linear pointer drag across `steps` ticks (`Down`, `Move`s, `Up`).
    #[allow(clippy::too_many_arguments)]
    pub fn drag(
        &mut self,
        player: Player,
        view: ViewId,
        from_px: [f32; 2],
        to_px: [f32; 2],
        steps: u64,
        view_size_px: [u32; 2],
        scale: f32,
    ) -> Result<(), PlaytestError> {
        self.drag_leased(
            player,
            view,
            from_px,
            to_px,
            steps,
            view_size_px,
            scale,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn drag_leased(
        &mut self,
        player: Player,
        view: ViewId,
        from_px: [f32; 2],
        to_px: [f32; 2],
        steps: u64,
        view_size_px: [u32; 2],
        scale: f32,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        if steps == 0 || steps > self.max_step_budget {
            return Err(PlaytestError::BudgetExceeded {
                requested: steps,
                limit: self.max_step_budget,
            });
        }
        let down = make_pointer(
            view,
            PointerPhase::Down,
            from_px[0],
            from_px[1],
            view_size_px,
            scale,
        )?;
        let up = make_pointer(
            view,
            PointerPhase::Up,
            to_px[0],
            to_px[1],
            view_size_px,
            scale,
        )?;
        let now = self.sim.tick();
        let mut events = Vec::with_capacity((steps as usize).saturating_add(1));
        events.push(InputEvent {
            at: now,
            player,
            kind: InputKind::Pointer(down),
        });
        for i in 1..steps {
            let t = (i as f64) / (steps as f64);
            let x =
                (f64::from(from_px[0]) + (f64::from(to_px[0]) - f64::from(from_px[0])) * t) as f32;
            let y =
                (f64::from(from_px[1]) + (f64::from(to_px[1]) - f64::from(from_px[1])) * t) as f32;
            let mv = make_pointer(view, PointerPhase::Move, x, y, view_size_px, scale)?;
            events.push(InputEvent {
                at: Tick(now.0.saturating_add(i)),
                player,
                kind: InputKind::Pointer(mv),
            });
        }
        events.push(InputEvent {
            at: Tick(now.0.saturating_add(steps)),
            player,
            kind: InputKind::Pointer(up),
        });
        self.admit_events(events)?;
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(())
    }

    pub fn message(
        &mut self,
        player: Player,
        topic: impl Into<String>,
        payload: Vec<u8>,
    ) -> Result<(), PlaytestError> {
        self.message_leased(player, topic, payload, None)
    }

    pub fn message_leased(
        &mut self,
        player: Player,
        topic: impl Into<String>,
        payload: Vec<u8>,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player,
            kind: InputKind::Message(Inbound {
                topic: topic.into(),
                payload,
            }),
        })?;
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(())
    }

    /// Updates the game's `Args` deterministically (including its declared `pause` field).
    pub fn set_args(&mut self, args: &G::Args) -> Result<(), PlaytestError> {
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player: Player(0),
            kind: InputKind::Arguments(data::encode(args)),
        })
    }

    /// Captures an O(1) CoW [`Checkpoint`] alongside adapter, settings, and input-log prefix.
    pub fn save_checkpoint(&mut self, name: impl Into<String>) -> Result<Tick, PlaytestError> {
        let name = name.into();
        if self.checkpoints.get(&name).is_none() && self.checkpoints.len() >= self.max_checkpoints {
            return Err(PlaytestError::CheckpointLimitReached {
                limit: self.max_checkpoints,
            });
        }
        let tick = self.sim.tick();
        let slot = CheckpointSlot {
            checkpoint: self.sim.checkpoint(),
            adapter: self.adapter.clone(),
            settings: self.settings,
            input_log_len: self.input_log.len(),
            total_ticks_run: self.total_ticks_run,
            active_pointers: self.active_pointers.clone(),
            active_gestures: self.active_gestures.clone(),
            retired_gestures: self.retired_gestures.clone(),
        };
        self.checkpoints.insert(name, slot);
        Ok(tick)
    }

    /// Restores a saved O(1) CoW checkpoint (reusable across multiple branches).
    pub fn restore_checkpoint(&mut self, name: &str) -> Result<Tick, PlaytestError> {
        let Some(slot) = self.checkpoints.get(&name.to_string()) else {
            return Err(PlaytestError::UnknownCheckpoint(name.to_string()));
        };
        self.sim = slot.checkpoint.open();
        self.delivery = Delivery::new(self.sim.lifetime());
        #[cfg(debug_assertions)]
        let skip_trunc = self.seed_skip_log_truncate;
        #[cfg(not(debug_assertions))]
        let skip_trunc = false;
        if !skip_trunc {
            self.input_log.truncate(slot.input_log_len);
        }
        self.adapter = slot.adapter.clone();
        self.settings = slot.settings;
        self.total_ticks_run = slot.total_ticks_run;
        self.active_pointers = slot.active_pointers.clone();
        self.active_gestures = slot.active_gestures.clone();
        self.retired_gestures = slot.retired_gestures.clone();
        self.events_ring.clear();
        self.dropped_events = 0;
        self.last_observed_facts = None;
        self.looks_need_reset = true;
        self.looks_dirty = true;
        Ok(self.sim.tick())
    }

    /// Returns a fresh O(1) CoW [`Checkpoint`] directly usable with `shrink_schedule`.
    pub fn export_checkpoint(&mut self) -> Checkpoint {
        self.sim.checkpoint()
    }

    /// Exports canonical bytes wire-compatible with `exact_game_scenario::drive::<G>(&bytes)`.
    pub fn export_drive_bytes(&self) -> Result<Vec<u8>, PlaytestError> {
        if self.sim.is_paused() {
            return Err(PlaytestError::PausedWorldCannotExportDrive {
                tick: self.sim.tick(),
            });
        }
        let drive = RecordedDrive {
            arguments: self.args_bytes.clone(),
            seed: self.seed,
            identity: self.identity,
            inputs: self.input_log.clone(),
            pins: vec![RecordedPin {
                tick: self.sim.tick(),
                input_cursor: self.input_log.len() as u64,
            }],
        };
        Ok(data::encode(&drive))
    }

    pub(crate) fn snapshot_looks(&mut self, view: ViewId) -> Result<LookSnapshot, PlaytestError> {
        let Some(provider) = self.look_provider.as_mut() else {
            return Err(PlaytestError::NoLookProvider);
        };
        if self.looks_need_reset {
            provider.on_reset(&mut self.sim, &self.settings);
            self.looks_need_reset = false;
            self.looks_dirty = false;
        } else if self.looks_dirty {
            provider.on_sync(&mut self.sim, &self.settings);
            self.looks_dirty = false;
        }
        provider
            .snapshot(&self.sim, view)
            .ok_or_else(|| PlaytestError::OwnerNotVisible(format!("view {} unavailable", view.0)))
    }

    /// Materializes only the channels requested in `mask`.
    pub fn observe(&mut self, mask: ObserveMask, filter: &LookFilter, view: ViewId) -> Observation {
        let tick = self.sim.tick();
        let mut held_actions = Vec::new();
        for ev in self.sim.holding() {
            if let InputKind::Pressed(action) = ev.kind {
                let entry = (ev.player.0, action);
                if !held_actions.contains(&entry) {
                    held_actions.push(entry);
                }
            }
        }
        shared_sort_by(&mut held_actions, |a, b| a.cmp(b));
        let checkpoints: Vec<String> = self.checkpoints.iter().map(|(k, _)| k.clone()).collect();

        let need_facts =
            mask.contains(ObserveMask::FACTS) || mask.contains(ObserveMask::FACTS_DELTA);
        let mut facts_map = OrderedMap::new();
        if need_facts {
            self.adapter
                .observe_facts(&self.sim.world(), &mut facts_map);
        }
        let facts = if mask.contains(ObserveMask::FACTS) {
            Some(
                facts_map
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            )
        } else {
            None
        };
        let facts_delta = if mask.contains(ObserveMask::FACTS_DELTA) {
            let delta = compute_facts_delta(self.last_observed_facts.as_ref(), &facts_map);
            self.last_observed_facts = Some((tick, facts_map));
            Some(delta)
        } else {
            None
        };

        let (events, dropped_events) = if mask.contains(ObserveMask::EVENTS) {
            let evs = std::mem::take(&mut self.events_ring);
            let dropped = self.dropped_events;
            self.dropped_events = 0;
            (Some(evs), dropped)
        } else {
            (None, self.dropped_events)
        };

        let looks = if mask.contains(ObserveMask::LOOKS) {
            self.snapshot_looks(view).ok().map(|mut snap| {
                if let Some(ref want) = filter.owner {
                    snap.seen.retain(|s| &s.owner == want);
                }
                if filter.overlay_only {
                    snap.seen.retain(|s| s.overlay);
                }
                if let Some(max) = filter.max_entries {
                    snap.seen.truncate(max);
                }
                snap
            })
        } else {
            None
        };

        let audio = if mask.contains(ObserveMask::AUDIO) {
            self.audio_probe.as_mut().and_then(|p| p.drain_summary())
        } else {
            None
        };

        let screenshot_png = if mask.contains(ObserveMask::SCREENSHOT) {
            self.frame_capture
                .as_mut()
                .and_then(|c| c.capture_png(&self.sim, view).ok())
        } else {
            None
        };

        let active_gestures: Vec<(u8, String)> = self
            .active_gestures
            .iter()
            .map(|(p, g)| (*p, g.id.clone()))
            .collect();
        let active_pointers: Vec<(u8, u32)> = self.active_pointers.keys().copied().collect();
        Observation {
            tick,
            paused: self.sim.is_paused(),
            world_hash: self.sim.hash(),
            total_ticks_run: self.total_ticks_run,
            held_actions,
            active_gestures,
            active_pointers,
            checkpoints,
            facts,
            facts_delta,
            events,
            dropped_events,
            looks,
            audio,
            screenshot_png,
        }
    }
}

pub(crate) fn make_pointer(
    view: ViewId,
    phase: PointerPhase,
    x_px: f32,
    y_px: f32,
    view_size_px: [u32; 2],
    scale: f32,
) -> Result<Pointer, PlaytestError> {
    if !x_px.is_finite() || !y_px.is_finite() {
        return Err(PlaytestError::NonFiniteInput("pointer"));
    }
    if !scale.is_finite() || scale <= 0.0 {
        return Err(PlaytestError::InvalidScale(format!(
            "scale {scale} must be finite and > 0"
        )));
    }
    let scale64 = f64::from(scale);
    let sx = (f64::from(x_px) / scale64 * 64.0).round();
    let sy = (f64::from(y_px) / scale64 * 64.0).round();
    if sx < f64::from(i32::MIN)
        || sx > f64::from(i32::MAX)
        || sy < f64::from(i32::MIN)
        || sy > f64::from(i32::MAX)
    {
        return Err(PlaytestError::InvalidCoordinate(format!(
            "pointer ({x_px}, {y_px}) exceeds i32 1/64-pt range"
        )));
    }
    let vw = (f64::from(view_size_px[0]) / scale64 * 64.0).round();
    let vh = (f64::from(view_size_px[1]) / scale64 * 64.0).round();
    if !(0.0..=f64::from(u32::MAX)).contains(&vw) || !(0.0..=f64::from(u32::MAX)).contains(&vh) {
        return Err(PlaytestError::InvalidCoordinate(format!(
            "view_size {:?} exceeds u32 1/64-pt range",
            view_size_px
        )));
    }
    Ok(Pointer {
        position: [sx as i32, sy as i32],
        view_size: [vw as u32, vh as u32],
        view: view.0,
        phase,
        ray: None,
    })
}

fn eval_threshold(
    facts: Option<&OrderedMap<String, FactValue>>,
    key: &str,
    cmp: Cmp,
    target: &FactValue,
) -> Option<StopReason> {
    let actual = facts?.get(&key.to_string())?;
    let matched = match (actual, target) {
        (FactValue::Int(a), FactValue::Int(b)) => cmp.matches(*a, *b),
        (FactValue::Milli(a), FactValue::Milli(b)) => cmp.matches(*a, *b),
        _ => false,
    };
    matched.then(|| StopReason::FactThreshold {
        key: key.to_string(),
        value: actual.clone(),
    })
}

fn eval_level_stop(
    stop: &StopOn,
    paused: bool,
    facts: Option<&OrderedMap<String, FactValue>>,
) -> Option<StopReason> {
    match stop {
        StopOn::PausedIs(want) if paused == *want => Some(StopReason::PausedBecame(*want)),
        StopOn::FactThreshold { key, cmp, value } => eval_threshold(facts, key, *cmp, value),
        StopOn::Any(list) => list.iter().find_map(|s| eval_level_stop(s, paused, facts)),
        _ => None,
    }
}

fn eval_post_tick_stop(
    stop: &StopOn,
    stepped: u64,
    tick: Tick,
    paused: bool,
    tick_events: &[String],
    baseline: Option<&OrderedMap<String, FactValue>>,
    facts_now: Option<&OrderedMap<String, FactValue>>,
) -> Option<StopReason> {
    match stop {
        StopOn::Ticks(n) if stepped >= *n => Some(StopReason::CompletedSteps),
        StopOn::Event(want) if tick_events.iter().any(|e| e == want) => Some(StopReason::Event {
            name: want.clone(),
            tick,
        }),
        StopOn::PausedIs(want) if paused == *want => Some(StopReason::PausedBecame(*want)),
        StopOn::FactChanged(key) => {
            let k = key.to_string();
            let before = baseline.and_then(|m| m.get(&k)).cloned();
            let after = facts_now.and_then(|m| m.get(&k)).cloned();
            (before != after).then_some(StopReason::FactChanged {
                key: k,
                before,
                after,
            })
        }
        StopOn::FactThreshold { key, cmp, value } => eval_threshold(facts_now, key, *cmp, value),
        StopOn::Any(list) => list.iter().find_map(|s| {
            eval_post_tick_stop(s, stepped, tick, paused, tick_events, baseline, facts_now)
        }),
        _ => None,
    }
}

fn compute_facts_delta(
    prev: Option<&(Tick, OrderedMap<String, FactValue>)>,
    now: &OrderedMap<String, FactValue>,
) -> FactsDelta {
    let mut added = Vec::new();
    let mut changed = Vec::new();
    let mut removed = Vec::new();
    let since_tick = prev.map(|(t, _)| *t);
    match prev {
        None => {
            for (k, v) in now.iter() {
                added.push((k.clone(), v.clone()));
            }
        }
        Some((_, old)) => {
            for (k, v) in now.iter() {
                match old.get(k) {
                    None => added.push((k.clone(), v.clone())),
                    Some(ov) if ov != v => changed.push((k.clone(), ov.clone(), v.clone())),
                    _ => {}
                }
            }
            for (k, _) in old.iter() {
                if now.get(k).is_none() {
                    removed.push(k.clone());
                }
            }
        }
    }
    FactsDelta {
        since_tick,
        added,
        changed,
        removed,
    }
}
