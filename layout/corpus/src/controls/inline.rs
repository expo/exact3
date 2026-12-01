use crate::{
    browser::Browser,
    captures::{atomic_write, data_path, document_digest, parse_frames, render_frames},
    document::{Element, Node},
    engine::{read_for, Reading},
    geometry::{compare_all, Comparison, Frames},
    property::{Border, Extent, Length, Property as P, Size},
    ranges::{Corpus, CORPORA},
};
use exact_layout::Direction;
use std::fmt::Write;

pub(super) fn harness() -> Corpus {
    CORPORA[1]
}

pub(super) fn span(text: &str) -> Node {
    Node {
        element: Element::Span,
        text: text.into(),
        ..Node::default()
    }
}

pub(super) fn pieces() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    for direction in [Direction::Ltr, Direction::Rtl] {
        for (width, border, padding, margin) in [
            (769, 1, 1, 0),
            (53, 3, 65, 5),
            (91, 7, 900, -3),
            (191, 13, 1, 29),
        ] {
            for depth in [1, 3, 9] {
                let mut inline = span("aa aa aa aa aa aa aa aa");
                for _ in 1..depth {
                    inline = Node {
                        children: vec![inline],
                        ..span("")
                    };
                }
                inline = inline
                    .with(P::BorderLeft(Border(border)))
                    .with(P::BorderTop(Border(2)))
                    .with(P::PaddingRight(Extent::Units(padding)))
                    .with(P::PaddingBottom(Extent::Px(3)))
                    .with(P::MarginLeft(Length::Px(margin)))
                    .with(P::MarginRight(Length::Px(2)));
                let root = Node {
                    children: vec![inline],
                    ..Node::default()
                }
                .with(P::Direction(direction))
                .with(P::FontSize(20))
                .with(P::LineHeight(24))
                .with(P::Width(Size::Px(width)));
                cases.push((
                    format!("{direction:?} {width}px border {border}px padding {padding}u margin {margin}px depth {depth}"),
                    root,
                ));
            }
        }
    }
    for direction in [Direction::Ltr, Direction::Rtl] {
        for text in ["", "aa"] {
            for decorated in [false, true] {
                let mut inline = span("");
                if decorated {
                    inline = inline
                        .with(P::BorderLeft(Border(3)))
                        .with(P::PaddingRight(Extent::Px(2)));
                }
                let root = Node {
                    text: text.into(),
                    children: vec![inline],
                    ..Node::default()
                }
                .with(P::Direction(direction))
                .with(P::FontSize(20))
                .with(P::LineHeight(24))
                .with(P::Width(Size::Px(81)));
                cases.push((
                    format!("{direction:?} empty span {text:?} {decorated}"),
                    root,
                ));
            }
        }
    }
    for direction in [Direction::Ltr, Direction::Rtl] {
        for width in [47, 113, 419] {
            for first in ["abcd", "abcd "] {
                let root = Node {
                    text: first.into(),
                    children: vec![span(""), span("efgh")],
                    ..Node::default()
                }
                .with(P::Direction(direction))
                .with(P::Width(Size::Px(width)))
                .with(P::FontSize(20));
                cases.push((
                    format!("{direction:?} empty inline after {first:?}, {width}px"),
                    root,
                ));
            }
        }
    }
    cases
}

fn render(corpus: Corpus, cases: &[(String, Node)], captures: &[Frames]) -> String {
    let mut out = String::new();
    for ((name, node), frames) in cases.iter().zip(captures) {
        writeln!(
            out,
            "{name}\t{}\t{}",
            document_digest(corpus, node),
            render_frames(frames)
        )
        .unwrap();
    }
    out
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_inline_pieces_match_their_captures() {
    browser_matches_capture("inline-pieces", &pieces());
}

pub(super) fn browser_matches_capture(family: &str, cases: &[(String, Node)]) {
    browser_matches_capture_for(harness(), family, cases);
}

pub(super) fn browser_matches_capture_for(corpus: Corpus, family: &str, cases: &[(String, Node)]) {
    let mut browser = Browser::start_for(corpus).unwrap();
    let frames = browser
        .capture(&cases.iter().map(|(_, node)| node).collect::<Vec<_>>())
        .unwrap();
    let actual = render(corpus, cases, &frames);
    let path = data_path(&format!("controls-{family}.tsv"));
    if std::env::var_os("EXACT_CONTROLS_RECORD").is_some() {
        atomic_write(&path, &actual).unwrap();
    } else {
        assert_eq!(actual, std::fs::read_to_string(path).unwrap());
    }
}

pub(super) fn compare(
    family: &str,
    cases: &[(String, Node)],
    seed: impl Fn(&mut Frames),
) -> Vec<(String, Comparison)> {
    compare_with_digest(family, cases, |node| control_digest(family, node), seed)
}

pub(super) fn control_digest(family: &str, node: &Node) -> String {
    use super::paragraph_edges;
    match family {
        paragraph_edges::FAMILY | paragraph_edges::PLACES => paragraph_edges::digest(node),
        _ => document_digest(harness(), node),
    }
}

pub(super) fn compare_with_digest(
    family: &str,
    cases: &[(String, Node)],
    digest: impl Fn(&Node) -> String,
    seed: impl Fn(&mut Frames),
) -> Vec<(String, Comparison)> {
    let mut failures = Vec::new();
    let capture = std::fs::read_to_string(data_path(&format!("controls-{family}.tsv"))).unwrap();
    assert_eq!(capture.lines().count(), cases.len());
    for ((name, node), row) in cases.iter().zip(capture.lines()) {
        let mut fields = row.split('\t');
        assert_eq!(fields.next().unwrap(), name);
        assert_eq!(fields.next().unwrap(), digest(node));
        let expected = parse_frames(0, fields).unwrap();
        // A control the engine does not read as frames differs with no
        // field named.
        let mut actual = match read_for(harness(), node) {
            Ok(Reading::Frames(actual)) => actual,
            other => {
                println!("{name}: no frames: {other:?}");
                failures.push((
                    name.clone(),
                    Comparison {
                        difference: None,
                        unpublished: 1,
                    },
                ));
                continue;
            }
        };
        seed(&mut actual);
        let result = compare_all(&expected, &actual);
        if result.unpublished > 0 || result.difference.is_some() {
            failures.push((name.clone(), result));
        }
    }
    failures
}

/// Compares a generated list with the one kept in the tree, row by row, or
/// writes it with `EXACT_CONTROLS_REFRESH` set.
pub(super) fn matches_kept(file: &str, current: &str) {
    let path = data_path(file);
    if std::env::var_os("EXACT_CONTROLS_REFRESH").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        atomic_write(&path, current).unwrap();
        return;
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    if kept == current {
        return;
    }
    let rows = |text: &'_ str| -> std::collections::BTreeSet<String> {
        text.lines().map(str::to_owned).collect()
    };
    let (kept, current) = (rows(&kept), rows(current));
    let list = |rows: Vec<&String>| {
        let shown: Vec<_> = rows.iter().take(20).map(|r| r.as_str()).collect();
        format!("{} rows\n{}", rows.len(), shown.join("\n"))
    };
    panic!(
        "{file} is not the list the controls give; refresh it with \
         EXACT_CONTROLS_REFRESH=1 and read the change\nnot kept: {}\nkept and gone: {}",
        list(current.difference(&kept).collect()),
        list(kept.difference(&current).collect()),
    );
}

#[test]
fn inline_pieces_match_the_browser() {
    matches_browser("inline-pieces", &pieces());
}

pub(super) fn matches_browser(family: &str, cases: &[(String, Node)]) {
    let differences = compare(family, cases, |_| {});
    assert!(
        differences.is_empty(),
        "{} of {} controls differ\n{}",
        differences.len(),
        cases.len(),
        differences
            .iter()
            .map(|(name, result)| format!("{name}: {result:?}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn seeded_omitted_inline_pieces_are_refused() {
    let cases = pieces();
    let differences = compare("inline-pieces", &cases, |frames| {
        frames[1].as_mut().unwrap().pieces.as_mut().unwrap().clear()
    });
    assert_eq!(differences.len(), cases.len());
    assert!(differences.iter().all(|(_, result)| result.unpublished > 0));
}
