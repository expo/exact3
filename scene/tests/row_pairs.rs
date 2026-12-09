//! Row pairs (LLP 1078): with pairing on, a list destroys and builds rows
//! exactly as with it off, and the revision names which removed row root
//! each created one may take its views from. Every pair is checked here by a
//! walk of the consumer's own tables, never by the engine's comparison.
use exact_kernel::{Kernel, NodeKey, NodeType, Offer, Op, PropId};
use exact_scene_images::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
enum RowKind {
    Plain,
    Image,
    Arms,
    Field,
    More(bool),
    ToggleField(bool),
}

struct WindowedList {
    kernel: Kernel,
    list_id: u32,
    next_id: u32,
    batch: u64,
    kind: RowKind,
    pairing: bool,
    window: BTreeMap<usize, (u32, NodeKey, u8)>,
}

impl WindowedList {
    fn new(kind: RowKind, pairing: bool, initial_count: usize) -> Self {
        let mut kernel = Kernel::with_monospace();
        let list_id = 1;
        let mut ops = vec![Op::CreateView { id: list_id, node_type: NodeType::ScrollView }];
        let mut next_id = 2;
        let mut staged = Vec::new();
        let mut children = Vec::new();
        for row_idx in 0..initial_count {
            let (rid, shape_tag) = emit_row(&mut ops, &mut next_id, kind, row_idx);
            children.push(rid);
            staged.push((row_idx, rid, shape_tag));
        }
        ops.push(Op::SetChildren { id: list_id, children });
        ops.push(Op::AttachRoot { id: list_id });
        kernel.apply(list_id, 1, &ops).unwrap();
        let mut window = BTreeMap::new();
        for (row_idx, rid, shape_tag) in staged {
            let key = kernel.node(rid).unwrap().key;
            window.insert(row_idx, (rid, key, shape_tag));
        }
        kernel.compute_layout(list_id, Offer::definite(640., 320.)).unwrap();
        Self { kernel, list_id, next_id, batch: 1, kind, pairing, window }
    }

    fn scroll_to(
        &mut self,
        start: usize,
        len: usize,
    ) -> (exact_kernel::CommitReceipt, Vec<(NodeKey, NodeKey)>) {
        let target: BTreeSet<usize> = (start..start + len).collect();
        let leaving: Vec<(usize, u32, NodeKey, u8)> = self
            .window
            .iter()
            .filter(|(idx, _)| !target.contains(idx))
            .map(|(&idx, &(id, key, tag))| (idx, id, key, tag))
            .collect();
        let mut ops = Vec::new();
        for &(_, id, _, _) in &leaving {
            ops.push(Op::DestroyView { id });
        }
        let mut entering: Vec<(usize, u32, u8)> = Vec::new();
        for &idx in &target {
            if !self.window.contains_key(&idx) {
                let (rid, tag) = emit_row(&mut ops, &mut self.next_id, self.kind, idx);
                entering.push((idx, rid, tag));
            }
        }
        for &(idx, _, _, _) in &leaving {
            self.window.remove(&idx);
        }
        let mut children = Vec::with_capacity(target.len());
        for &idx in &target {
            if let Some(&(id, _, _)) = self.window.get(&idx) {
                children.push(id);
            } else {
                let &(_, rid, _) = entering.iter().find(|(i, _, _)| *i == idx).unwrap();
                children.push(rid);
            }
        }
        ops.push(Op::SetChildren { id: self.list_id, children });
        self.batch += 1;
        let receipt = self.kernel.apply(self.list_id, self.batch, &ops).unwrap();
        let mut new_entries = Vec::new();
        for (idx, rid, tag) in entering {
            let key = self.kernel.node(rid).unwrap().key;
            self.window.insert(idx, (rid, key, tag));
            new_entries.push((rid, key, tag));
        }
        let mut pairs = Vec::new();
        if self.pairing && !matches!(self.kind, RowKind::Field | RowKind::ToggleField(true)) {
            let mut by_tag: BTreeMap<u8, Vec<NodeKey>> = BTreeMap::new();
            for (_, _, key, tag) in leaving {
                by_tag.entry(tag).or_default().push(key);
            }
            for (_, key, tag) in new_entries {
                if let Some(bucket) = by_tag.get_mut(&tag) {
                    if let Some(from) = bucket.pop() {
                        pairs.push((from, key));
                    }
                }
            }
        }
        let recorded = if pairs.is_empty() { Vec::new() } else { self.kernel.replace(&pairs) };
        self.kernel.compute_layout(self.list_id, Offer::definite(640., 320.)).unwrap();
        (receipt, recorded)
    }

    fn set_kind(&mut self, next_kind: RowKind) {
        self.kind = next_kind;
        let mut ops = Vec::new();
        let entries: Vec<(usize, u32)> =
            self.window.iter().map(|(&i, &(id, _, _))| (i, id)).collect();
        for (idx, rid) in entries {
            let children = self.kernel.node(rid).unwrap().children();
            for c in children {
                ops.push(Op::DestroyView { id: c });
            }
            let new_children = emit_row_children(&mut ops, &mut self.next_id, next_kind, idx);
            ops.push(Op::SetChildren { id: rid, children: new_children });
        }
        self.batch += 1;
        self.kernel.apply(self.list_id, self.batch, &ops).unwrap();
        self.kernel.compute_layout(self.list_id, Offer::definite(640., 320.)).unwrap();
    }
}

fn emit_row(ops: &mut Vec<Op>, next_id: &mut u32, kind: RowKind, idx: usize) -> (u32, u8) {
    let rid = *next_id;
    *next_id += 1;
    ops.push(Op::CreateView { id: rid, node_type: NodeType::View });
    let children = emit_row_children(ops, next_id, kind, idx);
    ops.push(Op::SetChildren { id: rid, children });
    let tag = match kind {
        RowKind::Arms => u8::from(idx % 3 == 0),
        _ => 0,
    };
    (rid, tag)
}

fn alloc_node(ops: &mut Vec<Op>, next_id: &mut u32, nt: NodeType) -> u32 {
    let id = *next_id;
    *next_id += 1;
    ops.push(Op::CreateView { id, node_type: nt });
    id
}

fn emit_row_children(ops: &mut Vec<Op>, next_id: &mut u32, kind: RowKind, idx: usize) -> Vec<u32> {
    match kind {
        RowKind::Plain => {
            let t1 = alloc_node(ops, next_id, NodeType::Text);
            ops.push(Op::SetProp {
                id: t1,
                prop: PropId::Text,
                value: format!("row {idx}").as_str().into(),
            });
            let t2 = alloc_node(ops, next_id, NodeType::Text);
            ops.push(Op::SetProp { id: t2, prop: PropId::Text, value: "fixed".into() });
            vec![t1, t2]
        }
        RowKind::Image => {
            let img = alloc_node(ops, next_id, NodeType::Image);
            ops.push(Op::SetProp {
                id: img,
                prop: PropId::ImageSource,
                value: format!("assets/{idx}.png").as_str().into(),
            });
            let t = alloc_node(ops, next_id, NodeType::Text);
            ops.push(Op::SetProp {
                id: t,
                prop: PropId::Text,
                value: format!("row {idx}").as_str().into(),
            });
            vec![img, t]
        }
        RowKind::Arms => {
            if idx % 3 == 0 {
                let t = alloc_node(ops, next_id, NodeType::Text);
                ops.push(Op::SetProp {
                    id: t,
                    prop: PropId::Text,
                    value: format!("third {idx}").as_str().into(),
                });
                vec![t]
            } else {
                let row = alloc_node(ops, next_id, NodeType::View);
                let t1 = alloc_node(ops, next_id, NodeType::Text);
                ops.push(Op::SetProp {
                    id: t1,
                    prop: PropId::Text,
                    value: format!("row {idx}").as_str().into(),
                });
                let t2 = alloc_node(ops, next_id, NodeType::Text);
                ops.push(Op::SetProp { id: t2, prop: PropId::Text, value: "other".into() });
                ops.push(Op::SetChildren { id: row, children: vec![t1, t2] });
                vec![row]
            }
        }
        RowKind::Field | RowKind::ToggleField(true) => {
            let t = alloc_node(ops, next_id, NodeType::Text);
            ops.push(Op::SetProp {
                id: t,
                prop: PropId::Text,
                value: format!("row {idx}").as_str().into(),
            });
            let field = alloc_node(ops, next_id, NodeType::TextInput);
            ops.push(Op::SetProp {
                id: field,
                prop: PropId::AccessibilityLabel,
                value: "Name".into(),
            });
            vec![t, field]
        }
        RowKind::ToggleField(false) => {
            let t = alloc_node(ops, next_id, NodeType::Text);
            ops.push(Op::SetProp {
                id: t,
                prop: PropId::Text,
                value: format!("row {idx}").as_str().into(),
            });
            vec![t]
        }
        RowKind::More(extra) => {
            let t = alloc_node(ops, next_id, NodeType::Text);
            ops.push(Op::SetProp {
                id: t,
                prop: PropId::Text,
                value: format!("row {idx}").as_str().into(),
            });
            if extra {
                let m = alloc_node(ops, next_id, NodeType::Text);
                ops.push(Op::SetProp { id: m, prop: PropId::Text, value: "more".into() });
                vec![t, m]
            } else {
                vec![t]
            }
        }
    }
}

struct Run {
    revisions: Vec<Revision>,
    receipts: Vec<exact_kernel::CommitReceipt>,
    pairs: Vec<Vec<(NodeKey, NodeKey)>>,
}

fn publish(p: &mut Producer, kernel: &Kernel) -> Option<Revision> {
    p.publish_paired(kernel.ask_pairs(), &Facts::default(), &BTreeMap::new()).unwrap()
}

fn run(kind: RowKind, on: bool, windows: &[usize]) -> Run {
    let mut list = WindowedList::new(kind, on, 10);
    let mut producer = Producer::new(7, 1).unwrap();
    let mut out = Run { revisions: Vec::new(), receipts: Vec::new(), pairs: Vec::new() };
    let mut emit = |kernel: &Kernel, out: &mut Run| {
        if let Some(revision) = publish(&mut producer, kernel) {
            let h = revision.header;
            producer
                .acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation))
                .unwrap();
            out.revisions.push(revision);
        }
    };
    emit(&list.kernel, &mut out);
    for &start in windows {
        let (receipt, pairs) = list.scroll_to(start, 10);
        out.receipts.push(receipt);
        out.pairs.push(pairs);
        emit(&list.kernel, &mut out);
    }
    out
}

fn steps() -> Vec<usize> {
    let mut at: Vec<usize> = (1..=24).collect();
    at.extend([200, 201, 202, 10, 0, 350, 390]);
    at
}

fn shape(items: &BTreeMap<u32, Item>, id: u32, out: &mut Vec<(u32, usize)>) {
    let item = &items[&id];
    out.push((item.node.kind, item.children.len()));
    for &c in &item.children {
        shape(items, c, out);
    }
}

fn by_id(t: &Tables) -> BTreeMap<u32, Item> {
    t.items.iter().map(|i| (i.node.node, i.clone())).collect()
}

fn check_pairs(revisions: &[Revision]) -> usize {
    let mut held = Snapshot::default();
    let mut count = 0;
    for r in revisions {
        let before = by_id(&held.tables());
        let removed: BTreeSet<u32> = r
            .removals
            .iter()
            .filter(|x| x.table == Table::Node as u32)
            .map(|x| x.key as u32)
            .collect();
        assert!(r.header.whole == 0 || r.replaces.is_empty(), "a whole revision pairs");
        let (mut froms, mut nodes) = (BTreeSet::new(), BTreeSet::new());
        for p in &r.replaces {
            assert!(froms.insert(p.from) && nodes.insert(p.node), "a root appears twice");
            assert!(before.contains_key(&p.from), "pair from {} the consumer lacks", p.from);
            assert!(removed.contains(&p.from), "pair from {}, not removed", p.from);
            let created = r.nodes.iter().find(|n| n.node == p.node).expect("created in it");
            assert!(
                before.get(&p.node).is_none_or(|o| o.node.generation != created.generation),
                "pair to {}, already held",
                p.node
            );
        }
        held.apply(r).unwrap();
        let after = by_id(&held.tables());
        for p in &r.replaces {
            let (mut a, mut b) = (Vec::new(), Vec::new());
            shape(&before, p.from, &mut a);
            shape(&after, p.node, &mut b);
            assert_eq!(a, b, "pair {} -> {} differs in shape", p.from, p.node);
            assert!(a.iter().all(|(k, _)| *k != Kind::Field as u32), "a refused site paired");
        }
        count += r.replaces.len();
    }
    count
}

fn screen(r: &Revision) -> Vec<u8> {
    let mut r = r.clone();
    r.replaces.clear();
    serde_json::to_vec(&r).unwrap()
}

#[test]
fn pairs_name_a_removed_root_and_a_created_one_of_the_same_shape() {
    for (name, kind, floor) in [
        ("plain", RowKind::Plain, 40),
        ("images", RowKind::Image, 40),
        ("arms", RowKind::Arms, 10),
        ("refused", RowKind::Field, 0),
    ] {
        let (off, on) = (run(kind, false, &steps()), run(kind, true, &steps()));
        assert_eq!(off.revisions.len(), on.revisions.len(), "{name}");
        for (a, b) in off.revisions.iter().zip(&on.revisions) {
            assert!(a.replaces.is_empty(), "{name}: pairing off pairs");
            assert_eq!(screen(a), screen(b), "{name}: the screen differs from pairing off");
        }
        assert_eq!(off.receipts.len(), on.receipts.len(), "{name}");
        for (a, b) in off.receipts.iter().zip(&on.receipts) {
            assert_eq!(format!("{a:?}"), format!("{b:?}"), "{name}: a receipt differs");
        }
        assert!(off.pairs.iter().all(Vec::is_empty), "{name}: pairing off recorded pairs");
        let pairs = check_pairs(&on.revisions);
        let received: usize = on.pairs.iter().map(Vec::len).sum();
        if floor == 0 {
            assert_eq!(received, 0, "{name}: a refused row paired");
        } else {
            assert!(pairs >= floor, "{name}: {pairs} pairs, under {floor}");
        }
    }
}

struct Coalesced {
    applied: Vec<Revision>,
    refused: Vec<Revision>,
    receipt_pairs: Vec<(NodeKey, NodeKey)>,
}

fn coalesced(kind: RowKind, windows: &[usize], marks: &str) -> Coalesced {
    let mut list = WindowedList::new(kind, true, 10);
    let mut producer = Producer::new(7, 1).unwrap();
    let mut out = Coalesced { applied: Vec::new(), refused: Vec::new(), receipt_pairs: Vec::new() };
    let first = publish(&mut producer, &list.kernel).unwrap();
    let h = first.header;
    producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
    out.applied.push(first);
    for (&start, mark) in windows.iter().zip(marks.chars()) {
        let (_, pairs) = list.scroll_to(start, 10);
        out.receipt_pairs.extend(pairs);
        if mark == '.' {
            continue;
        }
        let Some(revision) = publish(&mut producer, &list.kernel) else {
            continue;
        };
        if mark == 'r' {
            producer.refused();
            out.refused.push(revision);
        } else {
            let h = revision.header;
            producer
                .acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation))
                .unwrap();
            out.applied.push(revision);
        }
    }
    out
}

fn walk_steps() -> (Vec<usize>, &'static str) {
    (vec![1, 0, 1, 2, 3, 200, 201, 0, 1, 2, 3], "..p..p.r.pp")
}

#[test]
fn a_coalesced_revision_carries_only_pairs_its_consumer_can_use() {
    let (windows, marks) = walk_steps();
    let run = coalesced(RowKind::Plain, &windows, marks);
    let published: usize = run.applied.iter().map(|r| r.replaces.len()).sum();
    assert_eq!(run.refused.len(), 1);
    assert!(!run.refused[0].replaces.is_empty(), "the refused revision held pairs");
    assert!(published >= 8, "{published} pairs published");
    assert!(published < run.receipt_pairs.len(), "coalescing dropped none");
    check_pairs(&run.applied);
}

#[test]
fn a_pair_whose_created_row_changed_before_publication_is_not_published() {
    let mut list = WindowedList::new(RowKind::More(false), true, 10);
    let mut producer = Producer::new(7, 1).unwrap();
    let first = publish(&mut producer, &list.kernel).unwrap();
    let h = first.header;
    producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
    let (_, recorded) = list.scroll_to(20, 10);
    assert!(!recorded.is_empty(), "the move recorded no pair");
    list.set_kind(RowKind::More(true));
    let second = publish(&mut producer, &list.kernel).unwrap();
    assert_eq!(second.header.whole, 0, "the covering revision is a change");
    assert!(second.removals.iter().any(|x| x.table == Table::Node as u32), "a row left");
    check_pairs(&[first, second]);
}

fn field_hidden_moved_and_shown() -> (Revision, Revision) {
    let mut list = WindowedList::new(RowKind::ToggleField(true), true, 10);
    let mut producer = Producer::new(7, 1).unwrap();
    let first = publish(&mut producer, &list.kernel).unwrap();
    let h = first.header;
    producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
    assert!(first.nodes.iter().any(|n| n.kind == Kind::Field as u32), "rows show a field");
    list.set_kind(RowKind::ToggleField(false));
    let (_, recorded) = list.scroll_to(20, 10);
    assert!(!recorded.is_empty(), "the move paired no row without a field");
    list.set_kind(RowKind::ToggleField(true));
    let second = publish(&mut producer, &list.kernel).unwrap();
    assert_eq!(second.header.whole, 0, "the covering revision is a change");
    assert!(second.removals.iter().any(|x| x.table == Table::Node as u32), "a row left");
    (first, second)
}

fn no_field_row_paired(first: Revision, second: Revision) {
    assert!(second.replaces.is_empty(), "a row holding a field was paired: {:?}", second.replaces);
    check_pairs(&[first, second]);
}

#[test]
fn a_row_that_holds_a_field_at_either_end_is_not_published_paired() {
    let (first, second) = field_hidden_moved_and_shown();
    no_field_row_paired(first, second);
}

#[test]
#[should_panic(expected = "a row holding a field was paired")]
fn seeded_a_row_holding_a_field_paired() {
    let (first, mut second) = field_hidden_moved_and_shown();
    let removed: BTreeSet<u32> = second.removals.iter().map(|x| x.key as u32).collect();
    let row = |n: &&Node| n.children_count == 2;
    let from = first.nodes.iter().filter(row).find(|n| removed.contains(&n.node)).unwrap();
    let held: BTreeSet<u32> = first.nodes.iter().map(|n| n.node).collect();
    let node = second.nodes.iter().filter(row).find(|n| !held.contains(&n.node)).unwrap();
    second.replaces.push(Replace::new(node.node, from.node));
    no_field_row_paired(first, second);
}

#[cfg(debug_assertions)]
#[test]
fn publishing_n_pairs_is_linear_in_n() {
    let row = |id: u32| {
        let value = format!("row {id}");
        [
            Op::CreateView { id, node_type: NodeType::Text },
            Op::SetProp { id, prop: PropId::Text, value: value.as_str().into() },
        ]
    };
    for n in [8u32, 64, 512] {
        let (old, fresh) = (2..n + 2, n + 2..2 * n + 2);
        let mut k = Kernel::with_monospace();
        let mut ops = vec![Op::CreateView { id: 1, node_type: NodeType::View }];
        ops.extend(old.clone().flat_map(row));
        ops.push(Op::SetChildren { id: 1, children: old.clone().collect() });
        ops.push(Op::AttachRoot { id: 1 });
        k.apply(0, 1, &ops).unwrap();
        k.compute_layout(1, Offer::definite(640., 320.)).unwrap();
        let mut producer = Producer::new(7, 1).unwrap();
        let first = publish(&mut producer, k.ask_pairs()).unwrap();
        let h = first.header;
        producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
        let from: Vec<_> = old.clone().map(|id| k.node(id).unwrap().key).collect();
        let mut ops: Vec<_> = old.map(|id| Op::DestroyView { id }).collect();
        ops.extend(fresh.clone().flat_map(row));
        ops.push(Op::SetChildren { id: 1, children: fresh.clone().collect() });
        let receipt = k.apply(0, 2, &ops).unwrap();
        let to = fresh.map(|id| k.node(id).unwrap().key);
        let pairs: Vec<_> = from.into_iter().zip(to).collect();
        let recorded = k.replace(&pairs).len();
        assert_eq!(recorded, n as usize, "the commit recorded every pair");
        k.compute_layout(1, Offer::definite(640., 320.)).unwrap();
        let before = producer.pair_probes();
        let second = publish(&mut producer, &k).unwrap();
        let probes = producer.pair_probes() - before;
        let (destroyed, removals) = (receipt.destroyed.len(), second.removals.len());
        let published = second.replaces.len();
        assert_eq!(published, n as usize, "{n}: the revision published every pair");
        let bound = 3 * recorded + destroyed + removals;
        assert!(probes <= bound, "{n}: {probes} probes, over {bound}");
    }
}

#[test]
#[should_panic(expected = "a whole revision pairs")]
fn seeded_a_refused_revisions_pairs_carried_into_the_next() {
    let (windows, marks) = walk_steps();
    let mut run = coalesced(RowKind::Plain, &windows, marks);
    let at = run.applied.iter().position(|r| r.header.whole != 0 && r.header.revision > 1);
    let at = at.expect("the revision after the refusal is whole");
    run.applied[at].replaces = run.refused[0].replaces.clone();
    check_pairs(&run.applied);
}

#[test]
#[should_panic(expected = "the consumer lacks")]
fn seeded_a_pair_from_a_root_made_and_destroyed_inside_one_revision() {
    let (windows, marks) = walk_steps();
    let mut run = coalesced(RowKind::Plain, &windows, marks);
    let made: BTreeSet<_> = run.receipt_pairs.iter().map(|p| p.1).collect();
    assert!(run.receipt_pairs.iter().any(|p| made.contains(&p.0)), "a chain");
    let at = run.applied.iter().position(|r| !r.replaces.is_empty()).unwrap();
    let held: BTreeSet<u32> =
        run.applied[..=at].iter().flat_map(|r| r.nodes.iter().map(|n| n.node)).collect();
    let unseen = (1..u32::MAX).find(|id| !held.contains(id)).unwrap();
    let r = &mut run.applied[at];
    let paired: BTreeSet<u32> = r.replaces.iter().map(|p| p.node).collect();
    let node = r.nodes.iter().map(|n| n.node).find(|n| !paired.contains(n)).unwrap();
    r.replaces.push(Replace::new(node, unseen));
    check_pairs(&run.applied);
}

#[test]
#[should_panic(expected = "differs in shape")]
fn seeded_a_pair_across_an_if_that_took_another_arm() {
    let mut on = run(RowKind::Arms, true, &steps());
    let r = on.revisions.iter_mut().find(|r| r.replaces.len() >= 3).unwrap();
    let third = r.replaces.iter().position(|p| {
        r.texts.iter().any(|t| t.node > p.node && t.node < p.node + 4)
            && r.nodes.iter().filter(|n| n.node > p.node && n.node < p.node + 4).count() == 1
    });
    let other = (third.unwrap_or(0) + 1) % r.replaces.len();
    let (a, b) = (r.replaces[0].node, r.replaces[other].node);
    r.replaces[0].node = b;
    r.replaces[other].node = a;
    check_pairs(&on.revisions);
}

#[test]
#[should_panic(expected = "appears twice")]
fn seeded_a_root_paired_twice() {
    let mut on = run(RowKind::Plain, true, &steps());
    let r = on.revisions.iter_mut().find(|r| !r.replaces.is_empty()).unwrap();
    let again = r.replaces[0];
    r.replaces.push(again);
    check_pairs(&on.revisions);
}

#[test]
fn the_swift_reader_numbers_the_row_pairs_as_rust_does() {
    let rust = exact_scene::Array::Replaces as u32;
    let case = format!("case `replaces` = {rust}\n");
    assert!(exact_scene::SWIFT.contains(&case), "Swift lacks `{}`", case.trim());
    assert_eq!(exact_scene::Array::of(rust), Some(exact_scene::Array::Replaces));
}
