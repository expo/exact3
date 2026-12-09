//! Development instruments of a hosted world: the tick observer (N14) and, in
//! a debug build, its work counters and the seeded faults its checks refuse.

use crate::{refusal, session_refusal, HostedWorld};
use exact_game_host::{Level, Refusal, RenderScale};
use exact_game_replay::{Error as ReplayError, History};
use exact_game_session::{
    core::{data::refusal::Fragment, InputEvent, Sim},
    Session, Tape,
};
use std::collections::VecDeque;
#[cfg(debug_assertions)]
use {
    exact_game_host::Occupancy,
    std::{cell::Cell, rc::Rc},
};

/// A completed tick. Index 1 is the first tick of a fresh world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TickSample {
    pub tick_index: u64,
    pub duration_ns: u64,
    pub hash: Option<u64>,
}

/// What the observer and the frame did: each named request the observer
/// looked at, and each frame encoded.
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkCounters {
    pub observer_visits: u64,
    pub frame_encodes: u64,
}

struct Observer {
    named: std::vec::IntoIter<u64>,
    report: Box<dyn FnMut(TickSample)>,
}

/// Bounded capacity of [`FrameTimingLog`] (`LLP 1226.003 D2`).
pub const MAX_TIMING_SAMPLES: usize = 1024;

/// Per-frame GPU/pacing telemetry kept strictly separate from deterministic simulation
/// `Capsule` traces (`LLP 1226.003 D2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameTimingSample {
    pub frame_index: u64,
    pub frame_ns: u64,
    pub ticks_run: u32,
    pub present_skipped: bool,
    pub render_scale: RenderScale,
    pub memory_pressure: Level,
    pub thermal_pressure: Level,
}

/// Bounded ring of per-frame pacing & pressure samples (`MAX_TIMING_SAMPLES = 1024`).
#[derive(Clone, Debug, Default)]
pub struct FrameTimingLog {
    samples: VecDeque<FrameTimingSample>,
    total_recorded: u64,
    dropped: u64,
}

impl FrameTimingLog {
    pub fn push(&mut self, sample: FrameTimingSample) {
        if self.samples.len() >= MAX_TIMING_SAMPLES {
            self.samples.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.samples.push_back(sample);
        self.total_recorded = self.total_recorded.saturating_add(1);
    }

    pub fn samples(&self) -> &VecDeque<FrameTimingSample> {
        &self.samples
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn total_recorded(&self) -> u64 {
        self.total_recorded
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }
}

/// Canonical `exact_game_replay::History` joined to `Session::tape` (`P11`).
struct TapedHistory(History);

impl Tape for TapedHistory {
    fn input(&mut self, sim: &mut Sim, event: InputEvent) -> Result<(), Fragment> {
        self.0.input(sim, event).map_err(ReplayError::into_fragment)
    }

    fn before(&mut self, sim: &mut Sim) -> Result<(), Fragment> {
        self.0.before(sim).map_err(ReplayError::into_fragment)
    }

    fn after(&mut self, sim: &mut Sim) -> Result<(), Fragment> {
        self.0.after(sim).map_err(ReplayError::into_fragment)
    }

    fn detach(&mut self, sim: Option<&Sim>) {
        self.0.detach(sim);
    }

    fn attach(&mut self, sim: &Sim) -> Result<(), Fragment> {
        self.0.attach(sim).map_err(ReplayError::into_fragment)
    }
}

pub(super) struct Dev {
    observer: Option<Observer>,
    pub(super) timing: FrameTimingLog,
    pub(super) memory_pressure: Level,
    pub(super) thermal_pressure: Level,
    pub(super) last_present_skipped: bool,
    pub(super) tape_enabled: bool,
    #[cfg(debug_assertions)]
    work: Option<Rc<Cell<WorkCounters>>>,
    #[cfg(debug_assertions)]
    linear_skip: bool,
    #[cfg(debug_assertions)]
    occupancy_fault: bool,
    #[cfg(debug_assertions)]
    restored: usize,
}

impl Default for Dev {
    fn default() -> Self {
        Self {
            observer: None,
            timing: FrameTimingLog::default(),
            memory_pressure: Level::Nominal,
            thermal_pressure: Level::Nominal,
            last_present_skipped: false,
            tape_enabled: false,
            #[cfg(debug_assertions)]
            work: None,
            #[cfg(debug_assertions)]
            linear_skip: false,
            #[cfg(debug_assertions)]
            occupancy_fault: false,
            #[cfg(debug_assertions)]
            restored: 0,
        }
    }
}

impl HostedWorld {
    /// Observe each individual tick and hash the state only at the named indices.
    pub fn observe(
        &mut self,
        ticks: impl IntoIterator<Item = u64>,
        report: impl FnMut(TickSample) + 'static,
    ) {
        let mut ticks: Vec<_> = ticks.into_iter().collect();
        ticks.sort_unstable();
        ticks.dedup();
        self.dev.observer = Some(Observer {
            named: ticks.into_iter(),
            report: Box::new(report),
        });
    }

    /// Count, into `counters`, the observer's visits and the frames encoded.
    #[cfg(debug_assertions)]
    pub fn observe_work(&mut self, counters: Rc<Cell<WorkCounters>>) {
        self.dev.work = Some(counters);
    }

    /// Seeds an observer that steps over skipped requests one at a time, which
    /// the bound on its visits refuses.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn seed_linear_observer_history(&mut self) {
        self.dev.linear_skip = true;
    }

    /// Seeds a frame that keeps counting a restored save's inputs after they ran.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn seed_restored_occupancy_fault(&mut self) {
        self.dev.occupancy_fault = true;
    }

    /// Enables opt-in canonical `exact_game_replay::Capsule` recording through
    /// existing [`Session::tape`] (`LLP 1226.003 D2`, `P11`, 0 B without `dev-observer`).
    pub fn with_tape_recorder(mut self) -> Result<Self, Refusal> {
        self.enable_tape_recorder()?;
        Ok(self)
    }

    /// Installs an [`exact_game_replay::History`] recorder onto [`Session::tape`].
    pub fn enable_tape_recorder(&mut self) -> Result<(), Refusal> {
        self.session
            .tape(|sim| {
                let history = History::start(sim, None).map_err(ReplayError::into_fragment)?;
                Ok(Box::new(TapedHistory(history)) as Box<dyn Tape>)
            })
            .map_err(session_refusal)?;
        self.dev.tape_enabled = true;
        Ok(())
    }

    /// Exports canonical `exact_game_replay::Capsule` bytes captured via [`Session::tape`],
    /// then re-attaches the tape so live recording continues uninterrupted (`LLP 1226.003 D2`).
    pub fn export_capsule(&mut self) -> Result<Vec<u8>, Refusal> {
        if !self.dev.tape_enabled {
            return Err(refusal(
                "no tape recorder installed; call with_tape_recorder or enable_tape_recorder first",
            ));
        }
        let Some(tape) = self.session.untape() else {
            self.dev.tape_enabled = false;
            return Err(refusal("tape recorder was already detached"));
        };
        let mut taped = (tape as Box<dyn std::any::Any>)
            .downcast::<TapedHistory>()
            .map_err(|_| refusal("active session tape is not a HostedWorld capsule recorder"))?;
        let encoded = taped
            .0
            .capsule()
            .map_err(|e| refusal(&format!("export capsule failed: {:?}", e.refusal())))?
            .encode();
        // Re-attach the same History so subsequent ticks continue recording seamlessly.
        let reattach_res = self.session.tape(|sim| {
            taped.attach(sim)?;
            Ok(taped as Box<dyn Tape>)
        });
        if let Err(err) = reattach_res {
            self.dev.tape_enabled = false;
            return Err(session_refusal(err));
        }
        Ok(encoded)
    }

    /// Read-only view of the separate bounded [`FrameTimingLog`] ring (`LLP 1226.003 D2`).
    pub fn frame_timing_log(&self) -> &FrameTimingLog {
        &self.dev.timing
    }

    /// Mutable access to clear or inspect [`FrameTimingLog`].
    pub fn frame_timing_log_mut(&mut self) -> &mut FrameTimingLog {
        &mut self.dev.timing
    }
}

impl Dev {
    /// Runs one tick, timing its simulation step when a tick is observed.
    pub(super) fn advance(&self, session: &mut Session) -> Result<Option<u64>, Refusal> {
        if self.observer.is_some() {
            return Ok(Some(session.advance_timed(1).map_err(session_refusal)?));
        }
        session.advance(1).map_err(session_refusal)?;
        Ok(None)
    }

    /// Reports a completed tick timed by `advance`. Its next request is looked
    /// at once; requests a cold restore skipped are found by binary search.
    #[inline(never)]
    pub(super) fn observe(
        &mut self,
        session: &mut Session,
        duration_ns: Option<u64>,
    ) -> Result<(), Refusal> {
        let (Some(observer), Some(duration_ns)) = (self.observer.as_mut(), duration_ns) else {
            return Ok(());
        };
        let tick_index = session
            .next_tick()
            .expect("a completed tick has a live world")
            .0;
        let mut visits = 1;
        let named = observer.named.as_slice();
        if named.first().is_some_and(|&tick| tick < tick_index) {
            let mut skipped = |tick: &u64| {
                visits += 1;
                *tick < tick_index
            };
            #[cfg(debug_assertions)]
            let skip = match self.linear_skip {
                true => named.iter().take_while(|tick| skipped(tick)).count(),
                false => named.partition_point(&mut skipped),
            };
            #[cfg(not(debug_assertions))]
            let skip = named.partition_point(&mut skipped);
            observer.named.nth(skip - 1);
        }
        #[cfg(debug_assertions)]
        count(&self.work, |counts| counts.observer_visits += visits);
        #[cfg(not(debug_assertions))]
        let _ = visits;
        let hash = if observer.named.as_slice().first() == Some(&tick_index) {
            observer.named.next();
            Some(session.hash().map_err(session_refusal)?)
        } else {
            None
        };
        (observer.report)(TickSample {
            tick_index,
            duration_ns,
            hash,
        });
        Ok(())
    }

    #[cfg(debug_assertions)]
    pub(super) fn encoded(&self) {
        count(&self.work, |counts| counts.frame_encodes += 1);
    }

    #[cfg(debug_assertions)]
    pub(super) fn restored(&mut self, entries: usize) {
        self.restored = entries;
    }

    /// The seeded fault adds a restored save's inputs to every report after
    /// they ran; otherwise the first frame that runs a tick forgets them.
    #[cfg(debug_assertions)]
    pub(super) fn report(&mut self, ticks: u64, occupancy: &mut Occupancy) {
        if ticks == 0 {
            return;
        }
        if self.occupancy_fault && self.restored > 0 {
            occupancy.entries = occupancy.entries.saturating_add(self.restored);
        } else {
            self.restored = 0;
        }
    }
}

#[cfg(debug_assertions)]
fn count(work: &Option<Rc<Cell<WorkCounters>>>, add: impl FnOnce(&mut WorkCounters)) {
    if let Some(cell) = work {
        let mut counts = cell.get();
        add(&mut counts);
        cell.set(counts);
    }
}

impl Dev {
    pub(super) fn record_frame(
        &mut self,
        frame_ns: u64,
        ticks_run: u32,
        render_scale: RenderScale,
    ) {
        let frame_index = self.timing.total_recorded();
        let present_skipped = std::mem::take(&mut self.last_present_skipped);
        self.timing.push(FrameTimingSample {
            frame_index,
            frame_ns,
            ticks_run,
            present_skipped,
            render_scale,
            memory_pressure: self.memory_pressure,
            thermal_pressure: self.thermal_pressure,
        });
    }
}
