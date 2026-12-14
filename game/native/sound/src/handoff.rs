//! The handoff: the world's thread hands batches to the output's callback through
//! a ring whose ends wait on nothing (`ring`). The callback swaps each batch's
//! bytes into the player and hands the bytes it replaced back through a second
//! ring, so it frees nothing; its player's storage is reserved before it starts,
//! for the commands the queue lets it hold and the blocks an output asks for, so
//! it allocates nothing. The rings outlive whichever end goes first: a callback
//! still running after its output closed hands back into a ring that is still there.
use crate::ring::{Receiver, Sender};
use crate::{Format, Seed};
use exact_game_audio::Refused;
use exact_game_audio_player::{output::OutputVolume, Count, Player};
use exact_game_core::data::Reader;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

/// A batch on its way to the callback: its bytes, the tick before which it
/// completes the ticks, and whether the world was paused.
pub(crate) struct Handed {
    pub bytes: Vec<u8>,
    pub end: u64,
    pub paused: bool,
}

/// The commands a batch's bytes hold, read from its head; none if it has no head.
pub(crate) fn commands(bytes: &[u8]) -> u64 {
    let mut r = Reader::new(bytes);
    let head = r.u32().and(r.u64()).and(r.u32()).and(r.u32()).and(r.u64());
    head.and(r.count()).map_or(0, |n| n as u64)
}

/// What one open's callback tells the world's thread: the player's refusal, set
/// once, and the commands it took that the player no longer holds.
#[derive(Default)]
pub(crate) struct Link {
    pub refused: OnceLock<Refused>,
    pub done: AtomicU64,
}

/// What the output's thread runs: the player, fed through the queue.
pub struct Callback {
    pub(crate) player: Player,
    pub(crate) batches: Receiver<Handed>,
    pub(crate) spent: Sender<Vec<u8>>,
    pub(crate) link: Arc<Link>,
    /// The session's suspension, which silences the output and stops the player.
    pub(crate) suspended: Arc<AtomicBool>,
    pub(crate) volume: Arc<OutputVolume>,
    pub(crate) counts: Arc<Counts>,
    pub(crate) channels: usize,
    /// Commands taken from the queue.
    pub(crate) taken: u64,
    pub(crate) seed: Option<Seed>,
}

impl Callback {
    fn is(&self, seed: Seed) -> bool {
        cfg!(debug_assertions) && self.seed == Some(seed)
    }

    /// Fills `out` with frames of the output's channels, interleaved: the player's
    /// left and right, their mean on one channel, silence on any past two. While
    /// the session is suspended it writes silence and the player does not move.
    pub fn fill(&mut self, out: &mut [f32]) {
        let frames = out.len() / self.channels;
        if self.suspended.load(Relaxed) && !self.is(Seed::Unsuspended) {
            out.fill(0.0);
            return self.counts.publish(&self.player, frames as u64);
        }
        while let Some(Handed { bytes, end, paused }) = self.batches.recv() {
            self.taken += commands(&bytes);
            self.player.paused = u32::from(paused);
            let spent = std::mem::replace(&mut self.player.input, bytes);
            self.player.push(end);
            // The ring back has a place for every batch the queue holds, so
            // nothing comes back to be freed here.
            let _ = self.spent.send(spent);
        }
        if self.is(Seed::Allocates) {
            std::hint::black_box(vec![0f32; frames]);
        }
        // The seeded callback plays what is past the delay within this block.
        let lead =
            self.player.counter(Count::Arrived) as i64 - self.player.counter(Count::Next) as i64;
        let k = match self.is(Seed::Backlog) {
            true => (lead - crate::DELAY as i64).max(0) as usize + 1,
            false => 1,
        };
        self.volume.apply(&mut self.player);
        self.player.render(frames * k);
        let (left, right) = self.player.output.split_at(frames * k);
        let (silent, swapped) = (self.is(Seed::Silent), self.is(Seed::Swapped));
        for (f, frame) in out.chunks_exact_mut(self.channels).enumerate() {
            let (mut l, mut r) = (left[f * k], right[f * k]);
            if swapped {
                (l, r) = (r, l);
            }
            match frame {
                _ if silent => frame.fill(0.0),
                [mono] => *mono = (l + r) * 0.5,
                [a, b, rest @ ..] => {
                    (*a, *b) = (l, r);
                    rest.fill(0.0);
                }
                [] => {}
            }
        }
        let refused = self
            .player
            .refused
            .filter(|_| !self.is(Seed::RefusalDropped));
        if let (Some(why), None) = (refused, self.link.refused.get()) {
            // Set once, here only: setting it does not wait.
            let _ = self.link.refused.set(why);
        }
        let held = self.player.queued() as u64;
        self.link
            .done
            .store(self.taken.saturating_sub(held), Relaxed);
        self.counts.publish(&self.player, frames as u64);
    }

    pub fn player(&self) -> &Player {
        &self.player
    }
}

/// What the world's thread counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Batches handed to the queue.
    Handed,
    /// Batches dropped whole, the queue full.
    Full,
    /// Outputs opened again, lost or changed.
    Reopened,
    /// Opens refused: no output, or one that would not start.
    Refused,
    Suspended,
    /// Players that refused what they were handed and fell silent, told once.
    Silenced,
}

const PLAYER: usize = 34;
/// After the player's counts: callbacks, frames asked, the most asked at once, the
/// latency the output last predicted in nanoseconds, its rate and its channels.
const CALLBACKS: usize = PLAYER;
const EVENTS: usize = PLAYER + 6;
/// After the events: the most commands a batch handed held.
const LARGEST: usize = EVENTS + 6;

/// What both threads count, read by either: the player's counts as the callback
/// last published them, the output's, and the world's thread's events.
pub struct Counts([AtomicU64; LARGEST + 1]);

impl Counts {
    pub(crate) fn new() -> Counts {
        Counts(std::array::from_fn(|_| AtomicU64::new(0)))
    }

    fn set(&self, at: usize, value: u64) {
        self.0[at].store(value, Relaxed);
    }

    fn get(&self, at: usize) -> u64 {
        self.0[at].load(Relaxed)
    }

    fn publish(&self, player: &Player, frames: u64) {
        for (at, value) in player.all().into_iter().enumerate() {
            self.set(at, value);
        }
        self.0[CALLBACKS].fetch_add(1, Relaxed);
        self.0[CALLBACKS + 1].fetch_add(frames, Relaxed);
        self.0[CALLBACKS + 2].fetch_max(frames, Relaxed);
    }

    /// The player's count as last published.
    pub fn player(&self, count: Count) -> u64 {
        self.get(count as usize)
    }

    /// Callbacks, the frames asked of them, and the most asked at once.
    pub fn callbacks(&self) -> [u64; 3] {
        [0, 1, 2].map(|i| self.get(CALLBACKS + i))
    }

    /// The time from a callback to its frames' playback, as the output last
    /// predicted it, in nanoseconds.
    pub fn latency(&self) -> u64 {
        self.get(CALLBACKS + 3)
    }

    pub(crate) fn predicted(&self, nanos: u64) {
        self.set(CALLBACKS + 3, nanos);
    }

    /// The rate and channels of the output last opened.
    pub fn format(&self) -> [u64; 2] {
        [self.get(CALLBACKS + 4), self.get(CALLBACKS + 5)]
    }

    pub(crate) fn opened(&self, format: Format) {
        self.set(CALLBACKS + 4, format.rate.into());
        self.set(CALLBACKS + 5, format.channels.into());
    }

    pub fn event(&self, event: Event) -> u64 {
        self.get(EVENTS + event as usize)
    }

    pub(crate) fn count(&self, event: Event) {
        self.0[EVENTS + event as usize].fetch_add(1, Relaxed);
    }

    /// The most commands a batch handed held.
    pub fn largest(&self) -> u64 {
        self.get(LARGEST)
    }

    pub(crate) fn handed(&self, commands: u64) {
        self.count(Event::Handed);
        self.0[LARGEST].fetch_max(commands, Relaxed);
    }
}
