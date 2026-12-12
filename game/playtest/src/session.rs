mod input;
mod observe;

pub(crate) use input::make_pointer;
use observe::{eval_level_stop, eval_post_tick_stop};

use crate::types::{
    AdvanceOutcome, AudioProbe, FactValue, FrameCapture, LookProvider, PlaytestAdapter,
    PlaytestError, RecordedDrive, RecordedInput, RecordedPin, StopOn, StopReason,
    DEFAULT_MAX_STEP_BUDGET, MAX_CHECKPOINTS, MAX_EVENTS_RETAINED,
};
use exact_game_core::{
    data, Checkpoint, Delivery, Game, Identity, InputEvent, Player, Policy, Settings, Sim, Tick,
};
use exact_game_data::OrderedMap;
use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;
use std::rc::Rc;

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

/// A checkpoint shares the log through the last admitted batch. The next
/// write starts a new segment only if a checkpoint still holds the tail.
#[derive(Default)]
pub(crate) struct InputLog {
    previous: Option<Rc<Self>>,
    inputs: Vec<RecordedInput>,
}

impl InputLog {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &RecordedInput> {
        let segments: Vec<_> =
            std::iter::successors(Some(self), |log| log.previous.as_deref()).collect();
        segments.into_iter().rev().flat_map(|log| &log.inputs)
    }
}

impl Drop for InputLog {
    fn drop(&mut self) {
        // Replacing a checkpoint every tick can leave a long chain. Release
        // its unshared segments without recursing through the whole history.
        while let Some(mut log) = self.previous.take().and_then(Rc::into_inner) {
            self.previous = log.previous.take();
        }
    }
}

struct CheckpointSlot<A> {
    checkpoint: Checkpoint,
    pub(crate) adapter: A,
    settings: Settings,
    input_log: Rc<InputLog>,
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
    pub(crate) input_log: Rc<InputLog>,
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
            input_log: Rc::default(),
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
        let enqueue = self.sim.tick();
        #[cfg_attr(not(test), allow(clippy::unused_enumerate_index))]
        for (_idx, event) in events.iter().enumerate() {
            #[cfg(test)]
            if self.seed_fail_admit_at == Some(_idx) {
                self.seed_fail_admit_at = None;
                let _ = self.sim.restore(&cp);
                self.looks_dirty = true;
                return Err(PlaytestError::InputRefused(format!(
                    "seeded mid-sequence admit refusal at event {_idx}"
                )));
            }
            if let Err(e) = self.sim.input(event.clone()) {
                let _ = self.sim.restore(&cp);
                self.looks_dirty = true;
                return Err(PlaytestError::InputRefused(format!("{e:?}")));
            }
        }
        let inputs = events
            .into_iter()
            .map(|event| RecordedInput { enqueue, event });
        if let Some(log) = Rc::get_mut(&mut self.input_log) {
            log.inputs.extend(inputs);
        } else {
            self.input_log = Rc::new(InputLog {
                previous: Some(self.input_log.clone()),
                inputs: inputs.collect(),
            });
        }
        Ok(())
    }

    fn admit_event(&mut self, event: InputEvent) -> Result<(), PlaytestError> {
        self.admit_events(vec![event])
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
            input_log: self.input_log.clone(),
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
            self.input_log = slot.input_log.clone();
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
        let inputs: Vec<_> = self.input_log.iter().cloned().collect();
        let drive = RecordedDrive {
            arguments: self.args_bytes.clone(),
            seed: self.seed,
            identity: self.identity,
            pins: vec![RecordedPin {
                tick: self.sim.tick(),
                input_cursor: inputs.len() as u64,
            }],
            inputs,
        };
        Ok(data::encode(&drive))
    }
}
