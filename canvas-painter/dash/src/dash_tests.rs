use super::*;
use exact_gpu_painter::{LineCap, Path, StrokeStyle, stroke_within};

impl Dash {
    /// Subpaths cut under `t`, with no shift and no rectangle among them.
    fn cut(
        &self,
        contours: Vec<Measured>,
        offset: f64,
        caps: bool,
        t: Transform,
        meter: &mut Meter,
    ) -> Result<Cuts, Refusal> {
        let frame = Frame {
            caps,
            matrix: t,
            shift: [0.; 2],
        };
        let contours = Held::paid(contours.into_iter(), |c| c);
        self.cuts(&contours, false, offset, frame, meter)
    }

    /// A path's stroke under the identity: how many outlines the painter
    /// makes of its one cut, and what the cut ran.
    fn counted(
        &self,
        path: &Path,
        style: StrokeStyle,
        left: &mut Allowance,
    ) -> (Result<usize, Refusal>, Ran) {
        let mut meter = Meter::new(Allowance(left.0));
        let t = Transform::identity();
        let stroke = Stroke {
            path,
            shift: [0.; 2],
            rectangle: false,
            caps: style.cap != LineCap::Butt,
            matrix: t,
            offset: 0.,
        };
        let outline = self.centreline(&stroke, &mut meter).and_then(|cut| {
            let dots = cut.dots.len();
            Ok(stroke_within(cut.runs, style, t, &mut meter.left)?.len() + dots)
        });
        left.0 = meter.left.0;
        let ran = Ran {
            steps: meter.work,
            visits: meter.visits,
            transitions: crate::cursor::CUT_LIMIT - meter.transitions(),
        };
        (outline, ran)
    }
}

/// What one cut ran, counted where it ran: the steps of its loops, the
/// chords its lookups arrived at and the transitions it took.
#[derive(Debug, Clone, Copy)]
struct Ran {
    steps: u64,
    visits: u64,
    transitions: usize,
}

#[test]
fn seeded_dash_phase_restarts_each_subpath_not_each_line() {
    let contours = || {
        (0..2)
            .map(|_| Measured::polyline(&[[0., 0.], [5., 0.], [10., 0.]], false))
            .collect::<Vec<_>>()
    };
    let dash = Dash::new([4., 2.].into_iter()).unwrap();
    let check = |result: Cuts| {
        result.runs.len() == 4
            && result.runs.chunks_exact(2).all(|pair| {
                pair[0].points == [[0., 0.], [3., 0.]] && pair[1].points == [[5., 0.], [9., 0.]]
            })
    };
    assert!(check(
        dash.cut(
            contours(),
            1.,
            false,
            Transform::identity(),
            &mut Meter::unlimited()
        )
        .unwrap()
    ));
    assert!(!check(
        dash.cut(
            contours(),
            0.,
            false,
            Transform::identity(),
            &mut Meter::unlimited()
        )
        .unwrap()
    ));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_dash_event_count_is_bounded_by_intervals() {
    for n in [64, 512] {
        let now = std::time::Instant::now();
        let dash = Dash::new([2., 2.].into_iter()).unwrap();
        let run = |events| events <= (n / 2) + 1;
        let contour = || Measured::polyline(&[[0., 0.], [n as f32, 0.]], false);
        let cut = dash
            .cut(
                vec![contour()],
                0.,
                false,
                Transform::identity(),
                &mut Meter::unlimited(),
            )
            .unwrap();
        assert!(run(cut.events));
        let duplicate = dash
            .cut(
                vec![contour(), contour()],
                0.,
                false,
                Transform::identity(),
                &mut Meter::unlimited(),
            )
            .unwrap();
        assert!(!run(duplicate.events));
        eprintln!(
            "dash length={n} events={} wall={:?}",
            cut.events,
            now.elapsed()
        );
    }
}

/// A dash that holds a whole closed subpath: the browser draws it open, from
/// the seam round to the seam, with its caps there and no join. A triangle
/// under [200, 5] is the open path pixel for pixel, under every cap and join.
#[test]
fn seeded_a_dash_holding_a_closed_subpath_is_open_at_the_seam() {
    let corners = [[10., 12.], [50., 12.], [50., 42.]];
    let triangle = || vec![Measured::polyline(&corners, true)];
    let check = |cut: &Cuts| {
        let [run] = &cut.runs[..] else { return false };
        let ends = [run.points[0], run.points[run.points.len() - 1]];
        !run.closed && ends == [corners[0]; 2] && run.points.len() == 4
    };
    let cut = |dash: [f64; 2]| {
        Dash::new(dash.into_iter())
            .unwrap()
            .cut(
                triangle(),
                0.,
                false,
                Transform::identity(),
                &mut Meter::unlimited(),
            )
            .unwrap()
    };
    assert!(check(&cut([200., 5.])), "{:?}", cut([200., 5.]).runs);
    // Closed, with the seam's join: what the open path replaces.
    let closed = Cuts {
        runs: vec![Contour {
            points: corners.to_vec(),
            closed: true,
        }],
        ..Cuts::default()
    };
    assert!(!check(&closed));
    // An off interval at the seam leaves the one dash short of it.
    let gap = cut([110., 20.]);
    assert!(gap.runs.len() == 1 && !gap.runs[0].closed && !check(&gap));
}

fn cut(dash: &[f64], contour: Measured) -> Result<Cuts, Refusal> {
    Dash::new(dash.iter().copied()).unwrap().cut(
        vec![contour],
        0.,
        false,
        Transform::identity(),
        &mut Meter::unlimited(),
    )
}

#[test]
fn seeded_a_fractional_pattern_dashes_a_short_line() {
    // 0.1 is not a binary fraction: each interval's remainder rounds.
    let line = || Measured::polyline(&[[0., 0.], [10., 0.]], false);
    let cuts = cut(&[0.1, 0.1], line()).expect("dashed, not refused");
    // Fifty dashes, and at most a sliver the sum's rounding leaves at the end.
    let runs = &cuts.runs;
    assert!(runs.len() == 50 || runs.len() == 51, "{}", runs.len());
    for (i, r) in runs.iter().enumerate() {
        let [start, end] = [r.points[0][0], r.points[r.points.len() - 1][0]];
        if i == 50 {
            assert!(10. - start < 1e-5 && end == 10., "{start}..{end}");
        } else {
            assert!((start - 0.2 * i as f32).abs() < 1e-4, "{i}: {start}");
            assert!((end - (0.2 * i as f32 + 0.1)).abs() < 1e-4, "{i}: {end}");
        }
    }
}

/// A square of side 2¹⁸ from the origin: perimeter 2²⁰, closed or open.
fn square(closed: bool) -> Measured {
    let s = (1u32 << 18) as f32;
    let mut corners = vec![[0., 0.], [s, 0.], [s, s], [0., s]];
    if !closed {
        corners.push([0., 0.]);
    }
    Measured::polyline(&corners, closed)
}

#[test]
fn seeded_an_interval_exact_short_or_past_the_perimeter_ends_where_it_says() {
    let perimeter = f64::from(1u32 << 20);
    for closed in [true, false] {
        let run = |on: f64| {
            let cuts = cut(&[on, 64.], square(closed)).unwrap();
            assert_eq!(cuts.runs.len(), 1, "{on} closed {closed}");
            let r = &cuts.runs[0];
            (r.points[r.points.len() - 1], r.closed)
        };
        // Exactly the perimeter: the one dash holds the subpath, so it ends
        // at the seam, open, closed or not.
        assert_eq!(run(perimeter), ([0., 0.], false), "closed {closed}");
        // Half a unit short: it ends half a unit before it.
        assert_eq!(run(perimeter - 0.5), ([0., 0.5], false), "closed {closed}");
        // Half a unit past: it ends at the end all the same.
        assert_eq!(run(perimeter + 0.5), ([0., 0.], false), "closed {closed}");
    }
}

/// The pinned browser's seam, read by area (`dash-ends.mjs`): on a closed
/// subpath of perimeter 400, an interval ending exactly at the seam after a
/// gap joins the first dash; a ten-thousandth short does not. (Alone in its
/// path a square is dashed as a rectangle: `cuts`, below.)
#[test]
fn seeded_an_interval_ending_exactly_at_the_seam_joins_as_the_browser_does() {
    let corners = [[30., 30.], [130., 30.], [130., 130.], [30., 130.]];
    for (short, joined) in [(0., true), (1e-4, false), (-1e-4, true)] {
        let square = Measured::polyline(&corners, true);
        let cuts = cut(&[100., 50., 250. - short, 1e5], square).unwrap();
        // The last dash joined to the first is one run; apart, two.
        let runs = cuts.runs.len();
        assert_eq!(runs, if joined { 1 } else { 2 }, "short by {short}");
    }
}

/// The same seam under a cap: joined all the same. A triangle whose last
/// dash ends exactly at the seam is the joined path pixel for pixel in the
/// browser, under every cap and join.
#[test]
fn seeded_an_exact_seam_joins_under_every_cap() {
    let corners = [[10., 12.], [50., 12.], [50., 42.]];
    let dash = Dash::new([30., 60.].into_iter()).unwrap();
    let capped = |caps| {
        let triangle = Measured::polyline(&corners, true);
        let cuts = dash
            .cut(
                vec![triangle],
                0.,
                caps,
                Transform::identity(),
                &mut Meter::unlimited(),
            )
            .unwrap();
        (cuts.runs.len(), cuts.dots)
    };
    assert_eq!(capped(true), (1, vec![]));
    assert_eq!(capped(false), (1, vec![]));
    // Two ends and a zero-length dash's cap at the seam: a rectangle's
    // look, which a triangle does not have.
    assert_ne!(capped(true), (2, vec![corners[0]]));
}

/// A path that is one closed rectangle along the axes: four open sides,
/// every dash with its own caps, and the seam's corner when the pattern is
/// on at both ends. In the browser a whole, an exact and a wrapping dash on
/// `rect`, `strokeRect` and the same four lines closed are that pixel for
/// pixel under every cap and join; beside a second subpath the rectangle is
/// dashed as any closed subpath.
#[test]
fn seeded_a_rectangle_is_dashed_as_open_sides_and_a_corner() {
    let corners = [[10., 12.], [50., 12.], [50., 42.], [10., 42.]];
    let cuts = |dash: &[f64], offset: f64, more: bool| {
        let mut path = vec![Measured::polyline(&corners, true)];
        if more {
            path.push(Measured::polyline(&[[60., 60.], [62., 60.]], false));
        }
        let frame = Frame {
            caps: true,
            matrix: Transform::identity(),
            shift: [0.; 2],
        };
        // The recorder says a rectangle only of a path that is one subpath;
        // said of two, it is not taken.
        Dash::new(dash.iter().copied())
            .unwrap()
            .cuts(
                &Held::paid(path.into_iter(), |c| c),
                true,
                offset,
                frame,
                &mut Meter::unlimited(),
            )
            .unwrap()
    };
    let ends = |r: &Contour| [r.points[0], r.points[r.points.len() - 1]];
    // The seam's corner: a 4096th of the last side, then of the first.
    let corner = |r: &Contour| {
        let [a, seam, b] = r.points[..] else {
            return false;
        };
        !r.closed
            && seam == corners[0]
            && a == [10., 12. + 30. / 4096.]
            && b[1] == 12.
            && b[0] > 10.
    };
    // One dash holds the rectangle: open from seam to seam, and the corner.
    let whole = cuts(&[200., 5.], 0., false);
    assert_eq!(whole.runs.len(), 2);
    assert!(!whole.runs[0].closed && ends(&whole.runs[0]) == [corners[0]; 2]);
    assert!(corner(&whole.runs[1]), "{:?}", whole.runs[1]);
    // The last dash ends at the seam exactly (140 = 110 + 30): apart, and the corner.
    let exact = cuts(&[30., 80.], 0., false);
    assert_eq!(exact.runs.len(), 3);
    assert_eq!(ends(&exact.runs[0]), [[10., 12.], [40., 12.]]);
    assert_eq!(ends(&exact.runs[1]), [[10., 42.], [10., 12.]]);
    assert!(corner(&exact.runs[2]) && exact.dots.is_empty());
    // It runs past the seam: apart, and the corner.
    let wrap = cuts(&[50., 60.], 5., false);
    assert_eq!(wrap.runs.len(), 3);
    assert_eq!(ends(&wrap.runs[1]), [[15., 42.], [10., 12.]]);
    assert!(corner(&wrap.runs[2]));
    // Beside a second subpath the path is no rectangle: joined at the seam.
    let joined = cuts(&[50., 60.], 5., true);
    assert_eq!(joined.runs.len(), 2);
    assert_eq!(ends(&joined.runs[0]), [[15., 42.], [50., 17.]]);
    assert!(!joined.runs.iter().any(corner));
    // Off at the seam, or on it at the pattern's own end (140 is 35 times
    // 4, and twice 70): no corner.
    assert_eq!(cuts(&[30., 40.], 0., false).runs.len(), 2);
    let abutting = cuts(&[4., 0.], 0., false);
    assert!(abutting.runs.len() == 35 && !abutting.runs.iter().any(corner));
    // Off at the start: the dash at the end stops there, and no corner.
    let late = cuts(&[50., 60.], 60., false);
    assert!(!late.runs.iter().any(corner), "{:?}", late.runs);
}

#[test]
fn tiny_intervals_over_a_million_units_refuse_before_the_first_run() {
    let line = Measured::polyline(&[[0., 0.], [1_000_000., 0.]], false);
    let mut budget = Meter::new(Allowance(4));
    let result = Dash::new([0.001, 0.001].into_iter()).unwrap().cut(
        vec![line],
        0.,
        false,
        Transform::identity(),
        &mut budget,
    );
    assert_eq!(result.err(), Some(Refusal::Transitions));
    // Two points paid, for the pattern's first entry and the subpath; none
    // for a cut.
    assert_eq!(budget.left, Allowance(2));
}

#[test]
fn a_thousand_lengths_and_a_huge_offset_fit_one_pattern_walk() {
    let dash = Dash::new([1., 2.].into_iter().cycle().take(1000)).unwrap();
    let runs = |offset| {
        let line = Measured::polyline(&[[0., 0.], [4., 0.]], false);
        let mut budget = Meter::new(Allowance(1100));
        dash.cut(
            vec![line],
            offset,
            false,
            Transform::identity(),
            &mut budget,
        )
        .unwrap()
        .runs
        .into_iter()
        .map(|r| r.points)
        .collect::<Vec<_>>()
    };
    // 2^1000 is clamped to the largest single, which leaves 1440 of 1500:
    // the start of a three-unit pair. In double it would leave 376, one unit
    // into a pair.
    let pair = [[[0., 0.], [1., 0.]], [[3., 0.], [4., 0.]]];
    assert_eq!(runs(2f64.powi(1000)), pair);
    assert_ne!(runs(2f64.powi(1000)), [[[2., 0.], [3., 0.]]]);
    // -16777217.5 is -16777218 in single and leaves 282, the start of a
    // pair; in double it would leave 282.5.
    assert_eq!(runs(-16777217.5), pair);
}

/// The browser keeps the pattern, its sum and the offset in single
/// precision, pixel for pixel: an offset of 16777217.5 under [6, 3] draws as
/// 3, [16777216, 1] at 16777216 draws whole (the sum loses its gap), a
/// length past the range is the largest single, and a sum that is zero or
/// infinite there dashes nothing.
#[test]
fn seeded_the_pattern_its_sum_and_the_offset_are_single_precision() {
    let runs = |dash: &[f64], offset: f64| {
        let line = Measured::polyline(&[[4., 16.], [60., 16.]], false);
        Dash::new(dash.iter().copied())
            .unwrap()
            .cut(
                vec![line],
                offset,
                false,
                Transform::identity(),
                &mut Meter::unlimited(),
            )
            .unwrap()
            .runs
            .into_iter()
            .map(|r| [r.points[0][0], r.points[r.points.len() - 1][0]])
            .collect::<Vec<_>>()
    };
    let single = runs(&[6., 3.], 16777217.5);
    assert_eq!(single, runs(&[6., 3.], 3.));
    // The offset reduced in double starts half a unit earlier.
    assert_ne!(single, runs(&[6., 3.], 2.5));
    assert_eq!(single[0], [4., 7.]);
    assert_eq!(runs(&[16777216., 1.], 16777216.), [[4., 60.]]);
    // The sum kept in double would open with the gap.
    assert_ne!(runs(&[16777216., 1.], 16777216.), [[5., 60.]]);
    assert_eq!(runs(&[1., 1e39], 0.), [[4., 5.]]);
    for whole in [
        &[3., 3e38, 3., 3e38][..],
        &[3., 1e308, 3., 1e308],
        &[1e-46, 1e-46],
    ] {
        assert!(!Dash::new(whole.iter().copied()).unwrap().active());
    }
    assert!(Dash::new([1e-30, 1e-30].into_iter()).unwrap().active());
}

#[test]
fn skipped_zero_intervals_take_work_even_with_butt_caps() {
    let mut pattern = vec![0.; 1000];
    pattern[999] = 4.;
    let dash = Dash::new(pattern.into_iter()).unwrap();
    for offset in [0., 1.] {
        let line = Measured::polyline(&[[0., 0.], [2., 0.]], false);
        let mut budget = Meter::new(Allowance(10));
        let result = dash.cut(
            vec![line],
            offset,
            false,
            Transform::identity(),
            &mut budget,
        );
        assert_eq!(result.err(), Some(Refusal::Exhausted));
        assert_eq!(budget.left, Allowance(0));
    }
}

#[test]
fn a_scaled_subpixel_dash_keeps_half_of_each_interior_pixel() {
    use exact_gpu_painter::{FillRule, rasterize};
    let mut line = Path::new();
    line.move_to(0., 16.).line_to(1024., 16.);
    let style = StrokeStyle {
        width: 4.,
        ..StrokeStyle::default()
    };
    let dash = Dash::new([1., 1.].into_iter()).unwrap();
    let mut budget = Allowance(10_000);
    let t = Transform::scale(1. / 16., 1.);
    let stroke = Stroke {
        path: &line,
        shift: [0.; 2],
        rectangle: false,
        caps: false,
        matrix: t,
        offset: 0.,
    };
    let cut = Pattern::cut(&dash, &stroke, &mut budget).unwrap();
    let outline = stroke_within(cut.runs, style, t, &mut budget).unwrap();
    let mut filled = Path::new();
    for contour in &outline {
        filled.move_to(contour.points[0][0], contour.points[0][1]);
        for p in &contour.points[1..] {
            filled.line_to(p[0], p[1]);
        }
        filled.close();
    }
    let mask = rasterize(&filled, FillRule::NonZero, Transform::identity(), 64, 32);
    for x in 0..64 {
        assert_eq!(mask.coverage(x, 16), 128);
        assert_eq!(mask.coverage(x, 13), 0);
    }
}

/// The browser dashes while its distance is short of the subpath's length,
/// so a zero-length dash that would fall exactly on the end draws no cap:
/// twelve units under [0, 6] carry dots at 0 and 6, and a closed triangle
/// of 120 under [0, 40] three, each pixel for pixel in the browser.
#[test]
fn seeded_a_zero_length_dash_at_the_end_draws_no_cap() {
    let dots = |dash: [f64; 2], contour: Measured| {
        Dash::new(dash.into_iter())
            .unwrap()
            .cut(
                vec![contour],
                0.,
                true,
                Transform::identity(),
                &mut Meter::unlimited(),
            )
            .unwrap()
            .dots
    };
    let line = Measured::polyline(&[[10., 20.], [22., 20.]], false);
    let open = dots([0., 6.], line);
    assert_eq!(open, [[10., 20.], [16., 20.]]);
    // A third cap at the end, as a cut that takes the transition first draws.
    assert_ne!(open, [[10., 20.], [16., 20.], [22., 20.]]);
    let triangle = Measured::polyline(&[[10., 12.], [50., 12.], [50., 42.]], true);
    // The seam's is the dash held back, kept last.
    let closed = dots([0., 40.], triangle);
    assert_eq!(closed, [[50., 12.], [42., 36.], [10., 12.]]);
}

/// A path of `subpaths` closed triangles of perimeter 12 and then a line of
/// `line` units, stroked under a pattern, with the steps its loops ran.
fn bound_draw(
    subpaths: usize,
    pattern: &[f64],
    line: f32,
    cap: LineCap,
) -> (Result<usize, Refusal>, u64, usize) {
    let mut path = Path::new();
    for _ in 0..subpaths {
        path.move_to(0., 0.).line_to(3., 0.).line_to(3., 4.).close();
    }
    if line > 0. {
        path.move_to(0., 16.).line_to(line, 16.);
    }
    // A hairline: the outline is the painter's work, not the cutter's.
    let style = StrokeStyle {
        cap,
        width: 0.125,
        ..StrokeStyle::default()
    };
    let dash = Dash::new(pattern.iter().copied()).unwrap();
    let mut left = Allowance(BOUND);
    let (outline, ran) = dash.counted(&path, style, &mut left);
    (outline, ran.steps, BOUND - left.0)
}

/// An open path of 65,536 chords of four units from (0, 16).
fn chords_of_four() -> Path {
    let mut path = Path::new();
    path.move_to(0., 16.);
    for i in 1..=65_536 {
        path.line_to(4. * i as f32, 16.);
    }
    path
}

/// A lookup continues along the subpath from the chord the last one ended
/// on. Under `[1, 1]` the path of chords is 131,072 dashes, each with two
/// ends to find: its lookups arrive at each of its 65,536 chords once, every
/// arrival a paid step, where a search of the chords for each end read
/// 6,684,672 of them and paid for none. A pattern of few dashes arrives at
/// no more. Seed: a lookup that starts again from the first chord.
#[test]
fn seeded_a_strokes_lookups_arrive_at_no_more_than_its_chords_and_dashes() {
    let (path, chords) = (chords_of_four(), 65_536);
    let style = StrokeStyle {
        width: 2.,
        ..StrokeStyle::default()
    };
    for (pattern, dashes) in [([1., 1.], 131_072), ([1000., 1000.], 132)] {
        let dash = Dash::new(pattern.into_iter()).unwrap();
        let mut left = Allowance(BOUND);
        let (outline, ran) = dash.counted(&path, style, &mut left);
        let paid = BOUND - left.0;
        eprintln!("{dashes} dashes of {chords} chords: {ran:?}, paid {paid} points");
        assert!(
            outline.is_ok() && ran.transitions.div_ceil(2) == dashes,
            "{ran:?}"
        );
        assert!(ran.visits <= (chords + dashes) as u64, "{ran:?}");
        assert!(
            ran.steps <= paid as u64 && paid <= BOUND,
            "{ran:?}, paid {paid}"
        );
    }
}

/// What one callback may take, and so what one draw's loops may run: less
/// than a hundredth of the 655,350,000 steps an unpaid scan of a pattern's
/// zero entries runs for ten thousand triangles.
const BOUND: usize = exact_canvas_painter::RECORDING_POINTS;
const _: () = assert!(655_350_000 > 100 * BOUND);

/// An entry of a pattern, by its place and the pattern's length.
type Entry = fn(usize, usize) -> f64;

/// The bound's family: subpath count by pattern length by where the zeros
/// lie by path length (none, one period, a thousand units, a hundred
/// thousand, and ten million, which no pattern here can dash), under both
/// kinds of cap. In every draw the steps counted where they run are at most
/// the points the draw paid, which are at most a callback's allowance: no
/// loop over the pattern, the subpaths or their pieces runs unpaid, whether
/// the draw completes or is refused.
#[test]
fn seeded_every_draw_of_the_bounds_family_runs_no_more_than_it_paid() {
    let zeros: [(&str, Entry); 4] = [
        ("none", |_, _| 12.),
        ("trailing", |i, _| if i == 0 { 12. } else { 0. }),
        ("leading", |i, n| if i + 1 == n { 12. } else { 0. }),
        ("gaps", |i, _| if i % 2 == 0 { 12. } else { 0. }),
    ];
    let (mut draws, mut completed) = (0, 0);
    for subpaths in [1, 100, 2_000] {
        for entries in [2, 1_024, 65_536] {
            for (name, entry) in zeros {
                let pattern: Vec<f64> = (0..entries).map(|i| entry(i, entries)).collect();
                for line in [0., 12., 1_000., 100_000., 10_000_000.] {
                    for cap in [LineCap::Butt, LineCap::Round] {
                        let (outline, work, paid) = bound_draw(subpaths, &pattern, line, cap);
                        let draw = format!(
                            "{subpaths} subpaths, {entries} entries, zeros {name}, line {line}, {cap:?}"
                        );
                        assert!(work <= paid as u64, "{draw}: ran {work}, paid {paid}");
                        assert!(paid <= BOUND, "{draw}: paid {paid}");
                        // Refused or drawn, never run on unpaid.
                        completed += usize::from(outline.is_ok());
                        draws += 1;
                    }
                }
            }
        }
    }
    assert_eq!(draws, 360);
    eprintln!("{completed} of {draws} draws completed");
    assert!(completed > 100 && completed < draws);
    // Two long draws under `[1, 1]`: the 65,536 chords, and the line of
    // 140,000 units a shadow follows, whose one cut takes each of its
    // transitions once.
    let mut line = Path::new();
    line.move_to(0., 16.).line_to(140_000., 16.);
    for (name, path, transitions) in [
        ("65,536 chords", chords_of_four(), 262_144),
        ("140,000 units", line, 140_000),
    ] {
        let dash = Dash::new([1., 1.].into_iter()).unwrap();
        let style = StrokeStyle {
            width: 2.,
            ..StrokeStyle::default()
        };
        let mut left = Allowance(BOUND);
        let (outline, ran) = dash.counted(&path, style, &mut left);
        let paid = BOUND - left.0;
        eprintln!("{name}: {ran:?}, paid {paid} points");
        assert_eq!(outline, Ok(transitions / 2), "{name}");
        assert_eq!(ran.transitions, transitions, "{name}");
        assert!(
            ran.steps <= paid as u64 && paid <= BOUND,
            "{name}: {ran:?}, {paid}"
        );
    }
    // Five times the family's subpaths: each of 10,000 triangles ends on
    // the one dash of 65,536 entries, and the line is refused. A scan of the
    // entries after it for each triangle is 655,350,000 steps, none paid.
    let mut pattern = vec![0.; 65_536];
    pattern[0] = 12.;
    let (outline, work, paid) = bound_draw(10_000, &pattern, 1_000_000., LineCap::Butt);
    assert_eq!(outline, Err(Refusal::Transitions));
    eprintln!("ten thousand triangles ran {work} steps and paid {paid} points");
    assert!(
        work <= paid as u64 && work < 200_000,
        "ran {work}, paid {paid}"
    );
}

/// A chord too short to add to a long subpath's length is a step all the
/// same: a curve after a line across the whole single-precision range is
/// halved its eight times, 256 chords the length absorbs, and each is paid
/// for: 767 steps, where the halvings alone are 511. An allowance between
/// the two refuses it. Seed: an absorbed chord that is no step.
#[test]
fn seeded_chords_a_long_subpaths_length_absorbs_are_paid_for() {
    let mut path = Path::new();
    path.move_to(0., 0.)
        .line_to(3e38, 0.)
        .cubic_to(3e38, 1e20, 3e38, -1e20, 3e38, 1e19);
    let dash = Dash::new([4., 4.].into_iter()).unwrap();
    let mut left = Allowance(600);
    let (outline, ran) = dash.counted(&path, StrokeStyle::default(), &mut left);
    assert_eq!(outline.err(), Some(Refusal::Exhausted));
    assert!(ran.steps <= 600, "{ran:?} of 600 points");
}
