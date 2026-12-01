//! An integer reference for the scroll-size comparison, held equal to the
//! suite's function on every pair near every getter boundary it names.
use super::{units, verdicts as judge, Field, Recorded, Scroll, Site, Verdicts};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

/// The getter in integers alone: the pixel nearest `count` sixty-fourths,
/// a half going up.
fn pixel(count: i64) -> i64 {
    let (whole, rest) = (count.div_euclid(64), count.rem_euclid(64));
    whole + i64::from(rest >= 32)
}

/// `m` rounded to binary32's 24 significant bits, ties to even.
fn binary32(m: i64) -> i64 {
    let magnitude = m.unsigned_abs();
    let bits = u64::BITS - magnitude.leading_zeros();
    if bits <= 24 {
        return m;
    }
    let shift = bits - 24;
    let (mut kept, rest) = (magnitude >> shift, magnitude & ((1 << shift) - 1));
    let half = 1 << (shift - 1);
    if rest > half || (rest == half && kept % 2 == 1) {
        kept += 1;
    }
    let rounded = (kept << shift) as i64;
    if m < 0 {
        -rounded
    } else {
        rounded
    }
}

/// The reference recording: a getter's whole pixel, an extent of `halves`
/// 128ths of a pixel, or a whole pixel that is its own extent.
#[derive(Clone, Copy, Debug)]
enum Reference {
    Getter(i64),
    Halves(i64),
    Whole(i64),
}

fn reference(recorded: Reference, extent: i64, browser: Option<i64>) -> Verdicts {
    let engine = pixel(extent);
    let order = |engine: i64, recorded: i64| {
        if engine == recorded {
            Scroll::Agrees
        } else if engine < recorded {
            Scroll::Differs(Ordering::Less)
        } else {
            Scroll::Differs(Ordering::Greater)
        }
    };
    let against = |recorded: i64| order(engine, recorded);
    match recorded {
        Reference::Whole(read) => Verdicts {
            scroll: order(extent, 64 * read),
            field: if binary32(2 * extent) == binary32(128 * read) {
                Field::Exact
            } else {
                Field::None
            },
        },
        Reference::Getter(read) => Verdicts {
            scroll: against(read),
            field: if engine == read {
                Field::Exact
            } else {
                Field::None
            },
        },
        Reference::Halves(halves) => {
            // The layout units within one unit of the recording: the browser
            // holds one of them.
            let mut candidates: Vec<i64> = (halves.div_euclid(2) - 1..=halves.div_euclid(2) + 1)
                .filter(|unit| (2 * unit - halves).abs() < 2)
                .map(pixel)
                .collect();
            candidates.dedup();
            let scroll = match candidates[..] {
                [only] => against(only),
                [low, high] if engine < low || engine > high => against(low),
                [low, high] => match browser {
                    Some(read) if read == low || read == high => against(read),
                    _ => Scroll::Unread,
                },
                _ => unreachable!("{candidates:?}"),
            };
            let field = if binary32(2 * extent) == binary32(halves) {
                Field::Exact
            } else if halves % 2 != 0 && (2 * extent - halves).abs() <= 1 {
                Field::Unit
            } else {
                Field::None
            };
            Verdicts { scroll, field }
        }
    }
}

fn function(recorded: Reference, extent: i64, browser: Option<i64>) -> Verdicts {
    let recorded = match recorded {
        Reference::Getter(read) => Recorded::Getter(read),
        Reference::Halves(halves) => Recorded::Extent(halves as f64 / 128.),
        Reference::Whole(read) => Recorded::Whole(read),
    };
    judge(recorded, extent, browser)
}

/// The pixels whose half `n + 0.5` the enumeration straddles. A scroll
/// extent is never negative (both the browser and the engine floor it at the
/// padding box); the negative boundaries hold the function's arithmetic
/// below zero all the same. The last is the largest boundary a layout unit
/// holds: `i32::MAX` units are 33,554,431.984375 px.
const BOUNDARIES: [i64; 19] = [
    -3, -2, -1, 0, 1, 2, 3, 4, 250, 65_535, 65_536, 131_071, 131_072, 262_143, 262_144, 16_777_215,
    16_777_216, 16_777_217, 33_554_431,
];

/// Layout units each side of a boundary.
const REACH: i64 = 6;

/// The inputs `rule` gives other verdicts than the reference on, and the
/// pairs enumerated: every recorded value on the 1/128 px grid, four getter
/// readings and four whole recordings against every engine extent within
/// `REACH` units of each boundary and at each of the four whole pixels
/// around it that a layout unit holds (a getter reading judged as an
/// extent, as the source check and a departure's getter reading judge it),
/// each with five browser readings.
fn disagreements(rule: impl Fn(Reference, i64, Option<i64>) -> Verdicts) -> (usize, usize) {
    let (mut pairs, mut differing) = (0, 0);
    for n in BOUNDARIES {
        let boundary = 64 * n + 32;
        assert!(boundary + REACH <= i64::from(i32::MAX));
        let whole = (n - 1..=n + 2)
            .map(|pixel| 64 * pixel)
            .filter(|&extent| i32::try_from(extent).is_ok());
        for extent in (boundary - REACH..=boundary + REACH).chain(whole) {
            let mut recordings: Vec<_> = (2 * (boundary - REACH)..=2 * (boundary + REACH))
                .map(Reference::Halves)
                .collect();
            recordings.extend((n - 1..=n + 2).map(Reference::Getter));
            recordings.extend((n - 1..=n + 2).map(Reference::Whole));
            for recorded in recordings {
                pairs += 1;
                for browser in [None, Some(n - 1), Some(n), Some(n + 1), Some(n + 2)] {
                    let want = reference(recorded, extent, browser);
                    differing += usize::from(rule(recorded, extent, browser) != want);
                }
            }
        }
    }
    (pairs, differing)
}

#[test]
fn the_function_and_the_integer_reference_agree_at_every_boundary() {
    assert_eq!(pixel(i64::from(i32::MAX)), 33_554_432);
    // 19 boundaries, 13 engine extents near each and 4 at whole pixels
    // (less the 2 beyond `i32::MAX` units at the last), against 25 recorded
    // extents, 4 getter readings and 4 whole recordings: 10,593 pairs,
    // each with five browser readings. 7,163 of them are the earlier
    // enumeration's.
    assert_eq!(disagreements(function), ((19 * 17 - 2) * (25 + 4 + 4), 0));
    assert_eq!((19 * 17 - 2) * (25 + 4 + 4), 10_593);
}

/// The earlier rules, each refused somewhere on the enumeration.
#[test]
fn the_enumeration_refuses_each_earlier_rule() {
    let scroll = |verdicts: Verdicts, scroll| Verdicts { scroll, ..verdicts };
    let ordered = |engine: i64, recorded: i64| match engine.cmp(&recorded) {
        Ordering::Equal => Scroll::Agrees,
        order => Scroll::Differs(order),
    };
    // The recording-unit bit stands in for the getter.
    let unit_stands_in = |recorded, extent, browser| {
        let verdicts = function(recorded, extent, browser);
        match verdicts.field {
            Field::Unit => scroll(verdicts, Scroll::Agrees),
            _ => verdicts,
        }
    };
    // Getter integers compared through binary32.
    let single_precision = |recorded, extent, browser| {
        let verdicts = function(recorded, extent, browser);
        match recorded {
            Reference::Getter(read) if pixel(extent) as f32 == read as f32 => {
                scroll(verdicts, Scroll::Agrees)
            }
            _ => verdicts,
        }
    };
    // An off-grid recording rounded as if the browser held it.
    let recording_rounds_itself = |recorded, extent, browser| {
        let verdicts = function(recorded, extent, browser);
        match recorded {
            Reference::Halves(halves) => scroll(
                verdicts,
                ordered(pixel(extent), (halves + 64).div_euclid(128)),
            ),
            _ => verdicts,
        }
    };
    // A half going to the even pixel.
    let half_to_even = |recorded, extent: i64, browser| {
        let verdicts = function(recorded, extent, browser);
        let even = |count: i64| {
            let pixel = pixel(count);
            pixel - i64::from(count.rem_euclid(64) == 32 && pixel % 2 != 0)
        };
        match recorded {
            Reference::Getter(read) => scroll(verdicts, ordered(even(extent), read)),
            _ => verdicts,
        }
    };
    // A whole recording agreeing by its getter and binary32, a layout unit
    // apart.
    let whole_by_getter = |recorded, extent: i64, browser| {
        let verdicts = function(recorded, extent, browser);
        match recorded {
            Reference::Whole(read)
                if pixel(extent) == read && binary32(2 * extent) == binary32(128 * read) =>
            {
                scroll(verdicts, Scroll::Agrees)
            }
            _ => verdicts,
        }
    };
    for (name, refused) in [
        ("whole by getter", disagreements(whole_by_getter).1),
        ("unit stands in", disagreements(unit_stands_in).1),
        ("single precision", disagreements(single_precision).1),
        (
            "recording rounds itself",
            disagreements(recording_rounds_itself).1,
        ),
        ("half to even", disagreements(half_to_even).1),
    ] {
        assert!(refused > 0, "{name}");
    }
}

#[test]
fn the_named_edges_take_both_verdicts_apart() {
    let units = |px: f64| units(px).unwrap();
    let extent =
        |px: f64, engine: f64, browser| judge(Recorded::Extent(px), units(engine), browser);
    let verdicts = |scroll, field| Verdicts { scroll, field };
    let (agrees, below, above) = (
        Scroll::Agrees,
        Scroll::Differs(Ordering::Less),
        Scroll::Differs(Ordering::Greater),
    );
    // An exact half goes up, never to the even pixel.
    assert_eq!(super::getter(units(250.5)), 251);
    assert_eq!(super::getter(units(251.5)), 252);
    assert_eq!(
        judge(Recorded::Getter(250), units(250.5), None),
        verdicts(above, Field::None)
    );
    // A whole-pixel fixture's 250 against 250.25 px: one getter, no field;
    // as the fixture's own extent it differs.
    assert_eq!(extent(250., 250.25, None), verdicts(agrees, Field::None));
    assert_eq!(
        judge(Recorded::Whole(250), units(250.25), None),
        verdicts(above, Field::None)
    );
    // A whole 262,144 against 262,144.015625 px: one getter and one binary32
    // value, a layout unit apart. The field verdict keeps the field.
    assert_eq!(
        judge(Recorded::Whole(262_144), units(262_144.015_625), None),
        verdicts(above, Field::Exact)
    );
    assert_eq!(
        judge(Recorded::Whole(262_144), units(262_144.), None),
        verdicts(agrees, Field::Exact)
    );
    // Two getters one binary32 value: the field agrees, the scroll differs.
    assert_eq!(
        extent(262_144.5, 262_144.484_375, None),
        verdicts(below, Field::Exact)
    );
    // An off-grid midpoint: both neighbours earn the unit, and only the
    // browser's getter tells which one it reads.
    for (engine, read) in [(250.484_375, 250), (250.5, 251)] {
        assert_eq!(
            extent(250.492_187_5, engine, None),
            verdicts(Scroll::Unread, Field::Unit)
        );
        assert_eq!(
            extent(250.492_187_5, engine, Some(read)),
            verdicts(agrees, Field::Unit)
        );
    }
    assert_eq!(
        extent(250.492_187_5, 250.5, Some(250)),
        verdicts(above, Field::Unit)
    );
    // A browser reading off both neighbours resolves nothing, and an engine
    // reading neither differs without one.
    assert_eq!(
        extent(250.492_187_5, 250.5, Some(252)),
        verdicts(Scroll::Unread, Field::Unit)
    );
    assert_eq!(
        extent(250.492_187_5, 251.5, None),
        verdicts(above, Field::None)
    );
    // The recording that the pinned browser reads as 9 with the solver.
    assert_eq!(
        extent(8.494_756_698_608_398, 8.5, None),
        verdicts(Scroll::Unread, Field::Unit)
    );
    assert_eq!(
        extent(8.494_756_698_608_398, 8.5, Some(9)),
        verdicts(agrees, Field::Unit)
    );
    // Two getter integers that binary32 makes one value.
    assert_eq!(16_777_216_f32, 16_777_217_f32);
    assert_eq!(
        judge(Recorded::Getter(16_777_216), units(16_777_217.), None),
        verdicts(above, Field::None)
    );
}

/// A place outside this module that classes or compares a scroll extent:
/// the `Site` it passes to `judge`, the file and function that pass it,
/// what it compares, and its own path run on a seed pair it must refuse.
struct Place {
    site: Site,
    file: &'static str,
    function: &'static str,
    compares: &'static str,
    /// True when the place's path refuses its seed pair.
    refuses: fn() -> bool,
}

/// A scroll container whose children, side by side, are `widths` px wide:
/// its content width is their sum. The style holds a width in binary32, so
/// an extent finer than that is a sum.
fn wide(widths: &[&str]) -> crate::Case {
    use crate::Node;
    let mut nodes = vec![Node::view(
        1,
        None,
        "display:flex;width:220px;height:110px;overflow:auto".into(),
    )];
    for (id, width) in (2..).zip(widths) {
        nodes.push(Node::view(
            id,
            Some(1),
            format!("width:{width}px;height:10px;flex-shrink:0"),
        ));
    }
    crate::Case {
        nodes,
        ..Default::default()
    }
}

/// Every place, with its seed: each a pair that an earlier or a
/// single-precision rule accepted.
fn places() -> Vec<Place> {
    use crate::{departures, Outcome};
    vec![
        Place {
            site: Site::EngineExtent,
            file: "engine.rs",
            function: "compare_fields",
            compares: "a recorded extent, or a whole-pixel fixture's own extent, with the engine's",
            // A whole 262,144 px against 262,144.015625 px.
            refuses: || {
                let mut case = wide(&["262144", "0.015625"]);
                case.scroll_sizes = true;
                case.expected = vec![(1, [0., 0., 220., 110., 262_144., 110.].map(Some))];
                let frames = crate::engine::frames(&case).unwrap();
                crate::engine::compare(&case, &case.expected, &frames, 0.)
                    == Outcome::Differs(
                        "#1 content-width expected 262144 got 262144.015625".into(),
                    )
            },
        },
        Place {
            site: Site::ColumnGetter,
            file: "columns.rs",
            function: "getters",
            compares: "a captured getter with a column box's extent, its fragments summed in layout units",
            // A getter of 16,777,216 against 16,777,217 px.
            refuses: || {
                let mut fields = crate::agreements::Fields::default();
                let mut judge = crate::agreements::Judge::new(&mut fields);
                let extent = [units(16_777_217.).unwrap(), units(30.).unwrap()];
                crate::columns::getters(2, &[[16_777_216., 30.]], Some(extent), &mut judge);
                judge.finish() != Outcome::Matched
            },
        },
        Place {
            site: Site::FixtureGetter,
            file: "fixture_geometry.rs",
            function: "compare",
            compares: "a supplementary capture's getter with the engine's extent",
            // A captured 16,777,216 against an engine extent of 16,777,217 px.
            refuses: || {
                use crate::fixture_geometry::{BoxReading, Capture};
                let case = wide(&["16777216", "1"]);
                let frames = crate::engine::frames(&case).unwrap();
                let frame = frames.fixture_box(1);
                let (port, extents) = frame.scroll.unwrap();
                let capture = Capture {
                    binding: 0,
                    boxes: vec![
                        BoxReading(1, frame.rect.unwrap(), Some((port, [16_777_216., extents[1]])), None, None),
                        BoxReading(2, frames.fixture_box(2).rect.unwrap(), None, None, None),
                        BoxReading(3, frames.fixture_box(3).rect.unwrap(), None, None, None),
                    ],
                };
                let outcome = capture.compare(&frames, &mut Default::default());
                extents[0] == 16_777_217.
                    && outcome
                        == Outcome::Differs("#1 scroll width expected 16777216 got 16777217".into())
            },
        },
        Place {
            site: Site::FixtureSource,
            file: "fixture_geometry.rs",
            function: "check_source",
            compares: "a source's recorded extent with the supplementary capture's getter",
            // A recorded 16,777,217 px against a captured 16,777,216.
            refuses: || {
                use crate::fixture_geometry::{BoxReading, Capture};
                let mut case = crate::corpus::RecordedCase::default();
                case.nodes.push(crate::Node::view(1, None, String::new()));
                case.expected.push((1, [None, None, None, None, Some(16_777_217.), None]));
                let capture = Capture {
                    binding: 0,
                    boxes: vec![BoxReading(1, [0.; 4], Some(([0.; 4], [16_777_216., 0.])), None, None)],
                };
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    capture.check_source("seed", &case)
                }))
                .is_err()
            },
        },
        Place {
            site: Site::DepartureGetter,
            file: "departures.rs",
            function: "getter_reads",
            compares: "a stored getter reading with a solver extent or a recorded extent",
            // A reading of 16,777,216 against a solver extent of 16,777,217 px.
            refuses: || {
                let reading = departures::Reading::WholePixel(None);
                !departures::reads(16_777_216., 16_777_217., reading, departures::Side::Solver)
            },
        },
        Place {
            site: Site::ExactEnd,
            file: "departures.rs",
            function: "reads_extent",
            compares: "an exact scroll end with a solver extent or a recorded extent, by both verdicts",
            // An end of 262,144.5 px against a solver extent of 262,144.484375 px.
            refuses: || {
                let (exact, solver) = (departures::Reading::Exact, departures::Side::Solver);
                !departures::reads_extent(262_144.5, 262_144.484_375, exact, solver)
            },
        },
        Place {
            site: Site::ExtentEdge,
            file: "extent_edge.rs",
            function: "measured",
            compares: "a child's border end with the owner's getter, fixing an exact end or a minimum",
            // A border end of 86.25 px against a getter of 85.
            refuses: || {
                let (case, mut boxes) = edge_case();
                let read = crate::extent_edge::measured(&case, &boxes, 1, 0).is_some();
                boxes.get_mut(&2).unwrap().frame.as_mut().unwrap()[2] = 16.25;
                read && crate::extent_edge::measured(&case, &boxes, 1, 0).is_none()
            },
        },
        Place {
            site: Site::OffsetEnd,
            file: "offset_extent.rs",
            function: "endpoint",
            compares: "the getters under signed one-pixel offsets with the end they imply",
            // One getter of 196 where the end implies 199.
            refuses: || {
                let getters: Vec<_> = (-64..=64)
                    .map(|u| (198.218_75 + f64::from(u) / 64.).round())
                    .collect();
                let mut broken = getters.clone();
                broken[100] = 196.;
                crate::offset_extent::endpoint(198., &getters).is_some()
                    && crate::offset_extent::endpoint(198., &broken).is_none()
            },
        },
        Place {
            site: Site::WordEnd,
            file: "word_extent.rs",
            function: "end",
            compares: "an inline word's end with its owner's getter",
            // A word end of 86.25 px against a getter of 85.
            refuses: || {
                let word = crate::word_extent::Word {
                    owner: 1,
                    text: 2,
                    inline: 3,
                    page: String::new(),
                };
                let before = HashMap::from([(1, measured([10., 0., 35., 10.], 85.)), (2, measured([20., 0., 20., 10.], 20.))]);
                let after = |width| {
                    let mut after = before.clone();
                    after.insert(3, measured([20., 0., width, 10.], width));
                    after
                };
                word.end(&before, &after(75.25)).is_some() && word.end(&before, &after(76.25)).is_none()
            },
        },
        Place {
            site: Site::RedrawnGetter,
            file: "clamp_evidence.rs",
            function: "same_page_getter",
            compares: "the redrawn getter with the original page's recorded getter",
            refuses: || !crate::clamp_evidence::same_page_getter(16_777_216., 16_777_217.),
        },
        Place {
            site: Site::SupersededField,
            file: "superseded.rs",
            function: "at_measurement",
            compares: "the solver extent at the precision of the protected browser measurement",
            refuses: || !crate::superseded::at_measurement("content-height", 262144., departures::Reading::WholePixel(None), 262144.5),
        },
        Place {
            site: Site::ParagraphExtent,
            file: "replaced_paragraph.rs",
            function: "same_scroll_extent",
            compares: "the clamped and full paragraphs' scroll extents in layout units",
            refuses: || !crate::clamp_evidence::replaced_paragraph::same_scroll_extent(262144., 262144.015625),
        },
        Place {
            site: Site::ClientPort,
            file: "flex_geometry.rs",
            function: "client_reads",
            compares: "the client rectangle getters with the measured inside border edges",
            refuses: || !crate::fixture_geometry::flex::client_reads(100., 100.5),
        },
        Place {
            site: Site::AnonymousEnd,
            file: "anonymous_extent.rs",
            function: "within_getter",
            compares: "the measured anonymous line end with its owner's scroll getter",
            refuses: || !crate::anonymous_extent::within_getter(262144.5, 262144.),
        },
        Place {
            site: Site::PriorExtent,
            file: "clamp_evidence.rs",
            function: "prior_source_edge",
            compares: "an earlier difference's content extent, by the field verdict, as a difference that a repair removed",
            // An earlier 262,144.5 px against 262,144.484375 px: one binary32 value.
            refuses: || {
                let expected = vec![(1, [0., 0., 10., 10., 262_144.5, 10.].map(Some))];
                let earlier = |got| format!("turn 0 #1 content-width expected 262144.5 got {got}");
                let prior = crate::clamp_evidence::prior_source_edge;
                prior(&earlier("262144.484375"), &expected).is_none()
                    && prior(&earlier("262144.4375"), &expected).is_some()
            },
        },
    ]
}

fn measured(frame: [f64; 4], width: f64) -> crate::attribution::Measured {
    crate::attribution::Measured {
        frame: Some(frame),
        scroll: [width, frame[3]],
        minimum: None,
        offset: None,
        border: [0.; 4],
        rects: 1,
        pieces: vec![],
    }
}

/// A flex owner whose image child's border ends at 85.25 px, read as 85.
fn edge_case() -> (crate::Case, HashMap<u32, crate::attribution::Measured>) {
    use crate::Node;
    let case = crate::Case {
        nodes: vec![
            Node::view(1, None, "display:flex".into()),
            Node {
                kind: "Image".into(),
                ..Node::view(2, Some(1), "".into())
            },
            Node {
                kind: "Text".into(),
                text: "x".into(),
                ..Node::view(3, Some(1), "".into())
            },
        ],
        ..Default::default()
    };
    let boxes = HashMap::from([
        (1, measured([10., 0., 35., 20.], 85.)),
        (2, measured([80., 0., 15.25, 10.], 15.)),
        (3, measured([10., 0., 20., 10.], 20.)),
    ]);
    (case, boxes)
}

/// Each `Site::` name the sources pass, with the file and the function
/// that pass it. A function is the nearest `fn` a line opens above.
fn passed(sources: &[(String, String)]) -> BTreeMap<String, Vec<(String, String)>> {
    let mut found: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (file, text) in sources {
        let mut function = String::new();
        for line in text.lines() {
            let opened = line.trim_start();
            let opened = ["pub(super) ", "pub(crate) ", "pub "]
                .iter()
                .find_map(|p| opened.strip_prefix(p))
                .unwrap_or(opened);
            if let Some(rest) = opened.strip_prefix("fn ") {
                function = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
            }
            for (at, _) in line.match_indices("Site::") {
                let name = line[at + "Site::".len()..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                found
                    .entry(name)
                    .or_default()
                    .push((file.clone(), function.clone()));
            }
        }
    }
    found
}

/// The suite's sources outside this module.
fn sources() -> Vec<(String, String)> {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut out = Vec::new();
    let mut pending = vec![directory];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                pending.push(path);
            } else if name.ends_with(".rs") && !name.starts_with("scroll_size") {
                out.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    out
}

/// The places that are not as the table names them: each table row's site
/// must be passed once, by its file and function, and every site passed
/// must be a row.
fn unnamed(places: &[Place], sources: &[(String, String)]) -> Vec<String> {
    let mut found = passed(sources);
    let mut wrong = Vec::new();
    for place in places {
        let name = format!("{:?}", place.site);
        let want = vec![(place.file.to_owned(), place.function.to_owned())];
        match found.remove(&name) {
            Some(at) if at == want => (),
            at => wrong.push(format!("{name}: passed at {at:?}, named at {want:?}")),
        }
    }
    wrong.extend(
        found
            .into_iter()
            .map(|(name, at)| format!("{name}: unnamed, passed at {at:?}")),
    );
    wrong
}

/// Every place outside `scroll_size` that classes or compares a scroll
/// extent asks `judge`, which requires the caller's `Site`. The table names
/// each site's file, function and comparison, and runs the place's own path
/// on a seed pair it must refuse. The sources are read here: each site must
/// be passed exactly once, where its row says, and a site passed anywhere
/// the table does not name fails. Seeds: a second caller of a named site,
/// and a site the table lacks, are each found.
#[test]
fn every_place_that_compares_a_scroll_extent_is_named() {
    let places = places();
    assert_eq!(places.len(), 15);
    let sources = sources();
    assert_eq!(unnamed(&places, &sources), Vec::<String>::new());
    for place in &places {
        assert!(
            (place.refuses)(),
            "{:?} in {}::{} ({}) accepts its seed",
            place.site,
            place.file,
            place.function,
            place.compares
        );
    }
    for seeded in [
        "fn elsewhere() {\n    judge(Site::ExactEnd, recorded, extent, None);\n}",
        "fn elsewhere() {\n    judge(Site::Unnamed, recorded, extent, None);\n}",
    ] {
        let mut sources = sources.clone();
        sources.push(("seeded.rs".into(), seeded.into()));
        assert_eq!(unnamed(&places, &sources).len(), 1, "{seeded}");
    }
}
