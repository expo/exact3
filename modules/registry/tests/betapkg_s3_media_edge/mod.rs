use exact_module_door::streams::LossTolerantRecord;
use std::path::PathBuf;

pub(crate) struct QualMediaEdge {
    capture: exact_pkg_media::CaptureSession,
    temp_dir: PathBuf,
    temp_files: Vec<PathBuf>,
    seq: u64,
    destroyed: bool,
}

impl QualMediaEdge {
    pub(crate) fn new(temp_dir: PathBuf, pcm_ring_capacity: u32) -> Self {
        Self {
            capture: exact_pkg_media::CaptureSession::new(pcm_ring_capacity),
            temp_dir,
            temp_files: Vec::new(),
            seq: 0,
            destroyed: false,
        }
    }
}

impl exact_pkg_media::native::MediaEdge for QualMediaEdge {
    fn start_audio_recording(
        &mut self,
        now_ms: u64,
        codec: exact_pkg_media::AudioCodec,
    ) -> Result<PathBuf, exact_pkg_media::MediaError> {
        if self.destroyed {
            return Err(exact_pkg_media::MediaError::Destroyed);
        }
        self.capture.start_recording(true, false, codec, now_ms)?;
        self.seq += 1;
        let path = exact_pkg_media::native::create_unique_capture_file(
            &self.temp_dir,
            99,
            self.seq,
            "audio",
            "m4a",
            b"ftypisom",
        )?;
        self.temp_files.push(path.clone());
        Ok(path)
    }

    fn push_pcm_chunk(
        &mut self,
        chunk: exact_pkg_media::PcmChunk,
    ) -> Result<(), exact_pkg_media::MediaError> {
        self.capture.push_pcm_chunk(chunk)
    }

    fn drain_pcm_tap(
        &mut self,
        max_batch: usize,
    ) -> Vec<LossTolerantRecord<exact_pkg_media::PcmChunk>> {
        self.capture.drain_pcm_tap(max_batch)
    }

    fn stop_recording(
        &mut self,
        now_ms: u64,
    ) -> Result<exact_pkg_media::RecordingOutput, exact_pkg_media::MediaError> {
        self.capture.stop_recording(now_ms)
    }

    fn capture_photo(&mut self) -> Result<PathBuf, exact_pkg_media::MediaError> {
        if self.destroyed {
            return Err(exact_pkg_media::MediaError::Destroyed);
        }
        self.seq += 1;
        let path = exact_pkg_media::native::create_unique_capture_file(
            &self.temp_dir,
            99,
            self.seq,
            "photo",
            "jpg",
            b"\xff\xd8\xff\xd9",
        )?;
        self.temp_files.push(path.clone());
        Ok(path)
    }

    fn temp_file_count(&self) -> usize {
        self.temp_files.len()
    }

    fn destroy(&mut self) -> usize {
        self.destroyed = true;
        self.capture.destroy();
        let files = std::mem::take(&mut self.temp_files);
        let n = files.len();
        for p in files {
            let _ = std::fs::remove_file(p);
        }
        n
    }

    fn is_destroyed(&self) -> bool {
        self.destroyed
    }
}
