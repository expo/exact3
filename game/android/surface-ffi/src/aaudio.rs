//! Audited unsafe Android NDK `AAudio` low-latency stereo `PCM_FLOAT` output
//! driver (`libaaudio.so`, API 26+, `minSdk = 33`, `LLP 1227 D3`).
//!
//! Safety invariants:
//! - Real-time `data_callback` performs zero allocations, zero blocking locks,
//!   and never panics across FFI boundaries.
//! - Asynchronous `error_callback` never closes or stops the stream inline
//!   (avoiding Android NDK deadlocks); it only sets an atomic `disconnected`
//!   flag and wakes the control thread for off-callback reconnect.
//! - `Drop` calls `AAudioStream_close` synchronously before reclaiming the
//!   callback's ref-counted `Arc<CallbackState>`, guaranteeing callbacks cannot
//!   observe freed memory.
#![deny(unsafe_code)]
#![cfg(target_os = "android")]

use exact_game_host::{AudioPull, MobileAudioStream, Refusal};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

type AAudioResult = i32;
type AAudioDataCallbackResult = i32;

const AAUDIO_OK: AAudioResult = 0;
const AAUDIO_DIRECTION_OUTPUT: i32 = 0;
const AAUDIO_FORMAT_PCM_FLOAT: i32 = 2;
const AAUDIO_SHARING_MODE_SHARED: i32 = 1;
const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
const AAUDIO_USAGE_GAME: i32 = 14;
const AAUDIO_CONTENT_TYPE_SONIFICATION: i32 = 4;
const AAUDIO_CALLBACK_RESULT_CONTINUE: AAudioDataCallbackResult = 0;

#[repr(C)]
struct AAudioStreamBuilder {
    _private: [u8; 0],
}

#[repr(C)]
struct AAudioStream {
    _private: [u8; 0],
}

type AAudioStreamDataCallback = unsafe extern "C" fn(
    stream: *mut AAudioStream,
    user_data: *mut c_void,
    audio_data: *mut c_void,
    num_frames: i32,
) -> AAudioDataCallbackResult;

type AAudioStreamErrorCallback =
    unsafe extern "C" fn(stream: *mut AAudioStream, user_data: *mut c_void, error: AAudioResult);

#[link(name = "aaudio")]
extern "C" {
    fn AAudio_createStreamBuilder(builder: *mut *mut AAudioStreamBuilder) -> AAudioResult;
    fn AAudioStreamBuilder_delete(builder: *mut AAudioStreamBuilder) -> AAudioResult;
    fn AAudioStreamBuilder_setDirection(builder: *mut AAudioStreamBuilder, direction: i32);
    fn AAudioStreamBuilder_setChannelCount(builder: *mut AAudioStreamBuilder, channel_count: i32);
    fn AAudioStreamBuilder_setFormat(builder: *mut AAudioStreamBuilder, format: i32);
    fn AAudioStreamBuilder_setSharingMode(builder: *mut AAudioStreamBuilder, sharing_mode: i32);
    fn AAudioStreamBuilder_setPerformanceMode(
        builder: *mut AAudioStreamBuilder,
        performance_mode: i32,
    );
    fn AAudioStreamBuilder_setUsage(builder: *mut AAudioStreamBuilder, usage: i32);
    fn AAudioStreamBuilder_setContentType(builder: *mut AAudioStreamBuilder, content_type: i32);
    fn AAudioStreamBuilder_setDataCallback(
        builder: *mut AAudioStreamBuilder,
        callback: AAudioStreamDataCallback,
        user_data: *mut c_void,
    );
    fn AAudioStreamBuilder_setErrorCallback(
        builder: *mut AAudioStreamBuilder,
        callback: AAudioStreamErrorCallback,
        user_data: *mut c_void,
    );
    fn AAudioStreamBuilder_openStream(
        builder: *mut AAudioStreamBuilder,
        stream: *mut *mut AAudioStream,
    ) -> AAudioResult;
    fn AAudioStream_getSampleRate(stream: *mut AAudioStream) -> i32;
    fn AAudioStream_requestStart(stream: *mut AAudioStream) -> AAudioResult;
    fn AAudioStream_requestPause(stream: *mut AAudioStream) -> AAudioResult;
    fn AAudioStream_requestStop(stream: *mut AAudioStream) -> AAudioResult;
    fn AAudioStream_close(stream: *mut AAudioStream) -> AAudioResult;
}

struct CallbackState {
    pull: Arc<dyn AudioPull>,
    disconnected: AtomicBool,
    sample_rate: AtomicU32,
    wake: Arc<dyn Fn() + Send + Sync>,
}

#[allow(unsafe_code)]
unsafe extern "C" fn data_callback(
    _stream: *mut AAudioStream,
    user_data: *mut c_void,
    audio_data: *mut c_void,
    num_frames: i32,
) -> AAudioDataCallbackResult {
    if user_data.is_null() || audio_data.is_null() || num_frames <= 0 {
        return AAUDIO_CALLBACK_RESULT_CONTINUE;
    }
    // SAFETY: `user_data` is kept alive by `AAudioOutputStream` until after
    // `AAudioStream_close` joins this callback thread.
    let state = unsafe { &*(user_data as *const CallbackState) };
    let samples = (num_frames as usize).saturating_mul(2);
    // SAFETY: AAudio opened the stream with 2 channels and `PCM_FLOAT`, so
    // `audio_data` holds `num_frames * 2` contiguous writable `f32` samples.
    let out = unsafe { std::slice::from_raw_parts_mut(audio_data.cast::<f32>(), samples) };
    let rate = state.sample_rate.load(Ordering::Acquire);
    let mismatch = state.pull.render_interleaved_realtime(out, rate);
    if mismatch != 0 && !state.disconnected.swap(true, Ordering::AcqRel) {
        (state.wake)();
    }
    AAUDIO_CALLBACK_RESULT_CONTINUE
}

#[allow(unsafe_code)]
unsafe extern "C" fn error_callback(
    _stream: *mut AAudioStream,
    user_data: *mut c_void,
    _error: AAudioResult,
) {
    if user_data.is_null() {
        return;
    }
    // SAFETY: `user_data` remains valid until after `AAudioStream_close` joins
    // all callbacks. Never call `AAudioStream_close` from inside this callback.
    let state = unsafe { &*(user_data as *const CallbackState) };
    state.disconnected.store(true, Ordering::Release);
    (state.wake)();
}

/// Owned Android `AAudioStream` closed synchronously on drop before freeing
/// its callback context.
pub struct AAudioOutputStream {
    stream: *mut AAudioStream,
    state: Arc<CallbackState>,
    raw_user_data: *const CallbackState,
    sample_rate_hz: u32,
}

// SAFETY: `AAudioStream` control calls (`requestStart`, `requestPause`,
// `requestStop`, `close`) are serialized through `&mut self` ownership on the
// host control/frame thread; the RT thread only touches `CallbackState`.
#[allow(unsafe_code)]
unsafe impl Send for AAudioOutputStream {}

impl MobileAudioStream for AAudioOutputStream {
    fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    #[allow(unsafe_code)]
    fn request_start(&mut self) -> Result<(), Refusal> {
        let rc = unsafe { AAudioStream_requestStart(self.stream) };
        if rc == AAUDIO_OK {
            Ok(())
        } else {
            Err(Refusal(format!("AAudioStream_requestStart failed ({rc})")))
        }
    }

    #[allow(unsafe_code)]
    fn request_pause(&mut self) -> Result<(), Refusal> {
        let rc = unsafe { AAudioStream_requestPause(self.stream) };
        if rc == AAUDIO_OK {
            Ok(())
        } else {
            Err(Refusal(format!("AAudioStream_requestPause failed ({rc})")))
        }
    }

    #[allow(unsafe_code)]
    fn request_stop(&mut self) -> Result<(), Refusal> {
        let rc = unsafe { AAudioStream_requestStop(self.stream) };
        if rc == AAUDIO_OK {
            Ok(())
        } else {
            Err(Refusal(format!("AAudioStream_requestStop failed ({rc})")))
        }
    }

    fn is_disconnected(&self) -> bool {
        self.state.disconnected.load(Ordering::Acquire)
    }
}

impl Drop for AAudioOutputStream {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if !self.stream.is_null() {
            // SAFETY: `AAudioStream_close` synchronously joins both audio
            // callbacks before returning, so reclaiming `raw_user_data` below
            // can never race an in-flight callback.
            unsafe {
                let _ = AAudioStream_close(self.stream);
            }
            self.stream = std::ptr::null_mut();
        }
        if !self.raw_user_data.is_null() {
            // SAFETY: Matches `Arc::into_raw` in `open_aaudio_stream`.
            let _ = unsafe { Arc::from_raw(self.raw_user_data) };
            self.raw_user_data = std::ptr::null();
        }
    }
}

/// Opens a low-latency stereo `PCM_FLOAT` Android `AAudio` output stream in
/// paused/ready state; caller configures `pull` at `stream.sample_rate_hz()`
/// and then calls `request_start`.
#[allow(unsafe_code)]
pub fn open_aaudio_stream(
    pull: Arc<dyn AudioPull>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<Box<dyn MobileAudioStream>, Refusal> {
    let mut builder: *mut AAudioStreamBuilder = std::ptr::null_mut();
    let rc = unsafe { AAudio_createStreamBuilder(&mut builder) };
    if rc != AAUDIO_OK || builder.is_null() {
        return Err(Refusal(format!("AAudio_createStreamBuilder failed ({rc})")));
    }

    let state = Arc::new(CallbackState {
        pull,
        disconnected: AtomicBool::new(false),
        sample_rate: AtomicU32::new(0),
        wake,
    });
    let raw_user_data = Arc::into_raw(Arc::clone(&state));

    let mut stream: *mut AAudioStream = std::ptr::null_mut();
    let open_rc = unsafe {
        AAudioStreamBuilder_setDirection(builder, AAUDIO_DIRECTION_OUTPUT);
        AAudioStreamBuilder_setChannelCount(builder, 2);
        AAudioStreamBuilder_setFormat(builder, AAUDIO_FORMAT_PCM_FLOAT);
        AAudioStreamBuilder_setSharingMode(builder, AAUDIO_SHARING_MODE_SHARED);
        AAudioStreamBuilder_setPerformanceMode(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
        AAudioStreamBuilder_setUsage(builder, AAUDIO_USAGE_GAME);
        AAudioStreamBuilder_setContentType(builder, AAUDIO_CONTENT_TYPE_SONIFICATION);
        AAudioStreamBuilder_setDataCallback(builder, data_callback, raw_user_data as *mut c_void);
        AAudioStreamBuilder_setErrorCallback(builder, error_callback, raw_user_data as *mut c_void);
        let rc = AAudioStreamBuilder_openStream(builder, &mut stream);
        let _ = AAudioStreamBuilder_delete(builder);
        rc
    };

    if open_rc != AAUDIO_OK || stream.is_null() {
        // SAFETY: Stream failed to open, so callbacks were never registered;
        // reclaim the raw Arc reference we minted above.
        let _ = unsafe { Arc::from_raw(raw_user_data) };
        return Err(Refusal(format!(
            "AAudioStreamBuilder_openStream failed ({open_rc})"
        )));
    }

    let raw_rate = unsafe { AAudioStream_getSampleRate(stream) };
    let Ok(sample_rate_hz) = u32::try_from(raw_rate) else {
        unsafe {
            let _ = AAudioStream_close(stream);
            let _ = Arc::from_raw(raw_user_data);
        }
        return Err(Refusal(format!(
            "AAudioStream_getSampleRate returned invalid rate ({raw_rate})"
        )));
    };
    state.sample_rate.store(sample_rate_hz, Ordering::Release);

    Ok(Box::new(AAudioOutputStream {
        stream,
        state,
        raw_user_data,
        sample_rate_hz,
    }))
}
