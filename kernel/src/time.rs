//! Live HTML time presentations and their English fallback. @ref LLP 1126 D6
use crate::{AxisOffer, PropId, TextMeasureRequest, TextMeasurer, TextMetrics, TextRun};

pub use exact_style_api::css::time::*;

/// Grow an intrinsic text offer to the widest reserved candidate; the
/// candidate is never painted or used as the paragraph's line-break source.
pub(crate) fn reserve(
    arena: &crate::arena::NodeArena,
    slot: u32,
    m: &mut dyn TextMeasurer,
    metrics: &mut TextMetrics,
) {
    if arena.is_inline_run(slot) {
        return;
    }
    let Some(values) = arena.props(slot).str(PropId::TextReservation) else {
        return;
    };
    let mut actual = Vec::new();
    arena.text_runs(slot, &mut actual);
    let style = actual.first().map_or_else(
        || crate::TextStyle::from_style(arena.style(slot)),
        |run| run.style,
    );
    for value in values.lines() {
        let shown = arena.reservation_text(slot, value);
        let runs = [TextRun {
            text: shown,
            style,
            edges: Default::default(),
            inline: None,
        }];
        let request = TextMeasureRequest {
            atoms: arena.markup_atoms(slot),
            runs: &runs,
            paragraph: arena.paragraph(slot),
            width: AxisOffer::MaxContent,
            height: AxisOffer::MaxContent,
            exclusions: &[],
        };
        let Some(candidate) = m.measure_reservation(&request) else {
            continue;
        };
        metrics.width = metrics.width.max(candidate.width);
        metrics.height = metrics.height.max(candidate.height);
        metrics.pending |= candidate.pending;
    }
}
