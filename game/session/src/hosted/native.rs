//! A native host's parts of a session: its origin's natively drawn game, shader
//! keys, a rebuild for a new target format, its whole save, simulation-only step
//! timing and silent draining.

use crate::core::{data, Game, Identity, Settings, Sim, View};
#[cfg(test)]
use crate::refusal::make_data;
use crate::{devices, panicked, refusal, NativeProducers, Origin, Refusal, Seed, Session};
use exact_gpu_device::Format;
use std::panic::{catch_unwind, AssertUnwindSafe};

// A native host's refusal; a page rebuilds for one format and has no row for it.
refusal::refusals! { ,
    rebuild_refused(why: String) = "E0196": "the renderer refuses the rebuild ({why}), and the session is as it was; fix: rebuild for a generation later than any the renderer held";
}

fn supported(format: Format) -> Result<(), String> {
    match format {
        Format::Rgba8Unorm | Format::Bgra8Unorm => Ok(()),
        _ => Err("unsupported target format; supply RGBA8 or BGRA8 unorm".into()),
    }
}

impl Origin {
    /// This origin drawn natively by `producers`, before any the session adds
    /// when it is given a catalogue ([`Session::shelve`]).
    pub fn drawn_by(self, producers: NativeProducers) -> Origin {
        let native_producers = Some(producers);
        Origin {
            native_producers,
            ..self
        }
    }

    /// Native game `G`, retaining its arguments for the first construction while
    /// keeping their encoding for a seeded restart and its save schema.
    pub fn native<G: Game>(
        identity: Identity,
        args: G::Args,
        seed: u64,
        producers: NativeProducers,
    ) -> Origin {
        Origin {
            identity,
            args: data::encode(&args),
            seed,
            new: |args, seed, identity| {
                let args = data::decode::<G::Args>(args)
                    .map_err(|e| refusal::bad_args(refusal::decode_error(e)))?;
                Sim::new::<G>(args, seed, identity).map_err(refusal::sim_error)
            },
            accepts: None,
            load: |bytes| {
                Sim::load::<G>(bytes).map_err(|e| refusal::load_failed(refusal::load_error(e)))
            },
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            adopt: Sim::adopt_save::<G>,
            whole: |_, save| save,
            producers: |_| {},
            typed: Some(Box::new(args)),
            typed_new: Some(|args, seed, identity| {
                let args = *args
                    .downcast::<G::Args>()
                    .expect("the native origin keeps its game's arguments");
                Sim::new::<G>(args, seed, identity).map_err(refusal::sim_error)
            }),
            native_producers: Some(producers),
        }
    }
}

impl Session {
    /// Installs the game's shader keys in its renderer, for a device that compiles
    /// no source (`Device::compiles_source`): each module is then made by key.
    /// Refuses, naming each, a registration the table lacks (LLP 1187 D3).
    pub fn install_shader_keys(
        &mut self,
        keys: exact_game_render_core::ShaderKeys,
    ) -> Result<(), String> {
        let prepared = self.prepare_shader_keys(keys)?;
        self.commit_shader_keys(prepared);
        Ok(())
    }

    /// After a lost device: every resource is made again in `generation`, for
    /// `format`. Refused before anything changes: an unsupported format, and
    /// what the renderer refuses (a generation no later than the newest it held).
    pub fn rebuild_for(&mut self, generation: u32, format: Format) -> Result<(), String> {
        self.healthy()?;
        supported(format)?;
        let rebuild = |renderer: &mut crate::Renderer, generation| {
            let rebuilt = renderer.rebuild_for(generation, format);
            rebuilt.map_err(rebuild_refused)
        };
        Ok(self.rebuild_inner(generation, rebuild)?)
    }

    /// The world's save in the form its origin loads, as its origin selects
    /// the loader: followed by its content for a game that supplies content
    /// ([`crate::Origin::supplied`]), whatever that content holds.
    pub fn save_whole(&mut self) -> Result<Vec<u8>, Refusal> {
        let save = self.save()?;
        Ok(match self.origin.as_ref().map(|origin| origin.whole) {
            Some(whole) => whole(self, save),
            None => save,
        })
    }

    /// Drops, in place, the messages and cues of confirmed ticks when no reader
    /// is installed, so a silent mount stays bounded; the emission digest and
    /// unconfirmed entries are kept.
    #[inline]
    pub fn discard_confirmed(&mut self) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            if s.staged {
                return Ok(());
            }
            if !s.reading() {
                s.sim_mut().discard_confirmed();
            }
            Ok(())
        })
    }

    /// Runs `n` ticks and returns the elapsed wall nanoseconds spent in the
    /// simulation step(s) alone, excluding presentation, view callbacks, and
    /// renderer synchronisation.
    #[inline]
    pub fn advance_timed(&mut self, n: u64) -> Result<u64, Refusal> {
        call!(self, |s| {
            s.ready()?;
            s.advance_by_timed(n)
        })
    }

    fn advance_by_timed(&mut self, n: u64) -> Result<u64, Refusal> {
        if self.staged && n > 0 {
            return Err(crate::reload::staged_advance_refused());
        }
        if let Some(arrive) = self.arrive.as_ref().map(|a| a.0).filter(|_| self.arriving) {
            arrive(self)?;
            return Ok(0);
        }
        self.follow(devices::DeviceTurn::advancing(n))?;
        if n > 0 {
            self.settle()?;
        }
        let before = self.sim_mut().tick();
        let timed = if n == 0 {
            self.sync(0);
            Ok(0)
        } else if self.taped.is_some() {
            self.taped_timed(n)
        } else {
            Ok(self.sync_timed(n))
        };
        // Ticks a tape refused part of the way through have still run.
        if self.sim_mut().tick() != before && !self.seeded(Seed::TimedClockSettled) {
            self.clock.unsettled();
        }
        let sim_ns = timed?;
        self.withdraw_if_paused()?;
        self.nudged &= n == 0;
        self.deliver();
        Ok(sim_ns)
    }

    fn sync_timed(&mut self, n: u64) -> u64 {
        if self.arriving && !self.seeded(Seed::ShowsArriving) {
            return 0;
        }
        let mut started: Option<std::time::Instant> = None;
        let mut sim_ns = 0u64;
        let mut around = |_sim: &mut Sim, after: bool| {
            if !after {
                started = Some(std::time::Instant::now());
            } else if let Some(t0) = started.take() {
                sim_ns = sim_ns
                    .saturating_add(u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX));
            }
            true
        };
        let mut views: Vec<&mut View> = self.views.iter_mut().collect();
        let (renderer, sim) = self
            .renderer
            .as_mut()
            .zip(self.sim.as_mut())
            .expect("checked ready");
        renderer.advance_around(sim, &mut views, n, &Settings::default(), &mut around);
        self.invalidate_timed();
        sim_ns
    }

    fn taped_timed(&mut self, n: u64) -> Result<u64, Refusal> {
        let tape = self.tape.as_mut().expect("a tape");
        let mut refused = None;
        let mut started: Option<std::time::Instant> = None;
        let mut sim_ns = 0u64;
        let mut around = |sim: &mut Sim, after: bool| {
            if !after {
                if let Err(e) = tape.before(sim) {
                    refused = Some(e);
                    return false;
                }
                started = Some(std::time::Instant::now());
                true
            } else {
                if let Some(t0) = started.take() {
                    sim_ns = sim_ns
                        .saturating_add(u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX));
                }
                if let Err(e) = tape.after(sim) {
                    refused = Some(e);
                    return false;
                }
                true
            }
        };
        let mut views: Vec<&mut View> = self.views.iter_mut().collect();
        let renderer = self.renderer.as_mut().expect("checked ready");
        let sim = self.sim.as_mut().expect("checked ready");
        renderer.advance_around(sim, &mut views, n, &Settings::default(), &mut around);
        self.invalidate_timed();
        refused.map_or(Ok(sim_ns), |e| Err(crate::refusal::content_error(e)))
    }

    /// Every view's work is looked at again after the ticks a timed advance ran:
    /// a tick can move a view's own camera or looks without the renderer's epoch.
    fn invalidate_timed(&mut self) {
        if !self.seeded(Seed::TimedViewsSettled) {
            self.invalidate_view_work();
        }
    }
}
