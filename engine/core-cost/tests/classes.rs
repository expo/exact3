//! Seeds for the comparison every reading passes, each refused for its own reason: a frame
//! moved by more than a layout unit, a coordinate off the 1/64 grid, a control moved on
//! the grid into its neighbour's hit region, a node given a fresh identity after the first
//! frame, a changed text, a lost frame and swapped children. Its one admitted unit
//! difference is a leaf moved on the grid where no hit changes.
//!
//! The readings these seeds alter count retired instructions, which `engine/cost` reads only
//! on macOS.
#![cfg(target_os = "macos")]

use exact_core_cost::classes::{classify, Class, Frames};
use exact_core_cost::drive::{agree, rows_op, Op};
use exact_core_cost::*;
use exact_scene::{Side, Snapshot, Tables};
use std::collections::BTreeSet;

fn reading(op: Op) -> exact_core_cost::harness::Sample {
    let plan = decode(&exact_core_cost::harness::rows_plan());
    rows_op(core(&plan).unwrap(), 10, op, |_| ())
}

fn applied(t: &Tables) -> Snapshot {
    let mut p = exact_scene::Producer::new(1, 1).unwrap();
    p.walked(t.clone()).unwrap().unwrap();
    p.snapshot().clone()
}

/// Every raw node a side row is keyed by or names.
fn referenced(t: &Tables) -> BTreeSet<u64> {
    struct Keys<'a>(&'a Tables, BTreeSet<u64>, String);
    impl exact_scene::Visit for Keys<'_> {
        fn side<R: Side>(&mut self) {
            for (key, (row, _)) in R::of(&self.0.sides) {
                if R::BY_NODE {
                    self.1.insert(*key);
                }
                self.2.push_str(&format!("{row:?}"));
            }
        }
    }
    let mut k = Keys(t, BTreeSet::new(), String::new());
    exact_scene::each_side(&mut k);
    let named = k.2;
    let mut out = k.1;
    out.extend(
        t.items.iter().map(|i| i.node.node as u64).filter(|id| {
            named.contains(&format!(": {id},")) || named.contains(&format!(": {id} "))
        }),
    );
    out
}

#[test]
fn the_comparison_refuses_each_seeded_difference() {
    let base = reading(Op::Boot);
    assert_eq!(agree(&base, &reading(Op::Boot)), Ok(Class::Equal));
    let tables = &base.frames[0].0;
    let snapshot = applied(tables);
    let controls: Vec<usize> = (0..tables.items.len())
        .filter(|&i| snapshot.takes_input(tables.items[i].node.node))
        .collect();
    assert!(controls.len() > 2, "the Rows frame has controls");

    let mut moved = tables.clone();
    moved.items[1].node.y += 1.;
    assert_eq!(classify(tables, &moved).0, Class::Differs);

    let mut off_grid = tables.clone();
    off_grid.items[1].node.y += 1. / 128.;
    let (class, why) = classify(tables, &off_grid);
    assert_eq!(class, Class::Differs, "a coordinate off the grid: {why}");

    // The second row's button moved up one unit takes the first row's bottom edge.
    let mut into = tables.clone();
    into.items[controls[2]].node.y -= 1. / 64.;
    assert_eq!(classify(tables, &into).0, Class::Differs);
    let mut fractional = tables.clone();
    fractional.items[controls[2]].node.y -= 1. / 256.;
    let (class, why) = classify(&fractional, &into);
    assert_eq!(class, Class::Differs, "{why}");
    assert!(why.contains("hit at"), "refused by the hit check: {why}");

    let leaf = (0..tables.items.len())
        .rev()
        .find(|&i| tables.items[i].children.is_empty() && !controls.contains(&i))
        .expect("a leaf that takes no input");
    let mut unit = tables.clone();
    unit.items[leaf].node.width += 1. / 64.;
    assert_eq!(classify(tables, &unit).0, Class::Differs);
    let mut fractional = tables.clone();
    fractional.items[leaf].node.width += 1. / 128.;
    assert_eq!(classify(&fractional, &unit).0, Class::Unit);

    // A node renumbered in the second frame is equal alone and differs after the first.
    let free = referenced(tables);
    let raw = tables
        .items
        .iter()
        .map(|i| i.node.node)
        .find(|id| !free.contains(&(*id as u64)) && !tables.roots.contains(id))
        .expect("a node no side row names");
    let fresh = tables.items.iter().map(|i| i.node.node).max().unwrap() + 1;
    let mut renumbered = tables.clone();
    for item in &mut renumbered.items {
        if item.node.node == raw {
            item.node.node = fresh;
        }
        for c in &mut item.children {
            if *c == raw {
                *c = fresh;
            }
        }
    }
    assert_eq!(classify(tables, &renumbered).0, Class::Equal);
    let mut frames = Frames::default();
    assert_eq!(frames.compare(tables, tables).0, Class::Equal);
    assert_eq!(frames.compare(tables, &renumbered).0, Class::Differs);

    let mut texted = base.clone();
    let row = texted.frames[0].0.sides.texts.values_mut().next().unwrap();
    row.1.push('x');
    assert!(agree(&base, &texted).is_err());

    let mut lost = base.clone();
    lost.frames.pop();
    assert!(agree(&base, &lost).is_err());

    // Raw node numbers may differ between engines; preorder position may not.
    let mut swapped = tables.clone();
    let children = &mut swapped.items[0].children;
    assert!(children.len() > 1, "the root has two children");
    children.swap(0, 1);
    assert_eq!(classify(tables, &swapped).0, Class::Differs);
}

/// The scroll's reading checks the offset the turn record gives; a scroll that does not
/// move is refused.
#[test]
fn a_scroll_that_does_not_reach_its_offset_is_refused() {
    let plan = decode(
        &contract::compile(&scroll_source(include_str!("../../cost/src/rows.contract")))
            .unwrap()
            .encode(),
    );
    // The offset is the platform's: the scroll publishes no revision, only its record.
    let s = rows_op(core(&plan).unwrap(), 10, Op::Scroll, |_| ());
    assert_eq!(s.revisions, 0);
    let stuck = std::panic::catch_unwind(|| rows_op(core(&plan).unwrap(), 2, Op::Scroll, |_| ()));
    let why = stuck
        .err()
        .expect("two rows cannot scroll 32 px in a 96 px port");
    let why = why.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(why.contains("the offset the scroll reached"), "{why}");
}
