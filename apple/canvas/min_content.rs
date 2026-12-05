use super::{MeasureParagraph, MeasureRun, Measurement, Metrics, StyledMeasure};
use exact_style_api::OverflowWrap;
use exact_style_api::WhiteSpace;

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

fn wraps(white_space: WhiteSpace) -> bool {
    !matches!(white_space, WhiteSpace::Nowrap | WhiteSpace::Pre)
}

fn preserves(white_space: WhiteSpace) -> bool {
    matches!(white_space, WhiteSpace::PreWrap | WhiteSpace::Pre)
}

fn is_break_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{200b}')
}

pub(super) fn width(
    request: &Measurement<'_>,
    runs: &[MeasureRun],
    bytes: &[u8],
    mut shape: impl FnMut(&[MeasureRun], &[u8]) -> f32,
) -> f32 {
    let white_space = request.paragraph.white_space;
    if !wraps(white_space) {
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
        return 0.;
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
    let mut width: f32 = 0.;
    if request.paragraph.overflow_wrap == OverflowWrap::Anywhere {
        let bounds = exact_text::grapheme::boundaries(&text);
        for pair in bounds.windows(2) {
            let (lo, hi) = (pair[0], pair[1]);
            if lo < hi
                && !text[lo..hi]
                    .chars()
                    .all(|ch| is_break_space(ch) || ch == '\u{ad}')
            {
                width = width.max(advance(lo..hi));
            }
        }
    } else {
        let preserve = preserves(white_space);
        let mut start = 0;
        for end in exact_text::linebreak::boundaries(&text) {
            if end <= start {
                continue;
            }
            let raw = &text[start..end];
            let lead = if preserve {
                0
            } else {
                raw.len() - raw.trim_start_matches(is_break_space).len()
            };
            let trimmed_end = raw.trim_end_matches(is_break_space).len();
            if lead < trimmed_end {
                let slice = &raw[lead..trimmed_end];
                let (core_len, hyphen) = match slice.strip_suffix('\u{ad}') {
                    Some(prefix) => (prefix.len(), hyphen_advance),
                    None => (slice.len(), 0.),
                };
                if core_len > 0 {
                    let lo = start + lead;
                    width = width.max(advance(lo..lo + core_len) + hyphen);
                }
            }
            start = end;
        }
    }
    if invalid || !hyphen_advance.is_finite() || hyphen_advance < 0. {
        f32::NAN
    } else {
        width
    }
}

#[cfg(test)]
#[path = "min_content_tests.rs"]
mod tests;
