//! The rollback law of the kept job (LLP 1190 C5), generated.
//!
//! A turn is one edit of a box (each edit kind the kept job has) with an insertion, a
//! removal and a reparent of the boxes it touches, in each of the 24 orders. Each turn
//! is rolled back after every prefix of its edits, laid out or not, and after the whole
//! of it laid out after every edit; then the same again. After every rollback the kept
//! job is, written out whole, what it was before the turn: its tree, what each box's
//! parent asked it and was answered, its accepted roots and its held boundaries. Then
//! the turn runs once more and is kept, and its layout is that of a fresh job built in
//! the final state, every box's record compared whole.
//!
//! The seed is a rollback that leaves the turn's first step applied, which the
//! comparison refuses. The faults the law was widened to find are refused by it when
//! written back: a reparent's undo that leaves an old root under the box whose
//! insertion is undone next, and a restored leaf counted after its membership is put
//! back; and it found two more, both of a box that stops being a layout root (removed,
//! or given a parent), whose last layout no receipt retired.
#![forbid(unsafe_code)]
mod generated;
#[path = "generated/revalidate.rs"]
mod validation;
use exact_layout::*;
use exact_layout_block::block_factory_without_inline;
use exact_layout_flex::register_flex;
use std::{collections::HashMap, fmt::Write, rc::Rc};
use validation::revalidate;

struct Mono(&'static str);

struct FreshLeaf(Rc<dyn MeasureLeaf>);
impl MeasureLeaf for FreshLeaf {
    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        self.0.measure(known)
    }
}
impl MeasureLeaf for Mono {
    fn natural_block_is_final(&self) -> bool {
        true
    }

    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        let unit = |n: i32| LayoutUnit::from_raw(n * 64);
        let chars = self.0.chars().count() as i32;
        let longest = self.0.split(' ').map(|w| w.chars().count() as i32).max();
        let width = known[0].unwrap_or(unit(chars * 8));
        let per_line = (width.raw() / unit(8).raw()).max(1);
        let lines = (chars.max(1) + per_line - 1) / per_line;
        let height = known[1].unwrap_or(unit(lines * 16));
        let mut m = LeafMetrics::fixed([width, height]);
        m.baseline = Some(unit(12).min(height));
        m.contributions[0] = MinMaxSizes {
            min_content: unit(longest.unwrap_or(0) * 8),
            max_content: unit(chars * 8),
        };
        Ok(m)
    }
}

/// Removes one box a call at a time, as the driver does; its children, which stay.
fn remove_one(job: &mut LayoutSession, key: NodeKey) -> Vec<NodeKey> {
    let children = job.tree().children(key).to_vec();
    job.txn_remove_begin(key);
    while !job.txn_remove_step() {}
    children
}
fn job() -> LayoutSession {
    let mut registry = SolverRegistry::new(block_factory_without_inline);
    register_flex(&mut registry);
    registry.register_measured_leaves();
    LayoutReleases::default().into_job(1, 1, SimpleTree::default(), registry)
}

fn space(width: i32) -> ConstraintSpace {
    let (w, h) = (
        LayoutUnit::from_raw(width * 64),
        LayoutUnit::from_raw(400 * 64),
    );
    ConstraintSpace {
        available: [Available::Definite(w), Available::Definite(h)],
        percent_basis: [Some(w), Some(h)],
        ..Default::default()
    }
}

/// The boxes of the base tree by name; `NEW` is the box a turn inserts.
const ROOT: usize = 0;
const SIDE: usize = 6;
const NEW: usize = 8;
/// The boxes a turn's edit is aimed at: a root with children, a container, a leaf in
/// it, a container of fixed height, a leaf of the root, and a second root.
const TARGETS: [usize; 6] = [ROOT, 1, 2, 3, 5, SIDE];

struct World {
    job: LayoutSession,
    names: Vec<Option<NodeKey>>,
    width: i32,
    scene: HashMap<SceneKey, SceneRecord>,
    /// The seed: a rollback leaves the turn's first step applied.
    leaves_first_step: bool,
}

fn px(n: f32) -> LengthValue {
    LengthValue::Px(n)
}

impl World {
    /// Two roots: a flex column holding a container with a leaf, a container of fixed
    /// height with a leaf, and a leaf; and a block holding a leaf.
    fn base() -> Self {
        let mut job = job();
        job.begin_txn();
        let block = BoxStyle {
            display: Display::Block,
            ..Default::default()
        };
        let text = BoxStyle {
            leaf_sizing: LeafSizing::BlockText,
            ..block.clone()
        };
        let column = BoxStyle {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            ..Default::default()
        };
        let fixed = BoxStyle {
            size: [LengthValue::Auto, px(40.)],
            ..block.clone()
        };
        let root = job.txn_insert(None, column);
        let a = job.txn_insert(Some(root), block.clone());
        let a_text = job.txn_insert(Some(a), text.clone());
        let b = job.txn_insert(Some(root), fixed);
        let b_text = job.txn_insert(Some(b), text.clone());
        let c_text = job.txn_insert(Some(root), text.clone());
        let side = job.txn_insert(None, block);
        let side_text = job.txn_insert(Some(side), text);
        for (key, words) in [
            (a_text, "aaaa bbbb cccc dddd eeee"),
            (b_text, "bb"),
            (c_text, "cccc cccc"),
            (side_text, "s"),
        ] {
            job.txn_set_leaf(key, Some(Rc::new(Mono(words))));
        }
        let names = [root, a, a_text, b, b_text, c_text, side, side_text];
        let mut world = Self {
            job,
            names: names.into_iter().map(Some).chain([None]).collect(),
            width: 200,
            scene: HashMap::new(),
            leaves_first_step: false,
        };
        world.layout().expect("the base tree lays out");
        assert!(world.job.commit_txn(&mut Budget::new(u32::MAX)));
        world
    }

    fn live(&self, name: usize) -> Option<NodeKey> {
        self.names[name].filter(|&key| self.job.tree().contains(key))
    }
    fn holds_children(&self, key: NodeKey) -> bool {
        !self.job.tree().has_measured_leaf(key)
    }
    fn under(&self, key: NodeKey, above: NodeKey) -> bool {
        let mut at = Some(key);
        while let Some(k) = at {
            if k == above {
                return true;
            }
            at = self.job.tree().parent(k);
        }
        false
    }

    /// Lay out every parentless box and apply the receipts as a scene does: every
    /// removal first, and a held boundary's own place left as its parent put it.
    fn layout(&mut self) -> Result<(), LayoutRefusal> {
        self.layout_checking_updates(|_| {})
    }

    fn layout_checking_updates(
        &mut self,
        mut check: impl FnMut(SceneKey),
    ) -> Result<(), LayoutRefusal> {
        let tree = self.job.tree();
        let roots: Vec<_> = (0..self.names.len())
            .filter_map(|name| self.live(name))
            .filter(|&key| tree.parent(key).is_none())
            .map(|key| {
                let solver = match tree.style(key).display {
                    Display::Flex => Solver::Flex,
                    _ => Solver::Block,
                };
                (key, space(self.width), solver)
            })
            .collect();
        let result = revalidate(&mut self.job, &roots, 4096)?;
        for key in &result.retired {
            self.scene.remove(key);
        }
        for (_, _, receipt) in &result.receipts {
            for op in &receipt.ops {
                if let ReceiptOp::Remove { key } = op {
                    self.scene.remove(key);
                }
            }
        }
        for (root, whole, receipt) in &result.receipts {
            for op in &receipt.ops {
                match op {
                    ReceiptOp::Insert { key, record } => {
                        let kept = self.scene.get(key).filter(|_| !whole && key.0 == *root);
                        let placement = kept.map_or(record.placement, |old| old.placement);
                        let record = SceneRecord {
                            placement,
                            ..record.clone()
                        };
                        self.scene.insert(*key, record);
                    }
                    ReceiptOp::Update { key, geometry } => {
                        check(*key);
                        self.scene.get_mut(key).expect("updated box").geometry = geometry.clone();
                    }
                    ReceiptOp::Replace {
                        key,
                        parent,
                        offset,
                    } if *whole || key.0 != *root => {
                        let placement = &mut self.scene.get_mut(key).expect("moved box").placement;
                        placement.parent = *parent;
                        placement.offset = *offset;
                    }
                    ReceiptOp::Reorder { key, ordinal } if *whole || key.0 != *root => {
                        self.scene
                            .get_mut(key)
                            .expect("reordered")
                            .placement
                            .ordinal = *ordinal;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Every live box's record, by name, its parent by name.
    fn frames(&self) -> String {
        let name_of = |key: NodeKey| self.names.iter().position(|&k| k == Some(key));
        let mut out = String::new();
        for name in 0..self.names.len() {
            let Some(key) = self.live(name) else { continue };
            let Some(record) = self.scene.get(&(key, 0)) else {
                let _ = writeln!(out, "{name}: no frame");
                continue;
            };
            let parent = record.placement.parent.and_then(|(k, _)| name_of(k));
            let _ = writeln!(
                out,
                "{name}: in {parent:?} at {:?} ordinal {} {:?}",
                record.placement.offset, record.placement.ordinal, record.geometry
            );
        }
        out
    }

    /// A job built at once in this one's final state, laid out for the first time.
    fn fresh(&self) -> Result<World, LayoutRefusal> {
        Self::fresh_tree(self.job.tree(), &self.names, self.width)
    }

    fn fresh_tree(
        tree: &SimpleTree,
        names: &[Option<NodeKey>],
        width: i32,
    ) -> Result<World, LayoutRefusal> {
        let mut fresh = World {
            job: job(),
            names: vec![None; names.len()],
            width,
            scene: HashMap::new(),
            leaves_first_step: false,
        };
        fresh.job.begin_txn();
        let mut pending: Vec<(NodeKey, Option<NodeKey>)> = (0..names.len())
            .rev()
            .filter_map(|name| names[name].filter(|&key| tree.contains(key)))
            .filter(|&key| tree.parent(key).is_none())
            .map(|key| (key, None))
            .collect();
        while let Some((key, parent)) = pending.pop() {
            let made = fresh.job.txn_insert(parent, tree.style(key).clone());
            if tree.has_measured_leaf(key) {
                fresh.job.txn_set_leaf(
                    made,
                    tree.measured_leaf(key)
                        .map(|s| Rc::new(FreshLeaf(s.clone())) as Rc<dyn MeasureLeaf>),
                );
            }
            if !tree.text(key).is_empty() {
                fresh.job.txn_set_text(made, tree.text(key).to_owned());
            }
            let name = names.iter().position(|&k| k == Some(key)).unwrap();
            fresh.names[name] = Some(made);
            pending.extend(tree.children(key).iter().rev().map(|&c| (c, Some(made))));
        }
        fresh.layout()?;
        Ok(fresh)
    }
}

/// One step of a turn: the edit, or the insertion, reparent or removal beside it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Edit,
    Insert,
    Reparent,
    Remove,
}

/// The edit kinds of the kept job, and a viewport its roots are laid out in.
const EDITS: [&str; 8] = [
    "style: height",
    "style: display none",
    "style: absolute",
    "leaf: replaced",
    "leaf: removed",
    "text",
    "dirty",
    "viewport",
];

#[derive(Clone, Copy, Debug)]
struct Turn {
    target: usize,
    edit: usize,
    /// The insertion is a new root and not a child of the target's container.
    insert_root: bool,
    /// The removal is of the inserted box (or the target's parent) and not the target.
    remove_other: bool,
}

impl Turn {
    fn apply(self, w: &mut World, step: Step) {
        let Some(x) = w.live(self.target) else {
            if step == Step::Insert {
                let key = w.job.txn_insert(None, inserted());
                w.names[NEW] = Some(key);
            }
            return;
        };
        match step {
            Step::Edit => self.edit(w, x),
            Step::Insert => {
                let inside = if w.holds_children(x) {
                    Some(x)
                } else {
                    w.job.tree().parent(x)
                };
                let parent = inside.filter(|_| !self.insert_root);
                let key = w.job.txn_insert(parent, inserted());
                w.names[NEW] = Some(key);
            }
            Step::Reparent => {
                let other = if w.under(x, w.names[ROOT].unwrap()) {
                    SIDE
                } else {
                    ROOT
                };
                let to = [NEW, other].into_iter().find_map(|name| {
                    w.live(name)
                        .filter(|&p| w.holds_children(p) && !w.under(p, x))
                });
                if let Some(parent) = to {
                    if w.job.tree().children(parent).first() != Some(&x) {
                        w.job.txn_reparent(x, parent, 0);
                    }
                }
            }
            Step::Remove => {
                let other = w.live(NEW).or_else(|| w.job.tree().parent(x));
                let key = other.filter(|_| self.remove_other).unwrap_or(x);
                remove_one(&mut w.job, key);
            }
        }
    }

    fn edit(self, w: &mut World, x: NodeKey) {
        let mut style = w.job.tree().style(x).clone();
        match self.edit {
            0 => style.size[1] = px(30.),
            1 => style.display = Display::None,
            2 => {
                style.position = Position::Absolute;
                style.inset = [px(5.), LengthValue::Auto, LengthValue::Auto, px(7.)];
                style.size[0] = px(60.);
            }
            3 if w.job.tree().children(x).is_empty() => {
                let leaf: Rc<dyn MeasureLeaf> = Rc::new(Mono("replaced with longer words"));
                return w.job.txn_set_leaf(x, Some(leaf));
            }
            4 => return w.job.txn_set_leaf(x, None),
            5 => return w.job.txn_set_text(x, "t".into()),
            6 => return w.job.mark_dirty(x),
            7 => {
                w.width = 120;
                return;
            }
            _ => return,
        }
        w.job.txn_set_style(x, style);
    }
}

fn inserted() -> BoxStyle {
    BoxStyle {
        display: Display::Block,
        size: [LengthValue::Auto, px(10.)],
        ..Default::default()
    }
}

/// The 24 orders of a turn's four steps.
fn orders() -> Vec<[Step; 4]> {
    let steps = [Step::Edit, Step::Insert, Step::Reparent, Step::Remove];
    let mut out = Vec::new();
    for a in 0..4 {
        for b in (0..4).filter(|&b| b != a) {
            for c in (0..4).filter(|&c| c != a && c != b) {
                let d = 6 - a - b - c;
                out.push([steps[a], steps[b], steps[c], steps[d]]);
            }
        }
    }
    out
}

/// What a generated run found: turns, rollbacks compared, kept turns compared with a
/// fresh job, and each failure by its first line.
#[derive(Default)]
struct Found {
    turns: usize,
    rollbacks: usize,
    kept: usize,
    refused: usize,
    failures: Vec<String>,
}

/// Run `steps` of a turn, laying out after each step in `laid`, and roll back.
fn rolled_back(w: &mut World, turn: Turn, steps: &[Step], laid: u8) -> usize {
    let (names, width, scene) = (w.names.clone(), w.width, w.scene.clone());
    w.job.begin_txn();
    for (at, &step) in steps.iter().enumerate() {
        turn.apply(w, step);
        if laid & (1 << at) != 0 && w.layout().is_err() {
            break;
        }
    }
    let replayed = w.job.rollback_txn(&mut Budget::new(u32::MAX)).unwrap();
    (w.names, w.width, w.scene) = (names, width, scene);
    if w.leaves_first_step {
        w.job.begin_txn();
        turn.apply(w, steps[0]);
        assert!(w.job.commit_txn(&mut Budget::new(u32::MAX)));
    }
    replayed
}

fn first_difference(a: &str, b: &str) -> String {
    let differing = a.lines().zip(b.lines()).find(|(a, b)| a != b);
    match differing {
        Some((a, b)) => format!("\n  before: {a}\n  after:  {b}"),
        None => format!(
            " {} lines before, {} after",
            a.lines().count(),
            b.lines().count()
        ),
    }
}

/// The law's seeds: none, a rollback that leaves the turn's first step, and a kept job
/// that refuses the turn a fresh job lays out.
#[derive(Clone, Copy, PartialEq)]
enum Seeded {
    None,
    LeavesFirstStep,
    RefusesAlone,
}

fn run(turn: Turn, order: [Step; 4], seeded: Seeded, found: &mut Found) {
    let mut w = World::base();
    w.leaves_first_step = seeded == Seeded::LeavesFirstStep;
    let before = w.job.state_text();
    let label = format!(
        "{} of box {} with {order:?} (new root {}, other removed {})",
        EDITS[turn.edit], turn.target, turn.insert_root, turn.remove_other
    );
    found.turns += 1;
    // After each prefix, not laid out and laid out at its end; then the whole turn
    // laid out after every step. Each twice: the same edits again.
    let mut cuts: Vec<(usize, u8)> = (1..=4).flat_map(|n| [(n, 0), (n, 1 << (n - 1))]).collect();
    cuts.push((4, 0b1111));
    for (steps, laid) in cuts {
        for again in [false, true] {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                rolled_back(&mut w, turn, &order[..steps], laid);
                w.job.state_text()
            }));
            found.rollbacks += 1;
            let failure = match outcome {
                Ok(after) if after == before => continue,
                Ok(after) => first_difference(&before, &after),
                Err(panic) => format!(" panicked: {}", message(&panic)),
            };
            found.failures.push(format!(
                "{label}: rolled back after {steps} steps (laid out {laid:04b}, again {again}):{failure}"
            ));
            return;
        }
    }
    // The next turn: the same edits, kept, against a fresh job built in the state they
    // leave. Both are laid out whatever the other does: a refusal on one side and a
    // layout on the other fails, and two refusals carry the same name.
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        w.job.begin_txn();
        order.iter().for_each(|&step| turn.apply(&mut w, step));
        let fresh = w.fresh();
        let kept = match seeded {
            Seeded::RefusesAlone => Err(LayoutRefusal::UnknownNode),
            _ => w.layout(),
        };
        match (kept, fresh) {
            (Err(kept), Err(fresh)) => {
                w.job.rollback_txn(&mut Budget::new(u32::MAX)).unwrap();
                let alike = format!("{kept:?}") == format!("{fresh:?}");
                Err(alike
                    .then_some(())
                    .ok_or(format!("refused as {kept:?}, fresh as {fresh:?}")))
            }
            (Err(kept), Ok(_)) => {
                w.job.rollback_txn(&mut Budget::new(u32::MAX)).unwrap();
                Err(Err(format!("refused as {kept:?}; a fresh job lays it out")))
            }
            (Ok(()), Err(fresh)) => {
                assert!(w.job.commit_txn(&mut Budget::new(u32::MAX)));
                Err(Err(format!(
                    "laid out; a fresh job refuses it as {fresh:?}"
                )))
            }
            (Ok(()), Ok(fresh)) => {
                assert!(w.job.commit_txn(&mut Budget::new(u32::MAX)));
                Ok((w.frames(), fresh.frames()))
            }
        }
    }));
    match outcome {
        Ok(Err(Ok(()))) => found.refused += 1,
        Ok(Err(Err(verdicts))) => found
            .failures
            .push(format!("{label}: kept after its rollbacks: {verdicts}")),
        Ok(Ok((kept, fresh))) if kept == fresh => found.kept += 1,
        Ok(Ok((kept, fresh))) => found.failures.push(format!(
            "{label}: kept after its rollbacks, against a fresh job:{}",
            first_difference(&fresh, &kept)
        )),
        Err(panic) => found.failures.push(format!(
            "{label}: kept after its rollbacks: panicked: {}",
            message(&panic)
        )),
    }
}

const SEQUENCES: u64 = 48;
const TURNS: usize = 32;

/// The same law through the core over the generated forest (`generated`): each turn is
/// rolled back after every proper prefix of its edits, before any layout, laid out at
/// its end and laid out after every edit, and the driver and its job, written out
/// whole, are what they were before it; then the turn runs, kept or refused, and is
/// compared with a fresh session, its verdict included.
#[test]
fn every_prefix_of_a_generated_turn_rolls_back_whole() {
    let mut coverage = generated::Coverage::default();
    let mut total = [0; 6];
    let mut failures = Vec::new();
    for sequence in 1..=SEQUENCES {
        let bits = sequence.wrapping_mul(0xd1b5_4a32_d192_ed03);
        match generated::sequence(bits, generated::Seed::None, TURNS, true, &mut coverage) {
            Ok(counts) => (0..6).for_each(|i| total[i] += counts[i]),
            Err(failure) => failures.push(failure),
        }
    }
    println!(
        "LAW rollback, generated forest: {SEQUENCES} sequences of {TURNS} turns; {} prefixes rolled back and compared whole; {} turns kept, {} refused by a solver and alike fresh; {} sequences fail",
        total[5], total[1], total[4], failures.len()
    );
    println!("COVERAGE {}", coverage.summary());
    for failure in &failures {
        let first: String = failure.lines().take(4).collect::<Vec<_>>().join("\n  ");
        println!("FAILS {first}");
    }
    let missing = coverage.missing();
    assert!(missing.is_empty(), "never generated: {missing:?}");
    assert!(
        failures.is_empty(),
        "{} of {SEQUENCES} sequences fail",
        failures.len()
    );
    let seeded = (1..=SEQUENCES).find_map(|s| {
        generated::sequence(
            s,
            generated::Seed::LeftEdit,
            TURNS,
            true,
            &mut Default::default(),
        )
        .err()
    });
    let seeded = seeded.expect("a rollback that leaves an edit is refused");
    println!(
        "SEED left edit: {}",
        seeded.lines().next().unwrap_or_default()
    );
}

fn message(panic: &Box<dyn std::any::Any + Send>) -> String {
    let text = panic.downcast_ref::<String>().cloned();
    text.or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

fn generated(seeded: Seeded) -> Found {
    let mut found = Found::default();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    for target in TARGETS {
        for edit in 0..EDITS.len() {
            for variant in 0..4 {
                let turn = Turn {
                    target,
                    edit,
                    insert_root: variant & 1 != 0,
                    remove_other: variant & 2 != 0,
                };
                for order in orders() {
                    run(turn, order, seeded, &mut found);
                }
            }
        }
    }
    std::panic::set_hook(hook);
    found
}

#[test]
fn a_rolled_back_turn_leaves_the_kept_job_as_it_was_and_the_next_turn_fresh() {
    let found = generated(Seeded::None);
    println!(
        "LAW rollback, generated: {} turns, {} rollbacks compared whole, {} kept turns equal to a fresh job, {} refused by a solver",
        found.turns, found.rollbacks, found.kept, found.refused
    );
    let mut classes: Vec<(String, usize, &String)> = Vec::new();
    for failure in &found.failures {
        let edit = failure.split(" of box ").next().unwrap_or_default();
        let kind = failure.split("): ").nth(1).unwrap_or_default();
        let kind = kind.split(" steps").next().unwrap_or_default();
        let class = format!("{edit}; {kind}");
        match classes.iter_mut().find(|(c, ..)| *c == class) {
            Some(entry) => entry.1 += 1,
            None => classes.push((class, 1, failure)),
        }
    }
    for (class, count, first) in &classes {
        let first: String = first
            .lines()
            .map(|l| l.chars().take(260).collect::<String>() + "\n")
            .collect();
        println!("FAILS {count} turns [{class}], the first: {first}");
    }
    assert!(
        found.failures.is_empty(),
        "{} of {} turns fail",
        found.failures.len(),
        found.turns
    );
    let seeded = generated(Seeded::LeavesFirstStep);
    println!(
        "SEED a rollback that leaves the first step: {} of {} turns refused",
        seeded.failures.len(),
        seeded.turns
    );
    assert!(seeded.failures.len() * 2 > seeded.turns);
    // A kept job that refuses alone is a failure, not one more refusal.
    let alone = generated(Seeded::RefusesAlone);
    println!(
        "SEED a kept job that refuses alone: {} of {} turns refused, {} counted as refusals",
        alone.failures.len(),
        alone.turns,
        alone.refused
    );
    assert!(alone.failures.len() * 2 > alone.turns);
}

/// A calculation a rolled-back turn interned is gone with it: the next expression
/// interned takes the first index, as in a job that never saw the turn, and the job is
/// written out as before.
#[test]
fn a_rolled_back_turn_takes_back_the_calculations_it_interned() {
    let mut w = World::base();
    let before = w.job.state_text();
    let expression = |px: f64| CalcExpression {
        px,
        fraction: 0.,
        percent: AuthoredPercentage::from_basis_points(25_00),
    };
    w.job.begin_txn();
    let first = w.job.intern_calc(expression(6.));
    w.job.rollback_txn(&mut Budget::new(u32::MAX)).unwrap();
    assert_eq!(w.job.state_text(), before);
    w.job.begin_txn();
    let next = w.job.intern_calc(expression(7.));
    assert!(w.job.commit_txn(&mut Budget::new(u32::MAX)));
    assert_eq!((first, next), (CalcId(0), CalcId(0)));
}

/// A leaf that answers a question of indefinite block size as `Mono` does and refuses
/// one of definite block size.
struct Refusing(Mono);
impl MeasureLeaf for Refusing {
    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        if known[1].is_some() {
            return Err(LeafFailure::InvalidReply);
        }
        self.0.measure(known)
    }
}

/// A revalidation refused part-way leaves no arena reference behind: the column asked
/// its leaf a measure and a layout question, the leaf replaced answers the first alike
/// and refuses the second, and after the rollback every reference the arena counts has
/// its owner, as before the turn.
#[test]
fn a_revalidation_refused_part_way_leaves_no_reference_behind() {
    let mut w = World::base();
    let before = w.job.state_text();
    let leaf = w.names[5].unwrap();
    for _ in 0..2 {
        w.job.begin_txn();
        let refusing: Rc<dyn MeasureLeaf> = Rc::new(Refusing(Mono("cccc cccc")));
        w.job.txn_set_leaf(leaf, Some(refusing));
        assert!(w.layout().is_err(), "the layout question is refused");
        w.job.rollback_txn(&mut Budget::new(u32::MAX)).unwrap();
        let after = w.job.state_text();
        assert!(after == before, "{}", first_difference(&before, &after));
    }
}

#[test]
fn abandoning_each_revalidation_checkpoint_restores_the_accepted_job() {
    for limit in 0.. {
        let mut w = World::base();
        let before = w.job.state_text();
        let root = w.names[0].unwrap();
        let leaf = w.names[5].unwrap();
        w.job.begin_txn();
        w.job
            .txn_set_leaf(leaf, Some(Rc::new(Mono("a longer replacement"))));
        let roots = [(root, space(120), Solver::Flex)];
        let slices = LayoutCheckpoints::default();
        let done = {
            let mut work = std::pin::pin!(w.job.txn_revalidate_roots(&roots, &slices));
            let mut done = false;
            for _ in 0..limit {
                if let std::task::Poll::Ready(result) =
                    slices.poll(work.as_mut(), &mut Budget::new(1))
                {
                    result.unwrap();
                    done = true;
                    break;
                }
            }
            done
        };
        while w.job.rollback_txn(&mut Budget::new(1)).is_none() {}
        let after = w.job.state_text();
        assert!(
            before == after,
            "checkpoint {limit}: {}",
            first_difference(&before, &after)
        );
        if done {
            break;
        }
    }
}

#[path = "rollback/columns.rs"]
mod columns;
