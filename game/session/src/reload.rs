//! Save-first staged reload adoption, lazy 1-tick CoW fork probing, held-input
//! reconciliation, and staged commit (`LLP 1183.009` O8–O12, O16; `LLP 1229` D4 Slice 1).
//!
//! Compiled out of release `wasm32` builds (`0 B` in shipping web deliveries, `P9`).

use crate::core::{AdoptOutcome, Content, ForkBudget, InputEvent, InputKind, Player, PointerPhase};
use crate::{held, refusal, stated, Origin, Refusal, Renderer, Seed, Session, ViewStorage};
use exact_game_core::Identity;
use exact_gpu_device::Format;
#[cfg(not(target_arch = "wasm32"))]
use std::panic::{catch_unwind, AssertUnwindSafe};

#[cfg(not(target_arch = "wasm32"))]
use crate::panicked;

/// Outcome of probing a staged world with one speculative tick on a CoW fork (`LLP 1183.009` O8/O9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForkProbe {
    /// True when the adopted world was paused and no tick ran (`LLP 1183.009` Law 12).
    pub paused: bool,
    /// Number of ticks executed on the fork (`0` if paused, `1` otherwise).
    pub ticks_run: u64,
    /// Canonical hash of the forked world after the probe (or of the paused world).
    pub hash: u64,
}

/// Seeded reload failures for W1 verification (`LLP 1183.009` Laws 3, 5, 6, 12, 13).
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadSeed {
    /// Runs `setup` (`origin.new`) before loading the save (refused by Law 3).
    SetupBeforeLoad,
    /// Delivers outbox items while still staged (refused by Laws 3 & 5).
    DeliverWhileStaged,
    /// Steps the live staged world instead of a CoW fork during probe (refused by Law 5).
    ProbeOnLiveWorld,
    /// Reports a paused probe as having executed 1 tick (refused by Law 12).
    ProbeReportsUnpaused,
    /// Drops held-action releases during web/non-device reconciliation (refused by Law 6).
    ReconcileSkipsRelease,
    /// Presses an action that was not held during reconciliation (refused by Law 6).
    ReconcilePresses,
}

pub(crate) fn reload_refusal(code: &'static str, sentence: impl Into<String>) -> Refusal {
    Refusal {
        code,
        sentence: sentence.into(),
        #[cfg(test)]
        data: exact_game_core::data::refusal::Refusal {
            code,
            arguments: vec![],
        },
    }
}

pub(crate) fn staged_advance_refused() -> Refusal {
    reload_refusal(
        "E0197",
        "cannot advance a staged reload session before commit_staged; fix: call commit_staged after probe_fork and draw succeed",
    )
}

impl<V: ViewStorage> Session<V> {
    /// Whether this session is currently staged for a reload transaction (`Policy::Staged`).
    #[inline]
    pub fn is_staged(&self) -> bool {
        self.staged
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn set_reload_seed(&mut self, seed: Option<ReloadSeed>) {
        self.reload_seed = seed;
    }

    #[cfg(debug_assertions)]
    pub(crate) fn reload_seeded(&self, seed: ReloadSeed) -> bool {
        self.reload_seed == Some(seed)
    }

    pub(crate) fn deliver_while_staged(&self) -> bool {
        #[cfg(debug_assertions)]
        return self.reload_seeded(ReloadSeed::DeliverWhileStaged);
        #[cfg(not(debug_assertions))]
        false
    }

    /// Adopts a held save into an empty session under `Policy::Staged` without running `setup`
    /// (`LLP 1183.009` O8/O10; `LLP 1229` D4 Slice 1).
    ///
    /// When `allow_restart` is `true` and the save is incompatible, falls back cleanly to a
    /// staged fresh world via `origin.new` (`setup` runs under staging so a panic poisons and
    /// abandons the candidate) and returns `Ok(AdoptOutcome::Restarted(reason))`.
    /// When `allow_restart` is `false` (for `O9`'s throwaway witness instance), returns `Err`.
    pub fn adopt_staged(
        &mut self,
        of: impl FnOnce() -> Result<Origin, Refusal>,
        save: &[u8],
        content: Option<&Content>,
        allow_restart: bool,
    ) -> Result<AdoptOutcome, Refusal> {
        let capabilities = self.capabilities;
        self.adopt_staged_with(
            of,
            |generation, lifetime| Renderer::new(capabilities, generation, lifetime),
            save,
            content,
            allow_restart,
        )
    }

    /// Save-first staged adoption with a host-supplied [`Renderer`] (e.g. `Renderer::single` on web).
    pub fn adopt_staged_with(
        &mut self,
        of: impl FnOnce() -> Result<Origin, Refusal>,
        renderer: impl FnOnce(u32, u64) -> Renderer,
        save: &[u8],
        content: Option<&Content>,
        allow_restart: bool,
    ) -> Result<AdoptOutcome, Refusal> {
        self.adopt_staged_using(
            |generation, lifetime| Ok((of()?, renderer(generation, lifetime))),
            save,
            content,
            allow_restart,
        )
    }

    /// Save-first staged adoption with a specific encoded output [`Format`].
    pub fn adopt_staged_with_format(
        &mut self,
        format: Format,
        of: impl FnOnce() -> Result<Origin, Refusal>,
        renderer: impl FnOnce(u32, u64) -> Renderer,
        save: &[u8],
        content: Option<&Content>,
        allow_restart: bool,
    ) -> Result<AdoptOutcome, Refusal> {
        self.adopt_staged_using(
            |generation, lifetime| {
                let mut renderer = renderer(generation, lifetime);
                renderer
                    .set_target_format(format)
                    .map_err(refusal::registration)?;
                Ok((of()?, renderer))
            },
            save,
            content,
            allow_restart,
        )
    }

    fn adopt_staged_using(
        &mut self,
        make: impl FnOnce(u32, u64) -> Result<(Origin, Renderer), Refusal>,
        save: &[u8],
        content: Option<&Content>,
        allow_restart: bool,
    ) -> Result<AdoptOutcome, Refusal> {
        call!(self, |s| {
            if s.sim.is_some() {
                return Err(refusal::world_exists());
            }
            let (mut origin, mut renderer) = make(s.generation, s.lifetime)?;
            if s.seeded(Seed::DefaultIdentity) {
                origin.identity = Identity::default();
            }
            let dropped = s.seeded(Seed::IdentityDropped);
            let identity = [origin.identity, Identity::default()][usize::from(dropped)];
            #[cfg(not(target_arch = "wasm32"))]
            if s.record_selections {
                let new = renderer.record_selections();
                new.expect("a renderer just made has no producer");
            }
            #[cfg(not(target_arch = "wasm32"))]
            match origin.native_producers.take() {
                Some(producers) => stated(|r| producers(r), &mut renderer)?,
                None => stated(origin.producers, &mut renderer)?,
            }
            #[cfg(target_arch = "wasm32")]
            stated(origin.producers, &mut renderer)?;

            #[cfg(debug_assertions)]
            if s.reload_seeded(ReloadSeed::SetupBeforeLoad) {
                let _ = (origin.new)(&origin.args, origin.seed, identity)?;
            }

            let (sim, outcome) = match (origin.adopt)(save, identity, content) {
                Ok((sim, outcome)) => (sim, outcome),
                Err(adopt_err) => {
                    if !allow_restart {
                        return Err(reload_refusal(
                            "E0198",
                            format!("staged adoption refused without restart: {adopt_err}"),
                        ));
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    let sim = match origin.typed.take() {
                        Some(args) => origin.typed_new.take().expect("typed with its constructor")(
                            args,
                            origin.seed,
                            identity,
                        )?,
                        None => (origin.new)(&origin.args, origin.seed, identity)?,
                    };
                    #[cfg(target_arch = "wasm32")]
                    let sim = (origin.new)(&origin.args, origin.seed, identity)?;
                    (sim, AdoptOutcome::Restarted(adopt_err.reason))
                }
            };
            origin.accepts = sim.identity_acceptance();
            s.clock = crate::Clock::rated(sim.world().hz());
            s.clock.seed = s.seed;
            s.staged = true;
            s.probe_fork = None;
            (s.sim, s.renderer, s.origin) = (Some(sim), Some(renderer), Some(origin));
            s.lend_look_rows();
            // Present tick 0 so the candidate can draw its first frame before commit,
            // without delivering any pending outbox items while staged.
            s.sync(0);
            if s.deliver_while_staged() {
                s.deliver();
            }
            s.nudged = true;
            Ok(outcome)
        })
    }

    /// Probes the staged world by running one speculative tick on a CoW fork (`LLP 1183.009` O8/O9).
    ///
    /// - Paused worlds run 0 ticks and are never unpaused (`Law 12`).
    /// - Unpaused worlds settle `fork.held_moves()` before `fork.step(1)` so active pointer drags
    ///   match live `Session::advance_by(1)` execution bit-for-bit.
    /// - Keeps the forked `Sim` lazily on `self` so full save serialization only happens via
    ///   [`Session::take_fork_save`] when `O9` observes unequal hashes (`1183.009 §4`).
    pub fn probe_fork(&mut self, budget: ForkBudget) -> Result<ForkProbe, Refusal> {
        call!(self, |s| {
            s.ready()?;
            if s.sim_mut().is_paused() {
                let hash = s.sim.as_ref().expect("checked ready").hash();
                s.probe_fork = None;
                #[cfg(debug_assertions)]
                let reported_ticks = u64::from(s.reload_seeded(ReloadSeed::ProbeReportsUnpaused));
                #[cfg(not(debug_assertions))]
                let reported_ticks = 0u64;
                return Ok(ForkProbe {
                    paused: reported_ticks == 0,
                    ticks_run: reported_ticks,
                    hash,
                });
            }
            #[cfg(debug_assertions)]
            if s.reload_seeded(ReloadSeed::ProbeOnLiveWorld) {
                s.settle()?;
                s.sim_mut().step(1);
                let hash = s.sim_mut().hash();
                return Ok(ForkProbe {
                    paused: false,
                    ticks_run: 1,
                    hash,
                });
            }
            let mut fork = s.sim_mut().fork(budget).map_err(|e| {
                reload_refusal(
                    "E0199",
                    format!("fork probe refused ({e:?}); fix: supply a sufficient ForkBudget"),
                )
            })?;
            // Settle held pointer moves on the fork exactly as `Session::settle` does on live.
            while !fork.held_moves().is_empty() {
                let (first, latest) = held::take(fork.held_moves(), 0);
                fork.input(first).map_err(refusal::refused_error)?;
                if let Some(ev) = latest {
                    fork.input(ev).map_err(refusal::refused_error)?;
                }
            }
            fork.step(1);
            let hash = fork.hash();
            s.probe_fork = Some(fork);
            Ok(ForkProbe {
                paused: false,
                ticks_run: 1,
                hash,
            })
        })
    }

    /// Serializes and consumes the kept CoW probe fork's save bytes (only called by `O9` when
    /// old and new 1-tick witness hashes differ).
    pub fn take_fork_save(&mut self) -> Result<Vec<u8>, Refusal> {
        call!(self, |s| {
            let fork = s.probe_fork.take().ok_or_else(|| {
                reload_refusal(
                    "E0200",
                    "no probe fork available; fix: call probe_fork on an unpaused staged session first",
                )
            })?;
            Ok(fork.save())
        })
    }

    /// Drops the kept CoW probe fork without serializing it.
    pub fn discard_fork(&mut self) {
        self.probe_fork = None;
    }

    /// Ends staging (`Policy::Staged` → `Policy::Live`) and delivers any pending confirmed
    /// outbox items held in the save exactly once (`LLP 1183.009` O8).
    pub fn commit_staged(&mut self) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            s.staged = false;
            s.deliver();
            Ok(())
        })
    }

    /// Reconciles held inputs for non-device hosts (such as web pages without `Session::devices`):
    /// releases every held action not present in `still_held`, zeroes held axes, and cancels held
    /// contacts, routing every event through `self.queue` so any attached `Tape` records it
    /// (`LLP 1183.009` O12, O16; `LLP 1229` D4 Slice 1).
    pub fn reconcile_actions(&mut self, still_held: &[(Player, String)]) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            #[cfg(debug_assertions)]
            if s.reload_seeded(ReloadSeed::ReconcileSkipsRelease) {
                return Ok(());
            }
            let at = s.sim.as_ref().expect("checked ready").tick();
            let holding = s.sim.as_ref().expect("checked ready").holding();
            for event in holding {
                let kind = match event.kind {
                    InputKind::Pressed(name) => {
                        let kept = still_held
                            .iter()
                            .any(|(p, a)| *p == event.player && a == &name);
                        if kept {
                            continue;
                        }
                        InputKind::Released(name)
                    }
                    InputKind::Axis(name, _) => InputKind::Axis(name, [0.0; 2]),
                    InputKind::Pointer(mut pointer) => {
                        pointer.phase = PointerPhase::Cancel;
                        InputKind::Pointer(pointer)
                    }
                    _ => continue,
                };
                s.queue(InputEvent {
                    at,
                    player: event.player,
                    kind,
                })?;
            }
            #[cfg(debug_assertions)]
            if s.reload_seeded(ReloadSeed::ReconcilePresses) {
                for (player, action) in still_held {
                    s.queue(InputEvent {
                        at,
                        player: *player,
                        kind: InputKind::Pressed(action.clone()),
                    })?;
                }
            }
            s.nudged = true;
            Ok(())
        })
    }

    /// Returns the actions currently held by the world (for hosts carrying held input across reload).
    pub fn holding_actions(&mut self) -> Result<Vec<(Player, String)>, Refusal> {
        call!(self, |s| {
            s.ready()?;
            let mut out = Vec::new();
            for event in s.sim.as_ref().expect("checked ready").holding() {
                if let InputKind::Pressed(name) = event.kind {
                    out.push((event.player, name));
                }
            }
            Ok(out)
        })
    }
}
