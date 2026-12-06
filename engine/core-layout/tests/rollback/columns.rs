//! Compare every prefix with a fresh job. The generator names places in the
//! live list, so deleting earlier operations also gives a replayable sequence.
use super::*;

#[path = "columns/lists.rs"]
mod lists;

#[derive(Clone, Copy)]
struct Draw(u64);
impl Draw {
    fn pick(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as usize % n
    }
}

#[derive(Clone, Copy, Debug)]
enum Edit {
    Insert(usize, usize),
    Remove(usize),
    Move(usize, usize),
    Height(usize, usize),
    Text(usize, usize),
    WidthAndInsert(usize, usize),
    Ineligible(usize, usize),
    MoveOut,
    EditMovedLeaf,
}
const WORDS: [&str; 4] = [
    "row",
    "new",
    "a much wider row with words",
    "two lines at the narrower offer",
];
fn block() -> BoxStyle {
    BoxStyle {
        display: Display::Block,
        ..Default::default()
    }
}
fn flex(column: bool) -> BoxStyle {
    BoxStyle {
        display: Display::Flex,
        flex_direction: if column {
            FlexDirection::Column
        } else {
            FlexDirection::Row
        },
        ..Default::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Root,
    Block,
    Scroller,
    RowStart,
    Nested,
    MoveToBlock,
    MoveToHidden,
}
use Kind::*;
const KINDS: [Kind; 7] = [
    Root,
    Block,
    Scroller,
    RowStart,
    Nested,
    MoveToBlock,
    MoveToHidden,
];

struct ColumnWorld {
    world: World,
    column: NodeKey,
    destination: Option<NodeKey>,
    moved: Option<(NodeKey, NodeKey)>,
}
impl ColumnWorld {
    fn new(seed: u64, kind: Kind) -> Self {
        let mut draw = Draw(seed);
        let mut job = job();
        job.begin_txn();
        let mut names = Vec::new();
        let moving = matches!(kind, MoveToBlock | MoveToHidden);
        let width = if moving {
            100
        } else {
            48 + 16 * draw.pick(6) as i32
        };
        let mut parent = None;
        let mut destination = None;
        if kind != Root {
            let mut style = match kind {
                Nested => flex(true),
                RowStart => BoxStyle {
                    align_items: AlignItems::Start,
                    ..flex(false)
                },
                _ => block(),
            };
            if kind == Scroller {
                style.size[1] = px(38.);
                style.overflow = [Overflow::Auto; 2];
            }
            let root = job.txn_insert(None, style);
            names.push(Some(root));
            parent = Some(root);
            if kind == Nested {
                let mut style = block();
                if seed & 1 == 0 {
                    style.size = [px(width as f32), px(96.)];
                    style.overflow = [Overflow::Hidden; 2];
                }
                let row = job.txn_insert(parent, style);
                names.push(Some(row));
                parent = Some(row);
            }
        }
        let mut style = flex(true);
        style.gap[1] = px(draw.pick(5) as f32);
        if !moving && draw.pick(2) == 0 {
            style.align_items = [
                AlignItems::Start,
                AlignItems::End,
                AlignItems::Center,
                AlignItems::Stretch,
                AlignItems::Baseline,
            ][draw.pick(5)];
            if draw.pick(3) == 0 {
                style.flex_wrap = FlexWrap::Wrap;
                style.size[1] = px(64.);
            }
            if draw.pick(4) == 0 {
                style.size[0] = LengthValue::Percent(0.75);
            }
        }
        let column = job.txn_insert(parent, style);
        names.push(Some(column));
        if moving {
            let side = job.txn_insert(
                parent,
                BoxStyle {
                    display: if kind == MoveToHidden {
                        Display::None
                    } else {
                        Display::Block
                    },
                    ..Default::default()
                },
            );
            names.push(Some(side));
            destination = Some(side);
        }
        let mut this = Self {
            column,
            destination,
            moved: None,
            world: World {
                job,
                names,
                width,
                scene: HashMap::new(),
                leaves_first_step: false,
            },
        };
        if moving {
            let short = BoxStyle {
                size: [LengthValue::Auto, px(10.)],
                ..block()
            };
            let first = this.add(column, short.clone());
            this.world.job.txn_set_leaf(first, Some(Rc::new(Mono("a"))));
            let row = this.add(
                column,
                BoxStyle {
                    size: [LengthValue::Auto, px(30.)],
                    overflow: [Overflow::Hidden; 2],
                    ..block()
                },
            );
            let wrapper = this.add(row, block());
            let leaf = this.add(wrapper, block());
            this.world.job.txn_set_leaf(leaf, Some(Rc::new(Mono("a"))));
            let last = this.add(column, short);
            this.world.job.txn_set_leaf(last, Some(Rc::new(Mono("d"))));
            this.moved = Some((row, leaf));
        } else {
            for i in 0..2 + draw.pick(5) {
                this.insert(i, draw.pick(12));
            }
        }
        this.world
            .layout()
            .unwrap_or_else(|e| panic!("{kind:?} {seed:#x}: {e:?}"));
        assert!(this.world.job.commit_txn(&mut Budget::new(u32::MAX)));
        this
    }
    fn add(&mut self, parent: NodeKey, style: BoxStyle) -> NodeKey {
        let key = self.world.job.txn_insert(Some(parent), style);
        self.world.names.push(Some(key));
        key
    }
    fn insert(&mut self, at: usize, variant: usize) {
        let mut style = block();
        if variant % 6 == 1 {
            style.size[1] = px(17.);
        }
        if variant == 5 {
            style.size[1] = LengthValue::Percent(0.4);
        }
        if variant == 9 {
            style.size[0] = LengthValue::Percent(0.55);
        }
        let row = self.add(self.column, style);
        let text = if variant % 4 == 3 {
            let inner = self.add(row, flex(true));
            self.add(inner, block())
        } else {
            row
        };
        self.world
            .job
            .txn_set_leaf(text, Some(Rc::new(Mono(WORDS[variant % 4]))));
        self.world.job.txn_reparent(row, self.column, at);
    }
    fn apply(&mut self, edit: Edit) {
        let w = &mut self.world;
        let rows = w.job.tree().children(self.column);
        let len = rows.len();
        if len == 0 && !matches!(edit, Edit::Insert(..) | Edit::WidthAndInsert(..)) {
            return;
        }
        let at = |place: usize, n: usize| [0, n / 2, n.saturating_sub(1)][place];
        match edit {
            Edit::MoveOut => {
                let (row, _) = self.moved.unwrap();
                w.job.txn_reparent(row, self.destination.unwrap(), 0);
            }
            Edit::EditMovedLeaf => {
                let (_, leaf) = self.moved.unwrap();
                w.job
                    .txn_set_leaf(leaf, Some(Rc::new(Mono("two lines of text"))));
            }
            Edit::Ineligible(p, variant) => {
                let row = rows[at(p, len)];
                let mut style = w.job.tree().style(row).clone();
                match variant {
                    0 => style.margin[0] = px(3.),
                    1 => style.order = 1,
                    _ => style.position = Position::Relative,
                }
                w.job.txn_set_style(row, style);
            }
            Edit::Insert(p, v) => self.insert(at(p, len + 1), v),
            Edit::WidthAndInsert(p, v) => {
                w.width = if w.width == 176 { 58 } else { 176 };
                self.insert(at(p, len + 1), v);
            }
            Edit::Remove(p) => {
                let mut stack = vec![rows[at(p, len)]];
                while let Some(node) = stack.pop() {
                    stack.extend(remove_one(&mut w.job, node));
                }
            }
            Edit::Move(p, to) => {
                let row = rows[at(p, len)];
                w.job.txn_reparent(row, self.column, at(to, len));
            }
            Edit::Height(p, h) => {
                let row = rows[at(p, len)];
                let mut style = w.job.tree().style(row).clone();
                style.size[1] = px(h as f32);
                w.job.txn_set_style(row, style);
            }
            Edit::Text(p, v) => {
                let mut node = rows[at(p, len)];
                while let Some(child) = w.job.tree().children(node).first() {
                    node = *child;
                }
                w.job.txn_set_leaf(node, Some(Rc::new(Mono(WORDS[v]))));
            }
        }
    }
}

/// Translate every scene key, including its fragment index, into the fresh arena.
fn compare_scene(w: &World, fresh: &World) -> Result<(), String> {
    let translate = |(key, index): SceneKey| {
        let name = w.names.iter().position(|&n| n == Some(key))?;
        Some((fresh.live(name)?, index))
    };
    for (&key, record) in &w.scene {
        let other = translate(key).ok_or_else(|| format!("retired box {key:?} in scene"))?;
        let mut expected = record.clone();
        if let Some(parent) = record.placement.parent {
            expected.placement.parent = Some(translate(parent).ok_or("retired parent")?);
        }
        if fresh.scene.get(&other) != Some(&expected) {
            return Err(format!(
                "box {key:?} receipt {expected:?} fresh {:?}",
                fresh.scene.get(&other)
            ));
        }
    }
    if w.scene.len() != fresh.scene.len() {
        return Err(format!(
            "kept {} boxes, fresh {}",
            w.scene.len(),
            fresh.scene.len()
        ));
    }
    Ok(())
}

#[derive(Default)]
struct Counts {
    boxes: usize,
    observations: usize,
    resumed: usize,
    scroll_changes: usize,
    resumed_moves: usize,
    restarts: [usize; 3],
}
fn replay(seed: u64, kind: Kind, edits: &[Edit]) -> Result<Counts, (usize, String)> {
    let mut case = ColumnWorld::new(seed, kind);
    let mut counts = Counts::default();
    for (i, &edit) in edits.iter().enumerate() {
        let before = case.world.job.accepted_child_layout(case.column);
        let scroll = |w: &World| {
            w.scene
                .get(&(w.names[0].unwrap(), 0))
                .and_then(|r| r.geometry.scroll.clone())
        };
        let previous_scroll = scroll(&case.world);
        case.world.job.begin_txn();
        case.apply(edit);
        let w = &mut case.world;
        let mut fresh = w.fresh().map_err(|e| (i, format!("fresh {e:?}")))?;
        let names = w.names.clone();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            w.layout_checking_updates(|(key, index)| {
                let name = names.iter().position(|&n| n == Some(key)).unwrap();
                assert!(
                    fresh
                        .live(name)
                        .is_some_and(|k| fresh.scene.contains_key(&(k, index))),
                    "updated box {name}.{index} absent from fresh layout"
                );
            })
        }))
        .map_err(|panic| (i, message(&panic)))?
        .map_err(|e| (i, format!("kept {e:?}")))?;
        compare_scene(w, &fresh).map_err(|why| (i, why))?;
        for name in 0..w.names.len() {
            let Some(a) = w.live(name) else { continue };
            counts.observations += w
                .job
                .compare_observations(a, &mut fresh.job, fresh.names[name].unwrap())
                .map_err(|why| (i, format!("box {name} {why}")))?;
            counts.boxes += 1;
        }
        let after = w.job.accepted_child_layout(case.column);
        if let (Some((old, serial, true)), Some((new, next, saved))) = (before, after) {
            if old != new && serial == next {
                if saved {
                    counts.resumed += 1;
                    counts.resumed_moves += usize::from(matches!(edit, Edit::MoveOut));
                    counts.scroll_changes += usize::from(previous_scroll != scroll(w));
                } else if let Edit::Ineligible(_, v) = edit {
                    counts.restarts[v] += 1;
                }
            }
        }
        assert!(w.job.commit_txn(&mut Budget::new(u32::MAX)));
    }
    Ok(counts)
}
fn run(count: usize) {
    let mut draw = Draw(0xb535_5a1d_78cb_a1df);
    let (mut turns, mut boxes, mut observations) = (0, 0, 0);
    let mut resumed = [0; KINDS.len()];
    let mut restarts = [0; 3];
    let mut changed_scroll = 0;
    let mut resumed_moves = [0; 2];
    for k in 0..count {
        let kind = KINDS[k % KINDS.len()];
        let n = 1 + draw.pick(12);
        let seed = draw.0;
        let mut edits: Vec<_> = (0..n)
            .map(|_| {
                let place = draw.pick(3);
                match draw.pick(7) {
                    0 => Edit::Insert(place, draw.pick(12)),
                    1 => Edit::Remove(place),
                    2 => Edit::Move(place, (place + 1 + draw.pick(2)) % 3),
                    3 => Edit::Height(place, 8 + draw.pick(40)),
                    4 => Edit::Text(place, draw.pick(4)),
                    5 => Edit::Ineligible(place, draw.pick(3)),
                    _ => Edit::WidthAndInsert(place, draw.pick(12)),
                }
            })
            .collect();
        if matches!(kind, MoveToHidden | MoveToBlock) {
            edits.truncate(n.saturating_sub(2));
            edits.splice(..0, [Edit::MoveOut, Edit::EditMovedLeaf]);
        }
        turns += edits.len();
        match replay(seed, kind, &edits) {
            Ok(c) => {
                boxes += c.boxes;
                observations += c.observations;
                resumed[k % KINDS.len()] += c.resumed;
                if kind == Scroller {
                    changed_scroll += c.scroll_changes;
                }
                if matches!(kind, MoveToBlock | MoveToHidden) {
                    resumed_moves[usize::from(kind == MoveToHidden)] += c.resumed_moves;
                }
                for (r, n) in restarts.iter_mut().zip(c.restarts) {
                    *r += n;
                }
            }
            Err((i, why)) => {
                let masks = 1..1u32 << (i + 1);
                for len in 1..=i + 1 {
                    for mask in masks.clone().filter(|m| m.count_ones() as usize == len) {
                        let short: Vec<_> = edits[..=i]
                            .iter()
                            .enumerate()
                            .filter(|(j, _)| mask & (1 << j) != 0)
                            .map(|(_, e)| *e)
                            .collect();
                        if let Err((_, failure)) = replay(seed, kind, &short) {
                            panic!(
                                "{kind:?} world {seed:#x} shortest failing subsequence {short:?}: {failure}"
                            );
                        }
                    }
                }
                panic!("unrepeatable failure: {why}");
            }
        }
    }
    for (kind, n) in KINDS.into_iter().zip(resumed) {
        println!("{kind:?}: {n} resumed comparisons");
        assert!(n > 0, "{kind:?} never resumed");
    }
    println!(
        "Changed scroll extent {changed_scroll}; restarts for margin, order, position {restarts:?}"
    );
    println!("Resumed on the move to a visible or hidden parent {resumed_moves:?}");
    assert!(changed_scroll > 0 && !restarts.contains(&0) && !resumed_moves.contains(&0));
    println!("COLUMNS {count} sequences, {turns} accepted prefixes, {boxes} boxes, {observations} recorded answers");
}

#[test]
fn drawn_column_edits_match_fresh() {
    run(20_000);
}

#[test]
#[ignore = "extended column edit sequences"]
fn extended_column_edits_match_fresh() {
    run(200_000);
}

#[test]
fn a_nested_row_keeps_its_answers_at_both_widths() {
    let edits = [Edit::WidthAndInsert(0, 1), Edit::Text(2, 2)];
    replay(0xbb5200dca8be99b3, Nested, &edits).unwrap();
}

#[test]
fn a_moved_root_cannot_hold_a_boundary_inside_its_old_layout() {
    let mut w = World::base();
    let root = w.live(ROOT).unwrap();
    let side = w.live(SIDE).unwrap();
    let row = w.live(3).unwrap();
    let leaf = w.live(4).unwrap();
    w.job.begin_txn();
    let hidden = w.job.txn_insert(
        Some(side),
        BoxStyle {
            display: Display::None,
            ..block()
        },
    );
    w.names.push(Some(hidden));
    let mut clipped = w.job.tree().style(row).clone();
    clipped.overflow = [Overflow::Hidden; 2];
    w.job.txn_set_style(row, clipped);
    w.layout().unwrap();
    assert!(w.job.commit_txn(&mut Budget::new(u32::MAX)));
    w.job.begin_txn();
    w.job.txn_reparent(root, hidden, 0);
    w.layout().unwrap();
    assert!(w.job.commit_txn(&mut Budget::new(u32::MAX)));
    w.job.begin_txn();
    w.job.txn_set_leaf(
        leaf,
        Some(Rc::new(Mono("a row whose text wraps to another line"))),
    );
    w.layout().unwrap();
    compare_scene(&w, &w.fresh().unwrap()).unwrap();
}
