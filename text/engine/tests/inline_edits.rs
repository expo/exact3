//! An edit through the paragraph's styled source equals a fresh paragraph of
//! the result. The edits are generated over inline content: the first, last
//! and only character of a text run, of a decorated span and of a nested
//! span, each inserted and deleted.
use exact_layout::*;
use exact_text::{
    edit::{EditReceipt, ParagraphState},
    items::{ItemKind, Items},
    lines::Settings,
};

#[derive(Clone, Debug)]
enum Seg {
    Text(String),
    Span { pad: i32, kids: Vec<Seg> },
}

fn text(s: &str) -> Seg {
    Seg::Text(s.into())
}

fn span(pad: i32, kids: Vec<Seg>) -> Seg {
    Seg::Span { pad, kids }
}

/// The items the block collector makes for the same content.
fn build(segs: &[Seg], items: &mut Items, source: &mut String, next: &mut u32, decorated: bool) {
    for seg in segs {
        match seg {
            Seg::Text(s) => {
                items.push_text(s, source.len(), 0);
                source.push_str(s);
            }
            Seg::Span { pad, kids } => {
                *next += 1;
                let node = NodeKey {
                    index: *next,
                    generation: 0,
                };
                let pad = LayoutUnit::from_raw(pad * 64);
                let at = source.len();
                items.push(
                    ItemKind::InlineBoxStart {
                        node,
                        direction: Direction::Ltr,
                        continuation: false,
                        padding_start: pad,
                        border_start: LayoutUnit::ZERO,
                        margin_start: LayoutUnit::ZERO,
                        vertical_align: VerticalAlign::Baseline,
                        paint_only: pad == LayoutUnit::ZERO,
                    },
                    at..at,
                    0,
                );
                let decorated = decorated || pad != LayoutUnit::ZERO;
                build(kids, items, source, next, decorated);
                let at = source.len();
                items.push(
                    ItemKind::InlineBoxEnd {
                        node,
                        padding_end: pad,
                        border_end: LayoutUnit::ZERO,
                        margin_end: LayoutUnit::ZERO,
                    },
                    at..at,
                    0,
                );
            }
        }
    }
}

fn paragraph(segs: &[Seg], epoch: u64, shaper: &mut dyn Shaper) -> ParagraphState {
    let mut items = Items::default();
    let mut source = String::new();
    build(segs, &mut items, &mut source, &mut 0, false);
    ParagraphState::with_items(
        source,
        &items,
        vec![TextStyle::default()],
        Settings {
            width: LayoutUnit::from_raw(9 * 64 * 8),
            ..Default::default()
        },
        Epoch(epoch),
        shaper,
        None,
    )
    .unwrap()
}

/// Each text leaf: its path in the tree and its source offset.
fn leaves(segs: &[Seg], path: &mut Vec<usize>, at: &mut usize, out: &mut Vec<(Vec<usize>, usize)>) {
    for (i, seg) in segs.iter().enumerate() {
        path.push(i);
        match seg {
            Seg::Text(s) => {
                out.push((path.clone(), *at));
                *at += s.len();
            }
            Seg::Span { kids, .. } => leaves(kids, path, at, out),
        }
        path.pop();
    }
}

fn leaf<'a>(segs: &'a mut [Seg], path: &[usize]) -> &'a mut String {
    match &mut segs[path[0]] {
        Seg::Text(s) => s,
        Seg::Span { kids, .. } => leaf(kids, &path[1..]),
    }
}

/// The generated edits over one document: for each text leaf, insert before
/// its first and after its last character, and delete its first, last or
/// only character. An insertion at a box edge is one receipt for the leaves
/// on both sides; it lands in the deepest of them, the earlier of equals
/// (the rule `StyledSource` states), so that leaf's case is kept.
fn edits(segs: &[Seg]) -> Vec<(String, Vec<Seg>, EditReceipt, usize)> {
    let mut found = vec![];
    leaves(segs, &mut vec![], &mut 0, &mut found);
    let mut out = vec![];
    for (path, at) in found {
        let mut base = segs.to_vec();
        let len = leaf(&mut base, &path).len();
        let mut cases = vec![("insert first", 0, 0, "Q"), ("insert last", len, len, "Q")];
        if len > 0 {
            cases.push(if len == 1 {
                ("delete only", 0, 1, "")
            } else {
                ("delete first", 0, 1, "")
            });
            if len > 1 {
                cases.push(("delete last", len - 1, len, ""));
            }
        }
        for (name, a, b, insert) in cases {
            let mut result = segs.to_vec();
            leaf(&mut result, &path).replace_range(a..b, insert);
            let depth = path.len();
            if let Some(k) =
                out.iter()
                    .position(|(_, _, r, _): &(String, Vec<Seg>, EditReceipt, usize)| {
                        r.range == (at + a..at + b) && r.new_text == insert
                    })
            {
                if out[k].3 >= depth {
                    continue;
                }
                out.remove(k);
            }
            out.push((
                format!("{name} of leaf {path:?}"),
                result,
                EditReceipt {
                    range: at + a..at + b,
                    new_text: insert.into(),
                    epoch: Epoch(1),
                },
                depth,
            ));
        }
    }
    out
}

fn documents() -> Vec<Vec<Seg>> {
    vec![
        vec![text("ab cd "), span(8, vec![text("X")]), text(" ef")],
        vec![
            text("ab "),
            span(0, vec![text("cd "), span(8, vec![text("Y")]), text(" e")]),
            text(" fg"),
        ],
        vec![text("a "), span(8, vec![text("")]), text(" b")],
        vec![
            span(8, vec![span(0, vec![text("Z")])]),
            text(" tail words here"),
        ],
    ]
}

#[test]
fn every_generated_inline_edit_equals_a_fresh_paragraph() {
    let mut shaper = DeterministicShaper { em: 8. };
    let mut failures = vec![];
    let mut count = 0;
    for (d, document) in documents().into_iter().enumerate() {
        for (name, result, edit, _) in edits(&document) {
            count += 1;
            let mut edited = paragraph(&document, 0, &mut shaper);
            edited.apply(edit, &mut shaper, None).unwrap();
            let fresh = paragraph(&result, 1, &mut shaper);
            if edited.text() != fresh.text() || edited.lines() != fresh.lines() {
                failures.push(format!("document {d}: {name}"));
            }
            // The seed: the paragraph before the edit is refused as the result.
            let stale = paragraph(&document, 1, &mut shaper);
            assert!(
                stale.text() != edited.text() || stale.lines() != edited.lines(),
                "document {d}: {name} compares equal to the unedited paragraph"
            );
        }
    }
    println!(
        "{count} edits, {} differ from a fresh paragraph",
        failures.len()
    );
    assert!(count >= 36, "only {count} edits generated");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A box closed after a collapsible space at a soft wrap opportunity may
/// overflow: its closing edges take no part in that line's fit (the pinned
/// browser keeps `XXX XXX` on a 149 px line with 9 px of opening edges and
/// 3 px of closing ones before `YY`). At the paragraph's end they do.
#[test]
fn closing_edges_after_a_trailing_space_do_not_reject_a_soft_wrap() {
    use exact_text::lines::Prepared;
    let lines = |following: &str, width: i32| {
        let mut items = Items::default();
        let node = NodeKey {
            index: 1,
            generation: 0,
        };
        let px = |n: i32| LayoutUnit::from_raw(n * 64);
        items.push(
            ItemKind::InlineBoxStart {
                node,
                direction: Direction::Ltr,
                continuation: false,
                padding_start: px(4),
                border_start: LayoutUnit::ZERO,
                margin_start: px(5),
                vertical_align: VerticalAlign::Baseline,
                paint_only: false,
            },
            0..0,
            0,
        );
        items.push_text("XXX XXX ", 0, 0);
        items.push(
            ItemKind::InlineBoxEnd {
                node,
                padding_end: LayoutUnit::ZERO,
                border_end: px(1),
                margin_end: px(2),
            },
            8..8,
            0,
        );
        items.push_text(following, 8, 0);
        let mut shaper = DeterministicShaper { em: 20. };
        let p = Prepared::new(
            &items,
            &[TextStyle::default()],
            Settings {
                width: px(width),
                ..Default::default()
            },
            &mut shaper,
        )
        .unwrap();
        // Where the first line ends in the source.
        p.layout(&mut shaper, None)[0].source.end
    };
    assert_eq!(lines("YY", 149), 8);
    assert_eq!(lines("YY", 148), 4);
    assert_eq!(lines("", 151), 4);
    assert_eq!(lines("", 152), 8);
}

/// An undecorated empty inline box does not split a shaping run: `f`, the
/// box and `i` are one request, so a ligature can form across it; a
/// decorated one still splits.
#[test]
fn an_undecorated_empty_box_does_not_split_a_shaping_run() {
    use exact_text::lines::Prepared;
    struct Counting(usize);
    impl Shaper for Counting {
        fn shape(&mut self, r: &ShapeRequest<'_>) -> ShapedRun {
            self.0 += 1;
            DeterministicShaper { em: 10. }.shape(r)
        }
        fn metrics(&mut self, f: FontId) -> FontMetrics {
            DeterministicShaper { em: 10. }.metrics(f)
        }
        fn fallback(
            &mut self,
            s: &str,
            f: &FontStyle,
            l: Lang,
        ) -> Vec<(std::ops::Range<usize>, FontId)> {
            DeterministicShaper { em: 10. }.fallback(s, f, l)
        }
        fn word_boundaries(&mut self, _: &str, _: Lang) -> Option<Segmentation> {
            None
        }
        fn capabilities(&self) -> ShaperCapabilities {
            DeterministicShaper::default().capabilities()
        }
    }
    let requests = |pad: i32| {
        let mut items = Items::default();
        let node = NodeKey {
            index: 1,
            generation: 0,
        };
        let pad = LayoutUnit::from_raw(pad * 64);
        items.push_text("f", 0, 0);
        items.push(
            ItemKind::InlineBoxStart {
                node,
                direction: Direction::Ltr,
                continuation: false,
                padding_start: pad,
                border_start: LayoutUnit::ZERO,
                margin_start: LayoutUnit::ZERO,
                vertical_align: VerticalAlign::Baseline,
                paint_only: pad == LayoutUnit::ZERO,
            },
            1..1,
            0,
        );
        items.push(
            ItemKind::InlineBoxEnd {
                node,
                padding_end: pad,
                border_end: LayoutUnit::ZERO,
                margin_end: LayoutUnit::ZERO,
            },
            1..1,
            0,
        );
        items.push_text("i", 1, 0);
        let mut shaper = Counting(0);
        let p = Prepared::new(
            &items,
            &[TextStyle::default()],
            Settings::default(),
            &mut shaper,
        )
        .unwrap();
        let lines = p.layout(&mut shaper, None);
        assert_eq!(lines.len(), 1);
        (shaper.0, lines[0].glyphs.len())
    };
    assert_eq!(requests(0), (1, 2));
    assert!(requests(3).0 > 1);
}
