//! W1 cache-hit, rollback, and default-deny refusal tests for plain single-style
//! `Rc<PreparedCore>` caching in `layout/block/src/inline.rs` (`LLP 1186.004` S3).
#![forbid(unsafe_code)]
mod common;
use common::*;
use exact_layout::*;

fn run_counting_shapes(
    job: &mut LayoutJob,
    root: NodeKey,
    width: i32,
    budget_units: u32,
) -> (AcceptedLayout, usize, usize) {
    let mut shaper = DeterministicShaper::default();
    job.start(root, space(width), Solver::Block).unwrap();
    let mut batches = 0usize;
    let mut polls = 0usize;
    loop {
        let mut budget = Budget::new(budget_units);
        polls += 1;
        match job.step(&mut budget) {
            Poll::Yielded => continue,
            Poll::NeedsShaping(batch) => {
                batches += 1;
                for (ticket, input) in batch.requests {
                    let run = shaper.shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
            Poll::Done(accepted) => return (accepted, batches, polls),
            Poll::Refused(reason) => panic!("layout refused: {reason:?}"),
        }
    }
}

fn snapshot(job: &LayoutJob, id: FragmentId) -> (LayoutSize, Vec<LineRecord>) {
    let frag = job.arena().get(id);
    let lines = frag
        .lines
        .map(|lines| job.arena().with_lines(lines, |ls| ls.to_vec()))
        .unwrap_or_default();
    (frag.size, lines)
}

#[test]
fn plain_single_style_resize_hits_prepared_core_cache_and_matches_fresh_layout() {
    let text = "The quick brown fox jumps over the lazy dog near the quiet river bank.";
    let build_tree = |indent_pct: Option<f32>| {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        tree.set_text(root, text.into());
        let mut style = TextStyle::default();
        if let Some(pct) = indent_pct {
            style.properties_mut().indent.amount = LengthValue::Percent(pct);
        }
        tree.set_text_style(root, style);
        (tree, root)
    };

    for indent_pct in [None, Some(0.1)] {
        let (tree, root) = build_tree(indent_pct);
        let mut job = session(tree);
        let (first, batches_first, polls_first) = run_counting_shapes(&mut job, root, 400, 1);
        assert_eq!(
            batches_first, 1,
            "first layout must prepare and request shaping once"
        );
        let (fresh_tree, fresh_root) = build_tree(indent_pct);
        let mut fresh_job = session(fresh_tree);
        let (fresh_first, _, _) = run_counting_shapes(&mut fresh_job, fresh_root, 400, 1);
        assert_eq!(
            snapshot(&job, first.root),
            snapshot(&fresh_job, fresh_first.root)
        );

        // Resizes across widths hit Rc<PreparedCore> cache with ZERO shaping
        // batches, far fewer polls than fresh preparation, and match fresh
        // layout bit-for-bit (including % text-indent).
        for width in [280, 180, 320, 480] {
            let (resized, batches, polls_cached) = run_counting_shapes(&mut job, root, width, 1);
            assert_eq!(
                batches, 0,
                "resize to {width}px (indent={indent_pct:?}) must hit Rc<PreparedCore> cache without shaping"
            );
            let (fresh_tree, fresh_root) = build_tree(indent_pct);
            let mut fresh_job = session(fresh_tree);
            let (fresh, _, polls_fresh) = run_counting_shapes(&mut fresh_job, fresh_root, width, 1);
            assert!(
                polls_cached < polls_fresh,
                "cached resize at {width}px must bypass Preparation ({polls_cached} vs fresh {polls_fresh}, first {polls_first})"
            );
            assert_eq!(
                snapshot(&job, resized.root),
                snapshot(&fresh_job, fresh.root),
                "cached resize at {width}px (indent={indent_pct:?}) must match fresh layout bit-for-bit"
            );
        }
    }

    // Rolled-back text mutation under Budget::new(1) restores exact geometry
    // and hits the original cached PreparedCore cleanly.
    let (tree, root) = build_tree(None);
    let mut job = session(tree);
    let (before, b0, _) = run_counting_shapes(&mut job, root, 240, 1);
    assert_eq!(b0, 1);
    let before_snap = snapshot(&job, before.root);

    job.begin_txn();
    job.txn_set_text(root, "Edited shorter text.".into());
    while job.rollback_txn(&mut Budget::new(1)).is_none() {}
    let (restored, b_rb, _) = run_counting_shapes(&mut job, root, 240, 1);
    assert_eq!(
        b_rb, 0,
        "rolled-back text must re-hit original PreparedCore cache"
    );
    assert_eq!(
        snapshot(&job, restored.root),
        before_snap,
        "rollback under Budget::new(1) must match pre-edit layout bit-for-bit"
    );

    // Committed text mutation misses cache and produces fresh geometry.
    job.begin_txn();
    job.txn_set_text(root, "Edited shorter text.".into());
    while !job.commit_txn(&mut Budget::new(1)) {}
    let (edited, b1, _) = run_counting_shapes(&mut job, root, 240, 1);
    assert_eq!(b1, 1, "committed text edit must miss cache and shape fresh");
    let edited_snap = snapshot(&job, edited.root);
    assert_ne!(before_snap, edited_snap);

    // Resizing after the committed edit hits the new cached PreparedCore.
    let (edited_narrow, b2, _) = run_counting_shapes(&mut job, root, 120, 1);
    assert_eq!(b2, 0, "resize after edit hits newly cached PreparedCore");
    let mut fresh_edited_tree = SimpleTree::default();
    let fresh_edited_root = fresh_edited_tree.insert(None, block());
    fresh_edited_tree.set_text(fresh_edited_root, "Edited shorter text.".into());
    let mut fresh_edited_job = session(fresh_edited_tree);
    let (fresh_edited, _, _) =
        run_counting_shapes(&mut fresh_edited_job, fresh_edited_root, 120, 1);
    assert_eq!(
        snapshot(&job, edited_narrow.root),
        snapshot(&fresh_edited_job, fresh_edited.root),
    );
}

#[test]
fn default_deny_excludes_inline_boxes_floats_positioned_and_atomics_from_cache() {
    // 1. Inline box with % padding (width-dependent edge in Paragraph::collect).
    let build_inline_box = || {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        let mut span = BoxStyle::default();
        span.display = Display::Inline;
        span.padding[3] = LengthValue::Percent(0.15);
        span.padding[1] = LengthValue::Percent(0.15);
        let child = tree.insert(Some(root), span);
        tree.set_text(child, "inline box with percentage padding".into());
        (tree, root)
    };
    let (tree, root) = build_inline_box();
    let mut job = session(tree);
    let (wide, _, _) = run_counting_shapes(&mut job, root, 400, 1);
    let (narrow, _, _) = run_counting_shapes(&mut job, root, 200, 1);
    let (fresh_tree, fresh_root) = build_inline_box();
    let mut fresh_job = session(fresh_tree);
    let (fresh_narrow, _, _) = run_counting_shapes(&mut fresh_job, fresh_root, 200, 1);
    assert_ne!(
        snapshot(&job, wide.root),
        snapshot(&job, narrow.root),
        "% inline padding must recompute on resize"
    );
    assert_eq!(
        snapshot(&job, narrow.root),
        snapshot(&fresh_job, fresh_narrow.root),
        "inline box with % padding must never hit stale cache"
    );

    // 2. Float inside inline run.
    let build_float = || {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        let mut fl = sized(60., 40.);
        fl.float = FloatSide::Left;
        tree.insert(Some(root), fl);
        let mut span = BoxStyle::default();
        span.display = Display::Inline;
        let t = tree.insert(Some(root), span);
        tree.set_text(t, "text wrapping beside a left float across widths".into());
        (tree, root)
    };
    let (tree, root) = build_float();
    let mut job = session(tree);
    let _ = run_counting_shapes(&mut job, root, 320, 1);
    let (narrow, _, _) = run_counting_shapes(&mut job, root, 160, 1);
    let (fresh_tree, fresh_root) = build_float();
    let mut fresh_job = session(fresh_tree);
    let (fresh_narrow, _, _) = run_counting_shapes(&mut fresh_job, fresh_root, 160, 1);
    assert_eq!(
        snapshot(&job, narrow.root),
        snapshot(&fresh_job, fresh_narrow.root),
        "inline run with float must match fresh layout"
    );

    // 3. Positioned box inside inline run.
    let build_positioned = || {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        tree.set_text(root, "before positioned ".into());
        let mut abs = sized(30., 20.);
        abs.position = Position::Absolute;
        tree.insert(Some(root), abs);
        (tree, root)
    };
    let (tree, root) = build_positioned();
    let mut job = session(tree);
    let _ = run_counting_shapes(&mut job, root, 320, 1);
    let (narrow, _, _) = run_counting_shapes(&mut job, root, 120, 1);
    let (fresh_tree, fresh_root) = build_positioned();
    let mut fresh_job = session(fresh_tree);
    let (fresh_narrow, _, _) = run_counting_shapes(&mut fresh_job, fresh_root, 120, 1);
    assert_eq!(
        snapshot(&job, narrow.root),
        snapshot(&fresh_job, fresh_narrow.root),
        "inline run with positioned box must match fresh layout"
    );

    // 4. Atomic inline child (inline-block).
    let build_atomic = || {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        tree.set_text(root, "text before ".into());
        let mut ib = sized(50., 20.);
        ib.display = Display::InlineBlock;
        tree.insert(Some(root), ib);
        (tree, root)
    };
    let (tree, root) = build_atomic();
    let mut job = session(tree);
    let _ = run_counting_shapes(&mut job, root, 320, 1);
    let (narrow, _, _) = run_counting_shapes(&mut job, root, 140, 1);
    let (fresh_tree, fresh_root) = build_atomic();
    let mut fresh_job = session(fresh_tree);
    let (fresh_narrow, _, _) = run_counting_shapes(&mut fresh_job, fresh_root, 140, 1);
    assert_eq!(
        snapshot(&job, narrow.root),
        snapshot(&fresh_job, fresh_narrow.root),
        "inline run with atomic inline-block must match fresh layout"
    );
}
