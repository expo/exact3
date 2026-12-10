//! Regression tests for SVG path derived geometry bounds, finite coordinates,
//! and non-recursive `SvgPaint::parse` (LLP 1241, LLP 1003.003 D2).

use exact_svg_parse::{parse_d, parse_d_whole, Path, Seg, SvgPaint};

fn coordinates(path: &Path) -> Vec<f32> {
    let mut all = Vec::new();
    for seg in &path.0 {
        match *seg {
            Seg::Move(x, y) | Seg::Line(x, y) => all.extend([x, y]),
            Seg::Cubic(x1, y1, x2, y2, x, y) => all.extend([x1, y1, x2, y2, x, y]),
            Seg::Close => {}
        }
    }
    all
}

fn close(actual: f64, expected: f64, eps: f64) {
    assert!(
        (actual - expected).abs() <= eps,
        "actual={actual} expected={expected} eps={eps}"
    );
}

#[test]
fn an_arc_scaled_too_far_draws_a_line() {
    for (d, end) in [
        ("M0 0 A1e-40 10 0 0 1 100 0", Seg::Line(100.0, 0.0)),
        ("M0 0 A10 1e-40 0 0 1 0 100", Seg::Line(0.0, 100.0)),
        ("M0 0 A1e-40 10 30 1 0 100 0", Seg::Line(100.0, 0.0)),
        ("M0 0 A1e-20 2e7 0 0 1 100 0", Seg::Line(100.0, 0.0)),
        ("M0 0 A0.000029 10 0 0 1 100 0", Seg::Line(100.0, 0.0)),
    ] {
        assert_eq!(parse_d(d).0, [Seg::Move(0.0, 0.0), end], "{d}");
    }
    // 10 * 50 / 0.00003 = 16,666,667 is inside ±2^24, so the half ellipse draws.
    let tall = parse_d("M0 0 A0.00003 10 0 0 1 100 0");
    assert_eq!(tall.0.len(), 3);
    let (_, top, _, _) = tall.bounds().unwrap();
    close(top as f64, -500.0 / 0.00003, 4.0);
    for d in [
        "M0 0 A1 1 0 0 1 40000000 0",
        "M0 0 A1 2 0 0 1 100000000 0",
        "M-1000000 -1000000 A1 14 45 0 1 1000000 1000000",
    ] {
        assert_eq!(parse_d(d).0.len(), 3, "{d}");
    }
}

#[test]
fn a_coordinate_f32_cannot_hold_ends_the_path_cleanly() {
    assert_eq!(parse_d("M5 5 L10 5 Z L x").0.len(), 3);
    for (d, kept) in [
        ("M3e38 0 l3e38 0 L1 1", 1),
        ("M3e38 0 Z l3e38 0", 2),
        ("M0 0 C0 0 -3e38 0 3e38 0 S1 1 2 2 L3 3", 2),
        ("M3e38 3e38 A3e38 3e38 0 1 1 3e38 2.9e38 L1 1", 1),
    ] {
        let path = parse_d(d);
        assert_eq!(path.0.len(), kept, "{d}: {path:?}");
        assert!(coordinates(&path).iter().all(|v| v.is_finite()), "{d}");
        assert!(parse_d_whole(d).is_none(), "{d}");
    }
    for d in [
        "M0 0 C0 0 3e38 0 3e38 0 S1 1 2 2",
        "M-3e38 0 Q3e38 0 0 0 T3e38 0",
    ] {
        let path = parse_d_whole(d).unwrap();
        assert_eq!(path.0.len(), 3, "{d}");
        assert!(coordinates(&path).iter().all(|v| v.is_finite()), "{d}");
    }
}

#[test]
fn repeated_url_svg_paint_does_not_recurse() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let repeated = "url(#a)".repeat(50_000);
            assert_eq!(SvgPaint::parse(&repeated), None);
            assert_eq!(SvgPaint::parse("url(#a) url(#b)"), None);
            assert_eq!(
                SvgPaint::parse("url(#a) none"),
                Some(SvgPaint::Url("a".into()))
            );
            assert_eq!(
                SvgPaint::parse("url(#a) #ff0000"),
                Some(SvgPaint::Url("a".into()))
            );
        })
        .unwrap()
        .join()
        .unwrap();
}
