//! The C boundary carries each resolved run and the paragraph strut.
use exact_apple_session::PlatformStyledMeasure;
use exact_engine_api::{Measurement, Metrics, StyledPlatform};
use exact_scene::{MeasureParagraph, MeasureRun};
use exact_schema::{AxisOffer, Paragraph, TextRun, TextStyle};
use std::{borrow::Cow, slice};
unsafe extern "C" fn capture(
    runs: *const MeasureRun,
    count: usize,
    paragraph: *const MeasureParagraph,
    bytes: *const u8,
    len: usize,
    width: f32,
    out: *mut Metrics,
) {
    let runs = slice::from_raw_parts(runs, count);
    let bytes = slice::from_raw_parts(bytes, len);
    let text =
        |r: &MeasureRun| &bytes[r.text_offset as usize..(r.text_offset + r.text_count) as usize];
    let good = count == 2
        && text(&runs[0]) == b"small"
        && text(&runs[1]) == b"large"
        && runs[0].style.size == 12.
        && runs[1].style.size == 28.
        && runs[1].style.weight == 700
        && runs[1].style.spacing == 2.
        && runs[1].style.line_height_set == 1
        && runs[1].style.line_height == 35.
        && (*paragraph).strut.size == 17.
        && width == f32::NEG_INFINITY;
    *out = Metrics {
        width: if good { 93. } else { f32::NAN },
        height: 34.,
        baseline: 24.,
    };
}
#[test]
fn every_run_reaches_the_c_callback() {
    let base = TextStyle::initial();
    let runs = [
        TextRun {
            text: Cow::Borrowed("small"),
            style: TextStyle {
                font_size: 12.,
                ..base
            },
            inline: None,
            edges: Default::default(),
        },
        TextRun {
            text: Cow::Borrowed("large"),
            style: TextStyle {
                font_size: 28.,
                font_weight: 700,
                letter_spacing: 2.,
                line_height: Some(35.),
                ..base
            },
            inline: None,
            edges: Default::default(),
        },
    ];
    let mut paragraph = Paragraph::initial(base);
    paragraph.strut.font_size = 17.;
    let request = Measurement {
        runs: &runs,
        paragraph,
        width: AxisOffer::MinContent,
        height: AxisOffer::MaxContent,
        exclusions: &[],
        atoms: Default::default(),
    };
    assert_eq!(
        PlatformStyledMeasure(capture).measure(&request),
        Metrics {
            width: 93.,
            height: 34.,
            baseline: 24.
        }
    );
}
