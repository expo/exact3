use exact_layout::*;
use exact_layout_block::BlockFrame;
use exact_layout_shapes::{free_inline_segments, PlacedShape, ShapeOutside, WrapFlow};
use exact_text::lines::BalancePolicy;

fn bands(
    rects: &[ExclusionRect],
    origin: LayoutPoint,
    top: LayoutUnit,
    bottom: LayoutUnit,
    width: LayoutUnit,
) -> Vec<(LayoutUnit, LayoutUnit)> {
    let shapes: Vec<_> = rects
        .iter()
        .map(|e| {
            let mut s = PlacedShape::new(ShapeOutside::Inset {
                rect: e.rect,
                radii: [LayoutSize::default(); 4],
            });
            s.origin = LayoutPoint {
                x: LayoutUnit::ZERO - origin.x,
                y: LayoutUnit::ZERO - origin.y,
            };
            s.wrap_flow = if e.side == FloatSide::Left {
                WrapFlow::End
            } else {
                WrapFlow::Start
            };
            s
        })
        .collect();
    free_inline_segments(width, top, bottom, &shapes)
}
fn balance() -> BalancePolicy {
    BalancePolicy {
        select: exact_text_balance::select,
        max_lines: 6,
    }
}
pub fn register(r: &mut SolverRegistry) {
    r.shapes = |_, k| {
        Ok(Box::new(
            BlockFrame::new(k).with_inline_policies(Some(bands), None),
        ))
    };
    r.balance = |_, k| {
        Ok(Box::new(
            BlockFrame::new(k).with_inline_policies(None, Some(balance())),
        ))
    };
    r.block = |_, k| {
        Ok(Box::new(
            BlockFrame::new(k).with_inline_policies(Some(bands), Some(balance())),
        ))
    };
}
