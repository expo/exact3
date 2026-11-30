#![cfg(debug_assertions)]

mod common;

use common::{block, px, sized, space};
use exact_layout::*;
use std::{num::NonZeroU16, time::Instant};

fn fixture(n: u16) -> (LayoutJob, NodeKey, NodeKey) {
    let mut tree = SimpleTree::default();
    let mut style = sized(400., 9.);
    style.column_style_mut().count = NonZeroU16::new(n);
    style.column_style_mut().gap = LengthValue::Px(0.);
    style.column_style_mut().fill = ColumnFill::Auto;
    let root = tree.insert(None, style);
    let leaf = BoxStyle {
        size: [LengthValue::Auto, LengthValue::Px(9.)],
        ..block()
    };
    let mut center = None;
    for index in 0..n {
        let key = tree.insert(Some(root), leaf.clone());
        if index == n / 2 {
            center = Some(key);
        }
    }
    let mut registry = common::registry();
    exact_layout_columns::register_columns(&mut registry);
    (LayoutJob::new(1, 1, tree, registry), root, center.unwrap())
}

fn read(job: &mut LayoutJob, root: NodeKey) -> ([u32; 3], AcceptedLayout, u32) {
    job.start(root, space(400), Solver::Block).unwrap();
    let mut work = [0; 3];
    let mut tracks = 0;
    loop {
        let mut budget = Budget::new(8);
        let answer = job.step(&mut budget);
        assert!(budget.spent <= 8);
        let scan = budget.layout_work;
        work[0] += scan.child_questions;
        work[1] += scan.column_answers;
        work[2] += scan.column_placements;
        tracks += scan.column_overflow_tracks;
        match answer {
            Poll::Done(layout) => return (work, layout, tracks),
            Poll::Yielded => (),
            other => panic!("{other:?}"),
        }
    }
}

fn holds(boxes: u32, columns: u32, [questions, fragments, placements]: [u32; 3]) -> bool {
    questions <= boxes + 2 * columns && fragments == columns && placements == boxes
}

#[test]
fn sequential_column_work_counts_passes_and_exposes_edit_reflow() {
    for n in [8, 64] {
        let (mut job, root, center) = fixture(n);
        let start = Instant::now();
        let (cold, _, tracks) = read(&mut job, root);
        let cold_time = start.elapsed();
        assert_eq!(tracks, 0);

        let (mut other, root2, _) = fixture(n);
        let (repeated, _, _) = read(&mut other, root2);
        let n = u32::from(n);
        assert!(holds(n, n, cold), "{cold:?}");
        assert!(!holds(n, n, std::array::from_fn(|i| cold[i] + repeated[i])));
        assert_eq!(read(&mut job, root).0, [0; 3]);

        assert_eq!(
            job.write(move |tree| {
                let mut style = tree.style(center).clone();
                style.size[0] = LengthValue::Px(3.);
                tree.set_style(center, style);
            }),
            WriteDisposition::Applied
        );
        let start = Instant::now();
        let (edit, layout, _) = read(&mut job, root);
        let edit_time = start.elapsed();
        let root = job.arena().get(layout.root);
        let center_fragment = root.children.get(n as usize / 2).unwrap().fragment;
        assert_eq!(job.arena().get(center_fragment).size.width, px(3));
        assert_eq!(root.children.len(), n as usize);
        println!("{n} columns: cold {cold:?} {cold_time:?}; single edit {edit:?} {edit_time:?}");
    }
}

#[test]
fn one_track_bounds_a_whole_row_of_overflow_columns() {
    for n in [8, 64] {
        let make = || {
            let (mut job, root, _) = fixture(n);
            assert_eq!(
                job.write(move |tree| {
                    let mut style = tree.style(root).clone();
                    style.column_style_mut().count = NonZeroU16::new(2);
                    tree.set_style(root, style);
                }),
                WriteDisposition::Applied
            );
            (job, root)
        };
        for repeat in [false, true] {
            let start = Instant::now();
            let (mut job, root) = make();
            let (_, _, mut tracks) = read(&mut job, root);
            if repeat {
                let (mut duplicate, root) = make();
                tracks += read(&mut duplicate, root).2;
            }
            assert_eq!(tracks <= 1, !repeat);
            assert_eq!(tracks, 1 + u32::from(repeat));
            assert_eq!(read(&mut job, root).2, 0);
            println!(
                "{n} columns, repeated {repeat}, {tracks} overflow tracks, {:?}",
                start.elapsed()
            );
        }
    }
}
