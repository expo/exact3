//! What the native host's checks share: the two games as the examples start them,
//! a display that only counts, and the example programs.
#![allow(dead_code)]

use exact_game_core::{Game, Player};
use exact_game_native::{shared, Command, Display, Event, Gpu, Note, Options};
use exact_game_native::{Renderer, Renewal, Screen, Seed, Shared, Shown, Start, Time};
use exact_gpu_device::{Capabilities, Command as Do, Device, Frame, PresentTarget, Reply};
use exact_gpu_device::{ReplyBody, Span, SubmissionId};
use exact_gpu_wgpu::Presented;
use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[allow(unused_imports)]
pub use exact_game_web_fixture::{Args as DriftArgs, Drift, Receipt};

pub fn drift_producers(renderer: &mut Renderer) {
    renderer.add(exact_game_drift::sprites());
    renderer.add(exact_game_drift::meshes());
}

/// The fixture as `--example drift` starts it, with these args.
pub fn drift(args: DriftArgs) -> Options<Drift> {
    drift_as::<Drift>(args)
}

/// The fixture's start and bindings for a game `G` that runs it.
pub fn drift_as<G: Game<Args = DriftArgs>>(args: DriftArgs) -> Options<G> {
    let bindings = Some(exact_game_drift::bindings());
    let start = Start::new(exact_game_web_fixture::IDENTITY, args);
    let start = start
        .seed(exact_game_drift::SEED)
        .producers(drift_producers);
    Options {
        title: "Drift",
        start,
        bindings,
        size: [544.0, 544.0],
    }
}

/// A valid game with a reserved name in a producer, shared by held and inspect.
pub fn rejected_shader() -> Options<Drift> {
    use exact_game_render_core::*;

    struct Ripples;
    impl Producer for Ripples {
        fn register(&mut self, r: &mut Registrar<'_>) {
            r.name("device lost overlay\r\nrain-ripples");
            r.displayed_tick();
            r.shader(
                "@vertex fn v() -> @builtin(position) vec4f { return vec4f(0.0); }
@fragment fn f() -> @location(0) vec4f {
    /*水🌊*/ let cast = true;
    return vec4f(0.0);
}",
            );
            r.pipeline(Pipeline::new(Role::Color, "v", &[]).fragment("f"));
        }
        fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
        fn draw(&self, _: Role, _: &mut Pass<'_>) {}
        fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
    }

    let mut options = drift(DriftArgs::default());
    options.start = options.start.producers(|renderer| {
        drift_producers(renderer);
        renderer.add(Ripples);
    });
    options
}

pub fn lantern() -> Options<exact_game_lantern_field::LanternField> {
    lantern_with(false)
}

/// Lantern Field as its example starts it, paused or not.
pub fn lantern_with(paused: bool) -> Options<exact_game_lantern_field::LanternField> {
    let args = exact_game_lantern_field::Args {
        moths: 200,
        paused,
        ..Default::default()
    };
    let producers: fn(&mut Renderer) = |r| r.add(exact_game_lantern_field::sprites());
    let start = Start::new(exact_game_lantern_field::IDENTITY, args);
    let start = start.seed(0x1a17_3f13).producers(producers);
    let bindings = Some(exact_game_lantern_field::bindings());
    Options {
        title: "Lantern Field",
        start,
        bindings,
        size: [960.0, 640.0],
    }
}

pub fn held(ticks: u64) -> Command {
    Command {
        held: true,
        ticks,
        ..Command::default()
    }
}

/// The world hash the web check pins for the fixture after 60 held ticks.
pub fn web_pin() -> String {
    include_str!("../../../web/fixture/tests/pin.txt")
        .trim()
        .to_string()
}

/// Lantern Field's pinned 600-tick architecture digest.
pub const LANTERN_PIN: u64 = 8_146_823_965_224_538_505;

/// A simulated time, shared by a check's clock and its display.
pub type Now = Arc<Mutex<Duration>>;

/// A display that counts what it is asked to do and draws nothing. It refuses a
/// frame that presents a texture it was never told to make, and answers a present
/// as not shown while `missed` is above zero, counting it down.
///
/// With a `vsync` it is a window's display at a frame latency of one: two
/// textures, one on screen until the next frame is shown at a period's start.
/// Its acquire waits until the frame before the last presented is replaced on
/// screen, and holds a texture; a present without one waits so first; a release
/// gives the texture back, and so does a resize, which configures the surface
/// again. As a `mailbox` it has spare textures: its acquire never waits.
///
/// Each frame shown records when, and the value it carries: the instances its
/// indexed draws make, over the fixture's three parts, less its three props.
#[derive(Clone, Default)]
pub struct Count {
    pub frames: Arc<AtomicU64>,
    pub presented: Arc<AtomicU64>,
    pub resized: Arc<Mutex<Vec<[u32; 2]>>>,
    pub visibility: Arc<Mutex<Vec<bool>>>,
    pub made: Arc<Mutex<Vec<u32>>>,
    pub missed: Arc<AtomicU64>,
    /// The simulated time, at which each present is recorded.
    pub now: Option<Now>,
    pub at: Arc<Mutex<Vec<Duration>>>,
    /// The display's period.
    pub vsync: Option<Duration>,
    /// When the last frame presented is shown, and whether a texture is held.
    pub drawable: Arc<Mutex<(Duration, bool)>>,
    pub mailbox: bool,
    /// Textures acquired; presents that acquired their own; frames shown and the
    /// value each carries.
    pub acquires: Arc<AtomicU64>,
    pub unheld: Arc<AtomicU64>,
    pub carried: Arc<Mutex<Vec<(Duration, i64)>>>,
    /// Times the surface was configured again.
    pub configured: Arc<AtomicU64>,
}

/// The value a frame carries: what [`Marked`] spawned.
pub fn carried(frame: &Frame) -> i64 {
    let instances = frame.commands.iter().map(|c| match c {
        Do::DrawIndexed(_, _, Span { start, end }) => i64::from(end - start),
        _ => 0,
    });
    instances.sum::<i64>() / 3 - 3
}

impl Count {
    /// Waits for a free texture, as a window's acquire does, and holds it.
    fn wait_for_texture(&self) {
        let (Some(now), Some(_)) = (&self.now, self.vsync) else {
            return;
        };
        let mut drawable = self.drawable.lock().unwrap();
        if !drawable.1 {
            self.acquires.fetch_add(1, Ordering::SeqCst);
            if !self.mailbox {
                let mut now = now.lock().unwrap();
                *now = (*now).max(drawable.0);
            }
            drawable.1 = true;
        }
    }
}

impl Display for Count {
    fn set_visible(&mut self, visible: bool) -> Result<(), String> {
        self.visibility.lock().unwrap().push(visible);
        Ok(())
    }
    fn compiles_source(&self) -> bool {
        true
    }
    fn show(&mut self, frame: Frame, _: bool) -> Result<Shown, String> {
        let mut made = self.made.lock().unwrap();
        let mut presents = false;
        for command in &frame.commands {
            match command {
                Do::CreateTexture(handle, _) => made.push(handle.index),
                Do::Present {
                    target: PresentTarget::Surface { texture, .. },
                } => {
                    if !made.contains(&texture.index) {
                        return Err(format!(
                            "the frame presents texture {} that was never made",
                            texture.index
                        ));
                    }
                    presents = true;
                }
                _ => {}
            }
        }
        if !presents {
            return Ok(Shown::Done(None));
        }
        self.frames.fetch_add(1, Ordering::SeqCst);
        if self.vsync.is_some() && !self.drawable.lock().unwrap().1 {
            self.unheld.fetch_add(1, Ordering::SeqCst);
        }
        self.wait_for_texture();
        let missed = self.missed.load(Ordering::SeqCst);
        if let Some(now) = &self.now {
            let now = *now.lock().unwrap();
            self.at.lock().unwrap().push(now);
            let mut drawable = self.drawable.lock().unwrap();
            if let (Some(period), 0) = (self.vsync, missed) {
                let next = period * (now.as_nanos() / period.as_nanos() + 1) as u32;
                *drawable = (next.max(drawable.0 + period), false);
            }
        }
        if missed > 0 {
            self.missed.store(missed - 1, Ordering::SeqCst);
            return Ok(Shown::Again);
        }
        self.presented.fetch_add(1, Ordering::SeqCst);
        if let Some(now) = &self.now {
            let now = *now.lock().unwrap();
            self.carried.lock().unwrap().push((now, carried(&frame)));
        }
        Ok(Shown::Done(None))
    }
    fn resize(&mut self, pixels: [u32; 2]) -> Result<(), String> {
        self.resized.lock().unwrap().push(pixels);
        self.drawable.lock().unwrap().1 = false;
        self.configured.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn configured(&self) -> u64 {
        self.configured.load(Ordering::SeqCst)
    }
    fn paced(&self) -> bool {
        self.vsync.is_some() && !self.mailbox
    }
    fn acquire(&mut self) -> Result<Presented, String> {
        self.wait_for_texture();
        Ok(Presented::Shown)
    }
    fn release(&mut self) -> Result<(), String> {
        self.drawable.lock().unwrap().1 = false;
        Ok(())
    }
    fn describe(&self) -> String {
        "a count".into()
    }
}

impl Count {
    /// Frames submitted with a present, shown or not.
    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::SeqCst)
    }
    /// Frames that were shown.
    pub fn presented(&self) -> u64 {
        self.presented.load(Ordering::SeqCst)
    }
    /// The presents at simulated times in `from..to`.
    pub fn between(&self, from: Duration, to: Duration) -> usize {
        let at = self.at.lock().unwrap();
        at.iter().filter(|t| (from..to).contains(*t)).count()
    }
}

/// A simulated time that delivers each scheduled event at its time and ends with
/// a close at `end`. A wait that reaches the end closes; a wait with nothing due
/// moves the time on. It closes too after a hundred thousand waits, as a loop
/// that polls without end would never stop. Given a display's `drawable`, it
/// keeps the time of each wait begun while a texture is held (`holding`).
pub struct Simulated {
    pub now: Now,
    pub end: Duration,
    pub script: VecDeque<(Duration, Event)>,
    pub waits: u64,
    pub drawable: Option<Arc<Mutex<(Duration, bool)>>>,
    pub holding: Arc<Mutex<Vec<Duration>>>,
    /// Absolute times a nonzero wait is forced to overrun to, in order.
    pub overruns: VecDeque<Duration>,
}

impl Simulated {
    pub fn new(end: Duration, script: Vec<(Duration, Event)>) -> Self {
        let (now, waits) = (Now::default(), 0);
        let script = script.into();
        Simulated {
            now,
            end,
            script,
            waits,
            drawable: None,
            holding: Arc::default(),
            overruns: VecDeque::new(),
        }
    }
}

impl Time for Simulated {
    fn now(&mut self) -> Duration {
        *self.now.lock().unwrap()
    }
    fn wait(
        &mut self,
        events: &Receiver<Event>,
        wait: Duration,
    ) -> Result<Event, RecvTimeoutError> {
        self.waits += 1;
        if self.waits > 100_000 {
            return Ok(Event::Close);
        }
        if self.drawable.as_ref().is_some_and(|d| d.lock().unwrap().1) && !wait.is_zero() {
            let now = *self.now.lock().unwrap();
            self.holding.lock().unwrap().push(now);
        }
        match events.try_recv() {
            Ok(event) => return Ok(event),
            Err(TryRecvError::Disconnected) => return Err(RecvTimeoutError::Disconnected),
            Err(TryRecvError::Empty) => {}
        }
        let mut now = self.now.lock().unwrap();
        let mut until = now.saturating_add(wait);
        if !wait.is_zero() {
            if let Some(overrun) = self.overruns.pop_front() {
                until = until.max(overrun);
            }
        }
        if let Some((at, _)) = self
            .script
            .front()
            .filter(|(at, _)| *at <= until && *at < self.end)
        {
            *now = (*now).max(*at);
            return Ok(self.script.pop_front().unwrap().1);
        }
        if until >= self.end {
            return Ok(Event::Close);
        }
        *now = until;
        Err(RecvTimeoutError::Timeout)
    }
}

/// What a [`Panel`] was asked to do, and what it answers.
#[derive(Default)]
pub struct Board {
    /// What each present becomes, in turn; shown when none is queued.
    pub outcomes: VecDeque<Presented>,
    /// Submissions that presented; those shown; surfaces renewed.
    pub presents: u64,
    pub shown: u64,
    pub renewals: u64,
    /// The surface is lost and not yet renewed.
    pub lost: bool,
    /// What each acquire comes to, in turn; shown when none is queued. Whether a
    /// texture is held; presents that acquired their own.
    pub acquires: VecDeque<Presented>,
    pub held: bool,
    pub unheld: u64,
    /// A display's period, by which an acquire moves the time to the next refresh.
    pub vsync: Option<(Now, Duration)>,
    /// The device is lost and not yet recovered; recoveries, each a generation.
    pub device_lost: bool,
    pub restores: u32,
    /// What the panel did, in order, at the time it did it.
    pub steps: Vec<(Duration, Step)>,
    /// The value each frame shown carries ([`carried`]).
    pub carried: Vec<i64>,
}

/// A step of a [`Panel`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// A texture acquired and held; one discarded by a configure or a renewal.
    Acquire,
    Discard,
    /// A present to the texture held; one that acquired its own.
    Present,
    Unheld,
}

impl Board {
    fn step(&mut self, step: Step) {
        let now = self.vsync.as_ref().map(|v| *v.0.lock().unwrap());
        self.steps.push((now.unwrap_or_default(), step));
    }
    /// Drops the texture held, as a configure or a renewal does.
    fn discard(&mut self) {
        if std::mem::take(&mut self.held) {
            self.step(Step::Discard);
        }
    }
    fn generation(&self) -> u32 {
        1 + self.restores
    }
}

/// A device double that executes nothing. It answers each submission by its own
/// identity: committed, with four zero bytes where it reads a texture back, and
/// with its present's outcome: shown into a texture held, else the next one
/// queued. A present to a lost surface not yet renewed is a fault. A resize and
/// a renewal discard the texture held. A device lost at an acquire queues its
/// notice, refuses every submission until restored, and is restored into the
/// next generation; a present of a texture of another generation is a fault.
pub struct Panel<S> {
    pub board: Arc<Mutex<Board>>,
    pub surface: Option<S>,
    replies: Vec<Reply>,
    last: Option<(SubmissionId, Presented)>,
    /// The window readback the next shown present answers.
    read: Option<exact_gpu_device::ReadbackId>,
}

impl<S> Device for Panel<S> {
    fn compiles_source(&self) -> bool {
        true
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn generation(&self) -> u32 {
        self.board.lock().unwrap().generation()
    }
    fn submit(&mut self, id: SubmissionId, frame: &Frame) {
        let mut board = self.board.lock().unwrap();
        let generation = board.generation();
        let reply = |body| Reply {
            submission: id,
            generation,
            body,
        };
        if board.device_lost {
            let reason = "device lost; fix: recover and rebuild resources".into();
            let refused = exact_gpu_device::Refusal {
                command_index: 0,
                reason,
            };
            return self.replies.push(reply(ReplyBody::Refused(refused)));
        }
        for command in &frame.commands {
            match command {
                Do::ReadTexture { .. } => {
                    let read: exact_gpu_device::ReadbackId = 1;
                    let (format, bytes) = (exact_gpu_device::Format::Rgba8Unorm, vec![0; 4]);
                    let body = ReplyBody::Readback {
                        id: read,
                        width: 1,
                        height: 1,
                        format,
                        bytes,
                    };
                    self.replies.push(reply(body));
                }
                Do::Present { .. } if board.lost => {
                    let reason = "a present to a surface being replaced".into();
                    self.replies.push(reply(ReplyBody::Fault {
                        command_index: None,
                        reason,
                    }));
                    return;
                }
                Do::Present {
                    target: PresentTarget::Surface { texture, .. },
                } if texture.generation != generation => {
                    let reason = format!(
                        "a present of a texture of stale generation {}",
                        texture.generation
                    );
                    self.replies.push(reply(ReplyBody::Fault {
                        command_index: None,
                        reason,
                    }));
                    return;
                }
                Do::Present { .. } => {
                    let outcome = match std::mem::take(&mut board.held) {
                        true => Presented::Shown,
                        false => {
                            board.unheld += 1;
                            board.outcomes.pop_front().unwrap_or(Presented::Shown)
                        }
                    };
                    let step =
                        [Step::Unheld, Step::Present][usize::from(outcome == Presented::Shown)];
                    board.step(step);
                    if outcome == Presented::Shown {
                        board.carried.push(carried(frame));
                    }
                    board.presents += 1;
                    board.shown += u64::from(outcome == Presented::Shown);
                    board.lost = outcome == Presented::Lost;
                    self.last = Some((id, outcome));
                    if let Some(read) = self.read.take().filter(|_| outcome == Presented::Shown) {
                        let (format, bytes) = (exact_gpu_device::Format::Bgra8Unorm, vec![0; 4]);
                        let body = ReplyBody::Readback {
                            id: read,
                            width: 1,
                            height: 1,
                            format,
                            bytes,
                        };
                        self.replies.push(reply(body));
                    }
                }
                _ => {}
            }
        }
        self.replies.push(reply(ReplyBody::Committed));
    }
    fn poll(&mut self) -> Vec<Reply> {
        std::mem::take(&mut self.replies)
    }
}

impl<S: Send + 'static> Screen for Panel<S> {
    type Surface = S;
    fn presented(&self) -> Option<(SubmissionId, Presented)> {
        self.last
    }
    fn acquire(&mut self) -> Result<Presented, String> {
        let mut board = self.board.lock().unwrap();
        if board.held || board.device_lost {
            return Ok([Presented::Shown, Presented::Device][usize::from(board.device_lost)]);
        }
        if let Some((now, period)) = &board.vsync {
            let mut now = now.lock().unwrap();
            *now = *period * (now.as_nanos() / period.as_nanos() + 1) as u32;
        }
        let outcome = board.acquires.pop_front().unwrap_or(Presented::Shown);
        board.held = outcome == Presented::Shown;
        board.lost |= outcome == Presented::Lost;
        if board.held {
            board.step(Step::Acquire);
        }
        if outcome == Presented::Device {
            let generation = board.generation();
            board.device_lost = true;
            self.replies.push(Reply {
                submission: SubmissionId(0),
                generation,
                body: ReplyBody::DeviceLost { generation },
            });
        }
        Ok(outcome)
    }
    fn release(&mut self) -> Result<(), String> {
        self.board.lock().unwrap().held = false;
        Ok(())
    }
    fn paces(&self) -> bool {
        true
    }
    fn read_window(&mut self, into: exact_gpu_device::ReadbackId) -> Result<(), String> {
        self.read = Some(into);
        Ok(())
    }
    fn renew(&mut self, surface: S) -> Result<Option<S>, (String, S)> {
        let mut board = self.board.lock().unwrap();
        (board.lost, board.renewals) = (false, board.renewals + 1);
        board.discard();
        Ok(self.surface.replace(surface))
    }
    fn take_window(&mut self) -> Option<S> {
        self.surface.take()
    }
    fn restore(&mut self, _: bool) -> Result<(), String> {
        let mut board = self.board.lock().unwrap();
        if !board.device_lost {
            return Err("the device is not lost; fix: recover only after a loss".into());
        }
        (board.device_lost, board.restores, board.held) = (false, board.restores + 1, false);
        Ok(())
    }
    fn resize(&mut self, _: [u32; 2]) -> Result<(), String> {
        self.board.lock().unwrap().discard();
        Ok(())
    }
    fn describe(&self) -> String {
        "a panel".into()
    }
}

/// A window's display on a panel, the panel's board, its notes and its surfaces.
pub type Panelled<S> = (Gpu<Panel<S>>, Arc<Mutex<Board>>, Receiver<Note>, Shared<S>);

/// A window's display on a panel showing `surface`: the display, the panel's
/// board, the notes the display sends the main thread, and the surfaces they share.
pub fn panel<S: Send + 'static>(surface: S, seed: Option<Seed>) -> Panelled<S> {
    let (tell, notes) = mpsc::channel();
    let (surfaces, board) = (shared(), Arc::<Mutex<Board>>::default());
    let ask = Box::new(move |note| drop(tell.send(note)));
    let renewal = Renewal {
        ask,
        surfaces: surfaces.clone(),
        seed,
    };
    let (replies, last, surface) = (vec![], None, Some(surface));
    let device = Panel {
        board: board.clone(),
        surface,
        replies,
        last,
        read: None,
    };
    let mut gpu = Gpu::window(Ok(device), renewal).unwrap();
    gpu.seed = seed;
    (gpu, board, notes, surfaces)
}

/// An example program built beside this test.
pub fn example(name: &str) -> PathBuf {
    let deps = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let profile = if deps.ends_with("out")
        && deps
            .ancestors()
            .nth(3)
            .is_some_and(|p| p.ends_with("build"))
    {
        deps.ancestors().nth(4).unwrap()
    } else {
        deps.parent().unwrap()
    };
    let path = profile.join("examples").join(name);
    assert!(
        path.exists(),
        "{} is not built; fix: run `cargo test -p exact-game-native`, which builds the examples",
        path.display()
    );
    path
}

/// Runs an example and returns its standard output, refusing a failed run.
pub fn run_example(name: &str, args: &[&str]) -> String {
    let out = std::process::Command::new(example(name))
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{name} {args:?} failed: {stderr}");
    String::from_utf8(out.stdout).unwrap()
}

/// A scratch path no other call in this process is given: tests run in parallel.
pub fn scratch(name: &str) -> PathBuf {
    static CALLS: AtomicU64 = AtomicU64::new(0);
    let call = CALLS.fetch_add(1, Ordering::SeqCst);
    // A directory of its own: a save is written through its directory's store, which
    // one writer holds at a time, and tests that shared one directory refused each
    // other's saves as storage that was unavailable.
    let dir = std::env::temp_dir()
        .join(format!("exact-game-native-{}", std::process::id()))
        .join(call.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// A GPU device made by `make`, or `None` when this machine has no adapter, in
/// which case the test says it is not run. Only the absence of an adapter skips:
/// any other failure to make the device fails the test.
pub fn gpu_or_skip(
    test: &str,
    make: impl FnOnce() -> Result<exact_game_native::Gpu, String>,
) -> Option<exact_game_native::Gpu> {
    let Some(adapter) = gpu_adapter() else {
        eprintln!("NOT RUN: {test}: this machine has no adapter");
        return None;
    };
    match make() {
        Ok(gpu) => {
            eprintln!("ADAPTER: {}", gpu.describe());
            Some(gpu)
        }
        Err(error) => panic!("{test}: the adapter {adapter} is here, but no device: {error}"),
    }
}

/// The name of this machine's GPU adapter; `None` only where it has none.
pub fn gpu_adapter() -> Option<String> {
    let future = std::pin::pin!(exact_gpu_wgpu::find_adapter());
    let ready = future.poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
    let std::task::Poll::Ready(adapter) = ready else {
        panic!("an adapter request is pending; fix: run on a native backend")
    };
    adapter.map(|a| a.name)
}

/// Whether this machine has a GPU adapter; a test without one says it is not run.
pub fn adapter(test: &str) -> bool {
    gpu_or_skip(test, || exact_game_native::Gpu::offscreen([4, 4])).is_some()
}

/// The first drift body's position on x.
pub fn first_x(world: &exact_game_native::World) -> f32 {
    let world = world.sim().world();
    let first = world
        .query::<&exact_game_drift::Body>()
        .iter()
        .next()
        .map(|(_, b)| b.position.x);
    first.unwrap()
}

/// Reads back a PNG written as stored blocks: its RGBA rows, top first.
pub fn unpng(bytes: &[u8]) -> ([u32; 2], Vec<u8>) {
    let (mut at, mut size, mut z) = (8, [0, 0], vec![]);
    while at < bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let (kind, data) = (&bytes[at + 4..at + 8], &bytes[at + 8..at + 8 + len]);
        match kind {
            b"IHDR" => {
                size = [
                    u32::from_be_bytes(data[..4].try_into().unwrap()),
                    u32::from_be_bytes(data[4..8].try_into().unwrap()),
                ]
            }
            b"IDAT" => z.extend_from_slice(data),
            _ => {}
        }
        at += 12 + len;
    }
    let (mut raw, mut i) = (vec![], 2);
    loop {
        let last = z[i] & 1;
        let len = u16::from_le_bytes([z[i + 1], z[i + 2]]) as usize;
        raw.extend_from_slice(&z[i + 5..i + 5 + len]);
        i += 5 + len;
        if last == 1 {
            break;
        }
    }
    let row = size[0] as usize * 4;
    let rows = raw.chunks(row + 1).flat_map(|r| {
        assert_eq!(r[0], 0, "a row filtered other than by none");
        r[1..].to_vec()
    });
    (size, rows.collect())
}

/// The 2D rule's depth of a look whose `z` is at `depth`: times `1 + layer / 2^22`,
/// the layer clamped to -127..=127, and a depth inside the view's range kept inside.
pub fn depth_2d(depth: f32, layer: i32) -> f32 {
    let product = depth * (1.0 + layer.clamp(-127, 127) as f32 * 2f32.powi(-22));
    if depth <= 1.0 {
        product.min(1.0)
    } else {
        product
    }
}

/// Each tint's pixels in the report, painted in the order drawn: a record covers
/// a pixel at its depth or behind, and only an opaque one writes its depth. Its
/// depth is the 2D rule's (`depth_2d`). A pixel is in a rectangle when its centre
/// is. Also each tint's perimeter.
pub fn areas(
    report: &exact_game_render_core::LookReport,
) -> std::collections::BTreeMap<[u8; 4], (u64, f32)> {
    let [width, height] = report.pixels;
    let (mut painted, mut out) = (
        vec![(None, 0f32); (width * height) as usize],
        std::collections::BTreeMap::new(),
    );
    let span = |from: f32, to: f32, limit: u32| {
        let at = |v: f32| ((v - 0.5).ceil().max(0.) as u32).min(limit);
        at(from)..at(to)
    };
    for s in &report.seen {
        let ([left, top, right, bottom], tint) = (s.placed.rect, s.placed.tint);
        let depth = depth_2d(s.placed.depth, s.placed.layer);
        out.entry(tint).or_insert((0, 0.)).1 += 2. * ((right - left).abs() + (bottom - top).abs());
        for y in span(top, bottom, height) {
            for x in span(left, right, width) {
                let pixel = &mut painted[(y * width + x) as usize];
                if depth >= pixel.1 {
                    *pixel = (Some(tint), [pixel.1, depth][usize::from(tint[3] == 255)]);
                }
            }
        }
    }
    for tint in painted.into_iter().filter_map(|p| p.0) {
        out.get_mut(&tint).expect("a painted tint").0 += 1;
    }
    out
}

/// Simulated time with the main thread's part in a renewal: a surface asked for
/// (a `Renew` note) is made `after` that long, or never, or at the `at_wait`-th
/// wait after the note is read (the first is the one that reads it), and the
/// world is woken by a redraw. It counts the surfaces asked for.
pub struct Main<S> {
    pub time: Simulated,
    pub notes: Receiver<Note>,
    pub surfaces: Shared<S>,
    pub make: fn() -> S,
    pub after: Option<Duration>,
    pub asked: Option<Duration>,
    pub renews: Arc<AtomicU64>,
    pub at_wait: Option<u64>,
    waited: u64,
}

impl<S> Main<S> {
    pub fn new(time: Simulated, panelled: (Receiver<Note>, Shared<S>), make: fn() -> S) -> Self {
        let (notes, surfaces) = panelled;
        let (after, asked) = (Some(Duration::from_millis(30)), None);
        let renews = Arc::default();
        Main {
            time,
            notes,
            surfaces,
            make,
            after,
            asked,
            renews,
            at_wait: None,
            waited: 0,
        }
    }
}

impl<S> Time for Main<S> {
    fn now(&mut self) -> Duration {
        self.time.now()
    }
    fn wait(
        &mut self,
        events: &Receiver<Event>,
        wait: Duration,
    ) -> Result<Event, RecvTimeoutError> {
        let now = self.time.now();
        for note in self.notes.try_iter().filter(|n| *n == Note::Renew) {
            self.renews.fetch_add(1, Ordering::SeqCst);
            self.asked.get_or_insert(now);
            drop(note);
        }
        self.waited = [0, self.waited + 1][usize::from(self.asked.is_some())];
        let made = match self.at_wait {
            Some(n) => (self.waited == n).then_some(now),
            None => self.asked.zip(self.after).map(|(at, after)| at + after),
        };
        if let Some(made) = made.filter(|made| *made <= now.saturating_add(wait)) {
            *self.time.now.lock().unwrap() = now.max(made);
            self.surfaces.lock().unwrap().made = Some(Ok((self.make)()));
            self.asked = None;
            return Ok(Event::Redraw);
        }
        self.time.wait(events, wait)
    }
}

/// The fixture at `HZ` ticks a second, whose frames carry the pointer events it
/// admitted: the n-th (from zero) is at n pixels on x ([`mark`]), and admitting the
/// m-th brings the props past the first three up to m + 1, so a frame draws three
/// props more than the marks up to the highest it has admitted.
pub struct Marked<const HZ: u32>;

impl<const HZ: u32> Game for Marked<HZ> {
    type Args = DriftArgs;
    fn registration() -> exact_game_core::Registration {
        Drift::registration().hz(HZ)
    }
    fn setup(w: &mut exact_game_core::World, args: &DriftArgs) {
        Drift::setup(w, args)
    }
    fn tick(w: &mut exact_game_core::World, input: &exact_game_core::Input, args: &DriftArgs) {
        Drift::tick(w, input, args);
        let mut query = w.query::<&exact_game_core::Transform>();
        let props: Vec<_> = query.iter().map(|(e, _)| e).collect();
        drop(query);
        let mut n = props
            .iter()
            .filter(|e| !w.has::<exact_game_drift::Body>(**e))
            .count() as i32
            - 3;
        // A session admits a contact's last move in a tick: a mark admitted counts every
        // mark before it.
        for pointer in input.player(Player(0)).pointers() {
            let x = pointer.position[0];
            while x % 64 == 0 && n <= x / 64 {
                let at = exact_game_core::math::Vec3::new(-9.0, -12.0, -1.0);
                let pose = exact_game_core::math::Pose::IDENTITY;
                w.spawn(exact_game_core::Transform(exact_game_core::math::Pose {
                    translation: at,
                    ..pose
                }));
                n += 1;
            }
        }
    }
    fn present(
        w: &exact_game_core::Read,
        p: &mut exact_game_core::Present,
        s: &exact_game_core::Settings,
    ) {
        Drift::present(w, p, s)
    }
    fn view(w: &exact_game_core::Read, v: &mut exact_game_core::ViewTick) {
        Drift::view(w, v)
    }
}

/// The pointer event a [`Marked`] world admits `n`-th: the first presses, which
/// starts the contact the others move.
pub fn mark(n: usize) -> Event {
    use exact_game_core::PointerPhase::{Down, Move};
    Event::Pointer([n as f64, 0.0], [Move, Down][usize::from(n == 0)])
}
