use super::{MeasureParagraph, MeasureRun, Measurement, Metrics, StyledMeasure};
use exact_schema::{OverflowWrap, WhiteSpace};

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
    let ws = request.paragraph.white_space;
    if matches!(ws, WhiteSpace::Nowrap | WhiteSpace::Pre) {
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
    if text.is_empty() {
        return 0.0;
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
        0.0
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
        let adv = shape(&parts, bytes);
        invalid |= !adv.is_finite() || adv < 0.0;
        adv
    };

    let preserve = matches!(ws, WhiteSpace::PreWrap | WhiteSpace::Pre);
    let forced = |c: char| {
        matches!(
            ws,
            WhiteSpace::PreWrap | WhiteSpace::PreLine | WhiteSpace::Pre
        ) && c == '\n'
    };
    let is_ws = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r');

    let mut max: f32 = 0.0;
    if request.paragraph.overflow_wrap == OverflowWrap::Anywhere {
        let bounds = exact_text::grapheme::boundaries(&text);
        for pair in bounds.windows(2) {
            let range = pair[0]..pair[1];
            let slice = &text[range.clone()];
            if slice.is_empty() || slice.chars().all(is_ws) || slice.chars().all(forced) {
                continue;
            }
            let adv = advance(range);
            if adv.is_finite() && adv > max {
                max = adv;
            }
        }
    } else {
        let mut start = 0usize;
        for end in exact_text::linebreak::boundaries(&text) {
            if end <= start {
                continue;
            }
            let segment = &text[start..end];
            let hard = segment.chars().next_back().is_some_and(forced);
            let without_break = segment.trim_end_matches(forced);
            let without_space = without_break.trim_end_matches(is_ws);
            let hyphen = without_break.ends_with('\u{ad}') && !hard && end < text.len();
            let content = without_space.trim_end_matches(['\u{ad}', '\u{200b}']);
            let content = if preserve {
                content
            } else {
                content.trim_start_matches(is_ws)
            };
            let content_start = if preserve {
                start
            } else {
                start + without_space.len() - without_space.trim_start_matches(is_ws).len()
            };
            let content_end = content_start + content.len();
            let seg_w = if content.is_empty() {
                0.0
            } else {
                advance(content_start..content_end)
            };
            let total = seg_w + if hyphen { hyphen_advance } else { 0.0 };
            if total.is_finite() && total > max {
                max = total;
            }
            start = end;
        }
    }
    if invalid || !hyphen_advance.is_finite() || hyphen_advance < 0.0 {
        f32::NAN
    } else {
        max
    }
}

#[cfg(test)]
#[path = "min_content_tests.rs"]
mod tests;
