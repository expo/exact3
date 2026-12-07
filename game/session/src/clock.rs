//! The clock: how many ticks are due at a time, the phase to draw at, and rest.
use crate::Seed;
use std::time::Duration;

const SECOND: u64 = 1_000_000_000;
/// The largest phase below one; one itself would draw the later tick as settled.
const BELOW_ONE: f32 = 1.0 - f32::EPSILON / 2.0;

/// Counts ticks against time. Time is kept as nanoseconds times the rate, so a
/// tick is exactly one second of it and nothing is lost to rounding; what is owed
/// stays below `cap + 1` seconds of it, so 64 bits hold it.
///
/// It plays the time since its last reading. A reading adds at most `cap` ticks'
/// time, so after a stall `cap` ticks run and the fraction owed before it is kept.
/// A reading earlier than the last adds nothing. After `stop` (rest, suspension, a
/// change of clock) the next reading starts from then: time away is not played
/// (LLP 1183.000 F8). A held run reads no clock: its script runs the ticks.
#[derive(Clone, Debug, Default)]
pub struct Clock {
    hz: u32,
    cap: u64,
    /// The last reading, in nanoseconds.
    last: Option<u64>,
    owed: u64,
    resting: bool,
    /// The current tick was already presented before the clock stopped at rest.
    settled: bool,
    /// A seeded failure; a release build ignores it.
    #[doc(hidden)]
    pub seed: Option<Seed>,
}

impl Clock {
    /// A live clock at `hz` ticks a second that runs at most `cap` ticks a reading.
    pub fn live(hz: u32, cap: u64) -> Clock {
        assert!(
            hz > 0 && cap > 0,
            "a clock needs a rate and a cap; fix: give both above zero"
        );
        Clock {
            hz,
            cap,
            ..Clock::default()
        }
    }

    /// The session's clock for a world of `hz` ticks a second, which the core
    /// registers above zero, capped at [`crate::CAP`].
    pub(crate) fn rated(hz: u32) -> Clock {
        Clock {
            hz: hz.max(1),
            cap: crate::CAP,
            ..Clock::default()
        }
    }

    fn seeded(&self, _seed: Seed) -> bool {
        #[cfg(debug_assertions)]
        return self.seed == Some(_seed);
        #[cfg(not(debug_assertions))]
        false
    }

    /// The ticks due at `now` nanoseconds from any fixed start and the phase between
    /// the last two ticks to draw at, in `0..1`. A reading ends a rest.
    #[inline]
    pub fn due(&mut self, now: u64) -> (u64, f32) {
        self.reading(now)
    }

    fn reading(&mut self, now: u64) -> (u64, f32) {
        self.resting = false;
        // A clock with no rate is the default before a world is made: nothing is due.
        if self.hz == 0 {
            return (0, 0.0);
        }
        let last = *self.last.get_or_insert(now);
        let nanos = now.saturating_sub(last);
        self.last = Some(match self.seeded(Seed::ReadsGoBack) {
            true => now,
            false => now.max(last),
        });
        let most = self.cap.min(u64::MAX / SECOND) * SECOND;
        let hz = u64::from(self.hz);
        let bounded = nanos.min(most).min(u64::MAX / hz);
        #[cfg(debug_assertions)]
        let bounded = [bounded, nanos][usize::from(self.seeded(Seed::SumOverflows))];
        let added = bounded * hz;
        let sum = self.seeded(Seed::CapsTheSum);
        self.owed = match sum {
            true => (self.owed.saturating_add(added)).min(most.saturating_add(SECOND - 1)),
            false => {
                let added = added.min(most).min(u64::MAX - self.owed);
                self.owed + added
            }
        };
        let mut ticks = 0;
        while ticks < self.cap && self.owed >= SECOND {
            self.owed -= SECOND;
            ticks += 1;
        }
        let phase = (self.owed as f64 * 1e-9) as f32;
        (ticks, [phase.min(BELOW_ONE), phase][usize::from(sum)])
    }

    /// The time from the last reading until the next tick is due.
    pub fn until_next(&self) -> Duration {
        let hz = u64::from(self.hz.max(1));
        Duration::from_nanos((SECOND - self.owed.min(SECOND)).div_ceil(hz))
    }

    /// The simulation rate in ticks a second.
    pub fn hz(&self) -> u32 {
        self.hz
    }

    /// The time one tick takes.
    pub fn period(&self) -> Duration {
        Duration::from_nanos(SECOND / u64::from(self.hz.max(1)))
    }

    /// The time until the next reading is not played: the next reading starts then.
    pub fn stop(&mut self) {
        (self.last, self.owed) = (None, 0);
    }

    /// Rests when nothing is `moving`: the clock stops until a reading, and the
    /// host asks for no callback until an event. Returns whether it rests.
    pub fn rest(&mut self, moving: bool) -> bool {
        if !moving && !self.seeded(Seed::RestKeepsTime) {
            self.stop();
        }
        self.resting = !moving;
        self.settled |= self.resting;
        self.resting
    }

    pub(crate) fn unsettled(&mut self) {
        self.settled = false;
    }

    pub(crate) fn presentation_phase(&self, phase: f32) -> f32 {
        if self.settled {
            return 1.0;
        }
        phase
    }

    /// Whether the clock rests, since a `rest` that found nothing moving.
    pub fn resting(&self) -> bool {
        self.resting
    }
}
