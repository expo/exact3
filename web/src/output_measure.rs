//! Parallel deduplicated Brotli-11 artifact measurement and raw-only dev mode (`LLP 1243.001` D1).

use crate::diagnostic::{refusal, IO};
use exact_diag::Diagnostic;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Explicit artifact compression measurement policy (`P13`: no hidden default).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    /// Measure exact quality-11 / window-22 Brotli byte counts for every distinct artifact.
    ExactBrotli,
    /// Skip Brotli compression (dev builds); omit `"brotli"` from measured file entries.
    RawOnly,
}

/// Measure exact quality-11 / window-22 Brotli sizes across distinct `(revision, bytes)` blobs
/// in parallel using scoped worker threads (largest-first scheduling, capped at 8 threads).
pub(crate) fn measure_brotli_parallel(
    blobs: Vec<(String, &[u8])>,
) -> Result<(BTreeMap<String, usize>, usize), Box<Diagnostic>> {
    if blobs.is_empty() {
        return Ok((BTreeMap::new(), 0));
    }
    let total_bytes: usize = blobs.iter().map(|(_, b)| b.len()).sum();
    if blobs.len() == 1 {
        let (rev, bytes) = blobs.into_iter().next().unwrap();
        let size = brotli_bytes(bytes)?;
        let mut out = BTreeMap::new();
        out.insert(rev, size);
        return Ok((out, total_bytes));
    }
    let mut work = blobs;
    // Longest-job-first scheduling bounds tail latency by the largest single artifact.
    work.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    let threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .min(8)
        .min(work.len());
    if threads <= 1 {
        let mut out = BTreeMap::new();
        for (rev, bytes) in work {
            out.insert(rev, brotli_bytes(bytes)?);
        }
        return Ok((out, total_bytes));
    }
    let next = AtomicUsize::new(0);
    let results: Mutex<Result<BTreeMap<String, usize>, Box<Diagnostic>>> =
        Mutex::new(Ok(BTreeMap::new()));
    let work_ref = &work;
    let next_ref = &next;
    let results_ref = &results;
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(move || {
                let mut local = Vec::new();
                loop {
                    let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                    let Some((rev, bytes)) = work_ref.get(idx) else {
                        break;
                    };
                    match brotli_bytes(bytes) {
                        Ok(size) => local.push((rev.clone(), size)),
                        Err(err) => {
                            if let Ok(mut guard) = results_ref.lock() {
                                if guard.is_ok() {
                                    *guard = Err(err);
                                }
                            }
                            return;
                        }
                    }
                }
                if let Ok(mut guard) = results_ref.lock() {
                    if let Ok(map) = guard.as_mut() {
                        for (rev, size) in local {
                            map.insert(rev, size);
                        }
                    }
                }
            });
        }
    });
    let map = results
        .into_inner()
        .expect("brotli worker mutex poisoned")?;
    Ok((map, total_bytes))
}

/// Count the quality-11 / window-22 Brotli encoded stream without retaining a second copy.
pub(crate) fn brotli_bytes(bytes: &[u8]) -> Result<usize, Box<Diagnostic>> {
    let encoder = brotlic::BrotliEncoderOptions::new()
        .quality(brotlic::Quality::best())
        .window_size(brotlic::WindowSize::new(22).expect("22 is a valid Brotli window"))
        .build()
        .map_err(|e| {
            refusal(
                IO,
                format!("Cannot configure Brotli: {e}"),
                "Use Brotli quality 11 and window 22",
            )
        })?;
    let mut encoder = brotlic::CompressorReader::with_encoder(encoder, bytes);
    std::io::copy(&mut encoder, &mut std::io::sink())
        .map(|count| count as usize)
        .map_err(|e| {
            refusal(
                IO,
                format!("Cannot measure Brotli output: {e}"),
                "Retry the build with readable artifact bytes",
            )
            .into()
        })
}
