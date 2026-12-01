//! White space before an absolutely positioned box's place, captured from
//! the pinned browser: a collapsible space that ends a line before the
//! place is the line's trailing white space (CSS Text 3 §4.1.3), the place
//! being no content of the line. The controls around it hold what that rule
//! leaves alone: a space before an atomic inline that has a fragment, empty
//! or not; a preserved space; a space before a place in the middle of a
//! line; and a place with no space before it. Each in both directions,
//! with a block-level and an inline-level positioned box and two in a row.
use super::inline::{browser_matches_capture, matches_kept, span};
use crate::{
    document::{Element, Node},
    geometry::Frames,
    property::{Property as P, Size},
};
use exact_layout::{Direction, Display, Position, WhiteSpace};

const FAMILY: &str = "space-before-a-positioned-box";

fn positioned(element: Element) -> Node {
    Node {
        element,
        ..Node::default()
    }
    .with(P::Position(Position::Absolute))
    .with(P::Width(Size::Px(40)))
    .with(P::Height(Size::Px(10)))
}

fn atomic(width: u16) -> Node {
    Node::default()
        .with(P::Display(Display::InlineBlock))
        .with(P::Width(Size::Px(width)))
        .with(P::Height(Size::Px(width)))
}

fn controls() -> Vec<(String, Node)> {
    let follows: [(&str, fn() -> Vec<Node>); 5] = [
        ("a positioned div", || vec![positioned(Element::Div)]),
        ("a positioned span", || vec![positioned(Element::Span)]),
        ("two positioned spans", || {
            vec![positioned(Element::Span), positioned(Element::Span)]
        }),
        ("an empty inline-block", || vec![atomic(0)]),
        ("a 4px inline-block", || vec![atomic(4)]),
    ];
    // Seventeen 16 px advances are 272 px and the space is 16 px more.
    let texts = [
        (
            "a full line and a space that fits",
            "XXXXX XXXXX XXXXX ",
            300,
        ),
        (
            "a full line and a space that overflows",
            "XXXXX XXXXX XXXXX ",
            280,
        ),
        ("a full line and no space", "XXXXX XXXXX XXXXX", 280),
        ("a space in the middle of a line", "XX ", 300),
    ];
    let mut cases = Vec::new();
    for direction in [Direction::Ltr, Direction::Rtl] {
        for white_space in [
            WhiteSpace::Normal,
            WhiteSpace::PreLine,
            WhiteSpace::PreWrap,
            WhiteSpace::BreakSpaces,
            WhiteSpace::Pre,
        ] {
            for (text_name, text, width) in texts {
                for (follows_name, boxes) in follows {
                    let mut children = boxes();
                    children.push(span("ZZ"));
                    children.push(Node::default().with(P::Height(Size::Px(7))));
                    let root = Node {
                        text: text.into(),
                        children,
                        ..Node::default()
                    }
                    .with(P::Width(Size::Px(width)))
                    .with(P::Position(Position::Relative))
                    .with(P::WhiteSpace(white_space))
                    .with(P::Direction(direction));
                    cases.push((
                        format!("{direction:?} {white_space:?}, {text_name}, then {follows_name}"),
                        root,
                    ));
                }
            }
        }
    }
    cases.extend(product());
    cases
}

/// A paragraph drawn from a pattern. `P` is a positioned span, `D` a
/// positioned div, `W` a positioned span whose own `white-space` is not its
/// paragraph's, `E` an empty span, `~` a soft hyphen, `|` a right-to-left
/// mark, and `^` no box at all. Text before the first of those is the
/// paragraph's own; each later run of text is a span.
fn drawn(pattern: &str, white_space: WhiteSpace) -> Node {
    let mut root = Node::default();
    let mut text = String::new();
    let mut own = true;
    for ch in pattern.chars() {
        let node = match ch {
            'P' => Some(positioned(Element::Span)),
            'D' => Some(positioned(Element::Div)),
            'W' => Some(positioned(Element::Span).with(P::WhiteSpace(
                if exact_text::whitespace::collapses(white_space) {
                    WhiteSpace::PreWrap
                } else {
                    WhiteSpace::Normal
                },
            ))),
            'E' => Some(span("")),
            '^' => None,
            '~' => {
                text.push('\u{ad}');
                continue;
            }
            '|' => {
                text.push('\u{200f}');
                continue;
            }
            _ => {
                text.push(ch);
                continue;
            }
        };
        if own {
            root.text = std::mem::take(&mut text);
            own = false;
        } else if !text.is_empty() {
            root.children.push(span(&std::mem::take(&mut text)));
        }
        root.children.extend(node);
    }
    if own {
        root.text = text;
    } else if !text.is_empty() {
        root.children.push(span(&text));
    }
    root.children
        .push(Node::default().with(P::Height(Size::Px(7))));
    root
}

/// Where a group of places stands (`@`): at the start of a paragraph, in a
/// word, on each side of a space, at the end, and beside a forced break, a
/// tab, a soft hyphen, an empty inline and a right-to-left mark (which a
/// neutral place takes its level beside). With 16 px
/// advances `XXX XX` is 96 px: it fits 400 px with all that follows, 116 px
/// with the space after it, 100 px without that space, and 40 px not at all.
const CONTEXTS: [&str; 22] = [
    "@XXX XX XXX",
    "@ XXX XX XXX",
    " @ XXX XX XXX",
    "XXX X@X XXX",
    "XXX XX @XXX",
    "XXX XX@ XXX",
    "XXX XX @ XXX",
    "XXX XX XXX@",
    "XXX XX XXX @",
    "XXX XX\n@XXX",
    "XXX XX@\nXXX",
    "XXX XX @\n XXX",
    "XXX XX\t@XXX",
    "XXX XX@\tXXX",
    "XXX XX~@XXX",
    "XXX XX@~XXX",
    "XXX XX @EXXX",
    "XXX XX E@XXX",
    "XXX XX @E",
    "XXX XX|@ XXX",
    "XXX XX |@XXX",
    "XXX XX  @  XXX",
];
/// The contexts every group of places is drawn in; one positioned span is
/// drawn in all of them.
const EVERY_GROUP: [usize; 10] = [1, 4, 5, 6, 8, 11, 14, 18, 19, 21];
const GROUPS: [&str; 4] = ["D", "W", "PP", "P P"];
const WIDTHS: [u16; 4] = [400, 116, 100, 40];
/// An empty inline before and after a place (`@`) at every position: at the
/// start of a paragraph, in a word, on each side of a space, between two
/// spaces, at the paragraph's end with and without a space before it, on
/// both sides of the place, and after one letter.
const EMPTIES: [&str; 14] = [
    "E@XXX XX XXX",
    "@EXXX XX XXX",
    "XXX XE@X XXX",
    "XXX X@EX XXX",
    "XXX XXE@ XXX",
    "XXX XX@E XXX",
    "XXX XX E@ XXX",
    "XXX XX @E XXX",
    "XXX XX XXXE@",
    "XXX XX XXX@E",
    "XXX XX XXX E@",
    "XXX XX XXX @E",
    "XXX XX XXXE@E",
    "XE@",
];

/// The product: each pattern under every `white-space` value, in both
/// directions, at a width that fits, two that wrap and one that overflows.
fn product() -> Vec<(String, Node)> {
    let mut patterns: Vec<String> = CONTEXTS.iter().map(|c| c.replace('@', "P")).collect();
    for group in GROUPS {
        patterns.extend(EVERY_GROUP.iter().map(|&c| CONTEXTS[c].replace('@', group)));
    }
    // Each context with no place in it, its text divided among the same
    // boxes: what the paragraph does alone.
    patterns.extend(CONTEXTS.iter().map(|c| c.replace('@', "^")));
    patterns.extend(EVERY_GROUP.iter().map(|&c| CONTEXTS[c].replace('@', "^ ^")));
    // An empty inline beside an inline-level and a block-level place, and
    // beside no place.
    for group in ["P", "D", "^"] {
        patterns.extend(EMPTIES.iter().map(|c| c.replace('@', group)));
    }
    patterns.extend([16, 17].map(|c| CONTEXTS[c].replace('@', "D")));
    let mut cases = Vec::new();
    for pattern in &patterns {
        for direction in [Direction::Ltr, Direction::Rtl] {
            for white_space in [
                WhiteSpace::Normal,
                WhiteSpace::Nowrap,
                WhiteSpace::PreLine,
                WhiteSpace::PreWrap,
                WhiteSpace::BreakSpaces,
                WhiteSpace::Pre,
            ] {
                for width in WIDTHS {
                    let root = drawn(pattern, white_space)
                        .with(P::Width(Size::Px(width)))
                        .with(P::Position(Position::Relative))
                        .with(P::WhiteSpace(white_space))
                        .with(P::Direction(direction));
                    cases.push((
                        format!("drawn {pattern:?} {direction:?} {white_space:?} {width}px"),
                        root,
                    ));
                }
            }
        }
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_space_before_a_positioned_box_matches_its_capture() {
    browser_matches_capture(FAMILY, &controls());
}

/// The place-free control a drawn control with places is judged beside: the
/// same text in the same boxes with every place taken out.
fn baseline(name: &str) -> Option<String> {
    let (pattern, tail) = name.strip_prefix("drawn \"")?.split_once("\" ")?;
    if !pattern.contains(['P', 'D', 'W']) {
        return None;
    }
    let free = pattern.replace("PP", "^").replace(['P', 'D', 'W'], "^");
    Some(format!("drawn \"{free}\" {tail}"))
}

/// One compared field that differs: the box, the field, the browser's value
/// and the solver's.
type Field = (usize, &'static str, String, String);

/// Every compared field of a control that differs, in box order: what
/// `compare_all` reads, each list as one field.
fn differences(expected: &Frames, actual: &Frames) -> Vec<Field> {
    let mut out = Vec::new();
    for (node, (want, got)) in expected.iter().zip(actual).enumerate() {
        let mut field = |name, want: String, got: String| {
            if want != got {
                out.push((node, name, want, got));
            }
        };
        let (Some(want), Some(got)) = (want, got) else {
            let present = |f: &Option<_>| if f.is_some() { "1" } else { "-" }.to_string();
            field("box", present(want), present(got));
            continue;
        };
        let list =
            |rects: &Option<Vec<[i32; 4]>>| format!("{:?}", rects.as_deref().unwrap_or_default());
        if want.inline() {
            field("pieces", list(&want.pieces), list(&got.pieces));
        } else {
            field(
                "rect",
                format!("{:?}", want.rect),
                format!("{:?}", got.rect),
            );
            field(
                "scroll",
                format!("{:?}", want.scroll),
                format!("{:?}", got.scroll),
            );
        }
        if want.text.is_some() {
            field("lines", list(&want.text), list(&got.text));
        }
        field(
            "port",
            format!("{:?}", want.port),
            format!("{:?}", got.port),
        );
    }
    out
}

/// The first six measurements apply to the place-free paragraph. The
/// remaining four distinguish placements beside a matching paragraph.
const CAUSES: [(&str, &str); 10] = [
    (
        "collapsed-space span",
        "a span whose only space collapses has an empty inline rectangle",
    ),
    (
        "newline beside a span",
        "a preserved newline has a zero-width range on the line it ends",
    ),
    (
        "soft hyphen begins a span",
        "an untaken soft hyphen belongs to its text run, and a taken hyphen adds its own piece",
    ),
    (
        "hanging tab",
        "the text range includes a hanging tab through its stop",
    ),
    (
        "right-to-left mark in a span",
        "a directional mark has a zero-width range at its visual position",
    ),
    (
        "preserved spaces at an edge",
        "preserved spaces are split into pieces at shaping and bidi item boundaries",
    ),
    (
        "place beside a break-spaces line's last space",
        "the place follows the visual level of the preserved space",
    ),
    (
        "break-spaces empty inline",
        "a place after an empty inline between preserved spaces can stay with the first space",
    ),
    (
        "preserved spaces after a place",
        "a fitting run of spaces alone after a leading place splits at its first space",
    ),
    (
        "places after an overflowing word",
        "the places wrap at the end of the word's bidi run or inline",
    ),
];

/// The cause of a differing control: `paragraph` says it has no place, or
/// that its place-free baseline differs.
fn cause(name: &str, paragraph: bool) -> &'static str {
    let (pattern, direction, white_space, _) = parts(name);
    let collapses = matches!(white_space, "Normal" | "Nowrap" | "PreLine");
    let cells: Vec<char> = pattern.chars().collect();
    let boxed = |c: char| matches!(c, 'P' | 'D' | 'W' | 'E' | '^');
    // A span whose only text is spaces: spaces between two boxes.
    let space_span = (0..cells.len()).any(|i| {
        boxed(cells[i])
            && cells.get(i + 1) == Some(&' ')
            && cells[i + 1..]
                .iter()
                .find(|c| **c != ' ')
                .is_some_and(|c| boxed(*c))
    });
    let has = |c: char| cells.contains(&c);
    let index = if !paragraph {
        match white_space {
            "BreakSpaces" if direction == "Rtl" => 6,
            "BreakSpaces" if has('E') => 7,
            _ if pattern.ends_with("P P") => 9,
            _ => 8,
        }
    } else if collapses && space_span {
        0
    } else if has('\n') && white_space != "Normal" && white_space != "Nowrap" {
        1
    } else if cells
        .windows(2)
        .any(|pair| boxed(pair[0]) && pair[1] == '\u{ad}')
    {
        2
    } else if has('\t') {
        3
    } else if has('\u{200f}') {
        4
    } else {
        5
    };
    CAUSES[index].0
}

/// The capture's frames of one control and the solver's.
fn read<'a>(cases: &'a [(String, Node)], name: &str) -> (&'a Node, Frames, Frames) {
    let capture = std::fs::read_to_string(crate::captures::data_path(&format!(
        "controls-{FAMILY}.tsv"
    )))
    .unwrap();
    let at = cases.iter().position(|(case, _)| case == name).unwrap();
    let row = capture.lines().nth(at).unwrap();
    let expected = crate::captures::parse_frames(0, row.split('\t').skip(2)).unwrap();
    let node = &cases[at].1;
    match crate::engine::read_for(super::inline::harness(), node) {
        Ok(crate::engine::Reading::Frames(actual)) => (node, expected, actual),
        other => panic!("{name} is not read as frames: {other:?}"),
    }
}

/// Whether a drawn control with places stands beside its place-free
/// baseline, given the fields of each that differ from the browser: no
/// place differs, and every other box differs exactly as it does in the
/// baseline. A drawn control's boxes are its root and the root's children,
/// and the baseline has the same ones without the places.
fn stands_beside(node: &Node, own: &[Field], free: &[Field]) -> bool {
    let place = |b: usize| {
        b > 0
            && node.children[b - 1]
                .properties
                .contains(&P::Position(Position::Absolute))
    };
    let shared = |b: usize| (0..b).filter(|&earlier| !place(earlier)).count();
    own.iter().all(|(b, field, want, got)| {
        !place(*b) && free.contains(&(shared(*b), *field, want.clone(), got.clone()))
    })
}

/// The family judged control by control. A control matches when no
/// compared field differs. A control with places whose place-free baseline
/// differs is judged beside that baseline: it stands when every place's
/// rectangle is the browser's and every other box differs from the browser
/// exactly as it does in the baseline, field for field and value for
/// value, so that the place is where the browser puts it on the lines the
/// solver made. Every other differing control is a row: its name, its
/// cause and its first differing field.
fn judged() -> String {
    let cases = controls();
    let capture = std::fs::read_to_string(crate::captures::data_path(&format!(
        "controls-{FAMILY}.tsv"
    )))
    .unwrap();
    let mut differing = Vec::new();
    for ((name, node), row) in cases.iter().zip(capture.lines()) {
        let expected = crate::captures::parse_frames(0, row.split('\t').skip(2)).unwrap();
        let actual = match crate::engine::read_for(super::inline::harness(), node) {
            Ok(crate::engine::Reading::Frames(actual)) => actual,
            other => panic!("{name} is not read as frames: {other:?}"),
        };
        let fields = differences(&expected, &actual);
        let compared = crate::geometry::compare_all(&expected, &actual);
        assert_eq!(
            fields.is_empty(),
            compared.difference.is_none() && compared.unpublished == 0,
            "{name}: the fields read here are not the comparison's"
        );
        differing.push(fields);
    }
    let index: std::collections::HashMap<&str, usize> = cases
        .iter()
        .enumerate()
        .map(|(i, (name, _))| (name.as_str(), i))
        .collect();
    let mut beside = 0;
    let mut rows = Vec::new();
    for (i, (name, node)) in cases.iter().enumerate() {
        if differing[i].is_empty() {
            continue;
        }
        let free = baseline(name).map(|free| &differing[index[free.as_str()]]);
        if free.is_some_and(|free| !free.is_empty() && stands_beside(node, &differing[i], free)) {
            beside += 1;
            continue;
        }
        let (b, field, want, got) = &differing[i][0];
        let paragraph = free.is_none_or(|free| !free.is_empty());
        rows.push((
            name,
            cause(name, paragraph),
            format!("{b} {field} {want} {got}"),
        ));
    }
    let mut out = format!(
        "# family\tcontrols\tmatching\tstanding beside a differing baseline\tdiffering\n\
         # {FAMILY}\t{}\t{}\t{beside}\t{}\n\
         # cause\tdiffering with no place\tdiffering with a place\tbrowser geometry\n",
        cases.len(),
        cases.len() - beside - rows.len(),
        rows.len(),
    );
    for (cause, what) in CAUSES {
        let count = |places: bool| {
            rows.iter()
                .filter(|(name, c, _)| *c == cause && baseline(name).is_some() == places)
                .count()
        };
        out.push_str(&format!(
            "# {cause}\t{}\t{}\t{what}\n",
            count(false),
            count(true)
        ));
    }
    for (name, cause, first) in rows {
        out.push_str(&format!("{FAMILY}\t{name}\t{cause}\t{first}\n"));
    }
    out
}

/// Every control is judged, and the ones that differ are the rows kept in
/// the tree, each by name with its cause and its first differing field.
#[test]
fn space_before_a_positioned_box_matches_the_browser() {
    matches_kept(&format!("controls-{FAMILY}-differing.tsv"), &judged());
}

/// Seeded: in a control that stands beside its differing baseline, a place
/// moved one unit no longer stands, nor does another box moved one unit,
/// nor a field of the paragraph that differs otherwise than the baseline's.
#[test]
fn seeded_place_beside_a_differing_baseline_is_judged() {
    let cases = controls();
    let name = "drawn \"XXX XX\\tPXXX\" Ltr Pre 400px";
    let (node, expected, mut actual) = read(&cases, name);
    let (_, free_expected, mut free_actual) = read(&cases, &baseline(name).unwrap());
    // Give both paragraphs the same seeded loss of one unit of tab width.
    for frames in [&mut actual, &mut free_actual] {
        frames[0].as_mut().unwrap().text.as_mut().unwrap()[0][2] -= 1;
    }
    let free = differences(&free_expected, &free_actual);
    assert_eq!(free.len(), 1);
    let stands = |actual: &Frames| stands_beside(node, &differences(&expected, actual), &free);
    assert!(stands(&actual));
    for (moved, edge) in [(1, 0), (1, 1), (3, 1)] {
        let mut seeded = actual.clone();
        seeded[moved].as_mut().unwrap().rect[edge] += 1;
        assert!(!stands(&seeded), "box {moved} moved and the control stands");
    }
    let mut seeded = actual.clone();
    seeded[0].as_mut().unwrap().text.as_mut().unwrap()[0][2] -= 1;
    assert!(
        !stands(&seeded),
        "a line differs otherwise and the control stands"
    );
}

/// The pattern, direction, `white-space` and width a drawn control names.
fn parts(name: &str) -> (String, &str, &str, &str) {
    let (pattern, tail) = name
        .strip_prefix("drawn \"")
        .and_then(|rest| rest.split_once("\" "))
        .unwrap_or_else(|| panic!("{name} is no drawn control"));
    let mut tail = tail.split(' ');
    let pattern = pattern
        .replace("\\n", "\n")
        .replace("\\t", "\t")
        .replace('~', "\u{ad}")
        .replace('|', "\u{200f}");
    let mut next = || tail.next().unwrap();
    (pattern, next(), next(), next())
}

/// Each part of the place rule left out turns exactly the controls kept for
/// it, each by a differing edge.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_place_parts_turn_their_controls() {
    use exact_text::items::PlaceRule as R;
    let cases = controls();
    for (rule, file) in [
        (R::Collapsing, "place-collapsing"),
        (R::BreakSpacesLevel, "break-spaces-resolved-level"),
        (R::OverflowingWord, "overflowing-word-before-places"),
        (R::PlaceBetweenSpaces, "break-spaces-empty-inline"),
        (R::SpaceAfterPlace, "spaces-after-leading-place"),
        (R::LeadingSpaceRun, "leading-preserved-spaces"),
        (R::HyphenBeforeSpace, "soft-hyphen-before-space"),
        (R::DiscretionaryPiece, "discretionary-hyphen-piece"),
        (R::DirectionalMark, "directional-mark-range"),
        (R::TabRange, "tab-selection-range"),
        (R::WrapBeforeNewline, "wrap-before-separate-newline"),
        (R::SeparatedPlaces, "soft-break-through-places"),
        (R::NewlineRange, "preserved-newline-range"),
        (R::LeadingTrim, "place-leading-trim"),
        (R::TrailingTrim, "place-trailing-trim"),
        (R::Reset, "place-reset"),
        (R::Wrap, "place-wrap"),
        (R::SoftHyphen, "place-soft-hyphen"),
        (R::EndStays, "place-end-stays"),
        (R::RemovedBesideNext, "place-removed-beside-next"),
    ] {
        let rule = exact_layout_block::BlockRule::Place(rule);
        super::seeds::turns_exactly(FAMILY, &cases, rule, file);
    }
}

/// Seed: a frame that hands the text engine a positioned box's place as an
/// atomic inline with a fragment.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_space_before_place_trails_turns_its_controls() {
    let rule = exact_layout_block::BlockRule::SpaceBeforePlaceTrails;
    super::seeds::turns_exactly(FAMILY, &controls(), rule, "space-before-place-trails");
}

/// Seed: an empty inline box before a block-level place that is no content
/// before it.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_box_before_block_place_turns_its_controls() {
    let rule = exact_layout_block::BlockRule::BoxBeforeBlockPlace;
    super::seeds::turns_exactly(FAMILY, &controls(), rule, "box-before-block-place");
}

/// Omitting the collapsed box can remove its only published piece. Keep
/// that absence as the measured field, including its box and rectangle.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_collapsed_box_turns_its_controls() {
    use std::fmt::Write;
    let capture = std::fs::read_to_string(crate::captures::data_path(&format!(
        "controls-{FAMILY}.tsv"
    )))
    .unwrap();
    let rule = exact_layout_block::BlockRule::Place(exact_text::items::PlaceRule::CollapsedBox);
    let cases = controls();
    assert_eq!(cases.len(), capture.lines().count());
    let mut rows = String::new();
    for ((name, node), row) in cases.iter().zip(capture.lines()) {
        let mut fields = row.split('\t');
        assert_eq!(fields.next(), Some(name.as_str()));
        let harness = super::inline::harness();
        assert_eq!(
            fields.next().unwrap(),
            crate::captures::document_digest(harness, node)
        );
        let expected = crate::captures::parse_frames(0, fields).unwrap();
        let Ok(crate::engine::Reading::Frames(applied)) = crate::engine::read_for(harness, node)
        else {
            panic!("{name} is not read as frames");
        };
        if !differences(&expected, &applied).is_empty() {
            continue;
        }
        let seeded = super::seeds::frames_omitting(node, rule);
        if let Some((b, field, want, got)) = differences(&expected, &seeded).first() {
            writeln!(rows, "{FAMILY}\t{name}\t{b} {field} {want} {got}").unwrap();
        }
    }
    assert!(!rows.is_empty());
    matches_kept("block-seeds/collapsed-space-box.tsv", &rows);
}
