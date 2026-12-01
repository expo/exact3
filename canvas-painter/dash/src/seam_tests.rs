//! The seam family: what the browser draws where a dashed stroke meets the
//! end of its contour, and what the adapter draws from the same calls.
//!
//! `dash_seam.tsv` holds each row's calls and the browser's alpha
//! (`canvas-painter/checks/tests/browser/dash-seam.mjs --fixture`). A row is
//! recorded here by the recorder, translated by the adapter with this unit
//! and rasterised by the painter. The comparison is the gallery's: a pixel
//! the browser's geometry decides (0 or 255, beside no partial pixel) is
//! equal, and a partial pixel or its neighbour is within 48 steps.
use exact_canvas::Context2d;
use exact_canvas_painter::{CanvasError, Context};
use exact_gpu_painter::{PainterCommand, Path, PathVerb, Point, Transform, rasterize};

const BROWSER: &str = include_str!("dash_seam.tsv");
const SIZE: usize = 48;
/// The browser's own sub-scanline error on a partial pixel.
const BAND: i32 = 48;
/// Half a sub-scanline's area, the most a sliver the browser's four
/// sub-scanlines miss or fill can cover: the gallery's note, never a match.
const SLIVER: i32 = 32;
const SLIVERS: &str = "slivers: ";
const SAMPLING: &str = "sampling";

/// The rows the adapter draws otherwise than the browser, each with its
/// cause. Every other row matches, and each of these still differs.
const DIFFERS: &[(&str, &str)] = &[
    // A dash end lies a few thousandths of a pixel from a pixel's edge: the
    // browser's sub-scanlines take the pixel whole or leave it, and the
    // painter covers it by area. One or two steps of 255.
    ("seam/trip-0-under-butt", "sampling"),
    ("long/845-diagonals", "sampling"),
    ("long/577-diagonals", "sampling"),
    // The browser forms a stroke's outline in single precision in user
    // space, the adapter in double precision in stroke space: far from the
    // origin a slanted side's offsets round to the spacing there, a
    // sixteenth of a unit at 1e6 and a whole unit at 1.6e7. The stroke with
    // no pattern differs alike, so the cut is not the cause.
    ("slanted/dashed-1e6", "outline in single precision"),
    ("slanted/solid-1.6e7", "outline in single precision"),
    ("slanted/dashed-1.6e7", "outline in single precision"),
    // A curve the browser stops halving while it is not flat. The hairpin
    // differs by a sliver at one dash end, as the rows above.
    ("curve/quadratic-hairpin", "sampling"),
    // Two dashes share a pixel, round caps that meet or the loop's two legs
    // where they cross: the browser has 255 there and the painter the area
    // of the two together, 181 to 239. Three pixels each.
    ("curve/cubic-from-rest-round", "two dashes in one pixel"),
    ("curve/cubic-loop", "two dashes in one pixel"),
    // 187,500 dashes, whose outline is past the points one callback may
    // make: refused by name where the browser paints.
    ("curve/cubic-arch", "the callback's points"),
];

/// The points of a closed contour from (x, y), as `dash-seam.mjs` makes them.
fn contour(kind: &str, n: usize, x: f64, y: f64) -> Vec<[f64; 2]> {
    let mut p = vec![[x, y]];
    match kind {
        "tri" => p.extend([[x + 300., y], [x, y + 400.]]),
        "slope" => {
            p.extend((0..=n).map(|i| [x + 64. + i as f64, y + i as f64]));
            p.push([x, y + n as f64]);
        }
        "diag" => {
            p.extend((1..=n).map(|i| [x + i as f64, y + i as f64]));
            p.push([x + n as f64, y]);
        }
        "coll" => {
            p.extend((1..=n).map(|i| [x + i as f64 * 0.1, y]));
            p.extend([[x + n as f64 * 0.1 + 50., y + 120.], [x, y + 120.]]);
        }
        "trip" => {
            p.extend([[x + 32768., y], [x + 32768., y + 128.], [x, y + 128.]]);
            for _ in 0..n {
                p.extend([[x + 1. + 1. / 512., y + 128.], [x, y + 128.]]);
            }
        }
        _ => panic!("unknown contour {kind}"),
    }
    p
}

/// The lists the recorder writes for `program`.
pub(crate) fn record(program: &str) -> Vec<Vec<u8>> {
    let ctx = Context2d::new();
    for call in program.split(';') {
        let mut words = call.split_whitespace();
        let op = words.next().expect("a call");
        let words: Vec<&str> = words.collect();
        let v: Vec<f64> = words.iter().filter_map(|w| w.parse().ok()).collect();
        match op {
            "T" => ctx
                .set_transform(v[0], v[1], v[2], v[3], v[4], v[5])
                .unwrap(),
            "t" => ctx.translate(v[0], v[1]).unwrap(),
            "s" => ctx.scale(v[0], v[1]).unwrap(),
            "r" => ctx.rotate(v[0] * std::f64::consts::PI / 2.).unwrap(),
            "m" => ctx.transform(v[0], v[1], v[2], v[3], v[4], v[5]).unwrap(),
            "D" => ctx.set_line_dash(&v).unwrap(),
            "O" => ctx.set_line_dash_offset(v[0]),
            "C" => ctx.set_line_cap(words[0]),
            "J" => ctx.set_line_join(words[0]),
            "W" => ctx.set_line_width(v[0]),
            "H" => {
                ctx.set_shadow_color("#000");
                ctx.set_shadow_offset_x(v[0]);
                ctx.set_shadow_offset_y(v[1]);
            }
            "B" => ctx.begin_path(),
            "M" => ctx.move_to(v[0], v[1]),
            "L" => ctx.line_to(v[0], v[1]),
            "q" => ctx.quadratic_curve_to(v[0], v[1], v[2], v[3]),
            "c" => ctx.bezier_curve_to(v[0], v[1], v[2], v[3], v[4], v[5]),
            "Z" => ctx.close_path(),
            "R" => ctx.rect(v[0], v[1], v[2], v[3]),
            "Q" => ctx.stroke_rect(v[0], v[1], v[2], v[3]),
            "G" => {
                let points = contour(words[0], v[0] as usize, v[1], v[2]);
                ctx.move_to(points[0][0], points[0][1]);
                for p in &points[1..] {
                    ctx.line_to(p[0], p[1]);
                }
                ctx.close_path();
            }
            "N" => {
                ctx.move_to(v[1], v[2]);
                for i in 1..=v[0] as usize {
                    ctx.line_to(v[1] + 4. * i as f64, v[2]);
                }
            }
            "S" => ctx.stroke(),
            _ => panic!("unknown call {call}"),
        }
    }
    ctx.take_lists()
}

/// The alpha the painter gives the lists' draws, each opaque, in order.
fn painted(lists: &[Vec<u8>]) -> Result<Vec<u8>, CanvasError> {
    let lists: Vec<&[u8]> = lists.iter().map(Vec::as_slice).collect();
    let list = Context::new([SIZE as u32; 2])?
        .with_dashes(crate::DASHES)
        .translate(&lists)?;
    let mut alpha = vec![0u8; SIZE * SIZE];
    for command in &list.0 {
        let PainterCommand::Draw { path, rule, .. } = command else {
            continue;
        };
        let seen = within(path);
        let mask = rasterize(
            &seen,
            *rule,
            Transform::identity(),
            SIZE as u32,
            SIZE as u32,
        );
        for (i, a) in alpha.iter_mut().enumerate() {
            let c = u32::from(mask.coverage((i % SIZE) as u32, (i / SIZE) as u32));
            *a = (c + u32::from(*a) * (255 - c) / 255) as u8;
        }
    }
    Ok(alpha)
}

/// The contours of a device outline that reach the bitmap: a stroke of a
/// hundred thousand dashes has a few there.
fn within(path: &Path) -> Path {
    let mut contours: Vec<Vec<Point>> = vec![];
    for verb in path.verbs() {
        match *verb {
            PathVerb::Move(p) => contours.push(vec![p]),
            PathVerb::Line(p) => contours.last_mut().expect("a move first").push(p),
            PathVerb::Close => {}
            _ => panic!("a device outline is lines"),
        }
    }
    let mut seen = Path::new();
    let size = SIZE as f32;
    for c in contours {
        let reaches = |i: usize| c.iter().any(|p| p[i] >= 0.) && c.iter().any(|p| p[i] <= size);
        if reaches(0) && reaches(1) {
            seen.move_to(c[0][0], c[0][1]);
            for p in &c[1..] {
                seen.line_to(p[0], p[1]);
            }
            seen.close();
        }
    }
    seen
}

fn runs(text: &str) -> Vec<u8> {
    let byte = |i: usize| u8::from_str_radix(&text[i..i + 2], 16).expect("hexadecimal");
    let mut out = vec![];
    for i in (0..text.len()).step_by(4) {
        out.extend(std::iter::repeat_n(byte(i + 2), usize::from(byte(i)) + 1));
    }
    assert_eq!(out.len(), SIZE * SIZE);
    out
}

/// The pixels past the gallery's rule: where the first is, with both
/// alphas, how many they are, and the most one differs by.
fn difference(browser: &[u8], painter: &[u8]) -> Option<String> {
    let partial = |x: i32, y: i32| {
        (0..SIZE as i32).contains(&x)
            && (0..SIZE as i32).contains(&y)
            && !matches!(browser[y as usize * SIZE + x as usize], 0 | 255)
    };
    let (mut first, mut pixels, mut most) = (None, 0, 0);
    for i in 0..SIZE * SIZE {
        let (x, y) = ((i % SIZE) as i32, (i / SIZE) as i32);
        let edge = (-1..=1).any(|dy| (-1..=1).any(|dx| partial(x + dx, y + dy)));
        let allowed = if edge { BAND } else { 0 };
        let delta = (i32::from(browser[i]) - i32::from(painter[i])).abs();
        if delta > allowed {
            first.get_or_insert((x, y, browser[i], painter[i]));
            pixels += 1;
            most = most.max(delta);
        }
    }
    let (x, y, b, p) = first?;
    let kind = if most <= SLIVER { SLIVERS } else { "" };
    Some(format!(
        "{kind}{pixels} pixels by at most {most}, the first at {x},{y}: the browser has {b} and the painter {p}"
    ))
}

/// A row's verdict: `None` when the adapter's pixels are the browser's.
pub(crate) fn verdict(program: &str, browser: &str) -> Option<String> {
    match painted(&record(program)) {
        Err(refusal) => Some(format!("refused: {refusal}")),
        Ok(alpha) => difference(&runs(browser), &alpha),
    }
}

pub(crate) fn rows() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    BROWSER.lines().filter(|l| !l.starts_with('#')).map(|l| {
        let mut columns = l.split('\t');
        let mut next = || columns.next().expect("three columns");
        (next(), next(), next())
    })
}

#[test]
fn the_seam_family_is_drawn_as_the_browser_draws_it() {
    let (mut matched, mut differing, mut wrong) = (0, 0, vec![]);
    for (name, program, browser) in rows() {
        let verdict = verdict(program, browser);
        let expected = DIFFERS.iter().find(|(n, _)| *n == name);
        match (&verdict, expected) {
            (None, None) => matched += 1,
            // A row recorded as the browser's sampling differs by slivers
            // only, and no other row is excused as one.
            (Some(why), Some((_, cause)))
                if why.starts_with(SLIVERS) == cause.starts_with(SAMPLING) =>
            {
                differing += 1
            }
            (Some(why), Some((_, cause))) => {
                wrong.push(format!("{name}: {why}, recorded as {cause}"))
            }
            (Some(why), None) => wrong.push(format!("{name}: differs, {why}")),
            (None, Some((_, cause))) => wrong.push(format!("{name}: matches, recorded as {cause}")),
        }
        if let Some(why) = verdict {
            println!("{name}\tdiffers\t{why}");
        }
    }
    println!("{matched} matched, {differing} differ as recorded");
    assert!(
        wrong.is_empty(),
        "{} rows:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    for (name, _) in DIFFERS {
        assert!(rows().any(|(n, ..)| n == *name), "{name} is no row");
    }
}
