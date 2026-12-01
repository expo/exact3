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
use std::fmt;
use std::mem::ManuallyDrop;
use std::rc::Rc;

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

/// The digests of what a simulation reads beside its inputs (LLP 1183.000 F7): its
/// logic and its simulation content. The caller supplies them; a save carries them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Identity {
    pub logic: u64,
    pub content: u64,
}

/// Registration metadata for checking a recording before constructing a world.
#[derive(Clone, Debug, PartialEq)]
pub struct Description {
    pub arguments: Shape,
    pub columns: Vec<(u64, Shape)>,
    pub resources: Vec<(u64, Shape)>,
    /// Content resource ids, in id order.
    pub content: Vec<u64>,
    pub input_shapes: Shape,
    pub chance: u64,
    pub tick_rate: u32,
}

/// One history of a simulation. A new simulation, a loaded save, an opened
/// checkpoint and a fork each begin one; a restore stays in its own.
#[derive(Clone)]
pub struct Lifetime(Rc<()>);

impl Lifetime {
    fn new() -> Lifetime {
        Lifetime(Rc::new(()))
    }
}

impl PartialEq for Lifetime {
    fn eq(&self, other: &Lifetime) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for Lifetime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Lifetime")
    }
}

/// What a fork may spend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForkBudget {
    /// Ticks the fork may run.
    pub ticks: u64,
    /// Bytes its capabilities' checkpoints may copy.
    pub bytes: u64,
}

/// A fork was refused: its capabilities' checkpoints cost more bytes than its
/// budget, and this capability is the one that passed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForkRefused {
    pub capability: &'static str,
    pub bytes: u64,
    pub budget: u64,
}

impl fmt::Display for ForkRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a fork would copy {} bytes of the capability `{}`, past its budget of {}; raise \
             `ForkBudget::bytes`, or fork a world without it",
            self.bytes, self.capability, self.budget
        )
    }
}

/// Why a simulation refused a call.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(not(all(target_arch = "wasm32", not(debug_assertions))), derive(Debug))]
pub enum Refused {
    /// A content edit refused its resource or source bytes.
    Content(crate::data::refusal::Fragment),
    /// Too many distinct actions are queued or buffered for a player.
    PressLimit { player: Player, action: String },
    /// An input names a tick that has already run.
    InputBeforeNow { at: Tick, now: Tick },
    /// A restore would go back to or before the confirmed tick.
    RestoreConfirmed { checkpoint: Tick, confirmed: Tick },
    /// A checkpoint of another history was given to `restore`.
    RestoreOtherHistory,
    /// The checkpoint was not captured under the active input recording.
    RestoreOtherRecording,
    /// A tick that has not run cannot be confirmed.
    ConfirmAhead { through: Tick, now: Tick },
    /// A delivery made for another history was given to `deliver`.
    DeliveryOtherHistory,
    /// An event of arguments holds bytes that are not the game's `Args`.
    Arguments(DecodeError),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Content(e) => crate::content::display(e, f),
            Self::PressLimit { player, action } => write!(f, "player {} action `{action}` exceeds 256 buffered actions; consume presses or bind fewer actions", player.0),
            Self::InputBeforeNow { at, now } => write!(
                f,
                "an input for tick {} cannot be admitted at tick {}: stamp it with a tick that \
                 has not run",
                at.0, now.0
            ),
            Self::RestoreConfirmed {
                checkpoint,
                confirmed,
            } => write!(
                f,
                "a checkpoint at tick {} is at or before the confirmed tick {}: what left the \
                 world then cannot be taken back; open the checkpoint as a new history",
                checkpoint.0, confirmed.0
            ),
            Self::RestoreOtherHistory => f.write_str(
                "the checkpoint belongs to another history: `open` it, or restore the \
                 simulation it was taken from",
            ),
            Self::RestoreOtherRecording => f.write_str(
                "the checkpoint belongs to another recording: finish or drop the recording first, \
                 or restore a checkpoint taken during it",
            ),
            Self::ConfirmAhead { through, now } => write!(
                f,
                "tick {} has not run (the next is {}), so it cannot be confirmed",
                through.0, now.0
            ),
            Self::DeliveryOtherHistory => f.write_str(
                "the delivery was made for another history: make one with `Delivery::new` for \
                 this simulation's lifetime",
            ),
            Self::Arguments(error) => write!(
                f,
                "an event of arguments does not decode as the game's `Args` ({error}): queue \
                 the bytes `data::encode` gives for a value of that type, or call `set_args`"
            ),
        }
    }
}

impl std::error::Error for Refused {}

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

    /// Queues an input for the tick it names. A change of arguments is decoded
    /// here: bytes that are not the game's `Args` are refused, and queue nothing.
    pub fn input(&mut self, event: InputEvent) -> Result<(), Refused> {
        self.whole();
        if event.at.0 < self.world.tick {
            return Err(Refused::InputBeforeNow {
                at: event.at,
                now: self.tick(),
            });
        }
        if crate::development::reserved(&event) {
            if crate::development::DELIVERY {
                return Err(Refused::Content(crate::development::delivery()));
            }
            let trace = self.trace.borrow();
            if trace.active && trace.capsule {
                return Err(Refused::Content(crate::development::recording()));
            }
        }
        self.input.check_press(&event)?;
        let at = event.at;
        let args = match &event.kind {
            InputKind::Arguments(bytes) => match self.decode_args(bytes, &Wire::default()) {
                Ok(args) => Some((at, args.clone(), self.pause_value(&*args))),
                Err(_) if self.world.store.work().fault(Fault::AcceptAnyArguments) => return Ok(()),
                Err(error) => return Err(Refused::Arguments(error)),
            },
            _ => None,
        };
        if let InputKind::Content { resource, digest } = event.kind {
            let ops = self.world.schema.registration.content_ops.ok_or_else(|| {
                Refused::Content(crate::content::not_content(
                    resource,
                    self.world.schema.name(resource).unwrap_or("unknown"),
                ))
            })?;
            (ops.edit)(self, resource, digest, at)?;
        }
        self.trace_input(&event);
        let before = self.input.push(event);
        args.into_iter()
            .for_each(|args| self.queued.insert(before, args));
        self.refresh_pause();
        Ok(())
    }

    /// Changes the game's arguments, as an input admitted at the next tick: the
    /// value is queued as an event of its canonical bytes is, so a tick reads
    /// what a save of it holds.
    ///
    /// # Panics
    /// When `A` is not the game's `Args`, or its `decode` refuses what its
    /// `encode` wrote.
    pub fn set_args<A: Data + 'static>(&mut self, args: A) {
        self.whole();
        assert!(
            self.args.is::<A>(),
            "`set_args` takes the game's own `Args` type"
        );
        let kind = InputKind::Arguments(data::encode(&args));
        let event = InputEvent {
            at: self.tick(),
            player: Player(0),
            kind,
        };
        if self.world.store.work().fault(Fault::KeepGivenArguments) {
            let before = self.input.push(event);
            return self
                .queued
                .insert(before, (self.tick(), Rc::new(args), false));
        }
        match self.input(event) {
            Err(Refused::Arguments(error)) => panic!(
                "`set_args` was given a value that `Args::decode` refuses ({error}): make it \
                 read what `Args::encode` writes"
            ),
            admitted => admitted.expect("an event for the next tick is admitted"),
        }
    }

    /// Sends a message for the first unpaused tick. Returns the input door's refusal
    /// before queueing a reserved topic in a delivery or capsule recording.
    pub fn send(&mut self, topic: &str, value: impl Data) -> Result<(), Refused> {
        self.whole();
        let (topic, payload) = (topic.into(), data::encode(&value));
        let kind = InputKind::Message(Inbound { topic, payload });
        let (at, player) = (self.tick(), Player(0));
        self.input(InputEvent { at, player, kind })
    }

    /// Whether the game's declared pause argument is currently set.
    pub fn is_paused(&self) -> bool {
        self.whole();
        #[cfg(debug_assertions)]
        if self.input.fault == Some(crate::input::InputFault::PauseReencodes) {
            let _ = self.pause_value(&*self.args);
        }
        self.paused
    }

    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn inject_input_fault(&mut self, fault: crate::input::InputFault) {
        self.whole();
        match fault {
            crate::input::InputFault::UnsavedPressBuffer => self.input.volatile = Some(Vec::new()),
            crate::input::InputFault::PausePlaysBacklog => self.pause_backlog = Some(0),
            fault => self.input.fault = Some(fault),
        }
    }

    /// Enables tracing until the returned guard is dropped; refuses a second owner.
    pub fn record_inputs(&self) -> InputRecording {
        let mut trace = self.trace.borrow_mut();
        assert!(
            !trace.active,
            "input recording already owned; finish that recorder first"
        );
        trace.next_generation = trace
            .next_generation
            .checked_add(1)
            .expect("recordings exhausted");
        trace.generation = trace.next_generation;
        trace.active = true;
        trace.capsule = false;
        #[cfg(all(test, debug_assertions))]
        if self.trace_fault == 6 {
            trace.generation = 1;
        }
        InputRecording::new(self.trace.clone())
    }
    fn trace_input(&self, event: &InputEvent) {
        let mut trace = self.trace.borrow_mut();
        let active = trace.active;
        #[cfg(test)]
        let active = active || self.trace_fault == 1;
        if active {
            trace.serial = trace.serial.checked_add(1).expect("input cursor exhausted");
            let serial = trace.serial;
            Rc::make_mut(&mut trace.log).push((serial, self.tick(), event.clone()));
        }
    }
    /// The last queued event's opaque cursor; zero means the log's beginning.
    pub fn input_cursor(&self) -> usize {
        self.trace.borrow().log.last().map_or(0, |e| e.0)
    }
    /// Retained events and their canonical enqueue/event bytes.
    #[cfg(debug_assertions)]
    pub fn input_log_usage(&self) -> (usize, usize) {
        log_usage(&self.trace.borrow().log)
    }
    /// Events after a cursor, in enqueue order. A restored or drained cursor is
    /// refused; restart at zero, the log's beginning. Open and load start empty.
    pub fn inputs_queued(&self, since: usize) -> Result<Vec<(Tick, InputEvent)>, &'static str> {
        self.whole();
        let trace = self.trace.borrow();
        #[cfg(test)]
        if self.trace_fault == 3 && since != 0 && !trace.log.iter().any(|e| e.0 == since) {
            panic!("stale cursor");
        }
        let start = if since == 0 {
            0
        } else {
            trace
                .log
                .iter()
                .position(|e| e.0 == since)
                .ok_or("stale input cursor; start again from the log's beginning (0)")?
                + 1
        };
        Ok(trace.log[start..]
            .iter()
            .map(|(_, t, e)| (*t, e.clone()))
            .collect())
    }
    /// Releases the confirmed enqueue prefix after the recorder has consumed it.
    pub fn release_inputs(&self, through: Tick) {
        #[cfg(test)]
        if self.trace_fault == 4 {
            return;
        }
        assert!(
            through.0 < self.confirmed,
            "confirm input before releasing its log"
        );
        Rc::make_mut(&mut self.trace.borrow_mut().log).retain(|e| e.1 > through);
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

    /// The running digest of every message and cue emitted, in order.
    pub fn emitted_digest(&self) -> u64 {
        self.whole();
        self.world.outbox.borrow().digest
    }

    /// Work counted since the last reset. A release build counts nothing.
    pub fn counters(&self) -> Counters {
        self.world.store.work().counters()
    }

    pub fn reset_counters(&self) {
        self.world.store.work().reset();
        self.world.hier.reset();
        self.scopes.reset();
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

    /// Runs the game's `present`: the scopes whose inputs changed since the last
    /// present, and every scope after a load, a restore, or an interrupted present.
    /// An interruption leaves the published looks unchanged and retries whole.
    pub fn present(&mut self, settings: &Settings) -> PresentReport {
        #[cfg(debug_assertions)]
        if settings.prove_present {
            return self.present_all(settings).unwrap_or_else(|e| panic!("{e}"));
        }
        self.present_once(settings)
    }
    fn present_once(&mut self, settings: &Settings) -> PresentReport {
        self.whole();
        let read = Read {
            world: &self.world,
            epochs: &self.epochs,
            recorder: None,
        };
        let report = present::present(
            read,
            &mut self.looks,
            &mut self.scopes,
            settings,
            self.calls.present,
            None,
        );
        #[cfg(debug_assertions)]
        crate::warn::after_present(self, &report);
        report
    }

    /// Presents, then runs every scope into a store of its own and compares. A
    /// difference is a scope that read something it did not declare.
    pub fn present_all(&mut self, settings: &Settings) -> Result<PresentReport, PresentMismatch> {
        let (mut looks, mut scopes) = (self.looks.clone(), self.scopes.clone());
        scopes.settings = None;
        #[cfg(debug_assertions)]
        scopes.faults.set(0);
        #[cfg(all(test, debug_assertions))]
        {
            if self.scopes.faults.get() & (1 << crate::PresentFault::RepackProof as u32) != 0 {
                looks.repack_proof();
            }
            assert!(
                self.looks.storage_matches(&looks),
                "proof clone preserves storage"
            );
        }
        let breaks = self.world.breaks.borrow().clone();
        let report = self.present_once(settings);
        present::present(
            self.read(),
            &mut looks,
            &mut scopes,
            settings,
            self.calls.present,
            Some(breaks),
        );
        match self.looks.first_unlike(&looks) {
            None => Ok(report),
            Some((owner, id)) => {
                let look = self
                    .world
                    .schema
                    .name(id)
                    .map_or(format!("{id:#018x}"), str::to_owned);
                Err(PresentMismatch { owner, look })
            }
        }
    }

    /// Runs the game's `view` for one view, replacing that view's overlay and its
    /// camera. It reads the simulation, so a reader called after each present
    /// runs it there ([`Sim::advance_with`]). A panic as the overlay is replaced
    /// (a look's comparison) leaves it part-way, and the view's next run starts
    /// it over: a consumer of its looks starts over with it.
    pub fn view(&self, view: &mut View, settings: &Settings) -> ViewReport {
        self.whole();
        view.attach(self);
        self.run_view(view, settings, true)
    }

    /// Initializes a view on attachment before advancing, without stepping its rig.
    pub fn prepare_view(&self, view: &mut View, settings: &Settings) {
        self.whole();
        if view.attach(self) {
            self.run_view(view, settings, false);
        }
    }
    fn run_view(&self, view: &mut View, settings: &Settings, step: bool) -> ViewReport {
        let mut tick = view.tick();
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        {
            tick.bake = self.scopes.bake;
        }
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        {
            tick.look_rows = self.scopes.look_rows.as_deref();
        }
        let read_only = self.world.store.read_only();
        (self.calls.view)(&self.read(), &mut tick);
        let run = tick.finish(&self.read(), settings, step);
        drop(read_only);
        let work = self.world.store.work();
        let forget = work.fault(Fault::CameraForgetsBefore);
        view.apply(run, forget, work.fault(Fault::ViewKeepsLooks))
    }

    /// The looks `present` declared.
    pub fn looks(&self) -> &Looks {
        &self.looks
    }

    /// The revision the last present read up to.
    #[cfg(debug_assertions)]
    pub(crate) fn presented(&self) -> crate::Revision {
        self.scopes.since()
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
