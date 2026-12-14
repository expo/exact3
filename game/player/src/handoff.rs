//! Bounded frame-to-audio `Batch` handoff queue and opt-in `EXM1` pre-clamp
//! music mix bridge (`LLP 1183 D10`, `LLP 1226.002 D4`, `P9`, `P12`).

use crate::Player;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// Maximum queued encoded `exact_game_audio::Batch` packets in a [`BatchQueue`].
pub const MAX_HANDOFF_BATCHES: usize = 32;
/// Maximum byte size of a single encoded `Batch` packet accepted by [`BatchQueue`].
pub const MAX_BATCH_BYTES: usize = 64 * 1024;

/// Failure returned by [`BatchQueue::try_push`] without blocking the frame thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandoffError {
    /// The packet had zero bytes and carries no batch.
    Empty,
    /// The queue reached its bounded capacity; the batch was dropped and counted.
    Full,
    /// The encoded batch exceeded [`MAX_BATCH_BYTES`].
    Oversized { bytes: usize, max: usize },
}

/// One encoded `exact_game_audio::Batch` stamped with the simulation tick it completes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchPacket {
    pub arrived: u64,
    pub bytes: Vec<u8>,
}

struct QueueState {
    capacity: usize,
    packets: VecDeque<BatchPacket>,
    dropped: u64,
}

/// Bounded, session-owned frame-to-audio batch handoff queue (`P12`: zero globals).
///
/// The frame thread pushes encoded `exact_game_audio::Batch` packets produced by
/// `exact-game-sound::Sound`; the audio thread drains them into [`Player::push`].
#[derive(Clone)]
pub struct BatchQueue(Arc<Mutex<QueueState>>);

impl BatchQueue {
    /// Creates a bounded queue holding at least 1 and at most [`MAX_HANDOFF_BATCHES`] packets.
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.clamp(1, MAX_HANDOFF_BATCHES);
        Self(Arc::new(Mutex::new(QueueState {
            capacity: cap,
            packets: VecDeque::with_capacity(cap),
            dropped: 0,
        })))
    }

    /// Enqueues one encoded batch without blocking the frame thread.
    pub fn try_push(&self, arrived: u64, bytes: &[u8]) -> Result<(), HandoffError> {
        if bytes.is_empty() {
            return Err(HandoffError::Empty);
        }
        if bytes.len() > MAX_BATCH_BYTES {
            return Err(HandoffError::Oversized {
                bytes: bytes.len(),
                max: MAX_BATCH_BYTES,
            });
        }
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.packets.len() >= state.capacity {
            state.dropped = state.dropped.saturating_add(1);
            return Err(HandoffError::Full);
        }
        state.packets.push_back(BatchPacket {
            arrived,
            bytes: bytes.to_vec(),
        });
        Ok(())
    }

    /// Drains all waiting batches on the audio thread into `player`, returning the count applied.
    pub fn drain_into(&self, player: &mut Player) -> usize {
        let drained: Vec<BatchPacket> = {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            state.packets.drain(..).collect()
        };
        let mut applied = 0usize;
        for packet in drained {
            player.input.clear();
            player.input.extend_from_slice(&packet.bytes);
            if player.push(packet.arrived) == 0 {
                applied += 1;
            }
        }
        applied
    }

    /// Number of waiting packets currently queued.
    pub fn len(&self) -> usize {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .packets
            .len()
    }

    /// Whether no packets are queued.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Total batches dropped because the bounded queue was full.
    pub fn dropped(&self) -> u64 {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).dropped
    }
}

/// Opt-in `EXM1` pre-clamp music bridge mixing [`exact_game_music::MusicScheduler`]
/// beside [`Player`] (`LLP 1226.002 D4`, `P9`: compiled only when feature `music` is enabled).
#[cfg(feature = "music")]
pub struct MusicBridge {
    scheduler: exact_game_music::MusicScheduler,
    music_bus_gain: f32,
    master_gain: f32,
    scratch_sfx: Vec<f32>,
    music_fifo: Vec<f32>,
    music_head: usize,
    next_tick: u64,
}

#[cfg(feature = "music")]
impl MusicBridge {
    pub fn new(
        scheduler: exact_game_music::MusicScheduler,
        music_bus_gain: f32,
        master_gain: f32,
    ) -> Self {
        Self {
            scheduler,
            music_bus_gain,
            master_gain,
            scratch_sfx: Vec::new(),
            music_fifo: Vec::new(),
            music_head: 0,
            next_tick: 0,
        }
    }

    pub fn scheduler_mut(&mut self) -> &mut exact_game_music::MusicScheduler {
        &mut self.scheduler
    }

    pub fn set_gains(&mut self, music_bus_gain: f32, master_gain: f32) {
        self.music_bus_gain = music_bus_gain;
        self.master_gain = master_gain;
    }

    /// Renders `frames` stereo frames from `player`, advances the `EXM1` music
    /// scheduler across exact tick boundaries, and combines both through
    /// [`exact_game_music::mix_pre_clamp`]. Returns clipped sample count.
    pub fn render_mixed(
        &mut self,
        player: &mut Player,
        frames: usize,
        mut make_queue: impl FnMut(usize) -> exact_game_music::StreamQueue,
        out_clamped: &mut Vec<f32>,
    ) -> u64 {
        player.mix(frames);
        player.interleave(frames, &mut self.scratch_sfx);
        let needed = frames * 2;
        if self.music_head > 0 && self.music_head >= self.music_fifo.len() {
            self.music_fifo.clear();
            self.music_head = 0;
        }
        while self.music_fifo.len() - self.music_head < needed {
            let tick = exact_game_core::Tick(self.next_tick);
            self.next_tick = self.next_tick.saturating_add(1);
            self.scheduler
                .render_tick(tick, &mut self.music_fifo, &mut make_queue);
        }
        let music_slice = &self.music_fifo[self.music_head..self.music_head + needed];
        let clipped = exact_game_music::mix_pre_clamp(
            &self.scratch_sfx,
            music_slice,
            self.music_bus_gain,
            self.master_gain,
            out_clamped,
        );
        for frame in out_clamped.chunks_exact_mut(2) {
            let gain = player.gain();
            frame[0] *= gain;
            frame[1] *= gain;
        }
        self.music_head += needed;
        if self.music_head >= self.music_fifo.len() {
            self.music_fifo.clear();
            self.music_head = 0;
        } else if self.music_head > 4096 {
            self.music_fifo.drain(..self.music_head);
            self.music_head = 0;
        }
        clipped
    }
}
