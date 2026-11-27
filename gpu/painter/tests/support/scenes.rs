use exact_gpu_painter::*;
const BLUE: Color = Color {
    r: 32,
    g: 95,
    b: 221,
    a: 255,
};
const ORANGE: Color = Color {
    r: 244,
    g: 130,
    b: 12,
    a: 230,
};
fn star() -> Path {
    let mut p = Path::new();
    p.move_to(30., 3.)
        .line_to(48., 53.)
        .line_to(4., 22.)
        .line_to(57., 20.)
        .line_to(13., 52.)
        .close();
    p
}
pub fn scenes() -> Vec<(&'static str, PaintList)> {
    let id = Transform::identity();
    let over = CompositeOp::SourceOver;
    let mut out = vec![];
    let mut p = PaintList::default();
    p.fill_rect(3., 4., 20., 27., BLUE);
    p.stroke_rect(
        [29., 7., 28., 23.],
        StrokeStyle {
            width: 4.,
            ..Default::default()
        },
        ORANGE,
    );
    p.fill_round_rect([3., 34., 24., 27.], [7., 3., 9., 6.], ORANGE);
    p.stroke_round_rect(
        [34., 37., 21., 20.],
        [5.; 4],
        StrokeStyle {
            width: 3.,
            ..Default::default()
        },
        BLUE,
    );
    out.push(("rectangles", p));
    for (name, rule) in [
        ("winding", FillRule::NonZero),
        ("even-odd", FillRule::EvenOdd),
    ] {
        let mut p = PaintList::default();
        p.fill(star(), rule, id, ORANGE, 1., over);
        p.fill(Path::rect(16., 14., 25., 33.), rule, id, BLUE, 0.56, over);
        out.push((name, p))
    }
    for (name, cap, join) in [
        ("butt-miter", LineCap::Butt, LineJoin::Miter),
        ("round", LineCap::Round, LineJoin::Round),
        ("square-bevel", LineCap::Square, LineJoin::Bevel),
    ] {
        let mut p = PaintList::default();
        let mut path = Path::new();
        path.move_to(3., 50.).line_to(10., 16.).line_to(16., 90.);
        p.stroke(
            path,
            StrokeStyle {
                width: 4.,
                cap,
                join,
                miter_limit: 4.,
            },
            Transform::scale(3., 0.5),
            BLUE,
            1.,
            over,
        );
        out.push((name, p))
    }
    let mut p = PaintList::default();
    p.save();
    p.clip_rect(7., 11., 45., 39.);
    p.clip(star(), FillRule::EvenOdd, id);
    p.fill_rect(0., 0., 64., 64., BLUE);
    p.restore();
    p.fill_rect(1., 1., 8., 13., ORANGE);
    out.push(("restored", p));
    for (name, op, empty, clipped) in [
        ("dest-out", CompositeOp::DestinationOut, false, true),
        ("copy", CompositeOp::Copy, false, false),
        ("empty-copy", CompositeOp::Copy, true, false),
        ("clipped-copy", CompositeOp::Copy, false, true),
        ("empty-clipped-copy", CompositeOp::Copy, true, true),
    ] {
        let mut p = PaintList::default();
        p.fill_rect(0., 0., 64., 64., BLUE);
        if clipped {
            p.clip_rect(12.5, 5.25, 32., 44.5);
            p.clip(star(), FillRule::NonZero, id)
        }
        let path = if empty {
            Path::new()
        } else {
            Path::rect(9.5, 2., 26., 38.5)
        };
        p.fill(path, FillRule::NonZero, id, ORANGE, 0.75, op);
        out.push((name, p))
    }
    let mut p = PaintList::default();
    p.fill_rect(0., 0., 64., 64., BLUE);
    let shape = star();
    p.clip(shape.clone(), FillRule::EvenOdd, id);
    p.fill(shape, FillRule::EvenOdd, id, ORANGE, 1., over);
    out.push(("coincident-edges", p));
    out
}
