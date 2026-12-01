//! Draw the same paragraph with and without the host's line limit. The image
//! can precede text, sit on the last kept line, follow it, or follow the box.
use super::{attribution::Browser, departures::digest, floor, ledger_path};
use std::fmt::Write as _;

const HEADER: &str = "# browser 156.0.8078.4 / pinned Ahem\n# context / overflow / image / words / limit / width\tlimited page\tcontrol page\tparagraph height, image rectangle and following edge (limited / control)\n";

fn page(
    context: &str,
    overflow: &str,
    image: &str,
    words: usize,
    limit: u32,
    width: u32,
    limited: bool,
) -> String {
    let parent = match context {
        "columns" => "column-count:2;column-gap:0;height:360px;column-fill:auto;",
        "flex-item" => "display:flex;flex-direction:column;align-items:flex-start;",
        "grid-item" => "display:grid;justify-items:start;",
        _ => "",
    };
    let own = match context {
        "flex-box" => "display:flex;",
        "grid-box" => "display:grid;",
        "scroll-box" => "overflow:auto;",
        "column-box" => "column-count:2;column-gap:0;",
        _ => "",
    };
    let clamp = if limited {
        super::departures::web_limit(own, &limit.to_string())
            .replace("overflow:hidden;", &format!("overflow:{overflow};"))
    } else {
        String::new()
    };
    let img = r#"<img alt="" id="n3" style="width:11px;height:9px;vertical-align:top"/>"#;
    let mut text = vec!["aa"; words];
    let position = match image {
        "start" => Some(0),
        "limit-line" => Some((limit - 1) as usize),
        "end" => Some(words),
        "sibling" => None,
        _ => unreachable!(),
    };
    if let Some(at) = position {
        text.insert(at, img);
    }
    let body = text.join(if image == "limit-line" { "<br/>" } else { " " });
    let float = if context == "float" {
        r#"<span style="float:left;width:14px;height:29px"></span>"#
    } else {
        ""
    };
    let sibling = if image == "sibling" { img } else { "" };
    let outer_width = if context == "columns" {
        2 * width
    } else {
        width
    };
    format!(
        r#"<div xmlns="http://www.w3.org/1999/xhtml" data-width="320" data-height="480" style="width:{outer_width}px;{parent}"><div id="n2" style="width:{width}px;font:10px/12px Ahem;{own}{clamp}">{float}{body}</div>{sibling}<div id="n4" style="height:1px"></div></div>"#
    )
}

#[test]
#[ignore = "draws the line-limit contexts with the pinned browser and font"]
fn paragraph_and_image_in_each_formatting_context() {
    let mut browser = Browser::start().unwrap();
    let mut table = String::from(HEADER);
    for context in [
        "block",
        "columns",
        "column-box",
        "float",
        "flex-item",
        "grid-item",
        "flex-box",
        "grid-box",
        "scroll-box",
    ] {
        let mut pages = Vec::new();
        let mut names = Vec::new();
        for overflow in ["hidden", "visible"] {
            for image in ["start", "limit-line", "end", "sibling"] {
                for words in [4, 8] {
                    for limit in [1, 2] {
                        for width in [37, 61] {
                            names.push(format!(
                                "{context}/{overflow}/{image}/{words}/{limit}/{width}"
                            ));
                            for limited in [true, false] {
                                pages.push(page(
                                    context, overflow, image, words, limit, width, limited,
                                ));
                            }
                        }
                    }
                }
            }
        }
        let measurements = browser.measure(&pages).unwrap();
        for ((name, pair), boxes) in names
            .iter()
            .zip(pages.chunks_exact(2))
            .zip(measurements.chunks_exact(2))
        {
            write!(
                table,
                "{name}\t{:016x}\t{:016x}",
                digest(&pair[0]),
                digest(&pair[1])
            )
            .unwrap();
            for measured in boxes {
                let height = measured[&2].frame.unwrap()[3];
                let image = measured[&3].frame.unwrap();
                let after = measured[&4].frame.unwrap()[1];
                write!(table, "\t{height}\t{image:?}\t{after}").unwrap();
            }
            table.push('\n');
        }
    }
    let path = ledger_path().with_file_name("replaced-clamp-contexts.tsv");
    if std::env::var("EXACT_CONTROLS_RECORD").as_deref() == Ok("1") {
        floor::write(&path, &table);
    } else {
        assert_eq!(table, floor::live(&path));
    }
}

/// Compare the whole trailing text and each selected character, including
/// the two adjacent widths on either side of the shaped ellipsis boundary.
#[test]
#[ignore = "draws the text ranges after an image on the clamped line"]
fn the_leading_image_and_following_text_keep_their_ranges_when_the_ellipsis_fits() {
    let mut browser = Browser::start().unwrap();
    let mut table = String::from("# browser 156.0.8078.4 / pinned Ahem\n# width / limited and control page / unequal character ranges / limited and control whole-text rectangles\n");
    for width in [37, 42, 48, 50, 51, 56, 61] {
        let pages =
            [true, false].map(|limited| page("block", "hidden", "start", 8, 1, width, limited));
        let ranges = browser.text_ranges(&pages, 2);
        let [limited, control] = &ranges[..] else {
            panic!("missing image control")
        };
        assert_eq!(limited.len(), control.len());
        let changed = limited[1..]
            .iter()
            .zip(&control[1..])
            .filter(|(left, right)| left != right)
            .count();
        assert_eq!(limited == control, width == 37 || width >= 51);
        writeln!(
            table,
            "{width}\t{:016x}\t{:016x}\t{changed}\t{:?}\t{:?}",
            digest(&pages[0]),
            digest(&pages[1]),
            limited[0],
            control[0]
        )
        .unwrap();
    }
    let path = ledger_path().with_file_name("replaced-image-ranges.tsv");
    if std::env::var("EXACT_CONTROLS_RECORD").as_deref() == Ok("1") {
        floor::write(&path, &table);
    } else {
        assert_eq!(floor::live(&path), table);
    }
}

/// Original disputed turns, including the two modes that now belong to columns.
#[test]
#[ignore = "recaptures the disputed replaced turns in the product form"]
fn disputed_replaced_turns() {
    use super::{attribution, corpus, engine, Outcome};
    let entries = corpus::inventory();
    let mut draws = Vec::new();
    let mut outcomes = Vec::new();
    for (family, seed, turn, modes) in [
        ("multicol", 0x048, 23, "BG"),
        ("multicol", 0x055, 11, "BG"),
        ("multicol", 0x057, 9, "BG"),
        ("multicol", 0x062, 11, "BG"),
        ("multicol", 0x0d1, 14, "BG"),
        ("multicol", 0x0f9, 5, "BG"),
        ("multicol", 0x106, 10, "BG"),
        ("multicol", 0x115, 12, "BG"),
        ("multicol", 0x140, 0, "BG"),
        ("multicol", 0x1b2, 27, "BG"),
        ("multicol", 0x1d0, 25, "BG"),
        ("multicol", 0x1e0, 19, "BG"),
        ("multicol", 0x1ec, 16, "BG"),
        ("multicol", 0x1f6, 5, "BG"),
        ("random", 0x0f9, 11, "BG"),
        ("random", 0x140, 0, "BG"),
        ("random", 0x174, 15, "BG"),
        ("random", 0x1d4, 16, "B"),
        ("random", 0x1e6, 30, "BG"),
        ("random", 0x1f6, 5, "BG"),
        ("multicol", 0x1f1, 20, "BG"),
        ("random", 0x014, 10, "BG"),
        ("random", 0x055, 12, "BG"),
        ("multicol", 0x1d9, 1, "BG"),
    ] {
        for mode in modes.chars() {
            let mode = if mode == 'B' { "baseline" } else { "geometry" };
            let id = format!("layout_equality/size_cache.rs/{family}/{seed:08x}/{mode}");
            let world = attribution::world(&id, &entries).unwrap();
            let mut draw = attribution::draw(&id, world, turn, None);
            let outcome = engine::with_expected(&draw.case, 0., || draw.expected.clone());
            if let Outcome::Differs(detail) = &outcome {
                draw.difference = Some(format!("turn {turn} {detail}"));
            }
            outcomes.push(outcome);
            draws.push(draw);
        }
    }
    let mut browser = Browser::start().unwrap();
    let results = attribution::attribute(&mut browser, &draws).unwrap();
    let mut table = String::from("# browser 156.0.8078.4 / pinned Ahem\n");
    for ((draw, mut result), outcome) in draws.iter().zip(results).zip(outcomes) {
        if let Outcome::Unsupported(reason) = outcome {
            result.class = "unsupported";
            let root = draw.case.nodes[0].id;
            let reading = browser.measure(std::slice::from_ref(&draw.page)).unwrap();
            result.reason = format!("{reason}; root #{root} {:?}", reading[0][&root].frame);
        }
        writeln!(table, "{}", attribution::record(draw, &result)).unwrap();
    }
    let path = ledger_path().with_file_name("replaced-disputes.tsv");
    if std::env::var("EXACT_CONTROLS_RECORD").as_deref() == Ok("1") {
        floor::write(&path, &table);
    } else {
        assert_eq!(floor::live(&path), table);
    }
}

/// Move only the fragmenting boundary or the replaced box. Each control
/// keeps the original measured rectangle and the complete solver comparison.
#[test]
#[ignore = "draws the ten fragmented replaced documents and their controls"]
fn replaced_images_at_column_breaks() {
    use super::{attribution, corpus, engine, replaced_inputs::Encoding};
    let entries = corpus::inventory();
    let mut browser = Browser::start().unwrap();
    let mut table=String::from("# browser 156.0.8078.4 / pinned Ahem\n# document / turn / changed node / declaration / page / measured box / rectangle / fragments / solver differences\n");
    for (family, seed, turn, observed) in [
        ("multicol", 0x57, 9, 31),
        ("multicol", 0x62, 11, 29),
        ("multicol", 0x106, 10, 16),
        ("multicol", 0x140, 0, 8),
        ("random", 0x140, 0, 8),
    ] {
        let controls: &[(u32, &str)] = match seed {
            0x57 => &[(31, "break-inside:avoid"), (1, "column-fill:auto")],
            0x62 => &[(29, "break-before:auto"), (28, "margin-top:0px")],
            0x106 => &[
                (16, "width:0px;height:0px"),
                (16, "margin-top:0px"),
                (4, "break-inside:avoid"),
                (1, "column-fill:auto"),
            ],
            _ => &[(19, "break-before:auto")],
        };
        for mode in ["baseline", "geometry"] {
            let id = format!("layout_equality/size_cache.rs/{family}/{seed:08x}/{mode}");
            let d = attribution::draw(&id, attribution::world(&id, &entries).unwrap(), turn, None);
            let d = Encoding::Web.apply(d.case);
            for (node, css) in std::iter::once((0, "")).chain(controls.iter().copied()) {
                let mut case = attribution::clone_case(&d);
                if node != 0 {
                    let source = &mut case.nodes.iter_mut().find(|n| n.id == node).unwrap().css;
                    // Replacing an authored value keeps its declaration position.
                    for change in css.split(';') {
                        let name = change.split_once(':').unwrap().0;
                        let mut found = false;
                        let mut rows: Vec<_> = source
                            .split(';')
                            .map(|r| {
                                if r.split_once(':').is_some_and(|(k, _)| k == name) {
                                    found = true;
                                    change
                                } else {
                                    r
                                }
                            })
                            .collect();
                        if !found {
                            rows.push(change);
                        }
                        *source = rows.join(";");
                    }
                }
                let page = super::departures::page(&case);
                let read = browser.measure(std::slice::from_ref(&page)).unwrap();
                let boxes = &read[0];
                let got = match engine::solved(&case) {
                    Ok(s) => attribution::compare(
                        &case.nodes.iter().map(|n| n.id).collect::<Vec<_>>(),
                        boxes,
                        &attribution::solver_values(&s),
                        &s.scrollers,
                        attribution::Side::Solver,
                        "solver",
                    )
                    .disagreements
                    .join("; "),
                    Err(outcome) => outcome.fields().1.to_owned(),
                };
                let original = node == 0;
                if original {
                    assert!(!got.is_empty(), "original {id}");
                }
                if node != 16 && !original {
                    assert!(got.is_empty(), "{id} {css} {got}");
                }
                let b = &boxes[&observed];
                writeln!(
                    table,
                    "{id}\t{turn}\t{node}\t{css}\t{:016x}\t{observed}\t{:?}\t{:?}\t{}",
                    digest(&page),
                    b.frame,
                    b.pieces,
                    if got.is_empty() { "agrees" } else { &got }
                )
                .unwrap();
            }
        }
    }
    let path = ledger_path().with_file_name("replaced-columns.tsv");
    if std::env::var("EXACT_CONTROLS_RECORD").as_deref() == Ok("1") {
        floor::write(&path, &table)
    } else {
        assert_eq!(floor::live(&path), table);
    }
}

/// A browser departure at the first differing turn cannot qualify a document
/// whose original dispute still disagrees, or whose web input is still held.
#[test]
fn the_replaced_source_bar_includes_its_other_measured_turns() {
    let source = include_str!("../../replaced-inputs.tsv");
    let ledger = floor::live(&ledger_path());
    let classes: std::collections::BTreeMap<_, _> = ledger
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some((fields.next()?, fields.next()?))
        })
        .collect();
    let disputes = super::attribution::parse(&floor::live(
        &ledger_path().with_file_name("replaced-disputes.tsv"),
    ))
    .unwrap();
    let mut modes = 0;
    let mut qualified = 0;
    for line in source.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let [id, _, context, retained] = fields[..] else {
            panic!("malformed replaced source {line}");
        };
        if context != "replaced" {
            continue;
        }
        modes += 1;
        let first = matches!(classes[id], "matched" | "departs");
        let drawn = disputes.get(id).is_none_or(|row| row.class == "departs");
        qualified += usize::from(first && drawn && retained == "-");
    }
    assert_eq!(modes, 274);
    assert_eq!(
        qualified, 256,
        "generated documents at the replaced source bar"
    );
}
