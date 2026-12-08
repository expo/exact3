//! Real-time-safe mobile OS audio output seams (`LLP 1227 D1`, `P9`, `P11`, `P12`).
//!
//! Zero audio-crate dependencies live here so silent worlds and `apps/hello` pay
//! zero bytes while `apple/world`, `game/android`, and `game/hosted` speak one
//! typed pull contract implemented once by `exact-game-audio-player::AudioRenderNode`.

use crate::Refusal;

/// World-level pause bit (simulation paused).
pub const PAUSE_WORLD: u32 = 1 << 0;
/// Host visibility/lifecycle pause bit (`Hide`, `Lose`, background, or detach).
pub const PAUSE_HIDDEN: u32 = 1 << 1;
/// App lifecycle interruption bit (`Event::Interrupt` / background suspension).
pub const PAUSE_INTERRUPTED: u32 = 1 << 2;
/// OS audio session interruption bit (phone call, Siri, alarm, or audio-focus loss).
pub const PAUSE_OS_AUDIO: u32 = 1 << 3;

/// Minimum hardware audio sample rate admitted by mobile OS output drivers (Hz).
pub const MIN_AUDIO_SAMPLE_RATE: u32 = 8_000;
/// Maximum hardware audio sample rate admitted by mobile OS output drivers (Hz).
pub const MAX_AUDIO_SAMPLE_RATE: u32 = 192_000;

/// Real-time-safe audio output pull interface between a session's mixer and
/// mobile OS audio callbacks (`AVAudioSourceNode` on iOS, `AAudio` on Android).
///
/// Implementations MUST NOT allocate, free, panic, or block inside
/// [`Self::render_interleaved_realtime`] or [`Self::render_planar_realtime`].
pub trait AudioPull: Send + Sync + 'static {
    /// Non-real-time control call: opens or reconfigures the mixer to the
    /// hardware output sample rate (`MIN_AUDIO_SAMPLE_RATE..=MAX_AUDIO_SAMPLE_RATE`).
    fn configure(&self, sample_rate_hz: u32) -> Result<(), Refusal>;

    /// Currently configured hardware sample rate in Hz (`0` before first open).
    fn active_sample_rate(&self) -> u32;

    /// Atomically sets or clears one pause bit (`PAUSE_WORLD`, `PAUSE_HIDDEN`,
    /// or `PAUSE_INTERRUPTED`) without blocking the real-time audio thread.
    fn set_pause_bit(&self, bit: u32, paused: bool);

    /// Current atomic pause bitmask.
    fn pause_bits(&self) -> u32;

    /// Real-time audio callback filling stereo interleaved `[L0, R0, L1, R1, ...]`.
    ///
    /// Returns `0` when `sample_rate_hz` matches the active mixer, or returns
    /// `sample_rate_hz` (after writing silence) when the OS switched hardware
    /// sample rates and the host control thread must call [`Self::configure`].
    fn render_interleaved_realtime(&self, out: &mut [f32], sample_rate_hz: u32) -> u32;

    /// Real-time audio callback filling stereo planar `left[..frames]` and
    /// `right[..frames]`.
    ///
    /// Returns `0` when matched, or the mismatched `sample_rate_hz` (after
    /// writing silence) to request off-thread reconfiguration.
    fn render_planar_realtime(
        &self,
        left: &mut [f32],
        right: &mut [f32],
        sample_rate_hz: u32,
    ) -> u32;
}

/// Platform-neutral mobile OS audio output stream handle (`AAudio` on Android,
/// test doubles on hostless Linux/macOS, `LLP 1227 D3`).
pub trait MobileAudioStream: Send + 'static {
    /// Hardware sample rate negotiated when this stream opened (Hz).
    fn sample_rate_hz(&self) -> u32;
    /// Starts audio callbacks on the OS output stream.
    fn request_start(&mut self) -> Result<(), Refusal>;
    /// Pauses audio callbacks on the OS output stream.
    fn request_pause(&mut self) -> Result<(), Refusal>;
    /// Stops audio callbacks on the OS output stream cleanly.
    fn request_stop(&mut self) -> Result<(), Refusal>;
    /// True once the OS signaled an asynchronous stream disconnect/route fault
    /// (`AAUDIO_ERROR_DISCONNECTED`) requiring off-callback close + reopen.
    fn is_disconnected(&self) -> bool;
}
