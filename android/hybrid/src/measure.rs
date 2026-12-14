//! Android Tier-1 styled text measurement trait, session-local cache, and fallback double (`P12`).
use exact_engine_api::{Measurement, Metrics, StyledPlatform};
use exact_scene::text::{AxisOffer, ResolvedStyle};
use std::cell::RefCell;
use std::collections::HashMap;

/// Maximum cached styled text measurement entries per session.
const MEASURE_CACHE_CAP: usize = 4096;

/// Platform text measurer passed from Android (or a hostless test double).
pub trait AndroidMeasure: 'static {
    fn measure(
        &self,
        text: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        tabular_nums: bool,
        max_width: f32,
    ) -> Metrics;

    /// Extended measurement including `font_family` stack ordinal and `italic` flag.
    /// Defaults to delegating to [`AndroidMeasure::measure`] for hostless doubles.
    #[allow(clippy::too_many_arguments)]
    fn measure_styled(
        &self,
        text: &str,
        font_size: f32,
        font_weight: u16,
        _font_family: u16,
        _italic: bool,
        line_height: f32,
        tabular_nums: bool,
        max_width: f32,
    ) -> Metrics {
        self.measure(
            text,
            font_size,
            font_weight,
            line_height,
            tabular_nums,
            max_width,
        )
    }

    /// The on-device measurer uses every run. Hostless adapters keep their single-style fallback.
    fn measure_paragraph(
        &self,
        text: &str,
        style: ResolvedStyle,
        _runs: &[u8],
        max_width: f32,
    ) -> Metrics {
        self.measure_styled(
            text,
            style.font_size,
            style.font_weight,
            style.font_family,
            style.font_style as u8 != 0,
            style.line_height.unwrap_or(0.0),
            style.font_variant_numeric & 1 != 0,
            max_width,
        )
    }
}

/// Deterministic fallback measurer for hostless unit tests.
pub struct FixedMeasure;

impl AndroidMeasure for FixedMeasure {
    fn measure(
        &self,
        text: &str,
        font_size: f32,
        _font_weight: u16,
        line_height: f32,
        _tabular_nums: bool,
        max_width: f32,
    ) -> Metrics {
        let natural = text.chars().count() as f32 * font_size * 0.55;
        let line_h = if line_height > 0.0 {
            line_height
        } else {
            font_size * 1.25
        };
        if max_width.is_finite() && max_width > 0.0 && natural > max_width {
            let lines = (natural / max_width).ceil().max(1.0);
            Metrics {
                width: max_width,
                height: lines * line_h,
                baseline: font_size,
            }
        } else {
            Metrics {
                width: if max_width.is_finite() {
                    natural.min(max_width.max(0.0))
                } else {
                    natural
                },
                height: line_h,
                baseline: font_size,
            }
        }
    }
}

#[derive(Hash, PartialEq, Eq)]
struct MeasureKey {
    text: String,
    #[cfg(any(feature = "inline-text", not(exact_native)))]
    runs: Vec<u8>,
    size_bits: u32,
    weight: u16,
    family: u16,
    italic: bool,
    line_bits: u32,
    tabular: bool,
    width_bits: u32,
}

pub(crate) struct CachedMeasure<M: AndroidMeasure> {
    inner: M,
    cache: RefCell<HashMap<MeasureKey, Metrics>>,
}

impl<M: AndroidMeasure> CachedMeasure<M> {
    pub(crate) fn new(inner: M) -> Self {
        Self {
            inner,
            cache: RefCell::new(HashMap::with_capacity(512)),
        }
    }
}

impl<M: AndroidMeasure> StyledPlatform for CachedMeasure<M> {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let mut runs = Vec::new();
        let (combined, style) =
            if cfg!(any(feature = "inline-text", not(exact_native))) && r.runs.len() > 1 {
                let mut combined = String::new();
                let mut end = 0u32;
                for run in r.runs {
                    combined.push_str(&run.text);
                    // Android spans index UTF-16 code units. The same bytes key the cache
                    // and reach TextMeasurer, so changing a later run invalidates the measure.
                    end += run.text.encode_utf16().count() as u32;
                    let style = run.style;
                    runs.extend_from_slice(&end.to_le_bytes());
                    runs.extend_from_slice(&style.font_size.to_le_bytes());
                    runs.extend_from_slice(&style.font_weight.to_le_bytes());
                    runs.extend_from_slice(&style.font_family.to_le_bytes());
                    runs.push(style.font_style as u8);
                    runs.push(style.font_variant_numeric & 1);
                }
                (combined, r.paragraph.strut)
            } else {
                r.runs.first().map_or_else(
                    || (String::new(), r.paragraph.strut),
                    |run| (run.text.to_string(), run.style),
                )
            };
        let max_width = match r.width {
            AxisOffer::Definite(w) => w,
            AxisOffer::MinContent => 0.0,
            AxisOffer::MaxContent => f32::INFINITY,
        };
        let key = MeasureKey {
            text: combined,
            #[cfg(any(feature = "inline-text", not(exact_native)))]
            runs,
            size_bits: style.font_size.to_bits(),
            weight: style.font_weight,
            family: style.font_family,
            italic: style.font_style as u8 != 0,
            line_bits: style.line_height.unwrap_or(0.0).to_bits(),
            tabular: style.font_variant_numeric & 1 != 0,
            width_bits: max_width.to_bits(),
        };
        if let Some(&cached) = self.cache.borrow().get(&key) {
            return cached;
        }
        #[cfg(any(feature = "inline-text", not(exact_native)))]
        let runs = key.runs.as_slice();
        #[cfg(all(not(feature = "inline-text"), exact_native))]
        let runs = runs.as_slice();
        let metrics = self
            .inner
            .measure_paragraph(&key.text, style, runs, max_width);
        let mut map = self.cache.borrow_mut();
        if map.len() >= MEASURE_CACHE_CAP {
            map.clear();
        }
        map.insert(key, metrics);
        metrics
    }
}
