use super::*;

impl Measured {
    /// One straight subpath through `points`.
    pub(crate) fn polyline(points: &[Point], closed: bool) -> Self {
        let meter = &mut Meter::unlimited();
        let mut m = Self::default();
        for w in points.windows(2) {
            m.push(
                [w[0], w[1], w[1], w[1]],
                Piece::Line([w[0], w[1]]),
                FLAT,
                meter,
            )
            .unwrap();
        }
        if closed && let (Some(&a), Some(&b)) = (points.last(), points.first()) {
            m.push([a, b, b, b], Piece::Line([a, b]), FLAT, meter)
                .unwrap();
            m.closed = true;
        }
        m
    }
}

/// A cubic's arc length from `a` to `b` in binary64: five-point
/// Gauss–Legendre on the speed, halved until the halves agree.
fn reference_length(c: [[f64; 2]; 4], a: f64, b: f64) -> f64 {
    let speed = |t: f64| {
        let s = 1. - t;
        let k = [3. * s * s, 6. * s * t, 3. * t * t];
        let v = [0, 1].map(|i| {
            k[0] * (c[1][i] - c[0][i]) + k[1] * (c[2][i] - c[1][i]) + k[2] * (c[3][i] - c[2][i])
        });
        v[0].hypot(v[1])
    };
    const X: [f64; 5] = [
        0.,
        0.538_469_310_105_683_1,
        -0.538_469_310_105_683_1,
        0.906_179_845_938_664,
        -0.906_179_845_938_664,
    ];
    const W: [f64; 5] = [
        0.568_888_888_888_888_9,
        0.478_628_670_499_366_5,
        0.478_628_670_499_366_5,
        0.236_926_885_056_189_1,
        0.236_926_885_056_189_1,
    ];
    let rule = |a: f64, b: f64| {
        let (m, h) = ((a + b) / 2., (b - a) / 2.);
        h * X
            .iter()
            .zip(W)
            .map(|(x, w)| w * speed(m + h * x))
            .sum::<f64>()
    };
    fn halve(rule: &dyn Fn(f64, f64) -> f64, a: f64, b: f64, whole: f64, depth: u32) -> f64 {
        let m = (a + b) / 2.;
        let (l, r) = (rule(a, m), rule(m, b));
        if depth == 0 || (l + r - whole).abs() <= 1e-13 * whole.abs().max(1.) {
            l + r
        } else {
            halve(rule, a, m, l, depth - 1) + halve(rule, m, b, r, depth - 1)
        }
    }
    halve(&rule, a, b, rule(a, b), 30)
}

fn cubic(c: [[f32; 2]; 4]) -> Path {
    let mut p = Path::new();
    p.move_to(c[0][0], c[0][1])
        .cubic_to(c[1][0], c[1][1], c[2][0], c[2][1], c[3][0], c[3][1]);
    p
}

/// A quarter of a circle of radius `r` about the origin, as the recorder
/// writes an arc.
fn quarter(r: f32) -> [[f32; 2]; 4] {
    let k = r * 0.552_284_8;
    [[r, 0.], [r, k], [k, r], [0., r]]
}

const CURVES: [[[f32; 2]; 4]; 3] = [
    [[6., 50.], [10., 2.], [50., 70.], [58., 12.]],
    [[8., 54.], [30., 4.], [31., 60.], [56., 9.]],
    [[0., 0.], [40., 0.], [0., 40.], [40., 40.]],
];

fn measured(c: [[f32; 2]; 4], scale: f32) -> Measured {
    let (path, t) = (cubic(c), Transform::scale(scale, scale));
    let mut m = Measured::default();
    let [a, b, c, d] = c;
    let stored = Piece::Cubic([a, b, c, d]);
    assert_eq!(
        Measured::contours(Cursor::over(&path), t, &mut Meter::unlimited())
            .unwrap()
            .len(),
        1
    );
    m.push([a, b, c, d], stored, FLAT / scale, &mut Meter::unlimited())
        .unwrap();
    m
}

/// The point at distance `d`, by a walk from the start.
fn point(m: &Measured, d: f64) -> [f64; 2] {
    let meter = &mut Meter::unlimited();
    let mut walk = m.walk([0.; 2]);
    let (chord, t) = walk.locate(d as f32, meter).unwrap().expect("a chord");
    walk.piece(chord.piece, meter).unwrap().at(t)
}

#[test]
fn dash_lengths_are_chords_short_of_the_true_length_and_converge_to_it() {
    for c in CURVES.into_iter().chain([quarter(20.), quarter(3.)]) {
        let exact = reference_length(c.map(|p| p.map(f64::from)), 0., 1.);
        let browser = f64::from(measured(c, 1.).length());
        // Chords flat to half a pixel: never longer, and within 3 % (a
        // quarter circle of radius 3 is two chords, 2.6 % short).
        assert!(browser <= exact * (1. + 1e-12), "{browser} > {exact}");
        assert!(browser >= exact * 0.97, "{browser} ≪ {exact}");
        // At a large scale the chords converge on the curve, as nearly as
        // a sum in single precision does.
        let fine = f64::from(measured(c, 65536.).length());
        assert!((fine - exact).abs() <= exact * 1e-5, "{fine} vs {exact}");
    }
}

#[test]
fn seeded_a_dash_measured_along_the_fine_flattening_is_refused() {
    let c = quarter(20.);
    let exact = reference_length(c.map(|p| p.map(f64::from)), 0., 1.);
    // The browser's chords at half a pixel fall short of a circle of radius
    // 20 by more than a thousandth; the painter's flattening, at a
    // sixty-fourth of a pixel, by much less.
    let short = |length: f64| length < exact * (1. - 1e-3);
    assert!(short(f64::from(measured(c, 1.).length())));
    let flat = cubic(c).flatten(Transform::identity());
    let polyline: f64 = flat[0]
        .points
        .windows(2)
        .map(|w| {
            let [a, b] = [w[0], w[1]].map(|p| p.map(f64::from));
            (b[0] - a[0]).hypot(b[1] - a[1])
        })
        .sum();
    assert!(!short(polyline), "{polyline} vs {exact}");
}

#[test]
fn a_dash_end_lies_on_the_curve_near_its_distance() {
    for c in CURVES {
        let m = measured(c, 1.);
        let control = c.map(|p| p.map(f64::from));
        let at = |t: f64| {
            let s = 1. - t;
            let k = [s * s * s, 3. * s * s * t, 3. * s * t * t, t * t * t];
            [0, 1].map(|i| (0..4).map(|j| k[j] * control[j][i]).sum::<f64>())
        };
        let nearest = |p: [f64; 2], from: f64, to: f64, steps: u32| {
            (0..=steps)
                .map(|i| {
                    let t = from + (to - from) * f64::from(i) / f64::from(steps);
                    let q = at(t);
                    (t, (q[0] - p[0]).hypot(q[1] - p[1]))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap()
        };
        for step in 1..20 {
            let d = f64::from(m.length()) * f64::from(step) / 20.;
            let p = point(&m, d);
            let (t, _) = nearest(p, 0., 1., 400);
            let (t, gap) = nearest(p, (t - 0.0025).max(0.), (t + 0.0025).min(1.), 400);
            assert!(gap < 1e-2, "{gap} off the curve at {d}");
            // The parameter is linear across a chord, as the browser takes
            // it: an end moves along the curve by at most its chord and the
            // chords' shortfall.
            let along = reference_length(control, 0., t);
            let slack = reference_length(control, 0., 1.) - f64::from(m.length());
            let chord = m
                .chords
                .all()
                .iter()
                .scan(0., |at, c| {
                    let length = c.distance - *at;
                    *at = c.distance;
                    Some(f64::from(length))
                })
                .fold(0., f64::max);
            assert!((along - d).abs() <= slack + chord, "{along} vs {d}");
        }
    }
}

/// The pinned browser's dash ends on authored curves, read by its own
/// containment test to a thousandth of a unit (`dash-ends.mjs --fixture`):
/// curve, matrix, dash length, and how far past the true length the dash
/// ends.
const BROWSER: &str = include_str!("dash_ends.tsv");

fn browser_curve(name: &str) -> Path {
    let mut p = Path::new();
    match name {
        "quadratic" => {
            p.move_to(10., 110.).quad_to(60., -40., 110., 110.);
        }
        "cubic" => {
            p.move_to(10., 100.)
                .cubic_to(30., -50., 90., 170., 110., 10.);
        }
        "segments" => {
            p.move_to(10., 110.)
                .line_to(10., 60.)
                .quad_to(10., 10., 60., 10.)
                .cubic_to(130., 10., 60., 110., 110., 110.);
        }
        _ => panic!("unknown curve {name}"),
    }
    p
}

fn browser_matrix(name: &str) -> Transform {
    match name {
        "scale 1" => Transform::identity(),
        "scale 2" => Transform::scale(2., 2.),
        "scale 4" => Transform::scale(4., 4.),
        "shear" => Transform([1., 0., 0.9, 1., 0., 0.]),
        _ => panic!("unknown matrix {name}"),
    }
}

/// Each fixture row's worst distance between the measure's dash end and the
/// browser's, with the stroke measured under `matrix`.
fn browser_distance(matrix: impl Fn(&str) -> Transform) -> (usize, f64) {
    let mut worst = (0, 0f64);
    for line in BROWSER.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split('\t').collect();
        let (curve, frame) = (f[0], f[1]);
        let (l, browser): (f64, f64) = (f[2].parse().unwrap(), f[3].parse().unwrap());
        let meter = &mut Meter::unlimited();
        let curve = browser_curve(curve);
        let contours = Measured::contours(Cursor::over(&curve), matrix(frame), meter).unwrap();
        let m = &contours.all()[0];
        let (chord, t) = m.walk([0.; 2]).locate(l as f32, meter).unwrap().unwrap();
        let (piece, pieces) = (chord.piece as usize, m.pieces.all());
        let whole = |i: usize| reference_length(pieces[i].between(0., 1.), 0., 1.);
        let along = (0..piece).map(whole).sum::<f64>()
            + reference_length(pieces[piece].between(0., 1.), 0., f64::from(t));
        worst.0 += 1;
        worst.1 = worst.1.max((along - l - browser).abs());
    }
    worst
}

#[test]
fn a_dash_ends_where_the_pinned_browser_ends_it() {
    // The browser reads to 0.001; the measure's points are f32.
    let (rows, worst) = browser_distance(browser_matrix);
    eprintln!("{rows} browser dash ends, worst {worst:.4}");
    assert!(rows >= 60, "{rows} fixture rows");
    assert!(worst <= 0.003, "{worst}");
}

#[test]
fn seeded_a_tolerance_fixed_in_user_space_misses_the_browser() {
    let (_, worst) = browser_distance(|_| Transform::identity());
    eprintln!("with a user-space tolerance, worst {worst:.4}");
    assert!(worst > 0.05, "{worst}");
}

/// A corner the matrix's round trip leaves two millionths past a dash's
/// start, as a rotated path's is: the browser's stroker takes no segment
/// within 1/4096 of a unit over four times the scale, so the dash starts at
/// the corner with neither a turn nor its join. Twice the scale halves it.
#[test]
fn seeded_a_dash_within_rounding_of_a_corner_takes_no_join() {
    let corner = 31.000_002;
    let path = Measured::polyline(&[[0., 8.], [corner, 8.], [34., -2.]], false);
    let between = |path: &Measured, t: Transform| {
        let mut run = path
            .walk([0.; 2])
            .segment(31., 31.25, t, &mut Meter::unlimited())
            .unwrap();
        tidy(&mut run, t);
        run
    };
    let dash = |scale: f32| between(&path, Transform([scale, 0., 0., scale, 0., 0.]));
    let check = |run: &[Point]| run.len() == 2 && run[0] == [31., 8.];
    assert!(check(&dash(1.)), "{:?}", dash(1.));
    // The leg kept, as an exact comparison keeps it: a turn of 1e-6 units
    // and a miter of the stroke's width.
    assert!(!check(&[[31., 8.], [corner, 8.], [31.07, 7.76]]));
    // A leg the browser does stroke stays: 1/4096 of a unit at scale 1.
    let long = Measured::polyline(&[[0., 8.], [31.000_244, 8.], [34., -2.]], false);
    let kept = between(&long, Transform::identity());
    assert_eq!(kept.len(), 3, "{kept:?}");
    // And the same leg is no segment at a quarter of the scale.
    let quarter = Transform([0.25, 0., 0., 0.25, 0., 0.]);
    let dropped = between(&long, quarter);
    assert_eq!(dropped.len(), 2, "{dropped:?}");
}
