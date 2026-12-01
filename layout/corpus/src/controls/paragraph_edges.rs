//! Text, preserved separators and culled inline rectangles at line edges.
use super::inline::{compare_with_digest, matches_kept, span};
use crate::{
    captures::{atomic_write, data_path, hex, render_frames},
    document::Node,
    property::{Property as P, Size},
};
use exact_layout::{Direction, Display, FloatSide, Position, WhiteSpace};
use std::{
    fmt::Write,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

pub(super) const FAMILY: &str = "paragraph-line-edges";
pub(super) const PLACES: &str = "places-at-text-edges";
const MODES: [WhiteSpace; 6] = [
    WhiteSpace::Normal,
    WhiteSpace::Nowrap,
    WhiteSpace::PreLine,
    WhiteSpace::Pre,
    WhiteSpace::PreWrap,
    WhiteSpace::BreakSpaces,
];

fn block(text: &str, children: Vec<Node>) -> Node {
    Node {
        text: text.into(),
        children,
        ..Node::default()
    }
}

// A text sibling after an element has no principal box. The solver receives
// its characters through display:contents; the page writes a DOM text node.
fn tail(text: &str) -> Node {
    span(text).with(P::Display(Display::Contents))
}

fn cases() -> Vec<(String, Node)> {
    let mut out = Vec::new();
    for dir in [Direction::Ltr, Direction::Rtl] {
        let mut add = |name: String, root: Node, mode, width, em| {
            out.push((
                format!("{name} {dir:?} {mode:?} {width}px"),
                root.with(P::Direction(dir))
                    .with(P::WhiteSpace(mode))
                    .with(P::Width(Size::Px(width)))
                    .with(P::FontSize(em))
                    .with(P::LineHeight(em)),
            ));
        };
        for mode in [
            WhiteSpace::Normal,
            WhiteSpace::PreWrap,
            WhiteSpace::BreakSpaces,
        ] {
            for width in [32, 40, 48, 64, 96] {
                for (name, root) in [
                    ("word", block("ab\u{ad}cd", vec![])),
                    ("same text", block("ab\u{ad} cd", vec![])),
                    ("following span", block("ab\u{ad}", vec![span(" cd")])),
                    ("space span", block("ab\u{ad}", vec![span(" "), span("cd")])),
                    ("after space", block("ab\u{ad} ", vec![span("cd")])),
                    ("paragraph end", block("ab\u{ad}", vec![])),
                    ("trailing space", block("ab\u{ad} ", vec![])),
                ] {
                    add(format!("hyphen {name}"), root, mode, width, 16);
                }
            }
        }
        for width in [32, 40, 48] {
            for word in ["a", "ab", "abc"] {
                add(
                    format!("word before kept prefix {word}"),
                    block(word, vec![span(" cd")]),
                    WhiteSpace::BreakSpaces,
                    width,
                    16,
                );
            }
        }
        for width in [50, 64, 112] {
            for mode in [WhiteSpace::Normal, WhiteSpace::PreWrap] {
                add(
                    "hyphen before long word".into(),
                    block("ab\u{ad} WWW", vec![]),
                    mode,
                    width,
                    16,
                );
            }
        }
        for suffix in [" ", "\n", ""] {
            let float =
                block(&format!("aaa bb\u{ad}{suffix}"), vec![]).with(P::Float(FloatSide::Left));
            add(
                format!("max-content {suffix:?}"),
                block("", vec![float]),
                WhiteSpace::Normal,
                160,
                10,
            );
        }
        for mode in MODES {
            for (name, left, right) in [("words", "a", "b"), ("wide", "中", "文")] {
                add(
                    format!("collapse {name} unboxed"),
                    block(&format!("{left}\n{right}"), vec![]),
                    mode,
                    120,
                    16,
                );
                for (placement, before, inside, after) in [
                    ("space", "", " ", ""),
                    ("newline before", "\n", " ", ""),
                    ("newline inside", " ", "\n", ""),
                    ("newline after", " ", " ", "\n"),
                    ("indented", "\n ", " ", " \n"),
                ] {
                    add(
                        format!("collapse {name} {placement}"),
                        block(
                            &format!("{left}{before}"),
                            vec![span(inside), tail(&format!("{after}{right}"))],
                        ),
                        mode,
                        120,
                        16,
                    );
                }
            }
        }
        for mode in [
            WhiteSpace::PreWrap,
            WhiteSpace::BreakSpaces,
            WhiteSpace::Pre,
        ] {
            for width in [30, 40, 50, 80] {
                for depth in [2, 3] {
                    for (separator, ws) in [("space", " "), ("tab", "\t")] {
                        for continues in [false, true] {
                            let inner =
                                span(&format!("aaa{ws}{}", if continues { "bbbbbb" } else { "" }));
                            let mut outer = span("");
                            outer.children.push(inner);
                            if !continues {
                                outer.children.push(tail("bbbbbb"));
                            }
                            if depth == 3 {
                                outer = Node {
                                    children: vec![outer],
                                    ..span("")
                                };
                            }
                            add(
                                format!("nested {depth} {separator} continues {continues}"),
                                block("", vec![outer]),
                                mode,
                                width,
                                10,
                            );
                        }
                    }
                }
            }
        }
        for width in [32, 40, 48] {
            for letters in ["ab", "אב"] {
                for same in [false, true] {
                    let mut children =
                        vec![span(&format!("{letters} {}", if same { "\n" } else { "" }))
                            .with(P::Direction(Direction::Rtl))];
                    if !same {
                        children.push(span("\n"));
                    }
                    children.push(span("x"));
                    add(
                        format!("newline {letters} same {same}"),
                        block("", children),
                        WhiteSpace::BreakSpaces,
                        width,
                        16,
                    );
                }
            }
        }
        for mode in [WhiteSpace::PreWrap, WhiteSpace::BreakSpaces] {
            for width in [40, 48] {
                for empty in [true, false] {
                    for split in [true, false] {
                        let mut children = Vec::new();
                        if empty {
                            children.push(span(""));
                        }
                        if split {
                            children.extend([span("  "), span("XXX")]);
                        } else {
                            children.push(span("  XXX"));
                        }
                        add(
                            format!("continuation empty {empty} split {split}"),
                            block("XXX XX  ", children),
                            mode,
                            width,
                            16,
                        );
                    }
                }
            }
        }
        for mark in ['\u{200e}', '\u{200f}', '\u{61c}'] {
            add(
                format!("mark U+{:04X}", u32::from(mark)),
                block("ab", vec![span(&mark.to_string()), span(" cd")]),
                WhiteSpace::Normal,
                48,
                16,
            );
        }
        add(
            "tab stop".into(),
            block("a\tb", vec![]),
            WhiteSpace::Pre,
            200,
            16,
        );
    }
    out
}

fn placed() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    let place = || {
        span("")
            .with(P::Position(Position::Absolute))
            .with(P::Width(Size::Px(4)))
            .with(P::Height(Size::Px(4)))
    };
    for dir in [Direction::Ltr, Direction::Rtl] {
        for (name, root) in [
            ("continuous text", block("XXX ", vec![place(), tail(" Y")])),
            (
                "word closes before space",
                block("", vec![span("XXX"), tail(" "), place(), tail(" Y")]),
            ),
            (
                "space owns a box",
                block("XXX", vec![span(" "), place(), tail(" Y")]),
            ),
            (
                "one inline text run",
                block(
                    "",
                    vec![Node {
                        children: vec![place(), tail(" Y")],
                        ..span("XXX ")
                    }],
                ),
            ),
        ] {
            cases.push((
                format!("{name} {dir:?} PreWrap 40px"),
                root.with(P::Direction(dir))
                    .with(P::WhiteSpace(WhiteSpace::PreWrap))
                    .with(P::Width(Size::Px(40)))
                    .with(P::Position(Position::Relative)),
            ));
        }
        for mode in [WhiteSpace::PreWrap, WhiteSpace::BreakSpaces] {
            for width in [40, 48, 64, 100, 116] {
                for empty in [true, false] {
                    for split in [true, false] {
                        let mut children = Vec::new();
                        if empty {
                            children.push(span(""));
                        }
                        children.push(place());
                        if split {
                            children.extend([span("  "), span("XXX")]);
                        } else {
                            children.push(span("  XXX"));
                        }
                        let name = format!(
                            "wrapped spaces empty {empty} split {split} {dir:?} {mode:?} {width}px"
                        );
                        let root = block("XXX XX  ", children)
                            .with(P::Direction(dir))
                            .with(P::WhiteSpace(mode))
                            .with(P::Width(Size::Px(width)))
                            .with(P::Position(Position::Relative));
                        cases.push((name, root));
                    }
                }
                for (name, children) in [
                    ("closing space", vec![span("XXX "), place(), tail(" Y")]),
                    (
                        "closing space before a span",
                        vec![span("XXX "), place(), span(" Y")],
                    ),
                    (
                        "leading place",
                        vec![span("XXX XX "), place(), span("  "), span("XXXX")],
                    ),
                    (
                        "empty before place",
                        vec![span("XXX XX "), span(""), place(), span("  "), span("XXXX")],
                    ),
                    (
                        "group at break",
                        vec![span("XXX XX "), place(), span(""), place(), span("XXX")],
                    ),
                    (
                        "group between spaces",
                        vec![span("XXX XX "), place(), span(""), place(), span(" XXX")],
                    ),
                ] {
                    cases.push((
                        format!("{name} {dir:?} {mode:?} {width}px"),
                        block("", children)
                            .with(P::Direction(dir))
                            .with(P::WhiteSpace(mode))
                            .with(P::Width(Size::Px(width)))
                            .with(P::Position(Position::Relative)),
                    ));
                }
            }
        }
    }
    cases
}

pub(super) fn digest(node: &Node) -> String {
    hex(format!(
        "{}\0{}\0{}",
        include_str!("../paragraph-page.mjs"),
        hex(include_bytes!("../../data/flow-square.ttf")),
        node.browser_html()
    ))
}

#[test]
#[ignore = "requires the pinned browser"]
fn browser_paragraph_edges() {
    for (family, cases) in [(FAMILY, cases()), (PLACES, placed())] {
        let mut child = Command::new("bun")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/paragraph-page.mjs"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let docs: Vec<_> = cases.iter().map(|(_, n)| n.browser_html()).collect();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&docs).unwrap())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let frames: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(frames.len(), cases.len());
        let mut rows = String::new();
        let mut hyphens = String::new();
        for ((name, node), reading) in cases.iter().zip(frames) {
            if let Some(ranges) = reading.get("hyphen") {
                writeln!(hyphens, "{name}\t{}\t{ranges}", digest(node)).unwrap();
            }
            let frame = reading["frames"].as_array().unwrap();
            assert_eq!(frame.len(), node.count());
            let frame = frame
                .iter()
                .map(crate::browser::frame)
                .collect::<Result<_, _>>()
                .unwrap();
            writeln!(rows, "{name}\t{}\t{}", digest(node), render_frames(&frame)).unwrap();
        }
        if family == FAMILY {
            check_capture("soft-hyphen-ranges", &hyphens);
        }
        check_capture(family, &rows);
    }
}

fn check_capture(family: &str, rows: &str) {
    let path = data_path(&format!("controls-{family}.tsv"));
    if std::env::var_os("EXACT_CONTROLS_RECORD").is_some() {
        atomic_write(&path, rows).unwrap();
    } else {
        assert_eq!(rows, std::fs::read_to_string(path).unwrap());
    }
}

#[test]
fn paragraph_edges_match_the_browser() {
    for (family, cases) in [(FAMILY, cases()), (PLACES, placed())] {
        let mut rows = String::new();
        for (name, result) in compare_with_digest(family, &cases, digest, |_| {}) {
            let field = result.difference.map_or_else(
                || format!("unpublished {}", result.unpublished),
                |difference| difference.to_string(),
            );
            writeln!(rows, "{name}\t{field}").unwrap();
        }
        matches_kept(&format!("controls-{family}-differing.tsv"), &rows);
    }
}

#[test]
fn discretionary_ink_matches_the_source_range() {
    use crate::engine::{face_metrics, read_seeded_for, Reading, Seeds};
    let capture = std::fs::read_to_string(data_path("controls-soft-hyphen-ranges.tsv")).unwrap();
    let mut rows = capture.lines();
    let mut differences = Vec::new();
    for (name, node) in cases()
        .into_iter()
        .filter(|(_, node)| node.browser_html().contains('\u{ad}'))
    {
        let mut row = rows.next().unwrap().split('\t');
        assert_eq!(row.next(), Some(name.as_str()));
        assert_eq!(row.next(), Some(digest(&node).as_str()));
        let ranges: Vec<[i32; 4]> = serde_json::from_str(row.next().unwrap()).unwrap();
        let expected: Vec<_> = ranges
            .into_iter()
            .filter(|r| r[2] > 0)
            .map(|[x, y, w, h]| {
                let metrics = face_metrics(h as f32 / 64.);
                [x, y + (metrics.ascent * 64.) as i32, w]
            })
            .collect();
        let ink = std::rc::Rc::default();
        let seeds = Seeds {
            glyphs: Some((0x2010, std::rc::Rc::clone(&ink))),
            ..Default::default()
        };
        assert!(matches!(
            read_seeded_for(super::inline::harness(), &node, seeds).unwrap(),
            Reading::Frames(_)
        ));
        let actual: Vec<_> = ink
            .borrow()
            .iter()
            .map(|g| {
                [
                    g.position.x.raw(),
                    g.position.y.raw(),
                    (g.glyph.advance * 64.).round() as i32,
                ]
            })
            .collect();
        if actual != expected {
            differences.push(format!("{name}: {actual:?} expected {expected:?}"));
        }
    }
    assert!(rows.next().is_none());
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_paragraph_edges() {
    use exact_layout_block::BlockRule;
    use exact_text::items::PlaceRule as R;
    for (family, cases, rules) in [
        (
            FAMILY,
            cases(),
            &[
                (R::WrapBeforeNewline, "forced-ending-after-space"),
                (R::HyphenBeforeSpace, "discretionary-word-fit"),
                (R::BreakSpacesLevel, "kept-space-prefix-level"),
                (R::SpaceAfterPlace, "nested-hanging-space"),
            ][..],
        ),
        (
            PLACES,
            placed(),
            &[
                (R::OverflowingWord, "overflowing-text-runs"),
                (R::SpaceAfterPlace, "continuing-hanging-spaces"),
                (R::SeparatedPlaces, "separated-place-opportunity"),
            ][..],
        ),
    ] {
        for &(rule, file) in rules {
            super::seeds::turns_exactly(family, &cases, BlockRule::Place(rule), file);
        }
    }
}
