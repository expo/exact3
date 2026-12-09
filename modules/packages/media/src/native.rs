//! Session-scoped native host adapter for `@exact/media`
//! (LLP 1209.003 D1 row 9, LLP 1172.008 E2/E3/E7/E12, LLP 1172.008.000 §3.5).
//!
//! Enforces separate `audio` and `camera` capability slices (P9), microphone/camera grants,
//! bounded recording duration & capture size caps, exclusive active recording per session,
//! atomic unique filesystem temp capture file creation + cleanup on `destroy()`, and zero
//! global mutable state (P12).
#![forbid(unsafe_code)]

use crate::{AudioCodec, MediaError, PcmChunk, RecordingOutput, PACKAGE_ID};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::streams::LossTolerantRecord;
use exact_module_door::{CallOrigin, DoorError, ModuleDoor};
use serde_json::{json, Value as Json};
use std::collections::hash_map::RandomState;
use std::collections::BTreeMap;
use std::hash::BuildHasher;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum single voice-note / capture recording duration (10 minutes).
pub const MAX_RECORDING_DURATION_MS: u64 = 10 * 60 * 1000;
/// Maximum single captured media artifact size (64 MiB).
pub const MAX_CAPTURE_BYTES: usize = 64 * 1024 * 1024;

/// Atomically creates a unique capture temp file via `OpenOptions::create_new(true)` (`O_CREAT | O_EXCL`)
/// so concurrent sessions sharing the same temp directory never overwrite or unlink each other's files.
pub fn create_unique_capture_file(
    temp_dir: &Path,
    session_tag: u64,
    seq: u64,
    prefix: &str,
    ext: &str,
    contents: &[u8],
) -> Result<PathBuf, MediaError> {
    if contents.len() > MAX_CAPTURE_BYTES {
        return Err(MediaError::InvalidConfig(format!(
            "capture exceeds {MAX_CAPTURE_BYTES} byte cap"
        )));
    }
    std::fs::create_dir_all(temp_dir)
        .map_err(|e| MediaError::InvalidConfig(format!("temp dir error: {e}")))?;

    let pid = std::process::id();
    for attempt in 0..32u64 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let nonce = RandomState::new().hash_one((pid, session_tag, seq, nanos, attempt));
        let path = temp_dir.join(format!(
            "exact-media-{prefix}-{pid}-{session_tag}-{seq}-{nonce:016x}.{ext}"
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                if let Err(err) = file.write_all(contents) {
                    let _ = std::fs::remove_file(&path);
                    return Err(MediaError::InvalidConfig(format!(
                        "temp write error: {err}"
                    )));
                }
                return Ok(path);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(MediaError::InvalidConfig(format!(
                    "temp create error: {err}"
                )));
            }
        }
    }
    Err(MediaError::InvalidConfig(
        "failed to allocate unique capture temp file after retries".into(),
    ))
}

/// Thin host media capture edge injected into `MediaNativeHost`.
pub trait MediaEdge: Send {
    fn start_audio_recording(
        &mut self,
        now_ms: u64,
        codec: AudioCodec,
    ) -> Result<PathBuf, MediaError>;
    fn push_pcm_chunk(&mut self, chunk: PcmChunk) -> Result<(), MediaError>;
    fn drain_pcm_tap(&mut self, max_batch: usize) -> Vec<LossTolerantRecord<PcmChunk>>;
    fn stop_recording(&mut self, now_ms: u64) -> Result<RecordingOutput, MediaError>;
    fn capture_photo(&mut self) -> Result<PathBuf, MediaError>;
    fn temp_file_count(&self) -> usize;
    fn destroy(&mut self) -> usize;
    fn is_destroyed(&self) -> bool;
}

/// Honest refusal edge used when no platform audio/camera capture bridge is bound (LLP 1172.008 E12).
#[derive(Default)]
pub struct UnboundMediaEdge {
    destroyed: bool,
}

impl MediaEdge for UnboundMediaEdge {
    fn start_audio_recording(
        &mut self,
        _now_ms: u64,
        _codec: AudioCodec,
    ) -> Result<PathBuf, MediaError> {
        if self.destroyed {
            return Err(MediaError::Destroyed);
        }
        Err(MediaError::Unavailable(
            "no platform audio recording bridge bound".into(),
        ))
    }

    fn push_pcm_chunk(&mut self, _chunk: PcmChunk) -> Result<(), MediaError> {
        Err(MediaError::Unavailable(
            "no platform audio recording bridge bound".into(),
        ))
    }

    fn drain_pcm_tap(&mut self, _max_batch: usize) -> Vec<LossTolerantRecord<PcmChunk>> {
        Vec::new()
    }

    fn stop_recording(&mut self, _now_ms: u64) -> Result<RecordingOutput, MediaError> {
        if self.destroyed {
            return Err(MediaError::Destroyed);
        }
        Err(MediaError::NotRecording)
    }

    fn capture_photo(&mut self) -> Result<PathBuf, MediaError> {
        if self.destroyed {
            return Err(MediaError::Destroyed);
        }
        Err(MediaError::Unavailable(
            "no platform camera capture bridge bound".into(),
        ))
    }

    fn temp_file_count(&self) -> usize {
        0
    }

    fn destroy(&mut self) -> usize {
        self.destroyed = true;
        0
    }

    fn is_destroyed(&self) -> bool {
        self.destroyed
    }
}

/// Session-scoped native host for `@exact/media` executing behind `ModuleDoor` (`Binding::Real`).
pub struct MediaNativeHost<E: MediaEdge> {
    edge: E,
    now_ms: u64,
    last_audio_path: Option<PathBuf>,
    last_photo_path: Option<PathBuf>,
}

impl<E: MediaEdge> MediaNativeHost<E> {
    pub fn new(edge: E) -> Self {
        Self {
            edge,
            now_ms: 0,
            last_audio_path: None,
            last_photo_path: None,
        }
    }

    pub fn edge(&self) -> &E {
        &self.edge
    }

    pub fn is_destroyed(&self) -> bool {
        self.edge.is_destroyed()
    }

    pub fn last_audio_path(&self) -> Option<&Path> {
        self.last_audio_path.as_deref()
    }

    pub fn last_photo_path(&self) -> Option<&Path> {
        self.last_photo_path.as_deref()
    }

    pub fn set_clock(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    /// Executes `startAudioRecording` through `ModuleDoor` (slice `audio`, grant `media.microphone`).
    pub fn start_audio_recording(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
    ) -> Result<Json, DoorError> {
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            "startAudioRecording",
            &BTreeMap::new(),
            owner,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )?;
        if !matches!(admission, Admission::Acquired(_) | Admission::Inherited(_)) {
            door.cancel_call(coords, ctx.request_id);
            return Err(DoorError::Busy {
                resource: "microphone".into(),
            });
        }
        match self
            .edge
            .start_audio_recording(self.now_ms, AudioCodec::Rfc6716Voice)
        {
            Ok(path) => {
                self.last_audio_path = Some(path);
                door.deliver_reply(coords, ctx.request_id, &Ok(Json::Null))?;
                Ok(Json::Null)
            }
            Err(MediaError::AlreadyRecording) => {
                let code = "AlreadyRecording".to_string();
                door.deliver_reply(coords, ctx.request_id, &Err(code.clone()))?;
                Err(DoorError::Custom {
                    code,
                    message: "audio recording already active in session".into(),
                })
            }
            Err(MediaError::Unavailable(msg)) => {
                let code = "Unavailable".to_string();
                door.deliver_reply(coords, ctx.request_id, &Err(code.clone()))?;
                Err(DoorError::Custom { code, message: msg })
            }
            Err(other) => {
                let code = "MediaError".to_string();
                door.deliver_reply(coords, ctx.request_id, &Err(code.clone()))?;
                Err(DoorError::Custom {
                    code,
                    message: format!("{other:?}"),
                })
            }
        }
    }

    pub fn push_pcm_chunk(&mut self, chunk: PcmChunk) -> Result<(), MediaError> {
        self.edge.push_pcm_chunk(chunk)
    }

    pub fn drain_pcm_tap(&mut self, max_batch: usize) -> Vec<LossTolerantRecord<PcmChunk>> {
        self.edge.drain_pcm_tap(max_batch)
    }

    /// Executes `stopAudioRecording` through `ModuleDoor` (slice `audio`, grant `media.microphone`).
    pub fn stop_audio_recording(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        now_ms: u64,
    ) -> Result<RecordingOutput, DoorError> {
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            "stopAudioRecording",
            &BTreeMap::new(),
            owner,
            CallOrigin::App,
            false,
            false,
            false,
            None,
            None,
        )?;
        if !matches!(admission, Admission::Acquired(_) | Admission::Inherited(_)) {
            door.cancel_call(coords, ctx.request_id);
            return Err(DoorError::Busy {
                resource: "microphone".into(),
            });
        }
        self.now_ms = self.now_ms.max(now_ms);
        match self.edge.stop_recording(self.now_ms) {
            Ok(out) => {
                let value = json!({
                    "durationMs": out.duration_ms,
                    "fragmentedMp4": out.fragmented_mp4,
                });
                door.deliver_reply(coords, ctx.request_id, &Ok(value))?;
                Ok(out)
            }
            Err(MediaError::NotRecording) => {
                let code = "NotRecording".to_string();
                door.deliver_reply(coords, ctx.request_id, &Err(code.clone()))?;
                Err(DoorError::Custom {
                    code,
                    message: "no active audio recording in session".into(),
                })
            }
            Err(MediaError::InvalidConfig(msg)) => {
                let code = "DurationExceeded".to_string();
                door.deliver_reply(coords, ctx.request_id, &Err(code.clone()))?;
                Err(DoorError::Custom { code, message: msg })
            }
            Err(other) => {
                let code = "MediaError".to_string();
                door.deliver_reply(coords, ctx.request_id, &Err(code.clone()))?;
                Err(DoorError::Custom {
                    code,
                    message: format!("{other:?}"),
                })
            }
        }
    }

    /// Executes `takePhoto` through `ModuleDoor` (slice `camera`, grant `media.camera`, foreground).
    pub fn take_photo(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        foreground: bool,
    ) -> Result<Json, DoorError> {
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            "takePhoto",
            &BTreeMap::new(),
            owner,
            CallOrigin::App,
            false,
            foreground,
            false,
            None,
            None,
        )?;
        if !matches!(admission, Admission::Acquired(_) | Admission::Inherited(_)) {
            door.cancel_call(coords, ctx.request_id);
            return Err(DoorError::Busy {
                resource: "camera".into(),
            });
        }
        match self.edge.capture_photo() {
            Ok(path) => {
                let uri = format!(
                    "doc:/1/{}",
                    path.file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("photo.jpg")
                );
                self.last_photo_path = Some(path);
                let value = json!(uri);
                door.deliver_reply(coords, ctx.request_id, &Ok(value.clone()))?;
                Ok(value)
            }
            Err(other) => {
                let code = "CameraUnavailable".to_string();
                door.deliver_reply(coords, ctx.request_id, &Err(code.clone()))?;
                Err(DoorError::Custom {
                    code,
                    message: format!("{other:?}"),
                })
            }
        }
    }

    /// Deterministically stops capture, unlinks all session temp files, and destroys the door.
    pub fn destroy(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
    ) -> usize {
        let removed = self.edge.destroy();
        door.destroy(coords);
        removed
    }

    /// Runs the canonical audio + camera scenario for L0/L1/Real door-alphabet trace parity (E12).
    pub fn run_canonical_scenario(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
    ) -> Result<Json, DoorError> {
        self.set_clock(100);
        self.start_audio_recording(door, coords, 1)?;
        let _ = self.stop_audio_recording(door, coords, 1, 600)?;
        let photo = self.take_photo(door, coords, 1, true)?;
        let _ = self.destroy(door, coords);
        Ok(photo)
    }
}
