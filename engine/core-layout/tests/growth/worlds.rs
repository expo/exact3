//! One tree for each size an input has, built at the size its reader asks for. A world
//! names the boxes the scripts act on, so that the same calls are made in every world
//! and each is aimed where that world's size is: the first child of a wide parent, the
//! bottom of a deep chain, the one paragraph.
use exact_layout::*;
use std::rc::Rc;

pub struct World {
    pub tree: SimpleTree,
    /// The roots a kept job lays out; a plain job lays out the first.
    pub roots: Vec<NodeKey>,
    pub solver: Solver,
    /// The boxes a turn restyles, marks, gives a text or gives a leaf, one edit each; a
    /// plain job writes the first and a turn removes the first.
    pub edits: Vec<NodeKey>,
    /// The box a turn moves, the parent it moves to and its place there.
    pub mover: (NodeKey, NodeKey, usize),
    /// The parent a turn inserts under, and the boxes it inserts.
    pub inserts: (NodeKey, usize),
    /// The writes a plain job queues behind a layout its host has cancelled twice.
    pub queued: usize,
    /// Boxes given a new leaf in a turn committed before the turns that are read: each
    /// leaves a boundary that held.
    pub prelude: Vec<NodeKey>,
    /// Whether a block frame has a host's font services, whose fallback answers with
    /// a run for each character.
    pub fallback: bool,
    /// Whether the leaf a turn gives a box is of another height than the one it
    /// replaces, and not of another width alone: the box above it changes size.
    pub tall: bool,
}

/// One size of an input: its name, the unit it is counted in, the smaller of the two
/// sizes read, and the tree at a size.
pub struct Axis {
    pub name: &'static str,
    pub unit: &'static str,
    pub n: usize,
    pub build: fn(usize) -> World,
}

/// Every size read. Ten are sizes the code shows and the property's text does not
/// name: the children of the box edited, a paragraph of white space alone, the
/// children of a grid, the runs of one shaping batch, the runs a host's font fallback
/// answers with, the boxes one turn inserts, a refusal under a deep chain, a chain
/// over rows that held, which a rollback puts back on every box of it, boxes whose
/// keys share no page, each of which a turn's tables hold a page for, and a
/// paragraph of directional marks, each an item of its own and a glyphless interval
/// of its line.
pub const AXES: &[Axis] = &[
    axis("children:first", "children", 2_000, |n| children(n, 0)),
    axis("children:middle", "children", 2_000, |n| children(n, 1)),
    axis("children:last", "children", 2_000, |n| children(n, 2)),
    axis("children:of-the-edited-box", "children", 2_000, parent),
    axis("depth", "levels", 500, |n| depth(n, false)),
    axis("chars:one-script", "characters", 50_000, |n| {
        paragraph("word ".repeat(n / 5), None)
    }),
    axis("chars:collapsed-whitespace", "characters", 50_000, |n| {
        paragraph(format!("a{}b", " ".repeat(n)), None)
    }),
    axis("chars:only-whitespace", "characters", 50_000, |n| {
        paragraph(" ".repeat(n), None)
    }),
    axis("chars:neutral-bidi", "characters", 50_000, |n| {
        paragraph(format!("\u{5d0}{}a", "- ".repeat(n / 2)), None)
    }),
    axis("chars:closing-brackets", "characters", 2_000, |n| {
        let text = format!("\u{5d0} {}{}", "(".repeat(n / 2), "]".repeat(n / 2));
        paragraph(text, None)
    }),
    axis("chars:bidi-override", "characters", 50_000, |n| {
        let style = TextStyle {
            unicode_bidi: UnicodeBidi::BidiOverride,
            ..Default::default()
        };
        paragraph("word ".repeat(n / 5), Some(style))
    }),
    axis("chars:long-word", "characters", 50_000, |n| {
        paragraph("x".repeat(n), None)
    }),
    axis("lines", "lines", 20_000, lines),
    axis("glyph-run", "glyphs", 50_000, |n| {
        let style = TextStyle {
            word_break: WordBreak::BreakAll,
            ..Default::default()
        };
        paragraph("x".repeat(n), Some(style))
    }),
    axis("fonts", "styled spans", 1_000, fonts),
    axis("queued-writes", "writes", 4_000, |n| World {
        queued: n,
        ..children(50, 1)
    }),
    axis("held-boundaries", "boundaries", 2_000, |n| {
        rows(n, Solver::Block)
    }),
    axis("refusal:end-of-a-wide-level", "children", 2_000, refused),
    axis("roots", "roots", 1_000, roots),
    axis("sibling-overlays", "overlays", 2_000, overlays),
    axis("column-containers", "containers", 500, containers),
    axis("column-pieces", "pieces", 500, pieces),
    axis("grid-tracks", "tracks", 1_000, tracks),
    axis("grid-children", "children", 2_000, grid),
    axis("flex-children", "children", 2_000, |n| flex(n, false)),
    axis("flex-lines", "lines", 2_000, |n| flex(n, true)),
    axis("floats", "floats", 500, floats),
    axis("calc-values", "values", 2_000, calcs),
    axis("shaping-runs", "runs", 10_000, |n| {
        paragraph("a\u{5d0}".repeat(n / 2), None)
    }),
    axis("fallback-runs", "runs", 10_000, |n| World {
        fallback: true,
        ..paragraph("word ".repeat(n / 5), None)
    }),
    axis("inserted-boxes", "boxes", 2_000, |n| {
        let world = children(10, 1);
        World {
            inserts: (world.roots[0], n),
            ..world
        }
    }),
    axis("refusal:under-a-deep-chain", "levels", 500, |n| {
        depth(n, true)
    }),
    axis("depth:over-held-rows", "levels", 250, |n| deep_rows(n, 64)),
    axis("sparse-keys", "boxes", 2_000, sparse),
    axis("chars:directional-marks", "characters", 20_000, marks),
];

const fn axis(name: &'static str, unit: &'static str, n: usize, build: fn(usize) -> World) -> Axis {
    Axis {
        name,
        unit,
        n,
        build,
    }
}

pub fn block() -> BoxStyle {
    BoxStyle {
        display: Display::Block,
        ..Default::default()
    }
}
pub fn sized(width: f32, height: f32) -> BoxStyle {
    BoxStyle {
        size: [LengthValue::Px(width), LengthValue::Px(height)],
        ..block()
    }
}
fn row() -> BoxStyle {
    BoxStyle {
        display: Display::Flex,
        ..sized(100., 20.)
    }
}
/// A measured leaf of a fixed size, `width` px wide.
pub fn leaf(width: i32) -> Rc<dyn MeasureLeaf> {
    leaf_of(width, 16)
}
/// A measured leaf of a fixed size.
pub fn leaf_of(width: i32, height: i32) -> Rc<dyn MeasureLeaf> {
    let px = |n: i32| LayoutUnit::from_raw(n * 64);
    Rc::new(LeafMetrics::fixed([px(width), px(height)]))
}
fn measured(t: &mut SimpleTree, parent: NodeKey) -> NodeKey {
    let node = t.insert(Some(parent), block());
    t.set_measured_leaf(node, t.epoch(node), Some(leaf(10)))
        .unwrap();
    node
}

impl World {
    /// A world of one root whose scripts act on `target`: it is the box edited and the
    /// box moved, to the front of `root`, and a turn inserts one box under `root`.
    fn of(tree: SimpleTree, root: NodeKey, solver: Solver, target: NodeKey) -> Self {
        World {
            tree,
            roots: vec![root],
            solver,
            edits: vec![target],
            mover: (target, root, 0),
            inserts: (root, 1),
            queued: 3,
            prelude: vec![],
            fallback: false,
            tall: false,
        }
    }
}

/// `n` boxes under one root. The box acted on is the first, the middle or the last, and
/// it moves to the other end.
fn children(n: usize, at: usize) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let kids: Vec<_> = (0..n)
        .map(|_| t.insert(Some(root), sized(3., 4.)))
        .collect();
    let (target, to) = [(kids[0], n - 1), (kids[n / 2], 0), (kids[n - 1], 0)][at];
    World {
        mover: (target, root, to),
        ..World::of(t, root, Solver::Block, target)
    }
}

/// `n` boxes under the box acted on, which is the root's only child.
fn parent(n: usize) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let middle = t.insert(Some(root), block());
    for _ in 0..n {
        t.insert(Some(middle), sized(3., 4.));
    }
    World::of(t, root, Solver::Block, middle)
}

/// A chain of `n` boxes, each the only child of the one above, over a row of a fixed
/// size that holds a measured leaf: the leaf is the box acted on, so the row is a
/// boundary that holds `n` levels down. A spare child of the root moves to the bottom.
/// `refused` gives the leaf a writing mode no solver lays out.
fn depth(n: usize, refused: bool) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let spare = t.insert(Some(root), sized(3., 4.));
    let mut bottom = root;
    for _ in 0..n {
        bottom = t.insert(Some(bottom), block());
    }
    let row = t.insert(Some(bottom), row());
    let leaf = measured(&mut t, row);
    if refused {
        let mut style = block();
        style.writing.mode = WritingMode::SidewaysRl;
        t.set_style(leaf, style);
    }
    World {
        mover: (spare, bottom, 0),
        inserts: (bottom, 1),
        ..World::of(t, root, Solver::Block, leaf)
    }
}

/// `n` boxes under one root, the last of a writing mode no solver lays out.
fn refused(n: usize) -> World {
    let world = children(n, 0);
    let mut t = world.tree;
    let last = *t.children(world.roots[0]).last().unwrap();
    let mut style = sized(3., 4.);
    style.writing.mode = WritingMode::SidewaysRl;
    t.set_style(last, style);
    World { tree: t, ..world }
}

/// One paragraph, the box acted on, beside a spare box that moves in front of it.
fn paragraph(text: String, style: Option<TextStyle>) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let node = t.insert(Some(root), block());
    t.set_text(node, text);
    if let Some(style) = style {
        t.set_text_style(node, style);
    }
    let spare = t.insert(Some(root), sized(3., 4.));
    World {
        mover: (spare, root, 0),
        ..World::of(t, root, Solver::Block, node)
    }
}

/// `n` words in a column narrower than one of them: a word a line.
fn lines(n: usize) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let column = BoxStyle {
        size: [LengthValue::Px(10.), LengthValue::Auto],
        ..block()
    };
    let column = t.insert(Some(root), column);
    t.set_text(column, "of ".repeat(n));
    World::of(t, root, Solver::Block, column)
}

/// `n` inline boxes of one word, every other one bold: a font run each.
fn fonts(n: usize) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let mut middle = root;
    for i in 0..n {
        let inline = BoxStyle {
            display: Display::Inline,
            ..block()
        };
        let child = t.insert(Some(root), inline);
        t.set_text(child, "word ".into());
        if i % 2 == 1 {
            let mut style = TextStyle::default();
            style.font.weight = 700;
            t.set_text_style(child, style);
        }
        if i == n / 2 {
            middle = child;
        }
    }
    World::of(t, root, Solver::Block, middle)
}

/// `n` rows of a fixed size, each over one measured leaf, under a root `solver` lays
/// out. Every leaf is edited in one turn, so every row is a boundary that holds.
fn rows(n: usize, solver: Solver) -> World {
    let mut t = SimpleTree::default();
    let root = match solver {
        Solver::Flex => BoxStyle {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            ..Default::default()
        },
        _ => block(),
    };
    let root = t.insert(None, root);
    let mut leaves = Vec::with_capacity(n);
    for _ in 0..n {
        let row = t.insert(Some(root), row());
        leaves.push(measured(&mut t, row));
    }
    let middle = t.children(root)[n / 2];
    World {
        edits: leaves,
        ..World::of(t, root, solver, middle)
    }
}

/// The rows under a root that keeps its finished layout: a turn committed first leaves
/// each row a boundary that held, an overlay each on the root's bookmark, and the turn
/// read then changes one row's size, so the root is laid out again from that bookmark.
fn overlays(n: usize) -> World {
    let world = rows(n, Solver::Flex);
    let middle = world.mover.0;
    World {
        prelude: world.edits,
        edits: vec![middle],
        ..world
    }
}

/// `n` roots of a fixed size, each over one box; the box under the middle root is the
/// one acted on.
fn roots(n: usize) -> World {
    let mut t = SimpleTree::default();
    let mut all = Vec::with_capacity(n);
    let mut target = None;
    for i in 0..n {
        let root = t.insert(None, sized(30., 20.));
        let child = t.insert(Some(root), sized(3., 4.));
        all.push(root);
        if i == n / 2 {
            target = Some((root, child));
        }
    }
    let (root, child) = target.unwrap();
    World {
        roots: all,
        mover: (child, root, 0),
        inserts: (root, 1),
        ..World::of(t, root, Solver::Block, child)
    }
}

fn columns(count: u16) -> BoxStyle {
    let mut style = block();
    style.column_style_mut().count = std::num::NonZeroU16::new(count);
    style.column_style_mut().gap = LengthValue::Px(0.);
    style
}

/// `n` column containers of two columns over four boxes each.
fn containers(n: usize) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let mut target = root;
    for i in 0..n {
        let container = t.insert(Some(root), columns(2));
        for _ in 0..4 {
            target = match t.insert(Some(container), sized(3., 9.)) {
                child if i == n / 2 => child,
                _ => target,
            };
        }
    }
    World::of(t, root, Solver::Block, target)
}

/// One container of four columns over `n` boxes, a piece each.
fn pieces(n: usize) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let container = t.insert(Some(root), columns(4));
    let kids: Vec<_> = (0..n)
        .map(|_| t.insert(Some(container), sized(3., 9.)))
        .collect();
    World {
        mover: (kids[0], container, n - 1),
        inserts: (container, 1),
        ..World::of(t, root, Solver::Block, kids[n / 2])
    }
}

/// A grid of `n` column tracks over twenty boxes. The grid is the box acted on: an
/// edit installs a style that names every track.
fn tracks(n: usize) -> World {
    let mut t = SimpleTree::default();
    let root = BoxStyle {
        display: Display::Grid,
        grid: GridStyle {
            columns: vec![GridTrackSize::Fr(1.); n],
            rows: vec![],
        },
        ..Default::default()
    };
    let root = t.insert(None, root);
    for _ in 0..20 {
        t.insert(Some(root), sized(3., 4.));
    }
    World {
        mover: (t.children(root)[0], root, 19),
        ..World::of(t, root, Solver::Grid, root)
    }
}

/// A grid of twenty columns over `n` boxes.
fn grid(n: usize) -> World {
    let mut t = SimpleTree::default();
    let root = BoxStyle {
        display: Display::Grid,
        grid: GridStyle {
            columns: vec![GridTrackSize::Fr(1.); 20],
            rows: vec![],
        },
        ..Default::default()
    };
    let root = t.insert(None, root);
    let kids: Vec<_> = (0..n)
        .map(|_| t.insert(Some(root), sized(3., 4.)))
        .collect();
    World {
        mover: (kids[0], root, n - 1),
        ..World::of(t, root, Solver::Grid, kids[n / 2])
    }
}

/// A flex row of `n` boxes: on one line, or each as wide as the row and so a line each.
fn flex(n: usize, wrap: bool) -> World {
    let mut t = SimpleTree::default();
    let root = BoxStyle {
        display: Display::Flex,
        flex_wrap: [FlexWrap::Nowrap, FlexWrap::Wrap][usize::from(wrap)],
        ..Default::default()
    };
    let root = t.insert(None, root);
    let width = if wrap { 390. } else { 3. };
    let kids: Vec<_> = (0..n)
        .map(|_| t.insert(Some(root), sized(width, 4.)))
        .collect();
    World {
        mover: (kids[0], root, n - 1),
        ..World::of(t, root, Solver::Flex, kids[n / 2])
    }
}

/// `n` floats under one root, before a box in flow.
fn floats(n: usize) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let float = BoxStyle {
        float: FloatSide::Left,
        ..sized(3., 4.)
    };
    let kids: Vec<_> = (0..n)
        .map(|_| t.insert(Some(root), float.clone()))
        .collect();
    t.insert(Some(root), sized(30., 4.));
    World {
        mover: (kids[0], root, n - 1),
        ..World::of(t, root, Solver::Block, kids[n / 2])
    }
}

/// A table of `n` calculations, the last of them the width of the box acted on.
fn calcs(n: usize) -> World {
    let mut world = children(50, 1);
    let mut last = None;
    for i in 0..n {
        last = Some(world.tree.calc.insert(CalcExpression {
            px: i as f64,
            fraction: 0.5,
            ..Default::default()
        }));
    }
    let mut style = sized(3., 4.);
    style.size[0] = LengthValue::Calc(last.unwrap());
    world.tree.set_style(world.edits[0], style);
    world
}

/// One paragraph of `n` open brackets.
pub fn open_brackets(n: usize) -> World {
    paragraph("(".repeat(n), None)
}

/// One paragraph whose one line holds `n` glyphless intervals: a letter, and `n`
/// directional marks, each of which has its place in the line and no glyph.
pub fn marks(n: usize) -> World {
    paragraph(format!("a{}", "\u{200e}".repeat(n)), None)
}

pub fn fallback_runs(n: usize) -> World {
    World {
        fallback: true,
        ..paragraph("a".repeat(n), None)
    }
}

pub fn distinct_lines(n: usize) -> World {
    let text = (1..=n)
        .map(|len| format!("{}\n", "x".repeat(len)))
        .collect();
    paragraph(text, None)
}

/// One line of `n` atomic inline boxes of no width.
pub fn atomics(n: usize) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let line = t.insert(Some(root), block());
    let atomic = BoxStyle {
        display: Display::InlineBlock,
        ..sized(0., 4.)
    };
    let kids: Vec<_> = (0..n)
        .map(|_| t.insert(Some(line), atomic.clone()))
        .collect();
    World::of(t, root, Solver::Block, kids[n / 2])
}

/// A word of `n` characters, one line, in a box that centres its content in a height
/// of its own: the line is moved once it is written.
pub fn shifted(n: usize) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let centred = BoxStyle {
        align_content: AlignContent::Center,
        size: [LengthValue::Auto, LengthValue::Px(400.)],
        ..block()
    };
    let node = t.insert(Some(root), centred);
    t.set_text(node, "x".repeat(n));
    World::of(t, root, Solver::Block, node)
}

/// `rows` rows of a fixed size, each over a measured leaf, under a chain of `n` boxes:
/// a turn committed first leaves each row a boundary that held, counted on every box
/// above it. The turn read gives the box above the rows another padding, which lays
/// the chain out again and takes every row's record back.
pub fn deep_rows(n: usize, rows: usize) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let mut bottom = root;
    for _ in 0..n {
        bottom = t.insert(Some(bottom), block());
    }
    let mut leaves = Vec::with_capacity(rows);
    for _ in 0..rows {
        let row = t.insert(Some(bottom), row());
        leaves.push(measured(&mut t, row));
    }
    World {
        prelude: leaves,
        ..World::of(t, root, Solver::Block, bottom)
    }
}

/// `n` boxes, each the one child of a box of its own under the root and each over a
/// measured leaf that one turn gives another height: each box changes size under a
/// parent that no other change reaches first, so a revalidation keeps the answer of
/// every one of them until it ends. No two of the boxes' keys share a page of a table
/// of boxes: the slot a box takes was taken and given back up to 127 times before it,
/// so boxes whose slots are neighbours differ in generation.
pub fn sparse(n: usize) -> World {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let mut boxes = Vec::with_capacity(n);
    for i in 0..n {
        let above = t.insert(Some(root), block());
        for _ in 0..i % 128 {
            let spare = t.insert(None, block());
            t.remove(spare);
        }
        let parent = t.insert(Some(above), block());
        boxes.push(measured(&mut t, parent));
    }
    let middle = boxes[n / 2];
    World {
        edits: boxes,
        tall: true,
        ..World::of(t, root, Solver::Block, middle)
    }
}
