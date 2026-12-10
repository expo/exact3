//! A game, and the simulation that drives one with no host.

use crate::data::{self, DecodeError, Reader, Shape, Wire, Writer};
use crate::hier::Epochs;
use crate::input::{Inbound, Input, InputEvent, InputKind, Pending};
use crate::looks::Looks;
use crate::outbox::{Delivery, Outbound, Policy};
use crate::present::{self, Present, PresentMismatch, PresentReport, Scopes, Settings};
use crate::read::Read;
use crate::registry::{Cleared, Registration, Schema, SimError};
use crate::view::{View, ViewReport, ViewTick};
use crate::world::World;
use crate::{Data, Player, Tick};
use exact_game_store::{Counters, Fault, Store};
use std::any::Any;
use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::rc::Rc;

mod inputs;
mod presentation;
mod types;
pub use types::{
    CopyAudit, CopyFinding, Description, ForkBudget, ForkRefused, Identity, Lifetime, Refused,
};

/// A game: its components and its four functions. A tick is a function; nothing
/// runs that these did not call (LLP 1183 §1).
pub trait Game: 'static {
    /// What the app passes the game: named, typed, and an input like any other.
    type Args: Data + Clone + Default + 'static;
    /// The game's lists, its tick rate and its capabilities.
    fn registration() -> Registration;
    /// Adds asset declarations shared by export and baked-row validation.
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    fn finalize_description(_description: &mut crate::authoring::Description) {}
    /// The authored listing's bake; refuses a description mismatch before making the world.
    fn look_bake() -> Result<Option<crate::authoring::LookBake>, crate::data::refusal::Fragment> {
        Ok(None)
    }
    /// Makes the world's first state.
    fn setup(w: &mut World, args: &Self::Args);
    /// Advances the world one fixed step.
    fn tick(w: &mut World, input: &Input, args: &Self::Args);
    /// Derives looks from saved state, for a tick that is drawn. The world is
    /// read: it cannot be written from here.
    fn present(_w: &Read, _p: &mut Present, _settings: &Settings) {}
    /// Reads one view's facts and declares its overlay, for a tick that is drawn.
    fn view(_w: &Read, _v: &mut ViewTick) {}
}

/// Reads a game's arguments from their canonical bytes, under a save's schema.
type DecodeArgs = fn(&[u8], &Wire) -> Result<Rc<dyn Any>, DecodeError>;
/// Appends a game's arguments under the schema this build declares.
type EncodeArgs = fn(&dyn Any, &mut Writer);

/// A game, erased to the functions a simulation calls.
#[derive(Clone, Copy)]
pub(crate) struct Calls {
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    look_bake: fn() -> Result<Option<crate::authoring::LookBake>, crate::data::refusal::Fragment>,
    pub setup: fn(&mut World, &dyn Any),
    tick: fn(&mut World, &Input, &dyn Any),
    present: fn(&Read, &mut Present, &Settings),
    view: fn(&Read, &mut ViewTick),
    pub args: DecodeArgs,
    pub encode_args: EncodeArgs,
    pub args_shape: fn() -> Shape,
    pub registration: fn() -> Registration,
}

impl Calls {
    pub fn of<G: Game>() -> Calls {
        fn args<G: Game>(a: &dyn Any) -> &G::Args {
            a.downcast_ref()
                .expect("a simulation holds its game's arguments")
        }
        fn decode<G: Game>(bytes: &[u8], wire: &Wire) -> Result<Rc<dyn Any>, DecodeError> {
            let mut r = Reader::evolving(bytes, wire);
            let value = G::Args::decode(&mut r)?;
            r.finish()?;
            Ok(Rc::new(value))
        }
        Calls {
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            look_bake: G::look_bake,
            setup: |w, a| G::setup(w, args::<G>(a)),
            tick: |w, i, a| G::tick(w, i, args::<G>(a)),
            present: G::present,
            view: G::view,
            args: decode::<G>,
            encode_args: |a, w| args::<G>(a).encode(w),
            args_shape: G::Args::shape,
            registration: G::registration,
        }
    }
}

pub(crate) type QueuedArgs = (Tick, Rc<dyn Any>, bool);
type QueuedLog = Rc<Vec<(usize, Tick, InputEvent)>>;
#[cfg(debug_assertions)]
fn log_usage(log: &QueuedLog) -> (usize, usize) {
    (
        log.len(),
        log.iter().map(|(_, _, e)| 8 + data::encode(e).len()).sum(),
    )
}
#[derive(Default)]
struct Trace {
    capsule: bool,
    active: bool,
    generation: usize,
    serial: usize,
    next_generation: usize,
    log: QueuedLog,
}
#[path = "input_recording.rs"]
mod input_recording;
pub use input_recording::InputRecording;

#[path = "checkpoints.rs"]
mod checkpoints;
pub use checkpoints::Checkpoint;

/// One game's simulation and its history, driven without a host.
///
/// # A panic poisons it
///
/// A simulation is poisoned when a panic unwinds out of `setup`, `tick`, an
/// [`Sim::edit`], a [`Sim::restore`] or a capability's `restore`, which leave what
/// it saves part of one state and part of another, and when its store is poisoned
/// (a component's `Clone` or `Drop` panicked, or called back into the world). A
/// poisoned simulation refuses every call that reads or changes the world, by a
/// panic that names the cause; its tick, its lifetime, its counters and its
/// looks are still read. A host opens its last checkpoint as a new history
/// ([`Checkpoint::open`]): a checkpoint taken before is untouched.
///
/// A panic in `present` or `view` poisons nothing: looks start over at the next
/// present, and a view retains its overlay and camera.
pub struct Sim {
    #[cfg(test)]
    trace_fault: u8,
    pub(crate) calls: Calls,
    pub(crate) world: World,
    pub(crate) args: Rc<dyn Any>,
    /// The arguments passed to this history's content initialisers.
    pub(crate) content_args: Rc<dyn Any>,
    pub(crate) identity: Identity,
    pub(crate) input: Input,
    /// The value of each queued change of arguments, in the queue's order: an
    /// event of arguments is decoded when it is queued, so a tick admits a value.
    pub(crate) queued: Vec<QueuedArgs>,
    pub(crate) content: Option<Rc<dyn Any>>,
    /// The call that a panic unwound out of, part-way through changing what the
    /// simulation saves.
    poison: Option<&'static str>,
    trace: Rc<RefCell<Trace>>,
    lifetime: Lifetime,
    pub(crate) presentation: Lifetime,
    restored_view: Option<(Lifetime, Tick)>,
    view_edits: u64,
    /// Names each `edit` of this simulation once: never restored, so an edit made after a
    /// rewind is not mistaken for the one a checkpoint of the abandoned line holds.
    edit_serial: u64,
    /// Ticks before this one are confirmed: they can no longer be rolled back.
    confirmed: u64,
    /// Ticks stay unconfirmed until `confirm`.
    holding: bool,
    /// The ticks a fork may still run. `None` for a simulation that is not a fork.
    fork: Option<u64>,
    /// What the tools that tell why keep. A release build has none.
    #[cfg(all(debug_assertions, not(doctest)))]
    pub(crate) tools: crate::watch::Tools,
    looks: Looks,
    /// The pose epochs, which presentation reads and a tick does not.
    pub(crate) epochs: Epochs,
    /// Presentation storage stays apart from the fields a checkpoint captures.
    pub(crate) scopes: Box<Scopes>,
    /// Shapes preceding the declared boolean pause field in `Args`, if any.
    pause: Option<Vec<Shape>>,
    paused: bool,
    pub(crate) args_paused: bool,
    folded: bool,
    #[cfg(debug_assertions)]
    pause_reads: std::cell::Cell<usize>,
    #[cfg(debug_assertions)]
    pause_backlog: Option<u64>,
}

fn pause_prefix(f: Option<&'static str>, s: &Shape) -> Result<Option<Vec<Shape>>, SimError> {
    let Some(field) = f else { return Ok(None) };
    let bad = |why| Err(SimError::Pause { field, why });
    let Shape::Record(r) = s else {
        return bad("`Args` must be a `Data` struct");
    };
    match r.fields.iter().position(|x| x.name == field) {
        Some(i) if matches!(r.fields[i].shape, Shape::Bool) => Ok(Some(
            r.fields[..i].iter().map(|x| x.shape.clone()).collect(),
        )),
        Some(_) => bad("must be a `bool`"),
        None => bad("no such field"),
    }
}

impl Sim {
    /// The registered name of a component, resource or look id.
    #[doc(hidden)]
    pub fn registered_name(&self, id: u64) -> Option<&'static str> {
        self.world.schema.name(id)
    }
    /// Describes a game without setup or capability construction. Invalid
    /// registration is refused with its registration error.
    pub fn describe<G: Game>() -> Description {
        let mut registration = G::registration();
        registration.capabilities.clear();
        registration.boundary = None;
        let schema = Schema::new(registration).unwrap_or_else(|error| panic!("{error}"));
        schema
            .check_layouts(G::Args::shape())
            .unwrap_or_else(|error| panic!("{error}"));
        Description {
            arguments: G::Args::shape(),
            columns: schema
                .saved
                .iter()
                .map(|slot| {
                    let c = &schema.columns[*slot];
                    (
                        c.id,
                        (c.kind)(schema.registration.page_rows)
                            .shape()
                            .expect("saved shape"),
                    )
                })
                .collect(),
            resources: schema
                .resources_by_id
                .iter()
                .filter(|slot| !schema.content.contains(slot))
                .map(|slot| {
                    let r = &schema.resources[*slot];
                    (r.id, (r.shape)())
                })
                .collect(),
            content: schema
                .content
                .iter()
                .map(|slot| schema.resources[*slot].id)
                .collect(),
            input_shapes: InputEvent::shape(),
            chance: crate::CHANCE_ID,
            tick_rate: schema.registration.hz,
        }
    }

    /// A simulation of `G` after its `setup`, at tick zero.
    pub fn new<G: Game>(args: G::Args, seed: u64, identity: Identity) -> Result<Sim, SimError> {
        Self::new_content::<G>(args, seed, identity, None, &[])
    }

    /// Starts a history with a shared content source and supplied `(resource, digest)` pairs.
    /// Refuses missing, malformed or incompatible content before constructing the world.
    pub fn new_with<G: Game>(
        args: G::Args,
        seed: u64,
        identity: Identity,
        content: &crate::Content,
        starts: &[(u64, u64)],
    ) -> Result<Sim, SimError> {
        Self::new_content::<G>(args, seed, identity, Some(content), starts)
    }
    fn new_content<G: Game>(
        args: G::Args,
        seed: u64,
        identity: Identity,
        content: Option<&crate::Content>,
        starts: &[(u64, u64)],
    ) -> Result<Sim, SimError> {
        let schema = Rc::new(Schema::new(G::registration())?);
        #[cfg(debug_assertions)]
        schema.check_layouts(G::Args::shape())?;
        #[cfg(debug_assertions)]
        crate::content::observe_construction(&schema, content);
        let args = data::decode::<G::Args>(&data::encode(&args)).map_err(|_| SimError::Shape {
            what: "Args::decode must accept Args::encode; fix the argument codec",
        })?;
        let resources = schema
            .registration
            .content_ops
            .map(|ops| (ops.init)(&schema, &args, content, starts))
            .transpose()
            .map_err(SimError::InitialContent)?;
        let store = Store::new(schema.registration.page_rows, schema.kinds());
        let world = World::new(schema, store, seed);
        let mut sim = Sim::over(Calls::of::<G>(), world, identity)?;
        if let Some(install) = resources {
            install(&mut sim);
        }
        sim.args = Rc::new(args);
        sim.content_args = sim.args.clone();
        sim.args_paused = sim.pause_value(&*sim.args);
        sim.refresh_pause();
        #[cfg(debug_assertions)]
        sim.world.resources.count(|w| w.setups += 1);
        (sim.calls.setup)(&mut sim.world, &*sim.args);
        sim.propagate();
        sim.world.boundary();
        Ok(sim)
    }

    /// A simulation over a world, with no arguments yet.
    #[inline(never)]
    pub(crate) fn over(calls: Calls, world: World, identity: Identity) -> Result<Sim, SimError> {
        let pause = pause_prefix(world.schema.registration.pause, &(calls.args_shape)())?;
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        let scopes = {
            let mut scopes: Box<crate::present::Scopes> = Box::default();
            scopes.bake = (calls.look_bake)().map_err(SimError::InitialContent)?;
            scopes
        };
        Ok(Sim {
            pause,
            paused: false,
            args_paused: false,
            folded: false,
            #[cfg(debug_assertions)]
            pause_reads: std::cell::Cell::new(0),
            #[cfg(debug_assertions)]
            pause_backlog: None,
            #[cfg(test)]
            trace_fault: 0,
            calls,
            confirmed: world.tick,
            world,
            args: Rc::new(()),
            content_args: Rc::new(()),
            identity,
            input: Input::default(),
            queued: Vec::new(),
            content: Default::default(),
            poison: None,
            trace: Rc::default(),
            lifetime: Lifetime::new(),
            presentation: Lifetime::new(),
            restored_view: None,
            view_edits: 0,
            edit_serial: 0,
            holding: false,
            fork: None,
            #[cfg(debug_assertions)]
            tools: Default::default(),
            looks: Looks::default(),
            epochs: Epochs::default(),
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            scopes,
            #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
            scopes: Box::default(),
        })
    }

    pub(crate) fn pause_value(&self, args: &dyn Any) -> bool {
        let Some(prefix) = &self.pause else {
            return false;
        };
        let mut w = Writer::new();
        (self.calls.encode_args)(args, &mut w);
        let bytes = w.as_bytes();
        #[cfg(debug_assertions)]
        self.pause_reads.set(self.pause_reads.get() + bytes.len());
        let r = &mut Reader::new(bytes);
        for shape in prefix {
            #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
            shape
                .skip(r)
                .expect("canonical arguments match their shape");
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            shape
                .render(r, &mut String::new())
                .expect("canonical arguments match their shape");
        }
        r.bool().expect("declared pause field is a bool")
    }

    pub(crate) fn refresh_pause(&mut self) {
        self.paused = self.args_paused;
        self.folded |= self.args_paused;
        for (_, _, paused) in self.queued.iter().take_while(|x| x.0 .0 <= self.world.tick) {
            self.paused = *paused;
            self.folded |= *paused;
        }
    }

    #[cfg(debug_assertions)]
    pub fn input_work(&self) -> (usize, usize) {
        self.whole();
        (self.pause_reads.get(), self.input.fold_visits)
    }

    /// Brings every world pose up to its transform, and every epoch up to the
    /// breaks: the step after a tick, and after anything else that may have
    /// written one.
    fn propagate(&mut self) {
        self.world.propagate();
        crate::hier::apply_breaks(&mut self.world, &mut self.epochs);
    }

    fn read(&self) -> Read<'_> {
        Read {
            world: &self.world,
            epochs: &self.epochs,
            recorder: None,
        }
    }

    /// Refuses a call on a poisoned simulation, naming what poisoned it.
    #[track_caller]
    pub(crate) fn whole(&self) {
        let store = self.world.store.poisoned();
        // Each cause is its own sentence, so no text is built before the panic.
        const POISONED: &str = "so what it holds is part of one state and part of another. \
             Open its last checkpoint as a new history (`Checkpoint::open`)";
        match (store, self.poison) {
            _ if self.world.store.work().fault(Fault::ForgetPoison) => {}
            (Some((what, component)), _) => panic!(
                "the simulation is poisoned: {what} `{component}` did not finish, {POISONED}"
            ),
            (None, Some(call)) => {
                panic!("the simulation is poisoned: a panic unwound out of {call}, {POISONED}")
            }
            (None, None) => {}
        }
    }

    /// Runs a call that changes what the simulation saves. The simulation is
    /// poisoned while it runs, and stays poisoned if it unwinds.
    #[track_caller]
    fn changing<T>(&mut self, call: &'static str, change: impl FnOnce(&mut Sim) -> T) -> T {
        self.whole();
        self.poison = Some(call);
        let out = change(self);
        self.poison = None;
        out
    }

    /// Reads a game's arguments from their canonical bytes, under a save's schema.
    pub(crate) fn decode_args(
        &self,
        bytes: &[u8],
        wire: &Wire,
    ) -> Result<Rc<dyn Any>, DecodeError> {
        (self.calls.args)(bytes, wire)
    }

    fn unpaused_steps(&mut self, n: u64) -> u64 {
        let paused = self.is_paused();
        #[cfg(debug_assertions)]
        if let Some(b) = &mut self.pause_backlog {
            if paused {
                *b += n;
                return 0;
            }
            return n + std::mem::take(b);
        }
        u64::from(!paused) * n
    }

    /// Runs `n` ticks. Each admits the inputs stamped with it, calls the game's
    /// `tick`, then brings the world poses under what the tick changed up to date.
    /// Nothing is hashed and nothing is presented.
    ///
    /// # Panics
    /// A fork panics when asked to run past the ticks its budget gave it.
    pub fn step(&mut self, n: u64) {
        self.whole();
        for _ in 0..self.unpaused_steps(n) {
            if self.is_paused() {
                break;
            }
            if let Some(left) = &mut self.fork {
                assert!(
                    *left > 0,
                    "this fork has run the ticks its budget gave it; fork with a larger \
                     `ForkBudget::ticks`"
                );
                *left -= 1;
            }
            self.begin();
            self.changing("`tick`", |sim| {
                let tick = Tick(sim.world.tick);
                if let Some((_, args, paused)) = sim.input.admit(tick, sim.folded, &mut sim.queued)
                {
                    sim.args = args;
                    sim.args_paused = paused;
                }
                if let Some(ops) = sim.world.schema.registration.supplied_ops {
                    (ops.admit)(&mut sim.content, &mut sim.world);
                }
                sim.world.scratch.begin();
                (sim.calls.tick)(&mut sim.world, &sim.input, &*sim.args);
                sim.input.finish_tick();
                sim.propagate();
                sim.world.tick += 1;
                sim.folded = false;
                sim.refresh_pause();
                if !sim.holding {
                    sim.confirmed = sim.world.tick;
                }
                // After the tick number, the last state a save observes.
                sim.world.boundary();
            });
            self.noted(true);
            if self.world.store.work().fault(Fault::HashInStep) {
                self.hash();
            }
        }
    }

    fn step_settings(&mut self, settings: &Settings, n: u64) {
        #[cfg(debug_assertions)]
        if settings.prove_scratch {
            self.prove_scratch(n)
                .unwrap_or_else(|error| panic!("{error}"));
            return;
        }
        let _ = settings;
        self.step(n);
    }

    /// What a host calls: runs `n` ticks and presents after the last two of them
    /// (after the last, when `n` is 1), so the value a look had before is always
    /// the previous tick's. Returns the last present's report.
    ///
    /// A consumer that reads when this returns sees the later present alone; one
    /// that interpolates between the two reads after each ([`Sim::advance_with`]).
    pub fn advance(&mut self, n: u64, settings: &Settings) -> PresentReport {
        self.advance_with(n, settings, &mut |_| {})
    }

    /// As [`Sim::advance`], calling `each` with the simulation after each present.
    ///
    /// What `each` reads is what changed since the present before it: the poses
    /// marked since the revision it kept ([`Read::changed`]), the looks changed
    /// since its serial ([`Looks::changes`]), and the breaks of that one tick
    /// ([`Looks::breaks`]). A spawn on the first of the two presented ticks is a
    /// break at the first call and not at the second.
    pub fn advance_with(
        &mut self,
        n: u64,
        settings: &Settings,
        each: &mut dyn FnMut(&Sim),
    ) -> PresentReport {
        self.advance_views(&mut [], n, settings, &mut |sim, _| each(sim))
    }

    /// Advances attached rigs every tick, including ticks with no presentation.
    /// The callback reads each presented view before the renderer reads its camera.
    pub fn advance_views(
        &mut self,
        views: &mut [&mut View],
        n: u64,
        settings: &Settings,
        each: &mut dyn FnMut(&Sim, &mut [&mut View]),
    ) -> PresentReport {
        self.advance_body(views, n, settings, each, &mut |_, _| true)
    }

    pub(crate) fn advance_body(
        &mut self,
        views: &mut [&mut View],
        n: u64,
        settings: &Settings,
        each: &mut dyn FnMut(&Sim, &mut [&mut View]),
        around: &mut impl FnMut(&mut Sim, bool) -> bool,
    ) -> PresentReport {
        self.whole();
        for view in views.iter_mut() {
            #[cfg(all(test, debug_assertions))]
            if view.seeded(crate::view::tests::Fault::LateAttach) {
                continue;
            }
            self.prepare_view(view, settings);
        }
        let step_views = |sim: &Sim, views: &mut [&mut View]| {
            let _read_only = sim.world.store.read_only();
            for view in views {
                view.step_rig(&sim.read(), settings);
            }
        };
        let n = self.unpaused_steps(n);
        let mut report = None;
        for i in 0..n.max(1) {
            let was = self.world.tick;
            let go = n > 0 && !self.is_paused() && around(self, false) && {
                self.step_settings(settings, 1);
                self.world.tick != was && around(self, true)
            };
            let ticked = self.world.tick != was;
            let paused = self.is_paused();
            let last = !go || paused || i + 1 >= n;
            if (ticked && (i + 2 >= n || last)) || (last && report.is_none()) {
                #[cfg(all(test, debug_assertions))]
                if paused {
                    for view in views.iter_mut() {
                        if view.seeded(crate::view::tests::Fault::PauseOrder) {
                            view.step_rig(&self.read(), settings);
                        }
                    }
                }
                report = Some(self.present(settings));
                if last || !self.world.store.work().fault(Fault::ReadAfterLastPresent) {
                    each(self, views);
                    step_views(self, views);
                }
                #[cfg(debug_assertions)]
                if paused
                    && n > 1
                    && self.input.fault == Some(crate::input::InputFault::DuplicatePresent)
                {
                    self.present(settings);
                    each(self, views);
                    step_views(self, views);
                }
            } else if ticked {
                step_views(self, views);
            }
            if last {
                break;
            }
        }
        report.expect("an advance presents once at least")
    }

    /// The number of ticks run: the tick the next step runs.
    pub fn tick(&self) -> Tick {
        Tick(self.world.tick)
    }

    /// The history this simulation is.
    pub fn lifetime(&self) -> &Lifetime {
        &self.lifetime
    }

    /// The world, read. A write guard exists only inside `setup`, `tick` and
    /// [`Sim::edit`], where the simulation is borrowed whole, so none is alive
    /// while the simulation is hashed, saved or captured.
    #[track_caller]
    pub fn world(&self) -> Read<'_> {
        self.whole();
        self.read()
    }

    /// Changes the world between ticks, outside every recording: for a test's or a
    /// tool's setup. A replay of this simulation's inputs does not repeat it.
    pub fn edit<T>(&mut self, edit: impl FnOnce(&mut World) -> T) -> T {
        self.changing("`edit`", |sim| {
            sim.world.scratch.begin();
            let out = edit(&mut sim.world);
            sim.edit_serial += 1;
            sim.view_edits = sim.edit_serial;
            sim.propagate();
            sim.world.boundary();
            sim.noted(false);
            out
        })
    }

    /// Computes every derived component again from what it reads.
    pub fn rebuild_derived(&mut self) {
        self.rebuild();
        self.changing("`rebuild_derived`", |sim| sim.world.boundary());
    }

    /// [`Sim::rebuild_derived`] up to its boundary, which a load reaches once.
    pub(crate) fn rebuild(&mut self) {
        let schema = self.world.schema.clone();
        self.changing("`rebuild_derived`", |sim| {
            sim.world.scratch.begin();
            for (slot, entry) in schema.columns.iter().enumerate() {
                if let Some(rebuild) = entry.rebuild {
                    sim.world.store.clear(slot);
                    rebuild(&mut sim.world, Cleared::new());
                }
            }
            sim.world.posed = sim.world.store.revision();
        });
    }

    /// The last tick that can no longer be rolled back, if any is.
    pub fn confirmed_through(&self) -> Option<Tick> {
        self.confirmed.checked_sub(1).map(Tick)
    }

    /// Stops confirming ticks as they complete: from now on a tick is confirmed
    /// only by [`Sim::confirm`], and a restore may go back to any checkpoint after
    /// the confirmed tick.
    pub fn hold_confirmation(&mut self) {
        self.holding = true;
    }

    /// Confirms every tick through `through`. Confirmation only advances.
    pub fn confirm(&mut self, through: Tick) -> Result<(), Refused> {
        if through.0 >= self.world.tick {
            return Err(Refused::ConfirmAhead {
                through,
                now: self.tick(),
            });
        }
        self.confirmed = self.confirmed.max(through.0 + 1);
        Ok(())
    }

    /// Hands the host what left confirmed ticks, tick by tick: a tick's messages in
    /// the order they were emitted, then its cues, each once. What is handed over
    /// is no longer held. A fork hands nothing over and keeps what it emitted.
    pub fn deliver(
        &mut self,
        delivery: &mut Delivery,
        policy: Policy,
    ) -> Result<Vec<Outbound>, Refused> {
        self.whole();
        if delivery.lifetime != self.lifetime {
            return Err(Refused::DeliveryOtherHistory);
        }
        let work = self.world.store.work();
        // A staged delivery and a fork hand nothing over, so neither takes
        // anything from the outbox or moves the delivery.
        let sealed = self.fork.is_some() && !work.fault(Fault::ForkDelivers);
        if policy == Policy::Staged || (sealed && !work.fault(Fault::ForkTakes)) {
            return Ok(Vec::new());
        }
        let seeded = work.fault(Fault::DeliverUnconfirmed);
        let confirmed = if seeded {
            self.world.tick
        } else {
            self.confirmed
        };
        let (messages, cues) = self.world.outbox.get_mut().take(confirmed);
        let through = if seeded { 0 } else { delivery.through };
        delivery.through = delivery.through.max(confirmed);
        if sealed {
            return Ok(Vec::new());
        }
        let live = policy == Policy::Live;
        let messages = messages.into_iter().filter(|m| live && m.tick.0 >= through);
        let cues = cues.into_iter().filter(|c| c.key.tick.0 >= through);
        let cue = |cue| {
            if live {
                Outbound::Cue(cue)
            } else {
                Outbound::Replayed(cue)
            }
        };
        let mut out: Vec<Outbound> = messages
            .map(Outbound::Message)
            .chain(cues.map(cue))
            .collect();
        crate::data::shared_sort_by_key(&mut out, |entry| match entry {
            Outbound::Message(message) => message.tick.0,
            Outbound::Cue(cue) | Outbound::Replayed(cue) => cue.key.tick.0,
        });
        Ok(out)
    }

    /// Drops what left the confirmed ticks, in place, for a host that reads
    /// none: the emission digest and what is not yet confirmed are kept. A fork
    /// hands nothing over, so it drops nothing.
    pub fn discard_confirmed(&mut self) {
        self.whole();
        if self.fork.is_none() {
            self.world.outbox.get_mut().discard(self.confirmed);
        }
    }

    /// The running digest of every message and cue emitted, in order.
    pub fn emitted_digest(&self) -> u64 {
        self.whole();
        self.world.outbox.borrow().digest
    }

    /// Snapshot of unconfirmed cues currently buffered in the outbox, for
    /// speculative rollback cue reconciliation (LLP 1183.022).
    pub fn pending_cues(&self) -> Vec<crate::Cue> {
        self.whole();
        self.world.outbox.borrow().cues.clone()
    }

    /// Work counted since the last reset. A release build counts nothing.
    pub fn counters(&self) -> Counters {
        self.world.store.work().counters()
    }

    /// CoW pages copied in this simulation's store, counted in release builds as well as debug.
    pub fn pages_copied(&self) -> u64 {
        self.world.store.pages_copied()
    }

    pub fn reset_counters(&self) {
        self.world.store.work().reset();
        self.world.store.reset_column_counters();
        self.world.hier.reset();
        self.scopes.reset();
    }

    /// Per-column occupancy and CoW copy statistics (LLP 1183.020 P1).
    pub fn column_stats(&self) -> Vec<exact_game_store::ColumnStats> {
        self.world.store.column_stats()
    }

    /// What `present` counted since the last reset. A release build counts nothing.
    #[doc(hidden)]
    pub fn present_work(&self) -> crate::PresentWork {
        self.scopes.work()
    }

    /// Breaks a behaviour of `present` on purpose, for a check to refuse.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn inject_present(&self, fault: crate::PresentFault) {
        self.scopes.inject(fault);
    }

    /// The hierarchy's counted work since the last reset. A release build counts
    /// nothing.
    #[doc(hidden)]
    pub fn hier_work(&self) -> crate::HierWork {
        self.world.hier.work()
    }

    /// Breaks a behaviour on purpose, for a check to refuse.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn inject(&self, fault: Fault) {
        self.world.store.work().inject(fault);
    }

    /// Breaks a behaviour of the hierarchy on purpose, for a check to refuse.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn inject_hier(&self, fault: crate::HierFault) {
        self.world.hier.inject(fault);
    }

    /// As [`Sim::inject`], for a fault the store's soundness rests on.
    ///
    /// # Safety
    /// The caller keeps what the store asks of whoever injects that fault
    /// (`Work::inject_unsound`).
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    // The crate's one `unsafe`: a development-only door to the store's soundness seeds.
    #[allow(unsafe_code)]
    pub unsafe fn inject_unsound(&self, fault: Fault) {
        // SAFETY: the caller's contract is this function's.
        unsafe { self.world.store.work().inject_unsound(fault) };
    }
}

#[path = "around.rs"]
mod around;
#[cfg(test)]
#[path = "tests/present_reset.rs"]
mod present_reset;
#[cfg(test)]
#[path = "tests/present_transaction.rs"]
mod present_transaction;
#[cfg(test)]
#[path = "queued_tests.rs"]
mod queued_tests;
