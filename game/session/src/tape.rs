#[cfg(not(target_arch = "wasm32"))]
use crate::panicked;
use crate::{devices, held, refusal, Refusal, Seed, Session, ViewStorage};
use exact_game_core::data::refusal::Fragment;
use exact_game_core::{InputEvent, InputKind, PointerPhase, Settings, Sim, View};
#[cfg(not(target_arch = "wasm32"))]
use std::panic::{catch_unwind, AssertUnwindSafe};

/// What a host hands a session to record the ticks it runs (LLP 1183.008.000 W2): each
/// event the session admits passes through `input`, and `before` and `after` run around
/// each tick, one tick a call however many an advance runs. The replay crate's `Recorder`
/// and `History` have these methods; a host joins one to this with a few lines.
pub trait Tape: std::any::Any {
    /// Admits a live event into `sim`, or refuses it.
    fn input(&mut self, sim: &mut Sim, event: InputEvent) -> Result<(), Fragment>;
    /// Runs before each tick.
    fn before(&mut self, sim: &mut Sim) -> Result<(), Fragment>;
    /// Runs after each tick.
    fn after(&mut self, sim: &mut Sim) -> Result<(), Fragment>;
    /// Stops recording and releases the world's input log, so another tape may record
    /// it. Given the world (a healthy session's), a recorder first keeps what the log
    /// holds that it has not taken, so attaching again loses nothing; a poisoned session
    /// gives none, and the tape reads nothing of the world.
    fn detach(&mut self, sim: Option<&Sim>);
    /// Records again from the world as it is, after a detach: a replacement refused
    /// leaves the tape it would have replaced recording.
    fn attach(&mut self, sim: &Sim) -> Result<(), Fragment>;
    /// Whether the tape supplies the world's inputs (a capsule's): while it does, the
    /// device rules admit nothing and reconcile nothing.
    fn supplies(&self) -> bool {
        false
    }
}

impl<V: ViewStorage> Session<V> {
    /// Queues an event by the one rule for a pointer, taped or not (LLP 1183.008.000
    /// W2): a contact's moves for the next tick are held, its latest and the farthest
    /// from where it went down ([`held::hold`]), until a tick runs
    /// ([`Session::settle`]); a contact's down, up or cancel is queued after its own
    /// held moves and no other's. A tape is given what is queued. The device rules
    /// make no move outside a contact; one a host queues itself is queued, and no
    /// tick admits it.
    pub(crate) fn queue(&mut self, event: InputEvent) -> Result<(), Refusal> {
        let Some((slot, p)) = event.kind.pointer_sample() else {
            return self.enqueue(event);
        };
        let key = (event.player, p.view, slot);
        let next = event.at == self.sim_mut().tick();
        let holds = self.taped.is_some() || !self.seeded(Seed::CoalesceOnlyTaped);
        if p.phase == PointerPhase::Move && next && holds && !self.supplied {
            let anchor = match slot {
                Some(slot) => self.sim_mut().slot_anchor(event.player, p.view, slot),
                None => self.sim_mut().contact_anchor(event.player, p.view),
            };
            let latest_only = self.seeded(Seed::HoldLatestOnly);
            held::hold(self.sim_mut().held_moves(), event, anchor, latest_only);
            return Ok(());
        }
        let at = self
            .sim_mut()
            .held_moves()
            .iter()
            .position(|e| e.at == event.at && contact(e) == key);
        if next && self.seeded(Seed::FlushEveryContact) {
            self.commit()?;
        } else if let Some(at) = at {
            self.release(at)?;
        }
        self.enqueue(event)
    }

    /// Queues each contact's held move, in the order they came.
    pub(crate) fn commit(&mut self) -> Result<(), Refusal> {
        while !self.sim_mut().held_moves().is_empty() {
            self.release(0)?;
        }
        Ok(())
    }

    /// Queues the held moves of the contact at `at`, its farthest and then its latest,
    /// through the tape where one is installed. Both leave the held list first, as the
    /// world drops a contact's held moves when it admits one of its moves; a latest
    /// behind a refused farthest is held again.
    fn release(&mut self, at: usize) -> Result<(), Refusal> {
        let (first, latest) = held::take(self.sim_mut().held_moves(), at);
        let release = match self.taped {
            Some((.., release)) => release,
            None => Self::release_untaped,
        };
        let key = contact(&first);
        if let Err(refused) = release(self, at, first) {
            let moves = self.sim_mut().held_moves();
            let after = at + usize::from(moves.get(at).is_some_and(|e| contact(e) == key));
            moves.splice(after..after, latest);
            return Err(refused);
        }
        latest.map_or(Ok(()), |latest| release(self, at, latest))
    }

    fn release_untaped(&mut self, _: usize, held: InputEvent) -> Result<(), Refusal> {
        self.enqueue(held)
    }

    /// Queues a held move through the tape; one it refuses is held again at `at`.
    fn release_taped(&mut self, at: usize, held: InputEvent) -> Result<(), Refusal> {
        let (when, player) = (held.at, held.player);
        let kept = match held.kind {
            InputKind::Pointer(p) => InputKind::Pointer(p),
            #[cfg(exact_game_two_contacts)]
            InputKind::Contact(slot, p) => InputKind::Contact(slot, p),
            _ => unreachable!("held moves belong to pointers"),
        };
        let queued = self.enqueue(held);
        if queued.is_err() && !self.seeded(Seed::RefusedMoveDropped) {
            self.sim_mut().held_moves().insert(
                at,
                InputEvent {
                    at: when,
                    player,
                    kind: kept,
                },
            );
        }
        queued
    }

    /// Before ticks run: queues each contact's held move. A paused world runs no tick,
    /// and the moves stay held.
    pub(crate) fn settle(&mut self) -> Result<(), Refusal> {
        if self.sim_mut().is_paused() && !self.seeded(Seed::CommitWhilePaused) {
            return Ok(());
        }
        self.commit()
    }

    /// Queues an event the world admits: through the tape where one is installed.
    #[inline(never)]
    fn enqueue(&mut self, event: InputEvent) -> Result<(), Refusal> {
        if let Some((_, admit, _)) = self.taped {
            return admit(self, event);
        }
        let sim = self.sim.as_mut().expect("checked ready");
        sim.input(event).map_err(refusal::refused_error)
    }

    /// Admits an event through the tape.
    fn admit_taped(&mut self, event: InputEvent) -> Result<(), Refusal> {
        let tape = self.tape.as_mut().expect("a tape");
        let sim = self.sim.as_mut().expect("checked ready");
        tape.input(sim, event).map_err(refusal::content_error)
    }

    /// Runs `n` ticks as an untaped advance does, presenting the last two, the tape told
    /// before and after each.
    fn taped(&mut self, n: u64) -> Result<(), Refusal> {
        if self.seeded(Seed::TapeOncePerAdvance) || self.seeded(Seed::PresentEachTick) {
            return self.taped_each(n);
        }
        let tape = self.tape.as_mut().expect("a tape");
        let mut refused = None;
        let mut around = |sim: &mut Sim, after: bool| {
            let told = match after {
                false => tape.before(sim),
                true => tape.after(sim),
            };
            told.map_err(|e| refused = Some(e)).is_ok()
        };
        let mut views: Vec<&mut View> = self.views.iter_mut().collect();
        let renderer = self.renderer.as_mut().expect("checked ready");
        let sim = self.sim.as_mut().expect("checked ready");
        renderer.advance_around(sim, &mut views, n, &Settings::default(), &mut around);
        self.invalidate_view_work();
        refused.map_or(Ok(()), |e| Err(refusal::content_error(e)))
    }

    /// Runs `n` ticks a call of `each` at a time, presenting each call's last two: the
    /// seeded failures `TapeOncePerAdvance` and `PresentEachTick`.
    fn taped_each(&mut self, n: u64) -> Result<(), Refusal> {
        let each = match self.seeded(Seed::TapeOncePerAdvance) {
            true => n,
            false => 1,
        };
        for _ in 0..n / each {
            let tape = self.tape.as_mut().expect("a tape");
            let sim = self.sim.as_mut().expect("checked ready");
            tape.before(sim).map_err(refusal::content_error)?;
            self.sync(each);
            let tape = self.tape.as_mut().expect("a tape");
            let sim = self.sim.as_mut().expect("checked ready");
            tape.after(sim).map_err(refusal::content_error)?;
        }
        Ok(())
    }

    /// Installs the tape `make` gives for the world, which records each tick from now on
    /// and admits each event, and returns the one it replaces, detached first. A refusal
    /// of `make` leaves the tape there was recording, with all it was given. A tape that
    /// supplies the world's inputs starts with no move held. An advance presents its last
    /// two ticks, taped or not.
    #[inline]
    pub fn tape(
        &mut self,
        make: impl FnOnce(&mut Sim) -> Result<Box<dyn Tape>, Fragment>,
    ) -> Result<Option<Box<dyn Tape>>, Refusal> {
        call!(self, |s| {
            s.ready()?;
            let mut old = s.tape.take();
            let early = s.seeded(Seed::TapeBeforeDetach);
            let blind = s.seeded(Seed::DetachDropsLog);
            if let Some(old) = old.as_mut().filter(|_| !early) {
                old.detach(s.sim.as_ref().filter(|_| !blind));
            }
            let tape = match make(s.sim_mut()) {
                Ok(tape) => tape,
                Err(e) => {
                    if let Some(old) = old.as_mut() {
                        old.attach(s.sim_mut()).map_err(refusal::content_error)?;
                    }
                    s.tape = old;
                    return Err(refusal::content_error(e));
                }
            };
            if tape.supplies() && !s.seeded(Seed::SupplyKeepsHeld) {
                s.sim_mut().held_moves().clear();
            }
            s.suspend(tape.supplies());
            s.taped = Some((Self::taped, Self::admit_taped, Self::release_taped));
            s.tape = Some(tape);
            Ok(old)
        })
    }

    /// Takes the tape away, detached, a poisoned session's too: a host takes a history
    /// whose tick panicked to make its capsule. The moves held for the next tick stay
    /// held, and the next tick admits them.
    pub fn untape(&mut self) -> Option<Box<dyn Tape>> {
        self.taped = None;
        let drops = !self.poisoned && self.seeded(Seed::UntapeDropsHeld);
        if let Some(sim) = self.sim.as_mut().filter(|_| drops) {
            sim.held_moves().clear();
        }
        let mut tape = self.tape.take()?;
        let blind = self.poisoned || self.seeded(Seed::DetachDropsLog);
        tape.detach(self.sim.as_ref().filter(|_| !blind));
        if !self.poisoned {
            self.suspend(false);
        }
        Some(tape)
    }

    /// Suspends the device rules while a tape supplies the world's inputs; when it no
    /// longer does, the world is due to be reconciled with them.
    fn suspend(&mut self, supplied: bool) {
        if self.supplied != supplied && self.sim.is_some() {
            if let Some(rules) = self.restored {
                // Replacement only clears the installed rules. No input is admitted.
                let Ok(()) = rules(self, devices::DeviceTurn::Replace) else {
                    unreachable!()
                };
            }
        }
        self.supplied = supplied;
    }
}

/// Identifies a held move within a player's view.
pub(crate) fn contact(
    event: &InputEvent,
) -> (
    exact_game_core::Player,
    u32,
    Option<exact_game_core::ContactSlot>,
) {
    let (slot, p) = event
        .kind
        .pointer_sample()
        .expect("held moves belong to pointers");
    (event.player, p.view, slot)
}
