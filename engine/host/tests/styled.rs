//! The real host adapter must lend every run and paragraph unchanged.
use exact_engine_api::{Measurement, Metrics, StyledPlatform};
use exact_engine_host::StyledMeasure;
use exact_kernel::{AxisOffer, FromStyleRows as _, TextMeasureRequest, TextMeasurer, TextRun};
use std::{borrow::Cow, cell::Cell, rc::Rc};
struct Platform(Cell<bool>);
impl StyledPlatform for Platform {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        assert_eq!(
            r.runs
                .iter()
                .map(|r| (r.text.as_ref(), r.style.font_size, r.style.font_weight))
                .collect::<Vec<_>>(),
            [("small", 12., 400), ("large", 28., 700)]
        );
        assert_eq!(r.paragraph.strut.font_size, 17.);
        assert_eq!(r.width, AxisOffer::MinContent);
        self.0.set(true);
        Metrics {
            width: 93.,
            height: 34.,
            baseline: 24.,
        }
    }
}
#[test]
fn ordered_resolved_runs_reach_the_platform() {
    let base = exact_kernel::TextStyle::from_style(&Default::default());
    let runs = [
        TextRun {
            text: Cow::Borrowed("small"),
            style: exact_kernel::TextStyle {
                font_size: 12.,
                ..base
            },
            inline: None,
            edges: Default::default(),
        },
        TextRun {
            text: Cow::Borrowed("large"),
            style: exact_kernel::TextStyle {
                font_size: 28.,
                font_weight: 700,
                ..base
            },
            inline: None,
            edges: Default::default(),
        },
    ];
    let mut paragraph = exact_kernel::text::Paragraph::from_style(&Default::default());
    paragraph.strut.font_size = 17.;
    let request = TextMeasureRequest {
        runs: &runs,
        paragraph,
        width: AxisOffer::MinContent,
        height: AxisOffer::MaxContent,
        exclusions: &[],
        atoms: Default::default(),
    };
    let platform = Rc::new(Platform(Cell::new(false)));
    let result = StyledMeasure(platform.clone()).measure(&request);
    assert!(platform.0.get());
    assert_eq!(
        (result.width, result.height, result.first_baseline),
        (93., 34., Some(24.))
    );
}
