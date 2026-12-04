//! Development-only reading observer outside `World` (LLP 1183.014 N14).
//!
//! Records each individual tick's execution duration and, at named ticks, the
//! deterministic world state hash. In non-development release builds, the
//! observer is compiled out to zero overhead (P9).

/// One observed simulation tick sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TickSample {
    pub tick: u64,
    pub duration_ns: u64,
    pub hash: Option<u64>,
}

/// Callback invoked per tick in development/reading builds.
pub struct ReadingObserver {
    #[cfg(any(debug_assertions, exact_game_development))]
    hash_ticks: Vec<u64>,
    #[cfg(any(debug_assertions, exact_game_development))]
    callback: Box<dyn FnMut(TickSample)>,
}

impl ReadingObserver {
    /// Creates an observer that times every tick and hashes the world on each
    /// tick listed in `hash_ticks`.
    #[cfg(any(debug_assertions, exact_game_development))]
    pub fn new(mut hash_ticks: Vec<u64>, callback: impl FnMut(TickSample) + 'static) -> Self {
        hash_ticks.sort_unstable();
        hash_ticks.dedup();
        Self {
            hash_ticks,
            callback: Box::new(callback),
        }
    }

    /// No-op constructor in shipping release builds (LLP 1183.014 N14, P9).
    #[cfg(not(any(debug_assertions, exact_game_development)))]
    pub fn new(_hash_ticks: Vec<u64>, _callback: impl FnMut(TickSample) + 'static) -> Self {
        Self {}
    }

    #[cfg(any(debug_assertions, exact_game_development))]
    #[inline]
    pub(crate) fn wants_hash(&self, tick: u64) -> bool {
        self.hash_ticks.binary_search(&tick).is_ok()
    }

    #[cfg(any(debug_assertions, exact_game_development))]
    #[inline]
    pub(crate) fn record(&mut self, sample: TickSample) {
        (self.callback)(sample);
    }
}
