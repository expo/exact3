//! The mixer on an audio thread (LLP 1183 D10: audio is its own domain): a
//! [`Player`] takes the batches a game's world makes, renders them through
//! [`Mixer::render`] a tick at a time, and hands out blocks of frames on the audio
//! thread's clock. At full volume the held clock outputs, bit for bit, what the
//! mixer renders offline for the same batches.
//!
//! **The clock.** Ticks before `arrived` have arrived. The live clock renders the tick
//! `next` when a block needs frames, `delay` ticks behind the newest it holds; it
//! never waits for a tick. A tick that has not arrived is rendered anyway (starved):
//! what plays continues, what has not started stays silent, and its commands, when
//! they come, are late. The lead is `arrived − next`; its error is `delay − lead`.
//! - Within one tick of the delay, a tick is its length.
//! - Up to [`RESYNC`] ticks off, each tick stretches or shrinks by [`stretch`]
//!   frames (a millisecond): a stretch holds what plays before the tick starts.
//! - Past that it resynchronizes: behind by more, it holds a whole tick; ahead by
//!   more, it renders the ticks down to the delay unheard, at most [`SKIP`] a
//!   quantum, fading over a millisecond on each side. Neither plays a backlog fast.
//!
//! A tick is rendered a millisecond before the last one is handed out, so what a
//! skip cuts has a tail to fade.
//!
//! Before its first tick the live clock outputs silence until `delay` ticks arrived.
//! The held clock (a test's or an agent's) renders only the ticks that arrived, and
//! outputs silence, rendering nothing, when none has.
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
pub mod handoff;
#[cfg(not(target_arch = "wasm32"))]
pub mod output;
#[cfg(all(not(target_arch = "wasm32"), feature = "music"))]
pub use handoff::MusicBridge;
#[cfg(not(target_arch = "wasm32"))]
pub use handoff::{BatchPacket, BatchQueue, HandoffError, MAX_BATCH_BYTES, MAX_HANDOFF_BATCHES};
#[cfg(not(target_arch = "wasm32"))]
pub use output::{
    AudioBatchSender, AudioRenderNode, AudioStreamState, MAX_REALTIME_CHUNK, MAX_REALTIME_COMMANDS,
};

use exact_game_audio::SoundKey;
use exact_game_audio::{batch_refused, decode_into, Audio, AudioKind, Batch, Fault, Ledger};
use exact_game_audio::{Mixer, Receipt, Refused, Rendered};
use exact_game_core::data::Hasher;
use exact_game_core::Tick;

fn validate_volume(level: u16) -> Result<(), &'static str> {
    (level <= 1000)
        .then_some(())
        .ok_or("invalid master volume; fix: choose 0 through 1000")
}

/// Ticks of error past which the live clock resynchronizes instead of stretching.
pub const RESYNC: i64 = 4;
/// Ticks a quantum renders unheard at most, catching up: the rest wait for the next.
pub const SKIP: u64 = 8;

/// Frames a tick may stretch or shrink by: a millisecond at the rate.
pub fn stretch(rate: u32) -> u64 {
    (rate as u64 / 1000).max(1)
}

/// What a player counts, by index ([`Player::counter`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Count {
    /// Frames output, rendered or held.
    Frames,
    Ticks,
    /// Ticks rendered before they arrived.
    Starved,
    /// Batches that completed a tick already rendered.
    LateBatches,
    /// Commands the mixer applied after their instant.
    LateCommands,
    /// Frames held: stretches and resynchronizations.
    Held,
    /// Frames ticks were shrunk by.
    Shrunk,
    Resyncs,
    /// Ticks rendered unheard, to resynchronize.
    Skipped,
    /// One-shots started; and starts the mixer dropped, every one of its slots playing.
    Starts,
    Dropped,
    /// Commands the mixer dropped as repeated: a sequence taken, or a key playing.
    Repeated,
    /// Frames output as silence with nothing rendered: paused, waiting, refused.
    Idle,
    /// Refusals: of a batch, the sounds or a render.
    Refusals,
    Digest,
    Next,
    Arrived,
    /// One-shots of this history its ledger counts and does not hold.
    Beyond,
}

/// The mixer, its clock, and the frames rendered and not yet handed out.
#[derive(Default)]
pub struct Player {
    rate: u32,
    hz: u32,
    delay: u64,
    pub held: bool,
    mixer: Option<Mixer>,
    /// The bytes the host writes before a call.
    pub input: Vec<u8>,
    batch: Batch,
    out: Rendered,
    /// Interleaved frames rendered; those before `head` are handed out.
    fifo: Vec<f32>,
    head: usize,
    /// The last block, left then right.
    pub output: Vec<f32>,
    arrived: u64,
    next: u64,
    /// What pauses the output: bit one, the world; bit two, the page is hidden.
    pub paused: u32,
    /// The output's level, ramping to one or zero over a millisecond.
    level: f32,
    /// Listener volume after the mix digest, independent of the pause fade.
    slope: f32,
    target: f32,
    remaining: u32,
    fade_in: u64,
    digest: Hasher,
    counts: [u64; 14],
    /// The lead at each tick rendered, from −8 up to 7.
    pub leads: [u64; 16],
    /// The first refusal, and its code and arguments as a host reads them, in
    /// storage reserved when the player is made. After it the player is silent.
    pub refused: Option<Refused>,
    pub receipt: Receipt,
    history: Option<u64>,
    /// Ticks still to skip, and how many this quantum may yet render unheard.
    skip: (u64, u64),
    /// The one-shots this history started or dropped, by key.
    pub ledger: Ledger,
    seed: Option<Fault>,
}

impl Player {
    /// A player at a sample rate and a tick rate, `delay` ticks behind the newest it
    /// holds, on the held clock or the live one. It plays nothing until opened.
    pub fn new(rate: u32, hz: u32, delay: u32, held: bool) -> Player {
        let (delay, level) = (delay as u64, 1.0);
        Player {
            rate,
            hz,
            delay,
            held,
            level,
            target: 1.0,
            ledger: Ledger::new(),
            ..Player::default()
        }
    }

    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn seeded(rate: u32, hz: u32, delay: u32, held: bool, seed: Fault) -> Player {
        let seed = Some(seed);
        let ledger = match seed {
            Some(Fault::LedgerAliasesSource) => Ledger::seeded(Fault::LedgerAliasesSource),
            _ => Ledger::new(),
        };
        Player {
            seed,
            ledger,
            ..Player::new(rate, hz, delay, held)
        }
    }

    fn fault(&self, seed: Fault) -> bool {
        cfg!(debug_assertions) && self.seed == Some(seed)
    }

    pub fn counter(&self, count: Count) -> u64 {
        self.all()[count as usize]
    }

    /// Every count, in the order of [`Count`], then the lead's histogram.
    pub fn all(&self) -> [u64; 34] {
        let mut all = [0; 34];
        all[..14].copy_from_slice(&self.counts[..14]);
        let (digest, beyond) = (self.digest.finish(), self.ledger.beyond());
        all[14..18].copy_from_slice(&[digest, self.next, self.arrived, beyond]);
        all[18..].copy_from_slice(&self.leads);
        all
    }

    fn add(&mut self, count: Count, n: u64) {
        let c = &mut self.counts[count as usize];
        *c = c.wrapping_add(n);
    }

    /// Takes the first refusal; the player is silent after it. Nothing is allocated.
    fn refuse(&mut self, why: Refused) -> u32 {
        self.add(Count::Refusals, 1);
        if self.fault(Fault::RefusalAllocates) {
            std::hint::black_box(why.data());
        }
        if self.refused.is_none() {
            (self.refused, _) = (Some(why), self.receipt.write(&why));
        }
        1
    }

    /// The first refusal's sentence, made when asked, off the audio thread.
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub fn sentence(&self) -> String {
        self.refused.map_or_else(String::new, |r| r.to_string())
    }

    /// Makes the mixer for the sounds in `input`.
    pub fn open(&mut self) -> u32 {
        match Audio::decode(&self.input) {
            Ok(audio) => {
                let mixer = match self.seed {
                    #[cfg(debug_assertions)]
                    Some(seed) => Mixer::seeded(self.rate, &audio, seed),
                    _ => Mixer::new(self.rate, &audio),
                };
                (self.mixer = Some(mixer), 0).1
            }
            Err(why) => self.refuse(why),
        }
    }

    /// Makes the mixer for the sounds in `input`, which set no filter and no distance
    /// model, linking the code of neither ([`Mixer::plain`]).
    pub fn open_plain(&mut self) -> u32 {
        match Audio::decode_plain(&self.input) {
            Ok(audio) => (self.mixer = Some(Mixer::plain(self.rate, &audio)), 0).1,
            Err(why) => self.refuse(why),
        }
    }

    /// Reserves, once opened, what bursts of up to `commands` commands held and
    /// blocks of up to `block` frames need, so that an audio thread that must not
    /// allocate plays within it: the decoder's, the mixer's and the clock's storage.
    /// A render reaches at most [`SKIP`] ticks, and a tick held whole doubles one.
    pub fn reserve(&mut self, commands: usize, block: usize) {
        let tick = u64::from(self.rate).div_ceil(u64::from(self.hz.max(1))) as usize;
        let ticks = SKIP as usize + 2;
        let frames = ticks * tick;
        self.batch.commands.reserve(commands);
        if let Some(mixer) = &mut self.mixer {
            mixer.make_room(commands, ticks, frames, &mut self.out);
        }
        self.fifo.reserve(frames * 2);
        self.output.reserve(block * 2);
    }

    /// Commands the mixer holds and has not yet played.
    pub fn queued(&self) -> usize {
        self.mixer.as_ref().map_or(0, Mixer::queued)
    }

    /// Takes the batch in `input`, which completes the ticks before `arrived`.
    pub fn push(&mut self, arrived: u64) -> u32 {
        let Some(mixer) = self.mixer.as_mut().filter(|_| self.refused.is_none()) else {
            return 1;
        };
        if let Err(e) = decode_into(&self.input, &mut self.batch) {
            return self.refuse(batch_refused(&e));
        }
        if cfg!(exact_sound_seed = "drop-batch") && self.batch.first > 0 && arrived == 300 {
            return 0;
        }
        if let Err(why) = mixer.push(&self.batch) {
            return self.refuse(why);
        }
        // A new history's ticks start where it begins: a page opened late, or a load.
        let (first, history) = (self.batch.commands.first(), self.batch.history);
        let head = first.filter(|c| c.kind == AudioKind::History && self.batch.first == 0);
        let again = self.history == Some(history) && !self.fault(Fault::FirstBatchRestarts);
        if let Some(begins) = head.filter(|_| !again) {
            (self.next, self.arrived, self.skip) = (begins.at.0, arrived, (0, 0));
            self.history = Some(history);
            if !self.fault(Fault::LedgerKeepsHistory) {
                self.ledger.clear();
            }
        }
        // A batch is late when it completes a tick already rendered.
        self.add(Count::LateBatches, (self.arrived < self.next) as u64);
        self.arrived = self.arrived.max(arrived);
        0
    }

    /// Sets this output's volume in thousandths, from mute (0) to unity (1000).
    /// A change during playback takes five milliseconds, even between ticks.
    pub fn set_master_volume(&mut self, level: u16) -> Result<(), &'static str> {
        validate_volume(level)?;
        self.set_volume(level, self.paused != 0);
        Ok(())
    }

    fn set_volume(&mut self, level: u16, stopped: bool) {
        let target = f32::from(level) / 1000.0;
        if stopped || self.level == 0.0 || self.counts[Count::Frames as usize] == 0 {
            self.remaining = 0;
        } else if self.target != target {
            let current = self.target + self.slope * self.remaining as f32;
            self.remaining = (self.rate / 200).max(1);
            self.slope = (current - target) / self.remaining as f32;
        }
        self.target = target;
    }

    fn gain(&mut self) -> f32 {
        self.remaining = self.remaining.saturating_sub(1);
        self.target + self.slope * self.remaining as f32
    }

    /// Hands out the next `frames` frames into `output`, left then right. Paused or
    /// refused, the output falls to silence over a millisecond, and rises again.
    pub fn render(&mut self, frames: usize) {
        self.mix(frames);
        if self.target != 1.0 || self.remaining != 0 {
            for f in 0..frames {
                let gain = self.gain();
                self.output[f] *= gain;
                self.output[frames + f] *= gain;
            }
        }
    }

    fn mix(&mut self, frames: usize) {
        self.output.resize(frames * 2, 0.0);
        self.skip.1 = SKIP;
        let s = stretch(self.rate) as usize;
        for f in 0..frames {
            let quiet = self.paused != 0 || self.refused.is_some();
            let step = if quiet { -1.0 } else { 1.0 } / s as f32;
            self.level = (self.level + step).clamp(0.0, 1.0);
            if !quiet && self.fifo.len() - self.head <= 2 * s {
                self.produce();
            }
            let ready = self.head < self.fifo.len();
            if !ready || self.level == 0.0 {
                // Nothing to hand out: paused, refused, or the held clock waits for a tick.
                (self.output[f], self.output[frames + f]) = (0.0, 0.0);
                self.add(Count::Idle, 1);
                continue;
            }
            let (l, r) = (self.fifo[self.head], self.fifo[self.head + 1]);
            let (l, r) = (l * self.level, r * self.level);
            (self.output[f], self.output[frames + f], self.head) = (l, r, self.head + 2);
            self.digest.u64(l.to_bits() as u64);
            self.digest.u64(r.to_bits() as u64);
            self.add(Count::Frames, 1);
        }
    }

    /// Renders `frames` stereo frames into interleaved `[L0, R0, L1, R1, ...]` order.
    pub fn render_interleaved(&mut self, frames: usize, out_interleaved: &mut Vec<f32>) {
        self.render(frames);
        self.interleave(frames, out_interleaved);
    }

    fn interleave(&self, frames: usize, out_interleaved: &mut Vec<f32>) {
        out_interleaved.clear();
        out_interleaved.reserve(frames * 2);
        for f in 0..frames {
            out_interleaved.push(self.output[f]);
            out_interleaved.push(self.output[frames + f]);
        }
    }

    /// Renders what the clock says comes next into the fifo; false when the held
    /// clock has no tick to render, or nothing can play.
    fn produce(&mut self) -> bool {
        self.fifo.drain(..self.head);
        self.head = 0;
        if self.mixer.is_none() || self.counts[Count::Refusals as usize] > 0 {
            return false;
        }
        let gap = |arrived: u64, next: u64| {
            (arrived as i128 - next as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64
        };
        let lead = gap(self.arrived, self.next);
        if self.held || cfg!(exact_sound_seed = "wait") {
            return lead > 0 && self.tick(self.next + 1, true);
        }
        if self.counts[Count::Ticks as usize] == 0 && lead < self.delay as i64 {
            // Opening: the delay fills before the first tick plays.
            return false;
        }
        let error = self.delay as i64 - lead;
        let (rate, hz, s) = (
            self.rate as u128,
            self.hz as u128,
            stretch(self.rate) as i64,
        );
        if error > RESYNC {
            // A whole tick's length, held: the tick itself waits for a later block.
            let t = self.next as u128;
            self.add(Count::Resyncs, 1);
            let length = (t + 1) * rate / hz - t * rate / hz;
            return self.hold(length as i64) && self.tick(self.next, true);
        }
        if cfg!(exact_sound_seed = "fast") && (lead <= 0 || lead > self.delay as i64) {
            // The seeded clock waits, then plays its backlog in the time of one tick.
            let (k, from) = (
                (lead - self.delay as i64 + 1).max(1) as usize,
                self.fifo.len(),
            );
            let kept = lead > 0 && self.tick(self.arrived - self.delay + 1, true);
            let fast: Vec<f32> = self.fifo[from..]
                .chunks(2 * k)
                .flat_map(|f| [f[0], f[1]])
                .collect();
            self.fifo.truncate(from);
            self.fifo.extend(fast);
            return kept;
        }
        if error < -RESYNC && self.skip.0 == 0 {
            // What is left of the tick handed out falls to silence.
            (self.skip.0, _) = (
                self.arrived - self.delay - self.next,
                self.add(Count::Resyncs, 1),
            );
            if !self.fault(Fault::SkipCuts) {
                self.fade();
            }
        }
        if self.skip.0 > 0 {
            let whole = self.fault(Fault::SkipWhole);
            let n = if whole {
                self.skip.0
            } else {
                self.skip.0.min(self.skip.1)
            };
            if n == 0 || !self.tick(self.next + n, false) {
                return false;
            }
            self.skip = (self.skip.0 - n, self.skip.1.saturating_sub(n));
            self.add(Count::Skipped, n);
            if self.skip.0 > 0 {
                return false;
            }
            self.fade_in = s as u64;
        }
        // The error again: a skip moved the clock.
        let error = self.delay as i64 - gap(self.arrived, self.next);
        let adjust = match error {
            2.. => s,
            ..=-2 => -s,
            _ => 0,
        };
        if adjust != 0 && !self.hold(adjust) {
            return false;
        }
        self.add(Count::Starved, (self.arrived <= self.next) as u64);
        let lead = gap(self.arrived, self.next).clamp(-8, 7);
        self.leads[(lead + 8) as usize] += 1;
        self.tick(self.next + 1, true)
    }

    /// Moves the start of the next tick by `frames`; a positive move is held.
    fn hold(&mut self, frames: i64) -> bool {
        let shifted = self
            .mixer
            .as_mut()
            .expect("a player plays once opened")
            .shift(frames);
        let count = if frames > 0 {
            Count::Held
        } else {
            Count::Shrunk
        };
        match shifted {
            Ok(()) => (self.add(count, frames.unsigned_abs()), true).1,
            Err(why) => self.refuse(why) == 0,
        }
    }

    /// Renders the ticks up to `to`; heard, into the fifo, or not.
    fn tick(&mut self, to: u64, heard: bool) -> bool {
        let mixer = self.mixer.as_mut().expect("a player plays once opened");
        if let Err(why) = mixer.render(Tick(self.next)..Tick(to), self.hz, &mut self.out) {
            return self.refuse(why) == 0;
        }
        self.add(Count::Ticks, to - self.next);
        self.next = to;
        let (out, ledger) = (&self.out, &mut self.ledger);
        let started = out.sounds.iter().filter_map(|s| match s.key {
            SoundKey::OneShot(key) if s.from == s.onset && s.onset >= out.first => Some(key),
            _ => None,
        });
        let dropped = out.dropped.iter().filter_map(|k| match k {
            SoundKey::OneShot(key) => Some(*key),
            _ => None,
        });
        let mut starts = 0;
        for (key, start) in started.map(|k| (k, 1)).chain(dropped.map(|k| (k, 0))) {
            starts += start;
            ledger.push(key);
        }
        let (late, repeated, drops) = (out.late.len(), out.repeated, out.dropped.len());
        let samples = if heard { out.samples.len() } else { 0 };
        self.add(Count::Starts, starts);
        self.add(Count::Dropped, drops as u64);
        self.add(Count::LateCommands, late as u64);
        self.add(Count::Repeated, repeated as u64);
        let from = self.fifo.len();
        self.fifo.extend_from_slice(&self.out.samples[..samples]);
        let fade = (std::mem::take(&mut self.fade_in) as usize * 2).min(self.fifo.len() - from);
        ramp(&mut self.fifo[from..from + fade], true);
        true
    }

    /// Fades out the frames rendered and not handed out, over a millisecond.
    fn fade(&mut self) {
        let n = (stretch(self.rate) as usize * 2).min(self.fifo.len() - self.head);
        let end = self.fifo.len();
        ramp(&mut self.fifo[end - n..], false);
    }
}

/// Scales interleaved frames by a ramp across them: rising from zero, or falling to it.
fn ramp(frames: &mut [f32], rising: bool) {
    let n = (frames.len() / 2).max(1) as f32;
    for (i, x) in frames.iter_mut().enumerate() {
        let k = (i / 2) as f32 / n;
        *x *= if rising { k } else { 1.0 - k };
    }
}
