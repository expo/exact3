//! The range of a font size (LLP 1190): every producer of a size at six points about the
//! range's end. A size inside commits at the kernel's number; one outside refuses the turn
//! by the range's one name, publishes nothing and leaves the body and the whole live scene
//! as the turn found them.
use super::*;

/// The range's end in sixty-fourths: 3,355,443 points.
const END_UNITS: i32 = 214_748_352;
const END: f32 = 3_355_443.;
/// One step of binary32 at the range's end, which is a step of the 1/64-point grid there.
const STEP: f32 = 0.25;
const REFUSAL: &str = "Refused(Fault(LayoutRefused(FontRange)))";
/// The coordinates' end, which an `em` length is held inside: 2^25 points.
const WIDEST: f32 = 10.;

#[test]
fn percentage_and_calc_keep_the_exact_body_and_parent_fonts() {
    let points = 17.6f32;
    let mut inputs = SessionInputs::from(1);
    inputs.body = body(points).unwrap();
    inputs.driver = Some(exact_core_layout::driver_all_without_inline);
    let mut session = inputs.session();
    let space = Constraints::new(320 * 64, 640 * 64);
    for operand in [
        StyleValue::Percent(10_000),
        StyleValue::Calc(CalcExpr {
            length: 0,
            basis_points: 10_000,
        }),
    ] {
        let (root, child) = session
            .turn(|turn| {
                let style = sized(Some(operand), &[]);
                let root = turn.layout_node("", None, LayoutKind::Container, space, style)?;
                let child = turn.layout_node(
                    "x",
                    Some(root),
                    LayoutKind::Text,
                    Constraints::default(),
                    sized(Some(operand), &[]),
                )?;
                Ok((root, child))
            })
            .unwrap();
        for id in [root, child] {
            let style = session.computed_style(id).unwrap();
            assert_eq!(
                style.text.size(style.font_size).to_bits(),
                points.to_bits(),
                "{operand:?}"
            );
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Point {
    Inside,
    End,
    Past,
    /// The largest finite value the producer's operand holds: past the end, and a number.
    Largest,
    /// A result that overflowed binary32.
    Overflow,
    NotANumber,
}

const POINTS: [Point; 6] = {
    use Point::*;
    [Inside, End, Past, Largest, Overflow, NotANumber]
};
const PRODUCERS: [&str; 8] = [
    "literal",
    "percentage",
    "em",
    "calc",
    "named",
    "inheritance",
    "body",
    "em length",
];

/// What the judged turn does.
enum Turn {
    /// Mount a text under a box of the first size, where there is one, with the second
    /// as its own, where it has one: a text with none inherits.
    Mount(Option<StyleValue>, Option<StyleValue>),
    /// Resize to a body, with a text of the named style, or of none, mounted before it.
    Body(f32, Option<u16>),
    /// Mount a box at the range's end, this many `em` tall.
    Tall(f32),
}

struct Row {
    producer: &'static str,
    point: Point,
    /// What the row's turn exercises, where the producer and the point do not say it.
    exercises: &'static str,
    turn: Turn,
    /// The size the subject commits at, in points, and the height of what is laid out
    /// from it, in sixty-fourths; or `None` for the refusal.
    commits: Option<(f32, i32)>,
}

/// A cell no row can stand for, with what makes it so.
struct Absent(&'static str, Point, &'static str);

fn row(producer: &'static str, point: Point, turn: Turn, commits: Option<(f32, i32)>) -> Row {
    Row {
        producer,
        point,
        exercises: "",
        turn,
        commits,
    }
}

/// The named styles' ends: the body at which a style's size is the largest under the
/// range's end, one at which a style's size is the end, and the body at which a style's
/// size is the smallest past it, each body inside the range, by the kernel's reading.
fn named_ends() -> [(u16, f32, f32); 3] {
    use exact_kernel_style::style::relative::text_style_size;
    let styles = 0..exact_kernel_style::TEXT_STYLES.len() as u8;
    let bodies = || (1..=END_UNITS / 16).rev().map(|n| n as f32 * STEP);
    let near = |id: u8| bodies().take_while(move |&b| text_style_size(id, b) > END - 64.);
    let read = |id: u8| near(id).map(move |b| (u16::from(id), b, text_style_size(id, b)));
    let every = || styles.clone().flat_map(read);
    let under = every()
        .filter(|r| r.2 < END)
        .max_by(|a, b| a.2.total_cmp(&b.2));
    let at = every().find(|r| r.2 == END);
    let over = every()
        .filter(|r| r.2 > END)
        .min_by(|a, b| a.2.total_cmp(&b.2));
    [under, at, over].map(|found| found.expect("a named style at each end"))
}

fn table() -> (Vec<Row>, Vec<Absent>) {
    use Point::*;
    use StyleValue::{Calc, Factor, Length, Percent};
    let end = Some(Length(END_UNITS));
    let mount = |parent, size| Turn::Mount(parent, size);
    let units = |n: i32| Some((n as f32 / 64., n));
    let points = |size: f32| Some((size, (f64::from(size) * 64. + 0.5) as i32));
    let factor = |f: f32| Some(Factor(f.to_bits()));
    let calc = |length, basis_points| {
        Some(Calc(CalcExpr {
            length,
            basis_points,
        }))
    };
    let [under, at, over] = named_ends();
    let mut rows = vec![
        // A literal: sixty-fourths, to the largest the type holds, which is finite.
        row(
            "literal",
            Inside,
            mount(None, Some(Length(END_UNITS - 1))),
            units(END_UNITS - 1),
        ),
        row("literal", End, mount(None, end), points(END)),
        row(
            "literal",
            Past,
            mount(None, Some(Length(END_UNITS + 1))),
            None,
        ),
        row(
            "literal",
            Largest,
            mount(None, Some(Length(i32::MAX))),
            None,
        ),
        // A percentage of the size above, which is the range's end.
        row(
            "percentage",
            Inside,
            mount(end, Some(Percent(9_999))),
            units(214_726_877),
        ),
        row(
            "percentage",
            End,
            mount(end, Some(Percent(10_000))),
            points(END),
        ),
        row("percentage", Past, mount(end, Some(Percent(10_001))), None),
        row(
            "percentage",
            Largest,
            mount(end, Some(Percent(i32::MAX))),
            None,
        ),
        // An em of the size above, in binary32 as the kernel multiplies.
        row(
            "em",
            Inside,
            mount(end, factor(1. - f32::EPSILON / 2.)),
            points(END - STEP),
        ),
        row("em", End, mount(end, factor(1.)), points(END)),
        row("em", Past, mount(end, factor(1. + f32::EPSILON)), None),
        row("em", Overflow, mount(end, factor(f32::MAX)), None),
        // A calc of the size above: a length and a share of it.
        row(
            "calc",
            Inside,
            mount(end, calc(-1, 10_000)),
            units(END_UNITS - 1),
        ),
        row("calc", End, mount(end, calc(0, 10_000)), points(END)),
        row("calc", Past, mount(end, calc(1, 10_000)), None),
        row("calc", Largest, mount(end, calc(i32::MAX, i32::MAX)), None),
        // A named style at a body: the body is inside the range and the style is not. At
        // the largest body the style's size is finite.
        row(
            "named",
            Inside,
            Turn::Body(under.1, Some(under.0)),
            points(under.2),
        ),
        row("named", End, Turn::Body(at.1, Some(at.0)), points(END)),
        row("named", Past, Turn::Body(over.1, Some(over.0)), None),
        row("named", Largest, Turn::Body(END, Some(0)), None),
        // Inheritance: a text under a box of the size. A size outside the range is
        // refused where the box above is made, so the two rows outside read that literal
        // and no inherited size.
        row(
            "inheritance",
            Inside,
            mount(Some(Length(END_UNITS - 1)), None),
            units(END_UNITS - 1),
        ),
        row("inheritance", End, mount(end, None), points(END)),
        Row {
            exercises: ABOVE,
            ..row(
                "inheritance",
                Past,
                mount(Some(Length(END_UNITS + 1)), None),
                None,
            )
        },
        Row {
            exercises: ABOVE,
            ..row(
                "inheritance",
                Largest,
                mount(Some(Length(i32::MAX)), None),
                None,
            )
        },
        // A resize of the body, which a root's text inherits.
        row(
            "body",
            Inside,
            Turn::Body(END - STEP, None),
            points(END - STEP),
        ),
        row("body", End, Turn::Body(END, None), points(END)),
        row("body", Past, Turn::Body(END + STEP, None), None),
        row("body", Largest, Turn::Body(f32::MAX, None), None),
        row("body", Overflow, Turn::Body(f32::INFINITY, None), None),
        row("body", NotANumber, Turn::Body(f32::NAN, None), None),
    ];
    // An em length: the size's multiple as a coordinate, to the tenfold the range is
    // chosen for and past the coordinates' end.
    let tall = |point, multiple: f32, commits: bool| {
        let height = (f64::from(END * multiple) * 64. + 0.5) as i32;
        let turn = Turn::Tall(multiple);
        row("em length", point, turn, commits.then_some((END, height)))
    };
    rows.extend([
        tall(Inside, WIDEST - 2. * f32::EPSILON * 8., true),
        tall(End, WIDEST, true),
        tall(Past, WIDEST + f32::EPSILON * 8., false),
        tall(Overflow, f32::MAX, false),
    ]);
    let whole = "sixty-fourths in 32 bits hold no such value";
    let finite = "an operand that is not finite is refused where the style is compiled";
    let row_read = "a finite row read at a body in the range is finite";
    let answered = "a size inherited is a size the range answered";
    let factor = "the largest finite multiple overflows binary32: the overflow's row";
    let absent = vec![
        Absent("literal", Overflow, whole),
        Absent("literal", NotANumber, whole),
        Absent("percentage", Overflow, whole),
        Absent("percentage", NotANumber, whole),
        Absent("calc", Overflow, whole),
        Absent("calc", NotANumber, whole),
        Absent("em", Largest, factor),
        Absent("em", NotANumber, finite),
        Absent("em length", Largest, factor),
        Absent("em length", NotANumber, finite),
        Absent("named", Overflow, row_read),
        Absent("named", NotANumber, row_read),
        Absent("inheritance", Overflow, answered),
        Absent("inheritance", NotANumber, answered),
    ];
    (rows, absent)
}

/// What the rows outside the range under `inheritance` exercise.
const ABOVE: &str = "the literal of the box above, refused where that box is made";

/// The body a host's sample gives, or what refuses it: the range's refusal as a turn's.
fn body(points: f32) -> Result<BodyFont, String> {
    match BodyFont::at(points) {
        Ok(body) => body.ok_or_else(|| "no body".into()),
        Err(fault) => Err(format!("Refused(Fault({fault:?}))")),
    }
}

fn sized(value: Option<StyleValue>, more: &[StyleRule]) -> StyleSite {
    let size = value.map(|v| property(StylePropId::FONT_SIZE, v));
    let rules: Vec<_> = size.into_iter().chain(more.iter().cloned()).collect();
    StyleSite::new(StyleIr::compile(&rules).unwrap())
}

/// Everything the session holds that a refused turn must leave: the body, the head, the
/// whole live scene (every node the reader holds, with its style and frame) and whether a
/// revision is there to take.
fn state(s: &CoreSession) -> String {
    let reader = s.reader();
    let held: Vec<_> = (0..reader.len())
        .map(|at| {
            let node = reader.node_at(at).expect("a node at each place");
            let style = s.computed_style(node.id).map(|style| (*style).clone());
            (style, s.layout_output(node.id), node)
        })
        .collect();
    let (body, waiting) = (s.body_font(), s.has_revision());
    format!("{body:?} {} {waiting} {held:?}", reader.epoch())
}

/// Run a row: the verdict's name where the turn is refused, and the subject's size and
/// height where it commits. The setup's revision is taken and acknowledged first, so a
/// refused turn has nothing of the setup's to hide behind: its session is compared with
/// the one before it, no revision is there to take, the sample the session had is a
/// resize that changes nothing, and a turn after it commits.
fn judge(row: &Row) -> Result<Option<(f32, i32)>, String> {
    let space = Constraints::new(320 * 64, 640 * 64);
    let none = Constraints::default();
    let (kind, text) = (LayoutKind::Container, LayoutKind::Text);
    let mut inputs = SessionInputs::from(1);
    inputs.driver = Some(exact_core_layout::driver_all_without_inline);
    let mut s = inputs.session();
    let named = match row.turn {
        Turn::Body(_, id) => id.map(StyleValue::NamedFont),
        _ => None,
    };
    let (root, kept, waiting) = s
        .turn(|t| {
            let root = t.layout_node("", None, kind, space, StyleSite::default())?;
            let kept = t.layout_node("k", None, text, space, StyleSite::default())?;
            let waiting = t.layout_node("x", Some(root), text, none, sized(named, &[]))?;
            Ok((root, kept, waiting))
        })
        .unwrap();
    let setup = s.take_revision().ok_or("the setup published no revision")?;
    s.acknowledge(setup.epoch)
        .map_err(|fault| format!("the setup's revision: {fault:?}"))?;
    if s.has_revision() {
        return Err("a revision waits after the setup's".into());
    }
    let (before, sample) = (state(&s), s.body_font());
    let turned = match row.turn {
        Turn::Mount(parent, size) => s
            .turn(|t| {
                let above = match parent {
                    Some(size) => {
                        t.layout_node("", Some(root), kind, none, sized(Some(size), &[]))?
                    }
                    None => root,
                };
                t.layout_node("x", Some(above), text, none, sized(size, &[]))
            })
            .map_err(|verdict| format!("{verdict:?}")),
        Turn::Tall(multiple) => s
            .turn(|t| {
                let tall = property(StylePropId::HEIGHT, StyleValue::Em(multiple.to_bits()));
                let site = sized(Some(StyleValue::Length(END_UNITS)), &[tall]);
                t.layout_node("", None, kind, space, site)
            })
            .map_err(|verdict| format!("{verdict:?}")),
        Turn::Body(points, _) => body(points).and_then(|body| {
            let resized = s.resize_session(&[root, kept], space, body);
            resized
                .map(|()| waiting)
                .map_err(|verdict| format!("{verdict:?}"))
        }),
    };
    match turned {
        Ok(subject) => {
            let style = s.computed_style(subject).unwrap();
            let size = style.text.size(style.font_size);
            drop(style);
            Ok(Some((size, observed(&s, subject).rect.height)))
        }
        Err(refusal) => {
            let after = state(&s);
            if after != before {
                return Err(format!(
                    "refused as {refusal} and left {after}, from {before}"
                ));
            }
            if let Some(revision) = s.take_revision() {
                return Err(format!(
                    "refused as {refusal} and published epoch {}",
                    revision.epoch
                ));
            }
            // The sample the session had before the turn is the one it has.
            let again = s.resize_session(&[root, kept], space, sample);
            if again.is_err() || state(&s) != before {
                return Err(format!(
                    "the sample before, {again:?}, left {}, from {before}",
                    state(&s)
                ));
            }
            let next = s.turn(|t| t.layout_node("y", Some(root), text, none, sized(None, &[])));
            let next = next.map_err(|verdict| format!("the turn after: {verdict:?}"))?;
            if observed(&s, next).rect.height != 16 * 64 {
                return Err("the turn after: another height".into());
            }
            match refusal.as_str() {
                REFUSAL => Ok(None),
                _ => Err(format!("refused as {refusal}")),
            }
        }
    }
}

/// Every producer of a font size, at a size just inside the range, at its end, just past
/// it, at the largest finite value its operand holds, at an overflow of binary32 and at
/// no number: 7 producers and an `em` length, 48 cells, each a row or an absent cell and
/// none both or twice. Inside, the turn commits at the kernel's size and the box is that
/// tall; outside it is refused by the range's name with the session as it was. A cell a
/// producer's operand cannot carry is counted with its reason: an overflow of binary32
/// that sixty-fourths, a finite row or an answered size cannot be, a largest finite
/// multiple that is the overflow's row, and no number. The operand that would carry no
/// number is refused where the style is compiled.
#[test]
fn every_producer_of_a_font_size_answers_the_range_or_its_one_refusal() {
    let (rows, absent) = table();
    let cells = || {
        let rows = rows.iter().map(|r| (r.producer, r.point));
        rows.chain(absent.iter().map(|a| (a.0, a.1)))
    };
    for producer in PRODUCERS {
        for point in POINTS {
            let times = cells().filter(|&cell| cell == (producer, point)).count();
            assert_eq!(times, 1, "{producer} {point:?}: once, as a row or absent");
        }
    }
    assert_eq!(cells().count(), PRODUCERS.len() * POINTS.len());
    assert_eq!((rows.len(), absent.len()), (34, 14));
    let mut failures = Vec::new();
    let mut passed = 0;
    for row in &rows {
        if !row.exercises.is_empty() {
            println!("{} {:?}: {}", row.producer, row.point, row.exercises);
        }
        let expected = row.commits;
        match judge(row) {
            Ok(found) if found == expected => passed += 1,
            found => failures.push(format!(
                "{} {:?}: {found:?}, where {expected:?} is the size and height it commits at",
                row.producer, row.point
            )),
        }
    }
    for Absent(producer, point, reason) in &absent {
        println!("{producer} {point:?}: no cell, since {reason}");
    }
    // The operands that would carry what the absent cells name are refused as styles.
    for bits in [f32::NAN.to_bits(), f32::INFINITY.to_bits()] {
        for (p, v) in [
            (StylePropId::FONT_SIZE, StyleValue::Factor(bits)),
            (StylePropId::FONT_SIZE, StyleValue::Points(bits)),
            (StylePropId::HEIGHT, StyleValue::Em(bits)),
        ] {
            assert_eq!(
                StyleIr::compile(&[property(p, v)]),
                Err(CoreFault::MalformedStyle)
            );
        }
    }
    println!(
        "{passed} of {} rows, {} cells absent",
        rows.len(),
        absent.len()
    );
    assert!(
        failures.is_empty(),
        "{} of {} rows:\n{}",
        failures.len(),
        rows.len(),
        failures.join("\n")
    );
}

/// The range is one function's answer (`range::font_size`): its end is 3,355,443 points,
/// the last whole point whose tenfold is a coordinate, and a size is inside from zero to
/// the end. The two sizes beside the end, one past the coordinates, an overflow of
/// binary32, a negative size and no number are each answered alike whatever asks.
#[test]
fn the_range_of_a_font_size_is_one_functions_answer() {
    use range::{font_size, Ranged, FONT_SIZE_END};
    assert_eq!((FONT_SIZE_END, END_UNITS), (END, (i32::MAX / 64 / 10) * 64));
    assert!(END_UNITS.checked_mul(10).is_some() && (END_UNITS + 64).checked_mul(10).is_none());
    let whole = |units: i32| Ranged { units, precise: 0 };
    let refused = Err(CoreFault::LayoutRefused(LayoutRefusalKey::FontRange));
    assert_eq!(LayoutRefusalKey::FontRange.key(), "layout.font-range");
    let sixty_fourths = |units: i32| font_size(f64::from(units) / 64.);
    assert_eq!(sixty_fourths(0), Ok(whole(0)));
    assert_eq!(sixty_fourths(END_UNITS - 1), Ok(whole(END_UNITS - 1)));
    assert_eq!(sixty_fourths(END_UNITS), Ok(whole(END_UNITS)));
    assert_eq!(sixty_fourths(END_UNITS + 1), refused);
    assert_eq!(sixty_fourths(i32::MAX), refused);
    assert_eq!(sixty_fourths(-1), refused);
    let binary32 = |points: f32| font_size(f64::from(points));
    assert_eq!(binary32(END - STEP), Ok(whole(END_UNITS - 16)));
    assert_eq!(binary32(END), Ok(whole(END_UNITS)));
    for outside in [END + STEP, f32::MAX, f32::MAX * 2., f32::NAN, -0.5] {
        assert_eq!(binary32(outside), refused, "{outside}");
    }
    // A size off the grid keeps its binary32 bits beside the nearest sixty-fourths.
    let off = 17.6f32;
    let kept = Ranged {
        units: 1126,
        precise: off.to_bits(),
    };
    assert_eq!(binary32(off), Ok(kept));
    // A body keeps the binary32 size, even if its layout units round to zero.
    assert!(BodyFont::at(off).unwrap().is_some());
    assert!(BodyFont::at(1. / 256.).unwrap().is_some());
    assert_eq!(BodyFont::at(0.), Ok(None));
    assert!(BodyFont::at(END).is_ok_and(|body| body.is_some()));
    for outside in [END + STEP, f32::INFINITY, f32::NAN, -1.] {
        assert_eq!(BodyFont::at(outside).err(), refused.err(), "{outside}");
    }
}
