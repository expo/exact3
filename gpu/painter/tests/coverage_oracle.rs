use exact_gpu_painter::*;
#[test]
fn integer_rectangle_has_only_solid_spans() {
    let mask = rasterize(
        &Path::rect(3., 5., 512., 512.),
        FillRule::NonZero,
        Transform::identity(),
        520,
        520,
    );
    assert!(!mask.spans.is_empty());
    assert!(mask.spans.iter().all(|span| span.bytes.is_empty()));
    assert_eq!(mask.coverage(3, 5), 255);
    assert_eq!(mask.coverage(3, 4), 0);
}
#[path = "support/area.rs"]
mod area;
use area::*;
#[test]
fn flattened_polygons_match_f64_winding_area() {
    let mut hole = Path::rect(2., 2., 24., 25.);
    hole.move_to(7., 7.)
        .line_to(7., 22.)
        .line_to(20., 22.)
        .line_to(20., 7.)
        .close();
    let mut curves = Path::new();
    curves
        .move_to(2., 2.)
        .quad_to(30., 1., 26., 16.)
        .cubic_to(22., 35., -3., 21., 2., 2.);
    let id = Transform::identity();
    let mut maxima = (0, 0);
    let mut pixels = 0;
    for (p, t) in [
        (Path::rect(2.25, 3.7, 22.9, 20.), id),
        (
            Path::rect(-8., -6., 16., 12.),
            Transform::translate(16., 16.).multiply(Transform::rotate(0.61)),
        ),
        (polygon(&[[2.1, 1.8], [31.2, 4.7], [9.3, 29.6]]), id),
        (Path::round_rect(1., 1., 29., 25., [14., 20., 3., 9.]), id),
        (
            polygon(&[[1., 1.], [28., 3.], [8., 9.], [19., 27.], [1., 29.]]),
            id,
        ),
        (hole, id),
        (star(32.), id),
        (curves, id),
    ] {
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let m = rasterize(&p, rule, t, 32, 32);
            let (a, b) = check(&p, t, rule, &m, 32).unwrap();
            maxima = (maxima.0.max(a), maxima.1.max(b));
            pixels += 1024;
            assert!(m.spans.windows(2).all(|s|s[0].y<s[1].y || (s[0].y==s[1].y && s[0].x+s[0].width<=s[1].x)));
        }
    }
    eprintln!("polygon pixels {pixels}, max single/multiple edge error {maxima:?}");
}
// Oriented area from the ellipse center to (x,y), in unit-circle coordinates.
fn quadrant(x: f64, y: f64) -> f64 {
    let (a, b) = (x.abs().min(1.), y.abs().min(1.));
    let split = a.min((1. - b * b).sqrt());
    let integral = |v: f64| (v * (1. - v * v).sqrt() + v.asin()) * 0.5;
    x.signum() * y.signum() * (b * split + integral(a) - integral(split))
}
#[test]
fn circles_and_ellipses_match_closed_form_pixel_area() {
    let mut max = 0;
    let mut pixels = 0;
    for (rx, ry) in [(13.5, 13.5), (22.75, 8.25), (5.5, 20.25)] {
        let (cx, cy) = (29.25, 28.6);
        let path = Path::round_rect(-1., -1., 2., 2., [1.; 4]);
        let m = rasterize(
            &path,
            FillRule::NonZero,
            Transform::translate(cx as f32, cy as f32)
                .multiply(Transform::scale(rx as f32, ry as f32)),
            60,
            60,
        );
        let f = |x: f64, y: f64| quadrant((x - cx) / rx, (y - cy) / ry) * rx * ry;
        for y in 0..60 {
            for x in 0..60 {
                let (u, v) = (x as f64, y as f64);
                let area = f(u + 1., v + 1.) - f(u + 1., v) - f(u, v + 1.) + f(u, v);
                let diff = m.coverage(x, y).abs_diff((area * 255.).round() as u8);
                max = max.max(diff);
                pixels += 1;
                assert!(diff <= 16, "({x},{y}): {diff}")
            }
        }
    }
    eprintln!("ellipse pixels {pixels}, max error {max}");
}
#[test]
fn sparse_coverage_follows_edges() {
    for kind in 0..3 {
        let measure = |n: u32| {
            let s = n as f32;
            let p = match kind {
                0 => Path::rect(0., 0., s, s),
                1 => Path::round_rect(0., 0., s, s, [s / 2.; 4]),
                _ => star(s),
            };
            let start = std::time::Instant::now();
            let mask = rasterize(&p, FillRule::EvenOdd, Transform::identity(), n, n);
            eprintln!(
                "shape {kind} at {n}: {:?} in {:?}",
                mask.stats,
                start.elapsed()
            );
            mask
        };
        let (a, b) = (measure(64), measure(512));
        assert!(cost_law(&a, &b, kind == 0))
    }
}

#[test]
fn translation_to_coordinate_limit_preserves_strip_coverage() {
    let mut p = Path::new();
    p.move_to(0.25, 0.5)
        .line_to(30.75, 13.875)
        .line_to(1.125, 29.375)
        .close();
    let delta = (1 << 20) - 32;
    let m = rasterize(&p, FillRule::NonZero, Transform::identity(), 32, 32);
    let far = rasterize(
        &p,
        FillRule::NonZero,
        Transform::translate(delta as f32, delta as f32),
        1 << 20,
        1 << 20,
    );
    for y in 0..32 {
        for x in 0..32 {
            assert_eq!(m.coverage(x, y), far.coverage(x + delta, y + delta))
        }
    }
}

#[test]
fn radii_share_one_scale_and_reflect_with_negative_sides() {
    let p = Path::round_rect(20., 14., -12., -8., [12., 4., 4., 4.]);
    let expected = Path::round_rect(20., 14., -12., -8., [6., 2., 2., 2.]);
    let shape = |p: &Path| rasterize(p, FillRule::NonZero, Transform::identity(), 24, 20);
    let (a, b) = (shape(&p), shape(&expected));
    for y in 0..20 {
        for x in 0..24 {
            assert_eq!(a.coverage(x, y), b.coverage(x, y))
        }
    }
    assert_eq!(a.coverage(19, 13), 0);
    assert_eq!(a.coverage(14, 9), 255);
}
