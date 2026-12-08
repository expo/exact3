use crate::{Level, Refusal, ViewFacts};

/// Quantized internal session render scale (LLP 1226.000 D1).
///
/// Scales only the internal session render extent while keeping the host's
/// physical surface extent (`World::view`), logical points (`ViewFacts::points`),
/// safe-area insets, and `WorldAnchor` screen coordinates invariant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RenderScale {
    /// 50% per axis (25% internal pixel count).
    Min,
    /// 65% per axis.
    Low,
    /// 75% per axis.
    Medium,
    /// 85% per axis.
    High,
    /// 100% native surface resolution (identity fast path).
    #[default]
    Full,
}

impl RenderScale {
    /// Linear per-axis scale factor in `(0.0, 1.0]`.
    pub const fn factor(self) -> f32 {
        match self {
            Self::Min => 0.50,
            Self::Low => 0.65,
            Self::Medium => 0.75,
            Self::High => 0.85,
            Self::Full => 1.0,
        }
    }

    /// Maps a finite factor in `(0.0, 1.0]` to the nearest quantized preset
    /// without exceeding `1.0`. Refuses non-finite, zero, negative, or `> 1.0` factors.
    pub fn from_factor(factor: f32) -> Result<Self, Refusal> {
        if !factor.is_finite() || factor <= 0.0 || factor > 1.0 {
            return Err(Refusal(
                "supply a finite render scale factor in (0.0, 1.0]".into(),
            ));
        }
        Ok(if factor >= 0.925 {
            Self::Full
        } else if factor >= 0.80 {
            Self::High
        } else if factor >= 0.70 {
            Self::Medium
        } else if factor >= 0.575 {
            Self::Low
        } else {
            Self::Min
        })
    }

    /// Thermal pressure preset mapping (LLP 1226.000 D1 / LLP 1226.002 D2).
    pub const fn from_thermal(thermal: Level) -> Self {
        match thermal {
            Level::Nominal => Self::Full,
            Level::Fair => Self::High,
            Level::Serious => Self::Medium,
            Level::Critical => Self::Min,
        }
    }

    /// Computes scaled internal session [`ViewFacts`] and its exact pixel extent
    /// from the physical surface `facts`.
    pub fn scale_view_facts(self, facts: ViewFacts) -> Result<(ViewFacts, [u32; 2]), Refusal> {
        let surface = facts.pixels()?;
        if self == Self::Full {
            return Ok((facts, surface));
        }
        let mut internal_scale = (facts.scale * self.factor()).min(facts.scale);
        let min_dim = facts.points[0].min(facts.points[1]);
        let min_valid_scale = 1.0 / min_dim;
        if internal_scale < min_valid_scale {
            internal_scale = min_valid_scale.min(facts.scale);
        }
        let scaled = ViewFacts {
            points: facts.points,
            scale: internal_scale,
            safe: facts.safe,
        };
        let mut pixels = scaled.pixels()?;
        if pixels[0] > surface[0] || pixels[1] > surface[1] {
            return Ok((facts, surface));
        }
        if (surface[0] >= 2 && pixels[0] < 2) || (surface[1] >= 2 && pixels[1] < 2) {
            let floor_scale = (2.0 / min_dim).min(facts.scale);
            let raised = ViewFacts {
                points: facts.points,
                scale: floor_scale,
                safe: facts.safe,
            };
            pixels = raised.pixels()?;
            if pixels[0] <= surface[0] && pixels[1] <= surface[1] {
                return Ok((raised, pixels));
            }
            return Ok((facts, surface));
        }
        Ok((scaled, pixels))
    }
}

/// Maximum queued haptic cues buffered before the host main thread drains them (LLP 1226.002 D3).
pub const MAX_PENDING_HAPTICS: usize = 32;

/// Haptic cue kind constants shared by Apple (`ExactWorldHaptic::kind`) and Android (`ExactWorldSurface`).
pub const HAPTIC_IMPACT_LIGHT: u8 = 0;
pub const HAPTIC_IMPACT_MEDIUM: u8 = 1;
pub const HAPTIC_IMPACT_HEAVY: u8 = 2;
pub const HAPTIC_SELECTION: u8 = 3;
pub const HAPTIC_NOTIFY_SUCCESS: u8 = 4;
pub const HAPTIC_NOTIFY_WARNING: u8 = 5;
pub const HAPTIC_NOTIFY_ERROR: u8 = 6;

/// Canonical cross-host haptic cue emitted by a hosted game world (LLP 1226.002 D3, P11).
///
/// Layout matches `ExactWorldHaptic` in `apple/world/include/exact_world.h` and is drained
/// over JNI by Android's `ExactWorldSurface` into `HapticFeedbackConstants` / `VibrationEffect`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldHaptic {
    pub kind: u8,
    pub intensity: f32,
    pub sharpness: f32,
}

impl WorldHaptic {
    pub const fn new(kind: u8, intensity: f32, sharpness: f32) -> Self {
        Self {
            kind,
            intensity,
            sharpness,
        }
    }
}

/// Shared host pressure-to-frame-rate cap (LLP 1226.002 D2, P11).
///
/// Maps the worst of memory and thermal pressure onto the host's rate ceiling:
/// - `Nominal | Fair` -> `ceiling_hz`
/// - `Serious` -> `min(ceiling_hz, 30)`
/// - `Critical` -> `min(ceiling_hz, 15)`
pub fn pressure_max_hz(
    memory: Level,
    thermal: Level,
    ceiling_hz: std::num::NonZeroU32,
) -> std::num::NonZeroU32 {
    let cap = match memory.max(thermal) {
        Level::Nominal | Level::Fair => ceiling_hz.get(),
        Level::Serious => ceiling_hz.get().min(30),
        Level::Critical => ceiling_hz.get().min(15),
    };
    std::num::NonZeroU32::new(cap).unwrap_or(ceiling_hz)
}

/// Opens a GPU device by requesting `required | optional` first and falling back
/// cleanly to `required` when optional capabilities (such as `TEXTURE_COMPRESSION_ASTC`)
/// are unavailable on the live adapter (LLP 1226.001 D1, LLP 1183.008.011 Z3).
pub fn negotiate_capabilities<D, E>(
    required: exact_gpu_device::Capabilities,
    optional: exact_gpu_device::Capabilities,
    mut open: impl FnMut(exact_gpu_device::Capabilities) -> Result<D, E>,
) -> Result<(D, exact_gpu_device::Capabilities), E> {
    let combined = required | optional;
    if combined != required {
        if let Ok(device) = open(combined) {
            return Ok((device, combined));
        }
    }
    let device = open(required)?;
    Ok((device, required))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_max_hz_shares_one_table_across_ceilings() {
        let hz = |n| std::num::NonZeroU32::new(n).unwrap();
        assert_eq!(
            pressure_max_hz(Level::Nominal, Level::Nominal, hz(120)).get(),
            120
        );
        assert_eq!(
            pressure_max_hz(Level::Fair, Level::Nominal, hz(120)).get(),
            120
        );
        assert_eq!(
            pressure_max_hz(Level::Nominal, Level::Serious, hz(120)).get(),
            30
        );
        assert_eq!(
            pressure_max_hz(Level::Critical, Level::Fair, hz(120)).get(),
            15
        );

        assert_eq!(
            pressure_max_hz(Level::Nominal, Level::Fair, hz(60)).get(),
            60
        );
        assert_eq!(
            pressure_max_hz(Level::Serious, Level::Nominal, hz(60)).get(),
            30
        );
        assert_eq!(
            pressure_max_hz(Level::Nominal, Level::Critical, hz(60)).get(),
            15
        );

        // Ceiling below 15 Hz is never raised.
        assert_eq!(
            pressure_max_hz(Level::Critical, Level::Critical, hz(10)).get(),
            10
        );
    }
}
