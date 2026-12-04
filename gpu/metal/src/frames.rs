//! The frame thread's pacing interface on the Metal executor (LLP 1187 D7,
//! LLP 1187.000 A2, LLP 1187.001 B4). The frame thread is the pacing thread:
//! the display link is in that thread's own run loop, in a mode that holds the
//! link and one wake source, and a wait is a run of that loop. So the link's
//! delegate is called on the frame thread, inside `wait`, and every call on
//! the link has happened when it returns. What is decided is
//! `machine::Machine`'s to decide; this is the glue, which tells the machine
//! each event and carries out what it answers. Its clock is the display's,
//! the one the link's targets and a drawable's presented time are read on, in
//! nanoseconds.
#[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
mod consumer_tests;
mod machine;
#[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
mod source_tests;
#[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
pub(super) mod tests;

use super::*;
use machine::{Act, Effects, Ended, Extent, Limits, Link, Machine, Status, Step, Token};
use objc2_quartz_core::CAMetalDrawable;
use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;

pub(super) use machine::{Older, Refusal};

/// The machine's number on a display: the fifth update in a row of another
/// extent than the frame's is refused.
const LIMITS: Limits = Limits {
    stale: surface::STALE_EXTENTS,
};

/// How long after its last poll a device is polled again for a completion that
/// may tell no wake: of a buffer with no handler of this executor's, of one with
/// a handler while the wake is unknown, or of one that `poll_by` takes for them.
const UNANNOUNCED_POLL: u64 = 4_000_000;

/// How long one native run lasts, in seconds, with `left` nanoseconds to its
/// instant, or none. Core Foundation gives a run of sixteen years no timeout.
fn slice(left: Option<u64>) -> f64 {
    (left.unwrap_or(u64::MAX) as f64 / 1e9).min(1.0e8)
}

/// What ends the frame thread's wait from any thread. A host makes one before
/// its frame thread exists, makes the thread's wake with [`Self::signal`], and
/// makes the executor with it on the frame thread.
#[derive(Clone, Default)]
pub struct MetalInterrupt(Arc<ffi::Interrupt>);

impl MetalInterrupt {
    pub fn new() -> Self {
        Self::default()
    }

    /// The interrupt a wake is made with (`NoticeWake::with_signal`): each
    /// signal of that wake ends the wait in progress, or the next. The wake
    /// keeps no interrupt, which keeps the wake.
    pub fn signal(&self) -> impl Fn() + Send + Sync + 'static {
        let interrupt = Arc::downgrade(&self.0);
        move || interrupt.upgrade().map_or((), |raised| raised.raise())
    }
}

/// What a completed command buffer says to the frame thread, on a thread of
/// Metal's: its wake is told of a reply of the generation served.
pub(super) fn completed(
    interrupt: &ffi::Interrupt,
    generation: u32,
    reads: bool,
    status: Option<MTLCommandBufferStatus>,
) {
    let status = match status {
        None => Status::Unread,
        Some(MTLCommandBufferStatus::Error) => Status::Failed,
        Some(_) => Status::Completed,
    };
    if machine::announces(reads, status) {
        interrupt.replied(generation);
    }
}

/// The frame thread's own: the machine, the drawables its tokens name, and
/// the link of the source followed. Nothing here is reached from another
/// thread.
pub(super) struct Core {
    machine: RefCell<Machine>,
    drawables: RefCell<Vec<(Token, Obj<dyn CAMetalDrawable>)>>,
    tokens: Cell<u64>,
    link: RefCell<Option<(u32, Rc<ffi::FrameLink>)>>,
    interrupt: Arc<ffi::Interrupt>,
    /// What a check plants in the glue and reads of it.
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
    tap: RefCell<tests::Tap>,
}

impl Core {
    fn remove(&self, token: Token) -> Option<Obj<dyn CAMetalDrawable>> {
        let mut drawables = self.drawables.borrow_mut();
        let at = drawables.iter().position(|held| held.0 == token)?;
        Some(drawables.swap_remove(at).1)
    }

    /// Tells the machine one event at the display's instant and carries out
    /// what it answers, before returning.
    fn tell<T>(&self, event: impl FnOnce(&mut Machine, u64) -> (T, Effects)) -> T {
        let now = feedback::now();
        let (answer, effects) = event(&mut self.machine.borrow_mut(), now);
        self.carry(effects);
        answer
    }

    /// Releases the drawables named and asks the link what was decided. A
    /// link that refuses is its source's fault, and is left paused.
    fn carry(&self, effects: Effects) {
        for token in effects.release.into_iter().flatten() {
            drop(self.remove(token));
        }
        let Some((asked, source)) = effects.link.zip(self.machine.borrow().followed()) else {
            return;
        };
        if let Err(why) = self.ask(asked) {
            let fault = self.machine.borrow_mut().fault(source, why);
            for token in fault.release.into_iter().flatten() {
                drop(self.remove(token));
            }
            let _ = self.ask(Link::Pause);
        }
    }

    /// Asks the followed link, where there is one.
    fn ask(&self, asked: Link) -> Result<(), String> {
        let Some((_, link)) = self.link.borrow().clone() else {
            return Ok(());
        };
        match asked {
            Link::Pause => link.pause(),
            Link::Resume => link.resume(),
            Link::Rate(hz) => link.rate(hz as f32),
        }
    }

    /// The followed link's update, in its delegate on the frame thread.
    fn update(&self, source: u32, drawable: Obj<dyn CAMetalDrawable>, target: f64, due: f64) {
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        tests::Tap::called(&self.tap, target);
        let token = Token(self.tokens.get() + 1);
        self.tokens.set(token.0);
        self.drawables.borrow_mut().push((token, drawable));
        let at = feedback::nanos(target).zip(feedback::nanos(due));
        self.tell(|machine, now| ((), machine.update(source, now, at, token)));
    }

    /// What a link's delegate reported from where it was called is the
    /// machine's to hear, on the frame thread.
    fn faults(&self) {
        if let Some((source, why)) = self.interrupt.take_fault() {
            self.tell(|machine, _| ((), machine.fault(source, why)));
        }
    }

    /// Whether the bound update's drawable has the extent `pixels`, as the
    /// machine counts it.
    fn fits(&self, pixels: [u32; 2]) -> bool {
        let Some(token) = self.machine.borrow().held() else {
            return false;
        };
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        if let Some(seeded) = self.tap.borrow().extent.clone() {
            return self.machine.borrow_mut().fits(seeded, pixels);
        }
        let held = self.drawables.borrow();
        let extent = match held.iter().find(|held| held.0 == token) {
            None => Extent::Unread("the bound update's drawable is gone".into()),
            // A drawable with no texture is no empty slot.
            Some((_, drawable)) => match ffi::native("read the bound drawable's extent", || {
                ffi::drawable_texture(drawable).map(|texture| [texture.width(), texture.height()])
            }) {
                Ok(Some(extent)) => Extent::Is(extent),
                Ok(None) => Extent::Untextured,
                Err(why) => Extent::Unread(why),
            },
        };
        drop(held);
        self.machine.borrow_mut().fits(extent, pixels)
    }
}

/// The delegate of a followed link. The link was added to the frame thread's
/// run loop, so it is called there, inside a wait's run; called anywhere else
/// it touches nothing of the frame thread's and reports that. Its whole body
/// is inside both boundaries, and so is its report of a failure.
fn delegate(core: &Rc<Core>, source: u32) -> ffi::Updates {
    let frame = std::thread::current().id();
    let (owner, interrupt) = (Rc::downgrade(core), core.interrupt.clone());
    Box::new(move |_, update| {
        let body = || {
            if std::thread::current().id() != frame {
                return Err("the display link called its delegate off the thread whose run loop it was added to; fix: detach the layer and attach it again".to_string());
            }
            let (drawable, target) = (update.drawable(), update.targetPresentationTimestamp());
            if let Some(core) = owner.upgrade() {
                #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
                core.tap().deadline(update.targetTimestamp());
                core.update(source, drawable, target, update.targetTimestamp());
            }
            // The run ends at every update: the wait looks again.
            ffi::end_run();
            Ok(())
        };
        ffi::bounded("display link update", body, |why| {
            interrupt.faulted(source, why)
        });
    })
}

/// A surface's way to the executor that follows it: a present takes the bound
/// update's drawable through it, and the surface's end is the source's.
#[derive(Clone)]
pub(super) struct Followed {
    core: Rc<Core>,
    source: u32,
}

impl Followed {
    /// The drawable of the update bound, for the one present that shows it, if
    /// it has the extent `frame`. One of another extent stays bound, and is
    /// counted as `fits` counts it.
    pub fn take(&self, frame: [u32; 2]) -> Option<Obj<dyn CAMetalDrawable>> {
        if !self.core.fits(frame) {
            return None;
        }
        let token = self.core.machine.borrow_mut().take()?;
        self.core.remove(token)
    }

    /// Whether a present would find the bound update's drawable.
    pub fn holds(&self) -> bool {
        self.core.machine.borrow().held().is_some()
    }

    /// The refusal of an older call on the surface.
    pub fn older(&self, surface: SurfaceId) -> Result<(), String> {
        let asked = self.core.machine.borrow().older(surface.0);
        asked.map_err(|refusal| refusal.to_string())
    }

    /// The surface was resized.
    pub fn resized(&self) {
        let source = self.source;
        self.core.tell(|machine, _| ((), machine.resized(source)));
    }

    /// The surface leaves its device: the link is invalidated here, on the
    /// frame thread, and the source has ended when this returns. An error is
    /// a link that could not be invalidated, and holds its layer.
    pub fn end(&self) -> Result<(), String> {
        let link = self
            .core
            .link
            .borrow_mut()
            .take_if(|link| link.0 == self.source);
        let ended = link.map_or(Ok(()), |(_, link)| link.end());
        let (source, failed) = (self.source, ended.clone().err());
        self.core
            .tell(|machine, _| ((), machine.stop(source, failed)));
        // A source an earlier call could not end holds the layer still.
        match self.core.machine.borrow().torn() {
            Some(why) => Err(why),
            None => ended,
        }
    }
}

/// The Metal executor's frame clock. It is made on the frame thread, where its
/// devices are made, and stays there. A host's `attach` attaches its layer to
/// the device and then calls [`MetalFrameExecutor::follow`]; its `fits` asks
/// [`MetalFrameExecutor::fits`]; its clock is [`MetalFrameExecutor::now`].
pub struct MetalFrameExecutor {
    host: Option<HostLayer>,
    requested: Capabilities,
    core: Rc<Core>,
    /// What a check plants between a wait's steps.
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
    hooks: tests::Hooks,
}

/// One display update's drawable, held for the frame that took it. The frame's
/// present takes the drawable; dropping this releases one no present took, and
/// lets the next wait hand another.
pub struct MetalBinding {
    core: Rc<Core>,
    token: Token,
}

impl Drop for MetalBinding {
    fn drop(&mut self) {
        let token = self.token;
        self.core.tell(|machine, _| ((), machine.dropped(token)));
    }
}

impl Drop for MetalFrameExecutor {
    /// The link followed ends with the executor, and the wake source leaves
    /// the frame thread's run loop.
    fn drop(&mut self) {
        let followed = self.core.machine.borrow().followed();
        if let Some(source) = followed {
            let _ = Followed {
                core: self.core.clone(),
                source,
            }
            .end();
        }
        self.core.interrupt.retire();
    }
}

impl MetalFrameExecutor {
    /// An executor whose devices are the system's default, for a window's layer
    /// or a layer in no view. It is made on the frame thread, whose run loop
    /// gains the wake source `interrupt` signals; an interrupt wakes one
    /// executor and a run loop one, and a second is refused before it is added.
    pub fn new(requested: Capabilities, interrupt: &MetalInterrupt) -> Result<Self, String> {
        interrupt.0.register()?;
        Ok(Self {
            host: None,
            requested,
            core: Rc::new(Core {
                machine: RefCell::new(Machine::new(LIMITS)),
                drawables: RefCell::default(),
                tokens: Cell::new(0),
                link: RefCell::default(),
                interrupt: interrupt.0.clone(),
                #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
                tap: RefCell::default(),
            }),
            #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
            hooks: Default::default(),
        })
    }

    /// An executor whose devices are the one the main thread assigned to a
    /// view's layer.
    pub fn for_host(
        host: &HostLayer,
        requested: Capabilities,
        interrupt: &MetalInterrupt,
    ) -> Result<Self, String> {
        let mut executor = Self::new(requested, interrupt)?;
        executor.host = Some(host.clone());
        Ok(executor)
    }

    /// The executor's clock now: the display's (`CACurrentMediaTime`), which
    /// stops while the system sleeps, in nanoseconds.
    pub fn now() -> u64 {
        feedback::now()
    }

    /// Follows `surface`, which `d` has attached: makes its display link in
    /// the frame thread's own run loop, running if updates are asked for. From
    /// then on the link's updates are taken by `wait` alone, a present of the
    /// surface shows the update bound, and the older calls refuse for it. Each
    /// attachment is followed anew, one on a recovered device included.
    ///
    /// One path paces a surface, and one source is followed at a time. Refused
    /// by name, before anything is touched: a surface offered while one is
    /// followed or a binding is outstanding (detach the one followed, or drop
    /// its device, which ends its link in that call); a surface
    /// `pace_metal_layer` paces, another executor follows, or that holds an
    /// acquired drawable; and a system without the link's class, since this
    /// executor has no other source of updates.
    pub fn follow(&mut self, d: &mut MetalDevice, surface: SurfaceId) -> Result<(), String> {
        let (layer, older) = d.followable(surface)?;
        if !pacing::link_class_available() {
            return Err(format!(
                "the frame thread's updates come from CAMetalDisplayLink, and {}; fix: mount the world on a system with the class",
                pacing::LINK_ABSENT
            ));
        }
        let followed = self
            .core
            .tell(|machine, now| (machine.follow(now, surface.0, older), Effects::default()));
        let source = followed.map_err(|refusal| refusal.to_string())?;
        let paused = self.core.machine.borrow().starts_paused();
        let link = match ffi::FrameLink::start(layer, delegate(&self.core, source), paused) {
            Ok(link) => Rc::new(link),
            Err((why, held)) => {
                let torn = held.then(|| why.clone());
                if held {
                    d.pace_surface(surface, pacing::Paced::Undetached(why.clone()));
                }
                self.core
                    .tell(|machine, _| ((), machine.stop(source, torn)));
                return Err(why);
            }
        };
        *self.core.link.borrow_mut() = Some((source, link));
        let core = self.core.clone();
        d.pace_surface(surface, pacing::Paced::Frames(Followed { core, source }));
        self.adopt(d);
        Ok(())
    }

    /// Has `d` announce its completions to this executor's interrupt, and
    /// takes its generation as the one served.
    fn adopt(&self, d: &mut MetalDevice) {
        d.announce_replies(&self.core.interrupt);
        self.core.machine.borrow_mut().serve(d.generation());
        self.core.interrupt.serve(Some(d.generation()));
    }

    /// Whether the update the frame took can show `pixels` unstretched: its
    /// drawable has that extent. False with no update held, and once the
    /// frame's present has taken the drawable. A drawable whose extent cannot
    /// be read, one with no texture, and the fifth update in a row of another
    /// extent than one frame's are refused, and the frame thread's next `wait`
    /// or `updates` gives the refusal. Fewer are a resize the drawable pool
    /// catches up with, an update asked about twice counts once, and a frame
    /// with a zero side fits nothing and is no fault. A present asks the same
    /// question of the same update, and takes no drawable of another extent.
    pub fn fits(&mut self, pixels: [u32; 2]) -> bool {
        self.core.fits(pixels)
    }

    /// A wake is the frame thread's only if its signal raises this executor's
    /// interrupt: a wait is a run of the run loop, which nothing else ends.
    /// The first wait asks, by signalling the wake once on the frame thread,
    /// so that wait answers the wake.
    fn wire(&self, wake: &NoticeWake) -> Result<(), String> {
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        if self.hooks.trusts {
            return Ok(());
        }
        let known = self.core.interrupt.knows(wake).then_some(());
        known.ok_or_else(|| Refusal::Unwired.to_string())
    }

    /// Runs the frame thread's run loop until `until`. The clock is read here,
    /// so the run is as long as is left of the instant now, and an instant
    /// already reached is no run.
    fn run(&mut self, until: Option<u64>) -> Result<(), String> {
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        self.hooks.run(true);
        let left = until.map(|at| at.saturating_sub(feedback::now()));
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        self.hooks.run(false);
        match left {
            Some(0) => Ok(()),
            left => self.core.interrupt.run(slice(left)),
        }
    }

    /// A device of this executor's kind at `generation`, with nothing attached.
    fn open(&self, generation: u32) -> Result<MetalDevice, String> {
        let mut d = match &self.host {
            Some(host) => MetalDevice::for_host(host, self.requested)?,
            None => MetalDevice::new(self.requested)?,
        };
        d.table.reset(generation);
        Ok(d)
    }
}

impl FrameExecutor<MetalDevice> for MetalFrameExecutor {
    type Binding = MetalBinding;

    fn wait(
        &mut self,
        wake: &NoticeWake,
        deadline: Option<u64>,
        bound_ns: u64,
    ) -> Result<Wait<MetalBinding>, String> {
        self.wire(wake)?;
        let mut entering = true;
        loop {
            // The wake is read here and the run comes after it. A signal that
            // comes later has signalled the run loop's source, which stays
            // signalled until a run handles it: the run that follows ends at
            // once, and this looks again.
            self.core.faults();
            let interrupted = wake.interrupted();
            let looked = self.core.tell(|machine, now| {
                let looked = match entering {
                    true => machine.enter(now, interrupted, deadline, bound_ns),
                    false => machine.pass(now, interrupted),
                };
                match looked {
                    Ok((step, effects)) => (Ok(step), effects),
                    Err(refusal) => (Err(refusal.to_string()), Effects::default()),
                }
            });
            entering = false;
            match looked? {
                // A link that refused what this look asked of it is the
                // source's fault, which the next look reads: at once.
                Step::Run(_) if self.core.machine.borrow().owes() => {}
                Step::Run(until) => self.run(until)?,
                Step::Wake => return Ok(Wait::Wake),
                Step::Deadline => return Ok(Wait::Deadline),
                Step::Rest => return Ok(Wait::Rest),
                Step::Update {
                    token,
                    target,
                    period,
                } => {
                    let core = self.core.clone();
                    return Ok(Wait::Update {
                        target,
                        period,
                        kind: TargetKind::Display,
                        binding: MetalBinding { core, token },
                    });
                }
            }
        }
    }

    /// What the link refuses is this call's error, and changes nothing.
    fn updates(&mut self, enabled: bool) -> Result<(), String> {
        self.core.faults();
        if !self.core.machine.borrow().owes() {
            self.core
                .ask(if enabled { Link::Resume } else { Link::Pause })?;
        }
        self.core
            .tell(|machine, now| match machine.updates(now, enabled) {
                Ok(effects) => (Ok(()), effects),
                Err(refusal) => (Err(refusal.to_string()), Effects::default()),
            })
    }

    /// None where the wake is known and every command buffer `d` has in flight
    /// was submitted since the last registration (`announce_replies`) made
    /// before it was: its handler tells the wake of a reply it has, and a
    /// drawable's presented handler does the same. Otherwise a time, counted
    /// from `d`'s last poll, and due at once before the first. A buffer
    /// submitted before `d` was handed to this executor can lack its handler.
    /// One with the handler is polled for until the first wait makes the wake
    /// known, and a completion after that tells it where it has a reply. A
    /// registration repeated before the first wait keeps the time for the
    /// buffers before it: more polls than it needs, and nothing lost.
    fn poll_by(&self, d: &MetalDevice) -> Option<u64> {
        (!d.announces_to(&self.core.interrupt)).then(|| d.polled.saturating_add(UNANNOUNCED_POLL))
    }

    fn expires(&self, d: &MetalDevice, id: SubmissionId, began: u64) -> u64 {
        d.feedback.expires(id).unwrap_or(began)
    }

    fn visible(&mut self, d: &mut MetalDevice, shown: bool) -> Result<(), String> {
        let surface = self.core.machine.borrow().surface();
        let surface = surface.map_err(|refusal| refusal.to_string())?;
        self.adopt(d);
        d.set_surface_visible(SurfaceId(surface), shown)
    }

    /// The link is asked for the rate, which the display honours as it can.
    /// The source withholds no update for it. A link that refuses the rate is
    /// this call's error.
    fn rate(&mut self, d: &mut MetalDevice, hz: NonZeroU32) -> Result<(), String> {
        let asked = self.core.machine.borrow().rate(hz.get());
        let asked = asked.map_err(|refusal| refusal.to_string())?;
        self.adopt(d);
        asked.link.map_or(Ok(()), |asked| self.core.ask(asked))
    }

    fn register(&mut self, d: &mut MetalDevice, bundle: &[u8]) -> Result<(), String> {
        let variants = decode_metal_manifest(bundle)?;
        self.adopt(d);
        d.register_shaders(variants)
    }

    fn recover(
        &mut self,
        old: Option<MetalDevice>,
        generation: u32,
    ) -> Result<MetalDevice, String> {
        let followed = self.core.machine.borrow().followed();
        let about = old.as_ref().map(|d| Ended {
            generation: d.generation(),
            lost: d.is_lost(),
            follows: followed.is_some_and(|source| d.follows(source)),
        });
        // A refusal comes before any step. A device refused is dropped, which
        // ends the link of a surface it holds.
        let acts = self.core.machine.borrow_mut().recover(about, generation);
        let serves = self.core.machine.borrow().serves();
        self.core.interrupt.serve(serves);
        let acts = acts.map_err(|refusal| refusal.to_string())?;
        let mut device = old;
        for act in acts {
            match (act, device.as_mut()) {
                (Act::Lose, Some(d)) => d.lose_device(),
                (Act::RecoverInPlace, Some(d)) => d.recover_device()?,
                (Act::DetachAll, Some(d)) => d.table.detach_all(),
                (Act::Open, None) => device = Some(self.open(generation)?),
                (act, _) => {
                    return Err(format!(
                        "a recovery cannot {act:?} here; fix: recover with no device"
                    ));
                }
            }
        }
        // The loss ended the link of the generation before in that call, on
        // this thread, so its layer is free: the frame thread attaches it next.
        let ended = self.core.machine.borrow().recovered();
        ended.map_err(|refusal| refusal.to_string())?;
        let mut d = device.ok_or("a recovery made no device; fix: recover with no device")?;
        self.adopt(&mut d);
        Ok(d)
    }
}

impl MetalDevice {
    /// Has each completion that gives a poll a reply say so to `frames`. What
    /// is in flight is taken not to, though where this is called again while
    /// the wake is unknown some of it does.
    fn announce_replies(&mut self, frames: &Arc<ffi::Interrupt>) {
        if !self.tells(frames) {
            self.unannounced = self.serial;
            self.feedback.announce(frames.clone());
            self.frames = Some(frames.clone());
        }
    }

    /// Whether a command buffer committed now announces its reply to `frames`.
    fn tells(&self, frames: &Arc<ffi::Interrupt>) -> bool {
        matches!(&self.frames, Some(told) if Arc::ptr_eq(told, frames))
            && frames.told(self.generation()).is_some()
    }

    /// Whether every command buffer in flight does. With none in flight there
    /// is nothing to poll for.
    fn announces_to(&self, frames: &Arc<ffi::Interrupt>) -> bool {
        let told = self.tells(frames);
        self.flight
            .iter()
            .all(|flight| told && flight.serial > self.unannounced)
    }

    /// The layer of `surface`, for a frame executor's link, and what another
    /// path has of the surface.
    fn followable(&self, surface: SurfaceId) -> Result<(&ffi::Layer, Option<Older>), String> {
        let s = self
            .layers
            .get(&surface)
            .ok_or("Metal layer is not attached; fix: attach the layer, then follow its surface")?;
        Ok((&s.layer, s.older()))
    }

    fn pace_surface(&mut self, surface: SurfaceId, pacing: pacing::Paced) {
        if let Some(s) = self.layers.get_mut(&surface) {
            s.pacing = pacing;
        }
    }

    /// Whether a surface of this device is the one `source` paces.
    fn follows(&self, source: u32) -> bool {
        self.layers.values().any(
            |s| matches!(&s.pacing, pacing::Paced::Frames(followed) if followed.source == source),
        )
    }
}
