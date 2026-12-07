//! The harness of the hosted games on the Vulkan executor (LLP 1183.014 E3,
//! S1): a game's bundle baked from the modules its own first frames request, a
//! display source paced by the monotonic clock, and a run that opens the mount
//! on a window the shell's crossing hands over, through the pump.
#![allow(dead_code)]

use exact_android_shell::{FrameHandle, LaunchClock, MainHandle, ShellCrossing, WindowId};
use exact_game_android::{
    AndroidFrameHost, AndroidSurfaceOps, AtomicSaveWriter, Lease, PlatformClocks, Pump, Readings,
    VulkanSurface,
};
use exact_game_host::{
    Event, Failed, Format, Frame, FrameAnswer, FrameClock, HostTime, Input, Level, Next,
    RecordAnswer, Refusal, RegisterBundle, Reply, ViewFacts, WallTime, World,
};
use exact_game_hosted::{DeviceEvent, TickSample};
use exact_game_mount::{
    channel, Closure, FrameHost, Handle, Launch, Mount, NoticeWake, Output, Turn,
};
use exact_gpu_device::{Command, Presentation, ReplyBody, SurfaceId};
use exact_gpu_vulkan::{
    monotonic_ns, DisplayUpdate, PacedVulkanDevice, UpdateSink, UpdateSource, VulkanFrameExecutor,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use std::{time::Duration, time::Instant};

mod bake;
pub use bake::*;

pub const BOUND: Duration = Duration::from_secs(1);

/// A display that offers its next update whenever the executor parks for
/// one, unless its updates are `withheld`; then it marks `waiting` once the
/// executor parks for one with no deadline before its bound.
#[derive(Default)]
pub struct Display {
    sink: Option<UpdateSink>,
    pub withheld: Arc<AtomicBool>,
    pub waiting: Arc<AtomicBool>,
}

impl UpdateSource for Display {
    fn now(&self) -> u64 {
        monotonic_ns()
    }

    fn start(&mut self, sink: UpdateSink) -> Result<(), String> {
        self.sink = Some(sink);
        Ok(())
    }

    fn ready(&mut self) -> Result<bool, String> {
        Ok(true)
    }

    fn resume(&mut self) {}

    fn stop(&mut self) {}

    fn end(&mut self, _: Instant) -> Result<bool, String> {
        self.sink = None;
        Ok(true)
    }

    fn park(&mut self, duration: Option<Duration>) {
        if let Some(sink) = self
            .sink
            .as_ref()
            .filter(|_| !self.withheld.load(Ordering::SeqCst))
        {
            if let Some(request) = sink.requested() {
                let at = monotonic_ns();
                let update = DisplayUpdate {
                    at,
                    target: at + PERIOD,
                    period: PERIOD,
                };
                sink.publish(request, update);
                return;
            }
        }
        let withheld = self.withheld.load(Ordering::SeqCst);
        if withheld && duration.is_some_and(|d| d > Duration::from_millis(500)) {
            self.waiting.store(true, Ordering::SeqCst);
        }
        let most = Duration::from_millis(2);
        std::thread::park_timeout(duration.map_or(most, |d| d.min(most)));
    }
}

pub type Executor = VulkanFrameExecutor<Display>;
pub type Host<S = VulkanSurface> = AndroidFrameHost<PacedVulkanDevice, Executor, S, PlatformClocks>;

/// The executor and a device of its first generation, or why there is none.
pub fn vulkan() -> Result<(Executor, PacedVulkanDevice), String> {
    vulkan_with(Display::default())
}

/// `vulkan`, on `display`.
pub fn vulkan_with(display: Display) -> Result<(Executor, PacedVulkanDevice), String> {
    let mut executor =
        VulkanFrameExecutor::with_source(display, exact_game_android::CAPABILITIES, false, None);
    let device = exact_game_mount::FrameExecutor::recover(&mut executor, None, 1)?;
    Ok((executor, device))
}

/// Holds the software driver for one test at a time: each frame's work and a
/// generation's close have the executor's one-second bound, which a driver
/// shared by every test of the binary does not keep.
pub fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static DRIVER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    DRIVER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Opens the executor, or says the check is not run on this machine.
pub fn vulkan_or_skip(test: &str) -> Option<(Executor, PacedVulkanDevice)> {
    match vulkan() {
        Ok(opened) => Some(opened),
        Err(why) => {
            eprintln!("{test}: not run, no Vulkan device: {why}");
            None
        }
    }
}

/// A picture the target held, read back after the frame that drew it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub format: exact_gpu_device::Format,
    pub digest: String,
    pub bytes: Vec<u8>,
}

/// Reads back each picture the world draws, from its texture, before the
/// mount's present of it, and keeps it once the display has taken that
/// present: shown (`Presented`) or queued with no time reported
/// (`NotReported`, which the software driver's offscreen target answers). A
/// picture whose present was skipped is not kept. It passes every call
/// through unchanged.
struct ReadBack {
    world: Box<dyn World<DeviceEvent>>,
    next: u64,
    pictures: Rc<RefCell<Vec<Picture>>>,
    refused: Rc<RefCell<Vec<String>>>,
    /// Read pictures and presentation outcomes (taken or skipped), by
    /// submission, each until the other arrives.
    read: HashMap<u64, Picture>,
    outcomes: HashMap<u64, bool>,
}

impl ReadBack {
    fn settle(&mut self, submission: u64) {
        if let (Some(&taken), Some(_)) =
            (self.outcomes.get(&submission), self.read.get(&submission))
        {
            let picture = self.read.remove(&submission).unwrap();
            self.outcomes.remove(&submission);
            if taken {
                self.pictures.borrow_mut().push(picture);
            }
        }
    }
}

impl World<DeviceEvent> for ReadBack {
    fn shaders(&mut self, f: Format, g: u32, r: &mut RegisterBundle<'_>) -> Result<(), Refusal> {
        self.world.shaders(f, g, r)
    }
    fn view(&mut self, facts: ViewFacts) -> Result<[u32; 2], Refusal> {
        self.world.view(facts)
    }
    fn admit(&mut self, input: Input<'_, DeviceEvent>) -> Result<(), Refusal> {
        self.world.admit(input)
    }
    fn frame(&mut self, c: FrameClock, out: &mut Frame) -> Result<FrameAnswer, Failed> {
        let answer = self.world.frame(c, out)?;
        if let Some(texture) = answer.picture {
            self.next += 1;
            out.commands.push(Command::ReadTexture {
                texture,
                into: self.next,
            });
        }
        Ok(answer)
    }
    fn record(&mut self, out: &mut String) -> Result<RecordAnswer, Refusal> {
        self.world.record(out)
    }
    fn state(&mut self, event: Event, at: WallTime) -> Result<(), Refusal> {
        self.world.state(event, at)
    }
    fn pressure(&mut self, memory: Level, thermal: Level) {
        self.world.pressure(memory, thermal)
    }
    fn replies(&mut self, replies: &[Reply]) {
        for reply in replies {
            let submission = reply.submission.0;
            if let ReplyBody::Refused(refusal) = &reply.body {
                self.refused.borrow_mut().push(refusal.reason.clone());
            }
            if let Some(outcome) = reply.body.presentation_outcome() {
                let taken = !matches!(outcome, Presentation::PresentSkipped);
                self.outcomes.insert(submission, taken);
            }
            if let ReplyBody::Readback {
                width,
                height,
                format,
                bytes,
                ..
            } = &reply.body
            {
                let picture = Picture {
                    width: *width,
                    height: *height,
                    format: *format,
                    digest: hex(exact_gpu_manifest::sha256(bytes)),
                    bytes: bytes.clone(),
                };
                self.read.insert(submission, picture);
            }
            self.settle(submission);
        }
        self.world.replies(replies)
    }
    fn save(&mut self, at: WallTime) -> Result<Vec<u8>, Refusal> {
        self.world.save(at)
    }
}

/// What the mount gave the world, counted where another thread can read it:
/// its frames and the device inputs it admitted.
#[derive(Default)]
pub struct Tally {
    pub frames: AtomicUsize,
    pub devices: AtomicUsize,
    /// Presents the display said it showed, with a time (`Presented`).
    pub presented: AtomicUsize,
    /// Presents the display took and gave no time for (`NotReported`): queued,
    /// not known to be shown.
    pub not_reported: AtomicUsize,
    /// Presents skipped.
    pub skipped: AtomicUsize,
    /// Records the mount asked for, one after each frame's submission.
    pub records: AtomicUsize,
    /// Device inputs the world admitted while stopped (interrupted), which
    /// it releases instead of applying.
    pub stopped_devices: AtomicUsize,
}

impl Tally {
    /// Presents the display took: shown, or queued with no time reported.
    pub fn taken(&self) -> usize {
        self.presented.load(Ordering::SeqCst) + self.not_reported.load(Ordering::SeqCst)
    }

    /// Presents answered in any way.
    pub fn answered(&self) -> usize {
        self.taken() + self.skipped.load(Ordering::SeqCst)
    }
}

/// Counts into a `Tally`; it passes every call through unchanged.
struct Tallied {
    world: Box<dyn World<DeviceEvent>>,
    tally: Arc<Tally>,
    stopped: bool,
}

impl World<DeviceEvent> for Tallied {
    fn shaders(&mut self, f: Format, g: u32, r: &mut RegisterBundle<'_>) -> Result<(), Refusal> {
        self.world.shaders(f, g, r)
    }
    fn view(&mut self, facts: ViewFacts) -> Result<[u32; 2], Refusal> {
        self.world.view(facts)
    }
    fn admit(&mut self, input: Input<'_, DeviceEvent>) -> Result<(), Refusal> {
        let device = matches!(input, Input::Device { .. });
        self.world.admit(input)?;
        if device {
            self.tally.devices.fetch_add(1, Ordering::SeqCst);
            if self.stopped {
                self.tally.stopped_devices.fetch_add(1, Ordering::SeqCst);
            }
        }
        Ok(())
    }
    fn frame(&mut self, c: FrameClock, out: &mut Frame) -> Result<FrameAnswer, Failed> {
        let answer = self.world.frame(c, out)?;
        self.tally.frames.fetch_add(1, Ordering::SeqCst);
        Ok(answer)
    }
    fn record(&mut self, out: &mut String) -> Result<RecordAnswer, Refusal> {
        let record = self.world.record(out);
        self.tally.records.fetch_add(1, Ordering::SeqCst);
        record
    }
    fn state(&mut self, event: Event, at: WallTime) -> Result<(), Refusal> {
        self.world.state(event, at)?;
        match event {
            Event::Interrupt => self.stopped = true,
            Event::Restore => self.stopped = false,
            _ => {}
        }
        Ok(())
    }
    fn pressure(&mut self, memory: Level, thermal: Level) {
        self.world.pressure(memory, thermal)
    }
    fn replies(&mut self, replies: &[Reply]) {
        for reply in replies {
            let counter = match reply.body.presentation_outcome() {
                Some(Presentation::Presented { .. }) => &self.tally.presented,
                Some(Presentation::NotReported) => &self.tally.not_reported,
                Some(Presentation::PresentSkipped) => &self.tally.skipped,
                None => continue,
            };
            counter.fetch_add(1, Ordering::SeqCst);
        }
        self.world.replies(replies)
    }
    fn save(&mut self, at: WallTime) -> Result<Vec<u8>, Refusal> {
        self.world.save(at)
    }
}

pub fn hex(digest: [u8; 32]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// A mount of a hosted game on the executor, with the shell's crossing in front.
pub struct Run<H: FrameHost<PacedVulkanDevice, Window = Lease<()>>> {
    pub mount: Mount<DeviceEvent, PacedVulkanDevice, H>,
    pub handle: Handle<DeviceEvent, Lease<()>>,
    pub main: Arc<MainHandle<()>>,
    pub frame: FrameHandle<()>,
    pub pump: Pump<()>,
    /// The mount's wake, as the pump's shell wake was given it.
    pub wake: NoticeWake,
    pub window: WindowId,
    pub pictures: Rc<RefCell<Vec<Picture>>>,
    /// What the executor refused of the frames, in order.
    pub refused: Rc<RefCell<Vec<String>>>,
    pub readings: Readings,
    pub ticks: Rc<RefCell<Vec<TickSample>>>,
    pub tally: Arc<Tally>,
}

/// A world wrapper a run puts innermost, around the game's own world.
pub type Wrap = fn(Box<dyn World<DeviceEvent>>) -> Box<dyn World<DeviceEvent>>;

/// What a run is given beyond its game and bundle.
pub struct Options<'a> {
    pub args: &'a str,
    pub kept: Option<&'a [u8]>,
    /// Ticks whose state hash the observer reports.
    pub named: Vec<u64>,
    /// Whether each picture is read back from the target.
    pub read: bool,
    /// How many frames' readings the ring keeps.
    pub capacity: usize,
    /// Whether the observer logs each tick (into a list that grows).
    pub observe: bool,
    /// A restored world's pump forwards the first focus unless this seeds one
    /// that assumes the world focused.
    pub assume_focused: bool,
    pub inner: Option<Wrap>,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            args: "{}",
            kept: None,
            named: vec![],
            read: true,
            capacity: 256,
            observe: true,
            assume_focused: false,
            inner: None,
        }
    }
}

/// The clocks the tests stamp the crossing's edges with: wall, then monotonic.
pub fn crossing_clocks() -> (u64, u64) {
    let at = monotonic_ns();
    (1_000_000 + at, at)
}

pub fn saves(label: &str) -> (std::path::PathBuf, AtomicSaveWriter) {
    let dir = std::env::temp_dir().join(format!(
        "exact-game-android-hosted-{label}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let writer = AtomicSaveWriter::open(&dir, "game").unwrap();
    (dir, writer)
}

pub fn host<S: AndroidSurfaceOps<PacedVulkanDevice>>(
    executor: Executor,
    surface: S,
    saves: AtomicSaveWriter,
    mount_id: u64,
) -> Host<S> {
    AndroidFrameHost::new(
        executor,
        surface,
        PlatformClocks,
        LaunchClock::start(|| (1_000_000, 0)),
        saves,
        mount_id,
    )
}

pub fn open<H: FrameHost<PacedVulkanDevice, Window = Lease<()>>>(
    game: &Game,
    bundle: &[u8],
    host: H,
    device: PacedVulkanDevice,
    options: Options<'_>,
) -> Result<Run<H>, Refusal> {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    let now = monotonic_ns();
    let window = main
        .open_window((), raw(WIDTH, HEIGHT), now, now)
        .expect("the crossing takes the window");
    let mut batch = frame.drain();
    let mut pump = Pump::new(34);
    let (lease, facts, at) = pump
        .opening(&mut batch)?
        .expect("the window is handed over");
    let (mut handle, notices) = channel::<DeviceEvent, Lease<()>>();
    if options.kept.is_some() && !options.assume_focused {
        pump = pump.restoring();
    }
    let wake = notices.wake();
    pump.register_wake(&frame, wake.clone());
    let pictures = Rc::new(RefCell::new(vec![]));
    let readings = Readings::new(options.capacity);
    let ticks = Rc::new(RefCell::new(vec![]));
    let tally = Arc::new(Tally::default());
    let (seen, named, observe) = (ticks.clone(), options.named, options.observe);
    let prepare = move |world: &mut exact_game_hosted::HostedWorld| {
        if observe {
            world.observe(named, move |sample| seen.borrow_mut().push(sample));
        }
    };
    let (read_pictures, inner) = (options.read, options.inner);
    let refused = Rc::new(RefCell::new(vec![]));
    let (read, refusals, observed, counted) = (
        pictures.clone(),
        refused.clone(),
        readings.clone(),
        tally.clone(),
    );
    let wrap = move |world| -> Box<dyn World<DeviceEvent>> {
        let world = match inner {
            Some(inner) => inner(world),
            None => world,
        };
        let world = Box::new(Tallied {
            world: observed.observe(world),
            tally: counted,
            stopped: false,
        });
        if !read_pictures {
            return world;
        }
        Box::new(ReadBack {
            world,
            next: 0,
            pictures: read,
            refused: refusals,
            read: HashMap::new(),
            outcomes: HashMap::new(),
        })
    };
    let made = game.registered.make_with(Some(bundle), prepare, wrap);
    let launch = Launch {
        make: made,
        args: options.args,
        at,
        kept: options.kept,
        window: lease,
        facts,
    };
    let mount = Mount::open(host, device, notices, launch)?.expect("a live mount");
    pump.apply(batch, &mut handle)?;
    Ok(Run {
        mount,
        handle,
        main: Arc::new(main),
        frame,
        pump,
        wake,
        window,
        pictures,
        refused,
        readings,
        ticks,
        tally,
    })
}

impl<H: FrameHost<PacedVulkanDevice, Window = Lease<()>>> Run<H> {
    /// One turn: the crossing's batch to the mount, the turn, and the windows
    /// the mount released given back. A turn that waits sleeps to its deadline.
    pub fn turn(&mut self) -> Result<Turn, Refusal> {
        let batch = self.frame.drain();
        self.pump.apply(batch, &mut self.handle)?;
        let turn = self.mount.turn(BOUND).map_err(|failed| failed.why)?;
        self.pump.settle(&self.handle)?;
        if let Turn::Wait(next) = &turn {
            let pause = match next {
                Next::Sleep(HostTime(at)) => at.saturating_sub(monotonic_ns()),
                _ => 2_000_000,
            };
            std::thread::sleep(Duration::from_nanos(pause.min(20_000_000)));
        }
        Ok(turn)
    }

    /// Turns until `done`, for at most `turns` turns and ten seconds.
    pub fn until(&mut self, turns: usize, done: impl Fn(&Self) -> bool) -> Result<(), Refusal> {
        let deadline = Instant::now() + Duration::from_secs(10);
        for _ in 0..turns {
            if done(self) {
                return Ok(());
            }
            if Instant::now() > deadline {
                break;
            }
            if let Turn::Ended = self.turn()? {
                break;
            }
        }
        if done(self) {
            return Ok(());
        }
        Err(Refusal(format!(
            "not reached in {turns} turns; frames read {:?}, ticks {}, first refusal {:?}",
            self.readings.counts(),
            self.ticks.borrow().len(),
            self.refused.borrow().first()
        )))
    }

    pub fn pictures(&self) -> usize {
        self.pictures.borrow().len()
    }

    pub fn last_tick(&self) -> u64 {
        self.ticks.borrow().last().map_or(0, |t| t.tick_index)
    }

    /// The state hash the observer reported at `tick`.
    pub fn hash_at(&self, tick: u64) -> Option<u64> {
        let ticks = self.ticks.borrow();
        ticks
            .iter()
            .find(|t| t.tick_index == tick)
            .and_then(|t| t.hash)
    }

    pub fn picture(&self, index: usize) -> Picture {
        self.pictures.borrow()[index].clone()
    }

    /// The crossing's clocks now: wall, then monotonic.
    pub fn now(&self) -> (u64, u64) {
        crossing_clocks()
    }
}

/// A frame host that states another format than the mount's; every other
/// call is the host's.
pub struct Stating<H>(pub H, pub Format);

impl<H: FrameHost<PacedVulkanDevice>> FrameHost<PacedVulkanDevice> for Stating<H> {
    type Executor = H::Executor;
    type Window = H::Window;
    fn executor(&mut self) -> &mut Self::Executor {
        self.0.executor()
    }
    fn format(&self) -> Format {
        self.1
    }
    fn monotonic(&self) -> HostTime {
        self.0.monotonic()
    }
    fn wall(&self) -> WallTime {
        self.0.wall()
    }
    fn attach(
        &mut self,
        d: &mut PacedVulkanDevice,
        w: &Self::Window,
        pixels: [u32; 2],
    ) -> Result<SurfaceId, Refusal> {
        self.0.attach(d, w, pixels)
    }
    fn resize(&mut self, d: &mut PacedVulkanDevice, pixels: [u32; 2]) -> Result<(), Refusal> {
        self.0.resize(d, pixels)
    }
    fn fits(&mut self, d: &mut PacedVulkanDevice, pixels: [u32; 2]) -> bool {
        self.0.fits(d, pixels)
    }
    fn detach(&mut self, d: &mut PacedVulkanDevice) -> Result<Closure, Refusal> {
        self.0.detach(d)
    }
    fn close_lost(&mut self, d: &mut PacedVulkanDevice) {
        self.0.close_lost(d)
    }
    fn envelope(&mut self, bytes: &[u8], aside: Option<&Refusal>) -> Result<(), Refusal> {
        self.0.envelope(bytes, aside)
    }
    fn output(&mut self, value: Output) {
        self.0.output(value)
    }
}

/// The executor's surface, which ends the device's generation at the
/// `at`th frame it is asked to fit; with `refuse_after`, every attach after
/// that refuses, as a host that cannot reattach its window would.
pub struct Losing {
    pub surface: VulkanSurface,
    pub at: usize,
    pub asked: usize,
    pub refuse_after: bool,
}

impl AndroidSurfaceOps<PacedVulkanDevice> for Losing {
    type Window = Lease<()>;
    fn attach(
        &mut self,
        d: &mut PacedVulkanDevice,
        w: &Self::Window,
        pixels: [u32; 2],
    ) -> Result<SurfaceId, Refusal> {
        if self.refuse_after && self.asked >= self.at {
            return Err(Refusal(
                "seeded: the window cannot be attached again".into(),
            ));
        }
        self.surface.attach(d, w, pixels)
    }
    fn resize(&mut self, d: &mut PacedVulkanDevice, pixels: [u32; 2]) -> Result<(), Refusal> {
        self.surface.resize(d, pixels)
    }
    fn fits(&mut self, d: &mut PacedVulkanDevice, pixels: [u32; 2]) -> bool {
        self.asked += 1;
        if self.asked == self.at {
            d.lose_device();
        }
        self.surface.fits(d, pixels)
    }
    fn detach(&mut self, d: &mut PacedVulkanDevice) -> Result<Closure, Refusal> {
        self.surface.detach(d)
    }
    fn close_lost(&mut self, d: &mut PacedVulkanDevice) {
        self.surface.close_lost(d)
    }
}

/// The executor's surface, which says the first `skip` frames it is asked
/// about cannot be shown, so the mount skips their presents.
pub struct Skipping {
    pub surface: VulkanSurface,
    pub skip: usize,
    pub asked: usize,
}

impl AndroidSurfaceOps<PacedVulkanDevice> for Skipping {
    type Window = Lease<()>;
    fn attach(
        &mut self,
        d: &mut PacedVulkanDevice,
        w: &Self::Window,
        pixels: [u32; 2],
    ) -> Result<SurfaceId, Refusal> {
        self.surface.attach(d, w, pixels)
    }
    fn resize(&mut self, d: &mut PacedVulkanDevice, pixels: [u32; 2]) -> Result<(), Refusal> {
        self.surface.resize(d, pixels)
    }
    fn fits(&mut self, d: &mut PacedVulkanDevice, pixels: [u32; 2]) -> bool {
        self.asked += 1;
        self.surface.fits(d, pixels) && self.asked > self.skip
    }
    fn detach(&mut self, d: &mut PacedVulkanDevice) -> Result<Closure, Refusal> {
        self.surface.detach(d)
    }
    fn close_lost(&mut self, d: &mut PacedVulkanDevice) {
        self.surface.close_lost(d)
    }
}
