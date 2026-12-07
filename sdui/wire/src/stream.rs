//! Bounded length-prefixed `[u32_le len][frame]` binary stream encoder and incremental demuxer
//! (`LLP 1219.001` D1).
//!
//! Enforces pre-allocation length bounds, per-stream cumulative `DecodeBudget` charging
//! `4 + len` bytes, max finite frame count (`256`), per-frame profile magic verification,
//! and strict `Frame::Done` + zero-trailer completion checks.

use crate::codec::{decode_x3rs, decode_x3wd, Frame, Profile, WireError};
use alloc::vec::Vec;
use exact_engine_wire::{CumulativeBudget, DecodeBudget};

pub const MAX_STREAM_FRAMES: usize = 256;
pub const MAX_FIRST_PARTY_STREAM_BYTES: usize = 2_097_152;
pub const MAX_SANDBOXED_STREAM_BYTES: usize = 262_144;
pub const MAX_FIRST_PARTY_FRAME_BYTES: usize = 1_048_576;
pub const MAX_SANDBOXED_FRAME_BYTES: usize = 131_072;

/// Wrap one encoded frame in a `[u32_le len][frame]` length-prefixed record.
pub fn encode_stream_frame(frame_bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + frame_bytes.len());
    out.extend_from_slice(&(frame_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(frame_bytes);
    out
}

/// Concatenate multiple encoded frames into a single length-prefixed binary stream.
pub fn encode_stream<'a>(frames: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    for frame in frames {
        out.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        out.extend_from_slice(frame);
    }
    out
}

/// Incremental, bounded `[u32_le len][frame]` binary stream demuxer.
pub struct StreamDecoder {
    profile: Profile,
    max_frame_bytes: usize,
    max_stream_bytes: usize,
    max_frames: usize,
    stream_bytes_charged: usize,
    frames_decoded: usize,
    header_buf: [u8; 4],
    header_len: usize,
    expected_len: Option<usize>,
    payload_buf: Vec<u8>,
    saw_done: bool,
    failed: bool,
    budget: CumulativeBudget,
}

impl StreamDecoder {
    pub fn new(profile: Profile) -> Self {
        let (max_frame_bytes, max_stream_bytes, base_budget) = match profile {
            Profile::FirstParty => (
                MAX_FIRST_PARTY_FRAME_BYTES,
                MAX_FIRST_PARTY_STREAM_BYTES,
                DecodeBudget {
                    max_bytes: MAX_FIRST_PARTY_STREAM_BYTES,
                    ..DecodeBudget::first_party_remote()
                },
            ),
            Profile::Sandboxed => (
                MAX_SANDBOXED_FRAME_BYTES,
                MAX_SANDBOXED_STREAM_BYTES,
                DecodeBudget {
                    max_bytes: MAX_SANDBOXED_STREAM_BYTES,
                    ..DecodeBudget::sandboxed_widget()
                },
            ),
        };
        Self {
            profile,
            max_frame_bytes,
            max_stream_bytes,
            max_frames: MAX_STREAM_FRAMES,
            stream_bytes_charged: 0,
            frames_decoded: 0,
            header_buf: [0; 4],
            header_len: 0,
            expected_len: None,
            payload_buf: Vec::new(),
            saw_done: false,
            failed: false,
            budget: base_budget.track(),
        }
    }

    pub fn with_max_stream_bytes(mut self, max_stream_bytes: usize) -> Self {
        self.max_stream_bytes = max_stream_bytes;
        let base = match self.profile {
            Profile::FirstParty => DecodeBudget::first_party_remote(),
            Profile::Sandboxed => DecodeBudget::sandboxed_widget(),
        };
        self.budget = DecodeBudget {
            max_bytes: max_stream_bytes,
            ..base
        }
        .track();
        self
    }

    pub fn frames_decoded(&self) -> usize {
        self.frames_decoded
    }

    pub fn saw_done(&self) -> bool {
        self.saw_done
    }

    /// Feed arbitrary chunked stream bytes and return any complete validated `(Frame, raw_bytes)`.
    pub fn push(&mut self, mut chunk: &[u8]) -> Result<Vec<(Frame, Vec<u8>)>, WireError> {
        if self.failed {
            return Err(WireError::ProfileMismatch);
        }
        let mut out = Vec::new();
        while !chunk.is_empty() {
            if self.expected_len.is_none() {
                let need = 4 - self.header_len;
                let take = need.min(chunk.len());
                self.header_buf[self.header_len..self.header_len + take]
                    .copy_from_slice(&chunk[..take]);
                self.header_len += take;
                chunk = &chunk[take..];
                if self.header_len < 4 {
                    break;
                }
                let raw_len = u32::from_le_bytes(self.header_buf) as usize;
                self.header_len = 0;
                if raw_len == 0 {
                    self.failed = true;
                    return Err(WireError::InvalidTag);
                }
                if raw_len > self.max_frame_bytes {
                    self.failed = true;
                    return Err(WireError::BudgetExceeded);
                }
                let total_frame = 4usize.saturating_add(raw_len);
                let next_total = self.stream_bytes_charged.saturating_add(total_frame);
                if next_total > self.max_stream_bytes || self.frames_decoded >= self.max_frames {
                    self.failed = true;
                    return Err(WireError::BudgetExceeded);
                }
                self.stream_bytes_charged = next_total;
                self.expected_len = Some(raw_len);
                self.payload_buf.clear();
                self.payload_buf.reserve(raw_len);
            }

            if let Some(expected) = self.expected_len {
                let need = expected - self.payload_buf.len();
                let take = need.min(chunk.len());
                self.payload_buf.extend_from_slice(&chunk[..take]);
                chunk = &chunk[take..];
                if self.payload_buf.len() == expected {
                    self.expected_len = None;
                    let raw = core::mem::take(&mut self.payload_buf);
                    let frame = match self.profile {
                        Profile::FirstParty => decode_x3rs(&raw, &mut self.budget),
                        Profile::Sandboxed => decode_x3wd(&raw, &mut self.budget),
                    };
                    match frame {
                        Ok(f) => {
                            if matches!(f, Frame::Done { .. }) {
                                self.saw_done = true;
                            }
                            self.frames_decoded += 1;
                            out.push((f, raw));
                        }
                        Err(e) => {
                            self.failed = true;
                            return Err(e);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Finalize a finite stream, failing closed on trailing incomplete bytes or missing `Done`.
    pub fn finish(&mut self) -> Result<(), WireError> {
        if self.failed {
            return Err(WireError::ProfileMismatch);
        }
        if self.header_len != 0 || self.expected_len.is_some() || !self.saw_done {
            self.failed = true;
            return Err(WireError::Truncated);
        }
        Ok(())
    }
}

/// 4-byte zero-length keepalive ping emitted on persistent binary `X3RS` push streams (`LLP 1220.000` D2).
pub const KEEPALIVE_PING: [u8; 4] = [0, 0, 0, 0];

/// Event emitted by [`PushStreamDecoder`] while demuxing a persistent `X3RS` push stream.
#[derive(Clone, Debug, PartialEq)]
pub enum PushEvent {
    Frame(Frame, Vec<u8>),
    Keepalive,
}

/// Persistent `FirstParty` (`X3RS`) binary push demuxer (`LLP 1220.000` D2).
///
/// Reuses the exact `[u32_le len][frame]` framing and `1 MiB` per-frame ceiling as
/// [`StreamDecoder`], while interpreting `len == 0` as a zero-allocation keepalive ping
/// and validating each pushed frame with a fresh per-frame `DecodeBudget`.
pub struct PushStreamDecoder {
    max_frame_bytes: usize,
    header_buf: [u8; 4],
    header_len: usize,
    expected_len: Option<usize>,
    payload_buf: Vec<u8>,
    frames_decoded: u64,
    keepalives_received: u64,
    failed: bool,
}

impl Default for PushStreamDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl PushStreamDecoder {
    pub fn new() -> Self {
        Self {
            max_frame_bytes: MAX_FIRST_PARTY_FRAME_BYTES,
            header_buf: [0; 4],
            header_len: 0,
            expected_len: None,
            payload_buf: Vec::new(),
            frames_decoded: 0,
            keepalives_received: 0,
            failed: false,
        }
    }

    pub fn with_max_frame_bytes(mut self, max_frame_bytes: usize) -> Self {
        self.max_frame_bytes = max_frame_bytes.min(MAX_FIRST_PARTY_FRAME_BYTES);
        self
    }

    pub fn frames_decoded(&self) -> u64 {
        self.frames_decoded
    }

    pub fn keepalives_received(&self) -> u64 {
        self.keepalives_received
    }

    pub fn reset(&mut self) {
        self.header_len = 0;
        self.expected_len = None;
        self.payload_buf.clear();
        self.failed = false;
    }

    /// Feed arbitrary chunked bytes from a persistent HTTP `X3RS` push stream.
    pub fn push(&mut self, mut chunk: &[u8]) -> Result<Vec<PushEvent>, WireError> {
        if self.failed {
            return Err(WireError::ProfileMismatch);
        }
        let mut out = Vec::new();
        while !chunk.is_empty() {
            if self.expected_len.is_none() {
                let need = 4 - self.header_len;
                let take = need.min(chunk.len());
                self.header_buf[self.header_len..self.header_len + take]
                    .copy_from_slice(&chunk[..take]);
                self.header_len += take;
                chunk = &chunk[take..];
                if self.header_len < 4 {
                    break;
                }
                let raw_len = u32::from_le_bytes(self.header_buf) as usize;
                self.header_len = 0;
                if raw_len == 0 {
                    self.keepalives_received = self.keepalives_received.saturating_add(1);
                    out.push(PushEvent::Keepalive);
                    continue;
                }
                if raw_len > self.max_frame_bytes {
                    self.failed = true;
                    return Err(WireError::BudgetExceeded);
                }
                self.expected_len = Some(raw_len);
                self.payload_buf.clear();
                self.payload_buf.reserve(raw_len);
            }

            if let Some(expected) = self.expected_len {
                let need = expected - self.payload_buf.len();
                let take = need.min(chunk.len());
                self.payload_buf.extend_from_slice(&chunk[..take]);
                chunk = &chunk[take..];
                if self.payload_buf.len() == expected {
                    self.expected_len = None;
                    let raw = core::mem::take(&mut self.payload_buf);
                    let mut budget = DecodeBudget {
                        max_bytes: self.max_frame_bytes,
                        ..DecodeBudget::first_party_remote()
                    }
                    .track();
                    match decode_x3rs(&raw, &mut budget) {
                        Ok(f) => {
                            self.frames_decoded = self.frames_decoded.saturating_add(1);
                            out.push(PushEvent::Frame(f, raw));
                        }
                        Err(e) => {
                            self.failed = true;
                            return Err(e);
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}
