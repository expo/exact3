//! A spike for LLP 1187.000, not for landing: a view of a session whose layer is
//! a `CAMetalLayer`, presented through the Metal executor from a thread that is
//! not the main thread, paced by the executor's display link, with input handed
//! over as plain values that carry the event's own timestamp.
//!
//! The host (an AppKit window on a Mac, a view inside a session's view on iOS)
//! makes the view and its layer on the main thread and calls [`Mount::start`].
//! Everything else here runs on the frame thread: it makes the device, attaches
//! and paces the layer, and for each display update drains the input queue,
//! places the world for the update's target presentation time, encodes one
//! frame and submits it. What the HUD reads leaves as one text record, at most
//! one a frame, through a slot the main thread empties in its own turn.
#![cfg(target_vendor = "apple")]

pub mod c;
mod report;

pub use report::{Quantiles, Report};

use exact_gpu_device::*;
use exact_gpu_metal::{DisplayUpdate, MetalDevice, MetalSurfaceConfig, Pacing};
use objc2::rc::Retained;
use objc2_quartz_core::{CACurrentMediaTime, CAMetalLayer};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// A view's Metal layer, made on the main thread and handed to the frame thread.
pub struct HostLayer(Retained<CAMetalLayer>);

// SAFETY: the frame thread only gives the layer to the executor, which sets its
// device, format and drawable size and takes its drawables. Core Animation takes
// those calls from any thread, as the executor's own window layer relies on.
unsafe impl Send for HostLayer {}

impl HostLayer {
    pub fn new(layer: Retained<CAMetalLayer>) -> Self {
        Self(layer)
    }

    /// Retains the layer a host's view owns.
    ///
    /// # Safety
    /// `layer` is null or points to a live `CAMetalLayer`.
    pub unsafe fn retain(layer: *mut std::ffi::c_void) -> Option<Self> {
        // SAFETY: the caller's contract.
        unsafe { Retained::retain(layer.cast::<CAMetalLayer>()) }.map(Self)
    }
}

/// One input as it crosses: the event's own timestamp, in seconds on the clock
/// `CACurrentMediaTime` reads (the clock of `NSEvent.timestamp` and
/// `UIEvent.timestamp`), and what it was.
#[derive(Clone, Copy, Debug)]
pub struct Input {
    pub stamp: f64,
    pub kind: u32,
}

#[derive(Default)]
struct Shared {
    /// The newest record the main thread has not taken.
    record: Mutex<Option<String>>,
    measuring: AtomicBool,
    finished: AtomicBool,
    stop: AtomicBool,
}

/// A mounted view: the host's handle on the frame thread. No call here waits
/// on the frame thread but [`Mount::end`].
pub struct Mount {
    inputs: mpsc::Sender<Input>,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<Result<Report, String>>>,
}

impl Mount {
    /// Starts the frame thread, which presents `warmup + frames` frames to
    /// `layer` at `pixels` and measures the last `frames`. `wake` is called
    /// from the frame thread when a record waits, when measuring begins and
    /// when the run ends; it must only post to the main thread.
    pub fn start(
        layer: HostLayer,
        pixels: [u32; 2],
        frames: usize,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Mount, String> {
        let (inputs, taken) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        let thread = std::thread::Builder::new()
            .name("exact-game".into())
            .spawn(move || {
                let report = frame_thread(layer, pixels, frames, taken, &theirs, &wake);
                theirs.finished.store(true, Ordering::Release);
                wake();
                report
            })
            .map_err(|e| format!("no frame thread: {e}"))?;
        Ok(Mount {
            inputs,
            shared,
            thread: Some(thread),
        })
    }

    /// Hands one input over: a channel send, on the thread the event came on.
    pub fn input(&self, input: Input) {
        let _ = self.inputs.send(input);
    }

    /// The newest record not yet taken, for the main thread's turn.
    pub fn take_record(&self) -> Option<String> {
        self.shared.record.lock().ok()?.take()
    }

    /// Whether the measured frames have begun.
    pub fn measuring(&self) -> bool {
        self.shared.measuring.load(Ordering::Acquire)
    }

    pub fn finished(&self) -> bool {
        self.shared.finished.load(Ordering::Acquire)
    }

    /// Stops the frame thread and joins it: its report, or why it stopped.
    pub fn end(mut self) -> Result<Report, String> {
        self.shared.stop.store(true, Ordering::Release);
        let thread = self.thread.take().expect("a mount ends once");
        thread
            .join()
            .map_err(|_| "the frame thread panicked".to_string())?
    }
}

const SURFACE: SurfaceId = SurfaceId(1);
const TARGET: Handle<Texture> = Handle::new(0, 1);
const TARGET_VIEW: Handle<TextureView> = Handle::new(0, 1);
const QUADS: [Handle<Texture>; 2] = [Handle::new(1, 1), Handle::new(2, 1)];
const QUAD_VIEWS: [Handle<TextureView>; 2] = [Handle::new(1, 1), Handle::new(2, 1)];
/// The quad's side, in pixels.
const SIDE: u32 = 96;
/// Frames presented before the measured ones.
pub const WARMUP: usize = 120;
/// How long the frame thread waits for the display's next update.
const WAIT: Duration = Duration::from_secs(1);

/// The world: a quad that crosses the view and back every two seconds, and
/// changes colour at each input.
#[derive(Default)]
struct World {
    at: [u32; 2],
    colour: usize,
    inputs: u64,
    leg: i64,
    legs: u64,
}

impl World {
    fn admit(&mut self, _input: Input) {
        self.colour ^= 1;
        self.inputs += 1;
    }

    /// Places the quad for `time`, the time the frame will be shown; true when
    /// the record a HUD reads changed.
    fn place(&mut self, time: f64, [width, height]: [u32; 2]) -> bool {
        let phase = (time * 0.5).fract();
        let across = 1.0 - (2.0 * phase - 1.0).abs();
        self.at = [
            (across * f64::from(width - SIDE)) as u32,
            (height - SIDE) / 2,
        ];
        let leg = time.floor() as i64;
        let turned = std::mem::replace(&mut self.leg, leg) != leg;
        self.legs += u64::from(turned);
        turned
    }

    fn record(&self) -> String {
        format!("{{\"inputs\":{},\"legs\":{}}}", self.inputs, self.legs)
    }

    /// One frame: the background cleared, the quad copied to its place, presented.
    fn frame(&self) -> Frame {
        let [x, y] = self.at;
        Frame {
            commands: vec![
                Command::BeginRenderPass(clear(TARGET_VIEW, [0.05, 0.07, 0.16])),
                Command::EndRenderPass,
                Command::CopyTexture {
                    source: QUADS[self.colour],
                    region: Rect {
                        x: 0,
                        y: 0,
                        width: SIDE,
                        height: SIDE,
                    },
                    target: TARGET,
                    x,
                    y,
                },
                Command::Present {
                    target: PresentTarget::Surface {
                        surface: SURFACE,
                        texture: TARGET,
                    },
                },
            ],
            bytes: vec![],
        }
    }
}

/// A pass that clears `view` to an opaque colour, given as red, green, blue.
fn clear(view: Handle<TextureView>, [r, g, b]: [f32; 3]) -> PassDesc {
    // The layer is BGRA8, and so is every texture here: a clear names channels.
    let value = [r, g, b, 1.0].map(Scalar::new);
    PassDesc {
        pass: 1,
        reads: vec![],
        depth: None,
        colors: vec![ColorAttachment {
            view,
            resolve: None,
            store: Store::Store,
            load: ColorLoad::Clear(value),
        }],
    }
}

/// What the world's frames draw from: the target and two quads of one colour each.
fn setup([width, height]: [u32; 2]) -> Frame {
    let texture = |width, height, usage| TextureDesc {
        size: Size { width, height },
        samples: SampleCount::One,
        usage,
        format: Format::Bgra8Unorm,
        layers: 0,
    };
    let drawn = TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC;
    let mut commands = vec![
        Command::CreateTexture(
            TARGET,
            texture(width, height, drawn | TextureUsage::COPY_DST),
        ),
        Command::CreateTextureView(TARGET_VIEW, TARGET),
    ];
    for (i, colour) in [[1.0, 0.62, 0.1], [0.2, 0.85, 0.75]]
        .into_iter()
        .enumerate()
    {
        commands.extend([
            Command::CreateTexture(QUADS[i], texture(SIDE, SIDE, drawn)),
            Command::CreateTextureView(QUAD_VIEWS[i], QUADS[i]),
            Command::BeginRenderPass(clear(QUAD_VIEWS[i], colour)),
            Command::EndRenderPass,
        ]);
    }
    Frame {
        commands,
        bytes: vec![],
    }
}

/// One presented frame's times, in seconds on `CACurrentMediaTime`'s clock.
pub(crate) struct FrameTime {
    pub id: SubmissionId,
    /// When the display link's update reached its delegate, and the time the
    /// display will show a frame presented for it.
    pub arrived: f64,
    pub target: f64,
    /// When the frame thread took the update, and when its submit returned.
    pub began: f64,
    pub done: f64,
    /// The frame thread's CPU time between those.
    pub cpu: f64,
}

/// What a run gathered, before it is read.
pub(crate) struct Gathered {
    pub pacing: String,
    pub pixels: [u32; 2],
    pub times: Vec<FrameTime>,
    /// Each input's stamp and the index, among `times`, of the frame that admitted it.
    pub inputs: Vec<(f64, usize)>,
    pub presented: Vec<exact_gpu_metal::Presented>,
    pub skipped: usize,
    pub missed: usize,
    pub records: usize,
}

fn refused(reply: &Reply) -> Option<String> {
    match &reply.body {
        ReplyBody::Refused(reason) => {
            Some(format!("{:?} was refused: {reason:?}", reply.submission))
        }
        ReplyBody::Fault { reason, .. } => {
            Some(format!("{:?} faulted: {reason}", reply.submission))
        }
        ReplyBody::DeviceLost { .. } => Some("the device was lost".into()),
        _ => None,
    }
}

/// The display's next update and its drawable, held for the next present; or
/// none when the display gave none in time.
fn acquire(d: &mut MetalDevice) -> Result<Option<DisplayUpdate>, String> {
    match d.metal_pacing(SURFACE) {
        Some(Pacing::DisplayLink) => d.next_display_update(SURFACE, WAIT),
        // The layer's own `nextDrawable` paces: it returns when a drawable is
        // free, and says nothing of when the frame will be shown.
        _ => Ok(d.acquire_drawable(SURFACE, WAIT)?.then(|| {
            let now = CACurrentMediaTime();
            DisplayUpdate {
                serial: 0,
                arrived: now,
                target: now,
                target_presentation: now,
                drawable_id: 0,
            }
        })),
    }
}

fn frame_thread(
    layer: HostLayer,
    pixels: [u32; 2],
    frames: usize,
    inputs: mpsc::Receiver<Input>,
    shared: &Shared,
    wake: &dyn Fn(),
) -> Result<Report, String> {
    user_interactive();
    let mut d = MetalDevice::new(Capabilities::default())?;
    let config = MetalSurfaceConfig {
        width: pixels[0],
        height: pixels[1],
        format: Format::Bgra8Unorm,
        allows_next_drawable_timeout: true,
    };
    d.attach_metal_layer(SURFACE, layer.0, config)?;
    d.record_presentations(SURFACE)?;
    let pacing = match d.pace_metal_layer(SURFACE, None) {
        Ok(pacing) => pacing,
        Err(reason) => match d.metal_pacing(SURFACE) {
            Some(pacing @ Pacing::NextDrawable(_)) => pacing,
            _ => return Err(reason),
        },
    };
    let mut next = 1;
    let mut submit = |d: &mut MetalDevice, frame: &Frame| {
        let id = SubmissionId(next);
        next += 1;
        d.submit(id, frame);
        id
    };
    submit(&mut d, &setup(pixels));
    let mut world = World::default();
    let mut gathered = Gathered {
        pacing: format!("{pacing:?}"),
        pixels,
        times: Vec::with_capacity(frames),
        inputs: vec![],
        presented: vec![],
        skipped: 0,
        missed: 0,
        records: 0,
    };
    let mut drawn = 0;
    let mut published = 0;
    while drawn < WARMUP + frames && !shared.stop.load(Ordering::Acquire) {
        let Some(update) = acquire(&mut d)? else {
            gathered.missed += 1;
            if gathered.missed > 5 {
                return Err(
                    "the display gave no update for five seconds; is the view on screen?".into(),
                );
            }
            continue;
        };
        let measured = drawn >= WARMUP;
        let (began, cpu) = (CACurrentMediaTime(), thread_cpu());
        // Input is admitted here, at the frame, each event with its own stamp.
        while let Ok(input) = inputs.try_recv() {
            world.admit(input);
            if measured {
                gathered.inputs.push((input.stamp, gathered.times.len()));
            }
        }
        let turned = world.place(update.target_presentation, pixels);
        let id = submit(&mut d, &world.frame());
        for reply in d.poll() {
            if let Some(reason) = refused(&reply) {
                return Err(reason);
            }
            let skipped = matches!(reply.body, ReplyBody::PresentSkipped { .. });
            gathered.skipped += usize::from(skipped && measured);
        }
        let (done, cpu) = (CACurrentMediaTime(), thread_cpu() - cpu);
        if measured {
            gathered.times.push(FrameTime {
                id,
                arrived: update.arrived,
                target: update.target_presentation,
                began,
                done,
                cpu,
            });
        }
        // The record leaves at most once a frame, and only when it changed;
        // one that waits untaken is replaced, and the main thread is woken
        // only for a slot that was empty.
        if turned || world.inputs != published {
            published = world.inputs;
            let mut slot = shared
                .record
                .lock()
                .map_err(|_| "the record slot is poisoned")?;
            let empty = slot.replace(world.record()).is_none();
            drop(slot);
            gathered.records += usize::from(measured);
            if empty {
                wake();
            }
        }
        drawn += 1;
        if drawn == WARMUP {
            shared.measuring.store(true, Ordering::Release);
            wake();
        }
    }
    shared.measuring.store(false, Ordering::Release);
    wake();
    // A drawable's presented handler runs once it has left the screen's queue.
    let deadline = Instant::now() + Duration::from_secs(2);
    let wanted = WARMUP + gathered.times.len();
    while d.presentations(SURFACE).len() < wanted && Instant::now() < deadline {
        for reply in d.poll() {
            if let Some(reason) = refused(&reply) {
                return Err(reason);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    gathered.presented = d.presentations(SURFACE);
    gathered.pacing = format!(
        "{} (at the end: {:?})",
        gathered.pacing,
        d.metal_pacing(SURFACE)
    );
    d.detach_surface(SURFACE);
    Ok(Report::read(gathered))
}

#[repr(C)]
struct Timespec {
    seconds: i64,
    nanoseconds: i64,
}

unsafe extern "C" {
    fn clock_gettime(clock: i32, time: *mut Timespec) -> i32;
    fn pthread_set_qos_class_self_np(class: u32, relative_priority: i32) -> i32;
}

/// The calling thread's CPU time, in seconds (`CLOCK_THREAD_CPUTIME_ID`).
pub fn thread_cpu() -> f64 {
    const CLOCK_THREAD_CPUTIME_ID: i32 = 16;
    let mut time = Timespec {
        seconds: 0,
        nanoseconds: 0,
    };
    // SAFETY: a POSIX call that writes one timespec the caller owns.
    unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut time) };
    time.seconds as f64 + time.nanoseconds as f64 * 1e-9
}

/// Asks for the scheduling class of work a person is waiting on to see
/// (`QOS_CLASS_USER_INTERACTIVE`, `pthread/qos.h`).
fn user_interactive() {
    const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;
    // SAFETY: a public pthread call on the calling thread, with a class constant.
    unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) };
}
