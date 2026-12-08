//! The default entry selects its device once, on the thread that owns it (LLP 1187 D1).
//! The first line follows construction, admission and the target's attachment.
//! A later refusal belongs to the running session.
#[cfg(target_os = "macos")]
use crate::metal::{self as platform, Here, Mac, MetalScreen as NativeScreen};
#[cfg(target_os = "linux")]
use crate::vulkan::{self as platform, Here, System as Mac, VulkanScreen as NativeScreen};
#[cfg(target_os = "macos")]
const NAME: &str = "Metal";
#[cfg(target_os = "linux")]
const NAME: &str = "Vulkan";
use crate::{held, window, Command, Display, Options, Wgpu};
use exact_game_core::Game;
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::Instant;

/// An offscreen display of a size in pixels, made on the thread that calls.
type Made = Result<Box<dyn Display>, String>;

/// The two screens a default entry can make and where its first line goes.
pub(crate) trait Both: Mac {
    /// The display of a native screen made with no window.
    fn shows(&self, screen: Self::Screen) -> Box<dyn Display>;
    /// wgpu's offscreen display, made on the thread that calls.
    fn wgpu(&self, pixels: [u32; 2]) -> Made;
    fn log(&self, line: &str);
    /// Admits the game's Vulkan manifest before the device is made.
    #[cfg(target_os = "linux")]
    fn admits(&self, manifest: &[u8]) -> Result<(), String>;
}

impl Both for Here {
    fn shows(&self, screen: NativeScreen) -> Box<dyn Display> {
        Box::new(crate::Gpu::on(screen, None))
    }
    fn wgpu(&self, pixels: [u32; 2]) -> Made {
        let display = <Wgpu as crate::Executor>::offscreen(pixels)?;
        Ok(Box::new(display) as Box<dyn Display>)
    }
    fn log(&self, line: &str) {
        eprintln!("{line}");
    }
    /// The host admits by this build's pin, or the census where it has none.
    #[cfg(target_os = "linux")]
    fn admits(&self, manifest: &[u8]) -> Result<(), String> {
        exact_gpu_vulkan::VulkanDevice::check_manifest(manifest)
    }
}

/// Check the build-time facts on the thread that would own the device.
fn check_bundle<M: Both>(_system: &M, _bytes: &[u8]) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let (_, manifest) = exact_game_render_core::ShaderKeys::decode(_bytes)?;
        _system.admits(manifest)?;
    }
    Ok(())
}

fn offscreen_for<M: Both>(system: &M, bundle: Option<&[u8]>, pixels: [u32; 2]) -> Made {
    if let Err(cause) = bundle.map(|bytes| check_bundle(system, bytes)).transpose() {
        system.log(&stay(cause));
        return system.wgpu(pixels);
    }
    offscreen(system, bundle.is_some(), pixels)
}

fn stay(cause: String) -> String {
    format!("{cause}: the host stays on wgpu")
}

/// Makes the offscreen display on its owning thread. Logs a native choice
/// after attachment, or the cause of a fallback before creating wgpu.
pub(crate) fn offscreen<M: Both>(mac: &M, bundle: bool, pixels: [u32; 2]) -> Made {
    let (made, line) = choose(bundle, || {
        let (device, name) = platform::admitted(mac)?;
        let screen = mac.screen(device, None, pixels);
        Ok((name, mac.shows(screen.map_err(|(cause, _)| cause)?)))
    });
    mac.log(&line);
    match made {
        Some(display) => Ok(display),
        None => mac.wgpu(pixels),
    }
}

/// The screen of a window that is open, chosen on the main thread, which
/// calls: the world's thread, started here, makes the native device
/// and admits it; this thread makes the window's `layer`; the world's thread
/// attaches it. A refusal of any of them ends that thread, with what it made
/// dropped there and the layer back on this one, and is the cause of the stay
/// on wgpu, of which nothing has been made. The line is logged after the last
/// of them, so it names the screen that will draw. Returns the world's thread
/// with its native screen, or none for wgpu.
pub(crate) fn window<M: Both>(
    mac: &M,
    bundle: Option<std::sync::Arc<[u8]>>,
    pixels: [u32; 2],
    layer: impl FnOnce() -> Result<M::Layer, String>,
) -> Option<Early<M::Screen>> {
    let (early, line) = choose(bundle.is_some(), || {
        let admit = mac.clone();
        let (name, early) = Early::start(move || {
            check_bundle(&admit, bundle.as_deref().expect("chosen with a bundle"))?;
            platform::admitted(&admit)
        })?;
        let layer = match layer() {
            Ok(layer) => layer,
            Err(cause) => {
                early.end();
                return Err(cause);
            }
        };
        let attach = mac.clone();
        let early = early.then(move |device| attach.screen(device, Some(layer), pixels));
        // The layer given back is dropped here, where it was made.
        early.map(|early| (name, early)).map_err(|(cause, _)| cause)
    });
    mac.log(&line);
    early
}

/// Makes the native screen for a game with a bundle and supplies the host's first
/// line. On refusal the caller still owns everything it needs to start on wgpu.
pub(crate) fn choose<T>(
    bundle: bool,
    native: impl FnOnce() -> Result<(String, T), String>,
) -> (Option<T>, String) {
    if !bundle {
        let line = format!(
            "the game gave no shader bundle, which the {NAME} screen draws from: the \
                    host stays on wgpu; fix: give the game's bundle to Start::shaders"
        );
        return (None, line);
    }
    match native() {
        Ok((screen, made)) => (
            Some(made),
            format!("the host runs on the {NAME} screen ({screen})"),
        ),
        Err(cause) => (None, stay(cause)),
    }
}

/// What a world's thread runs once, with what it made first.
type Job<T> = Box<dyn FnOnce(T) + Send>;

/// A world's thread started before its world. It makes one thing first (the
/// screen's device, which is not moved between threads), says what became of
/// that, and then runs what it is given with it: a step that makes the next
/// thing of it, or its world.
pub(crate) struct Early<T> {
    jobs: Sender<Job<T>>,
    thread: JoinHandle<()>,
}

impl<T: 'static> Early<T> {
    /// Starts the thread and waits for what `first` made there: its
    /// description, or why it made nothing, and then the thread has ended.
    pub fn start(
        first: impl FnOnce() -> Result<(T, String), String> + Send + 'static,
    ) -> Result<(String, Self), String> {
        let ((jobs, job), (tell, told)) = (mpsc::channel::<Job<T>>(), mpsc::channel());
        let body = move || {
            let made = first().map(|(made, described)| {
                let _ = tell.send(Ok(described));
                made
            });
            match made {
                // What it is given, or nothing: the sender was dropped.
                Ok(made) => drop(job.recv().map(|job| job(made))),
                Err(cause) => drop(tell.send(Err(cause))),
            }
        };
        let thread = std::thread::Builder::new().name("world".into());
        let thread = thread
            .spawn(body)
            .map_err(|e| format!("no world thread: {e}"))?;
        match told.recv() {
            Ok(Ok(described)) => Ok((described, Early { jobs, thread })),
            Ok(Err(cause)) => {
                let _ = thread.join();
                Err(cause)
            }
            Err(_) => Err("the world's thread ended before its device was made".into()),
        }
    }

    /// Runs `step` on the thread with what it made, and waits for it: the
    /// thread with what `step` made of that, or `step`'s refusal, and then the
    /// thread has ended. A panic there is the caller's.
    pub fn then<U: 'static, R: Send + 'static>(
        self,
        step: impl FnOnce(T) -> Result<U, R> + Send + 'static,
    ) -> Result<Early<U>, R> {
        let ((jobs, job), (tell, told)) = (mpsc::channel::<Job<U>>(), mpsc::channel());
        let thread = self.run(Box::new(move |made| match step(made) {
            Ok(made) => {
                let _ = tell.send(None);
                if let Ok(job) = job.recv() {
                    job(made);
                }
            }
            Err(refusal) => drop(tell.send(Some(refusal))),
        }));
        match told.recv() {
            Ok(None) => Ok(Early { jobs, thread }),
            Ok(Some(refusal)) => {
                let _ = thread.join();
                Err(refusal)
            }
            Err(_) => match thread.join() {
                Err(panic) => std::panic::resume_unwind(panic),
                Ok(()) => unreachable!("the step told what it made or panicked"),
            },
        }
    }

    /// Gives the thread its world, which it runs with what it made first.
    pub fn run(self, job: Job<T>) -> JoinHandle<()> {
        let _ = self.jobs.send(job);
        self.thread
    }

    /// Ends the thread, which drops what it made, and waits for that.
    pub fn end(self) {
        drop(self.jobs);
        let _ = self.thread.join();
    }
}

/// Runs `command` on the screen chosen on this system.
pub(crate) fn run<G: Game<Args: Send>>(
    options: Options<G>,
    command: Command,
    started: Instant,
) -> Result<(), String> {
    let system: Here = Default::default();
    #[cfg(debug_assertions)]
    if command.reload_stdio {
        return crate::reload::run_stdio_chosen(&system, &options, &command);
    }
    match command {
        Command { held: true, .. } if !command.window => held_on(&system, &options, &command),
        Command {
            offscreen: true, ..
        } => {
            // On the world's thread, before its session.
            let bundle = options.start.shared_bundle();
            let make = move |pixels| offscreen_for(&system, bundle.as_deref(), pixels);
            crate::offscreen_by(options, command, started, make)
        }
        // The window first; then its screen, chosen once it is open.
        _ => window::both::main(options, command, started),
    }
}

/// A held run with no window, on the screen chosen for `mac`.
pub(crate) fn held_on<M: Both, G: Game>(
    mac: &M,
    options: &Options<G>,
    command: &Command,
) -> Result<(), String> {
    let (points, scale) = (
        command.size.unwrap_or(options.size),
        command.scale.unwrap_or(1.0),
    );
    let pixels = crate::start::sized(command.seed).pixels(points, scale)?;
    // A run that makes no device has no screen to choose, and logs
    // nothing. One that does makes it before the game starts.
    let mut made = match command.displays() {
        true => Some(offscreen_for(mac, options.start.bundle(), pixels)?),
        false => None,
    };
    let mut given = |asked: [u32; 2]| match made.take() {
        Some(display) if asked == pixels => Ok(display),
        _ => Err(format!(
            "the run asks a display of {asked:?} pixels and one of {pixels:?} was made"
        )),
    };
    held::run_on_by(options, command, None, &mut Instant::now(), &mut given)
        .and_then(|(mut world, drawn)| held::write(command, &mut world, &drawn))
        .map(|out| print!("{out}"))
}

#[cfg(test)]
mod tests;
