use exact_layout::*;
use exact_layout_grid::GridLineNames;

fn space() -> ConstraintSpace {
    ConstraintSpace::root([Available::MaxContent; 2], EnvRevision(1))
}

fn item(line: GridLine) -> BoxStyle {
    let mut item = BoxStyle {
        display: Display::Block,
        size: [LengthValue::Px(5.), LengthValue::Px(3.)],
        ..BoxStyle::default()
    };
    item.grid_item.placement[0][0] = line;
    item
}

fn make(items: u32, line: GridLine) -> (LayoutSession, NodeKey, NodeKey) {
    let mut tree = SimpleTree::default();
    let mut grid = BoxStyle {
        display: Display::Grid,
        ..BoxStyle::default()
    };
    grid.grid.columns = vec![GridTrackSize::Length(LengthValue::Px(31.)); 2];
    let root = tree.insert(None, grid);
    let target = tree.insert(Some(root), item(line));
    for _ in 1..items {
        tree.insert(Some(root), item(GridLine::Line(1)));
    }
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    exact_layout_grid::register_grid(&mut registry);
    (
        LayoutReleases::default().into_job(1, 1, tree, registry),
        root,
        target,
    )
}

fn layout(job: &mut LayoutJob, root: NodeKey) -> (CanonicalTree, u32) {
    job.start(root, space(), Solver::Grid).unwrap();
    #[allow(unused_mut)]
    let mut questions = 0;
    loop {
        let mut budget = Budget::new(32);
        let poll = job.step(&mut budget);
        #[cfg(debug_assertions)]
        {
            questions += budget.layout_work.child_questions;
        }
        match poll {
            Poll::Done(a) => return (canonicalize_fragment_tree(job.arena(), a.root), questions),
            Poll::Yielded => (),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn editing_a_named_placement_matches_fresh_and_numeric_placement() {
    let (_, lines) = GridLineNames::split_template("[start] 31px [end] 31px").unwrap();
    for items in [8, 64] {
        let start = std::time::Instant::now();
        let (mut job, root, target) = make(items, lines.resolve("start").unwrap());
        let (before, cold) = layout(&mut job, root);
        let (_, cached) = layout(&mut job, root);
        let new_line = lines.resolve("end").unwrap();
        assert_eq!(
            job.write(move |t| t.set_style(target, item(new_line))),
            WriteDisposition::Applied
        );
        let (edited, questions) = layout(&mut job, root);

        let (mut fresh, fresh_root, fresh_target) = make(items, GridLine::Line(1));
        assert_eq!(
            fresh.write(move |t| t.set_style(fresh_target, item(GridLine::Line(2)))),
            WriteDisposition::Applied
        );
        let (numeric, numeric_questions) = layout(&mut fresh, fresh_root);
        assert_ne!(before, edited);
        assert_eq!(edited, numeric);
        // Lowering adds no layout questions to the equivalent numeric input.
        assert_eq!(questions, numeric_questions);
        assert_eq!(cached, 0);
        #[cfg(debug_assertions)]
        {
            // One child question per item in this fixed-column grid.
            let within_bound = |questions| questions <= items;
            assert!(within_bound(cold) && within_bound(questions));
            assert_eq!(job.write(move |t| t.touch(root)), WriteDisposition::Applied);
            let (_, repeated) = layout(&mut job, root);
            assert!(!within_bound(questions + repeated));
        }
        println!("{items} items: {cold} cold child questions, {cached} cached, {questions} on edit; {:?}", start.elapsed());
    }
}
