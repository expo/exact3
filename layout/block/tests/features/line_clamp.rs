//! Legacy line clamping (LLP 1186, "Line clamping"): counted line work cold,
//! cached and after an edit below the clamp, at two sizes eightfold apart,
//! and edited layouts byte for byte equal to fresh ones under generated
//! edits.
#![cfg(debug_assertions)]
use super::common;
use common::*;
use exact_layout::*;
use exact_layout_block::{BlockFrame, ClampFrame, ClampSizes};
use std::{cell::Cell, num::NonZeroU8, rc::Rc};

const WORDS: &str = "aa bb cc dd ee ff gg";

/// A registry whose block frames carry the clamp of `clamped`, read when
/// each frame is built. `repeat` is the excess-work seed: every frame lays
/// its box out a second time from scratch before answering.
fn clamp_registry(clamped: NodeKey, lines: Rc<Cell<u8>>, repeat: bool) -> SolverRegistry {
    let sizes = ClampSizes::default();
    registry().with_configured_factory(move |q| {
        if q.solver != Solver::Block {
            return None;
        }
        let lines = (q.node == clamped).then(|| NonZeroU8::new(lines.get()).unwrap());
        let frame = ClampFrame::new(&q.kind, lines, sizes.clone(), |kind| {
            Box::new(BlockFrame::new(kind)) as Box<dyn SolverFrame>
        });
        Some(Ok(if repeat {
            Box::new(Twice {
                frame: Box::new(frame),
                again: Some(Box::new(BlockFrame::new(&q.kind))),
            }) as Box<dyn SolverFrame>
        } else {
            Box::new(frame)
        }))
    })
}

/// Lays the box out once with a plain block frame, discards it, then
/// answers with the clamp frame: twice the line work of one pass.
struct Twice {
    frame: Box<dyn SolverFrame>,
    again: Option<Box<dyn SolverFrame>>,
}

impl SolverFrame for Twice {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if let Some(frame) = &mut self.again {
            match frame.step(ctx, budget) {
                FrameStep::Finish(FrameAnswer::Layout(id)) => {
                    ctx.arena.release(id);
                    self.again = None;
                    return FrameStep::Continue;
                }
                FrameStep::Finish(_) => {
                    self.again = None;
                    return FrameStep::Continue;
                }
                step => return step,
            }
        }
        self.frame.step(ctx, budget)
    }
}

struct Built {
    tree: SimpleTree,
    root: NodeKey,
    clamped: NodeKey,
    blocks: Vec<NodeKey>,
}

fn build(blocks: usize) -> Built {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, block());
    let clamped = tree.insert(
        Some(root),
        BoxStyle {
            overflow: [Overflow::Hidden; 2],
            padding: [
                LengthValue::Px(0.),
                LengthValue::Px(0.),
                LengthValue::Px(3.),
                LengthValue::Px(0.),
            ],
            ..block()
        },
    );
    let blocks = (0..blocks)
        .map(|_| {
            let key = tree.insert(Some(clamped), block());
            tree.set_text(key, WORDS.into());
            key
        })
        .collect();
    Built {
        tree,
        root,
        clamped,
        blocks,
    }
}

fn lay_out(job: &mut LayoutJob, root: NodeKey, width: i32) -> (FragmentId, u32) {
    job.start(root, space(width), Solver::Block).unwrap();
    let mut lines = 0;
    loop {
        let mut budget = Budget::new(64);
        let poll = job.step(&mut budget);
        lines += budget.layout_work.line_boxes;
        match poll {
            Poll::Done(accepted) => return (accepted.root, lines),
            Poll::Refused(error) => panic!("unexpected layout refusal: {error:?}"),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let shaped = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(shaped)).unwrap();
                }
            }
        }
    }
}

/// Counted line boxes for one block size, cold, cached and after a text
/// edit to the last block (below the clamp).
fn law(blocks: usize, repeat: bool) -> [u32; 3] {
    let Built {
        tree,
        root,
        clamped,
        blocks,
    } = build(blocks);
    let mut job = LayoutJob::new(
        1,
        1,
        tree,
        clamp_registry(clamped, Rc::new(Cell::new(2)), repeat),
    );
    let (_, cold) = lay_out(&mut job, root, 60);
    let (_, cached) = lay_out(&mut job, root, 60);
    let last = *blocks.last().unwrap();
    assert_eq!(
        job.write(move |tree| tree.set_text(last, "zz yy".into())),
        WriteDisposition::Applied
    );
    let (_, edited) = lay_out(&mut job, root, 60);
    [cold, cached, edited]
}

/// The law: a cold layout lays each line at most twice (the natural pass and
/// the clamped one), a cached one lays none, and an edit to a block below the
/// clamp lays only that block's lines, at most twice, whatever the number of
/// blocks above it. Seed: laying every box out a second time is refused.
#[test]
fn clamped_line_work_is_bounded_by_the_lines_changed() {
    // The deterministic shaper breaks the block text into seven lines and
    // the edited text into two at 60 px.
    let per_block = 7;
    let edited_lines = 2;
    for blocks in [8, 64] {
        let start = std::time::Instant::now();
        let [cold, cached, edited] = law(blocks, false);
        let total = (blocks * per_block) as u32;
        println!(
            "{blocks} blocks: cold {cold}, cached {cached}, edited {edited} line boxes in {:?}",
            start.elapsed()
        );
        let admissible = |[cold, cached, edited]: [u32; 3]| {
            cold <= 2 * total && cached == 0 && edited <= 2 * edited_lines
        };
        assert!(
            admissible([cold, cached, edited]),
            "{blocks}: {cold} {cached} {edited}"
        );
        assert!(
            !admissible(law(blocks, true)),
            "the repeated layout is refused"
        );
    }
}

#[derive(Clone, Debug)]
enum Edit {
    Text(usize, String),
    Padding(usize, f32),
    Restyle,
    Add,
    Remove(usize),
    /// The clamped box's `min-height`, `max-height` and `height`.
    Limits([LengthValue; 3]),
    /// A block's top margin, negative to pull it up into the clamped lines.
    Margin(usize, f32),
    /// A block floated or put back in flow.
    Float(usize),
}

/// Applies one edit to a tree and its list of clamped blocks.
fn apply(tree: &mut SimpleTree, clamped: NodeKey, blocks: &mut Vec<NodeKey>, edit: &Edit) {
    match edit {
        Edit::Text(at, text) => tree.set_text(blocks[*at], text.clone()),
        Edit::Padding(at, height) => {
            let mut style = tree.style(blocks[*at]).clone();
            style.padding[2] = LengthValue::Px(*height);
            tree.set_style(blocks[*at], style);
        }
        // The clamp is the adapter's: a change to it restyles the box.
        Edit::Restyle => tree.touch(clamped),
        Edit::Add => {
            let key = tree.insert(Some(clamped), block());
            tree.set_text(key, "hh ii jj kk".into());
            blocks.push(key);
        }
        Edit::Remove(at) => tree.remove(blocks.remove(*at)),
        Edit::Limits([min, max, height]) => {
            let mut style = tree.style(clamped).clone();
            style.min_size[1] = *min;
            style.max_size[1] = *max;
            style.size[1] = *height;
            tree.set_style(clamped, style);
        }
        Edit::Margin(at, px) => {
            let mut style = tree.style(blocks[*at]).clone();
            style.margin[0] = LengthValue::Px(*px);
            tree.set_style(blocks[*at], style);
        }
        Edit::Float(at) => {
            let mut style = tree.style(blocks[*at]).clone();
            if style.float == FloatSide::None {
                style.float = FloatSide::Left;
                style.size[0] = LengthValue::Px(25.);
            } else {
                style.float = FloatSide::None;
                style.size[0] = LengthValue::Auto;
            }
            tree.set_style(blocks[*at], style);
        }
    }
}

/// Generated edits: text, sizes, the clamp itself, children added and
/// removed, the container resized, a cancelled layout, the clamped box's
/// `min-height`, `max-height` and `height`, a negative margin pulling a later
/// block into the clamped lines, and a block floated. After each, the
/// edited layout is byte for byte the fresh layout of a tree built by the
/// same edits.
#[test]
fn edited_clamped_layouts_equal_fresh_layouts() {
    let Built {
        tree,
        root,
        clamped,
        blocks,
    } = build(6);
    let lines = Rc::new(Cell::new(2u8));
    let mut job = LayoutJob::new(1, 1, tree, clamp_registry(clamped, lines.clone(), false));
    let edited_blocks = Rc::new(std::cell::RefCell::new(blocks));
    let mut log: Vec<Edit> = Vec::new();
    let mut width = 60;
    let mut state = 0x9e37_79b9_u32;
    let mut next = |below: u32| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) % below
    };
    let mut kinds = [0usize; 10];
    for _ in 0..120 {
        let kind = next(10) as usize;
        let count = edited_blocks.borrow().len();
        let at = next(count as u32) as usize;
        let edit = match kind {
            0 => {
                let words = WORDS
                    .split(' ')
                    .take(1 + next(7) as usize)
                    .collect::<Vec<_>>();
                Some(Edit::Text(at, words.join(" ")))
            }
            1 => Some(Edit::Padding(at, next(3) as f32 * 7.)),
            2 => {
                lines.set(1 + next(5) as u8);
                Some(Edit::Restyle)
            }
            3 if count < 10 => Some(Edit::Add),
            4 if count > 2 => Some(Edit::Remove(at)),
            5 => {
                width = 40 + 10 * next(5) as i32;
                None
            }
            6 => {
                job.start(root, space(width + 7), Solver::Block).unwrap();
                let mut budget = Budget::new(16);
                let _ = job.step(&mut budget);
                job.cancel();
                None
            }
            7 => {
                let px = |v: f32| LengthValue::Px(v);
                let auto = LengthValue::Auto;
                Some(Edit::Limits(match next(4) {
                    0 => [px(60.), auto, auto],
                    1 => [auto, px(12.), auto],
                    2 => [auto, auto, px(30.)],
                    _ => [auto, auto, auto],
                }))
            }
            8 => Some(Edit::Margin(at, -10. * next(3) as f32)),
            9 => Some(Edit::Float(at)),
            _ => continue,
        };
        kinds[kind] += 1;
        if let Some(edit) = edit {
            let shared = edited_blocks.clone();
            let applied = edit.clone();
            assert_eq!(
                job.write(move |tree| apply(tree, clamped, &mut shared.borrow_mut(), &applied)),
                WriteDisposition::Applied
            );
            log.push(edit);
        }
        let (id, _) = lay_out(&mut job, root, width);
        let edited = canonicalize_fragment_tree(job.arena(), id);
        let fresh = {
            let Built {
                mut tree,
                mut blocks,
                ..
            } = build(6);
            // One turn an edit, as the job applies each write.
            for edit in &log {
                tree.begin_turn();
                apply(&mut tree, clamped, &mut blocks, edit);
            }
            let registry = clamp_registry(clamped, Rc::new(Cell::new(lines.get())), false);
            let mut job = LayoutJob::new(1, 1, tree, registry);
            let (id, _) = lay_out(&mut job, root, width);
            canonicalize_fragment_tree(job.arena(), id)
        };
        assert_eq!(edited, fresh, "after edit kind {kind}");
    }
    assert!(
        kinds.iter().all(|&n| n > 0),
        "each kind of edit ran: {kinds:?}"
    );
}

/// Polls a job to its end with `units` of budget a poll; the polls taken.
fn polls_to_end(job: &mut LayoutJob, root: NodeKey, width: i32, units: u32) -> Result<u32, String> {
    job.start(root, space(width), Solver::Block)
        .map_err(|e| format!("{e:?}"))?;
    let mut polls = 0;
    loop {
        polls += 1;
        let mut budget = Budget::new(units);
        match job.step(&mut budget) {
            Poll::Done(_) => return Ok(polls),
            Poll::Refused(error) => return Err(format!("{error:?}")),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let shaped = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(shaped)).unwrap();
                }
            }
        }
    }
}

/// A clamp over blocks nested 100,000 deep, laid out on a 4 MiB stack: the
/// search keeps its own stack, and the line two levels down is refused by
/// name, never a crash.
#[test]
fn a_deeply_nested_clamp_is_refused_without_reaching_the_native_stack() {
    let outcome = std::thread::Builder::new()
        .stack_size(4 << 20)
        .spawn(|| {
            let mut tree = SimpleTree::default();
            let root = tree.insert(None, block());
            let clamped = tree.insert(Some(root), block());
            let mut parent = clamped;
            for _ in 0..100_000 {
                parent = tree.insert(Some(parent), block());
            }
            tree.set_text(parent, format!("{WORDS} {WORDS} {WORDS}"));
            let registry = clamp_registry(clamped, Rc::new(Cell::new(1)), false);
            let mut job = LayoutJob::new(1, 1, tree, registry);
            let result = polls_to_end(&mut job, root, 60, 4096);
            std::mem::forget(job);
            result
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(
        outcome.unwrap_err(),
        r#"UnlinkedSolver("line-clamp-nested-path")"#
    );
}

/// Twenty thousand lines under one clamp, polled with one unit of budget:
/// the search reads at most 64 lines a unit, so it takes a poll for each
/// batch, and the layout ends with the clamp applied.
#[test]
fn a_long_clamped_run_is_searched_a_batch_a_poll() {
    let polls = |units| {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        let clamped = tree.insert(Some(root), block());
        tree.set_text(clamped, "aa ".repeat(20_000));
        let registry = clamp_registry(clamped, Rc::new(Cell::new(3)), false);
        let mut job = LayoutJob::new(1, 1, tree, registry);
        polls_to_end(&mut job, root, 20, units).unwrap()
    };
    let (one, many) = (polls(1), polls(1 << 20));
    // The search alone needs 20,000 / 64 units beyond what the wide polls
    // spend in one.
    assert!(one > many + 20_000 / 64, "{one} polls against {many}");
}

/// The shape where a size given below the clamped box's child could be read
/// from a stale fragment: a wrapper holding a two-line block, then a
/// three-line block pulled up by a negative margin, with the clamp changed
/// from two lines to four. The clamp line lies two blocks down, so both the
/// fresh layout and the edited one are refused by name.
#[test]
fn a_clamp_below_a_wrapper_is_refused_fresh_and_after_an_edit() {
    let build = || {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        let clamped = tree.insert(Some(root), block());
        let wrapper = tree.insert(Some(clamped), block());
        let first = tree.insert(Some(wrapper), block());
        tree.set_text(first, "aa bb cc dd".into());
        let second = tree.insert(
            Some(wrapper),
            BoxStyle {
                margin: [
                    LengthValue::Px(-20.),
                    LengthValue::Px(0.),
                    LengthValue::Px(0.),
                    LengthValue::Px(0.),
                ],
                ..block()
            },
        );
        tree.set_text(second, "aa bb cc dd ee ff".into());
        (tree, root, clamped)
    };
    let refused = r#"UnlinkedSolver("line-clamp-nested-path")"#;
    for lines in [2, 4] {
        let (tree, root, clamped) = build();
        let mut job = LayoutJob::new(
            1,
            1,
            tree,
            clamp_registry(clamped, Rc::new(Cell::new(lines)), false),
        );
        assert_eq!(
            polls_to_end(&mut job, root, 25, 64).unwrap_err(),
            refused,
            "{lines} fresh"
        );
    }
    let (tree, root, clamped) = build();
    let lines = Rc::new(Cell::new(2));
    let mut job = LayoutJob::new(1, 1, tree, clamp_registry(clamped, lines.clone(), false));
    assert_eq!(polls_to_end(&mut job, root, 25, 64).unwrap_err(), refused);
    lines.set(4);
    assert_eq!(
        job.write(move |tree| tree.touch(clamped)),
        WriteDisposition::Applied
    );
    assert_eq!(
        polls_to_end(&mut job, root, 25, 64).unwrap_err(),
        refused,
        "edited"
    );
}

/// Polls a started job to its end with `units` a poll: the polls, the
/// slowest poll and the root's height.
fn poll_out(job: &mut LayoutJob, units: u32) -> (u64, std::time::Duration, LayoutUnit) {
    let mut slowest = std::time::Duration::ZERO;
    let mut polls = 0u64;
    loop {
        polls += 1;
        let begun = std::time::Instant::now();
        let poll = job.step(&mut Budget::new(units));
        slowest = slowest.max(begun.elapsed());
        match poll {
            Poll::Done(accepted) => {
                return (polls, slowest, job.arena().get(accepted.root).size.height)
            }
            Poll::Refused(error) => panic!("{error:?}"),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let shaped = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(shaped)).unwrap();
                }
            }
        }
    }
}

/// A million lines under one clamp, polled with a budget of 64 units. The
/// clamp's search reads at most 64 batches of 64 lines a poll, so it adds
/// polls, and the clamped pass's slowest poll is no slower than laying the
/// same paragraph out again unclamped once its shaping is cached (the
/// paragraph's own preparation takes one poll in both). Run with `cargo test
/// -p exact-layout-block --test features million -- --ignored --nocapture`.
#[test]
#[ignore = "lays out a million lines"]
fn a_million_clamped_lines_are_searched_within_each_poll() {
    let tree = |clamp: bool| {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        let clamped = tree.insert(Some(root), block());
        tree.set_text(clamped, "aa ".repeat(1_000_000));
        let registry = if clamp {
            clamp_registry(clamped, Rc::new(Cell::new(3)), false)
        } else {
            registry()
        };
        (LayoutJob::new(1, 1, tree, registry), root)
    };
    let (mut plain, root) = tree(false);
    plain.start(root, space(20), Solver::Block).unwrap();
    let first = poll_out(&mut plain, 64);
    plain.start(root, space(23), Solver::Block).unwrap();
    let again = poll_out(&mut plain, 64);
    let (mut clamped, root) = tree(true);
    clamped.start(root, space(20), Solver::Block).unwrap();
    let (polls, slowest, height) = poll_out(&mut clamped, 64);
    println!(
        "unclamped: {first:?}; again at another width: {again:?}; \
         clamped: {polls} polls, slowest {slowest:?}, height {height:?}"
    );
    assert!(polls > first.0 + 1_000_000 / (64 * 64), "{polls} polls");
    assert!(height < first.2);
    assert!(
        slowest.as_secs_f64() < 1.5 * again.1.as_secs_f64().max(first.1.as_secs_f64()),
        "{slowest:?}"
    );
}
