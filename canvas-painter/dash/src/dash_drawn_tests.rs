//! Dashed strokes drawn whole, from a recorded list to the outlines the
//! painter fills.
use exact_canvas::{
    geom::Matrix,
    list::{Op, Writer},
};
use exact_canvas_painter::{CanvasError, Context};
use exact_gpu_painter::{PainterCommand, PathVerb, Point};

type Seq<'a> = [(Op, &'a [f64])];

fn draw(seq: &Seq<'_>) -> Result<Vec<Vec<Point>>, CanvasError> {
    let mut w = Writer::new();
    for &(op, operands) in seq {
        w.op(op, operands);
    }
    translated(&[w.finish()])
}

/// The outlines the adapter makes of recorded lists.
fn translated(lists: &[Vec<u8>]) -> Result<Vec<Vec<Point>>, CanvasError> {
    let lists: Vec<&[u8]> = lists.iter().map(|l| &l[..]).collect();
    let list = Context::new([64; 2])?
        .with_dashes(crate::DASHES)
        .translate(&lists)?;
    let mut contours: Vec<Vec<Point>> = vec![];
    for command in &list.0 {
        let PainterCommand::Draw { path, .. } = command else {
            continue;
        };
        for verb in path.verbs() {
            match *verb {
                PathVerb::Move(p) => contours.push(vec![p]),
                PathVerb::Line(p) => contours.last_mut().expect("a move first").push(p),
                _ => {}
            }
        }
    }
    Ok(contours)
}

/// Whether the outlines cover `p` by the nonzero rule.
fn covers(drawn: &[Vec<Point>], [x, y]: [f64; 2]) -> bool {
    let mut winding = 0;
    for contour in drawn {
        for (i, a) in contour.iter().enumerate() {
            let b = contour[(i + 1) % contour.len()];
            let (a, b) = (a.map(f64::from), b.map(f64::from));
            if (a[1] <= y) != (b[1] <= y) {
                let side = (b[0] - a[0]) * (y - a[1]) - (x - a[0]) * (b[1] - a[1]);
                winding += if side > 0. { 1 } else { -1 };
            }
        }
    }
    winding != 0
}

/// A closed path through `corners`, its first side cut into `pieces`
/// collinear segments.
fn closed(corners: &[[f64; 2]], pieces: usize) -> Vec<(Op, [f64; 2])> {
    let mut out = vec![(Op::MoveTo, corners[0])];
    for pair in corners.windows(2) {
        let n = if out.len() == 1 { pieces } else { 1 };
        for i in 1..=n {
            let k = i as f64 / n as f64;
            out.push((
                Op::LineTo,
                [0, 1].map(|c| pair[0][c] + (pair[1][c] - pair[0][c]) * k),
            ));
        }
    }
    out
}

fn stroke(dash: &[f64], width: f64, path: &[(Op, [f64; 2])]) -> Vec<Vec<Point>> {
    let width = [width];
    let mut seq: Vec<(Op, &[f64])> = vec![(Op::LineWidth, &width), (Op::LineDash, dash)];
    seq.extend(path.iter().map(|(op, p)| (*op, &p[..])));
    seq.push((Op::ClosePath, &[]));
    seq.push((Op::Stroke, &[]));
    draw(&seq).expect("drawn")
}

/// A pattern that leaves a gap at a closed subpath's seam leaves it,
/// however many collinear points the subpath has and however large its
/// coordinates. Every length here is exact: the last dash ends five units
/// short of the seam, along the closing side, and the first begins at the
/// seam. A snap that grew with the point count filled the gap and joined
/// the two.
#[test]
fn seeded_a_gap_at_the_seam_stays_open_under_many_collinear_points() {
    let far = 1_000_000.;
    // Perimeters 800 and 1,200, a whole number of periods.
    let quad = [[far, 0.], [far + 300., 0.], [far + 300., 100.], [far, 100.]];
    let triangle = [[far, 0.], [far + 300., 0.], [far + 300., 400.]];
    for pieces in [1, 30, 300] {
        for corners in [&quad[..], &triangle[..]] {
            let drawn = stroke(&[5., 5.], 4., &closed(corners, pieces));
            // A point of the closing side, by its distance from the seam.
            let last = corners[corners.len() - 1];
            let reach = (last[0] - far).hypot(last[1]);
            let at = |d: f64| [far + (last[0] - far) * d / reach, last[1] * d / reach];
            let name = format!("{pieces} pieces, {} corners", corners.len());
            assert!(covers(&drawn, at(7.5)), "{name}: the last dash");
            assert!(!covers(&drawn, at(2.5)), "{name}: the gap");
        }
    }
    // A seam the lengths reach is joined all the same.
    let reaching = [5., 5., 790., 1e5];
    let joined = stroke(&reaching, 4., &closed(&quad, 30));
    assert!(covers(&joined, [far, 2.5]) && covers(&joined, [far - 1.5, -1.5]));
}

/// A quadrilateral authored under `m` by four calls and stroked under it by
/// one dash that holds it, through the recorder: its outlines.
fn quadrilateral(m: Matrix, corners: [[f64; 2]; 4]) -> Vec<Vec<Point>> {
    let [a, b, c, d, e, f] = m.operands();
    let [p, q, r, s] = corners.map(|[x, y]| format!("{x} {y}"));
    let program =
        format!("T {a} {b} {c} {d} {e} {f}; W 8; D 4096 8; M {p}; L {q}; L {r}; L {s}; Z; S");
    translated(&crate::seam_tests::record(&program)).expect("drawn")
}

/// The family's five matrices, each after its translation.
fn matrices() -> [(&'static str, Matrix); 5] {
    let (s, c) = 0.35f64.sin_cos();
    let at = |a, b, c, d| Matrix::new(a, b, c, d, 32., 32.);
    [
        ("identity", Matrix::IDENTITY),
        ("uniform", at(1.25, 0., 0., 1.25)),
        ("nonuniform", at(1.3, 0., 0., 0.7)),
        ("rotation", at(c, s, -s, c)),
        ("skew", at(1., 0.25, -0.2, 1.)),
    ]
}

/// Only a rectangle along the axes takes the rectangle's corner at its
/// seam. One dash holds each of these paths. The rectangle is its open
/// outline and the corner, whose miter fills the square outside the seam;
/// a quadrilateral whose first side rises by one unit in the last place, by
/// 1/512 or by a pixel is the open outline alone, its two ends at the seam
/// and nothing outside them.
#[test]
fn seeded_only_an_exact_rectangle_takes_the_seams_corner() {
    let rise = [
        ("a unit in the last place", f64::from(f32::EPSILON) * 16.),
        ("1/512", 1. / 512.),
        ("a pixel", 1.),
    ];
    for (name, m) in matrices() {
        // Inside the miter of the corner at (16, 16), outside both ends.
        let corner = <[f64; 2]>::from(m.apply(13., 13.));
        let quad = |dy: f64| {
            let drawn = quadrilateral(m, [[16., 16.], [1040., 16. + dy], [1040., 80.], [16., 80.]]);
            let side = <[f64; 2]>::from(m.apply(500., 16. + dy * 484. / 1024.));
            assert!(covers(&drawn, side), "{name}: the first side");
            covers(&drawn, corner)
        };
        assert!(quad(0.), "{name}: a rectangle");
        for (by, dy) in rise {
            assert!(!quad(dy), "{name}: slanted by {by}");
            assert!(!quad(-dy), "{name}: slanted by -{by}");
        }
    }
}

fn stroke_rect(dash: &[f64], r: [f64; 4]) -> Result<Vec<Vec<Point>>, CanvasError> {
    draw(&[
        (Op::LineWidth, &[2.]),
        (Op::LineDash, dash),
        (Op::StrokeRect, &r),
    ])
}

/// One stroke takes at most 262,144 transitions, its rectangle's corner
/// among them: 262,142 round this perimeter and 31 more in the corner are
/// refused, where the corner once had an allowance of its own.
#[test]
fn seeded_a_rectangles_corner_shares_the_strokes_transitions() {
    assert_eq!(
        stroke_rect(&[1., 1.], [16., 16., 65536., 65535.25])
            .map(|drawn| drawn.len())
            .unwrap_err(),
        CanvasError::Unsupported("setLineDash stroke complexity")
    );
    // Thirty-two units less of perimeter leaves room for the corner.
    let drawn = stroke_rect(&[1., 1.], [16., 16., 65536., 65519.25]).expect("within the limit");
    assert!(drawn.len() > 131_000, "{}", drawn.len());
}

/// Work no draw may do unpaid: 10,000 closed triangles of perimeter 12, each
/// ending exactly on the first dash of a 65,536-entry pattern whose other
/// entries are zero, then a million-unit line the pattern cannot dash.
fn triangles_and_a_line() -> Result<Vec<Vec<Point>>, CanvasError> {
    let mut pattern = vec![0.; 65_536];
    pattern[0] = 12.;
    let mut seq: Vec<(Op, &[f64])> = vec![(Op::LineDash, &pattern)];
    for _ in 0..10_000 {
        seq.extend([
            (Op::MoveTo, &[0., 0.][..]),
            (Op::LineTo, &[3., 0.]),
            (Op::LineTo, &[3., 4.]),
            (Op::ClosePath, &[]),
        ]);
    }
    seq.extend([
        (Op::MoveTo, &[0., 16.][..]),
        (Op::LineTo, &[1_000_000., 16.]),
        (Op::Stroke, &[]),
    ]);
    draw(&seq)
}

#[test]
fn seeded_trailing_zero_entries_are_not_read_for_each_subpath() {
    assert_eq!(
        triangles_and_a_line().map(|drawn| drawn.len()).unwrap_err(),
        CanvasError::Unsupported("setLineDash stroke complexity")
    );
}

/// Round dots of a huge width along a long line are refused by name, as a
/// recording that would exhaust memory.
#[test]
fn seeded_dots_that_would_exhaust_memory_are_refused_by_name() {
    let dots = [
        (Op::LineCap, &[1.][..]),
        (Op::LineWidth, &[1e12]),
        (Op::LineDash, &[0., 1.]),
        (Op::MoveTo, &[0., 0.]),
        (Op::LineTo, &[100_000., 0.]),
        (Op::Stroke, &[]),
    ];
    assert_eq!(
        draw(&dots).map(|drawn| drawn.len()).unwrap_err(),
        CanvasError::Exhausted("a dashed stroke outline")
    );
}

/// Every outline a list draws, as its points print.
fn outlines(seq: &Seq<'_>) -> String {
    format!("{:?}", draw(seq).expect("drawn"))
}

/// `strokeRect` as the adapter traces it: from the corner of least x and y,
/// clockwise, whatever the signs of its sides, which is where a dash pattern
/// begins; and with one side zero, the closed subpath of its two corners,
/// dashed there and back with joins and no caps. This compares two painter
/// lists, a `strokeRect` and the stated path, and no bitmap. That the
/// browser draws a flat `strokeRect` so is the gallery's to say: the dash
/// family's controls `flat-stroke-rect` and `tall-stroke-rect` set the
/// painter's pixels beside the browser's.
#[test]
fn seeded_a_stroked_rectangle_starts_at_its_least_corner_and_closes_when_flat() {
    let width = (Op::LineWidth, &[6.][..]);
    let stroke_rect = |dash: [f64; 2], r: [f64; 4]| {
        outlines(&[width, (Op::LineDash, &dash), (Op::StrokeRect, &r)])
    };
    let path = |dash: [f64; 2], lines: &[(Op, &[f64])]| {
        let mut seq = vec![width, (Op::LineDash, &dash[..])];
        seq.extend_from_slice(lines);
        seq.push((Op::Stroke, &[]));
        outlines(&seq)
    };
    let dash = [30., 25.];
    let least = stroke_rect(dash, [10., 12., 40., 30.]);
    assert_eq!(stroke_rect(dash, [50., 12., -40., 30.]), least);
    assert_eq!(stroke_rect(dash, [10., 42., 40., -30.]), least);
    assert_eq!(stroke_rect(dash, [50., 42., -40., -30.]), least);
    // The author's corner and direction, as the same lines in a path keep.
    let authored = path(
        dash,
        &[
            (Op::MoveTo, &[50., 12.]),
            (Op::LineTo, &[10., 12.]),
            (Op::LineTo, &[10., 42.]),
            (Op::LineTo, &[50., 42.]),
            (Op::ClosePath, &[]),
        ],
    );
    assert_ne!(least, authored);
    let dash = [7., 4.];
    let line = [(Op::MoveTo, &[10., 20.][..]), (Op::LineTo, &[50., 20.])];
    let closed = path(dash, &[line[0], line[1], (Op::ClosePath, &[])]);
    assert_eq!(stroke_rect(dash, [10., 20., 40., 0.]), closed);
    assert_eq!(stroke_rect(dash, [50., 20., -40., 0.]), closed);
    // The open line, with its caps and its dashes laid once.
    assert_ne!(closed, path(dash, &line));
}

/// A stroke held from before a translation is not the stroke after it: the
/// browser takes its path through the change, and at 2^26 both ends of a
/// unit line round to one point, which no dash covers. The first stroke is
/// the one outline drawn, with or without a shadow, whose cut was always
/// made again. Seed: a held outline that does not answer to the
/// translation, drawn a second time over its own empty shadow.
#[test]
fn seeded_a_stroke_held_across_a_translation_is_cut_again() {
    for (shadow, outlines) in [("", 1), ("H 0 20; ", 2)] {
        let program = format!("{shadow}D 4 4; W 2; M 8 8; L 9 8; S; t 67108864 0; S");
        let drawn = translated(&crate::seam_tests::record(&program)).unwrap();
        assert_eq!(drawn.len(), outlines, "{program}: {drawn:?}");
    }
}
