//! A sounding game in a window (LLP 1183 D10: audio is its own domain): what leaves
//! the world's confirmed ticks becomes batches by the encoder the browser's shell
//! uses ([`Sound`]), and the default output plays them through the player the
//! browser's audio thread runs ([`Player`]), on the device's clock.
//!
//! [`Heard`] is what the window's loop serves once a turn. It opens the default
//! output, without waiting, at the first turn; the output's callback holds a player
//! made at the output's rate, fed through a bounded queue (`handoff`). The player's
//! rule decides what a late or early tick does; nothing here plays a backlog fast.
//!
//! - **A full queue** (the device stopped asking) drops the batch whole and counts
//!   it, and the next batch begins a new history, which restates what continues.
//!   When the device asks again it skips the queued ticks unheard, by the player's
//!   rule, and plays the new history: the dropped batches' one-shots are not heard.
//! - **A burst**: a batch that would have the player hold more than [`ROOM`]
//!   commands unplayed is dropped as one that finds the queue full is, so the
//!   player's storage, reserved for them, never grows on the audio thread.
//! - **A lost output** (unplugged, or the default changed) is opened again, at its
//!   rate, with a player made at that rate, from the next batch on. Each open is
//!   numbered, and what an output tells about an earlier one is dropped.
//! - **No output** is a refusal reported once; the game runs silent, and the output
//!   is looked for again every [`RETRY`] turns.
//! - **What an output tells** (an open completed, a stream lost) wakes the world's
//!   loop, which serves this consumer at once, at rest too.
//! - **A refusing player** (a cue naming a sound that is not registered) falls
//!   silent; its refusal is reported once.
//! - **A suspended window** stops the stream, and a resume starts it; the world's
//!   clock plays none of the time away. The callback writes silence and does not
//!   move the player while the session is suspended, whether or not the stream
//!   stops; an output that cannot stop is closed, and opened again on resume.
//! - **A held run** opens no device: a [`Recorder`] at [`HELD`] renders each batch
//!   as it is handed, and the run writes the samples' digest.
#![forbid(unsafe_code)]

mod device;
mod handoff;
#[doc(hidden)]
pub mod ring;
mod system;

pub use device::{Format, Make, Output, Recorder, Tape, Told};
pub use exact_game_audio_player::{Count, Player};
pub use exact_game_sound::Sound;
pub use handoff::{Callback, Counts, Event};
pub use system::{Cpal, Lost, Platform, System, BLOCK};

use exact_game_audio::{Audio, BusId};
use exact_game_audio_player::output::OutputVolume;
use exact_game_core::Sim;
use exact_game_native::{Consume, Consumer, Run, Wake};
use exact_game_session::{Reader, Unread};
use handoff::{commands, Handed, Link};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;

/// Ticks the player stays behind the newest it holds: one of the loop's jitter and
/// one it renders, as the browser's shell keeps it.
pub const DELAY: u32 = 2;
/// Batches the queue holds: half a second of turns at 60 Hz.
pub const SLOTS: usize = 32;
/// Commands the queue lets a player hold that it has not yet played, the batches
/// waiting for it included: the player's storage is reserved for them, and a batch
/// that would pass them is dropped as one that finds the queue full is.
pub const ROOM: u64 = 1024;
/// Turns between looks for an output while there is none.
pub const RETRY: u64 = 120;
/// The recording a held run renders through, which asks for `HELD_BLOCK` frames
/// at a time.
pub const HELD: Format = Format {
    rate: 48_000,
    channels: 2,
};
const HELD_BLOCK: usize = 128;

/// A mutation a check must refuse (LLP 1177.010 W1), in a development build only.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seed {
    /// The callback makes a `Vec` each call.
    Allocates,
    /// The callback plays what is past the delay at once.
    Backlog,
    /// A batch is stamped as completing a tick more than it does.
    Late,
    /// A batch dropped from a full queue leaves a hole in the stream.
    Gap,
    /// A lost output panics.
    PanicOnLoss,
    /// A receive waits for a slot published before it was filled.
    Waits,
    /// A value sent with no one left to receive it is dropped where it is sent.
    FreesClosing,
    /// The player's storage is not reserved, and grows on the audio thread.
    Grows,
    /// What an output tells is taken whatever open it is about.
    Untagged,
    /// What an output tells wakes nothing.
    Unwoken,
    /// The callback plays on while the session is suspended.
    Unsuspended,
    /// Teardown waits for an open that has not returned.
    Joins,
    /// A stream that cannot pause is kept, playing.
    PauseKept,
    /// The player's refusal stays on the audio thread.
    RefusalDropped,
    /// The callback writes silence.
    Silent,
    /// The callback swaps left and right.
    Swapped,
}

pub(crate) fn none() -> String {
    "the window found no sound output, so the game runs silent; fix: connect an output or choose one in the system's sound settings".into()
}

/// The consumer a sounding game's start installs (`Start::consumer`): the system's
/// default output on a live run, a recording at [`HELD`] on a held one.
pub fn consumer(audio: &Audio, run: Run, reader: Reader) -> Consumer {
    match run {
        Run::Live => Box::new(Heard::new(audio, reader, Box::new(System::new(Cpal)))),
        Run::Held => Box::new(Heard::held(audio, reader, Recorder::new(Some(HELD)))),
    }
}

/// The open the world plays through: its queue's ends, what its callback tells,
/// its rate once it opened, and the commands handed to it.
struct Queue {
    handed: ring::Sender<Handed>,
    back: ring::Receiver<Vec<u8>>,
    link: Arc<Link>,
    rate: Option<u32>,
    commands: u64,
    silenced: bool,
}

/// The world's side of a sounding game in a window.
pub struct Heard {
    sound: Sound,
    sounds: Vec<u8>,
    output: Box<dyn Output>,
    /// What a held run plays out as it goes; its player keeps the held clock.
    recording: Option<Recorder>,
    /// The open the world waits on or plays through, by its generation.
    generation: u64,
    queue: Option<Queue>,
    counts: Arc<Counts>,
    suspended: Arc<AtomicBool>,
    volume: Arc<OutputVolume>,
    /// The world's tick rate; turns until the next look for an output; whether the
    /// refusal of none was reported.
    hz: u32,
    retry: u64,
    reported: bool,
    #[doc(hidden)]
    pub seed: Option<Seed>,
}

impl Heard {
    /// The sounds `audio` makes, read as `reader`, played on `output` on the live
    /// clock.
    pub fn new(audio: &Audio, reader: Reader, output: Box<dyn Output>) -> Heard {
        Heard {
            sound: Sound::new(audio, reader),
            sounds: audio.encode(),
            output,
            recording: None,
            generation: 0,
            queue: None,
            counts: Arc::new(Counts::new()),
            suspended: Arc::default(),
            volume: Arc::default(),
            hz: 0,
            retry: 0,
            reported: false,
            seed: None,
        }
    }

    /// As [`Heard::new`], on `recording` and the held clock, which renders only the
    /// ticks that arrived.
    pub fn held(audio: &Audio, reader: Reader, recording: Recorder) -> Heard {
        let output = Box::new(recording.clone());
        let recording = Some(recording);
        Heard {
            recording,
            ..Heard::new(audio, reader, output)
        }
    }

    fn is(&self, seed: Seed) -> bool {
        cfg!(debug_assertions) && self.seed == Some(seed)
    }

    /// What both threads count.
    pub fn counts(&self) -> Arc<Counts> {
        self.counts.clone()
    }

    /// Asks the output to open, as the next generation, with a callback whose
    /// player is at its rate and whose storage is reserved.
    fn open(&mut self) {
        let seed = self.seed;
        let (handed, batches) = ring::ring(SLOTS, seed);
        let (spent, back) = ring::ring(SLOTS + 1, seed);
        let link = Arc::new(Link::default());
        let (sounds, hz, held) = (self.sounds.clone(), self.hz, self.recording.is_some());
        let (counts, suspended) = (self.counts.clone(), self.suspended.clone());
        let volume = self.volume.clone();
        let callback = link.clone();
        self.generation += 1;
        self.output.open(
            self.generation,
            Box::new(move |format: Format| {
                counts.opened(format);
                let mut player = Player::new(format.rate, hz, DELAY, held);
                player.input = sounds;
                if player.open() != 0 {
                    return Err(player.sentence());
                }
                if seed != Some(Seed::Grows) || !cfg!(debug_assertions) {
                    player.reserve(ROOM as usize, BLOCK);
                }
                let channels = usize::from(format.channels.max(1));
                let taken = 0;
                Ok(Callback {
                    player,
                    batches,
                    spent,
                    link: callback,
                    suspended,
                    volume,
                    counts,
                    channels,
                    taken,
                    seed,
                })
            }),
        );
        let (rate, commands, silenced) = (None, 0, false);
        self.queue = Some(Queue {
            handed,
            back,
            link,
            rate,
            commands,
            silenced,
        });
    }

    /// Plays a held run's recording out until the held clock outputs silence: every
    /// tick that arrived is handed out.
    fn play_out(&self) {
        let Some(recording) = &self.recording else {
            return;
        };
        let idle = self.counts.player(Count::Idle);
        while recording.call(HELD_BLOCK, &mut |_| {}) && self.counts.player(Count::Idle) == idle {}
    }

    /// Closes the output and the stream: the next open begins a history.
    fn close(&mut self) {
        self.output.close();
        self.sound.close();
        self.queue = None;
    }

    /// Takes what the output told about the open the world waits on or plays
    /// through, and drops what it told about any other: an open's refusal, as a
    /// note the first time.
    fn told(&mut self) -> Option<String> {
        let mut note = None;
        while let Some((generation, told)) = self.output.told() {
            if generation != self.generation && !self.is(Seed::Untagged) {
                continue;
            }
            match told {
                Told::Lost if self.queue.is_some() => {
                    assert!(!self.is(Seed::PanicOnLoss), "the output was lost");
                    self.close();
                    self.retry = 0;
                    self.counts.count(Event::Reopened);
                }
                Told::Lost => {}
                Told::Opened(Ok(format)) => {
                    if let Some(queue @ Queue { rate: None, .. }) = &mut self.queue {
                        queue.rate = Some(format.rate);
                        self.sound.open(format.rate);
                    }
                }
                Told::Opened(Err(why)) => {
                    self.counts.count(Event::Refused);
                    note = (!std::mem::replace(&mut self.reported, true)).then_some(why);
                    self.queue = None;
                    self.retry = RETRY;
                }
            }
        }
        note
    }

    /// Hands the encoder's batch to the queue; one that finds it full, or would
    /// pass the commands it lets the player hold, is dropped whole and the next
    /// begins a history.
    fn hand(&mut self, end: u64, paused: bool) {
        let gap = self.is(Seed::Gap);
        let Some(queue @ Queue { rate: Some(_), .. }) = &mut self.queue else {
            return;
        };
        while queue.back.recv().is_some() {}
        if self.sound.output.is_empty() {
            return;
        }
        let n = commands(&self.sound.output);
        let held = queue.commands.saturating_sub(queue.link.done.load(Relaxed));
        let bytes = std::mem::take(&mut self.sound.output);
        let sent = match held + n <= ROOM {
            true => queue.handed.send(Handed { bytes, end, paused }).is_ok(),
            false => false,
        };
        if sent {
            queue.commands += n;
            self.counts.handed(n);
            return self.play_out();
        }
        self.counts.count(Event::Full);
        if let (false, Some(rate)) = (gap, queue.rate) {
            self.sound.open(rate);
        }
    }

    /// The player's refusal, told once: the player is silent after it.
    fn silenced(&mut self) -> Option<String> {
        let queue = self.queue.as_mut()?;
        let why = queue.link.refused.get().filter(|_| !queue.silenced)?;
        queue.silenced = true;
        self.counts.count(Event::Silenced);
        Some(format!("the window's sound fell silent: {why}"))
    }
}

impl Consume for Heard {
    fn take(&mut self, sim: &Sim, unread: Unread<'_>) -> Option<String> {
        self.hz = sim.world().hz();
        let mut note = self.told();
        let suspended = self.suspended.load(Relaxed);
        if self.queue.is_none() && self.retry == 0 && !suspended {
            self.open();
        }
        self.retry = self.retry.saturating_sub(1);
        // Read now, though the output may not yet have opened, so its first batch
        // begins at the tick it opens at.
        if let Some(n) = self.told() {
            note.get_or_insert(n);
        }
        self.sound.take(sim, unread);
        let late = u64::from(self.is(Seed::Late));
        self.hand(sim.tick().0 + late, sim.is_paused());
        note.or_else(|| self.silenced())
    }

    fn volume(&mut self, bus: u64, level: u16) {
        if bus == BusId::MASTER.0 {
            if let Err(why) = self.volume.set(level, self.suspended.load(Relaxed)) {
                eprintln!("{why}");
            }
        }
    }

    fn suspend(&mut self, on: bool) {
        if on {
            self.counts.count(Event::Suspended);
        }
        self.suspended.store(on, Relaxed);
        if self.queue.is_some() {
            self.output.pause(on);
        }
    }

    fn wake_by(&mut self, wake: Wake) {
        if !self.is(Seed::Unwoken) {
            self.output.wake_by(wake);
        }
    }

    /// A held run's samples, played out: `sound <digest> <frames> frames at <rate> Hz`.
    fn finish(&mut self) -> Option<String> {
        self.recording.as_ref()?;
        let rate = self.queue.as_ref()?.rate?;
        self.play_out();
        let read = |c| self.counts.player(c);
        let (digest, frames) = (read(Count::Digest), read(Count::Frames));
        Some(format!("sound {digest:016x} {frames} frames at {rate} Hz"))
    }
}
