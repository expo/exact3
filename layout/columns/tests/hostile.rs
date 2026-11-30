//! Hostile trees and records: none panics, overflows the stack, or leaves
//! the session holding what it no longer needs.
use exact_layout::*;
use std::num::NonZeroU16;

fn block(height: Option<f32>) -> BoxStyle {
    BoxStyle {
        display: Display::Block,
        size: [
            LengthValue::Auto,
            height.map_or(LengthValue::Auto, LengthValue::Px),
        ],
        ..BoxStyle::default()
    }
}

fn container(count: u16, height: Option<f32>, fill: ColumnFill) -> BoxStyle {
    let mut style = BoxStyle {
        display: Display::Block,
        size: [
            LengthValue::Px(600.),
            height.map_or(LengthValue::Auto, LengthValue::Px),
        ],
        ..BoxStyle::default()
    };
    let columns = style.column_style_mut();
    columns.count = NonZeroU16::new(count);
    columns.fill = fill;
    columns.gap = LengthValue::Px(0.);
    style
}

fn registry() -> SolverRegistry {
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    exact_layout_block::register_block(&mut registry);
    exact_layout_columns::register_columns(&mut registry);
    registry
}

/// Lays out to completion: the root or the refusal, and the column cuts.
fn run(job: &mut LayoutJob, root: NodeKey) -> (Result<FragmentId, LayoutRefusal>, u32) {
    let space = ConstraintSpace::root(
        [
            Available::Definite(LayoutUnit::from_raw(600 * 64)),
            Available::MaxContent,
        ],
        EnvRevision(0),
    );
    job.start(root, space, Solver::Block).unwrap();
    let mut cuts = 0;
    loop {
        let mut budget = Budget::new(64);
        let poll = job.step(&mut budget);
        #[cfg(debug_assertions)]
        {
            cuts += budget.layout_work.column_answers;
        }
        match poll {
            Poll::Done(layout) => return (Ok(layout.root), cuts),
            Poll::Refused(reason) => return (Err(reason), cuts),
            Poll::Yielded => (),
            Poll::NeedsShaping(_) => panic!("no text here"),
        }
    }
}

const STACK: usize = 256 << 10;

/// A chain 1,000 boxes deep in one column, laid out on a 256 KiB stack:
/// the cut refuses past its depth by name instead of recursing.
#[test]
fn a_deep_chain_is_refused_by_name_on_a_small_stack() {
    deep_chain(1_000);
}

/// The same chain 100,000 boxes deep (block flow alone needs no more
/// stack).
#[test]
#[ignore = "hourly: a chain 100,000 boxes deep"]
fn a_chain_100_000_deep_is_refused_by_name_on_a_small_stack() {
    deep_chain(100_000);
}

fn deep_chain(depth: usize) {
    let outcome = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let mut tree = SimpleTree::default();
            let root = tree.insert(None, container(2, Some(100.), ColumnFill::Auto));
            let mut parent = root;
            for _ in 0..depth {
                parent = tree.insert(Some(parent), block(None));
            }
            tree.insert(Some(parent), block(Some(10.)));
            let mut job = LayoutJob::new(1, 1, tree, registry());
            run(&mut job, root).0.map(|_| ())
        })
        .unwrap()
        .join()
        .expect("no stack overflow or panic");
    assert_eq!(
        outcome,
        Err(LayoutRefusal::UnsupportedFragmentation(
            "boxes nested deeper than a cut visits"
        ))
    );
}

fn sequential(children: usize) -> (SimpleTree, NodeKey, Vec<NodeKey>) {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, container(4, Some(20.), ColumnFill::Auto));
    let kids = (0..children)
        .map(|_| tree.insert(Some(root), block(Some(20.))))
        .collect();
    (tree, root, kids)
}

/// A record from another arena, one naming another node's content, one
/// for another container, and one whose continuations are truncated: each
/// is refused whole or ignored, and the layout equals a fresh one.
#[test]
fn foreign_stale_and_truncated_records_change_nothing() {
    let (tree, root, _) = sequential(8);
    let mut first = LayoutJob::new(1, 1, tree, registry());
    run(&mut first, root).0.unwrap();
    let record = (*first.arena().column_record(root).expect("a record")).clone();

    let (tree, root2, kids) = sequential(8);
    let mut second = LayoutJob::new(1, 1, tree, registry());
    // Another arena's ids: this arena holds none of them yet.
    assert!(!second
        .arena()
        .set_column_record(root2, Some(record.clone())));
    let fresh = run(&mut second, root2).0.unwrap();
    let fresh = canonicalize_fragment_tree(second.arena(), fresh);
    // Now the ids exist in this arena, but name other nodes' fragments.
    let mut wrong = (*second.arena().column_record(root2).unwrap()).clone();
    wrong.content = wrong.columns[0].pieces[0].fragment;
    assert!(!second.arena().set_column_record(root2, Some(wrong)));
    let mut elsewhere = (*second.arena().column_record(root2).unwrap()).clone();
    elsewhere.node = kids[0];
    assert!(!second.arena().set_column_record(root2, Some(elsewhere)));
    // Truncated continuations: installed, then never trusted.
    let mut truncated = (*second.arena().column_record(root2).unwrap()).clone();
    for column in &mut truncated.columns {
        if let Some(bytes) = &mut column.next {
            bytes.truncate(bytes.len() - 3);
        }
    }
    assert!(second.arena().set_column_record(root2, Some(truncated)));
    assert_eq!(
        second.write(move |t| {
            let mut style = t.style(kids[7]).clone();
            style.size[1] = LengthValue::Px(20.);
            t.set_style(kids[7], style);
        }),
        WriteDisposition::Applied
    );
    let (again, cuts) = run(&mut second, root2);
    let again = canonicalize_fragment_tree(second.arena(), again.unwrap());
    assert_eq!(again.fragments.len(), fresh.fragments.len());
    if cfg!(debug_assertions) {
        assert_eq!(cuts, 8, "every column is cut again");
    }
}

/// A container mounted, laid out and removed 100 times: its record goes
/// with it, so what the session retains does not grow.
#[test]
fn a_removed_container_leaves_no_record_behind() {
    mount_and_remove(100);
}

/// The same over 10,000 rounds.
#[test]
#[ignore = "hourly: 10,000 mount and remove rounds"]
fn a_container_removed_10_000_times_leaves_no_record_behind() {
    mount_and_remove(10_000);
}

/// Samples what the session retains at five evenly spaced rounds.
fn mount_and_remove(rounds: usize) {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, block(None));
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let mut retained = Vec::new();
    for round in 0..rounds {
        let (tx, rx) = std::sync::mpsc::channel();
        assert_eq!(
            job.write(move |t| {
                let node = t.insert(Some(root), container(3, Some(20.), ColumnFill::Auto));
                for _ in 0..6 {
                    t.insert(Some(node), block(Some(20.)));
                }
                tx.send(node).unwrap();
            }),
            WriteDisposition::Applied
        );
        let node = rx.recv().unwrap();
        run(&mut job, root).0.unwrap();
        assert!(job.arena().column_record(node).is_some());
        assert_eq!(
            job.write(move |t| t.remove(node)),
            WriteDisposition::Applied
        );
        assert!(job.arena().column_record(node).is_none(), "round {round}");
        run(&mut job, root).0.unwrap();
        while job.drain_releases(1 << 20) > 0 {}
        if round % (rounds / 4) == 0 || round == rounds - 1 {
            retained.push((round, job.arena().fragment_count()));
        }
    }
    println!("fragments retained (round, count): {retained:?}");
    assert_eq!(retained.len(), 5, "{retained:?}");
    assert!(
        retained.windows(2).all(|w| w[1].1 <= w[0].1),
        "{retained:?}"
    );
}

/// A container that stops establishing columns drops its record.
#[test]
fn a_container_that_stops_establishing_columns_drops_its_record() {
    let (tree, root, _) = sequential(8);
    let mut job = LayoutJob::new(1, 1, tree, registry());
    run(&mut job, root).0.unwrap();
    assert!(job.arena().column_record(root).is_some());
    assert_eq!(
        job.write(move |t| {
            let mut style = t.style(root).clone();
            style.columns = None;
            t.set_style(root, style);
        }),
        WriteDisposition::Applied
    );
    assert!(job.arena().column_record(root).is_none());
}

/// Balancing many columns: every probe cut is a charged step, counted, and
/// the search ends with a fit or a refusal by name.
#[test]
fn a_balance_of_many_columns_is_charged_cut_by_cut() {
    balance([16, 128]);
}

/// The same over thousands of columns.
#[test]
#[ignore = "hourly: balancing 256 and 2,048 columns"]
fn a_balance_of_thousands_of_columns_is_charged_cut_by_cut() {
    balance([256, 2048]);
}

fn balance(counts: [u16; 2]) {
    for count in counts {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, container(count, None, ColumnFill::Balance));
        for _ in 0..count {
            tree.insert(Some(root), block(Some(9.)));
        }
        let mut job = LayoutJob::new(1, 1, tree, registry());
        let (outcome, cuts) = run(&mut job, root);
        println!(
            "{count} columns: {:?}, {cuts} cuts",
            outcome.as_ref().map(|_| ())
        );
        let height = outcome.map(|id| job.arena().get(id).size.height);
        assert_eq!(height, Ok(LayoutUnit::from_raw(9 * 64)));
        if cfg!(debug_assertions) {
            // One run cut, one probe of `count` columns, `count` published.
            assert!(cuts <= 2 * u32::from(count) + 2, "{cuts}");
        }
    }
}

/// A multi-column container whose only content is its own text is refused
/// by name, not published empty.
#[test]
fn a_container_with_only_its_own_text_is_refused() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, container(2, None, ColumnFill::Balance));
    tree.set_text(root, "hello world".into());
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let space = ConstraintSpace::root(
        [
            Available::Definite(LayoutUnit::from_raw(600 * 64)),
            Available::MaxContent,
        ],
        EnvRevision(0),
    );
    job.start(root, space, Solver::Block).unwrap();
    let outcome = loop {
        match job.step(&mut Budget::new(64)) {
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let shaped = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(shaped)).unwrap();
                }
            }
            Poll::Done(_) => break Ok(()),
            Poll::Refused(reason) => break Err(reason),
        }
    };
    assert_eq!(
        outcome,
        Err(LayoutRefusal::UnsupportedFragmentation(
            "the multi-column container's own text"
        ))
    );
}

/// B7: a tall first child, a second lifted by a negative margin to end
/// before the first does, and a third: the column that starts inside the
/// first child still holds its piece. Pieces of the first child: 2.
#[test]
fn an_earlier_sibling_that_reaches_a_column_keeps_its_piece() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, container(4, Some(50.), ColumnFill::Auto));
    let a = tree.insert(Some(root), block(Some(100.)));
    let mut b = block(Some(10.));
    b.margin[0] = LengthValue::Px(-80.);
    tree.insert(Some(root), b);
    let mut c = block(Some(10.));
    c.margin[0] = LengthValue::Px(50.);
    tree.insert(Some(root), c);
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let id = run(&mut job, root).0.unwrap();
    let pieces = job
        .arena()
        .get(id)
        .children
        .iter()
        .filter(|p| job.arena().get(p.fragment).node == a)
        .count();
    assert_eq!(pieces, 2);
}

/// Automatic insets use the cut that contains the static position. Definite
/// insets are relative to the container and read no column starts.
#[test]
fn a_static_position_uses_the_cut_that_contains_it() {
    for count in [16u16, 128] {
        for automatic in [true, false] {
            let mut tree = SimpleTree::default();
            let mut style = container(count, Some(40.), ColumnFill::Auto);
            style.position = Position::Relative;
            let root = tree.insert(None, style);
            let height = f32::from(count) * 40. - 20.;
            tree.insert(Some(root), block(Some(height)));
            let mut absolute = block(Some(10.));
            absolute.position = Position::Absolute;
            if !automatic {
                absolute.inset[0] = LengthValue::Px(5.);
                absolute.inset[3] = LengthValue::Px(5.);
            }
            let child = tree.insert(Some(root), absolute);
            let mut job = LayoutJob::new(1, 1, tree, registry());
            job.start(root, ConstraintSpace::default(), Solver::Block)
                .unwrap();
            let start = std::time::Instant::now();
            #[cfg(debug_assertions)]
            let mut probes = 0;
            let frame = loop {
                let mut budget = Budget::new(64);
                let result = job.step(&mut budget);
                #[cfg(debug_assertions)]
                {
                    probes += budget.layout_work.column_static_probes;
                }
                match result {
                    Poll::Done(accepted) => break job.arena().get(accepted.root),
                    Poll::Yielded => (),
                    other => panic!("{other:?}"),
                }
            };
            let pos = frame
                .children
                .iter()
                .find(|c| job.arena().get(c.fragment).node == child)
                .unwrap()
                .offset;
            let (x, y) = if automatic {
                (600. - 600. / f64::from(count), 20.)
            } else {
                (5., 5.)
            };
            assert_eq!((pos.x.to_f64(), pos.y.to_f64()), (x, y));
            #[cfg(debug_assertions)]
            {
                let bound = if automatic { count.ilog2() + 1 } else { 0 };
                println!(
                    "{count} columns, automatic {automatic}, {probes} probes, {:?}",
                    start.elapsed()
                );
                assert!(probes <= bound);
                if automatic {
                    let record = job.arena().column_record(root).unwrap();
                    let mut linear = 0;
                    let at = record
                        .columns
                        .iter()
                        .take_while(|r| {
                            linear += 1;
                            r.start.to_f64() < f64::from(height)
                        })
                        .count()
                        - 1;
                    assert_eq!(at + 1, usize::from(count));
                    assert!(linear > bound);
                }
            }
            let _ = start;
        }
    }
}

/// A8: two 25 px blocks in four balanced columns, the second
/// `break-before: avoid`: balancing grows past the avoided break to keep
/// them together, as the pinned browser does (50 px, not 25 px).
#[test]
fn balancing_grows_past_a_broken_avoid_rule() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, container(4, None, ColumnFill::Balance));
    tree.insert(Some(root), block(Some(25.)));
    let mut second = block(Some(25.));
    second.column_style_mut().breaks[0] = ColumnBreak::Avoid;
    tree.insert(Some(root), second);
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let id = run(&mut job, root).0.unwrap();
    assert_eq!(
        job.arena().get(id).size.height,
        LayoutUnit::from_raw(50 * 64)
    );
}

#[test]
fn each_positioned_column_piece_searches_once() {
    for count in [16u16, 128] {
        for positioned in [false, true] {
            let mut t = SimpleTree::default();
            let root = t.insert(None, container(count, Some(40.), ColumnFill::Auto));
            t.insert(Some(root), block(Some((f32::from(count) - 1.) * 40.)));
            let mut container = block(Some(40.));
            container.position = Position::Relative;
            let p = t.insert(Some(root), container);
            let mut child = block(Some(6.));
            if positioned {
                child.position = Position::Absolute;
                child.inset[0] = LengthValue::Px(38.);
                child.inset[3] = LengthValue::Px(2.);
            }
            let c = t.insert(Some(p), child);
            let mut job = LayoutJob::new(1, 1, t, registry());
            let space = ConstraintSpace::root(
                [
                    Available::Definite(LayoutUnit::from_raw(600 * 64)),
                    Available::MaxContent,
                ],
                EnvRevision(0),
            );
            job.start(root, space.clone(), Solver::Block).unwrap();
            let start = std::time::Instant::now();
            #[cfg(debug_assertions)]
            let (mut probes, mut parts) = (0, 0);
            let accepted = loop {
                let mut b = Budget::new(64);
                let poll = job.step(&mut b);
                #[cfg(debug_assertions)]
                {
                    probes += b.layout_work.column_position_probes;
                    parts += b.layout_work.column_position_pieces;
                }
                match poll {
                    Poll::Done(a) => break a.root,
                    Poll::Yielded => (),
                    e => panic!("{e:?}"),
                }
            };
            let root_fragment = job.arena().get(accepted);
            let parent = root_fragment
                .children
                .iter()
                .map(|p| job.arena().get(p.fragment))
                .find(|f| f.node == p)
                .unwrap();
            let sizes = parent
                .children
                .iter()
                .map(|p| job.arena().get(p.fragment))
                .filter(|f| f.node == c)
                .map(|f| f.size.height.to_f64())
                .collect::<Vec<_>>();
            assert_eq!(sizes, if positioned { vec![2., 4.] } else { vec![6.] });
            #[cfg(debug_assertions)]
            {
                let pieces = if positioned { 2 } else { 0 };
                let bound = pieces * (count.ilog2() + 1);
                println!("{count} columns, positioned {positioned}, {parts} pieces, {probes} probes, {:?}",start.elapsed());
                assert!(parts == pieces && probes <= bound);
                if positioned {
                    // A scan through the row for each output reads every prior
                    // cut even though only two positioned pieces changed.
                    let record = job.arena().column_record(root).unwrap();
                    let scanned = record
                        .columns
                        .iter()
                        .filter(|r| r.start.to_f64() <= f64::from(count) * 40.)
                        .count();
                    assert_eq!(scanned, usize::from(count));
                    assert!(scanned as u32 > bound);
                }
            }
            let _ = start;
        }
    }
}

#[test]
fn positioned_continuations_survive_restart_and_refusal() {
    let scene = |align| {
        let mut tree = SimpleTree::default();
        let mut outer = container(3, Some(60.), ColumnFill::Balance);
        outer.align_content = align;
        let root = tree.insert(None, outer);
        tree.insert(Some(root), block(Some(20.)));
        let mut relative = block(Some(82.));
        relative.position = Position::Relative;
        let parent = tree.insert(Some(root), relative);
        let mut abs = block(Some(79.));
        abs.position = Position::Absolute;
        abs.inset[0] = LengthValue::Px(11.);
        abs.inset[3] = LengthValue::Px(3.);
        abs.size[0] = LengthValue::Px(5.);
        let child = tree.insert(Some(parent), abs);
        tree.insert(Some(root), block(Some(15.)));
        (LayoutJob::new(1, 1, tree, registry()), root, child)
    };
    let geometry = |job: &LayoutJob, id, node| {
        let mut pending = vec![(id, LayoutPoint::default())];
        let mut pieces = Vec::new();
        while let Some((id, at)) = pending.pop() {
            let f = job.arena().get(id);
            if f.node == node {
                pieces.push((
                    f.index,
                    at.x.raw(),
                    at.y.raw(),
                    f.size.width.raw(),
                    f.size.height.raw(),
                ));
            }
            for p in f.children.iter() {
                pending.push((
                    p.fragment,
                    LayoutPoint {
                        x: at.x + p.offset.x,
                        y: at.y + p.offset.y,
                    },
                ));
            }
        }
        pieces.sort();
        pieces
    };
    let (mut live, root, child) = scene(AlignContent::Start);
    let first = run(&mut live, root).0.unwrap();
    let start = geometry(&live, first, child);
    assert_eq!(
        live.write(move |tree| {
            let mut s = tree.style(root).clone();
            s.align_content = AlignContent::End;
            tree.set_style(root, s);
        }),
        WriteDisposition::Applied
    );
    live.start(root, ConstraintSpace::default(), Solver::Block)
        .unwrap();
    assert!(matches!(live.step(&mut Budget::new(1)), Poll::Yielded));
    live.cancel();
    assert_eq!(live.accepted_root(), Some(first));
    let settled = run(&mut live, root).0.unwrap();
    let (mut fresh, r, c) = scene(AlignContent::End);
    let cold = run(&mut fresh, r).0.unwrap();
    let end = geometry(&live, settled, child);
    assert_eq!(end.len(), 3);
    assert_ne!(start, end);
    assert_eq!(end, geometry(&fresh, cold, c));
    assert_eq!(
        live.write(move |tree| {
            let mut s = tree.style(child).clone();
            s.padding[3] = LengthValue::Px(2.);
            tree.set_style(child, s);
        }),
        WriteDisposition::Applied
    );
    assert_eq!(
        run(&mut live, root).0,
        Err(LayoutRefusal::UnsupportedFragmentation(
            "positioned contents across a column boundary"
        ))
    );
    assert_eq!(live.accepted_root(), Some(settled));
    assert_eq!(geometry(&live, settled, child), end);
}

/// An empty block supplies its placed origin once, regardless of how many
/// retained column starts precede it.
#[test]
#[ignore = "hourly: static anchors with and without retained columns"]
fn a_static_anchor_uses_its_published_parent() {
    for count in [16u16, 128] {
        for positioned in [false, true] {
            let mut t = SimpleTree::default();
            let mut style = container(count, Some(40.), ColumnFill::Auto);
            style.position = Position::Relative;
            let root = t.insert(None, style);
            t.insert(Some(root), block(Some(f32::from(count - 1) * 40. + 15.)));
            let parent = t.insert(Some(root), block(Some(0.)));
            let mut child = block(Some(0.));
            if positioned {
                child.position = Position::Absolute;
            }
            let child = t.insert(Some(parent), child);
            let mut job = LayoutJob::new(1, 1, t, registry());
            job.start(root, ConstraintSpace::default(), Solver::Block)
                .unwrap();
            let now = std::time::Instant::now();
            let mut charges = 0;
            let id = loop {
                let mut b = Budget::new(64);
                let p = job.step(&mut b);
                #[cfg(debug_assertions)]
                {
                    charges += b.layout_work.column_static_anchors;
                }
                match p {
                    Poll::Done(a) => break a.root,
                    Poll::Yielded => (),
                    e => panic!("{e:?}"),
                }
            };
            let root = job.arena().get(id);
            let p = root
                .children
                .iter()
                .find(|c| job.arena().get(c.fragment).node == parent)
                .unwrap();
            if positioned {
                let abs = root
                    .children
                    .iter()
                    .find(|c| job.arena().get(c.fragment).node == child)
                    .unwrap();
                assert_eq!(abs.offset, p.offset);
            }
            let bound = 2 * u32::from(positioned);
            if cfg!(debug_assertions) {
                assert_eq!(charges, bound);
                if positioned {
                    let scan = root
                        .children
                        .iter()
                        .take_while(|c| job.arena().get(c.fragment).node != parent)
                        .count();
                    assert!(scan as u32 > bound);
                }
            }
            println!(
                "{count} tracks, positioned {positioned}: {charges} anchor operations, {:?}",
                now.elapsed()
            );
        }
    }
}

#[test]
#[ignore = "hourly: leading margin balancing and retained answers"]
fn a_leading_margin_does_not_probe_each_missing_pixel() {
    for distance in [128, 1024] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, container(3, None, ColumnFill::Balance));
        let mut style = block(Some(1.));
        style.margin[0] = LengthValue::Px(distance as f32);
        tree.insert(Some(root), style);
        let mut job = LayoutJob::new(1, 1, tree, registry());
        let now = std::time::Instant::now();
        let (frame, cuts) = run(&mut job, root);
        let frame = job.arena().get(frame.unwrap());
        assert!(frame.size.height.to_f64() > f64::from(distance));
        if cfg!(debug_assertions) {
            // One run, at most three trial cuts and three published cuts, plus the initial height.
            let bound = 8;
            assert!(cuts <= bound, "{cuts}");
            let mut height = (distance + 1) / 3;
            let mut probes = 0;
            while height <= distance {
                height += 1;
                probes += 1;
            }
            assert!(probes > bound);
        }
        println!("{distance}px margin: {cuts} cuts, {:?}", now.elapsed());
    }
}
