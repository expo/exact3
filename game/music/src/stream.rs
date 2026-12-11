use crate::codec::{decode_exm1_block, BlockError, Exm1Header, BLOCK_FRAMES};

/// Maximum buffered decoded blocks per stream (94 × 1024 ≈ 2.0 s at 48 kHz, LLP 1183.008.017 U7).
pub const MAX_BUFFERED_BLOCKS: usize = 94;

struct Slot {
    block_index: u32,
    valid_frames: usize,
    occupied: bool,
    samples: Vec<f32>,
}

/// Pre-allocated, credit-bounded stereo stream queue for one active music track.
/// Performs zero heap allocations once constructed.
pub struct StreamQueue {
    header: Exm1Header,
    generation: u64,
    cursor_frame: u64,
    head: usize,
    len: usize,
    slots: Vec<Slot>,
    underrun_frames: u64,
    allow_stale_fault: bool,
}

impl StreamQueue {
    /// Pre-allocates `capacity.min(MAX_BUFFERED_BLOCKS)` fixed stereo block slots.
    pub fn new(header: Exm1Header, capacity: usize) -> Self {
        let cap = capacity.clamp(1, MAX_BUFFERED_BLOCKS);
        let mut slots = Vec::with_capacity(cap);
        for _ in 0..cap {
            slots.push(Slot {
                block_index: 0,
                valid_frames: 0,
                occupied: false,
                samples: vec![0.0; BLOCK_FRAMES * 2],
            });
        }
        Self {
            header,
            generation: 1,
            cursor_frame: 0,
            head: 0,
            len: 0,
            slots,
            underrun_frames: 0,
            allow_stale_fault: false,
        }
    }

    pub fn with_stale_generation_fault(mut self) -> Self {
        self.allow_stale_fault = true;
        self
    }

    pub fn header(&self) -> Exm1Header {
        self.header
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn cursor_frame(&self) -> u64 {
        self.cursor_frame
    }

    pub fn buffered_blocks(&self) -> usize {
        self.len
    }

    pub fn capacity_blocks(&self) -> usize {
        self.slots.len()
    }

    /// Number of additional blocks a producer/fetcher may push right now.
    pub fn credits_available(&self) -> usize {
        self.slots.len().saturating_sub(self.len)
    }

    pub fn underrun_frames(&self) -> u64 {
        self.underrun_frames
    }

    /// Seeks to any frame (block-aligned or non-aligned), advancing `generation`
    /// so in-flight blocks from older positions are dropped.
    pub fn seek(&mut self, frame: u64) {
        self.generation = self.generation.wrapping_add(1);
        self.cursor_frame = frame.min(self.header.total_frames.saturating_sub(1));
        self.head = 0;
        self.len = 0;
        for slot in &mut self.slots {
            slot.occupied = false;
        }
    }

    /// Decodes and enqueues one `EXM1` block if `generation` matches and credit
    /// is available. Returns `Ok(false)` when stale generation is ignored.
    pub fn push_block(
        &mut self,
        generation: u64,
        block_index: u32,
        block_bytes: &[u8],
    ) -> Result<bool, BlockError> {
        if !self.allow_stale_fault && generation != self.generation {
            return Ok(false);
        }
        if self.len >= self.slots.len() {
            return Err(BlockError::BufferTooSmall);
        }
        let tail = (self.head + self.len) % self.slots.len();
        let slot = &mut self.slots[tail];
        let valid = decode_exm1_block(&self.header, block_index, block_bytes, &mut slot.samples)?;
        slot.block_index = block_index;
        slot.valid_frames = valid;
        slot.occupied = true;
        self.len += 1;
        Ok(true)
    }

    /// Convenience feeder from an in-memory `EXM1` blob up to available credits
    /// starting at `next_block_needed()`.
    pub fn feed_from_blob(&mut self, blob: &[u8]) -> Result<usize, BlockError> {
        let mut pushed = 0usize;
        let gen = self.generation;
        while self.credits_available() > 0 {
            let block_idx = self.next_block_to_fetch();
            let slice = self.header.block_slice(blob, block_idx)?;
            if self.push_block(gen, block_idx, slice)? {
                pushed += 1;
            } else {
                break;
            }
        }
        Ok(pushed)
    }

    /// Returns the next block index needed after currently queued blocks (wrapping at loop_end).
    pub fn next_block_to_fetch(&self) -> u32 {
        if self.len == 0 {
            return (self.cursor_frame / BLOCK_FRAMES as u64) as u32;
        }
        let last = (self.head + self.len - 1) % self.slots.len();
        let prev_block = self.slots[last].block_index;
        let next_start = u64::from(prev_block + 1) * (BLOCK_FRAMES as u64);
        if next_start >= self.header.loop_end_frame {
            (self.header.loop_start_frame / BLOCK_FRAMES as u64) as u32
        } else {
            prev_block + 1
        }
    }

    /// Reads `frames` stereo samples into `out_stereo` (additive or overwrite via `gain`),
    /// handling non-block-aligned `loop_start_frame` / `loop_end_frame` seamlessly
    /// and emitting silence on underrun without losing clock alignment.
    pub fn render_add(&mut self, frames: usize, gain: f32, out_stereo: &mut [f32]) {
        let loop_start_block = (self.header.loop_start_frame / BLOCK_FRAMES as u64) as u32;
        let loop_end_block =
            ((self.header.loop_end_frame.saturating_sub(1)) / BLOCK_FRAMES as u64) as u32;
        for f in 0..frames {
            let cur = self.cursor_frame;
            let wanted_block = (cur / BLOCK_FRAMES as u64) as u32;
            let offset = (cur % BLOCK_FRAMES as u64) as usize;

            // Advance head past already-consumed blocks that don't match `wanted_block`.
            // Drop `head` only when it is strictly stale relative to `wanted_block`:
            // - normal forward progress: `head_idx < wanted_block`, EXCEPT when we are at
            //   `loop_end_block` and `head` is the already-prefetched next-loop block
            //   (`head_idx >= loop_start_block && !later_has_wanted`),
            // - post-wrap stale pre-loop tail: `head_idx > wanted_block` only when
            //   `wanted_block` itself is buffered later in the queue (so future blocks
            //   `[1, 2]` at `loop_start_block = 0` are preserved).
            while self.len > 0 && self.slots[self.head].block_index != wanted_block {
                let head_idx = self.slots[self.head].block_index;
                let has_wanted_later = (1..self.len).any(|step| {
                    let idx = (self.head + step) % self.slots.len();
                    self.slots[idx].block_index == wanted_block
                });
                let wrapped_future_at_loop_end = wanted_block == loop_end_block
                    && loop_start_block < loop_end_block
                    && head_idx == loop_start_block
                    && !has_wanted_later;
                let stale_pre_wrap = wanted_block >= loop_start_block
                    && head_idx > wanted_block
                    && head_idx <= loop_end_block
                    && has_wanted_later;
                if (head_idx < wanted_block && !wrapped_future_at_loop_end) || stale_pre_wrap {
                    self.slots[self.head].occupied = false;
                    self.head = (self.head + 1) % self.slots.len();
                    self.len -= 1;
                } else {
                    break;
                }
            }

            if self.len > 0
                && self.slots[self.head].block_index == wanted_block
                && offset < self.slots[self.head].valid_frames
            {
                let s = &self.slots[self.head].samples;
                out_stereo[f * 2] += s[offset * 2] * gain;
                out_stereo[f * 2 + 1] += s[offset * 2 + 1] * gain;
            } else {
                self.underrun_frames += 1;
            }

            // Advance cursor and wrap seamlessly at `loop_end_frame` -> `loop_start_frame`.
            let next_frame = cur + 1;
            if next_frame >= self.header.loop_end_frame {
                self.cursor_frame = self.header.loop_start_frame;
                if self.len > 0 && self.slots[self.head].block_index == wanted_block {
                    // Release finished loop-end block if the loop jumps to another block.
                    if loop_start_block != wanted_block {
                        self.slots[self.head].occupied = false;
                        self.head = (self.head + 1) % self.slots.len();
                        self.len -= 1;
                    }
                }
            } else {
                self.cursor_frame = next_frame;
                if offset + 1 >= BLOCK_FRAMES
                    && self.len > 0
                    && self.slots[self.head].block_index == wanted_block
                {
                    self.slots[self.head].occupied = false;
                    self.head = (self.head + 1) % self.slots.len();
                    self.len -= 1;
                }
            }
        }
    }
}
