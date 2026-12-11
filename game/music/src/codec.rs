//! Deterministic engine-owned `EXM1` IMA-ADPCM block codec (`BLOCK_FRAMES = 1024`).
//! Mono block: 4-byte header `[pred: i16, step_idx: u8, 0]` + 512 nibble bytes (last high nibble 0).
//! Stereo block: 8-byte header `[L pred, L idx, 0, R pred, R idx, 0]` + 1,023 bytes (L low nibble, R high nibble).

/// Frames per independently seekable `EXM1` block (LLP 1183.008.017 U2).
pub const BLOCK_FRAMES: usize = 1024;
/// Fixed header size in bytes (`EXM1` magic + metadata).
pub const EXM1_HEADER_BYTES: usize = 40;

const MAGIC: [u8; 4] = *b"EXM1";

const INDEX_TABLE: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

/// Codec validation and decoding refusals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockError {
    BadMagic,
    Truncated,
    InvalidChannels(u16),
    InvalidRate,
    InvalidLoop { start: u64, end: u64, total: u64 },
    InvalidBarFrames,
    CorruptStepIndex(u8),
    BlockOutOfRange { index: u32, count: u32 },
    BufferTooSmall,
}

/// Metadata supplied when encoding an `EXM1` track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackMeta {
    pub channels: u16,
    pub sample_rate: u32,
    pub loop_start_frame: u64,
    pub loop_end_frame: u64,
    pub frames_per_bar: u32,
}

/// Parsed `EXM1` container header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exm1Header {
    pub channels: u16,
    pub sample_rate: u32,
    pub total_frames: u64,
    pub loop_start_frame: u64,
    pub loop_end_frame: u64,
    pub frames_per_bar: u32,
    pub block_count: u32,
}

impl Exm1Header {
    /// Fixed byte stride of one encoded block for O(1) seeking.
    pub fn block_bytes(&self) -> usize {
        if self.channels == 1 {
            4 + 512
        } else {
            8 + (BLOCK_FRAMES - 1)
        }
    }

    /// Byte slice of block `index` inside the full `EXM1` blob.
    pub fn block_slice<'a>(&self, blob: &'a [u8], index: u32) -> Result<&'a [u8], BlockError> {
        if index >= self.block_count {
            return Err(BlockError::BlockOutOfRange {
                index,
                count: self.block_count,
            });
        }
        let stride = self.block_bytes();
        let idx = usize::try_from(index).map_err(|_| BlockError::Truncated)?;
        let start = idx
            .checked_mul(stride)
            .and_then(|offset| EXM1_HEADER_BYTES.checked_add(offset))
            .ok_or(BlockError::Truncated)?;
        let end = start.checked_add(stride).ok_or(BlockError::Truncated)?;
        blob.get(start..end).ok_or(BlockError::Truncated)
    }

    /// Valid frame count in block `index` (trims partial final block).
    pub fn valid_frames(&self, index: u32) -> usize {
        let base = u64::from(index) * (BLOCK_FRAMES as u64);
        self.total_frames
            .saturating_sub(base)
            .min(BLOCK_FRAMES as u64) as usize
    }
}

fn validate_meta(meta: TrackMeta, total_frames: u64) -> Result<(), BlockError> {
    if meta.channels != 1 && meta.channels != 2 {
        return Err(BlockError::InvalidChannels(meta.channels));
    }
    if meta.sample_rate == 0 {
        return Err(BlockError::InvalidRate);
    }
    if meta.frames_per_bar == 0 {
        return Err(BlockError::InvalidBarFrames);
    }
    if total_frames == 0
        || meta.loop_start_frame >= meta.loop_end_frame
        || meta.loop_end_frame > total_frames
    {
        return Err(BlockError::InvalidLoop {
            start: meta.loop_start_frame,
            end: meta.loop_end_frame,
            total: total_frames,
        });
    }
    Ok(())
}

fn f32_to_i16(x: f32) -> i16 {
    let clamped = if x.is_finite() {
        x.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let scaled = exact_game_core::math::round(clamped * 32767.0) as i32;
    scaled.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

fn ima_step_decode(nibble: u8, pred: &mut i32, idx: &mut i32) -> i16 {
    let step = STEP_TABLE[*idx as usize];
    let mut diff = step >> 3;
    if nibble & 4 != 0 {
        diff += step;
    }
    if nibble & 2 != 0 {
        diff += step >> 1;
    }
    if nibble & 1 != 0 {
        diff += step >> 2;
    }
    if nibble & 8 != 0 {
        *pred -= diff;
    } else {
        *pred += diff;
    }
    *pred = (*pred).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
    *idx = (*idx + INDEX_TABLE[(nibble & 0x0F) as usize]).clamp(0, 88);
    *pred as i16
}

fn ima_step_encode(sample: i16, pred: &mut i32, idx: &mut i32) -> u8 {
    let step = STEP_TABLE[*idx as usize];
    let mut diff = i32::from(sample) - *pred;
    let mut nibble = 0u8;
    if diff < 0 {
        nibble = 8;
        diff = -diff;
    }
    let mut delta = step >> 3;
    if diff >= step {
        nibble |= 4;
        diff -= step;
        delta += step;
    }
    if diff >= (step >> 1) {
        nibble |= 2;
        diff -= step >> 1;
        delta += step >> 1;
    }
    if diff >= (step >> 2) {
        nibble |= 1;
        delta += step >> 2;
    }
    if nibble & 8 != 0 {
        *pred -= delta;
    } else {
        *pred += delta;
    }
    *pred = (*pred).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
    *idx = (*idx + INDEX_TABLE[nibble as usize]).clamp(0, 88);
    nibble
}

/// Encodes interleaved `f32` samples (`samples.len() == total_frames * channels`)
/// into a canonical `EXM1` byte stream.
pub fn encode_exm1(samples: &[f32], meta: TrackMeta) -> Result<Vec<u8>, BlockError> {
    if meta.channels != 1 && meta.channels != 2 {
        return Err(BlockError::InvalidChannels(meta.channels));
    }
    let ch = usize::from(meta.channels);
    if !samples.len().is_multiple_of(ch) {
        return Err(BlockError::Truncated);
    }
    let total_frames = (samples.len() / ch) as u64;
    validate_meta(meta, total_frames)?;

    let block_count = u32::try_from(total_frames.div_ceil(BLOCK_FRAMES as u64)).map_err(|_| {
        BlockError::InvalidLoop {
            start: meta.loop_start_frame,
            end: meta.loop_end_frame,
            total: total_frames,
        }
    })?;
    let header = Exm1Header {
        channels: meta.channels,
        sample_rate: meta.sample_rate,
        total_frames,
        loop_start_frame: meta.loop_start_frame,
        loop_end_frame: meta.loop_end_frame,
        frames_per_bar: meta.frames_per_bar,
        block_count,
    };

    let mut out =
        Vec::with_capacity(EXM1_HEADER_BYTES + (block_count as usize) * header.block_bytes());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&header.channels.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&header.sample_rate.to_le_bytes());
    out.extend_from_slice(&header.total_frames.to_le_bytes());
    out.extend_from_slice(&header.loop_start_frame.to_le_bytes());
    out.extend_from_slice(&header.loop_end_frame.to_le_bytes());
    out.extend_from_slice(&header.frames_per_bar.to_le_bytes());

    let initial_idx = |c: usize| -> i32 {
        let s0 = samples.get(c).copied().map_or(0, f32_to_i16);
        let s1 = samples.get(ch + c).copied().map_or(s0, f32_to_i16);
        let target = (i32::from(s1) - i32::from(s0)).abs();
        STEP_TABLE
            .iter()
            .position(|&step| step >= target)
            .unwrap_or(88) as i32
    };
    let mut idx_l = initial_idx(0);
    let mut idx_r = if ch == 2 { initial_idx(1) } else { 0 };
    for b in 0..block_count {
        let base_frame = (b as usize) * BLOCK_FRAMES;
        let sample_at = |frame: usize, c: usize| -> i16 {
            let i = (base_frame + frame) * ch + c;
            samples.get(i).copied().map_or(0, f32_to_i16)
        };
        if ch == 1 {
            let p0 = sample_at(0, 0);
            let mut pred = i32::from(p0);
            out.extend_from_slice(&p0.to_le_bytes());
            out.push(idx_l as u8);
            out.push(0);
            let mut pair = 0u8;
            for f in 1..BLOCK_FRAMES {
                let nib = ima_step_encode(sample_at(f, 0), &mut pred, &mut idx_l);
                if (f - 1) % 2 == 0 {
                    pair = nib & 0x0F;
                } else {
                    out.push(pair | ((nib & 0x0F) << 4));
                }
            }
            // Frame 1023 (index 1022 in nibbles) is even -> flush with high nibble 0.
            out.push(pair);
        } else {
            let l0 = sample_at(0, 0);
            let r0 = sample_at(0, 1);
            let mut pred_l = i32::from(l0);
            let mut pred_r = i32::from(r0);
            out.extend_from_slice(&l0.to_le_bytes());
            out.push(idx_l as u8);
            out.push(0);
            out.extend_from_slice(&r0.to_le_bytes());
            out.push(idx_r as u8);
            out.push(0);
            for f in 1..BLOCK_FRAMES {
                let nl = ima_step_encode(sample_at(f, 0), &mut pred_l, &mut idx_l);
                let nr = ima_step_encode(sample_at(f, 1), &mut pred_r, &mut idx_r);
                out.push((nl & 0x0F) | ((nr & 0x0F) << 4));
            }
        }
    }
    Ok(out)
}

/// Parses and validates an `EXM1` header from `bytes`.
pub fn parse_exm1_header(bytes: &[u8]) -> Result<Exm1Header, BlockError> {
    if bytes.len() < EXM1_HEADER_BYTES {
        return Err(BlockError::Truncated);
    }
    if bytes[0..4] != MAGIC {
        return Err(BlockError::BadMagic);
    }
    let channels = u16::from_le_bytes([bytes[4], bytes[5]]);
    let sample_rate = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let total_frames = u64::from_le_bytes(bytes[12..20].try_into().unwrap());
    let loop_start_frame = u64::from_le_bytes(bytes[20..28].try_into().unwrap());
    let loop_end_frame = u64::from_le_bytes(bytes[28..36].try_into().unwrap());
    let frames_per_bar = u32::from_le_bytes(bytes[36..40].try_into().unwrap());
    validate_meta(
        TrackMeta {
            channels,
            sample_rate,
            loop_start_frame,
            loop_end_frame,
            frames_per_bar,
        },
        total_frames,
    )?;
    let block_count = u32::try_from(total_frames.div_ceil(BLOCK_FRAMES as u64)).map_err(|_| {
        BlockError::InvalidLoop {
            start: loop_start_frame,
            end: loop_end_frame,
            total: total_frames,
        }
    })?;
    Ok(Exm1Header {
        channels,
        sample_rate,
        total_frames,
        loop_start_frame,
        loop_end_frame,
        frames_per_bar,
        block_count,
    })
}

/// Decodes one `EXM1` block into interleaved stereo `out_stereo` (`>= valid_frames * 2`),
/// performing zero heap allocations and returning the number of valid stereo frames written.
pub fn decode_exm1_block(
    header: &Exm1Header,
    block_index: u32,
    block_bytes: &[u8],
    out_stereo: &mut [f32],
) -> Result<usize, BlockError> {
    if block_bytes.len() != header.block_bytes() {
        return Err(BlockError::Truncated);
    }
    let valid = header.valid_frames(block_index);
    if out_stereo.len() < valid * 2 {
        return Err(BlockError::BufferTooSmall);
    }
    const SCALE: f32 = 1.0 / 32768.0;
    if header.channels == 1 {
        let p0 = i16::from_le_bytes([block_bytes[0], block_bytes[1]]);
        let idx_u8 = block_bytes[2];
        if idx_u8 > 88 {
            return Err(BlockError::CorruptStepIndex(idx_u8));
        }
        let mut pred = i32::from(p0);
        let mut idx = i32::from(idx_u8);
        if valid > 0 {
            let v = (p0 as f32) * SCALE;
            out_stereo[0] = v;
            out_stereo[1] = v;
        }
        for f in 1..valid {
            let b = block_bytes[4 + (f - 1) / 2];
            let nib = if (f - 1) % 2 == 0 { b & 0x0F } else { b >> 4 };
            let s = ima_step_decode(nib, &mut pred, &mut idx);
            let v = (s as f32) * SCALE;
            out_stereo[f * 2] = v;
            out_stereo[f * 2 + 1] = v;
        }
    } else {
        let l0 = i16::from_le_bytes([block_bytes[0], block_bytes[1]]);
        let il_u8 = block_bytes[2];
        let r0 = i16::from_le_bytes([block_bytes[4], block_bytes[5]]);
        let ir_u8 = block_bytes[6];
        if il_u8 > 88 {
            return Err(BlockError::CorruptStepIndex(il_u8));
        }
        if ir_u8 > 88 {
            return Err(BlockError::CorruptStepIndex(ir_u8));
        }
        let mut pred_l = i32::from(l0);
        let mut idx_l = i32::from(il_u8);
        let mut pred_r = i32::from(r0);
        let mut idx_r = i32::from(ir_u8);
        if valid > 0 {
            out_stereo[0] = (l0 as f32) * SCALE;
            out_stereo[1] = (r0 as f32) * SCALE;
        }
        for f in 1..valid {
            let b = block_bytes[8 + (f - 1)];
            let sl = ima_step_decode(b & 0x0F, &mut pred_l, &mut idx_l);
            let sr = ima_step_decode(b >> 4, &mut pred_r, &mut idx_r);
            out_stereo[f * 2] = (sl as f32) * SCALE;
            out_stereo[f * 2 + 1] = (sr as f32) * SCALE;
        }
    }
    Ok(valid)
}
