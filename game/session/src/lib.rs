//! One session: a world, its renderer, its views and what leaves the world (LLP 1183
//! D10, D11; LLP 1183.000 F2, F3, F8). The browser's shell and the window's shell
//! each hold one, and reach the world only through it. It holds no window, browser,
//! clock source or thread, and is `!Send`, as a `Sim` is.
//!
//! Every operation runs under one driver: a panic poisons the session, the call that
//! panicked returns its message, and every later call the poisoned refusal. A host
//! that cannot catch a panic (a page whose panics abort) reads `poisoned` after it.
#![forbid(unsafe_code)]
mod clock;
mod deliver;
mod origin;
mod publications;
#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
pub use origin::split_with_content;
#[cfg(not(target_arch = "wasm32"))]
pub use origin::NativeProducers;
pub use origin::Origin;
pub use publications::PublicationReader;
#[doc(hidden)]
pub mod refusal;
mod report;
mod seed;
pub use seed::Seed;

pub use arrive::{supported_encodings, Arrive, Arrives, BOUND};
pub use clock::Clock;
pub use deliver::KEPT;

pub use deliver::Seed as DeliverySeed;
pub use deliver::{Entry, Reader, Unread};
pub use devices::POINTER_MOTION;

pub use devices::PointerButton;
pub use devices::{At, AxisConfig, Bindings, DeviceEvent, GamepadAxis, GamepadButton, Held, Pad};
pub use exact_game_core as core;
pub use exact_game_render_core::{Adding, Renderer};
pub use refusal::Refusal;
pub use views::{IndexedViews, ViewStorage};

use exact_game_core::data;
#[cfg(not(target_arch = "wasm32"))]
use exact_game_core::data::refusal::Fragment;
use exact_game_core::{Identity, InputEvent, InputKind, Settings, Sim};
use exact_game_core::{Size, Tick, View, ViewId};
use exact_gpu_device::{Capabilities, Command, Format, Frame, Handle, PresentTarget, SampleCount};
use exact_gpu_device::{SurfaceId, TextureDesc, TextureUsage};
#[cfg(not(target_arch = "wasm32"))]
use std::panic::AssertUnwindSafe;

#[cfg(not(target_arch = "wasm32"))]
use std::panic::catch_unwind;

/// The ticks one reading of the clock may run: after a stall, no more.
pub const CAP: u64 = 4;
/// The most pixels a view's target has a side.
pub const MOST: u32 = 8192;

/// A view's size in points, its pixels a point, and the target it draws to.
#[derive(Clone, Copy)]
pub struct Seat {
    pub size: Size,
    pub scale: f32,
    target: Handle<()>,
}

/// One world, the renderer with the game's producers, the views with their targets,
/// the commands pending for the next frame, the device generation, where the world
/// came from, its live clock and its deliveries.
pub struct Session<V: ViewStorage = IndexedViews> {
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    look_rows: Option<std::rc::Rc<core::LookRows>>,
    sim: Option<Sim>,
    renderer: Option<Renderer>,
    /// The views, and beside each its seat.
    views: Vec<View>,
    seats: Vec<Seat>,
    view_slots: V,
    #[cfg(debug_assertions)]
    view_visits: std::cell::Cell<usize>,
    #[cfg(debug_assertions)]
    view_lookup_work: std::cell::OnceCell<std::rc::Rc<std::cell::Cell<usize>>>,
    pending: Vec<Command>,
    targets: u32,
    generation: u32,
    lifetime: u64,
    capabilities: Capabilities,
    origin: Option<Origin>,
    clock: Clock,
    nudged: bool,
    poisoned: bool,
    sort: data::SortScratch,
    // Installed by making a reader, so a session nothing reads links no delivery.
    deliver: Option<fn(&mut Session<V>)>,
    queue: Option<Box<dyn std::any::Any>>,
    // Installed by `devices`, so a session no host gives device events links none.
    devices: Option<Box<dyn std::any::Any>>,
    // Installed with them: reconciles a restored world with them (`rewound`), or
    // before a tick one a load left due.
    restored: Option<Restored<V>>,
    // Installed only by a host restoring from its durable store. Taking it queues
    // the saved controls' releases before input admitted after the restore.
    resume: Option<(Resume<V>, Vec<InputEvent>)>,
    #[cfg(not(target_arch = "wasm32"))]
    volumes: Vec<Volume>,
    // Installed by `shelve`: a step of its arrival, and what it steps; kept once
    // `start` has arrived, which `arriving` says has not.
    arrive: Option<(Step<V>, Box<dyn std::any::Any>)>,
    arriving: bool,
    // Installed by `tape`, with how a tick runs and an event is admitted through it, so a
    // session with none links neither.
    tape: Option<Box<dyn Tape>>,
    taped: Option<Taped<V>>,
    /// The tape supplies the world's inputs, and the device rules are suspended.
    supplied: bool,
    /// A seeded failure; a release build ignores it.
    #[doc(hidden)]
    pub seed: Option<Seed>,
    /// Whether `make`'s renderer records selections (`record_shader_selections`).
    #[cfg(not(target_arch = "wasm32"))]
    record_selections: bool,
    /// True while adopted under `Policy::Staged` before `commit_staged` (`LLP 1229` D4 Slice 1).
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    staged: bool,
    /// Lazily retained CoW fork from `probe_fork` (`LLP 1183.009 §4`, serialized only on witness diff).
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    probe_fork: Option<Sim>,
    /// Seeded reload fault for W1 checks.
    #[cfg(debug_assertions)]
    reload_seed: Option<ReloadSeed>,
}

/// A step of an arrival that has not finished.
type Step<V> = fn(&mut Session<V>) -> Result<(), Refusal>;

/// How a taped session runs ticks, admits an event, and queues a held move.
type Taped<V> = (
    fn(&mut Session<V>, u64) -> Result<(), Refusal>,
    fn(&mut Session<V>, InputEvent) -> Result<(), Refusal>,
    fn(&mut Session<V>, usize, InputEvent) -> Result<(), Refusal>,
);
/// Reconciles controls after a durable restore.
type Resume<V> = fn(&mut Session<V>, Vec<InputEvent>) -> Result<(), Refusal>;

/// Runs the device rules when advancing, inspecting, saving a checkpoint or rewinding.
type Restored<V> = fn(&mut Session<V>, devices::DeviceTurn) -> Result<(), Refusal>;

/// Runs `$body` with `$s` as one call of the session. A poisoned session refuses
/// it. Natively a panic in it is caught: the session stays poisoned and the call
/// returns the panic's message. In a page panics abort, and the host reads that
/// the session is poisoned.
macro_rules! call {
    ($session:expr, |$s:ident| $body:block) => {{
        let $s = &mut *$session;
        $s.call_driver()?;
        #[cfg(target_arch = "wasm32")]
        let done: Result<_, Refusal> = (|| $body)();
        #[cfg(not(target_arch = "wasm32"))]
        let done: Result<_, Refusal> = match catch_unwind(AssertUnwindSafe(|| $body)) {
            Ok(done) => done,
            Err(payload) => return Err(panicked(&*payload)),
        };
        $s.poisoned = false;
        done
    }};
}

mod arrive;
mod devices;
mod held;
mod hosted;
mod live;
pub use live::Turn;
#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
mod reload;
#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
pub use reload::ForkProbe;
#[cfg(debug_assertions)]
pub use reload::ReloadSeed;
#[cfg(not(target_arch = "wasm32"))]
mod keys;
#[cfg(not(target_arch = "wasm32"))]
mod settings;
mod tape;
use tape::contact;
pub use tape::Tape;
mod views;
#[cfg(not(target_arch = "wasm32"))]
pub use settings::{PlayerSettings, Volume};

/// The refusal of a call that panicked, with the panic's text.
#[cfg(not(target_arch = "wasm32"))]
fn panicked(payload: &(dyn std::any::Any + Send)) -> Refusal {
    if let Some(fragment) = payload.downcast_ref::<Fragment>() {
        return Refusal {
            code: fragment.data.code,
            sentence: fragment.to_string(),
            #[cfg(test)]
            data: fragment.data.clone(),
        };
    }
    let text = payload.downcast_ref::<String>().map(String::as_str);
    let text = text.or_else(|| payload.downcast_ref::<&str>().copied());
    refusal::panicked_with(text.unwrap_or("a panic with no text").into())
}

impl Session {
    /// An empty session for a device in `generation`; `lifetime` names its renderer
    /// (`Renderer::new`). `make` gives it a world.
    pub fn new(generation: u32, lifetime: u64) -> Self {
        Self::with_views(generation, lifetime, IndexedViews::default())
    }
}

impl Session<()> {
    /// An empty session for a host that can attach one view.
    pub fn new_single(generation: u32, lifetime: u64) -> Self {
        Self::with_views(generation, lifetime, ())
    }
}

impl<V: ViewStorage> Session<V> {
    fn with_views(generation: u32, lifetime: u64, view_slots: V) -> Self {
        Self {
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            look_rows: None,
            sim: None,
            renderer: None,
            views: vec![],
            seats: vec![],
            view_slots,
            #[cfg(debug_assertions)]
            view_visits: Default::default(),
            #[cfg(debug_assertions)]
            view_lookup_work: Default::default(),
            pending: vec![],
            targets: 0,
            generation,
            lifetime,
            capabilities: Capabilities::default(),
            origin: None,
            clock: Clock::default(),
            nudged: false,
            poisoned: false,
            sort: data::SortScratch::new(),
            #[cfg(web_seed_linked)]
            deliver: Some(deliver::deliver),
            #[cfg(not(web_seed_linked))]
            deliver: None,
            queue: None,
            devices: None,
            restored: None,
            resume: None,
            #[cfg(not(target_arch = "wasm32"))]
            volumes: vec![],
            arrive: None,
            arriving: false,
            tape: None,
            taped: None,
            supplied: false,
            seed: None,
            #[cfg(not(target_arch = "wasm32"))]
            record_selections: false,
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            staged: false,
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            probe_fork: None,
            #[cfg(debug_assertions)]
            reload_seed: None,
        }
    }

    #[doc(hidden)]
    pub fn seeded(&self, _seed: Seed) -> bool {
        #[cfg(debug_assertions)]
        return self.seed == Some(_seed);
        #[cfg(not(debug_assertions))]
        false
    }

    /// Enters a call: refuses it if a panic poisoned the session, and marks the
    /// session poisoned until the call returns ([`call!`]).
    #[inline(never)]
    fn call_driver(&mut self) -> Result<(), Refusal> {
        self.healthy()?;
        self.poisoned = true;
        Ok(())
    }

    /// Refuses if a panic poisoned the session: a host checks this before a refusal
    /// of its own, so a poisoned session refuses every call alike.
    #[inline]
    pub fn healthy(&self) -> Result<(), Refusal> {
        match self.poisoned && !self.seeded(Seed::ClearsPoison) {
            true => Err(refusal::panicked()),
            false => Ok(()),
        }
    }

    /// Whether a panic poisoned the session.
    #[inline]
    pub fn poisoned(&self) -> bool {
        self.poisoned
    }

    fn ready(&self) -> Result<(), Refusal> {
        self.sim
            .as_ref()
            .map(drop)
            .ok_or_else(refusal::world_absent)
    }

    fn sim_mut(&mut self) -> &mut Sim {
        self.sim.as_mut().expect("checked ready")
    }

    /// Records the GPU capabilities the host granted before `make` creates the renderer.
    #[inline]
    pub fn set_capabilities(&mut self, capabilities: Capabilities) {
        self.capabilities = capabilities;
    }

    /// The GPU capabilities the host granted for this session.
    #[inline]
    pub fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    /// Makes the world the origin `of` gives, which it calls under the session's
    /// guard, as it calls everything of the game's; refuses a second world, or
    /// what `of` or the core refuses.
    #[inline]
    pub fn make(&mut self, of: impl FnOnce() -> Result<Origin, Refusal>) -> Result<(), Refusal> {
        let capabilities = self.capabilities;
        self.make_with(of, |generation, lifetime| {
            Renderer::new(capabilities, generation, lifetime)
        })
    }

    /// Makes a world with the renderer its host constructs, under the same session guard.
    #[inline]
    pub fn make_with(
        &mut self,
        of: impl FnOnce() -> Result<Origin, Refusal>,
        renderer: impl FnOnce(u32, u64) -> Renderer,
    ) -> Result<(), Refusal> {
        self.make_using(|generation, lifetime| Ok((of()?, renderer(generation, lifetime))))
    }

    /// Makes a world for a mount's encoded output format. Selects that format
    /// before the game is constructed or its producers register. Only
    /// `Rgba8Unorm` and `Bgra8Unorm` are admitted.
    #[inline]
    pub fn make_with_format(
        &mut self,
        format: Format,
        of: impl FnOnce() -> Result<Origin, Refusal>,
        renderer: impl FnOnce(u32, u64) -> Renderer,
    ) -> Result<(), Refusal> {
        self.make_using(|generation, lifetime| {
            let mut renderer = renderer(generation, lifetime);
            renderer
                .set_target_format(format)
                .map_err(refusal::registration)?;
            Ok((of()?, renderer))
        })
    }

    #[inline]
    fn make_using(
        &mut self,
        make: impl FnOnce(u32, u64) -> Result<(Origin, Renderer), Refusal>,
    ) -> Result<(), Refusal> {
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
            origin.accepts = sim.identity_acceptance();
            #[cfg(web_seed_devices)]
            {
                s.devices = Some(devices::installed::<true>(Bindings::new(), &sim));
                s.restored = Some(devices::restored::<true, V>);
            }
            s.clock = Clock::rated(sim.world().hz());
            s.clock.seed = s.seed;
            (s.sim, s.renderer, s.origin) = (Some(sim), Some(renderer), Some(origin));
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            s.lend_look_rows();
            // The start is an input: a live clock runs at least until the first tick.
            s.nudged = true;
            Ok(())
        })
    }

    /// The target a view of `[width, height]` points at `scale` pixels a point
    /// draws: `round(points × scale)` pixels a side, as `View::size_pixels` makes
    /// it. Refuses a side of no pixels or more than [`MOST`], or a size or scale
    /// that is not finite and positive.
    pub fn pixels(&self, points: [f32; 2], scale: f32) -> Result<[u32; 2], Refusal> {
        let size = self.size(points, scale)?;
        within(self.sides(&View::new(ViewId(0), size, scale), size, scale))
    }

    /// The sides of the target of `view`, of `size` points at `scale`: the view's
    /// own rule.
    fn sides(&self, view: &View, size: Size, scale: f32) -> [u32; 2] {
        match self.seeded(Seed::Truncates) {
            true => [size.width, size.height].map(|v| (v * scale) as u32),
            false => view.size_pixels(),
        }
    }

    fn size(&self, [width, height]: [f32; 2], scale: f32) -> Result<Size, Refusal> {
        if self.seeded(Seed::OldSizeRule) {
            let whole = |v: f32| v.is_finite() && v > 0. && v <= 8192. && v.fract() == 0.;
            if whole(width) && whole(height) && scale.is_finite() && scale > 0. {
                let (width, height) = (width / scale, height / scale);
                return Ok(Size { width, height });
            }
            return Err(refusal::invalid_size());
        }
        let positive = |v: f32| v.is_finite() && v > 0.;
        match positive(width) && positive(height) && positive(scale) {
            true => Ok(Size { width, height }),
            false => Err(refusal::invalid_size()),
        }
    }

    /// A view's size and scale.
    pub fn seat(&self, id: ViewId) -> Result<&Seat, Refusal> {
        Ok(&self.seats[self.at(id)?])
    }

    /// A view.
    pub fn view(&self, id: ViewId) -> Result<&View, Refusal> {
        Ok(&self.views[self.at(id)?])
    }

    /// A target index no view has held; refuses once they are exhausted.
    fn fresh(&mut self) -> Result<u32, Refusal> {
        if self.targets + 1 >= exact_game_render_core::HANDLE_BASE {
            return Err(refusal::targets_exhausted());
        }
        self.targets += 1;
        Ok(self.targets - 1)
    }

    /// Makes view `at` a target at `index` in the session's generation.
    fn make_target(&mut self, at: usize, index: u32) {
        let points = self.seeded(Seed::TargetInPoints);
        let Seat { size, scale, .. } = self.seats[at];
        let [width, height] = match points {
            true => [size.width as u32, size.height as u32],
            false => self.sides(&self.views[at], size, scale),
        };
        self.seats[at].target = Handle::new(index, self.generation);
        let usage = TextureUsage::RENDER_ATTACHMENT
            | TextureUsage::COPY_SRC
            | TextureUsage::TEXTURE_BINDING;
        let renderer = self.renderer.as_mut().expect("checked ready");
        let format = renderer.target_format();
        if index == 0 {
            renderer
                .set_target_format(format)
                .expect("current target format");
        }
        let desc = TextureDesc {
            size: exact_gpu_device::Size { width, height },
            format,
            samples: SampleCount::One,
            usage,
            layers: 0,
        };
        let handle = Handle::new(index, self.generation);
        self.pending.push(Command::CreateTexture(handle, desc));
    }

    fn sync(&mut self, n: u64) {
        if self.arriving && !self.seeded(Seed::ShowsArriving) {
            return;
        }
        let mut views: Vec<&mut View> = self.views.iter_mut().collect();
        let (renderer, sim) = (self.renderer.as_mut(), self.sim.as_mut());
        let (renderer, sim) = renderer.zip(sim).expect("checked ready");
        renderer.advance(sim, &mut views, n, &Settings::default());
        self.invalidate_view_work();
    }

    /// Replaces presentation's rows, presenting without input or a tick.
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub fn install_look_rows(&mut self, rows: core::LookRows) -> Result<(), Refusal> {
        call!(self, |s| {
            s.put_look_rows(rows);
            Ok(())
        })
    }

    /// Reads a part for this build's description before changing any row.
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub fn install_look_part<A: core::authoring::Authored>(
        &mut self,
        description: u64,
        part: &core::LookPart,
    ) -> Result<(), Refusal> {
        call!(self, |s| {
            let rows = part
                .read::<A>(description)
                .map_err(refusal::content_error)?;
            s.put_look_rows(rows);
            Ok(())
        })
    }

    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    fn put_look_rows(&mut self, rows: core::LookRows) {
        self.look_rows = Some(std::rc::Rc::new(rows));
        self.lend_look_rows();
        if self.sim.is_some() {
            self.sync(0);
        }
    }

    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    fn lend_look_rows(&mut self) {
        if let Some((sim, rows)) = self.sim.as_mut().zip(self.look_rows.as_ref()) {
            sim.lend_look_rows(rows.clone());
        }
    }

    fn target_of(&self, at: usize) -> PresentTarget {
        let handle = self.seats[at].target;
        PresentTarget::Surface {
            surface: SurfaceId(self.views[at].id().0),
            texture: Handle::new(handle.index, handle.generation),
        }
    }

    /// The target a view's frame is presented as.
    pub fn target(&self, id: ViewId) -> Result<PresentTarget, Refusal> {
        Ok(self.target_of(self.at(id)?))
    }

    /// Detaches a view: what retires its target, for submission.
    #[inline]
    pub fn detach(&mut self, id: ViewId) -> Result<Frame, Refusal> {
        call!(self, |s| {
            s.ready()?;
            let at = s.at(id)?;
            s.retire(at, true);
            let mut affected = Vec::new();
            s.renderer
                .as_mut()
                .expect("checked ready")
                .forget_with_changes(id, &mut affected);
            s.remove_view(id, at, affected);
            Ok(s.made())
        })
    }

    /// What was made or retired since it was last asked, for submission before the
    /// next frame.
    #[inline]
    pub fn made(&mut self) -> Frame {
        let commands = std::mem::take(&mut self.pending);
        Frame {
            commands,
            bytes: vec![],
        }
    }

    /// Admits one event; an event for a tick that has run is refused.
    #[inline]
    pub fn input(&mut self, event: InputEvent) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            s.run_resume_before_input()?;
            let arguments = matches!(&event.kind, InputKind::Arguments(_));
            s.queue(event)?;
            if arguments {
                s.withdraw_if_paused()?;
            }
            s.nudged = true;
            Ok(())
        })
    }

    /// Runs `n` ticks, presents the last two to every view, and delivers what that
    /// confirmed. No clock is read.
    #[inline]
    pub fn advance(&mut self, n: u64) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            s.advance_by(n)
        })
    }

    fn advance_by(&mut self, n: u64) -> Result<(), Refusal> {
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        if self.staged && n > 0 {
            return Err(reload::staged_advance_refused());
        }
        if let Some(arrive) = self.arrive.as_ref().map(|a| a.0).filter(|_| self.arriving) {
            return arrive(self);
        }
        self.follow(devices::DeviceTurn::advancing(n))?;
        if n > 0 {
            self.settle()?;
        }
        let before = self.sim_mut().tick();
        let advanced = match self.taped.filter(|_| n > 0) {
            Some((run, ..)) => run(self, n),
            None => {
                self.sync(n);
                Ok(())
            }
        };
        if self.sim_mut().tick() != before {
            self.clock.unsettled();
        }
        advanced?;
        self.withdraw_if_paused()?;
        self.nudged &= n == 0;
        self.deliver();
        Ok(())
    }

    /// What `f` reads of the world, under the session's guard: `f` may be the
    /// game's, and a panic in it poisons the session.
    #[inline]
    pub fn read<T>(&mut self, f: impl FnOnce(&Sim) -> T) -> Result<T, Refusal> {
        call!(self, |s| {
            s.ready()?;
            Ok(f(s.sim.as_ref().expect("checked ready")))
        })
    }

    /// The world's hash.
    #[inline]
    pub fn hash(&mut self) -> Result<u64, Refusal> {
        call!(self, |s| {
            s.ready()?;
            Ok(s.sim.as_ref().expect("checked ready").hash())
        })
    }

    /// The world's save, with the moves held for the next tick.
    #[inline]
    pub fn save(&mut self) -> Result<Vec<u8>, Refusal> {
        call!(self, |s| {
            s.ready()?;
            if s.seeded(Seed::SaveFlushesHeld) {
                s.commit()?;
            }
            let sim = s.sim.as_mut().expect("checked ready");
            #[cfg(debug_assertions)]
            let dropped = (s.seed == Some(Seed::SaveDropsHeld)).then(|| sim.held_moves().clone());
            #[cfg(debug_assertions)]
            sim.held_moves().retain(|_| dropped.is_none());
            let save = sim.save();
            #[cfg(debug_assertions)]
            if let Some(dropped) = dropped {
                *sim.held_moves() = dropped;
            }
            Ok(save)
        })
    }

    /// `save` followed by the content the world resolves from and that content's
    /// length: what a load takes for a game that supplies content
    /// ([`Origin::supplied`]), as its saves name content by digest.
    pub fn with_content(&self, save: &[u8]) -> Vec<u8> {
        let mut with = data::Writer::new();
        with.raw(save);
        let source = self.sim().and_then(Sim::content).unwrap_or_default();
        let mut n = 0;
        source.each(|_, _| n += 1);
        with.len(n);
        source.each(|digest, bytes| {
            with.u64(digest);
            with.bytes(bytes);
        });
        with.u32((with.as_bytes().len() - save.len()) as u32);
        with.into_bytes()
    }

    /// Replaces the world with a save of this game, presents it to every view and
    /// delivers; refuses a save of another game's logic or content by its identity,
    /// and leaves the world as it was.
    #[inline]
    pub fn load(&mut self, bytes: &[u8]) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            let origin = s.origin.as_ref().expect("made with the world");
            let saved = Sim::identity_of(bytes);
            let saved = saved.map_err(|e| refusal::load_failed(refusal::load_error(e)))?;
            let ours = origin.identity;
            if saved != ours
                && !origin.accepts.is_some_and(|accepts| {
                    accepts(s.sim.as_ref().expect("checked ready"), saved, ours)
                })
                && !s.seeded(Seed::LoadAnyIdentity)
            {
                let Identity { logic, content } = saved;
                return Err(refusal::load_identity(logic, content));
            }
            let sim = match s.seeded(Seed::LoadStartsOver) {
                true => (origin.new)(&origin.args, origin.seed, ours)?,
                false => (origin.load)(bytes)?,
            };
            // A queue that has delivered nothing yet learns the world it replaces.
            if !s.seeded(Seed::LateBind) {
                s.deliver();
            }
            s.sim = Some(sim);
            s.resume = None;
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            {
                s.probe_fork = None;
            }
            if let Some(rules) = s.restored {
                rules(s, devices::DeviceTurn::Load)?;
            }
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            s.lend_look_rows();
            s.nudged = true;
            s.sync(0);
            s.deliver();
            Ok(())
        })
    }

    /// After a lost device: `rebuild` makes the renderer's new generation, before
    /// each view's target is made again in it. What `rebuild` refuses changes
    /// nothing of the session's: its generation and pending commands stay.
    #[inline]
    pub(crate) fn rebuild_inner(
        &mut self,
        generation: u32,
        rebuild: impl FnOnce(&mut Renderer, u32) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            if generation <= s.generation {
                return Err(refusal::stale_generation());
            }
            if s.seeded(Seed::RebuildCommitsFirst) {
                (s.generation, s.pending) = (generation, vec![]);
            }
            rebuild(s.renderer.as_mut().expect("checked ready"), generation)?;
            (s.generation, s.pending) = (generation, vec![]);
            s.invalidate_view_work();
            // Each view's target is made again at its index, in the new generation.
            for at in 0..s.seats.len() {
                s.make_target(at, s.seats[at].target.index);
            }
            #[cfg(debug_assertions)]
            if s.seeded(Seed::RebuildForgetsHeld) {
                devices::forget(s);
            }
            // The producers' rows are written to the new device before it shows a
            // frame: `start` arrives again, and the clock stops until it has. With
            // nothing to write, the next step ends it.
            s.arriving |= s.arrive.is_some() && !s.seeded(Seed::RebuildLeavesGateOpen);
            Ok(())
        })
    }

    /// The world, to read; none before `make` or once poisoned.
    #[inline]
    pub fn sim(&self) -> Option<&Sim> {
        self.sim.as_ref().filter(|_| !self.poisoned)
    }

    /// The tick the next advance runs; none before `make` or once poisoned.
    #[inline]
    pub fn next_tick(&self) -> Option<Tick> {
        self.sim().map(Sim::tick)
    }

    /// Hands what left the ticks confirmed since the last delivery to the readers,
    /// if the session has any: the session is the host, and owns delivery.
    fn deliver(&mut self) {
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        if self.staged && !self.deliver_while_staged() {
            return;
        }
        if let Some(deliver) = self.deliver {
            deliver(self)
        }
    }

    /// Whether a reader was made, so the session keeps what leaves the world.
    pub fn reading(&self) -> bool {
        self.queue.is_some()
    }

    /// Makes a reader of the session's deliveries (LLP 1183.000 F2): from the next
    /// on, each is kept until every reader has read it, or [`KEPT`] more followed.
    #[inline]
    pub fn reader(&mut self) -> Reader {
        deliver::queue(self).reader()
    }

    /// Hands `reader` the world and what it has not read, once, in order: after
    /// leaving more than [`KEPT`] deliveries unread, how many it lost and all that
    /// is kept. Refuses a reader another session made.
    #[inline]
    pub fn take(
        &mut self,
        reader: &Reader,
        f: &mut dyn FnMut(&Sim, Unread<'_>),
    ) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            deliver::take(s, reader, f).ok_or_else(refusal::reader_foreign)
        })
    }

    #[doc(hidden)]
    #[inline]
    pub fn seed_delivery(&mut self, seed: DeliverySeed) {
        deliver::seed(self, seed);
    }

    /// A check's rollback: holds confirmation and keeps a checkpoint to go back to.
    #[inline]
    pub fn hold(&mut self) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            deliver::hold(s);
            Ok(())
        })
    }

    /// Goes back to the held checkpoint and presents it to every view.
    #[inline]
    pub fn rewind(&mut self) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            deliver::rewind(s)?;
            s.follow(devices::DeviceTurn::Rewind)?;
            s.sync(0);
            Ok(())
        })
    }

    /// Confirms every tick run, and delivers what that confirmed.
    #[inline]
    pub fn confirm(&mut self) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            let sim = s.sim_mut();
            let through = Tick(sim.tick().0.saturating_sub(1));
            sim.confirm(through).map_err(refusal::refused_error)?;
            s.deliver();
            Ok(())
        })
    }
}

/// Refuses a target with a side of no pixels or more than [`MOST`].
#[inline(never)]
fn within(pixels: [u32; 2]) -> Result<[u32; 2], Refusal> {
    match pixels.iter().all(|p| (1..=MOST).contains(p)) {
        true => Ok(pixels),
        false => Err(refusal::invalid_size()),
    }
}

/// Hands the renderer to a game's producers, and refuses a lit view's statement
/// they made that it refuses.
#[inline]
fn stated(producers: impl FnOnce(&mut Renderer), renderer: &mut Renderer) -> Result<(), Refusal> {
    producers(renderer);
    renderer.unlit().map_err(refusal::content_error)
}
