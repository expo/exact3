//! Checks of the attribution: the browser-backed runs (hourly), the stored
//! evidence against the ledger and the current pages (blocking), and the
//! comparison's one rounding rule.
use super::attribution::{self, Compared, Measured, Reading, Side, Values};
use super::{departures, document, ledger_path, Case, Outcome};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

#[path = "scroll_getters.rs"]
mod getters;
#[path = "attribution_summary.rs"]
mod summary;

/// Attributes a class of recorded cases by the pinned browser and compares
/// the result with the stored files, refusing every changed, added or lost
/// row in one run. `EXACT_ATTRIBUTION` selects the class: `fairness` (300
/// matched turns spread over the formatting contexts, each of which must read
/// browser = solver = recording on a page that is the recorded document) or
/// `differs` (every differing and departing generated case, each page checked
/// against the recorded document). `EXACT_ATTRIBUTION_REFRESH=1` rewrites
/// the stored rows.
#[test]
#[ignore = "requires Bun, the pinned browser and the pinned Ahem"]
fn attribution_by_the_pinned_browser() {
    let class = std::env::var("EXACT_ATTRIBUTION").unwrap_or_else(|_| "differs".into());
    let refresh = std::env::var("EXACT_ATTRIBUTION_REFRESH").as_deref() == Ok("1");
    let drawn = match class.as_str() {
        "fairness" => attribution::matched_turns(300),
        "differs" => attribution::differing_turns(&["differs", "departs", "recording"]),
        other => panic!("unknown attribution class {other}"),
    };
    // `EXACT_ATTRIBUTION_PAGES=<directory>` writes each page, by digest, to
    // open in the browser by hand.
    if let Some(dir) = std::env::var_os("EXACT_ATTRIBUTION_PAGES") {
        for d in &drawn {
            let name = format!("{:016x}.html", departures::digest(&d.page));
            std::fs::write(Path::new(&dir).join(name), &d.page).unwrap();
        }
    }
    let mut browser = attribution::Browser::start().unwrap();
    let results = attribution::attribute(&mut browser, &drawn).unwrap();
    // Check for a measured departure before applying the recording-only rule.
    let (drawn, results): (Vec<_>, Vec<_>) = drawn
        .into_iter()
        .zip(results)
        .filter(|(d, a)| !d.recording_only || a.class == "departs")
        .unzip();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut rows = Vec::new();
    // The document check, by cluster: every differing case is checked.
    let mut checked: BTreeMap<String, [usize; 2]> = BTreeMap::new();
    for (d, a) in drawn.iter().zip(&results) {
        *counts.entry(a.class).or_default() += 1;
        let row = attribution::record(d, a);
        println!("{row}");
        let cluster = match a.browser_solver.first() {
            Some(first) if a.class != "departs" => attribution::cluster(&d.case, first),
            _ => a.class.to_owned(),
        };
        let entry = checked.entry(cluster).or_default();
        entry[0] += 1;
        entry[1] += usize::from(
            a.reason
                .starts_with("the page is not the recorded document"),
        );
        rows.push(row);
    }
    for (cluster, [cases, refused]) in &checked {
        println!("document check: {cluster}: {refused} of {cases} pages refused");
    }
    println!("attribution {class}: {counts:?}");
    let unfair: Vec<_> = rows.iter().filter(|r| r.contains("\tunfair\t")).collect();
    if class == "fairness" {
        assert_eq!(
            drawn.len(),
            300,
            "fewer matched turns than the fairness run needs"
        );
        assert!(unfair.is_empty(), "{} unfair turns", unfair.len());
        // Seed: a page builder that drops every padding is refused on most
        // of the turns that have one.
        let seeded: Vec<_> = drawn
            .into_iter()
            .filter(|d| d.page.contains("padding-"))
            .map(|mut d| {
                d.page = d.page.replace("padding-", "dropped-padding-");
                d
            })
            .collect();
        let refused = attribution::attribute(&mut browser, &seeded)
            .unwrap()
            .iter()
            .filter(|a| a.class == "unfair")
            .count();
        println!(
            "seeded page builder: {refused} of {} turns with a padding refused",
            seeded.len()
        );
        assert!(refused * 2 > seeded.len() && seeded.len() >= 100);
        return;
    }
    let header = "# case\tturn\tclass\tpage\tsolver against recording\tbrowser against solver\tbrowser against recording\tunresolved\tcluster or reason\tdisputed reading\ttext advance control";
    let written = format!(
        "{}\n{header}\n{}\n",
        attribution::script_line(attribution::script_digest()),
        rows.join("\n")
    );
    let mut departed: Vec<_> = results.iter().filter_map(|a| a.departure.clone()).collect();
    departed.sort();
    let departures = format!(
        "{}\n# case\tfirst difference\tbrowser value\treading\tpage digest\n{}\n",
        attribution::script_line(attribution::script_digest()),
        departed.join("\n")
    );
    let inputs = stored_inputs(&drawn);
    if refresh {
        assert!(unfair.is_empty(), "{} unfair pages", unfair.len());
        std::fs::write(inputs_path(), inputs).unwrap();
        std::fs::write(attribution::path(), written).unwrap();
        std::fs::write(departures::path(), departures).unwrap();
        return;
    }
    let mut changed = changes(
        &std::fs::read_to_string(attribution::path()).unwrap_or_default(),
        &written,
    );
    if std::fs::read_to_string(inputs_path()).unwrap_or_default() != inputs {
        changed.push("the stored case inputs differ from their generated turns".to_owned());
    }
    changed.extend(changes(
        &std::fs::read_to_string(departures::path()).unwrap_or_default(),
        &departures,
    ));
    assert!(
        changed.is_empty() && unfair.is_empty(),
        "{} unfair pages; {} changed rows:\n{}",
        unfair.len(),
        changed.len(),
        changed.join("\n")
    );
}

fn changes(stored: &str, current: &str) -> Vec<String> {
    let (s, c): (BTreeSet<&str>, BTreeSet<&str>) =
        (stored.lines().collect(), current.lines().collect());
    let mut out: Vec<String> = c.difference(&s).map(|r| format!("now {r}")).collect();
    out.extend(s.difference(&c).map(|r| format!("stored {r}")));
    if out.is_empty() && stored != current {
        out.push("the same rows in another order or repeated".into());
    }
    out
}

/// Each fixture's page, measured by the pinned browser, gives the recorded
/// document's coordinate and passes the document check. Seed: the page with
/// a static root measures the offer's coordinate and is refused.
#[test]
#[ignore = "requires Bun, the pinned browser and the pinned Ahem"]
fn the_page_is_the_recorded_document() {
    let mut browser = attribution::Browser::start().unwrap();
    let mut pages = Vec::new();
    let mut cases = Vec::new();
    for f in &document::FIXTURES {
        let (case, _) = document::fixture_turn(f);
        let page = departures::page(&case);
        pages.push(departures::page_with(&case, false));
        pages.push(page);
        cases.push(case);
    }
    let measured = browser.measure(&pages).unwrap();
    let mut failures = Vec::new();
    for (i, f) in document::FIXTURES.iter().enumerate() {
        let (seeded, page) = (&measured[2 * i], &measured[2 * i + 1]);
        let at = |m: &HashMap<u32, Measured>| m[&f.id].frame.unwrap()[f.axis];
        if at(page) != f.document || !document::check(&cases[i], page).is_empty() {
            failures.push(format!(
                "{} {:x} turn {}: page {} document {} ({:?})",
                f.family,
                f.seed,
                f.turn,
                at(page),
                f.document,
                document::check(&cases[i], page)
            ));
        }
        if at(seeded) != f.static_root_page || document::check(&cases[i], seeded).is_empty() {
            failures.push(format!(
                "{} {:x} turn {}: the static-root seed measures {}",
                f.family,
                f.seed,
                f.turn,
                at(seeded)
            ));
        }
    }
    // The static-root seed reads 60 at a recorded extent of 60.5.
    for baseline in [false, true] {
        let drawn = attribution::draw("random/0000000a", ("random", 0xa, 40, baseline), 10, None);
        let seeded = browser
            .measure(&[departures::page_with(&drawn.case, false)])
            .unwrap();
        let width = seeded[0][&1].scroll[0];
        let extent = drawn.expected.iter().find(|(id, _)| *id == 1).unwrap().1[4].unwrap();
        assert_eq!((width, extent), (60., 60.5));
        assert!(!attribution::reads(
            width,
            extent,
            seeded[0][&1].scroll_reading(0),
            Side::Recording
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn snapped_size(f: f64, size: f64) -> f64 {
    if size == 0. {
        0.
    } else {
        ((f + size).round() - f.round()).max(1.)
    }
}

#[test]
#[ignore = "requires the pinned browser"]
fn pinned_grid_fractional_resize() {
    use super::corpus::{box_page, fixture_controls, grid_resize_page, RESIZED_GRID};
    let rows = box_page::read(&grid_resize_page());
    let rectangles = &fixture_controls()[RESIZED_GRID].1;
    assert_eq!((rows.len(), rectangles.len()), (4, 4));
    for (i, (row, (id, expected))) in rows.iter().zip(rectangles).enumerate() {
        assert_eq!(*id as usize, i + 1);
        for axis in 0..4 {
            assert_eq!(
                Some(f64::from(row[axis]) / 64.),
                expected[axis],
                "box {id} edge {axis}"
            );
        }
    }
}

/// The recorded turn and a controlled extent either side of each boundary
/// compare the DOM getter and endpoint snapping at the same location.
#[test]
#[ignore = "requires the pinned browser and font"]
fn scroll_extents_at_fractional_offsets() {
    let mut browser = attribution::Browser::start().unwrap();
    let page = r#"<div xmlns="http://www.w3.org/1999/xhtml" data-width="320" data-height="480"><div id="n1" style="position:relative;left:.4px;width:10.4px;height:20px;column-count:2;overflow:auto"></div></div>"#;
    let measured = browser.measure(&[page.to_owned()]).unwrap();
    let box_ = &measured[0][&1];
    let frame = box_.frame.unwrap();
    assert_eq!(box_.scroll[0], frame[2].round());
    assert_eq!(snapped_size(frame[0], frame[2]), 11.);
    assert_eq!(box_.scroll[0], 10.);
    let difference = "turn 0 #1 content-height expected 571.5 got 571.484375";
    let d = attribution::draw(
        "random/00000118/geometry",
        ("random", 0x118, 40, false),
        0,
        Some(difference),
    );
    let original = browser.measure(std::slice::from_ref(&d.page)).unwrap();
    let root = &original[0][&1];
    assert_eq!(root.offset.unwrap()[1], 34.5);
    assert_eq!(root.scroll[1], 571.);
    assert_eq!(
        attribution::attribute_one(&d, &original[0]).class,
        "departs"
    );

    // The containing block starts at a fractional page coordinate. The
    // element's local offset is 34.5 and its leading border is one pixel.
    for (size, getter, snapped) in [
        (0., 0., 0.),
        (0.25, 0., 1.),
        (570.984375, 571., 570.),
        (571., 571., 571.),
        (571.015625, 571., 571.),
        (571.484375, 571., 571.),
        (571.5, 572., 571.),
        (571.515625, 572., 571.),
        (571.984375, 572., 571.),
        (572., 572., 572.),
        (572.015625, 572., 572.),
    ] {
        let page = format!(
            r#"<div xmlns="http://www.w3.org/1999/xhtml" data-width="320" data-height="480" style="position:relative;top:.25px"><div id="n1" style="position:absolute;top:34.5px;height:{size}px;border-top:1px solid;overflow:auto;scrollbar-width:none;width:30px"></div></div>"#
        );
        let m = browser.measure(&[page]).unwrap();
        let b = &m[0][&1];
        assert_eq!(b.offset.unwrap()[1], 34.5);
        assert_eq!(b.scroll[1], getter, "{size}");
        let reading = b.scroll_reading(1);
        assert!(attribution::reads(getter, size, reading, Side::Solver));
        let Reading::WholePixel(Some(f)) = reading else {
            panic!("missing measured offset")
        };
        assert_eq!(snapped_size(f, size), snapped, "{size}");
    }
    flex_overflow_endpoints(&mut browser);
    getters::sweep(&mut browser);
}

/// These boxes overflow on the positive side, beyond their own ports.
/// Moving their direct children together lets the whole-pixel getter
/// distinguish two candidate ends one layout unit apart without reflow.
fn flex_overflow_endpoints(browser: &mut attribution::Browser) {
    for (seed, turn, node, axis, modes) in [
        (0x8f, 11, 1, 1, &[false][..]),
        (0x9a, 28, 1, 1, &[false, true][..]),
        (0x116, 21, 32, 1, &[false][..]),
        (0x152, 32, 1, 0, &[false, true][..]),
    ] {
        for &baseline in modes {
            let d = attribution::draw("flex extent", ("random", seed, 40, baseline), turn, None);
            let field = ["content-width", "content-height"][axis];
            let published = super::engine::solved(&d.case)
                .unwrap()
                .field(node, field)
                .unwrap();
            let recorded =
                d.expected.iter().find(|(id, _)| *id == node).unwrap().1[4 + axis].unwrap();
            let owner = d.case.nodes.iter().find(|n| n.id == node).unwrap();
            assert!(owner.text.is_empty());
            let children: Vec<_> = d
                .case
                .nodes
                .iter()
                .filter(|n| n.parent == Some(node))
                .collect();
            assert!(!children.is_empty());
            let mut pages = vec![d.page];
            for units in 1..=64 {
                let mut case = attribution::clone_case(&d.case);
                for child in case.nodes.iter_mut().filter(|n| n.parent == Some(node)) {
                    let translation = if axis == 0 {
                        "translateX"
                    } else {
                        "translateY"
                    };
                    child.css.push_str(&format!(
                        ";transform:{translation}({}px)",
                        f64::from(units) / 64.
                    ));
                }
                pages.push(departures::page(&case));
            }
            let observed = browser.measure(&pages).unwrap();
            let getters: Vec<_> = observed.iter().map(|m| m[&node].scroll[axis]).collect();
            let first = getters.iter().position(|&v| v == getters[0] + 1.).unwrap();
            assert!(getters[..first].iter().all(|&v| v == getters[0]));
            assert!(getters[first..].iter().all(|&v| v == getters[0] + 1.));
            let endpoint = getters[0] + 0.5 - first as f64 / 64.;
            assert_eq!(
                endpoint, published,
                "{seed:x} turn {turn} {baseline} {field}"
            );
            assert_ne!(
                endpoint,
                (recorded * 64.).round() / 64.,
                "nearest recording unit"
            );
            let before = &observed[0];
            for child in children {
                let mut translated = before[&child.id].frame.unwrap();
                translated[axis] += 1.;
                assert_eq!(observed[64][&child.id].frame, Some(translated));
            }
        }
    }
}

#[test]
fn the_scroll_getter_distinguishes_extents_without_a_box_offset() {
    let size = "turn 0 #1 content-height expected 60.5 got 60.484375";
    let m = Measured {
        pieces: Vec::new(),
        minimum: None,
        frame: None,
        rects: 0,
        border: [0.; 4],
        offset: None,
        scroll: [0., 60.],
    };
    let at = attribution::at_field(size, &HashMap::from([(1, m)]));
    let a = attribution::classify(
        Some(size),
        at,
        Compared::default(),
        Compared::default(),
        &[],
    );
    assert_eq!(a.class, "departs");
    let rows = departures::Departures::single("w", size, 1, 60., Reading::WholePixel(None));
    let differs = Outcome::Differs(size.into());
    assert!(matches!(
        rows.classify("w", differs, Some(1)),
        Outcome::Departs(_)
    ));
}

#[test]
fn local_offsets_on_both_sides_of_a_snap_boundary() {
    let mut b = Measured {
        pieces: Vec::new(),
        minimum: None,
        frame: Some([70., 70., 4., 4.]),
        offset: None,
        scroll: [0.; 2],
        border: [0.25, 0., 0., 0.5],
        rects: 1,
    };
    for (f, expected) in [(0.484375, 572.), (0.5, 571.), (0.515625, 571.)] {
        b.offset = Some([f - 0.5 - 2., f - 0.25 + 5.]);
        for axis in 0..2 {
            assert_eq!(b.scroll_reading(axis), Reading::WholePixel(Some(f)));
            assert_eq!(snapped_size(f, 571.5), expected);
        }
    }
}

/// A column beyond the used count still occupies its full track in the
/// browser's scroll area, even when its children end before the track edge.
#[test]
#[ignore = "requires the pinned browser and font"]
fn overflow_column_under_a_definite_height() {
    let mut browser = attribution::Browser::start().unwrap();
    for (family, seed, turn, width) in [("random", 0x2d, 15, 644.), ("multicol", 0x122, 1, 484.)] {
        let rounds = if family == "random" { 40 } else { 30 };
        let mut d = attribution::draw("columns", (family, seed, rounds, false), turn, None);
        let page = browser.measure(std::slice::from_ref(&d.page)).unwrap();
        assert_eq!(page[0][&1].rects, 1);
        // A descendant can divide. The root still has one scroll getter.
        d.case.columns = Some(super::columns::Capture::from_rectangles(Vec::new()));
        assert_eq!(page[0][&1].scroll[0], width, "{family}/{seed:08x}");
        if family == "random" {
            assert!(
                matches!(super::engine::solved(&d.case), Err(super::Outcome::Unsupported(why))
                if why == "anonymous flex paragraph across a column break")
            );
            let paragraph = d.case.nodes.iter_mut().find(|n| n.id == 29).unwrap();
            paragraph.css.push_str(";display:block");
            let control = browser
                .measure(&[super::departures::page(&d.case)])
                .unwrap();
            assert_eq!(control[0][&1].scroll[0], width);
        }
        let solved = super::engine::solved(&d.case).unwrap();
        let extent = solved.nodes[&1].0[4];
        assert!(solver_reads(width, extent), "{family}/{seed:08x}: {extent}");
    }
    let d = attribution::draw("columns", ("multicol", 0xae, 30, false), 14, None);
    let measured = browser.measure(&[d.page]).unwrap();
    let solved = super::engine::solved(&d.case).unwrap();
    let root = &measured[0][&1];
    let height = root.frame.unwrap()[3] - root.border[0] - root.border[2];
    let port = solved.nodes[&1].1.unwrap()[3];
    println!("multicol/000000ae turn 14 root port {height} solver {port}");
    assert_eq!(height, 163.5);
    assert_eq!(port, height);
}

/// Whether the browser's scroll getter `read` reads the solver's `extent`,
/// by the solver getter comparison the departures use.
fn solver_reads(read: f64, extent: f64) -> bool {
    attribution::reads(read, extent, Reading::WholePixel(None), Side::Solver)
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn flex_item_preferred_size_in_the_recorded_document() {
    let mut browser = attribution::Browser::start().unwrap();
    let d = attribution::draw("flex", ("random", 0x40, 40, false), 10, None);
    let measured = browser.measure(&[d.page]).unwrap();
    let solved = super::engine::solved(&d.case).unwrap();
    assert_eq!(measured[0][&1].scroll[0], 364.);
    assert!(solver_reads(364., solved.nodes[&1].0[4]));
    flex_paragraph_field_floor(&mut browser);
}

/// The width dispute survives restoring the second line. The line's
/// browser geometry conflicts with three source fields on this turn.
fn flex_paragraph_field_floor(browser: &mut attribution::Browser) {
    use super::{
        agreements::{Fields, Turns},
        engine,
    };
    let difference = "turn 30 #1 content-width expected 78.79999542236328 got 80.8125";
    for baseline in [false, true] {
        let mode = if baseline { "baseline" } else { "geometry" };
        let id = format!("random/000001e6/{mode}");
        let mut d = attribution::draw(&id, ("random", 0x1e6, 40, baseline), 30, Some(difference));
        // This control replays the original bare declaration and its source floor.
        let kernel = super::generated::kernel_at(("random", 0x1e6, 40, baseline), 30);
        d.case = super::generated::kernel_case(&kernel);
        d.page = departures::page(&d.case);
        let without = d.page.replace("line-clamp:1;", "");
        assert_ne!(without, d.page);
        let pages = browser.measure(&[d.page.clone(), without]).unwrap();
        assert_eq!(
            pages[0], pages[1],
            "{id}: unprefixed declaration affected the page"
        );
        assert_eq!(pages[0][&1].scroll, [81., 158.]);
        assert_eq!(pages[0][&35].frame, Some([4., 199.796875, 42.5, 38.40625]));
        let fields = |case: &Case| {
            let frames = engine::frames(case).unwrap();
            let mut fields = Fields::default();
            let result = engine::compare_fields(case, &d.expected, &frames, 0., &mut fields);
            assert_eq!(
                result,
                Outcome::Differs(difference.strip_prefix("turn 30 ").unwrap().into())
            );
            let mut turns = Turns::default();
            turns.push(30, fields);
            turns.encode()
        };
        let kept = fields(&d.case);
        assert_eq!(attribution::attribute_one(&d, &pages[0]).class, "neither");
        d.case.disabled_paragraph_limit = Some(35);
        let restored = fields(&d.case);
        assert_eq!(attribution::attribute_one(&d, &pages[0]).class, "departs");
        assert_eq!(
            Turns::losses(&id, &kept, &restored),
            ["y", "height", "content-height"]
                .map(|field| format!("{id} turn 30 #35 {field} (recording unit)"))
        );
    }
}

/// An instrument. For each differing generated case, the solver's
/// disagreements with the pinned browser's reading of the first differing
/// turn, as the document stands and with every integer line limit removed
/// from it; then the count of each outcome. A case the removal reconciles
/// differs because the solver keeps the recording's limit and the browser
/// draws every line (`AWAITED.md`, the text engine's row).
#[test]
#[ignore = "an instrument: requires the pinned browser and font"]
fn limit_removal_against_the_browser() {
    let drawn = attribution::differing_turns(&["differs"]);
    let mut browser = attribution::Browser::start().unwrap();
    let mut outcomes: BTreeMap<&str, usize> = BTreeMap::new();
    for chunk in drawn.chunks(64) {
        let pages: Vec<String> = chunk.iter().map(|d| d.page.clone()).collect();
        for (d, page) in chunk.iter().zip(browser.measure(&pages).unwrap()) {
            let order: Vec<u32> = d.case.nodes.iter().map(|n| n.id).collect();
            let read = |case: &Case| {
                let solved = super::engine::solved(case).ok()?;
                let values = attribution::solver_values(&solved);
                let scrollers = &solved.scrollers;
                Some(
                    attribution::compare(&order, &page, &values, scrollers, Side::Solver, "solver")
                        .disagreements,
                )
            };
            let with = read(&d.case);
            let mut free = attribution::clone_case(&d.case);
            let mut limits = 0;
            for n in &mut free.nodes {
                let kept: Vec<&str> = n
                    .css
                    .split(';')
                    .filter(|d| !d.starts_with("line-clamp:") || *d == "line-clamp:0")
                    .collect();
                limits += n.css.split(';').count() - kept.len();
                n.css = kept.join(";");
            }
            let without = read(&free);
            let count = |read: &Option<Vec<String>>| read.as_ref().map(Vec::len);
            let outcome = match (count(&with), count(&without)) {
                (Some(0), _) => "the browser agrees with the solver as the document stands",
                _ if limits == 0 => "no limit in the document",
                (_, Some(0)) => "reconciled by removing the limits",
                (_, None) => "refused without the limits",
                (Some(a), Some(b)) if b < a => "fewer disagreements without the limits",
                _ => "as many disagreements without the limits",
            };
            *outcomes.entry(outcome).or_default() += 1;
            let first = without.as_ref().and_then(|list| list.first());
            println!(
                "{}\t{limits} limits\t{outcome}\t{}",
                d.id,
                first.map_or("-".into(), |f| attribution::cluster(&free, f))
            );
        }
    }
    println!("limit removal over {} cases: {outcomes:?}", drawn.len());
}

/// The stored attribution, departures and ledger agree both ways and the
/// captures are bound to the measuring script. Seeds: a swapped class, a
/// lost row, a departure row for a case with a solver disagreement, and a
/// conflicting duplicate row placed before the right one are each refused.
#[test]
fn stored_attribution_agrees_with_the_ledger() {
    let ledger = std::fs::read_to_string(ledger_path()).unwrap();
    let text = std::fs::read_to_string(attribution::path()).unwrap();
    attribution::check_script(&text).unwrap();
    assert!(
        attribution::check_script(&format!("# stale script\n{text}"))
            .unwrap_err()
            .contains(attribution::REFRESH)
    );
    let mut rows = attribution::parse(&text).unwrap();
    let stored = departures::Departures::load();
    let mut departures = BTreeMap::new();
    for (id, page, observed) in stored.rows() {
        let row = &rows[id];
        assert_eq!(
            row.observed, observed,
            "{id}: conflicting disputed readings"
        );
        let replay = stored.classify(id, Outcome::Differs(row.difference.clone()), Some(row.page));
        assert!(matches!(replay, Outcome::Departs(_)), "{id}: {replay:?}");
        departures.insert(id.to_owned(), page);
    }
    let found = attribution::disagreements(&ledger, &rows, &departures);
    assert!(found.is_empty(), "{}", found.join("\n"));
    // The mutations need one genuine case from each side of the boundary.
    let case = |class: &str| {
        rows.iter()
            .find(|(_, r)| r.class == class)
            .unwrap()
            .0
            .clone()
    };
    let other = case("neither");
    let departing = case("departs");
    rows.retain(|id, _| id == &other || id == &departing);
    departures.retain(|id, _| id == &departing);
    let mut sample = vec![ledger.lines().next().unwrap()];
    sample.extend(ledger.lines().filter(|line| {
        line.split_once('\t')
            .is_some_and(|(id, _)| rows.contains_key(id))
    }));
    assert_eq!(sample.len(), 3);
    let ledger = sample.join("\n");
    let copied = format!("{ledger}\n{}", sample[1]);
    assert!(attribution::disagreements(&copied, &rows, &departures)
        .iter()
        .any(|message| message.contains("duplicate ledger identifier")));
    let page = rows[&other].page;
    departures.insert(other.clone(), page);
    assert_eq!(
        attribution::disagreements(&ledger, &rows, &departures),
        [format!(
            "{other}: in departures.tsv but the ledger reads differs and the attribution {}",
            rows[&other].class
        )]
    );
    departures.remove(&other);
    rows.get_mut(&departing).unwrap().class = "solver".into();
    assert_eq!(
        attribution::disagreements(&ledger, &rows, &departures).len(),
        2
    );
    rows.remove(&departing);
    assert_eq!(
        attribution::disagreements(&ledger, &rows, &departures).len(),
        3
    );
    // A conflicting duplicate before the right row, in either file.
    let line = text.lines().find(|l| l.contains("\tdeparts\t")).unwrap();
    let duplicated = format!("{}\n{line}", line.replace("\tdeparts\t", "\tsolver\t"));
    assert!(attribution::parse(&duplicated).is_err());
    assert!(!changes(&duplicated, line).is_empty());
    let stored = std::fs::read_to_string(departures::path()).unwrap();
    let row = stored.lines().find(|l| !l.starts_with('#')).unwrap();
    assert!(departures::Departures::parse(&format!("{row}\n{row}")).is_err());
}

fn inputs_path() -> std::path::PathBuf {
    attribution::path().with_file_name("attribution-inputs.tsv")
}

/// The original nodes, before the page builder projects them. Repeated
/// nodes have one entry. The hourly run regenerates this file from seeds.
fn stored_inputs(drawn: &[attribution::Drawn]) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    let mut indices = HashMap::new();
    for d in drawn {
        let mut row = format!("{}\t{}", d.id, d.turn);
        for n in &d.case.nodes {
            let next = indices.len();
            let i = indices.entry(n).or_insert_with(|| {
                writeln!(text, "node\t{}", serde_json::to_string(n).unwrap()).unwrap();
                next
            });
            write!(row, "\t{i}").unwrap();
        }
        writeln!(text, "{row}").unwrap();
    }
    text
}

/// The stored pages are the pages the current builder draws for their cases,
/// so a change to the builder alone cannot leave old captures standing.
/// Seed: a positioned rectangle around the root changes every sampled page.
#[test]
fn sampled_pages_are_current() {
    check_stored_pages(false);
}

#[test]
#[ignore = "redraws every stored page and verifies the published distributions"]
fn stored_pages_are_the_current_pages() {
    check_stored_pages(true);
}

fn check_stored_pages(full: bool) {
    let text = std::fs::read_to_string(inputs_path()).unwrap();
    let mut rows = attribution::load();
    let mut stale = Vec::new();
    let mut summary = full.then(summary::Summary::read);
    let mut tried = 0;
    let mut refused = 0;
    let mut nodes = Vec::new();
    let mut cases = 0;
    for line in text.lines() {
        if let Some(json) = line.strip_prefix("node\t") {
            nodes.push(json);
            continue;
        }
        let mut fields = line.split('\t');
        let id = fields.next().unwrap();
        let turn = fields.next().and_then(|t| t.parse::<usize>().ok());
        let Some(row) = rows.remove(id) else {
            stale.push(format!("{id}: absent or repeated case input"));
            continue;
        };
        if turn != Some(row.turn) {
            stale.push(format!("{id}: input for another turn"));
        }
        let sample = cases % 97 == 0;
        cases += 1;
        if !full && !sample {
            continue;
        }
        let case = Case {
            nodes: fields
                .map(|i| {
                    serde_json::from_str(nodes[i.parse::<usize>().expect("node index")])
                        .expect("a stored case node")
                })
                .collect(),
            ..super::generated::document_case()
        };
        if let Some(summary) = &mut summary {
            if row.class == "departs" {
                summary.count_first_node(&case, &row.difference);
            }
        }
        if sample {
            tried += 1;
            refused +=
                usize::from(departures::digest(&departures::page_with(&case, false)) != row.page);
        }
        let current = departures::digest(&departures::page(&case));
        if current != row.page {
            stale.push(format!(
                "{id}: stored page {:016x} is now {current:016x}",
                row.page
            ));
        }
    }
    stale.extend(rows.keys().map(|id| format!("{id}: missing case input")));
    assert!(
        stale.is_empty(),
        "{} stored pages are not current; run {}\n{}",
        stale.len(),
        attribution::REFRESH,
        stale.join("\n")
    );
    if let Some(summary) = summary {
        summary.check_accounts();
    }
    println!(
        "{cases} stored pages match; the seeded builder changed {refused} of {tried} sampled pages"
    );
    assert!(tried > 0);
    assert_eq!(
        refused, tried,
        "seeded page builder: {refused} of {tried} stored pages refused"
    );
}

#[test]
fn an_exact_scroll_end_keeps_an_unrelated_browser_disagreement() {
    let difference = "turn 12 #3 content-width expected 103.99999237060547 got 104.015625";
    let drawn = attribution::draw(
        "word end",
        ("multicol", 0x115, 30, true),
        12,
        Some(difference),
    );
    let disputed_height = "#4 content-height browser 42 solver 29.75".to_string();
    let mut result = attribution::classify(
        Some(difference),
        attribution::AtField::Read {
            solver: true,
            recording: true,
            reading: Reading::WholePixel(Some(0.)),
        },
        Compared {
            disagreements: vec![disputed_height.clone()],
            ..Default::default()
        },
        Compared {
            disagreements: vec!["#4 content-height browser 42 recording 29.75".into()],
            ..Default::default()
        },
        &[],
    );
    attribution::distinguish_extent(
        &drawn,
        &mut result,
        3,
        0,
        104.015625,
        Reading::BorderMinimum(104),
        "word end".into(),
    );
    assert_eq!(
        result.field,
        Some((104.015625, Reading::BorderMinimum(104)))
    );
    assert_eq!(result.browser_solver, [disputed_height]);
    assert_eq!(result.class, "neither");
    assert!(result.departure.is_none());
}

/// The comparison and the classes, with the one rounding rule the ledger's
/// departures share: equal in binary32, a recording's off-grid value beside
/// its nearest grid value, a whole-pixel scroll size against the half-open
/// window of values that round to it, and a hidden box against a zero size.
#[test]
fn attribution_compares_each_side_as_the_browser_reads_it() {
    let measured = |frame, scroll, rects| Measured {
        pieces: Vec::new(),
        minimum: None,
        frame,
        scroll,
        offset: frame.map(|_| [0., 0.]),
        border: [0.; 4],
        rects,
    };
    let browser = HashMap::from([
        (1, measured(Some([0., 0., 7.953125, 20.]), [8., 20.], 1)),
        (2, measured(None, [0., 0.], 0)),
    ]);
    let values = |width: f64, extent: f64, hidden: f64| {
        HashMap::from([
            (
                1,
                Values {
                    pieces: Vec::new(),
                    origin: None,
                    frame: [Some(0.), Some(0.), Some(width), Some(20.)],
                    extents: [Some(extent), Some(20.)],
                    port: None,
                },
            ),
            (
                2,
                Values {
                    pieces: Vec::new(),
                    origin: None,
                    frame: [Some(3.), Some(4.), Some(hidden), Some(0.)],
                    extents: [Some(0.), Some(0.)],
                    port: None,
                },
            ),
        ])
    };
    let none = HashSet::new();
    let check = |width, extent, hidden, side| {
        attribution::compare(
            &[1, 2],
            &browser,
            &values(width, extent, hidden),
            &none,
            side,
            "side",
        )
        .disagreements
    };
    let empty: Vec<String> = Vec::new();
    // A solver extent is a count of layout units; the getter reads 8 below
    // 8.5 px.
    assert_eq!(check(7.953125, 8.484375, 0., Side::Solver), empty);
    assert_eq!(check(7.953125, 7.5, 0., Side::Solver), empty);
    assert_eq!(check(7.96, 8., 0., Side::Recording), empty);
    assert_eq!(
        check(7.96, 8., 0., Side::Solver),
        ["#1 width browser 7.953125 side 7.96"]
    );
    assert_eq!(
        check(7.96875, 8., 0., Side::Recording),
        ["#1 width browser 7.953125 side 7.96875"]
    );
    assert_eq!(
        check(7.953125, 8.5, 0., Side::Solver),
        ["#1 content-width browser 8 side 8.5"]
    );
    // Every disagreement is kept, not only the first.
    assert_eq!(
        check(7.96, 8.5, 1., Side::Solver),
        [
            "#1 width browser 7.953125 side 7.96",
            "#1 content-width browser 8 side 8.5",
            "#2 width browser 0 side 1"
        ]
    );
    // A hidden box's position is unresolved, not agreed.
    let compared = attribution::compare(
        &[2],
        &browser,
        &values(0., 0., 0.),
        &none,
        Side::Solver,
        "side",
    );
    assert_eq!(compared.unresolved, ["#2 position (no client rectangle)"]);
    // A scroll container by the input's overflow with no published port
    // disagrees; its overflow origin is unresolved.
    let scrollers = HashSet::from([1]);
    let compared = attribution::compare(
        &[1],
        &browser,
        &values(7.953125, 8., 0.),
        &scrollers,
        Side::Solver,
        "solver",
    );
    assert_eq!(
        compared.disagreements,
        ["#1 scrollport browser 7.953125 solver absent"]
    );
    assert_eq!(compared.unresolved, ["#1 overflow origin"]);
}

/// The height of random/00000118 at y = 34.5 and the grid neighbours of
/// both window edges go through field comparison, classification and replay.
#[test]
fn one_rounding_rule_classifies_and_replays() {
    let browser = HashMap::from([(
        1,
        Measured {
            pieces: Vec::new(),
            minimum: None,
            frame: Some([0., 34.5, 50., 40.]),
            scroll: [50., 571.],
            offset: Some([0., 34.5]),
            border: [0.; 4],
            rects: 1,
        },
    )]);
    let page = 0xabc;
    // (recording, solver, departs)
    for (recorded, solver, departs) in [
        (571.5, 571.484375, true),
        (570.484375, 571.484375, true),
        (570.984375, 571.484375, false),
        (571., 571.484375, false),
        (571.015625, 571.484375, false),
        (571.984375, 571.484375, true),
        (572., 571.484375, true),
        (572.015625, 571.484375, true),
    ] {
        let difference = format!("turn 0 #1 content-height expected {recorded} got {solver}");
        let at = attribution::at_field(&difference, &browser);
        let r = |value| Values {
            pieces: Vec::new(),
            origin: None,
            frame: [Some(0.), Some(34.5), Some(50.), Some(40.)],
            extents: [Some(50.), Some(value)],
            port: None,
        };
        let none = HashSet::new();
        let compare = |value, side| {
            attribution::compare(
                &[1],
                &browser,
                &HashMap::from([(1, r(value))]),
                &none,
                side,
                "s",
            )
        };
        let class = attribution::classify(
            Some(&difference),
            at,
            compare(solver, Side::Solver),
            compare(recorded, Side::Recording),
            &[],
        )
        .class;
        let (value, reading) = attribution::browser_value(&difference, &browser).unwrap();
        let row = format!("w\t{difference}\t{value}\t{}\t{page:x}", reading.name());
        let rows = departures::Departures::parse(&row).unwrap();
        let ledger = rows.classify("w", Outcome::Differs(difference.clone()), Some(page));
        assert_eq!(class == "departs", departs, "{difference}: {class}");
        assert_eq!(
            matches!(ledger, Outcome::Departs(_)),
            departs,
            "{difference}"
        );
    }
}

/// The reasons say what was measured: the whole-pixel reason only for a
/// scroll size whose two values the browser's window holds, a position the
/// page cannot read is its own reason, and a row departs only at a field
/// the page reads.
#[test]
fn reasons_say_what_was_measured() {
    let browser = HashMap::from([
        (
            1,
            Measured {
                pieces: Vec::new(),
                minimum: None,
                frame: Some([0., 0., 50., 40.]),
                offset: Some([0.; 2]),
                scroll: [50., 60.],
                border: [0.; 4],
                rects: 1,
            },
        ),
        (
            2,
            Measured {
                pieces: Vec::new(),
                minimum: None,
                frame: None,
                offset: None,
                scroll: [0., 0.],
                border: [0.; 4],
                rects: 0,
            },
        ),
        (
            3,
            Measured {
                pieces: Vec::new(),
                minimum: None,
                frame: Some([0., 0., 50., 80.]),
                offset: Some([0.; 2]),
                scroll: [50., 80.],
                border: [0.; 4],
                rects: 2,
            },
        ),
    ]);
    let class = |difference: &str| {
        let at = attribution::at_field(difference, &browser);
        let a = attribution::classify(
            Some(difference),
            at,
            Compared::default(),
            Compared::default(),
            &[],
        );
        (a.class, a.reason)
    };
    assert_eq!(
        class("turn 0 #1 content-height expected 60.25 got 59.75").1,
        "both values of the differing scroll size fall in the browser's whole-pixel window"
    );
    assert_eq!(
        class("turn 0 #2 x expected -72 got 255"),
        (
            "unattributable",
            "a box with no client rectangle, whose position the page does not read".into()
        )
    );
    assert_eq!(
        class("turn 0 #3 y expected 4 got 0").1,
        "a box in several client rectangles, whose one frame the page does not read"
    );
    assert_eq!(
        class("turn 0 #1 overflow x expected 4 got 0").1,
        "an overflow origin without a scrollable client rectangle"
    );
    assert_eq!(class("turn 0 #1 y expected 4 got 0").0, "departs");
}

/// Keep each existing fixture observation attached to its disputed field.
/// Generated turns are attributed separately by live browser capture.
#[test]
fn every_differing_fixture_has_its_observation() {
    let ledger = std::fs::read_to_string(ledger_path()).unwrap();
    let disputed = ledger
        .lines()
        .skip(1)
        .filter_map(|row| {
            let mut fields = row.split('\t');
            let (id, state, detail) = (fields.next()?, fields.next()?, fields.next()?);
            (!id.starts_with("layout_equality") && matches!(state, "differs" | "departs"))
                .then_some((id, detail.split("; browser ").next().unwrap()))
        })
        .collect::<BTreeMap<_, _>>();
    let files: std::collections::BTreeSet<_> = disputed
        .keys()
        .map(|id| id.split_once('/').unwrap().0)
        .collect();
    let mut inputs = BTreeMap::new();
    for entry in super::corpus::fixtures(|file| files.contains(file)) {
        if disputed.contains_key(entry.id.as_str()) {
            let source = match entry.input {
                super::corpus::Input::Rust(s) | super::corpus::Input::Fixture(s, _) => s,
                _ => unreachable!(),
            };
            assert!(
                inputs
                    .insert(entry.id, departures::digest(&source))
                    .is_none(),
                "duplicate fixture"
            );
        }
    }
    let fixtures = include_str!("../../fixture-attribution.tsv");
    let mut observations = BTreeMap::new();
    for line in fixtures.lines().skip(1) {
        let fields = line.split('\t').collect::<Vec<_>>();
        assert_eq!(fields.len(), 7);
        assert_eq!(fields[5] == "-", fields[6] == "-");
        assert_eq!(
            fields[4],
            format!("{:016x}", inputs[fields[0]]),
            "recheck the source observation for {}",
            fields[0]
        );
        assert!(
            matches!(
                fields[2],
                "solver projection" | "unattributable" | "recorded kernel departure"
            ) && !fields[3].is_empty()
        );
        assert!(
            observations.insert(fields[0], fields[1]).is_none(),
            "repeated {}",
            fields[0]
        );
    }
    assert_eq!(
        observations, disputed,
        "refresh the fixture observations from their recorded fields"
    );
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn mixed_font_flex_baselines() {
    use super::Node;
    let mut browser = attribution::Browser::start().unwrap();
    let mut seeded = 0;
    let mut failures = Vec::new();
    for line_height in ["", ";line-height:7px"] {
        for a in [10, 12, 16] {
            for b in [14, 18, 20] {
                let mut case = Case {
                    kernel_publication: true,
                    offer: super::definite(320., 480.),
                    advance: 0.6,
                    ..Default::default()
                };
                case.nodes.push(Node::view(
                    1,
                    None,
                    "width:200px;display:flex;align-items:baseline".into(),
                ));
                for (id, size) in [(2, a), (3, b)] {
                    case.nodes.push(Node {
                        id,
                        parent: Some(1),
                        kind: "Text".into(),
                        css: format!("font-size:{size}{line_height}"),
                        text: "xx".into(),
                    });
                }
                let measured = browser.measure(&[departures::page(&case)]).unwrap();
                let solved = super::engine::solved(&case).unwrap();
                let actual = solved.nodes[&2].0[1];
                let expected = measured[0][&2].frame.unwrap()[1];
                case.fractional_font_metrics = true;
                seeded +=
                    usize::from(super::engine::solved(&case).unwrap().nodes[&2].0[1] != expected);
                if actual != expected {
                    failures.push((a, b, expected, actual));
                }
            }
        }
    }
    eprintln!("{seeded} of 18 controls changed with fractional font metrics");
    assert!(seeded > 0);
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn flex_paragraph_alignment_with_a_nonbinding_line_limit() {
    use super::{engine, generated, Node};
    let mut browser = attribution::Browser::start().unwrap();
    let mut failures = Vec::new();
    let mut seed = 0;
    for size in [12, 20] {
        for align in ["start", "center", "end"] {
            for (width, text) in [(8, "train"), (47, "San Jose")] {
                let mut case = generated::document_case();
                case.recording_clamp = true;
                case.nodes.push(Node::view(1, None, "width:200px".into()));
                case.nodes.push(Node {id:2,parent:Some(1),kind:"Text".into(),text:text.into(),css:format!("display:flex;width:{width}px;height:14px;padding-left:4px;padding-top:7px;justify-content:{align};align-items:{align};font-size:{size};line-clamp:8")});
                let readings = browser.measure(&[departures::page(&case)]).unwrap();
                let want = readings[0][&2].scroll;
                let read = |c: &Case| {
                    let actual = engine::solved(c).unwrap().nodes[&2].0;
                    let got = [actual[4], actual[5]];
                    (got, (0..2).all(|i| solver_reads(want[i], got[i])))
                };
                let (got, reads) = read(&case);
                if !reads {
                    failures.push((size, align, width, want, got));
                }
                case.nodes[1].css = case.nodes[1].css.replace("display:flex", "display:block");
                seed += usize::from(!read(&case).1);
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
    assert!(seed >= 4, "{seed}");
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn reachable_overflow_origins() {
    let mut browser = attribution::Browser::start().unwrap();
    let mut rounded_differ = 0;
    for offset in [0., 0.25, 0.5, 0.75] {
        for (axis, flow) in [(0, "row"), (1, "column")] {
            for reverse in [false, true] {
                for extent in [20.25, 44.75, 73.5] {
                    let mut case = super::generated::document_case();
                    let direction = if reverse { "-reverse" } else { "" };
                    case.nodes = vec![
                    super::Node::view(3, None, "width:100px".into()),
                    super::Node::view(1, Some(3), format!("position:relative;left:{offset}px;top:{offset}px;width:20px;height:20px;display:flex;flex-direction:{flow}{direction};overflow:hidden")),
                    super::Node::view(2, Some(1), format!("width:{extent}px;height:{extent}px;flex-shrink:0")),
                ];
                    let measured = browser.measure(&[departures::page(&case)]).unwrap();
                    let field = ["overflow x", "overflow y"][axis];
                    let difference = format!("turn 0 #1 {field} expected 0 got -1");
                    let read = attribution::browser_value(&difference, &measured[0]);
                    let expected: f64 = if reverse { 20. - extent } else { 0. };
                    assert_eq!(
                        read.map(|r| r.0),
                        Ok(expected.trunc()),
                        "{flow}{direction} {extent}"
                    );
                    assert_eq!(measured[0][&2].frame.unwrap()[axis], expected + offset);
                    let (minimum, reading) = read.unwrap();
                    rounded_differ += usize::from(minimum != expected.round());
                    assert!(departures::reads(minimum, expected, reading, Side::Solver));
                    assert_eq!(
                        departures::reads(minimum, 0., reading, Side::Solver),
                        expected.trunc() == 0.
                    );
                }
            }
        }
    }
    assert_eq!(rounded_differ, 16);
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn minimum_text_segments() {
    use super::Node;
    let mut browser = attribution::Browser::start().unwrap();
    let mut failures = Vec::new();
    let mut independently_rounded = 0;
    for font in [10, 12, 14, 16, 18, 20] {
        let mut cases = Vec::new();
        for first in 1..=8 {
            for last in 1..=8 {
                let mut case = super::generated::document_case();
                let text = format!("{} {}", "X".repeat(first), "X".repeat(last));
                case.nodes = vec![
                    Node::view(1, None, "width:1px;display:flex".into()),
                    Node {
                        kind: "Text".into(),
                        text,
                        ..Node::view(2, Some(1), format!("font-size:{font}"))
                    },
                ];
                cases.push((first, last, case));
            }
        }
        let pages = cases
            .iter()
            .map(|(_, _, c)| departures::page(c))
            .collect::<Vec<_>>();
        let measured = browser.measure(&pages).unwrap();
        for ((first, last, case), observed) in cases.iter().zip(&measured) {
            let actual = super::engine::solved(case).unwrap().nodes[&2].0[2];
            let expected = observed[&2].frame.unwrap()[2];
            let glyph = f64::from(font as f32 * case.advance);
            let independent = (glyph * *first.max(last) as f64 * 64.).ceil() / 64.;
            independently_rounded += usize::from(independent != expected);
            if actual != expected {
                failures.push((font, first.to_owned(), last.to_owned(), expected, actual));
            }
        }
    }
    eprintln!("{independently_rounded} of 384 independently rounded segment widths differ");
    assert_eq!(independently_rounded, 60);
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn divided_box_requires_each_client_rectangle() {
    let rects = vec![[0., 8., 20., 12.], [24., 0., 20., 4.]];
    let measured = HashMap::from([(
        1,
        Measured {
            frame: Some([0., 0., 44., 20.]),
            scroll: [20., 16.],
            minimum: None,
            offset: None,
            border: [0.; 4],
            rects: 2,
            pieces: rects.clone(),
        },
    )]);
    let compare = |boxes: &HashMap<_, _>, pieces| {
        attribution::compare(
            &[1],
            boxes,
            &HashMap::from([(
                1,
                Values {
                    frame: [Some(0.), Some(0.), Some(44.), Some(20.)],
                    pieces,
                    extents: [Some(20.), Some(16.)],
                    port: None,
                    origin: None,
                },
            )]),
            &HashSet::new(),
            Side::Solver,
            "solver",
        )
        .disagreements
    };
    assert!(compare(&measured, rects.clone()).is_empty());
    assert_eq!(
        compare(&measured, vec![]),
        ["#1 fragments browser 2 solver 1"]
    );
    let mut case = super::generated::document_case();
    case.nodes.push(super::Node::view(1, None, String::new()));
    let detail = attribution::cluster(&case, &compare(&measured, vec![])[0]);
    assert!(
        detail.ends_with("fragments; browser 2, solver 1"),
        "{detail}"
    );
    let mut incomplete = measured.clone();
    incomplete.get_mut(&1).unwrap().pieces.pop();
    assert!(!compare(&incomplete, rects.clone()).is_empty());
    let mut displaced = rects;
    displaced[1][0] += 1.;
    assert_eq!(
        compare(&measured, displaced),
        ["#1 fragment 1 x browser 24 solver 25"]
    );
}
