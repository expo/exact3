use super::{MeasureParagraph, MeasureRun, Measurement, Metrics, StyledMeasure};
use exact_schema::{OverflowWrap, WhiteSpace};
use exact_textflow::{Options, Prepared};

pub(super) fn advance(
    measure: StyledMeasure,
    runs: &[MeasureRun],
    paragraph: &MeasureParagraph,
    bytes: &[u8],
) -> f32 {
    let mut metrics = Metrics {
        width: f32::NAN,
        height: f32::NAN,
        baseline: f32::NAN,
    };
    // Each run borrows a UTF-8 range in the current call's arena.
    unsafe {
        measure(
            runs.as_ptr(),
            runs.len(),
            paragraph,
            bytes.as_ptr(),
            bytes.len(),
            f32::INFINITY,
            &mut metrics,
        );
    }
    metrics.width
}

pub(super) fn width(
    request: &Measurement<'_>,
    runs: &[MeasureRun],
    bytes: &[u8],
    mut shape: impl FnMut(&[MeasureRun], &[u8]) -> f32,
) -> f32 {
    let white_space = match request.paragraph.white_space {
        WhiteSpace::Normal => exact_textflow::WhiteSpace::Normal,
        WhiteSpace::PreWrap => exact_textflow::WhiteSpace::PreWrap,
        WhiteSpace::Nowrap => exact_textflow::WhiteSpace::Nowrap,
        WhiteSpace::PreLine => exact_textflow::WhiteSpace::PreLine,
        WhiteSpace::Pre => exact_textflow::WhiteSpace::Pre,
    };
    if !white_space.wraps() {
        return f32::INFINITY;
    }
    let mut text = String::new();
    let mut spans = Vec::with_capacity(runs.len());
    for (input, run) in request.runs.iter().zip(runs) {
        if !input.text.is_empty() {
            let start = text.len();
            text.push_str(&input.text);
            spans.push((start, text.len(), run));
        }
    }
    let hyphen_advance = if text.contains('\u{ad}') {
        let mut hyphen = bytes.to_vec();
        hyphen.push(b'-');
        shape(
            &[MeasureRun {
                text_offset: bytes
                    .len()
                    .try_into()
                    .expect("measurement arena exceeds u32"),
                text_count: 1,
                ..runs[0]
            }],
            &hyphen,
        )
    } else {
        0.
    };
    let mut invalid = false;
    let mut parts = Vec::new();
    let mut advance = |range: std::ops::Range<usize>| {
        parts.clear();
        let first = spans.partition_point(|&(_, end, _)| end <= range.start);
        for &(start, end, run) in &spans[first..] {
            if start >= range.end {
                break;
            }
            let lo = range.start.max(start);
            let hi = range.end.min(end);
            parts.push(MeasureRun {
                text_offset: run.text_offset + (lo - start) as u32,
                text_count: (hi - lo) as u32,
                ..*run
            });
        }
        let advance = shape(&parts, bytes);
        invalid |= !advance.is_finite() || advance < 0.;
        advance
    };
    let wrap = if request.paragraph.overflow_wrap == OverflowWrap::Anywhere {
        exact_textflow::OverflowWrap::Anywhere
    } else {
        exact_textflow::OverflowWrap::Normal
    };
    let width = Prepared::new(
        &text,
        Options {
            white_space,
            overflow_wrap: wrap,
            hyphen_advance,
        },
        &mut advance,
    )
    .min_content_width();
    if invalid || !hyphen_advance.is_finite() || hyphen_advance < 0. {
        f32::NAN
    } else {
        width
    }
}

#[cfg(test)]
#[path = "min_content_tests.rs"]
mod tests;
