#[cfg(not(target_arch = "wasm32"))]
use crate::panicked;
#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
use crate::reload;
use crate::{devices, refusal, report, Clock, Refusal, Renderer, Seed, Session, ViewStorage};
use exact_game_core::{InputEvent, ViewId};
use exact_game_render_core::LookReport;
use exact_gpu_device::Frame;
#[cfg(not(target_arch = "wasm32"))]
use std::panic::{catch_unwind, AssertUnwindSafe};

/// What one reading of a live clock did: the ticks it ran, the phase to draw at,
/// and whether a view wants that frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    pub ticks: u64,
    pub phase: f32,
    pub draw: bool,
}

impl<V: ViewStorage> Session<V> {
    /// Reconciles a restored world with the device rules, if they are installed.
    pub(crate) fn follow(&mut self, turn: devices::DeviceTurn) -> Result<(), Refusal> {
        self.run_resume()?;
        match self.restored {
            Some(restored) if !self.seeded(Seed::RestoreCallsNobody) => restored(self, turn),
            _ => Ok(()),
        }
    }

    fn run_resume(&mut self) -> Result<(), Refusal> {
        match self.resume.take() {
            Some((resume, held)) => resume(self, held),
            None => Ok(()),
        }
    }

    pub(crate) fn run_resume_before_input(&mut self) -> Result<(), Refusal> {
        #[cfg(debug_assertions)]
        if self.seeded(Seed::LiveResumeAtTick) {
            return Ok(());
        }
        self.run_resume()
    }

    #[cfg(debug_assertions)]
    fn release_at_tick(&mut self, _: Vec<InputEvent>) -> Result<(), Refusal> {
        let held = self.sim.as_ref().expect("checked ready").holding();
        self.release_saved(held)
    }

    fn release_saved(&mut self, held: Vec<InputEvent>) -> Result<(), Refusal> {
        if self.seeded(Seed::LiveResumeDoesNothing) {
            return Ok(());
        }
        let at = self.sim.as_ref().expect("checked ready").tick();
        for event in held {
            use exact_game_core::InputKind as K;
            let kind = match event.kind {
                K::Pressed(name) | K::Released(name) => K::Released(name),
                K::Axis(name, _) => K::Axis(name, [0.0; 2]),
                other => match other.cancelled_pointer() {
                    Some(cancel) => cancel,
                    None => continue,
                },
            };
            self.queue(InputEvent {
                at,
                player: event.player,
                kind,
            })?;
        }
        self.nudged = true;
        Ok(())
    }

    /// Starts a live host from a loaded save. It queues releases for the save's
    /// held controls before later input.
    pub fn resume_live(&mut self) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            if let Some(rules) = s.restored {
                return rules(s, devices::DeviceTurn::Replace);
            }
            let held = s.sim.as_ref().expect("checked ready").holding();
            #[cfg(debug_assertions)]
            if s.seeded(Seed::LiveResumeAtTick) {
                s.resume = Some((Self::release_at_tick, vec![]));
                return Ok(());
            }
            s.resume = Some((Self::release_saved, held));
            Ok(())
        })
    }

    /// Reads the live clock at `now` (time since any fixed start) and runs the ticks
    /// due. The host draws at the turn's phase if it says so, then asks to `rest`.
    #[inline]
    pub fn live(&mut self, now: u64) -> Result<Turn, Refusal> {
        call!(self, |s| {
            s.ready()?;
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            if s.staged {
                return Err(reload::staged_advance_refused());
            }
            // While `start` arrives, a turn writes a step of it and runs no tick.
            let arriving = s.arriving;
            let (ticks, phase) = match arriving {
                true => (0, 1.0),
                false => s.clock.due(now),
            };
            if ticks > 0 || arriving {
                s.advance_by(ticks)?;
            }
            let draw = s.wanting();
            Ok(Turn {
                ticks,
                phase: s.clock.presentation_phase(phase),
                draw,
            })
        })
    }

    /// Reads the live clock at `now` nanoseconds without advancing ticks yet,
    /// returning `(ticks_due, phase, arriving)` and stepping arrival when active.
    #[inline]
    pub fn live_due(&mut self, now: u64) -> Result<(u64, f32, bool), Refusal> {
        call!(self, |s| {
            s.ready()?;
            if s.arriving {
                s.advance_by(0)?;
                return Ok((0, 1.0, true));
            }
            let (ticks, phase) = s.clock.due(now);
            Ok((ticks, phase, false))
        })
    }

    /// Completes a live turn after per-tick advancement with clock `phase`.
    #[inline]
    pub fn live_turn(&mut self, ticks: u64, phase: f32) -> Result<Turn, Refusal> {
        call!(self, |s| {
            s.ready()?;
            Ok(Turn {
                ticks,
                phase: s.clock.presentation_phase(phase),
                draw: s.wanting(),
            })
        })
    }

    /// Rests the live clock unless something moves: a frame is `owed` (drawn and
    /// not shown), an input waits for its tick, or a view wants a frame. At rest
    /// the time until the next reading is not played. Returns whether it rests.
    #[inline]
    pub fn rest(&mut self, owed: bool) -> bool {
        let moving = owed || self.nudged || self.wants();
        let resting = self.clock.rest(moving);
        if resting {
            if let Some(slots) = self
                .view_slots
                .indexed_mut()
                .and_then(|index| index.0.as_mut())
            {
                slots.settle(self.renderer.as_ref().map(Renderer::view_epoch));
            }
        }
        resting
    }

    /// Whether an input, or the start, waits for a tick to run.
    pub fn nudged(&self) -> bool {
        self.nudged
    }

    /// The live clock, which only `live` reads.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Wakes the live clock: it does not rest until a tick runs.
    #[inline]
    pub fn wake(&mut self) {
        self.nudged = true;
    }

    /// Suspends wall-time sampling. The next reading resumes at the same tick and
    /// phase, regardless of how much time elapsed between readings.
    #[inline]
    pub fn stop(&mut self) {
        self.clock.suspend();
    }

    /// Predictions for the current device generation. No frame is consumed.
    pub fn pipeline_hints(&mut self, producer: &str, first: &str) -> Result<Frame, Refusal> {
        call!(self, |s| {
            s.ready()?;
            let renderer = s.renderer.as_ref().expect("checked ready");
            Ok(renderer.pipeline_hints(producer, first))
        })
    }

    /// The frame that draws view `id` at `phase` between the last two ticks, after
    /// what was made or retired since the last frame (its first `made` commands),
    /// for one submission; a refusal changes nothing.
    #[inline]
    pub fn frame(&mut self, id: ViewId, phase: f32) -> Result<(Frame, usize), Refusal> {
        call!(self, |s| {
            s.ready()?;
            let at = s.at(id)?;
            if !(0.0..=1.0).contains(&phase) {
                return Err(refusal::invalid_frame_phase());
            }
            if s.arriving && !s.seeded(Seed::ShowsArriving) {
                return Err(refusal::arriving());
            }
            let phase = match s.seeded(Seed::WallPhase) {
                true => wall_phase(),
                false => phase,
            };
            #[cfg(debug_assertions)]
            s.visit_view();
            let target = s.target_of(at);
            let (renderer, sim) = (s.renderer.as_mut(), s.sim.as_ref());
            let (renderer, sim) = renderer.zip(sim).expect("checked ready");
            let drawn = renderer.frame(sim, &s.views[at], phase, target);
            if let Some(slots) = s
                .view_slots
                .indexed_mut()
                .and_then(|index| index.0.as_mut())
            {
                slots.dirty(at);
            }
            let mut commands = std::mem::take(&mut s.pending);
            let made = commands.len();
            commands.extend(drawn.commands);
            let bytes = drawn.bytes;
            Ok((Frame { commands, bytes }, made))
        })
    }

    /// What view `id` would draw at `phase`, as numbers; draws nothing.
    pub fn report(&mut self, id: ViewId, phase: f32) -> Result<LookReport, Refusal> {
        call!(self, |s| { s.report_of(id, phase) })
    }

    /// The look report as bytes: its rectangles and each colour's visible pixels,
    /// as JSON in a development build or a native host, in binary in a delivery.
    #[inline]
    pub fn report_bytes(&mut self, id: ViewId, phase: f32) -> Result<Vec<u8>, Refusal> {
        call!(self, |s| {
            let report = s.report_of(id, phase)?;
            Ok(report::bytes(report, &mut s.sort))
        })
    }

    fn report_of(&self, id: ViewId, phase: f32) -> Result<LookReport, Refusal> {
        self.ready()?;
        let at = self.at(id)?;
        if !(0.0..=1.0).contains(&phase) {
            return Err(refusal::invalid_report_phase());
        }
        let (renderer, sim) = (self.renderer.as_ref(), self.sim.as_ref());
        let (renderer, sim) = renderer.zip(sim).expect("checked ready");
        Ok(renderer.report(sim, &self.views[at], phase))
    }
}

#[cfg(debug_assertions)]
fn wall_phase() -> f32 {
    let now = std::time::UNIX_EPOCH.elapsed();
    now.map_or(0, |t| t.subsec_nanos()) as f32 / 1e9
}
#[cfg(not(debug_assertions))]
fn wall_phase() -> f32 {
    0.0
}
