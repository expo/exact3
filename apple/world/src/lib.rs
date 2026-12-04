//! iOS UIKit World Host link unit (LLP 1187.000 U1–U3 & C1).
//!
//! Runs an [`exact_game_core::Game`] simulation on a dedicated world thread
//! bound to one UIKit `WorldView` (`CAMetalLayer`), coalesces plain JSON
//! surface records (`<= 65,536` bytes) into a single main-thread slot for
//! `exactSurface(<name>)`, and forwards bounded `postMessage(text, <name>)`
//! commands and monotonic-timestamp touch/action inputs without blocking UIKit.
//!
//! Holds zero process-global state; every resource is owned by [`WorldSession`].

#[allow(unsafe_code)]
pub mod ffi;
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
mod metal_mount;

use exact_game_core::{
    data, Game, Identity, Inbound, InputEvent, InputKind, Player, Pointer, PointerPhase, Sim,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Maximum UTF-8 byte length of a single `exactSurface` JSON record or
/// `postMessage` text command across the world host boundary.
pub const MAX_RECORD_BYTES: usize = 65_536;

/// Maximum number of queued `postMessage` commands buffered before the world
/// thread drains them (matches `host/web-js/commands.js`).
pub const MAX_PENDING_POSTS: usize = 64;

/// Touch/pointer/action/lifecycle event delivered from the UIKit main thread to
/// the dedicated world frame thread.
#[derive(Clone, Debug, PartialEq)]
pub enum WorldInput {
    /// Touch or pointer contact phase at logical points `(x, y)` with UIKit
    /// monotonic event timestamp in seconds.
    Pointer {
        phase: PointerPhase,
        at: [f64; 2],
        timestamp_s: f64,
    },
    /// Logical action pressed or released with monotonic timestamp.
    Action {
        name: String,
        down: bool,
        timestamp_s: f64,
    },
    /// Text command released from Contract UI via `postMessage(text, surface)`.
    Message(String),
    /// Drawable pixel dimensions and backing scale updated by `layoutSubviews`.
    Resize { pixels: [u32; 2], scale: f32 },
    /// View visibility changed (`didMoveToWindow`).
    Visible(bool),
    /// App lifecycle suspension (`willResignActive` / `didBecomeActive`).
    Suspend(bool),
    /// Advance `n` simulation ticks immediately (used by display-link pacing or tests).
    Step(u64),
    /// Shut down the world thread cleanly.
    Close,
}

/// Producer implemented by a mounted game world to supply plain JSON surface
/// records for `exactSurface(<name>)` and identify its inbound message topic.
pub trait WorldSurface: Send + 'static {
    /// Topic used when delivering `postMessage(text, surface)` into `Sim`.
    fn command_topic(&self) -> &str;

    /// Returns a newer plain JSON object string (`<= MAX_RECORD_BYTES`) when
    /// the surface record changed since the previous frame, or `None`.
    fn record(&mut self, sim: &Sim) -> Option<String>;
}

/// Single-slot coalescing record mailbox shared between the world thread and
/// the UIKit main thread.
pub type SurfaceSlot = Arc<Mutex<Option<String>>>;

/// Session-owned handle to one running UIKit world on its dedicated thread.
/// Dropping [`WorldSession`] asks the world thread to exit and joins it.
pub struct WorldSession {
    surface_name: String,
    tx: Sender<WorldInput>,
    slot: SurfaceSlot,
    queued_posts: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

impl WorldSession {
    /// Spawns a dedicated frame thread owning `Sim` and `surface`, invoking
    /// `wake` whenever a fresher `exactSurface` JSON record is stored in the
    /// coalescing slot.
    pub fn start<G, S>(
        surface_name: impl Into<String>,
        args: G::Args,
        seed: u64,
        identity: Identity,
        mut surface: S,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String>
    where
        G: Game,
        G::Args: Send + 'static,
        S: WorldSurface,
    {
        let surface_name = surface_name.into();
        if surface_name.trim().is_empty() {
            return Err("world surface name must not be empty".into());
        }
        let (tx, rx) = mpsc::channel();
        let slot: SurfaceSlot = Arc::new(Mutex::new(None));
        let queued_posts = Arc::new(AtomicUsize::new(0));
        let (boot_tx, boot_rx) = mpsc::sync_channel::<Result<(), String>>(1);

        let thread_slot = slot.clone();
        let thread_posts = queued_posts.clone();
        let thread_name = format!("exact-world-{surface_name}");
        let handle = thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let mut sim = match Sim::new::<G>(args, seed, identity) {
                    Ok(sim) => sim,
                    Err(err) => {
                        let _ = boot_tx.send(Err(format!("world boot refused: {err:?}")));
                        return;
                    }
                };
                // Publish initial frame record before signaling boot ready so callers
                // observe a deterministic first record immediately after `start`.
                sim.step(1);
                publish_record(&mut surface, &sim, &thread_slot, &wake);
                let _ = boot_tx.send(Ok(()));
                run_world_loop(sim, surface, rx, thread_slot, thread_posts, wake);
            })
            .map_err(|e| format!("failed to spawn world thread: {e}"))?;

        match boot_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                surface_name,
                tx,
                slot,
                queued_posts,
                thread: Some(handle),
            }),
            Ok(Err(err)) => {
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = handle.join();
                Err("world thread exited before boot completed".into())
            }
        }
    }

    /// Surface name bound to `exactSurface(<name>)`.
    pub fn surface_name(&self) -> &str {
        &self.surface_name
    }

    /// Enqueues a touch/pointer event with its monotonic UIKit timestamp.
    pub fn pointer(&self, phase: PointerPhase, at: [f64; 2], timestamp_s: f64) -> bool {
        self.tx
            .send(WorldInput::Pointer {
                phase,
                at,
                timestamp_s,
            })
            .is_ok()
    }

    /// Enqueues a logical action press/release with its monotonic UIKit timestamp.
    pub fn action(&self, name: impl Into<String>, down: bool, timestamp_s: f64) -> bool {
        self.tx
            .send(WorldInput::Action {
                name: name.into(),
                down,
                timestamp_s,
            })
            .is_ok()
    }

    /// Updates drawable pixel size and display scale from `layoutSubviews`.
    pub fn resize(&self, pixels: [u32; 2], scale: f32) -> bool {
        self.tx.send(WorldInput::Resize { pixels, scale }).is_ok()
    }

    /// Updates visibility from `didMoveToWindow`.
    pub fn set_visible(&self, visible: bool) -> bool {
        self.tx.send(WorldInput::Visible(visible)).is_ok()
    }

    /// Suspends or resumes simulation stepping on app lifecycle edges.
    pub fn set_suspended(&self, suspended: bool) -> bool {
        self.tx.send(WorldInput::Suspend(suspended)).is_ok()
    }

    /// Requests `ticks` simulation steps immediately.
    pub fn step(&self, ticks: u64) -> bool {
        self.tx.send(WorldInput::Step(ticks)).is_ok()
    }

    /// Releases a `postMessage(text, surface)` command to the world thread in
    /// FIFO order, enforcing the 65,536-byte limit and 64-command queue cap.
    pub fn post_message(&self, text: impl Into<String>) -> Result<(), String> {
        let text = text.into();
        if text.len() > MAX_RECORD_BYTES {
            return Err(format!(
                "postMessage exceeds {MAX_RECORD_BYTES} bytes ({})",
                text.len()
            ));
        }
        let prev = self.queued_posts.fetch_add(1, Ordering::AcqRel);
        if prev >= MAX_PENDING_POSTS {
            self.queued_posts.fetch_sub(1, Ordering::AcqRel);
            return Err(format!(
                "postMessage dropped: {MAX_PENDING_POSTS} posts already wait for surface \"{}\"",
                self.surface_name
            ));
        }
        if self.tx.send(WorldInput::Message(text)).is_err() {
            self.queued_posts.fetch_sub(1, Ordering::AcqRel);
            return Err("world thread is closed".into());
        }
        Ok(())
    }

    /// Takes the newest coalesced `exactSurface` JSON record published by the
    /// world thread, if one arrived since the previous take.
    pub fn take_record(&self) -> Option<String> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Stops and joins the world thread cleanly.
    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let _ = self.tx.send(WorldInput::Close);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WorldSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn publish_record<S: WorldSurface>(
    surface: &mut S,
    sim: &Sim,
    slot: &SurfaceSlot,
    wake: &Arc<dyn Fn() + Send + Sync>,
) {
    let Some(json) = surface.record(sim) else {
        return;
    };
    if json.len() > MAX_RECORD_BYTES {
        return;
    }
    let trimmed = json.trim();
    if !(trimmed.starts_with('{') && trimmed.ends_with('}')) {
        return;
    }
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(json);
    wake();
}

fn run_world_loop<S: WorldSurface>(
    mut sim: Sim,
    mut surface: S,
    rx: Receiver<WorldInput>,
    slot: SurfaceSlot,
    queued_posts: Arc<AtomicUsize>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let mut visible = true;
    let mut suspended = false;
    let mut last_timestamp_s = 0.0_f64;
    let mut view_points = [390.0_f64, 844.0_f64];

    loop {
        let first = match rx.recv_timeout(Duration::from_millis(16)) {
            Ok(ev) => Some(ev),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };

        let mut dirty = false;
        let mut requested_steps = 0u64;
        let mut iter_events = Vec::new();
        if let Some(ev) = first {
            iter_events.push(ev);
        }
        while let Ok(ev) = rx.try_recv() {
            iter_events.push(ev);
        }

        for ev in iter_events {
            match ev {
                WorldInput::Close => return,
                WorldInput::Visible(v) => visible = v,
                WorldInput::Suspend(s) => suspended = s,
                WorldInput::Resize { pixels, scale } => {
                    let s = f64::from(scale.max(1.0));
                    view_points = [f64::from(pixels[0]) / s, f64::from(pixels[1]) / s];
                    dirty = true;
                }
                WorldInput::Step(n) => {
                    requested_steps = requested_steps.saturating_add(n);
                }
                WorldInput::Pointer {
                    phase,
                    at,
                    timestamp_s,
                } => {
                    if timestamp_s.is_finite() && timestamp_s >= last_timestamp_s {
                        last_timestamp_s = timestamp_s;
                    }
                    let pointer = Pointer {
                        position: [(at[0] * 64.0).round() as i32, (at[1] * 64.0).round() as i32],
                        view_size: [
                            (view_points[0] * 64.0).round().max(1.0) as u32,
                            (view_points[1] * 64.0).round().max(1.0) as u32,
                        ],
                        view: 0,
                        phase,
                        ray: None,
                    };
                    let _ = sim.input(InputEvent {
                        at: sim.tick(),
                        player: Player(0),
                        kind: InputKind::Pointer(pointer),
                    });
                    dirty = true;
                }
                WorldInput::Action {
                    name,
                    down,
                    timestamp_s,
                } => {
                    if timestamp_s.is_finite() && timestamp_s >= last_timestamp_s {
                        last_timestamp_s = timestamp_s;
                    }
                    let kind = if down {
                        InputKind::Pressed(name)
                    } else {
                        InputKind::Released(name)
                    };
                    let _ = sim.input(InputEvent {
                        at: sim.tick(),
                        player: Player(0),
                        kind,
                    });
                    dirty = true;
                }
                WorldInput::Message(text) => {
                    queued_posts.fetch_sub(1, Ordering::AcqRel);
                    let _ = sim.input(InputEvent {
                        at: sim.tick(),
                        player: Player(0),
                        kind: InputKind::Message(Inbound {
                            topic: surface.command_topic().into(),
                            payload: data::encode(&text),
                        }),
                    });
                    dirty = true;
                }
            }
        }

        if !suspended && (visible || requested_steps > 0) {
            let steps = requested_steps.max(u64::from(dirty));
            if steps > 0 {
                sim.step(steps);
                publish_record(&mut surface, &sim, &slot, &wake);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_game_core::{components, Data, Input, Registration, World};
    use std::sync::atomic::AtomicU32;

    const TEST_IDENTITY: Identity = Identity {
        logic: 1,
        content: 1,
    };

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
    struct Counter {
        value: u32,
        taps: u32,
    }

    components! {
        saved: [Counter],
    }

    struct CounterWorld;

    impl Game for CounterWorld {
        type Args = ();

        fn registration() -> Registration {
            Registration::new().list(list())
        }

        fn setup(world: &mut World, _: &()) {
            world.spawn(Counter::default());
        }

        fn tick(world: &mut World, input: &Input, _: &()) {
            let mut inc = 0u32;
            for ev in input.messages() {
                if ev.topic == "world.cmd" {
                    if let Ok(text) = data::decode::<String>(&ev.payload) {
                        if text == "inc" {
                            inc += 1;
                        } else if text == "add10" {
                            inc += 10;
                        }
                    }
                }
            }
            let taps = input
                .player(Player(0))
                .pointers()
                .filter(|p| p.phase == PointerPhase::Down)
                .count() as u32;
            world.query::<&mut Counter>().for_each(|mut c| {
                c.value += inc;
                c.taps += taps;
            });
        }
    }

    struct CounterSurface {
        last: Option<(u32, u32)>,
        oversized: bool,
    }

    impl WorldSurface for CounterSurface {
        fn command_topic(&self) -> &str {
            "world.cmd"
        }

        fn record(&mut self, sim: &Sim) -> Option<String> {
            if self.oversized {
                return Some(format!("{{\"pad\":\"{}\"}}", "x".repeat(MAX_RECORD_BYTES)));
            }
            let read = sim.world();
            let mut cur = (0u32, 0u32);
            read.query::<&Counter>().for_each(|c| {
                cur = (c.value, c.taps);
            });
            if self.last == Some(cur) {
                return None;
            }
            self.last = Some(cur);
            Some(format!("{{\"value\":{},\"taps\":{}}}", cur.0, cur.1))
        }
    }

    #[test]
    fn world_session_delivers_surface_records_pointers_and_fifo_posts() {
        let wakes = Arc::new(AtomicU32::new(0));
        let wakes_cb = wakes.clone();
        let session = WorldSession::start::<CounterWorld, _>(
            "world",
            (),
            1,
            TEST_IDENTITY,
            CounterSurface {
                last: None,
                oversized: false,
            },
            Arc::new(move || {
                wakes_cb.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .expect("world session boots");

        assert_eq!(session.surface_name(), "world");
        let initial = session
            .take_record()
            .expect("initial boot record published");
        assert_eq!(initial, r#"{"value":0,"taps":0}"#);
        assert!(wakes.load(Ordering::SeqCst) >= 1);

        // Send monotonic touch + FIFO postMessage commands.
        assert!(session.pointer(PointerPhase::Down, [120.0, 240.0], 10.5));
        assert!(session.pointer(PointerPhase::Up, [120.0, 240.0], 10.6));
        session.post_message("inc").unwrap();
        session.post_message("add10").unwrap();
        assert!(session.step(1));

        // Wait briefly for the world thread to coalesce and publish the updated record.
        let mut latest = None;
        for _ in 0..100 {
            if let Some(rec) = session.take_record() {
                latest = Some(rec);
                if latest.as_deref() == Some(r#"{"value":11,"taps":1}"#) {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(latest.as_deref(), Some(r#"{"value":11,"taps":1}"#));

        // Reject oversized postMessage cleanly.
        let too_big = "a".repeat(MAX_RECORD_BYTES + 1);
        assert!(session.post_message(too_big).is_err());

        session.close();
    }

    #[test]
    fn oversized_surface_records_are_never_published() {
        let wakes = Arc::new(AtomicU32::new(0));
        let wakes_cb = wakes.clone();
        let session = WorldSession::start::<CounterWorld, _>(
            "world",
            (),
            1,
            TEST_IDENTITY,
            CounterSurface {
                last: None,
                oversized: true,
            },
            Arc::new(move || {
                wakes_cb.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .expect("world session boots");

        assert_eq!(session.take_record(), None);
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
        session.close();
    }
}
