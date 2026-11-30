//! Inline alignment of block-level boxes in block flow (CSS Box Alignment 3
//! §6.1): counted child layouts cold, cached and after one child's edit at
//! two sizes eightfold apart, and edited layouts equal to fresh ones under
//! generated edits.
#![cfg(debug_assertions)]
use super::common;
use common::*;
use exact_layout::*;
use std::{cell::Cell, rc::Rc};

fn aligned(justify: AlignSelf) -> BoxStyle {
    let mut style = block();
    style.grid_container.justify_items = GridAlignment::Standard(justify);
    style
}

/// A registry that counts the block frames it builds below the root (each a
/// question no cache answered). `repeat` is the excess-work seed: each frame
/// lays its box out once more, discarded, before answering.
fn counting(built: Rc<Cell<u32>>, root: NodeKey, repeat: bool) -> SolverRegistry {
    registry().with_configured_factory(move |q| {
        if q.solver != Solver::Block {
            return None;
        }
        if q.node != root {
            built.set(built.get() + 1);
        }
        let frame: Result<Box<dyn SolverFrame>, LayoutRefusal> = Ok(Box::new(
            exact_layout_block::BlockFrame::new(&q.kind).with_block_alignment(),
        ));
        Some(if repeat {
            frame.map(|frame| {
                Box::new(Twice {
                    again: Some(Box::new(
                        exact_layout_block::BlockFrame::new(&q.kind).with_block_alignment(),
                    )),
                    frame,
                }) as Box<dyn SolverFrame>
            })
        } else {
            frame
        })
    })
}

struct Twice {
    again: Option<Box<dyn SolverFrame>>,
    frame: Box<dyn SolverFrame>,
}

impl SolverFrame for Twice {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if let Some(frame) = &mut self.again {
            return match frame.step(ctx, budget) {
                FrameStep::Finish(answer) => {
                    if let FrameAnswer::Layout(id) = answer {
                        ctx.arena.release(id);
                    }
                    self.again = None;
                    FrameStep::Continue
                }
                step => step,
            };
        }
        self.frame.step(ctx, budget)
    }
}

struct Built {
    tree: SimpleTree,
    root: NodeKey,
    container: NodeKey,
    children: Vec<NodeKey>,
}

fn build(children: usize, justify: AlignSelf) -> Built {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, block());
    let container = tree.insert(Some(root), aligned(justify));
    let children = (0..children)
        .map(|i| {
            let child = tree.insert(Some(container), block());
            tree.insert(Some(child), sized(10. + (i % 5) as f32 * 7., 3.));
            child
        })
        .collect();
    Built {
        tree,
        root,
        container,
        children,
    }
}

fn lay_out(job: &mut LayoutJob, root: NodeKey, width: i32) -> FragmentId {
    run(job, root, width, 64).root
}

/// Lays out and returns the child questions asked, answered or not from cache.
fn questions(job: &mut LayoutJob, root: NodeKey, width: i32) -> u32 {
    job.start(root, space(width), Solver::Block).unwrap();
    let mut asked = 0;
    loop {
        let mut budget = Budget::new(64);
        let poll = job.step(&mut budget);
        asked += budget.layout_work.child_questions;
        match poll {
            Poll::Done(_) => return asked,
            Poll::Yielded => (),
            other => panic!("{other:?}"),
        }
    }
}

fn law(children: usize, repeat: bool) -> [[u32; 2]; 3] {
    let Built {
        tree,
        root,
        children: keys,
        ..
    } = build(children, AlignSelf::Center);
    let built = Rc::new(Cell::new(0));
    let mut job = LayoutJob::new(1, 1, tree, counting(built.clone(), root, repeat));
    let count = |job: &mut LayoutJob| {
        let before = built.get();
        let asked = questions(job, root, 300);
        [built.get() - before, asked]
    };
    let cold = count(&mut job);
    let cached = count(&mut job);
    let last = *keys.last().unwrap();
    assert_eq!(
        job.write(move |tree| {
            let mut style = tree.style(last).clone();
            style.padding[1] = LengthValue::Px(4.);
            tree.set_style(last, style);
        }),
        WriteDisposition::Applied
    );
    let edited = count(&mut job);
    [cold, cached, edited]
}

/// The law: an aligned child and its box are each laid out once and asked
/// for intrinsic sizes once cold (at most four frames a child), none are
/// laid out on a cached layout, and an edit to one child lays out only that
/// child, its box and the container; each layout asks at most four questions
/// a child, answered or not from cache. Seed: each frame lays its box out
/// once more before answering.
#[test]
fn aligned_children_work_is_bounded_by_the_children_changed() {
    for count in [8, 64] {
        let start = std::time::Instant::now();
        let reading = law(count, false);
        println!(
            "{count} children: cold, cached, edited frames {reading:?} in {:?}",
            start.elapsed()
        );
        let n = count as u32;
        let admissible = |[cold, cached, edited]: [[u32; 2]; 3]| {
            cold[0] <= 4 * n + 1
                && cached[0] == 0
                && edited[0] <= 5
                && [cold, cached, edited].iter().all(|r| r[1] <= 4 * n + 2)
        };
        assert!(admissible(reading), "{count}: {reading:?}");
        let seeded = law(count, true);
        assert!(
            !admissible(seeded),
            "the doubled frames are refused: {seeded:?}"
        );
    }
}

#[derive(Clone, Debug)]
enum Edit {
    Justify(AlignSelf),
    Own(usize, GridAlignment),
    Width(usize, f32),
    Add,
    Remove(usize),
}

fn apply(tree: &mut SimpleTree, container: NodeKey, children: &mut Vec<NodeKey>, edit: &Edit) {
    match edit {
        Edit::Justify(justify) => tree.set_style(container, aligned(*justify)),
        Edit::Own(at, own) => {
            let mut style = tree.style(children[*at]).clone();
            style.grid_item.justify_self = *own;
            tree.set_style(children[*at], style);
        }
        Edit::Width(at, width) => {
            let inner = tree.children(children[*at])[0];
            tree.set_style(inner, sized(*width, 3.));
        }
        Edit::Add => {
            let child = tree.insert(Some(container), block());
            tree.insert(Some(child), sized(41., 2.));
            children.push(child);
        }
        Edit::Remove(at) => tree.remove(children.remove(*at)),
    }
}

/// Generated edits: the parent's justify-items, a child's justify-self,
/// content widths, children added and removed, the container resized and a
/// cancelled layout; each edited layout equals a fresh layout of a tree
/// built by the same edits.
#[test]
fn edited_aligned_layouts_equal_fresh_layouts() {
    let Built {
        tree,
        root,
        container,
        children,
    } = build(5, AlignSelf::End);
    let aligned = || {
        registry().with_configured_factory(|q| {
            (q.solver == Solver::Block).then(|| {
                Ok(
                    Box::new(exact_layout_block::BlockFrame::new(&q.kind).with_block_alignment())
                        as Box<dyn SolverFrame>,
                )
            })
        })
    };
    let mut job = LayoutJob::new(1, 1, tree, aligned());
    let shared = Rc::new(std::cell::RefCell::new(children));
    let mut log = Vec::new();
    let mut width = 300;
    let mut state = 0x6c07_8965_u32;
    let mut next = |below: u32| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) % below
    };
    let places = [
        AlignSelf::Start,
        AlignSelf::End,
        AlignSelf::Center,
        AlignSelf::Normal,
        AlignSelf::Stretch,
    ];
    let mut kinds = [0usize; 7];
    for _ in 0..70 {
        let kind = next(7) as usize;
        let count = shared.borrow().len();
        let at = next(count as u32) as usize;
        let edit = match kind {
            0 => Some(Edit::Justify(places[next(5) as usize])),
            1 => Some(Edit::Own(
                at,
                match next(4) {
                    0 => GridAlignment::Safe(AlignSelf::Center),
                    1 => GridAlignment::SelfEnd { safe: false },
                    2 => GridAlignment::Left { safe: false },
                    _ => GridAlignment::Standard(AlignSelf::Auto),
                },
            )),
            2 => Some(Edit::Width(at, 5. + next(400) as f32)),
            3 if count < 9 => Some(Edit::Add),
            4 if count > 2 => Some(Edit::Remove(at)),
            5 => {
                width = 50 + 40 * next(8) as i32;
                None
            }
            6 => {
                job.start(root, space(width + 5), Solver::Block).unwrap();
                let _ = job.step(&mut Budget::new(4));
                job.cancel();
                None
            }
            _ => continue,
        };
        kinds[kind] += 1;
        if let Some(edit) = edit {
            let (keys, applied) = (shared.clone(), edit.clone());
            assert_eq!(
                job.write(move |tree| apply(tree, container, &mut keys.borrow_mut(), &applied)),
                WriteDisposition::Applied
            );
            log.push(edit);
        }
        let id = lay_out(&mut job, root, width);
        let edited = canonicalize_fragment_tree(job.arena(), id);
        let Built {
            mut tree,
            mut children,
            ..
        } = build(5, AlignSelf::End);
        for edit in &log {
            tree.begin_turn();
            apply(&mut tree, container, &mut children, edit);
        }
        let mut fresh = LayoutJob::new(1, 1, tree, aligned());
        let id = lay_out(&mut fresh, root, width);
        assert_eq!(
            edited,
            canonicalize_fragment_tree(fresh.arena(), id),
            "edit kind {kind}"
        );
    }
    assert!(
        kinds.iter().all(|&n| n > 0),
        "each kind of edit ran: {kinds:?}"
    );
}

/// A frame built without the alignment rules refuses an aligned child by
/// name rather than laying it out at the start. Seed: the same tree with the
/// rules is laid out, so the refusal is the frame's.
#[test]
fn a_frame_without_alignment_refuses_an_aligned_child() {
    let Built { tree, root, .. } = build(2, AlignSelf::Center);
    let mut job = session(tree);
    job.start(root, space(300), Solver::Block).unwrap();
    let refusal = loop {
        match job.step(&mut Budget::new(64)) {
            Poll::Refused(reason) => break Some(reason),
            Poll::Done(_) => break None,
            _ => (),
        }
    };
    assert_eq!(
        refusal,
        Some(LayoutRefusal::UnlinkedSolver("block alignment"))
    );
    let Built { tree, root, .. } = build(2, AlignSelf::Center);
    let built = Rc::new(Cell::new(0));
    let mut job = LayoutJob::new(1, 1, tree, counting(built, root, false));
    lay_out(&mut job, root, 300);
}
