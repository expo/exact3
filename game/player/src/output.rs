//! Real-time-safe mobile OS audio output node (`LLP 1227 D1`, `P9`, `P11`, `P12`).
//!
//! Bridges frame-thread `exact-game-sound::Sound` batches onto OS real-time audio
//! threads (CoreAudio `AVAudioSourceNode` / Android `AAudio`) with:
//! - Pre-allocated fixed-slot circular ring (zero heap allocations or frees on the
//!   real-time audio thread and during steady-state pushes).
//! - Non-blocking `try_lock()` on the real-time thread (never blocks or priority-inverts).
//! - Chunked `<= MAX_REALTIME_CHUNK` rendering matching `Player::reserve`.
//! - Atomic pause bitmask (`PAUSE_WORLD`, `PAUSE_HIDDEN`, `PAUSE_INTERRUPTED`) driving
//!   `Player`'s 1 ms anti-click fade.
//! - Off-thread `configure(sample_rate_hz)` rebuilding `Player` cleanly on hardware
//!   sample-rate switches and publishing the active rate to frame-thread `Sound`.

use crate::handoff::{HandoffError, MAX_BATCH_BYTES, MAX_HANDOFF_BATCHES};
use crate::{Count, Player};
use exact_game_audio::Audio;
use exact_game_host::{AudioPull, Refusal, MAX_AUDIO_SAMPLE_RATE, MIN_AUDIO_SAMPLE_RATE};
use std::sync::atomic::{AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Maximum frames rendered per inner [`Player::render`] call so pre-reserved
/// `Player::output` buffers never reallocate on a real-time audio thread.
pub const MAX_REALTIME_CHUNK: usize = 512;
/// Maximum queued commands held by [`Player`] before a real-time callback defers
/// draining further batches to subsequent callbacks (`Player::reserve` room).
pub const MAX_REALTIME_COMMANDS: usize = 1024;
/// Pre-allocated byte capacity per ring slot (covers typical tick batches without realloc).
const PREALLOCATED_SLOT_BYTES: usize = 4096;

/// Reads the command count from an encoded `exact_game_audio::Batch` header
/// without allocating; returns `0` if truncated so `Player::push` handles refusal.
fn batch_command_count(bytes: &[u8]) -> usize {
    let mut r = exact_game_core::data::Reader::new(bytes);
    let head = r.u32().and(r.u64()).and(r.u32()).and(r.u32()).and(r.u64());
    head.and(r.count()).unwrap_or(0)
}

/// Active output stream configuration published atomically from `configure` to
/// frame-thread [`AudioBatchSender`]: monotonic generation (0 before open) + rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioStreamState {
    pub generation: u32,
    pub sample_rate_hz: u32,
}

#[inline]
fn pack_stream_state(generation: u32, sample_rate_hz: u32) -> u64 {
    (u64::from(generation) << 32) | u64::from(sample_rate_hz)
}

#[inline]
fn unpack_stream_state(bits: u64) -> AudioStreamState {
    AudioStreamState {
        generation: (bits >> 32) as u32,
        sample_rate_hz: bits as u32,
    }
}

struct RingSlot {
    arrived: u64,
    len: usize,
    commands: usize,
    buf: Vec<u8>,
}

struct PreallocatedRing {
    slots: Vec<RingSlot>,
    head: usize,
    len: usize,
    dropped: u64,
}

impl PreallocatedRing {
    fn new(capacity: usize) -> Self {
        let cap = capacity.clamp(1, MAX_HANDOFF_BATCHES);
        let mut slots = Vec::with_capacity(cap);
        for _ in 0..cap {
            slots.push(RingSlot {
                arrived: 0,
                len: 0,
                commands: 0,
                buf: Vec::with_capacity(PREALLOCATED_SLOT_BYTES),
            });
        }
        Self {
            slots,
            head: 0,
            len: 0,
            dropped: 0,
        }
    }

    fn clear(&mut self) {
        for slot in &mut self.slots {
            slot.len = 0;
            slot.arrived = 0;
            slot.commands = 0;
        }
        self.head = 0;
        self.len = 0;
    }

    fn push(&mut self, arrived: u64, bytes: &[u8]) -> Result<(), HandoffError> {
        if bytes.is_empty() {
            return Err(HandoffError::Empty);
        }
        if bytes.len() > MAX_BATCH_BYTES {
            return Err(HandoffError::Oversized {
                bytes: bytes.len(),
                max: MAX_BATCH_BYTES,
            });
        }
        let commands = batch_command_count(bytes);
        if commands > MAX_REALTIME_COMMANDS {
            self.dropped = self.dropped.saturating_add(1);
            return Err(HandoffError::Full);
        }
        let cap = self.slots.len();
        if self.len >= cap {
            self.dropped = self.dropped.saturating_add(1);
            return Err(HandoffError::Full);
        }
        let tail = (self.head + self.len) % cap;
        let slot = &mut self.slots[tail];
        slot.arrived = arrived;
        slot.commands = commands;
        slot.buf.clear();
        slot.buf.extend_from_slice(bytes);
        slot.len = bytes.len();
        self.len += 1;
        Ok(())
    }

    /// Pops queued slots into `player` without allocating or freeing any buffer:
    /// stops before `player`'s unapplied command count would exceed
    /// `MAX_REALTIME_COMMANDS`, leaving remaining batches for later callbacks.
    fn drain_into_no_alloc(&mut self, player: &mut Player) -> usize {
        let cap = self.slots.len();
        let mut applied = 0usize;
        while self.len > 0 {
            let slot = &mut self.slots[self.head];
            let commands = slot.commands;
            if commands > MAX_REALTIME_COMMANDS {
                slot.len = 0;
                slot.commands = 0;
                self.head = (self.head + 1) % cap;
                self.len -= 1;
                self.dropped = self.dropped.saturating_add(1);
                continue;
            }
            if player.queued().saturating_add(commands) > MAX_REALTIME_COMMANDS {
                break;
            }
            let arrived = slot.arrived;
            let len = slot.len;
            if len <= player.input.capacity() {
                player.input.clear();
                player.input.extend_from_slice(&slot.buf[..len]);
                if player.push(arrived) == 0 {
                    applied += 1;
                }
            }
            slot.len = 0;
            slot.commands = 0;
            self.head = (self.head + 1) % cap;
            self.len -= 1;
        }
        applied
    }
}

/// Frame-thread handle for pushing encoded `exact_game_audio::Batch` packets
/// into an [`AudioRenderNode`] and observing the hardware sample rate + stream epoch.
#[derive(Clone)]
pub struct AudioBatchSender {
    ring: Arc<Mutex<PreallocatedRing>>,
    stream_state: Arc<AtomicU64>,
}

impl AudioBatchSender {
    /// Non-blocking enqueue from the frame thread into the pre-allocated ring.
    pub fn try_push(&self, arrived: u64, bytes: &[u8]) -> Result<(), HandoffError> {
        let mut ring = self.ring.lock().unwrap_or_else(|e| e.into_inner());
        ring.push(arrived, bytes)
    }

    /// Non-blocking enqueue bound to the caller's observed stream generation.
    /// Rejects stale-generation batches (if `configure` raced on another thread)
    /// without inserting them into the newly cleared ring, returning `Err(HandoffError::Full)`
    /// so the caller reopens `Sound` on the next turn.
    pub fn try_push_for_generation(
        &self,
        expected_generation: u32,
        arrived: u64,
        bytes: &[u8],
    ) -> Result<(), HandoffError> {
        let mut ring = self.ring.lock().unwrap_or_else(|e| e.into_inner());
        if self.generation() != expected_generation {
            return Err(HandoffError::Full);
        }
        ring.push(arrived, bytes)
    }

    /// Currently active stream generation and hardware sample rate (`0` until opened).
    /// Frame-thread `Sound` syncs `sound.open(rate)` whenever `generation` changes,
    /// including same-rate OS route reconnects.
    pub fn stream_state(&self) -> AudioStreamState {
        unpack_stream_state(self.stream_state.load(Ordering::Acquire))
    }

    /// Currently active OS hardware sample rate in Hz (`0` until audio opens).
    pub fn active_sample_rate(&self) -> u32 {
        self.stream_state().sample_rate_hz
    }

    /// Monotonic configuration generation (`0` until audio opens; increments on every
    /// `configure` call, including same-rate reconnects).
    pub fn generation(&self) -> u32 {
        self.stream_state().generation
    }

    /// Number of waiting batches currently queued.
    pub fn len(&self) -> usize {
        self.ring.lock().unwrap_or_else(|e| e.into_inner()).len
    }

    /// True when no batches are waiting in the ring.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Total batches dropped because the ring reached capacity.
    pub fn dropped(&self) -> u64 {
        self.ring.lock().unwrap_or_else(|e| e.into_inner()).dropped
    }
}

enum RenderOutcome {
    Rendered,
    Silence,
    RateMismatch(u32),
}

struct MixerSlot {
    player: Option<Player>,
    rate: u32,
    generation: u32,
}

/// One session's latest level. A stopped device may never call back during
/// suspension, so the level and whether it starts immediately travel together.
pub struct OutputVolume(AtomicU16);

const STOPPED: u16 = 1 << 15;

impl Default for OutputVolume {
    fn default() -> Self {
        Self(AtomicU16::new(1000))
    }
}

impl OutputVolume {
    /// Publish a level in thousandths, even between device openings.
    pub fn set(&self, level: u16, stopped: bool) -> Result<(), &'static str> {
        crate::validate_volume(level)?;
        self.0.store(
            if stopped { level | STOPPED } else { level },
            Ordering::Release,
        );
        Ok(())
    }

    /// Read once per callback, independently of command batches.
    pub fn apply(&self, player: &mut Player) {
        let value = self.0.load(Ordering::Acquire);
        player.set_volume(value & !STOPPED, value & STOPPED != 0);
    }
}

/// Session-owned, real-time-safe audio render node (`LLP 1227 D1`, `P12`).
pub struct AudioRenderNode {
    bank_bytes: Vec<u8>,
    hz: u32,
    delay_ticks: u32,
    held: bool,
    ring: Arc<Mutex<PreallocatedRing>>,
    mixer: Mutex<MixerSlot>,
    stream_state: Arc<AtomicU64>,
    pause_bits: AtomicU32,
    volume: OutputVolume,
    realtime_skips: AtomicU64,
    rendered_frames: AtomicU64,
}

impl AudioRenderNode {
    /// Constructs a validated audio render node from encoded [`Audio`] bank bytes.
    /// Rejects invalid banks or zero tick rate upfront before any OS audio stream opens.
    pub fn new(
        bank_bytes: Vec<u8>,
        hz: u32,
        delay_ticks: u32,
        held: bool,
    ) -> Result<Arc<Self>, Refusal> {
        if hz == 0 {
            return Err(Refusal(
                "audio render node requires positive tick rate".into(),
            ));
        }
        Audio::decode(&bank_bytes)
            .map_err(|why| Refusal(format!("invalid audio sound bank: {why}")))?;
        Ok(Arc::new(Self {
            bank_bytes,
            hz,
            delay_ticks,
            held,
            ring: Arc::new(Mutex::new(PreallocatedRing::new(MAX_HANDOFF_BATCHES))),
            mixer: Mutex::new(MixerSlot {
                player: None,
                rate: 0,
                generation: 0,
            }),
            stream_state: Arc::new(AtomicU64::new(0)),
            pause_bits: AtomicU32::new(0),
            volume: OutputVolume::default(),
            realtime_skips: AtomicU64::new(0),
            rendered_frames: AtomicU64::new(0),
        }))
    }

    /// Set this session's output level, from mute (0) to unity (1000).
    pub fn set_master_volume(&self, level: u16) -> Result<(), &'static str> {
        self.volume.set(level, self.pause_bits() != 0)
    }

    /// Returns a cloneable frame-thread sender bound to this render node.
    pub fn sender(&self) -> AudioBatchSender {
        AudioBatchSender {
            ring: Arc::clone(&self.ring),
            stream_state: Arc::clone(&self.stream_state),
        }
    }

    /// Monotonic configuration generation (`0` until first `configure`).
    pub fn generation(&self) -> u32 {
        unpack_stream_state(self.stream_state.load(Ordering::Acquire)).generation
    }

    /// Number of real-time audio callbacks that wrote silence because control
    /// reconfiguration or contention held the mixer lock (`try_lock` refused to block).
    pub fn realtime_skips(&self) -> u64 {
        self.realtime_skips.load(Ordering::Relaxed)
    }

    /// Total stereo frames written across real-time callbacks.
    pub fn rendered_frames(&self) -> u64 {
        self.rendered_frames.load(Ordering::Relaxed)
    }

    /// Reads one [`Count`] counter from the live player (control/test thread only).
    pub fn player_counter(&self, count: Count) -> u64 {
        let slot = self.mixer.lock().unwrap_or_else(|e| e.into_inner());
        slot.player.as_ref().map_or(0, |p| p.counter(count))
    }

    /// Internal non-blocking, zero-allocation real-time render helper.
    /// `write_chunk(frame_offset, left_slice, right_slice)` writes directly into
    /// either planar or interleaved caller slices.
    fn render_chunks_realtime(
        &self,
        total_frames: usize,
        sample_rate_hz: u32,
        mut write_chunk: impl FnMut(usize, &[f32], &[f32]),
    ) -> RenderOutcome {
        if total_frames == 0 {
            return RenderOutcome::Rendered;
        }
        let active = unpack_stream_state(self.stream_state.load(Ordering::Acquire)).sample_rate_hz;
        if active == 0 || sample_rate_hz != active {
            return RenderOutcome::RateMismatch(sample_rate_hz);
        }
        let Ok(mut slot) = self.mixer.try_lock() else {
            self.realtime_skips.fetch_add(1, Ordering::Relaxed);
            return RenderOutcome::Silence;
        };
        if slot.rate != sample_rate_hz {
            return RenderOutcome::RateMismatch(sample_rate_hz);
        }
        let Some(player) = slot.player.as_mut() else {
            return RenderOutcome::RateMismatch(sample_rate_hz);
        };
        // Non-blocking drain: if frame thread is mid-memcpy (~100 ns), keep playing
        // smoothly from the lead buffer and pick up the batch on the next callback.
        if let Ok(mut ring) = self.ring.try_lock() {
            let _ = ring.drain_into_no_alloc(player);
        }
        player.paused = self.pause_bits.load(Ordering::Acquire);

        self.volume.apply(player);
        let mut offset = 0usize;
        while offset < total_frames {
            let chunk = (total_frames - offset).min(MAX_REALTIME_CHUNK);
            player.render(chunk);
            let left = &player.output[..chunk];
            let right = &player.output[chunk..chunk * 2];
            write_chunk(offset, left, right);
            offset += chunk;
        }
        self.rendered_frames
            .fetch_add(total_frames as u64, Ordering::Relaxed);
        RenderOutcome::Rendered
    }
}

impl AudioPull for AudioRenderNode {
    fn configure(&self, sample_rate_hz: u32) -> Result<(), Refusal> {
        if !(MIN_AUDIO_SAMPLE_RATE..=MAX_AUDIO_SAMPLE_RATE).contains(&sample_rate_hz) {
            return Err(Refusal(format!(
                "unsupported audio sample rate {sample_rate_hz} Hz; expected {MIN_AUDIO_SAMPLE_RATE}..={MAX_AUDIO_SAMPLE_RATE}"
            )));
        }
        // Build and pre-reserve the new Player completely off the real-time lock.
        let mut player = Player::new(sample_rate_hz, self.hz, self.delay_ticks, self.held);
        player
            .input
            .reserve(MAX_BATCH_BYTES.max(self.bank_bytes.len()));
        player.input.extend_from_slice(&self.bank_bytes);
        if player.open() != 0 {
            return Err(Refusal(format!(
                "failed to open audio player at {sample_rate_hz} Hz: {}",
                player.sentence()
            )));
        }
        player.reserve(MAX_REALTIME_COMMANDS, MAX_REALTIME_CHUNK);
        player.input.clear();
        if player.input.capacity() < MAX_BATCH_BYTES {
            player
                .input
                .reserve(MAX_BATCH_BYTES - player.input.capacity());
        }
        player.paused = self.pause_bits.load(Ordering::Acquire);

        // Swap under locks; clear stale queued batches and advance generation
        // atomically so same-rate reconnects reopen `Sound` with fresh history.
        {
            let mut slot = self.mixer.lock().unwrap_or_else(|e| e.into_inner());
            let mut ring = self.ring.lock().unwrap_or_else(|e| e.into_inner());
            ring.clear();
            let next_gen = slot.generation.wrapping_add(1).max(1);
            slot.player = Some(player);
            slot.rate = sample_rate_hz;
            slot.generation = next_gen;
            self.stream_state.store(
                pack_stream_state(next_gen, sample_rate_hz),
                Ordering::Release,
            );
        }
        Ok(())
    }

    fn active_sample_rate(&self) -> u32 {
        unpack_stream_state(self.stream_state.load(Ordering::Acquire)).sample_rate_hz
    }

    fn set_pause_bit(&self, bit: u32, paused: bool) {
        if paused {
            self.pause_bits.fetch_or(bit, Ordering::AcqRel);
        } else {
            self.pause_bits.fetch_and(!bit, Ordering::AcqRel);
        }
    }

    fn pause_bits(&self) -> u32 {
        self.pause_bits.load(Ordering::Acquire)
    }

    fn render_interleaved_realtime(&self, out: &mut [f32], sample_rate_hz: u32) -> u32 {
        let frames = out.len() / 2;
        if frames == 0 {
            out.fill(0.0);
            return 0;
        }
        match self.render_chunks_realtime(frames, sample_rate_hz, |offset, left, right| {
            let dst = &mut out[offset * 2..(offset + left.len()) * 2];
            for i in 0..left.len() {
                dst[i * 2] = left[i];
                dst[i * 2 + 1] = right[i];
            }
        }) {
            RenderOutcome::Rendered => {
                if out.len() > frames * 2 {
                    out[frames * 2..].fill(0.0);
                }
                0
            }
            RenderOutcome::Silence => {
                out.fill(0.0);
                0
            }
            RenderOutcome::RateMismatch(rate) => {
                out.fill(0.0);
                rate
            }
        }
    }

    fn render_planar_realtime(
        &self,
        left: &mut [f32],
        right: &mut [f32],
        sample_rate_hz: u32,
    ) -> u32 {
        let frames = left.len().min(right.len());
        if frames == 0 {
            left.fill(0.0);
            right.fill(0.0);
            return 0;
        }
        match self.render_chunks_realtime(frames, sample_rate_hz, |offset, l, r| {
            left[offset..offset + l.len()].copy_from_slice(l);
            right[offset..offset + r.len()].copy_from_slice(r);
        }) {
            RenderOutcome::Rendered => {
                if left.len() > frames {
                    left[frames..].fill(0.0);
                }
                if right.len() > frames {
                    right[frames..].fill(0.0);
                }
                0
            }
            RenderOutcome::Silence => {
                left.fill(0.0);
                right.fill(0.0);
                0
            }
            RenderOutcome::RateMismatch(rate) => {
                left.fill(0.0);
                right.fill(0.0);
                rate
            }
        }
    }
}
