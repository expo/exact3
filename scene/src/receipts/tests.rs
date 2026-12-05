use super::*;

#[derive(Debug)]
struct OrdinalKey(u32, Option<std::rc::Rc<std::cell::Cell<usize>>>);

impl From<u32> for OrdinalKey {
    fn from(id: u32) -> Self {
        Self(id, None)
    }
}

impl Ord for OrdinalKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        if let Some(work) = self.1.as_ref().or(other.1.as_ref()) {
            work.set(work.get() + 1);
        }
        self.0.cmp(&other.0)
    }
}

impl PartialOrd for OrdinalKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for OrdinalKey {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for OrdinalKey {}

#[derive(Debug, Default)]
pub(crate) struct OrdinalProbe {
    legacy: Option<BTreeMap<OrdinalKey, usize>>,
    pub paint_entered: usize,
    pub discard_inline_paint: bool,
    pub work: std::rc::Rc<std::cell::Cell<usize>>,
}

impl OrdinalProbe {
    pub fn ordinal(&self, id: u32) -> Option<usize> {
        if let Some(rows) = &self.legacy {
            Some(rows.get(&OrdinalKey(id, Some(self.work.clone()))).copied().unwrap_or(0))
        } else {
            self.work.set(self.work.get() + 1);
            None
        }
    }
    pub fn put(&mut self, id: u32, ordinal: usize) {
        if let Some(rows) = &mut self.legacy {
            rows.insert(id.into(), ordinal);
        }
    }
    pub fn remove(&mut self, id: u32) {
        if let Some(rows) = &mut self.legacy {
            rows.remove(&id.into());
        }
    }
}

#[test]
fn back_receipt_ordinals_require_constant_probes() {
    use crate::test_dom::TestDom as WebDom;
    use exact_engine_api::host_seams::web_runtime::DomOp as Op;
    use exact_scene_schema::NodeType;
    for seed in [false, true] {
        let counts = [10, 1_000, 10_000].map(|rows| {
            let mut kernel = WebDom::with_monospace();
            let list = rows + 2;
            let detail = rows + 3;
            let field = rows + 4;
            let mut ops: Vec<_> =
                (1..=field).map(|id| Op::CreateView { id, node_type: NodeType::View }).collect();
            ops.extend([
                Op::SetProp { id: 1, prop: PropId::NavigationBack, value: "back".into() },
                Op::SetProp { id: list, prop: PropId::NavigationKey, value: "1".into() },
                Op::SetProp { id: detail, prop: PropId::NavigationKey, value: "2".into() },
                Op::SetChildren { id: list, children: (2..list).collect() },
                Op::SetChildren { id: detail, children: vec![field] },
                Op::SetChildren { id: 1, children: vec![list, detail] },
                Op::AttachRoot { id: 1 },
            ]);
            kernel.commit(&ops).unwrap();
            let visits = [(1, "/".into()), (2, "/detail".into())];
            let mut state = Receipts::new(1, 1);
            state.probe.legacy = seed.then(BTreeMap::new);
            let revision = state
                .publish(
                    &kernel,
                    &Facts { visits: &visits, ..Facts::default() },
                    &BTreeMap::new(),
                    false,
                )
                .unwrap()
                .unwrap();
            assert_eq!(revision.entries.len(), 2);
            state.acknowledge(&Acknowledgement::new(1, revision.header.revision, 1)).unwrap();
            kernel.commit(&[Op::DestroyView { id: detail }]).unwrap();
            let start = std::time::Instant::now();
            state.probe.work.set(0);
            let revision = state
                .publish(
                    &kernel,
                    &Facts { visits: &visits[..1], ..Facts::default() },
                    &BTreeMap::new(),
                    false,
                )
                .unwrap()
                .unwrap();
            assert!(revision.removals.iter().any(|r| r.key == ((1u64 << 32) | u64::from(detail))));
            let work = state.probe.work.get();
            eprintln!("Back receipt ordinals {rows}: {work} probes in {:?}", start.elapsed());
            work
        });
        assert!(counts[0] > 0, "Back must resolve held ordinals");
        assert_eq!(
            counts == [counts[0]; 3] && counts[0] <= 8,
            !seed,
            "Back ordinal probes must stay flat: {counts:?}"
        );
    }
}

#[test]
fn published_slot_paths_agree_with_tree_order_after_generated_edits() {
    use crate::test_dom::TestDom as WebDom;
    use exact_engine_api::host_seams::web_runtime::DomOp as Op;
    use exact_scene_schema::{NodeType, PropId};
    let mut kernel = WebDom::with_monospace();
    let mut state = Receipts::new(1, 1);
    let create = |id| Op::CreateView { id, node_type: NodeType::View };
    let initial = [
        create(1),
        create(2),
        create(3),
        Op::SetChildren { id: 1, children: vec![2, 3] },
        Op::AttachRoot { id: 1 },
    ];
    kernel.commit(&initial).unwrap();
    let publish = |state: &mut Receipts, kernel: &WebDom| {
        state.publish(kernel, &Facts::default(), &BTreeMap::new(), false)
    };
    let accept = |state: &mut Receipts, revision: Revision| {
        state.acknowledge(&Acknowledgement::new(1, revision.header.revision, 1)).unwrap();
    };
    let check = |state: &Receipts, kernel: &WebDom| {
        let mut todo = vec![];
        for (index, root) in state.snapshot.roots.iter().enumerate() {
            todo.push((*root, None, vec![index]));
        }
        let mut seen = 0;
        while let Some((id, parent, path)) = todo.pop() {
            seen += 1;
            let item = &state.snapshot.items[&id];
            let key = kernel.key_of(id).unwrap();
            assert_eq!(item.node.generation, key.generation);
            assert_eq!(state.slots.by_key(key).map(|row| row.id), Some(id));
            assert_eq!(state.parent(id), parent);
            assert_eq!(state.path(id), path);
            for (index, &child) in item.children.iter().enumerate() {
                let mut child_path = path.clone();
                child_path.push(index);
                todo.push((child, Some(id), child_path));
            }
        }
        assert_eq!(seen, state.snapshot.items.len());
    };
    let describe = |state: &Receipts| {
        let mut rows = state
            .snapshot
            .items
            .keys()
            .map(|&id| (id, state.snapshot.items[&id].node.generation, state.path(id)))
            .collect::<Vec<_>>();
        rows.sort_unstable();
        (state.stamp, rows)
    };
    let mut random = 121u64;
    for step in 1..=200 {
        random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
        let a = 4 + ((random >> 32) as u32 % 6) * 2;
        let b = a + 1;
        let parent = 2 + (random >> 45) as u32 % 2;
        for id in [a, b] {
            if kernel.node(id).is_none() {
                kernel.commit(&[create(id)]).unwrap();
            }
        }
        match step % 9 {
            0 | 1 => {
                let children = if (random >> 40) & 1 == 0 { vec![a, b] } else { vec![b, a] };
                kernel.commit(&[Op::SetChildren { id: parent, children }]).unwrap();
            }
            2 => {
                kernel.commit(&[Op::SetChildren { id: parent, children: vec![] }]).unwrap();
            }
            3 => {
                kernel.commit(&[Op::DestroyView { id: a }, create(a)]).unwrap();
            }
            4 => {
                let prior = describe(&state);
                let bad =
                    Op::SetProp { id: 2, prop: PropId::AccessibilityRole, value: "unknown".into() };
                kernel.commit(&[bad]).unwrap();
                assert!(publish(&mut state, &kernel).is_err());
                assert_eq!(describe(&state), prior);
                kernel.commit(&[Op::ClearProp { id: 2, prop: PropId::AccessibilityRole }]).unwrap();
            }
            5 => {
                kernel.reset();
                kernel.commit(&initial).unwrap();
            }
            6 => {
                let prior = describe(&state);
                assert!(kernel
                    .commit(&[
                        Op::SetChildren { id: 2, children: vec![a] },
                        Op::DestroyView { id: 1000 }
                    ])
                    .is_err());
                assert_eq!(describe(&state), prior);
            }
            7 => {
                kernel = kernel.rehydrated();
            }
            _ => {
                let children = kernel.node(2).unwrap().children();
                kernel
                    .commit(&[
                        Op::SetChildren { id: 2, children: vec![] },
                        Op::SetChildren { id: 2, children },
                    ])
                    .unwrap();
            }
        }
        if let Some(revision) = publish(&mut state, &kernel).unwrap() {
            check(&state, &kernel);
            let prior = describe(&state);
            let pending = 1001 + step as u32;
            kernel
                .commit(&[create(pending), Op::SetChildren { id: 2, children: vec![pending] }])
                .unwrap();
            assert!(publish(&mut state, &kernel).unwrap().is_none());
            assert_eq!(describe(&state), prior);
            accept(&mut state, revision);
            let catch_up = publish(&mut state, &kernel).unwrap().unwrap();
            accept(&mut state, catch_up);
        }
        check(&state, &kernel);
    }
}

#[test]
fn unrelated_publication_reuses_inline_subtree_paint() {
    use crate::test_dom::TestDom as WebDom;
    use exact_engine_api::host_seams::web_runtime::DomOp as Op;
    use exact_scene_schema::NodeType;

    for seed in [false, true] {
        let counts = [1, 100, 1_000].map(|runs| {
            let mut kernel = WebDom::with_monospace();
            let mut state = Receipts::new(1, 1);
            state.probe.discard_inline_paint = seed;
            let text = |id| Op::CreateView { id, node_type: NodeType::Text };
            let mut ops = vec![text(1), text(2)];
            ops.extend((4..4 + runs).map(text));
            ops.extend([
                Op::SetChildren { id: 2, children: (4..4 + runs).collect() },
                Op::SetChildren { id: 1, children: vec![2] },
                Op::AttachRoot { id: 1 },
            ]);
            kernel.commit(&ops).unwrap();
            assert!(kernel.node(2).unwrap().is_inline_run());
            let publish = |state: &mut Receipts, kernel: &WebDom| {
                let revision = state
                    .publish(kernel, &Facts::default(), &BTreeMap::new(), false)
                    .unwrap()
                    .unwrap();
                state.acknowledge(&Acknowledgement::new(1, revision.header.revision, 1)).unwrap();
            };
            publish(&mut state, &kernel);
            kernel
                .commit(&[
                    Op::CreateView { id: 3, node_type: NodeType::View },
                    Op::AttachRoot { id: 3 },
                ])
                .unwrap();
            let start = std::time::Instant::now();
            state.probe.paint_entered = 0;
            publish(&mut state, &kernel);
            let entered = state.probe.paint_entered;
            eprintln!(
                "inline paint {runs}, seed {seed}: {entered} nodes entered in {:?}",
                start.elapsed()
            );
            entered
        });
        assert_eq!(counts == [2; 3], !seed, "only the two roots enter the paint walk: {counts:?}");
    }
}

#[test]
fn receipt_storage_scales_with_published_nodes() {
    use crate::test_dom::TestDom as WebDom;
    use exact_engine_api::host_seams::web_runtime::DomOp as Op;
    use exact_scene_schema::NodeType;

    let readings = [1, 10_000].map(|detached| {
        let mut kernel = WebDom::with_monospace();
        let mut state = Receipts::new(1, 1);
        let root = detached + 1;
        let mut ops: Vec<_> = (1..=root)
            .map(|id| Op::CreateView { id, node_type: NodeType::View })
            .collect();
        ops.push(Op::AttachRoot { id: root });
        kernel.commit(&ops).unwrap();
        let publish = |state: &mut Receipts, kernel: &WebDom| {
            let revision = state.publish(kernel, &Facts::default(), &BTreeMap::new(), false)
                .unwrap().unwrap();
            state.acknowledge(&Acknowledgement::new(1, revision.header.revision, 1)).unwrap();
        };
        publish(&mut state, &kernel);
        let first = state.slots.storage();
        kernel.commit(&[Op::DestroyView { id: root }]).unwrap();
        publish(&mut state, &kernel);
        let last = state.slots.storage();
        eprintln!("receipt storage {detached}: {first:?} published, {last:?} removed (rows, capacity, element bytes)");
        (first.0, last.0, last.1)
    });
    assert_eq!(readings, [(1, 0, 0); 2]);
}
