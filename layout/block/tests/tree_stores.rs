use exact_layout::*;
#[path = "../../api/tests/support/pair.rs"]
mod pair;
use pair::Pair;

fn layout<T: LayoutTree>(tree: T, root: NodeKey, solver: Solver) -> (Vec<u8>, u32) {
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    exact_layout_flex::register_flex(&mut registry);
    exact_layout_grid::register_grid(&mut registry);
    let releases = LayoutReleases::default();
    let mut job = releases.job(1, 0, tree, registry);
    job.start(root, ConstraintSpace::default(), solver).unwrap();
    let mut charged = 0;
    loop {
        let mut budget = Budget::new(7);
        let result = job.step(&mut budget);
        charged += budget.spent;
        match result {
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let run = DeterministicShaper { em: 8. }.shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
            Poll::Done(answer) => {
                return (
                    canonicalize_fragment_tree(job.arena(), answer.root).to_bytes(),
                    charged,
                )
            }
            Poll::Refused(reason) => panic!("{reason:?}"),
        }
    }
}

#[test]
fn the_same_block_flex_and_grid_documents_have_identical_fragments_and_charges() {
    let (mut bytes, mut charged) = (0, 0);
    let shared = format!("unused prefix{}x", " ".repeat(16_384));
    let long_slice = &shared["unused prefix".len()..];
    for (display, solver) in [
        (Display::Block, Solver::Block),
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
    ] {
        for text in ["", "x", "wrap this paragraph across lines", long_slice] {
            let styles = [
                BoxStyle {
                    display,
                    size: [LengthValue::Px(48.), LengthValue::Auto],
                    ..Default::default()
                },
                BoxStyle {
                    display: Display::Block,
                    ..Default::default()
                },
            ];
            let mut tree = SimpleTree::default();
            let root = tree.insert(None, styles[0].clone());
            let child = tree.insert(Some(root), styles[1].clone());
            tree.set_text(child, text.into());
            let changed_source = format!("{text}!");
            let other = |source| Pair::new([root, child], styles.clone(), source, tree.turn());
            assert!(std::ptr::eq(other(text).text(child), text));
            let actual = layout(other(text), root, solver);
            bytes += actual.0.len();
            charged += actual.1;
            let changed = layout(other(&changed_source), root, solver);
            assert_eq!(actual, layout(tree, root, solver));
            assert_ne!(actual.0, changed.0);
        }
    }
    println!("twelve documents: {bytes} canonical bytes and {charged} charged units per store");
}

fn chain_styles(n: u32) -> (Vec<NodeKey>, Vec<BoxStyle>) {
    let keys = (0..n)
        .map(|index| NodeKey {
            index,
            generation: 0,
        })
        .collect();
    let styles = vec![
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        };
        n as usize
    ];
    (keys, styles)
}

#[test]
fn immutable_store_visits_are_linear_across_nested_layout_questions() {
    let mut readings = Vec::new();
    for n in [16, 64, 256] {
        let (keys, styles) = chain_styles(n);
        let root = keys[0];
        let store = Pair::chain(keys, styles, "", Epoch(1));
        let reads = store.reads.clone();
        let (_, charged) = layout(store, root, Solver::Block);
        readings.push((n, reads.get(), charged));
    }
    println!("store reads and charged units {readings:?}");
    assert!(
        readings
            .iter()
            .all(|&(n, reads, _)| (n as usize..=8 * n as usize).contains(&reads)),
        "{readings:?}"
    );
}

#[test]
fn immutable_store_supplies_a_measured_leaf_and_rejects_an_unsupported_descendant() {
    let (keys, mut styles) = chain_styles(2);
    let (root, child) = (keys[0], keys[1]);
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    registry.register_measured_leaves();
    let mut store = Pair::chain(keys.clone(), styles.clone(), "", Epoch(1));
    let size = [LayoutUnit::from_raw(1024), LayoutUnit::from_raw(448)];
    store.leaf = Some(std::rc::Rc::new(LeafMetrics::fixed(size)));
    let releases = LayoutReleases::default();
    let mut job = releases.job(1, 1, store, registry);
    job.start(child, ConstraintSpace::default(), Solver::Block)
        .unwrap();
    loop {
        match job.step(&mut Budget::new(4)) {
            Poll::Yielded => (),
            Poll::Done(answer) => {
                assert_eq!(
                    job.arena().get(answer.root).size,
                    LayoutSize {
                        width: size[0],
                        height: size[1]
                    }
                );
                break;
            }
            other => panic!("expected the posted measurement, got {other:?}"),
        }
    }
    styles[1].size[0] = LengthValue::Keyword(SizeKeyword::Content);
    let store = Pair::chain(keys, styles, "", Epoch(1));
    let releases = LayoutReleases::default();
    let mut job = releases.job(
        1,
        1,
        store,
        SolverRegistry::new(exact_layout_block::block_factory),
    );
    assert_eq!(
        job.start(root, ConstraintSpace::default(), Solver::Block),
        Err(LayoutRefusal::UnlinkedSolver("content"))
    );
    assert_eq!(job.accepted_root(), None);
}
