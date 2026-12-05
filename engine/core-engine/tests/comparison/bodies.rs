//! The body font a host reports and the range of a font size (LLP 1190): each producer of
//! a size a plan can write, on both sides of the range's end against the current engine,
//! and a body off the 1/64-point grid.
use super::*;

/// The range's end: the largest font size, in points.
const END: f32 = exact_core::style_ir::range::FONT_SIZE_END;
/// One step of binary32 at the range's end, which is a step of the 1/64-point grid there.
const STEP: f32 = 0.25;
/// A multiple a plan's literal takes whose product with a size at the range's end
/// overflows binary32, and whose product with the 16-point body, and a line of that
/// size, are each still a binary32.
const BINARY32: &str = "1e37";
/// The line the comparison's measurer gives a text, in sizes.
const LINE: f32 = 1.2;
/// The one refusal of a size outside the range.
const RANGE: &str = "layout.font-range";

fn at(font: f32) -> Viewport {
    Viewport { font, ..VIEWPORT }
}

fn bodies(plan: &Plan, font: f32) -> Result<(Host<CoreEngine>, Host<CoreEngine>), String> {
    let core = CoreEngine::new(plan, 7, measured_at(at(font)))
        .map_err(|e| format!("core constructor: {e}"))?;
    Ok((Host::new(core, plan), reference_host_at(plan, at(font))?))
}

/// A row of the range's table: a producer of a font size at a point about the range's
/// end, as a plan writes it, the body the hosts resize to where the producer is the
/// body, and, for a size outside the range, the height the current engine lays the
/// row's subject out at, in binary32, or `REFUSED` where it refuses the size too.
struct Sized {
    producer: &'static str,
    point: &'static str,
    source: String,
    resize: Option<f32>,
    outside: Option<f32>,
}
/// The current engine refuses the row's size, as the core does.
const REFUSED: f32 = -1.;

/// The named styles' ends, by the kernel's reading: the body at which a style's size is
/// the largest under the range's end, one at which a style's size is the end, and the
/// body at which a style's size is the smallest past it, each body inside the range.
fn named_ends() -> [(&'static str, f32); 3] {
    use exact_style_api::css::relative::text_style_size;
    let styles = 0..exact_style_api::TEXT_STYLES.len() as u8;
    let bodies = || (1..=(END / STEP) as u32).rev().map(|n| n as f32 * STEP);
    let near = |id: u8| bodies().take_while(move |&b| text_style_size(id, b) > END - 64.);
    let read = |id: u8| near(id).map(move |b| (id, b, text_style_size(id, b)));
    let every = || styles.clone().flat_map(read);
    let under = every()
        .filter(|r| r.2 < END)
        .max_by(|a, b| a.2.total_cmp(&b.2));
    let at = every().find(|r| r.2 == END);
    let over = every()
        .filter(|r| r.2 > END)
        .min_by(|a, b| a.2.total_cmp(&b.2));
    [under, at, over].map(|found| {
        let (id, body, _) = found.expect("a named style at each end");
        (exact_style_api::TEXT_STYLES[usize::from(id)].name, body)
    })
}

/// Every producer of a font size a plan can write, at four or five points: a literal, an
/// `em` of the size above, a named style at a body, inheritance, a resize of the body,
/// and an `em` length. A percentage and a `calc` of a font size are operands no plan's
/// literal gives; the core's own table reads them (`exact-core`'s `font_range`).
fn sizes() -> Vec<Sized> {
    let row = |producer, point, body: &str, resize, outside| Sized {
        producer,
        point,
        source: format!("component App\n  view\n{body}\n"),
        resize,
        outside,
    };
    let mut rows = Vec::new();
    // A literal the current engine reads into binary32, where the step is a quarter
    // point at the end: the size just past it is the end's own binary32.
    let literals = [
        ("inside", "3355442.984375", None),
        ("end", "3355443", None),
        ("past", "3355443.015625", Some(END)),
        ("largest", "33554431.984375", Some(33_554_432.)),
    ];
    for (point, size, outside) in literals {
        let line = outside.map(|size| size * LINE);
        let text = format!("    text \"x\" font-size={size}");
        rows.push(row("literal", point, &text, None, line));
        let under = format!("    view font-size={size}\n      text \"x\"");
        rows.push(row("inheritance", point, &under, None, line));
    }
    // Where the product overflows binary32 the current engine keeps the value it
    // resolved before, the multiple of the 16-point body.
    let of = |base: f32, multiple: &str| Some(base * multiple.parse::<f32>().unwrap());
    let multiples = [
        ("inside", "0.99999994", None),
        ("end", "1", None),
        ("past", "1.0000001", of(END, "1.0000001")),
        ("overflow", BINARY32, of(16., BINARY32)),
    ];
    for (point, multiple, outside) in multiples {
        let line = outside.map(|size| size * LINE);
        let text =
            format!("    view font-size=3355443\n      text \"x\" font-size=\"{multiple}em\"");
        rows.push(row("em", point, &text, None, line));
    }
    let lengths = [
        ("inside", "9.999998", None),
        ("end", "10", None),
        ("past", "10.000001", of(END, "10.000001")),
        ("overflow", BINARY32, of(16., BINARY32)),
    ];
    for (point, multiple, outside) in lengths {
        let tall = format!("    view font-size=3355443 width=10 height=\"{multiple}em\"");
        rows.push(row("em length", point, &tall, None, outside));
    }
    let [under, at, over] = named_ends();
    let largest = ("large-title", END);
    let named = [
        ("inside", under, false),
        ("end", at, false),
        ("past", over, true),
        ("largest", largest, true),
    ];
    for (point, (style, body), outside) in named {
        let name = format!("-exact-{style}");
        let text = format!("    text \"x\" font-size=\"{name}\"");
        let line = outside.then(|| sized(&name, body) * LINE);
        rows.push(row("named", point, &text, Some(body), line));
    }
    let resized = [
        ("inside", END - STEP, None),
        ("end", END, None),
        ("past", END + STEP, Some((END + STEP) * LINE)),
        ("overflow", f32::INFINITY, Some(REFUSED)),
        ("no number", f32::NAN, Some(REFUSED)),
    ];
    for (point, body, outside) in resized {
        rows.push(row("body", point, "    text \"x\"", Some(body), outside));
    }
    rows
}

/// Every frame of a host's applied scene, and whether a revision waits to be taken.
fn held<E: Engine + Deadlines>(host: &mut Host<E>) -> (String, bool) {
    let waiting = host.engine.take_revision().expect("a readable revision");
    (
        format!("{:?}", frames_by_path(&host.scene)),
        waiting.is_some(),
    )
}

/// The range of a font size, against the current engine: 25 rows, six producers. A size
/// inside the range, to its end, opens or resizes on both engines with every frame
/// equal. A size outside it is refused by the core under the range's one name, as the
/// boot's refusal or the resize's: no revision is published and the applied scene is the
/// one before the turn; the refused sample is refused again, the sample before it is
/// accepted and changes nothing, and the resize after it gives the host the scene a
/// session that met no refusal gives. The current engine lays a finite size past the
/// end out, which is the difference `layout.difference.font-range` records: its witness
/// is each producer's rows past the end, where the current engine's revision is applied
/// and acknowledged and the subject stands at the height the row names.
#[test]
fn every_producer_of_a_font_size_meets_the_range_as_the_current_engine_or_by_its_name() {
    const KEY: &str = "layout.difference.font-range";
    let mut failures = Vec::new();
    let rows = sizes();
    for Sized {
        producer,
        point,
        source,
        resize,
        outside,
    } in &rows
    {
        let name = format!("{producer} {point}");
        let plan = contract::compile(source).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (mut core, mut current) = bodies(&plan, 16.).unwrap();
        let mut fail = |what: String| failures.push(format!("{name}: {what}"));
        // The current engine's publication of a size the core refuses: taken, applied
        // and acknowledged, with the subject at the row's height.
        let laid = |current: &mut Host<CoreEngine>, height: f32| {
            let received = current.receive();
            let found = subject(&current.scene);
            let witness = (received == Ok(Some(Verdict::Accepted))) && found == Some(height);
            (!witness).then(|| format!("current {received:?} {found:?}, where {height} is laid"))
        };
        let Some(body) = *resize else {
            // The size is the plan's: the boot commits on both or the core refuses it.
            let Some(height) = *outside else {
                let mut run = Run::default();
                open(&mut run, &mut core, &mut current);
                if run.refused || run.boot.is_some() || run.class() != 0 {
                    fail(format!("open {:?} {:?}", run.boot, run.every));
                }
                continue;
            };
            let opened = core.engine.open("/").map_err(|e| e.detail);
            let published = held(&mut core);
            let reference = current.engine.open("/").map_err(|e| e.detail);
            println!("{KEY} {name}: core {opened:?}, current {reference:?} {height}");
            if opened.as_ref().err().map(String::as_str) != Some(RANGE) || published.1 {
                fail(format!(
                    "core {opened:?}, a revision waiting: {}",
                    published.1
                ));
            }
            if reference.as_deref() != Ok("/") {
                fail(format!("current {reference:?}"));
            }
            if let Some(what) = laid(&mut current, height) {
                fail(what);
            }
            continue;
        };
        // The size follows the body: both open at 16 points and resize to it.
        let mut run = Run::default();
        open(&mut run, &mut core, &mut current);
        // At 16 points the line is 19.2 points, off the grid: the suite's unit class.
        if run.refused || run.class() > 1 {
            fail(format!("open {:?}", run.every));
            continue;
        }
        let mut run = Run::default();
        let before = held(&mut core);
        let verdicts = (
            core.engine.resize(at(body)),
            current.engine.resize(at(body)),
        );
        let named = core.engine.resize_refusal().map(|r| r.detail);
        let Some(height) = *outside else {
            run.checkpoint("resize", &mut core, &mut current);
            let committed = verdicts == (Verdict::Accepted, Verdict::Accepted);
            if !committed || named.is_some() || run.class() != 0 {
                fail(format!("{verdicts:?} {named:?} {:?}", run.every));
            }
            continue;
        };
        println!(
            "{KEY} {name}: core {:?} {named:?}, current {:?} {height}",
            verdicts.0, verdicts.1
        );
        let after = held(&mut core);
        if verdicts.0 == Verdict::Accepted || named.as_deref() != Some(RANGE) {
            fail(format!("core {:?} {named:?}", verdicts.0));
        }
        if after != before || after.1 {
            fail(format!(
                "the refused resize left {after:?}, from {before:?}"
            ));
        }
        // The engine holds no body it refused: the same sample is refused again.
        let again = core.engine.resize(at(body));
        let named = core.engine.resize_refusal().map(|r| r.detail);
        if again != verdicts.0 || named.as_deref() != Some(RANGE) {
            fail(format!("the refused sample again: {again:?} {named:?}"));
        }
        // The sample before is the one it has: accepted, and nothing to publish.
        let same = core.engine.resize(at(16.));
        let (named, after) = (core.engine.resize_refusal(), held(&mut core));
        if same != Verdict::Accepted || named.is_some() || after != before {
            fail(format!("the sample before: {same:?} {named:?} {after:?}"));
        }
        // A finite body past the end is the current engine's to lay out; one that is
        // no size it refuses as the core does, and publishes nothing.
        let reference = match height == REFUSED {
            false => (Verdict::Accepted, laid(&mut current, height)),
            true => {
                let nothing = current.receive();
                let kept = (nothing != Ok(None)).then(|| format!("current {nothing:?}"));
                (Verdict::AppRefused, kept)
            }
        };
        if verdicts.1 != reference.0 {
            fail(format!("current {:?}", verdicts.1));
        }
        if let Some(what) = reference.1 {
            fail(what);
        }
        // The session kept its body and its scene: the next resize commits from 16
        // points, and the host holds what a session that met no refusal gives it.
        let _ = current.engine.resize(at(16.));
        let _ = current.receive();
        let next = (core.engine.resize(at(20.)), current.engine.resize(at(20.)));
        run.checkpoint("the resize after", &mut core, &mut current);
        if next != (Verdict::Accepted, Verdict::Accepted) || run.class() > 1 {
            fail(format!("the resize after: {next:?} {:?}", run.every));
        }
        let (mut fresh, mut other) = bodies(&plan, 16.).unwrap();
        let mut unrefused = Run::default();
        open(&mut unrefused, &mut fresh, &mut other);
        let _ = (fresh.engine.resize(at(20.)), other.engine.resize(at(20.)));
        unrefused.checkpoint("no refusal", &mut fresh, &mut other);
        let given = |run: &Run| run.given.last().map(|given| given[0]);
        if given(&run).is_none() || given(&run) != given(&unrefused) {
            fail("the scene after is not the one a session with no refusal gives".into());
        }
    }
    println!("{} rows", rows.len());
    assert!(
        failures.is_empty(),
        "{} of {} rows:\n{}",
        failures.len(),
        rows.len(),
        failures.join("\n")
    );
    assert_eq!(rows.len(), 25);
    recorded(KEY);
}

/// The awaited record holds the difference by its key.
fn recorded(key: &str) {
    let awaited = include_str!("../../../core-plan/tests/awaited.tsv");
    assert!(
        awaited.lines().any(|l| l.split('\t').next() == Some(key)),
        "{key}: not in the awaited record"
    );
}

/// A web root of 17.6 pixels (110% of 16) is a body the web host reports and the current
/// engine lays out. The core's session takes a body on the 1/64-point grid alone:
/// 17.6 is between 17.59375 and 17.609375, so it refuses the construction and the
/// resize before a style is read, for a plain text as for a named one.
/// `session.difference.body-grid` records it. The core's verdicts are pinned and the
/// current engine's asserted beside them: that they differ is the witness. The refused
/// resize publishes no revision and leaves the scene the host applied.
#[test]
fn the_recorded_body_difference_pins_the_cores_refusal_of_a_web_root_of_17_6_pixels() {
    const KEY: &str = "session.difference.body-grid";
    let off_grid = 17.6f32;
    assert_ne!((off_grid * 64.).round() / 64., off_grid);
    for text in ["text \"x\"", "text \"x\" font-size=\"-exact-title1\""] {
        let source = format!("component App\n  view\n    {text}\n");
        let plan = contract::compile(&source).unwrap();
        let missing = exact_core_link::admit(&plan).unwrap().missing;
        assert!(missing.is_empty(), "{KEY}: refused {missing:?}");
        // Opened at the web root: the core refuses the construction.
        let constructed = CoreEngine::new(&plan, 7, measured_at(at(off_grid))).map(|_| ());
        let mut current = reference_host_at(&plan, at(off_grid)).unwrap();
        let opened = current.engine.open("/").map_err(|e| e.reason);
        println!("{KEY} {text}: core {constructed:?}, current {opened:?}");
        assert_eq!(
            constructed,
            Err("use a representable viewport and body font".into()),
            "{text}"
        );
        assert_eq!(opened.as_deref(), Ok("/"), "{text}");
        current.receive().unwrap();
        assert_eq!(line(&current.scene), sized(text, off_grid) * 1.2, "{text}");
        // Resized to it: the core refuses the sample and keeps its body.
        let (mut core, mut current) = bodies(&plan, 16.).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut current);
        let before = held(&mut core);
        let verdicts = (
            core.engine.resize(at(off_grid)),
            current.engine.resize(at(off_grid)),
        );
        println!(
            "{KEY} {text}: resize core {:?}, current {:?}",
            verdicts.0, verdicts.1
        );
        assert_eq!(verdicts, (Verdict::AppRefused, Verdict::Accepted), "{text}");
        assert_eq!(core.engine.resize_refusal(), None);
        // The refused resize publishes no revision and leaves the applied scene.
        assert_eq!(
            (held(&mut core), before.1),
            (before.clone(), false),
            "{text}"
        );
        current.receive().unwrap();
        let kept = line(&core.scene) - sized(text, 16.) * 1.2;
        assert!(kept.abs() <= 1. / 64., "{text}: {kept}");
        assert_eq!(line(&current.scene), sized(text, off_grid) * 1.2, "{text}");
    }
    recorded(KEY);
}

/// The size the kernel gives a text at a body: the body's, or its named style's row.
fn sized(text: &str, body: f32) -> f32 {
    use exact_style_api::css::relative::{text_style, text_style_size};
    let named = text
        .find("-exact-")
        .map(|at| text[at..].trim_end_matches('"'));
    match named {
        Some(name) => text_style_size(text_style(name).unwrap(), body),
        None => body,
    }
}

/// The height of a row's subject: the text that reads "x", or the box 10 points wide
/// that an `em` length makes tall.
fn subject(scene: &Snapshot) -> Option<f32> {
    let tables = scene.tables();
    let shows = |item: &&exact_scene::Item| {
        scene
            .row::<exact_scene::Text>(item.node.node)
            .is_some_and(|(_, shown)| shown == "x")
    };
    let text = tables.items.iter().find(shows);
    let tall = || tables.items.iter().find(|item| item.node.width == 10.);
    text.or_else(tall).map(|item| item.node.height)
}

/// The line the comparison's measurer gives the text that reads "x": 1.2 times its size.
fn line(scene: &Snapshot) -> f32 {
    let shows = |item: &&exact_scene::Item| {
        scene
            .row::<exact_scene::Text>(item.node.node)
            .is_some_and(|(_, shown)| shown == "x")
    };
    let tables = scene.tables();
    tables
        .items
        .iter()
        .find(shows)
        .expect("the text")
        .node
        .height
}
