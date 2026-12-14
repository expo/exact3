//! Offline deterministic audio mix facts for agent verification (LLP 1183.015 A3).
//!
//! Reads pre-clamp per-bus [`Level`] statistics, [`Span`] onset timing, DC offset,
//! and loop-seam deltas directly from [`Rendered`], catching mix overloads that
//! `Mixer::sum` clamps into `[-1, 1]`.

use crate::{BusId, Rendered};
use exact_game_core::math::ln;

/// Summary of what a deterministic [`Rendered`] audio window actually produced.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioFacts {
    pub rate: u32,
    pub frame_count: usize,
    pub duration_seconds: f32,
    /// Maximum pre-clamp master peak amplitude across all rendered ticks.
    pub peak_linear: f32,
    /// Pre-clamp master peak in dBFS (`-120.0` when silent).
    pub peak_dbfs: f32,
    /// Maximum per-tick pre-clamp master RMS amplitude.
    pub rms_linear: f32,
    /// Master RMS in dBFS (`-120.0` when silent).
    pub rms_dbfs: f32,
    /// Total samples exceeding `|1.0|` on the master bus before output clamping.
    pub clipped_samples: u64,
    /// True when every rendered master tick was below the mixer's silence floor.
    pub silent: bool,
    /// Mean signed sample value across rendered stereo output.
    pub dc_offset: f32,
    /// Maximum channel jump between the last stereo frame and the first stereo frame.
    pub loop_seam_delta: f32,
    /// Earliest sound onset sample observed in this render, if any.
    pub first_onset_sample: Option<u64>,
    pub dropped_voices: usize,
    pub late_commands: usize,
}

fn linear_to_dbfs(amplitude: f32) -> f32 {
    if amplitude <= 1e-6 {
        -120.0
    } else {
        // 20 * log10(a) = 20 * ln(a) / ln(10)
        20.0 * ln(amplitude) / std::f32::consts::LN_10
    }
}

impl AudioFacts {
    /// Extracts deterministic mix health metrics from a [`Rendered`] buffer.
    pub fn from_rendered(rendered: &Rendered) -> Self {
        let frame_count = rendered.samples.len() / 2;
        let duration_seconds = if rendered.rate > 0 {
            frame_count as f32 / rendered.rate as f32
        } else {
            0.0
        };

        let master_levels = rendered
            .levels
            .iter()
            .find(|(id, _)| *id == BusId::MASTER)
            .map(|(_, levels)| levels.as_slice())
            .unwrap_or(&[]);

        let mut peak_linear = 0.0_f32;
        let mut rms_linear = 0.0_f32;
        let mut clipped_samples = 0_u64;
        let mut silent = true;

        for level in master_levels {
            if level.peak > peak_linear {
                peak_linear = level.peak;
            }
            if level.rms > rms_linear {
                rms_linear = level.rms;
            }
            clipped_samples = clipped_samples.saturating_add(u64::from(level.clipped));
            if !level.silent {
                silent = false;
            }
        }
        if master_levels.is_empty() && !rendered.samples.is_empty() {
            for &s in &rendered.samples {
                let a = s.abs();
                if a > peak_linear {
                    peak_linear = a;
                }
            }
            silent = peak_linear <= 1.0 / 1_048_576.0;
        }

        let dc_offset = if rendered.samples.is_empty() {
            0.0
        } else {
            let sum: f64 = rendered.samples.iter().map(|&s| f64::from(s)).sum();
            (sum / rendered.samples.len() as f64) as f32
        };

        let loop_seam_delta = if frame_count >= 2 {
            let last = (frame_count - 1) * 2;
            let dl = (rendered.samples[last] - rendered.samples[0]).abs();
            let dr = (rendered.samples[last + 1] - rendered.samples[1]).abs();
            dl.max(dr)
        } else {
            0.0
        };

        let first_onset_sample = rendered.sounds.iter().map(|s| s.onset).min();

        Self {
            rate: rendered.rate,
            frame_count,
            duration_seconds,
            peak_linear,
            peak_dbfs: linear_to_dbfs(peak_linear),
            rms_linear,
            rms_dbfs: linear_to_dbfs(rms_linear),
            clipped_samples,
            silent,
            dc_offset,
            loop_seam_delta,
            first_onset_sample,
            dropped_voices: rendered.dropped.len(),
            late_commands: rendered.late.len(),
        }
    }

    /// Checks this facts snapshot against declarative expectations, returning every
    /// violated rule with measured values.
    pub fn check(&self, expect: &AudioExpect) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if expect.no_clipping && self.clipped_samples > 0 {
            errors.push(format!(
                "audio clipped {} samples pre-clamp (peak={:.3}, {:.1} dBFS)",
                self.clipped_samples, self.peak_linear, self.peak_dbfs
            ));
        }
        if expect.require_audible && self.silent {
            errors.push(format!(
                "audio mix was silent (peak={:.6}, {:.1} dBFS)",
                self.peak_linear, self.peak_dbfs
            ));
        }
        if let Some(max_seam) = expect.max_loop_seam {
            if self.loop_seam_delta > max_seam {
                errors.push(format!(
                    "loop seam discontinuity {:.4} exceeds max {:.4}",
                    self.loop_seam_delta, max_seam
                ));
            }
        }
        if let Some(max_dc) = expect.max_dc_offset {
            if self.dc_offset.abs() > max_dc {
                errors.push(format!(
                    "dc offset {:.4} exceeds max {:.4}",
                    self.dc_offset, max_dc
                ));
            }
        }
        if let Some(max_dropped) = expect.max_dropped_voices {
            if self.dropped_voices > max_dropped {
                errors.push(format!(
                    "dropped {} voices (max {})",
                    self.dropped_voices, max_dropped
                ));
            }
        }
        if let Some(max_late) = expect.max_late_commands {
            if self.late_commands > max_late {
                errors.push(format!(
                    "{} late audio commands (max {})",
                    self.late_commands, max_late
                ));
            }
        }
        if let Some((trigger_sample, max_latency)) = expect.max_onset_latency {
            match self.first_onset_sample {
                None => errors.push("expected an audible onset span, found none".into()),
                Some(onset) => {
                    let latency = onset.saturating_sub(trigger_sample);
                    if latency > max_latency {
                        errors.push(format!(
                            "onset latency {latency} samples exceeds max {max_latency}"
                        ));
                    }
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Declarative assertions for [`AudioFacts::check`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioExpect {
    pub no_clipping: bool,
    pub require_audible: bool,
    pub max_loop_seam: Option<f32>,
    pub max_dc_offset: Option<f32>,
    pub max_dropped_voices: Option<usize>,
    pub max_late_commands: Option<usize>,
    pub max_onset_latency: Option<(u64, u64)>,
}

impl AudioExpect {
    /// Strict defaults for normal game audio checks: audible, zero clipping,
    /// zero dropped voices, zero late commands.
    pub fn clean_audible() -> Self {
        Self {
            no_clipping: true,
            require_audible: true,
            max_loop_seam: None,
            max_dc_offset: Some(0.05),
            max_dropped_voices: Some(0),
            max_late_commands: Some(0),
            max_onset_latency: None,
        }
    }
}

#[cfg(test)]
mod tests;
