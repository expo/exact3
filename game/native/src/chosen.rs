//! The default entry's screen on a Mac whose binary holds both (LLP 1187 D1):
//! the Metal executor's for a game that gave its shader bundle, where the
//! screen's own device is made and admitted and takes its first use (its
//! screen, on the window's layer where there is a window); else wgpu's. The
//! choice is that device's making and first use, on the thread that owns it:
//! the device that is admitted is the one the screen draws on, and no other is
//! made to find out. The first line the host logs says which screen will draw,
//! with the cause of a stay on wgpu, and it is logged after that first use and
//! before the game starts. Nothing falls to wgpu after that line: what refuses
//! once the session exists is the run's error (`spawn_by`, `held::run_on_by`).
use crate::metal::{self, Here, Mac};
use crate::{held, window, Command, Display, Options, Wgpu};
use exact_game_core::Game;
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::Instant;

/// An offscreen display of a size in pixels, made on the thread that calls.
type Made = Result<Box<dyn Display>, String>;

/// A Mac whose binary holds both screens: the Metal screen's steps (`Mac`),
/// wgpu's screen, and where the host's first line goes. This one, or a
/// check's double.
pub(crate) trait Both: Mac {
    /// The display of a Metal screen made with no window.
    fn shows(&self, screen: Self::Screen) -> Box<dyn Display>;
    /// wgpu's offscreen display, made on the thread that calls.
    fn wgpu(&self, pixels: [u32; 2]) -> Made;
    fn log(&self, line: &str);
}

impl Both for Here {
    fn shows(&self, screen: metal::MetalScreen) -> Box<dyn Display> {
        Box::new(crate::Gpu::on(screen, None))
    }
    fn wgpu(&self, pixels: [u32; 2]) -> Made {
        let display = <Wgpu as crate::Executor>::offscreen(pixels)?;
        Ok(Box::new(display) as Box<dyn Display>)
    }
    fn log(&self, line: &str) {
        eprintln!("{line}");
    }
}

/// The offscreen display of a run, made on the thread that calls and owns
/// it, after the line that says which screen it is.
pub(crate) fn offscreen<M: Both>(mac: &M, bundle: bool, pixels: [u32; 2]) -> Made {
    let (made, line) = choose(bundle, || {
        let (device, name) = metal::admitted(mac)?;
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
/// calls: the world's thread, started here, makes the Metal screen's device
/// and admits it; this thread makes the window's `layer`; the world's thread
/// attaches it. A refusal of any of them ends that thread, with what it made
/// dropped there and the layer back on this one, and is the cause of the stay
/// on wgpu, of which nothing has been made. The line is logged after the last
/// of them, so it names the screen that will draw. Returns the world's thread
/// with its Metal screen, or none for wgpu.
pub(crate) fn window<M: Both>(
    mac: &M,
    bundle: bool,
    pixels: [u32; 2],
    layer: impl FnOnce() -> Result<M::Layer, String>,
) -> Option<Early<M::Screen>> {
    let (early, line) = choose(bundle, || {
        let admit = mac.clone();
        let (name, early) = Early::start(move || metal::admitted(&admit))?;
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

/// Chooses the screen. The Metal screen draws from a game's baked bundle (D3)
/// on a GPU the executor is admitted on (§3): for a game that gave its
/// `bundle`, `metal` makes that screen's own device, and what it made is what
/// the run draws on. A game with no bundle, and one whose Metal screen was not
/// made, stays on wgpu, and `metal` is not called for the first. Returns what
/// `metal` made, or none for wgpu, and the line that says which, with what
/// `metal` said of its screen or the cause of the stay.
pub(crate) fn choose<T>(
    bundle: bool,
    metal: impl FnOnce() -> Result<(String, T), String>,
) -> (Option<T>, String) {
    if !bundle {
        let line = "the game gave no shader bundle, which the Metal screen draws from: the \
                    host stays on wgpu; fix: give the game's bundle to Start::shaders";
        return (None, line.into());
    }
    match metal() {
        Ok((screen, made)) => (
            Some(made),
            format!("the host runs on the Metal screen ({screen})"),
        ),
        Err(cause) => (None, format!("{cause}: the host stays on wgpu")),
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

/// Runs `command` on the screen chosen for the Mac it starts on.
pub(crate) fn run<G: Game<Args: Send>>(
    options: Options<G>,
    command: Command,
    started: Instant,
) -> Result<(), String> {
    match command {
        Command { held: true, .. } if !command.window => held_on(&Here, &options, &command),
        Command {
            offscreen: true, ..
        } => {
            // On the world's thread, before its session.
            let bundle = options.start.bundle().is_some();
            let make = move |pixels| offscreen(&Here, bundle, pixels);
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
        true => Some(offscreen(mac, options.start.bundle().is_some(), pixels)?),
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
