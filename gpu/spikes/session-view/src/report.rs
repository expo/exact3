//! What a run measured, read from each frame's times and each drawable's
//! presented time (`MTLDrawable.presentedTime`, through the executor's record).
use crate::Gathered;
use std::collections::BTreeMap;
use std::fmt;

/// The median, 95th and 99th percentiles and the largest of some readings.
#[derive(Clone, Copy, Debug, Default)]
pub struct Quantiles {
    pub count: usize,
    pub median: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

impl Quantiles {
    pub fn of(mut values: Vec<f64>) -> Quantiles {
        values.sort_by(f64::total_cmp);
        let at = |p: f64| match values.len() {
            0 => f64::NAN,
            n => values[((n - 1) as f64 * p).round() as usize],
        };
        Quantiles {
            count: values.len(),
            median: at(0.5),
            p95: at(0.95),
            p99: at(0.99),
            max: at(1.0),
        }
    }
}

impl fmt::Display for Quantiles {
    /// In milliseconds, from seconds.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ms = |v: f64| v * 1e3;
        write!(
            f,
            "median {:.3}, p95 {:.3}, p99 {:.3}, max {:.3} ms (n {})",
            ms(self.median),
            ms(self.p95),
            ms(self.p99),
            ms(self.max),
            self.count
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub pacing: String,
    pub pixels: [u32; 2],
    /// Frames submitted in the measured window, and of them those whose
    /// drawable reported a presented time.
    pub frames: usize,
    pub shown: usize,
    /// Presents that found no drawable, and display updates that never came.
    pub skipped: usize,
    pub missed: usize,
    /// The time between updates, from their target presentation times: the
    /// display's period where the link paces, the layer's own cadence where
    /// `nextDrawable` does.
    pub period: f64,
    /// Between the target times of consecutive updates the frame thread took,
    /// and how many exceed one and a half periods: an update it did not take.
    pub updates: Quantiles,
    pub long_updates: usize,
    /// Between consecutive presented times, and how many exceed one and a half periods.
    pub intervals: Quantiles,
    pub long: usize,
    /// Presented time less the update's target presentation time.
    pub after_target: Quantiles,
    /// The update reaching its delegate to the frame thread taking it; the frame
    /// thread taking it to its submit returning; the thread's CPU time in that.
    pub handoff: Quantiles,
    pub frame_wall: Quantiles,
    pub frame_cpu: Quantiles,
    /// An input's stamp to the frame thread admitting it, and to the presented
    /// time of the frame that admitted it.
    pub stamp_to_admit: Quantiles,
    pub stamp_to_present: Quantiles,
    pub records: usize,
    /// Presented handlers that ran in the whole run, and of them those whose
    /// presented time was zero (the drawable was never shown) or unreadable.
    pub handlers: (usize, usize, usize),
}

impl Report {
    pub(crate) fn read(g: Gathered) -> Report {
        let presented: BTreeMap<u64, f64> = g
            .presented
            .iter()
            .filter_map(|p| Some((p.submission.0, p.shown.as_ref().ok()?.1)))
            .filter(|(_, time)| *time > 0.0)
            .collect();
        let (zero, unread) = g
            .presented
            .iter()
            .fold((0, 0), |(zero, unread), p| match &p.shown {
                Ok((_, time)) if *time <= 0.0 => (zero + 1, unread),
                Ok(_) => (zero, unread),
                Err(_) => (zero, unread + 1),
            });
        let handlers = (g.presented.len(), zero, unread);
        let shown: Vec<Option<f64>> = g
            .times
            .iter()
            .map(|t| presented.get(&t.id.0).copied())
            .collect();
        let times: Vec<f64> = shown.iter().flatten().copied().collect();
        let targets: Vec<f64> = g
            .times
            .windows(2)
            .map(|w| w[1].target - w[0].target)
            .collect();
        let period = Quantiles::of(targets.clone()).median;
        let long_updates = targets.iter().filter(|t| **t > 1.5 * period).count();
        let updates = Quantiles::of(targets);
        let intervals: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).collect();
        let long = intervals.iter().filter(|i| **i > 1.5 * period).count();
        let each =
            |f: &dyn Fn(&crate::FrameTime) -> f64| Quantiles::of(g.times.iter().map(f).collect());
        let after_target = g.times.iter().zip(&shown);
        let after_target = after_target
            .filter_map(|(t, s)| Some((*s)? - t.target))
            .collect();
        let admitted = |f: &dyn Fn(f64, usize) -> Option<f64>| {
            Quantiles::of(
                g.inputs
                    .iter()
                    .filter_map(|(stamp, at)| f(*stamp, *at))
                    .collect(),
            )
        };
        Report {
            pacing: g.pacing,
            pixels: g.pixels,
            frames: g.times.len(),
            shown: times.len(),
            skipped: g.skipped,
            missed: g.missed,
            period,
            updates,
            long_updates,
            intervals: Quantiles::of(intervals),
            long,
            after_target: Quantiles::of(after_target),
            handoff: each(&|t| t.began - t.arrived),
            frame_wall: each(&|t| t.done - t.began),
            frame_cpu: each(&|t| t.cpu),
            stamp_to_admit: admitted(&|stamp, at| Some(g.times[at].began - stamp)),
            stamp_to_present: admitted(&|stamp, at| Some(shown[at]? - stamp)),
            records: g.records,
            handlers,
        }
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [width, height] = self.pixels;
        writeln!(f, "layer {width} x {height} px, paced by {}", self.pacing)?;
        writeln!(
            f,
            "frames {}: {} with a presented time, {} presents skipped, {} updates missed; updates {:.3} ms apart ({:.2} a second)",
            self.frames,
            self.shown,
            self.skipped,
            self.missed,
            self.period * 1e3,
            1.0 / self.period
        )?;
        writeln!(
            f,
            "intervals between the updates' targets: {}; over 1.5 periods: {}",
            self.updates, self.long_updates
        )?;
        writeln!(
            f,
            "presentation intervals: {}; over 1.5 periods: {}",
            self.intervals, self.long
        )?;
        writeln!(f, "presented after its target: {}", self.after_target)?;
        writeln!(f, "update to frame thread: {}", self.handoff)?;
        writeln!(
            f,
            "frame thread, update taken to submit returned: {}",
            self.frame_wall
        )?;
        writeln!(f, "frame thread CPU in that: {}", self.frame_cpu)?;
        writeln!(
            f,
            "input stamp to admitted at a frame: {}",
            self.stamp_to_admit
        )?;
        writeln!(
            f,
            "input stamp to that frame's presented time: {}",
            self.stamp_to_present
        )?;
        let (ran, zero, unread) = self.handlers;
        writeln!(
            f,
            "presented handlers run, warm-up included: {ran}, of them {zero} with no presented time and {unread} unreadable"
        )?;
        write!(f, "records handed over: {}", self.records)
    }
}
