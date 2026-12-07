#![forbid(unsafe_code)]
//! An edited inline layout equals a fresh layout of the result: the accepted
//! fragment tree field for field, and the scene its receipt produces key for
//! key. The edits are generated over inline content: the first, last and
//! only character of a text run, a decorated span and a nested span,
//! inserted and deleted; a decoration added and removed; a width that moves
//! the line count by one each way; an empty span added and removed.
mod common;
use common::*;
use exact_layout::*;

#[derive(Clone)]
struct Keys {
    root: NodeKey,
    paragraph: NodeKey,
    /// The text leaves in order: the paragraph's own run, a span, a nested
    /// span inside an undecorated span, a decorated span's text.
    leaves: Vec<NodeKey>,
    decorated: NodeKey,
    plain: NodeKey,
}

struct Doc {
    tree: SimpleTree,
    keys: Keys,
}

fn padded(pad: f32) -> BoxStyle {
    BoxStyle {
        display: Display::Inline,
        padding: [
            LengthValue::Px(0.),
            LengthValue::Px(pad),
            LengthValue::Px(2.),
            LengthValue::Px(pad),
        ],
        border: LayoutSides {
            top: LayoutUnit::ZERO,
            right: px(1),
            bottom: px(1),
            left: px(1),
        },
        ..Default::default()
    }
}

fn inline() -> BoxStyle {
    BoxStyle {
        display: Display::Inline,
        ..Default::default()
    }
}

/// `texts` are the leaves' contents, in `Doc::leaves` order.
fn document(texts: [&str; 4]) -> Doc {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let paragraph = t.insert(Some(root), block());
    t.set_text(paragraph, texts[0].into());
    let plain = t.insert(Some(paragraph), inline());
    t.set_text(plain, texts[1].into());
    let outer = t.insert(Some(paragraph), inline());
    t.set_text(outer, "in ".into());
    let nested = t.insert(Some(outer), padded(3.));
    t.set_text(nested, texts[2].into());
    let decorated = t.insert(Some(paragraph), padded(5.));
    t.set_text(decorated, texts[3].into());
    let tail = t.insert(Some(paragraph), inline());
    t.set_text(tail, " tail words".into());
    t.insert(Some(root), sized(10., 10.));
    Doc {
        tree: t,
        keys: Keys {
            root,
            paragraph,
            leaves: vec![paragraph, plain, nested, decorated],
            decorated,
            plain,
        },
    }
}

type Edit = std::rc::Rc<dyn Fn(&mut SimpleTree, &Keys)>;

fn edits() -> Vec<(String, [&'static str; 4], Edit, i32)> {
    let mut out: Vec<(String, [&'static str; 4], Edit, i32)> = vec![];
    let bases: [[&'static str; 4]; 2] = [["ab cd ", "ef gh", "X", "Y"], ["a ", "", "", "Z"]];
    // From a split span back to left-to-right text: the pieces join.
    let split: [&'static str; 4] = ["ab cd ", "ef gh", "\u{5d0}", "\u{5d2}ab"];
    out.push((
        format!("join a span split by bidi reordering in {split:?}"),
        split,
        std::rc::Rc::new(|t, d| {
            t.set_text(d.leaves[2], "X".into());
            t.set_text(d.decorated, "Y".into());
        }),
        0,
    ));
    for base in bases {
        for leaf in 0..4 {
            let text = base[leaf];
            let mut cases: Vec<(&str, String)> = vec![
                ("insert first", format!("Q{text}")),
                ("insert last", format!("{text}Q")),
            ];
            if text.len() == 1 {
                cases.push(("delete only", String::new()));
            } else if text.len() > 1 {
                cases.push(("delete first", text[1..].into()));
                cases.push(("delete last", text[..text.len() - 1].into()));
            }
            for (name, next) in cases {
                out.push((
                    format!("{name} of leaf {leaf} in {base:?}"),
                    base,
                    std::rc::Rc::new(move |t, d| t.set_text(d.leaves[leaf], next.clone())),
                    0,
                ));
            }
        }
        out.push((
            format!("add a decoration in {base:?}"),
            base,
            std::rc::Rc::new(|t, d| t.set_style(d.plain, padded(4.))),
            0,
        ));
        out.push((
            format!("remove a decoration in {base:?}"),
            base,
            std::rc::Rc::new(|t, d| t.set_style(d.decorated, inline())),
            0,
        ));
        out.push((
            format!("add an empty span in {base:?}"),
            base,
            std::rc::Rc::new(|t, d| {
                let n = t.insert(Some(d.paragraph), padded(2.));
                t.reparent(n, d.paragraph, 1);
            }),
            0,
        ));
        out.push((
            format!("remove a span in {base:?}"),
            base,
            std::rc::Rc::new(|t, d| t.remove(d.plain)),
            0,
        ));
        // A right-to-left run across the decorated span's start (the nested
        // span's text, then the decorated span's first character) splits the
        // span into two visual pieces on one line; the reverse edit joins them.
        out.push((
            format!("split a span by bidi reordering in {base:?}"),
            base,
            std::rc::Rc::new(|t, d| {
                t.set_text(d.leaves[2], "\u{5d0}".into());
                t.set_text(d.decorated, "\u{5d2}ab".into());
            }),
            0,
        ));
        for change in [-1, 1] {
            out.push((
                format!("width change {change} in {base:?}"),
                base,
                std::rc::Rc::new(|_, _| ()),
                change,
            ));
        }
    }
    out
}

/// The paragraph's line count at a width.
fn lines_at(texts: [&str; 4], width: i32) -> usize {
    let d = document(texts);
    let mut job = session(d.tree);
    let a = run(&mut job, d.keys.root, width, u32::MAX);
    let root = job.arena().get(a.root);
    let paragraph = job.arena().get(root.children.get(0).unwrap().fragment);
    line_summaries(job.arena(), &paragraph).len()
}

/// The width at which the line count moves by `change` from `WIDTH`.
fn width_for(texts: [&str; 4], change: i32) -> i32 {
    let base = lines_at(texts, WIDTH) as i32;
    let mut w = WIDTH;
    while (lines_at(texts, w) as i32) != base + change {
        w -= 8 * change;
        assert!((8..2000).contains(&w), "no width gives {change} lines");
    }
    w
}

const WIDTH: i32 = 160;

/// A scene's records by key, each line payload read from its arena.
fn normal(
    arena: &FragmentArena,
    scene: &SceneModel,
) -> Vec<(SceneKey, SceneRecord, Option<std::rc::Rc<Vec<LineRecord>>>)> {
    let mut records: Vec<_> = scene
        .records
        .iter()
        .map(|(&key, record)| {
            let mut record = record.clone();
            let lines = record.geometry.lines.take().map(|id| arena.lines(id));
            (key, record, lines)
        })
        .collect();
    records.sort_by_key(|r| r.0);
    records
}

#[test]
fn every_generated_inline_edit_equals_a_fresh_layout() {
    let mut failures = vec![];
    let mut count = 0;
    for (name, base, edit, change) in edits() {
        count += 1;
        let width = if change == 0 {
            WIDTH
        } else {
            width_for(base, change)
        };
        let keys = document(base).keys;
        let root = keys.root;
        let mut job = session(document(base).tree);
        let before = run(&mut job, root, WIDTH, 64);
        let mut scene = SceneModel::default();
        apply_receipt(&mut scene, &before.receipt).unwrap();
        {
            let (edit, keys) = (edit.clone(), keys.clone());
            assert_eq!(
                job.write(move |t| edit(t, &keys)),
                WriteDisposition::Applied
            );
        }
        let after = run(&mut job, root, width, 64);
        apply_receipt(&mut scene, &after.receipt).unwrap();
        let mut fresh_tree = document(base).tree;
        fresh_tree.begin_turn();
        edit(&mut fresh_tree, &keys);
        let mut fresh = session(fresh_tree);
        let cold = run(&mut fresh, root, width, u32::MAX);
        let fresh_scene = fresh_walk(fresh.arena(), cold.root);
        if canonicalize_fragment_tree(job.arena(), after.root)
            != canonicalize_fragment_tree(fresh.arena(), cold.root)
        {
            failures.push(format!("{name}: fragment tree"));
        }
        let walked = fresh_walk(job.arena(), after.root);
        if scene.records != walked.records {
            failures.push(format!("{name}: receipt scene differs from its own tree"));
        }
        let ours = normal(job.arena(), &scene);
        let theirs = normal(fresh.arena(), &fresh_scene);
        if ours != theirs {
            let first = ours
                .iter()
                .zip(&theirs)
                .find(|(a, b)| a != b)
                .map(|(a, _)| a.0);
            failures.push(format!(
                "{name}: receipt scene, {} against {} keys, first at {first:?}",
                ours.len(),
                theirs.len()
            ));
        }
        // The seed: the layout before the edit is refused as the result.
        if change != 0 || !name.contains("width") {
            assert_ne!(
                canonicalize_fragment_tree(job.arena(), before.root),
                canonicalize_fragment_tree(fresh.arena(), cold.root),
                "{name}: the unedited layout compares equal"
            );
        }
    }
    println!(
        "{count} edits, {} differ from a fresh layout",
        failures.len()
    );
    assert!(count >= 36, "only {count} edits generated");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The bidi edit splits the decorated span into two pieces on its line: a
/// right-to-left run crosses its start, so its first character and the rest
/// are not adjacent in visual order.
#[test]
fn the_bidi_edit_splits_one_span_into_two_pieces_on_a_line() {
    let pieces = |texts: [&str; 4]| {
        let d = document(texts);
        let decorated = d.keys.decorated;
        let mut job = session(d.tree);
        let a = run(&mut job, d.keys.root, WIDTH, u32::MAX);
        let root = job.arena().get(a.root);
        let paragraph = job.arena().get(root.children.get(0).unwrap().fragment);
        paragraph
            .children
            .iter()
            .filter(|c| job.arena().get(c.fragment).node == decorated)
            .map(|c| c.offset.y)
            .collect::<Vec<_>>()
    };
    assert_eq!(pieces(["ab cd ", "ef gh", "X", "Y"]).len(), 1);
    let split = pieces(["ab cd ", "ef gh", "\u{5d0}", "\u{5d2}ab"]);
    assert_eq!(split.len(), 2, "{split:?}");
    assert_eq!(split[0], split[1], "the two pieces share a line");
}
