use exact_layout_shapes::*;
use exact_layout_unit::LayoutUnit;

fn px(n: i32) -> LayoutUnit {
    LayoutUnit::from_raw(n * 64)
}

fn circle(margin: i32) -> PlacedShape {
    PlacedShape {
        shape: ShapeOutside::Circle {
            cx: px(20),
            cy: px(20),
            r: px(5),
        },
        shape_margin: px(margin),
        origin: Default::default(),
        wrap_flow: WrapFlow::Both,
    }
}

#[test]
fn shape_margin_expands_the_circle() {
    let query = |shape| free_inline_segments(px(40), px(20), px(21), &[shape]);
    let expected = vec![(px(0), px(12)), (px(28), px(40))];
    assert_eq!(query(circle(3)), expected);
    assert_ne!(query(circle(0)), expected, "seed drops the margin");
}

use exact_layout_unit::{LayoutPoint, LayoutRect, LayoutSize};

fn point(x: i32, y: i32) -> LayoutPoint {
    LayoutPoint { x: px(x), y: px(y) }
}

fn free(shape: PlacedShape, top: i32, bottom: i32) -> Vec<(LayoutUnit, LayoutUnit)> {
    free_inline_segments(px(40), px(top), px(bottom), &[shape])
}

fn spans(expected: &[(i32, i32)]) -> Vec<(LayoutUnit, LayoutUnit)> {
    expected.iter().map(|&(a, b)| (px(a), px(b))).collect()
}

#[test]
fn circle_and_ellipse_project_the_widest_chord_over_the_band() {
    assert_eq!(free(circle(0), 16, 17), spans(&[(0, 16), (24, 40)]));
    assert_eq!(free(circle(0), 23, 24), spans(&[(0, 16), (24, 40)]));
    assert_eq!(
        free(circle(0), 22, 25),
        vec![
            (px(0), LayoutUnit::from_raw(986)),
            (LayoutUnit::from_raw(1574), px(40)),
        ]
    );
    assert_eq!(free(circle(0), 25, 30), spans(&[(0, 40)]));
    let ellipse = PlacedShape::new(ShapeOutside::Ellipse {
        cx: px(20),
        cy: px(20),
        rx: px(10),
        ry: px(5),
    });
    assert_eq!(free(ellipse.clone(), 18, 21), spans(&[(0, 10), (30, 40)]));
    assert_eq!(free(ellipse.clone(), 23, 24), spans(&[(0, 12), (28, 40)]));
    assert_eq!(free(ellipse, 24, 25), spans(&[(0, 14), (26, 40)]));
}

#[test]
fn rounded_inset_projects_the_corners_and_middle() {
    let inset = PlacedShape::new(ShapeOutside::Inset {
        rect: LayoutRect {
            x: px(10),
            y: px(10),
            width: px(20),
            height: px(20),
        },
        radii: [LayoutSize {
            width: px(5),
            height: px(5),
        }; 4],
    });
    assert_eq!(free(inset.clone(), 10, 11), spans(&[(0, 12), (28, 40)]));
    assert_eq!(free(inset.clone(), 14, 15), spans(&[(0, 10), (30, 40)]));
    assert_eq!(free(inset.clone(), 20, 21), spans(&[(0, 10), (30, 40)]));
    assert_eq!(free(inset.clone(), 29, 30), spans(&[(0, 12), (28, 40)]));
    assert_eq!(next_band_y(px(10), &[inset]), Some(px(15)));
}

#[test]
fn polygon_projects_concavity_and_sloped_edges() {
    let fork = PlacedShape::new(ShapeOutside::Polygon {
        points: [
            (5, 5),
            (30, 5),
            (30, 25),
            (25, 25),
            (25, 10),
            (10, 10),
            (10, 25),
            (5, 25),
        ]
        .map(|(x, y)| point(x, y))
        .into(),
        even_odd: false,
    });
    assert_eq!(
        free(fork.clone(), 15, 20),
        spans(&[(0, 5), (10, 25), (30, 40)])
    );
    assert_eq!(free(fork.clone(), 9, 20), spans(&[(0, 5), (30, 40)]));
    let mut expanded = fork;
    expanded.shape_margin = px(2);
    assert_eq!(free(expanded, 15, 20), spans(&[(0, 3), (12, 23), (32, 40)]));
    let triangle = PlacedShape::new(ShapeOutside::Polygon {
        points: vec![point(20, 10), point(30, 20), point(10, 20)],
        even_odd: true,
    });
    assert_eq!(free(triangle, 11, 14), spans(&[(0, 16), (24, 40)]));
}

#[test]
fn fill_rules_distinguish_a_double_traced_polygon() {
    let square = [point(10, 10), point(20, 10), point(20, 20), point(10, 20)];
    let fill = |even_odd| {
        PlacedShape::new(ShapeOutside::Polygon {
            points: square.into_iter().chain(square).collect(),
            even_odd,
        })
    };
    assert_eq!(free(fill(true), 12, 14), spans(&[(0, 40)]));
    assert_eq!(free(fill(false), 12, 14), spans(&[(0, 10), (20, 40)]));
}

#[test]
fn alpha_mask_uses_strict_threshold_runs_and_origin() {
    let mut mask = PlacedShape::new(ShapeOutside::AlphaMask {
        width: 5,
        height: 3,
        threshold: 127,
        data: vec![0, 128, 255, 0, 127, 0, 0, 200, 0, 255, 0, 0, 0, 0, 0],
    });
    mask.origin = point(2, 10);
    assert_eq!(free(mask.clone(), 10, 11), spans(&[(0, 3), (5, 40)]));
    assert_eq!(
        free(mask.clone(), 11, 12),
        spans(&[(0, 4), (5, 6), (7, 40)])
    );
    assert_eq!(
        free(mask.clone(), 10, 12),
        spans(&[(0, 3), (5, 6), (7, 40)])
    );
    assert_eq!(free(mask.clone(), 12, 13), spans(&[(0, 40)]));
    assert_eq!(next_band_y(px(11), &[mask.clone()]), Some(px(12)));
    assert_eq!(next_band_y(px(12), &[mask]), None);
}

#[test]
fn overlapping_shapes_clip_and_union_with_wrap_flow() {
    let left = circle(0);
    let mut right = circle(0);
    right.origin = point(7, 0);
    assert_eq!(
        free_inline_segments(px(40), px(20), px(21), &[right.clone(), left.clone()]),
        spans(&[(0, 15), (32, 40)])
    );
    right.wrap_flow = WrapFlow::Start;
    assert_eq!(
        free_inline_segments(px(40), px(20), px(21), &[right.clone(), left]),
        spans(&[(0, 15)])
    );
    right.wrap_flow = WrapFlow::End;
    assert_eq!(free(right.clone(), 20, 21), spans(&[(32, 40)]));
    right.wrap_flow = WrapFlow::Clear;
    assert!(free(right.clone(), 20, 21).is_empty());
    assert_eq!(next_band_y(px(20), &[right]), Some(px(25)));
    assert_eq!(next_band_y(px(28), &[circle(3)]), None);
}
