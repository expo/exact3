//! Row pairs (LLP 1078): with pairing on, a list destroys and builds rows
//! exactly as with it off, and the revision names which removed row root
//! each created one may take its views from. Every pair is checked here by a
//! walk of the consumer's own tables, never by the engine's comparison.
use exact_engine_api::host_seams::web_runtime::{DomOp as Op, WebDom as Kernel};
use exact_scene::dom::{DomCommit, SceneDom};
use exact_scene_images::*;
use exact_scene_schema::dom::{NodeKey, Offer};
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::css::{StyleProps, StyleValue};
use exact_style_api::StyleId;
use std::collections::{BTreeMap, BTreeSet};

const ROW_HEIGHT: f64 = 40.0;
const PORT_MAIN: f64 = 320.0;
const OVERSCAN: usize = 2;

#[derive(Clone, Copy)]
enum Case {
    Plain,
    Images,
    Arms,
    Refused,
    Seek,
    Dialog,
    More,
    Fields,
    RowsOf { items: usize, texts: usize },
}

impl Case {
    fn items(self) -> usize {
        match self {
            Case::RowsOf { items, .. } => items,
            _ => 400,
        }
    }
}

fn height_style(px: f64) -> Box<StyleProps> {
    let mut s = StyleProps::default();
    s.set_dynamic(StyleId::Height, &StyleValue::Number(px)).unwrap();
    Box::new(s)
}

fn box_style(w: f64, h: f64) -> Box<StyleProps> {
    let mut s = StyleProps::default();
    s.set_dynamic(StyleId::Width, &StyleValue::Number(w)).unwrap();
    s.set_dynamic(StyleId::Height, &StyleValue::Number(h)).unwrap();
    Box::new(s)
}

/// Deterministic virtualized-list driver over [`Kernel`] (`WebDom`).
struct ListDriver {
    kernel: Kernel,
    root_id: u32,
    list_id: u32,
    next_id: u32,
    case: Case,
    pairing: bool,
    more: bool,
    field: bool,
    window: BTreeMap<usize, u32>,
    compare_steps: usize,
}

impl ListDriver {
    fn boot(case: Case, pairing: bool) -> Self {
        let mut d = Self {
            kernel: Kernel::with_monospace(),
            root_id: 1,
            list_id: 1,
            next_id: 2,
            case,
            pairing,
            more: false,
            field: true,
            window: BTreeMap::new(),
            compare_steps: 0,
        };
        let mut ops = Vec::new();
        match case {
            Case::Dialog => {
                let behind = d.alloc();
                let dialog = d.alloc();
                let list = d.alloc();
                d.list_id = list;
                ops.push(Op::CreateView { id: d.root_id, node_type: NodeType::View });
                ops.push(Op::CreateView { id: behind, node_type: NodeType::Text });
                ops.push(Op::SetProp { id: behind, prop: PropId::Text, value: "behind".into() });
                ops.push(Op::CreateView { id: dialog, node_type: NodeType::View });
                ops.push(Op::SetProp { id: dialog, prop: PropId::Id, value: "rows".into() });
                ops.push(Op::SetProp {
                    id: dialog,
                    prop: PropId::AccessibilityRole,
                    value: "dialog".into(),
                });
                ops.push(Op::SetProp {
                    id: dialog,
                    prop: PropId::AccessibilityLabel,
                    value: "Rows".into(),
                });
                ops.push(Op::SetStyle { id: dialog, patch: box_style(360., 360.) });
                ops.push(Op::CreateView { id: list, node_type: NodeType::ScrollView });
                ops.push(Op::SetProp { id: list, prop: PropId::TestId, value: "list".into() });
                ops.push(Op::SetStyle { id: list, patch: box_style(320., 320.) });
                ops.push(Op::SetChildren { id: dialog, children: vec![list] });
                ops.push(Op::SetChildren { id: d.root_id, children: vec![behind, dialog] });
                ops.push(Op::AttachRoot { id: d.root_id });
            }
            _ => {
                ops.push(Op::CreateView { id: d.root_id, node_type: NodeType::ScrollView });
                ops.push(Op::SetProp { id: d.root_id, prop: PropId::TestId, value: "list".into() });
                ops.push(Op::SetStyle { id: d.root_id, patch: box_style(320., 320.) });
                ops.push(Op::AttachRoot { id: d.root_id });
            }
        }
        let range = d.range_for(0.0, PORT_MAIN);
        let mut children = Vec::with_capacity(range.len());
        for idx in range {
            let row = d.build_row(idx, &mut ops);
            d.window.insert(idx, row);
            children.push(row);
        }
        ops.push(Op::SetChildren { id: d.list_id, children });
        d.kernel.commit(&ops).unwrap();
        d.layout();
        d
    }

    fn alloc(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn range_for(&self, top: f64, port: f64) -> std::ops::Range<usize> {
        let total = self.case.items();
        let visible = (port / ROW_HEIGHT).ceil().max(1.0) as usize;
        let first = (top.max(0.0) / ROW_HEIGHT).floor() as usize;
        let start = first.saturating_sub(OVERSCAN).min(total);
        let end = (first + visible + OVERSCAN).min(total);
        start..end
    }

    fn build_row(&mut self, i: usize, ops: &mut Vec<Op>) -> u32 {
        let root = self.alloc();
        ops.push(Op::CreateView { id: root, node_type: NodeType::View });
        ops.push(Op::SetStyle { id: root, patch: height_style(ROW_HEIGHT) });
        let mut kids = Vec::new();
        match self.case {
            Case::Plain | Case::Seek => {
                let a = self.alloc();
                let b = self.alloc();
                ops.push(Op::CreateView { id: a, node_type: NodeType::Text });
                ops.push(Op::SetProp {
                    id: a,
                    prop: PropId::Text,
                    value: format!("row {i}").into(),
                });
                ops.push(Op::CreateView { id: b, node_type: NodeType::Text });
                ops.push(Op::SetProp { id: b, prop: PropId::Text, value: "fixed".into() });
                kids.extend([a, b]);
            }
            Case::Images => {
                let img = self.alloc();
                let txt = self.alloc();
                ops.push(Op::CreateView { id: img, node_type: NodeType::Image });
                ops.push(Op::SetProp {
                    id: img,
                    prop: PropId::ImageSource,
                    value: format!("assets/{i}.png").into(),
                });
                ops.push(Op::SetStyle { id: img, patch: box_style(10., 10.) });
                ops.push(Op::CreateView { id: txt, node_type: NodeType::Text });
                ops.push(Op::SetProp {
                    id: txt,
                    prop: PropId::Text,
                    value: format!("row {i}").into(),
                });
                kids.extend([img, txt]);
            }
            Case::Arms => {
                if i % 3 == 0 {
                    let t = self.alloc();
                    ops.push(Op::CreateView { id: t, node_type: NodeType::Text });
                    ops.push(Op::SetProp {
                        id: t,
                        prop: PropId::Text,
                        value: format!("third {i}").into(),
                    });
                    kids.push(t);
                } else {
                    let row = self.alloc();
                    let a = self.alloc();
                    let b = self.alloc();
                    ops.push(Op::CreateView { id: row, node_type: NodeType::View });
                    ops.push(Op::CreateView { id: a, node_type: NodeType::Text });
                    ops.push(Op::SetProp {
                        id: a,
                        prop: PropId::Text,
                        value: format!("row {i}").into(),
                    });
                    ops.push(Op::CreateView { id: b, node_type: NodeType::Text });
                    ops.push(Op::SetProp { id: b, prop: PropId::Text, value: "other".into() });
                    ops.push(Op::SetChildren { id: row, children: vec![a, b] });
                    kids.push(row);
                }
            }
            Case::Refused => {
                let txt = self.alloc();
                let inp = self.alloc();
                ops.push(Op::CreateView { id: txt, node_type: NodeType::Text });
                ops.push(Op::SetProp {
                    id: txt,
                    prop: PropId::Text,
                    value: format!("row {i}").into(),
                });
                ops.push(Op::CreateView { id: inp, node_type: NodeType::TextInput });
                ops.push(Op::SetProp {
                    id: inp,
                    prop: PropId::AccessibilityLabel,
                    value: "Name".into(),
                });
                kids.extend([txt, inp]);
            }
            Case::Dialog => {
                let txt = self.alloc();
                ops.push(Op::CreateView { id: txt, node_type: NodeType::Text });
                ops.push(Op::SetProp {
                    id: txt,
                    prop: PropId::Text,
                    value: format!("row {i}").into(),
                });
                kids.push(txt);
            }
            Case::More => {
                let txt = self.alloc();
                ops.push(Op::CreateView { id: txt, node_type: NodeType::Text });
                ops.push(Op::SetProp {
                    id: txt,
                    prop: PropId::Text,
                    value: format!("row {i}").into(),
                });
                kids.push(txt);
                if self.more {
                    let extra = self.alloc();
                    ops.push(Op::CreateView { id: extra, node_type: NodeType::Text });
                    ops.push(Op::SetProp { id: extra, prop: PropId::Text, value: "more".into() });
                    kids.push(extra);
                }
            }
            Case::Fields => {
                let txt = self.alloc();
                ops.push(Op::CreateView { id: txt, node_type: NodeType::Text });
                ops.push(Op::SetProp {
                    id: txt,
                    prop: PropId::Text,
                    value: format!("row {i}").into(),
                });
                kids.push(txt);
                if self.field {
                    let inp = self.alloc();
                    ops.push(Op::CreateView { id: inp, node_type: NodeType::TextInput });
                    ops.push(Op::SetProp {
                        id: inp,
                        prop: PropId::AccessibilityLabel,
                        value: "Name".into(),
                    });
                    kids.push(inp);
                }
            }
            Case::RowsOf { texts, .. } => {
                for t in 0..texts {
                    let id = self.alloc();
                    ops.push(Op::CreateView { id, node_type: NodeType::Text });
                    ops.push(Op::SetProp {
                        id,
                        prop: PropId::Text,
                        value: format!("{t} {i}").into(),
                    });
                    kids.push(id);
                }
            }
        }
        ops.push(Op::SetChildren { id: root, children: kids });
        root
    }

    fn layout(&mut self) {
        self.kernel.compute_layout(self.root_id, Offer::definite(640., 320.)).unwrap();
    }

    fn shape_in_dom(kernel: &Kernel, id: u32, out: &mut Vec<(NodeType, usize)>) -> bool {
        let Some(n) = kernel.node(id) else {
            return false;
        };
        if n.node_type == NodeType::TextInput {
            return false;
        }
        let kids = n.children();
        out.push((n.node_type, kids.len()));
        for c in kids {
            if !Self::shape_in_dom(kernel, c, out) {
                return false;
            }
        }
        true
    }

    /// Compare two shapes in lockstep, counting each node pair visited.
    fn same_shape(&mut self, a: &[(NodeType, usize)], b: &[(NodeType, usize)]) -> bool {
        for (x, y) in a.iter().zip(b.iter()) {
            self.compare_steps += 1;
            if x != y {
                return false;
            }
        }
        a.len() == b.len()
    }

    fn move_to(&mut self, top: f64, port: f64) -> (DomCommit, Vec<(NodeKey, NodeKey)>) {
        let top = if top < 0.0 { (-top) * ROW_HEIGHT } else { top };
        let range = self.range_for(top, port);
        let leaving: Vec<(usize, u32)> = self
            .window
            .iter()
            .filter(|(&idx, _)| !range.contains(&idx))
            .map(|(&i, &id)| (i, id))
            .collect();
        let entering: Vec<usize> =
            range.clone().filter(|idx| !self.window.contains_key(idx)).collect();

        // Snapshot leaving shapes and keys before destroying them.
        let leaving_info: Vec<(NodeKey, Option<Vec<(NodeType, usize)>>)> = leaving
            .iter()
            .map(|&(_, id)| {
                let key = self.kernel.key_of(id).unwrap();
                let mut s = Vec::new();
                let ok = Self::shape_in_dom(&self.kernel, id, &mut s);
                (key, ok.then_some(s))
            })
            .collect();

        let mut ops = Vec::new();
        for &(idx, id) in &leaving {
            self.window.remove(&idx);
            ops.push(Op::DestroyView { id });
        }
        let mut created_roots = Vec::with_capacity(entering.len());
        for idx in entering {
            let row = self.build_row(idx, &mut ops);
            self.window.insert(idx, row);
            created_roots.push(row);
        }
        let children: Vec<u32> = self.window.values().copied().collect();
        ops.push(Op::SetChildren { id: self.list_id, children });

        let receipt = self.kernel.commit(&ops).unwrap();
        let mut pairs = Vec::new();
        if self.pairing && !leaving_info.is_empty() && !created_roots.is_empty() {
            let mut pool: Vec<(NodeKey, Vec<(NodeType, usize)>)> =
                leaving_info.into_iter().filter_map(|(k, s)| s.map(|v| (k, v))).collect();
            for row_id in created_roots {
                let mut cur_shape = Vec::new();
                if !Self::shape_in_dom(&self.kernel, row_id, &mut cur_shape) {
                    continue;
                }
                let mut matched = None;
                for (pos, (_, old_shape)) in pool.iter().enumerate() {
                    if self.same_shape(old_shape, &cur_shape) {
                        matched = Some(pos);
                        break;
                    }
                }
                if let Some(pos) = matched {
                    let (from_key, _) = pool.remove(pos);
                    let to_key = self.kernel.key_of(row_id).unwrap();
                    pairs.push((from_key, to_key));
                }
            }
            if !pairs.is_empty() {
                self.kernel.record_replaced(pairs.clone());
            }
        }
        (receipt, pairs)
    }

    fn set_more(&mut self, more: bool) {
        self.more = more;
        let mut ops = Vec::new();
        for &row_id in self.window.values() {
            let mut kids = self.kernel.node(row_id).unwrap().children();
            if more && kids.len() == 1 {
                let extra = self.next_id;
                self.next_id += 1;
                ops.push(Op::CreateView { id: extra, node_type: NodeType::Text });
                ops.push(Op::SetProp { id: extra, prop: PropId::Text, value: "more".into() });
                kids.push(extra);
                ops.push(Op::SetChildren { id: row_id, children: kids });
            }
        }
        self.kernel.commit(&ops).unwrap();
    }

    fn set_field(&mut self, field: bool) {
        self.field = field;
        let mut ops = Vec::new();
        for &row_id in self.window.values() {
            let mut kids = self.kernel.node(row_id).unwrap().children();
            if !field && kids.len() == 2 {
                let removed = kids.pop().unwrap();
                ops.push(Op::SetChildren { id: row_id, children: kids });
                ops.push(Op::DestroyView { id: removed });
            } else if field && kids.len() == 1 {
                let inp = self.next_id;
                self.next_id += 1;
                ops.push(Op::CreateView { id: inp, node_type: NodeType::TextInput });
                ops.push(Op::SetProp {
                    id: inp,
                    prop: PropId::AccessibilityLabel,
                    value: "Name".into(),
                });
                kids.push(inp);
                ops.push(Op::SetChildren { id: row_id, children: kids });
            }
        }
        self.kernel.commit(&ops).unwrap();
    }
}

/// One run of `case` through `offsets`, pairing `on` or off: each
/// revision published after each report, and the receipts.
struct Run {
    revisions: Vec<Revision>,
    receipts: Vec<DomCommit>,
    /// The pairs recorded beside each receipt, read when it landed.
    pairs: Vec<Vec<(NodeKey, NodeKey)>>,
}

/// The pairs the kernel recorded beside `receipt`'s commit.
fn pairs_of(kernel: &Kernel, receipt: &DomCommit) -> Vec<(NodeKey, NodeKey)> {
    kernel
        .replaced_since(receipt.epoch.saturating_sub(1))
        .into_iter()
        .filter(|(e, _)| *e == receipt.epoch)
        .flat_map(|(_, p)| p)
        .collect()
}

/// What a plan with a list publishes: its producer's change names the row pairs.
fn publish(p: &mut Producer, kernel: &Kernel) -> Option<Revision> {
    p.publish_paired(kernel, &Facts::default(), &BTreeMap::new()).unwrap()
}

fn run(case: Case, on: bool, offsets: &[f64]) -> Run {
    let mut d = ListDriver::boot(case, on);
    let mut producer = Producer::new(7, 1).unwrap();
    let mut out = Run { revisions: Vec::new(), receipts: Vec::new(), pairs: Vec::new() };
    let mut emit = |d: &mut ListDriver, out: &mut Run| {
        d.layout();
        if let Some(revision) = publish(&mut producer, &d.kernel) {
            let h = revision.header;
            producer
                .acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation))
                .unwrap();
            out.revisions.push(revision);
        }
    };
    emit(&mut d, &mut out);
    for &top in offsets {
        let (receipt, _) = d.move_to(top, PORT_MAIN);
        out.pairs.push(pairs_of(&d.kernel, &receipt));
        out.receipts.push(receipt);
        emit(&mut d, &mut out);
    }
    out
}

/// Seeks by the app, each followed by the host's report at the row sought.
fn seeks() -> Vec<f64> {
    vec![40., 80., -300., 12000., 12040., -20., 800., -399., 40. * 399., -0., 0.]
}

/// One row at a time down, a seek across many windows, and back.
fn steps() -> Vec<f64> {
    let mut at: Vec<f64> = (1..=24).map(|i| 40. * f64::from(i)).collect();
    at.extend([8000., 8040., 8080., 400., 0., 15000., 40. * 399.]);
    at
}

/// A node's shape as the consumer holds it: kind and child count, preorder.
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

/// Check every pair of every revision against the consumer's tables before
/// and after it; the count of pairs.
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

/// The revision as a host that ignores the pairs reads it.
fn screen(r: &Revision) -> Vec<u8> {
    let mut r = r.clone();
    r.replaces.clear();
    serde_json::to_vec(&r).unwrap()
}

#[test]
fn pairs_name_a_removed_root_and_a_created_one_of_the_same_shape() {
    for (name, case, floor, steps) in [
        ("plain", Case::Plain, 40, steps()),
        ("images", Case::Images, 40, steps()),
        ("arms", Case::Arms, 10, steps()),
        ("refused", Case::Refused, 0, steps()),
        ("seek", Case::Seek, 10, seeks()),
        ("dialog", Case::Dialog, 40, steps()),
    ] {
        let (off, on) = (run(case, false, &steps), run(case, true, &steps));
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
        println!("{name}: {pairs} pairs published, {received} in receipts");
        if floor == 0 {
            assert_eq!(received, 0, "{name}: a refused row paired");
        } else {
            assert!(pairs >= floor, "{name}: {pairs} pairs, under {floor}");
        }
    }
}

/// What a consumer that publishes at `marks` saw: the revisions it applied,
/// the one it refused (its pairs), and the pairs the receipts carried.
struct Coalesced {
    applied: Vec<Revision>,
    refused: Vec<Revision>,
    receipt_pairs: Vec<(NodeKey, NodeKey)>,
}

/// Reports at `offsets`; after report `i` the producer publishes when
/// `marks[i]` is `'p'` and the consumer presents it, or `'r'` and the
/// consumer refuses it; `'.'` publishes nothing, so commits coalesce.
fn coalesced(case: Case, offsets: &[f64], marks: &str) -> Coalesced {
    let mut d = ListDriver::boot(case, true);
    let mut producer = Producer::new(7, 1).unwrap();
    let mut out = Coalesced { applied: Vec::new(), refused: Vec::new(), receipt_pairs: Vec::new() };
    let first = publish(&mut producer, &d.kernel).unwrap();
    let h = first.header;
    producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
    out.applied.push(first);
    for (&top, mark) in offsets.iter().zip(marks.chars()) {
        let (receipt, _) = d.move_to(top, PORT_MAIN);
        out.receipt_pairs.extend(pairs_of(&d.kernel, &receipt));
        d.layout();
        if mark == '.' {
            continue;
        }
        let Some(revision) = publish(&mut producer, &d.kernel) else {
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

/// Down a row, back, down three, a seek and back: published every third
/// report, and one refused.
fn walk() -> (Vec<f64>, &'static str) {
    (vec![40., 0., 40., 80., 120., 8000., 8040., 0., 40., 80., 120.], "..p..p.r.pp")
}

#[test]
fn a_coalesced_revision_carries_only_pairs_its_consumer_can_use() {
    let (offsets, marks) = walk();
    let run = coalesced(Case::Plain, &offsets, marks);
    let published: usize = run.applied.iter().map(|r| r.replaces.len()).sum();
    println!(
        "{} receipt pairs, {published} published, {} refused with {} pairs",
        run.receipt_pairs.len(),
        run.refused.len(),
        run.refused.iter().map(|r| r.replaces.len()).sum::<usize>()
    );
    assert_eq!(run.refused.len(), 1);
    assert!(!run.refused[0].replaces.is_empty(), "the refused revision held pairs");
    assert!(published >= 8, "{published} pairs published");
    assert!(published < run.receipt_pairs.len(), "coalescing dropped none");
    check_pairs(&run.applied);
}

/// One commit pairs a leaving row with an entering one; a second, before the revision is
/// published, gives the entering row a child. The revision covering both names no pair
/// whose two subtrees differ, though the first commit recorded one.
#[test]
fn a_pair_whose_created_row_changed_before_publication_is_not_published() {
    let mut d = ListDriver::boot(Case::More, true);
    let mut producer = Producer::new(7, 1).unwrap();
    let first = publish(&mut producer, &d.kernel).unwrap();
    let h = first.header;
    producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
    let (receipt, _) = d.move_to(400., PORT_MAIN);
    let recorded = pairs_of(&d.kernel, &receipt).len();
    assert!(recorded > 0, "the move recorded no pair");
    d.layout();
    d.set_more(true);
    d.layout();
    let second = publish(&mut producer, &d.kernel).unwrap();
    assert_eq!(second.header.whole, 0, "the covering revision is a change");
    assert!(second.removals.iter().any(|x| x.table == Table::Node as u32), "a row left");
    check_pairs(&[first, second]);
}

/// Three commits before one publication: the app hides the field the published rows hold,
/// a move pairs two rows without one, and the app shows the field again. The held row and
/// the created one then have the same shape, and both hold a field. The first revision and
/// the one covering the three.
fn field_hidden_moved_and_shown() -> (Revision, Revision) {
    let mut d = ListDriver::boot(Case::Fields, true);
    let mut producer = Producer::new(7, 1).unwrap();
    let first = publish(&mut producer, &d.kernel).unwrap();
    let h = first.header;
    producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
    assert!(first.nodes.iter().any(|n| n.kind == Kind::Field as u32), "rows show a field");
    d.set_field(false);
    d.layout();
    let (receipt, _) = d.move_to(400., PORT_MAIN);
    let recorded = pairs_of(&d.kernel, &receipt).len();
    assert!(recorded > 0, "the move paired no row without a field");
    d.layout();
    d.set_field(true);
    d.layout();
    let second = publish(&mut producer, &d.kernel).unwrap();
    assert_eq!(second.header.whole, 0, "the covering revision is a change");
    assert!(second.removals.iter().any(|x| x.table == Table::Node as u32), "a row left");
    (first, second)
}

/// That `second` names no pair, and that its pairs pass the consumer's check.
fn no_field_row_paired(first: Revision, second: Revision) {
    assert!(second.replaces.is_empty(), "a row holding a field was paired: {:?}", second.replaces);
    check_pairs(&[first, second]);
}

/// The revision covering a hidden field, a move and the field shown again names no pair, so
/// no field's view goes to another item.
#[test]
fn a_row_that_holds_a_field_at_either_end_is_not_published_paired() {
    let (first, second) = field_hidden_moved_and_shown();
    no_field_row_paired(first, second);
}

/// Seed: the covering revision pairs a held row with a field and a created one with a field.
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

/// The law: publishing a change's row pairs is linear in the change. One commit replaces
/// every one of `n` rows and records `n` pairs; folding them indexes each recorded pair
/// twice and each destroyed key once, and checking the published ones indexes the
/// revision's removals once and probes them once a pair: at most `3 P + D + R` probes for
/// `P` pairs recorded, `D` keys destroyed and `R` removals. Counted at 8, 64 and 512 pairs;
/// development builds count.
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
        k.commit(&ops).unwrap();
        k.compute_layout(1, Offer::definite(640., 320.)).unwrap();
        let mut producer = Producer::new(7, 1).unwrap();
        let first = publish(&mut producer, &k).unwrap();
        let h = first.header;
        producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
        let from: Vec<_> = old.clone().map(|id| k.node(id).unwrap().key).collect();
        let mut ops: Vec<_> = old.map(|id| Op::DestroyView { id }).collect();
        ops.extend(fresh.clone().flat_map(row));
        ops.push(Op::SetChildren { id: 1, children: fresh.clone().collect() });
        let receipt = k.commit(&ops).unwrap();
        let to = fresh.map(|id| k.node(id).unwrap().key);
        let pairs: Vec<_> = from.into_iter().zip(to).collect();
        let recorded = pairs.len();
        k.record_replaced(pairs);
        assert_eq!(recorded, n as usize, "the commit recorded every pair");
        k.compute_layout(1, Offer::definite(640., 320.)).unwrap();
        let before = producer.pair_probes();
        let started = std::time::Instant::now();
        let second = publish(&mut producer, &k).unwrap();
        let spent = started.elapsed();
        let probes = producer.pair_probes() - before;
        let (destroyed, removals) = (receipt.destroyed.len(), second.removals.len());
        let published = second.replaces.len();
        println!(
            "PAIR_PUBLISH {n} pairs: {published} published, {destroyed} destroyed, {removals} removals, {probes} probes in {spent:?}"
        );
        assert_eq!(published, n as usize, "{n}: the revision published every pair");
        let bound = 3 * recorded + destroyed + removals;
        assert!(probes <= bound, "{n}: {probes} probes, over {bound}");
    }
}

#[test]
#[should_panic(expected = "a whole revision pairs")]
fn seeded_a_refused_revisions_pairs_carried_into_the_next() {
    let (offsets, marks) = walk();
    let mut run = coalesced(Case::Plain, &offsets, marks);
    let at = run.applied.iter().position(|r| r.header.whole != 0 && r.header.revision > 1);
    let at = at.expect("the revision after the refusal is whole");
    run.applied[at].replaces = run.refused[0].replaces.clone();
    check_pairs(&run.applied);
}

#[test]
#[should_panic(expected = "the consumer lacks")]
fn seeded_a_pair_from_a_root_made_and_destroyed_inside_one_revision() {
    let (offsets, marks) = walk();
    let mut run = coalesced(Case::Plain, &offsets, marks);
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
    let mut on = run(Case::Arms, true, &steps());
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
    let mut on = run(Case::Plain, true, &steps());
    let r = on.revisions.iter_mut().find(|r| !r.replaces.is_empty()).unwrap();
    let again = r.replaces[0];
    r.replaces.push(again);
    check_pairs(&on.revisions);
}

/// The engine's cost of pairing per one-row move on the list with images:
/// report, layout and publication, pairing on against off, interleaved,
/// and the revision bytes. A recorder: `--ignored --nocapture`, in release.
#[test]
#[ignore = "records engine time and bytes per one-row move, pairing on against off"]
fn pairing_cost_per_one_row_move() {
    use std::time::{Duration, Instant};
    let boot = |on: bool| {
        let d = ListDriver::boot(Case::Images, on);
        let mut p = Producer::new(7, 1).unwrap();
        let first = publish(&mut p, &d.kernel).unwrap();
        let h = first.header;
        p.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
        (d, p)
    };
    let step = |(d, p): &mut (ListDriver, Producer), top: f64| -> (Duration, usize, usize) {
        let start = Instant::now();
        let _ = d.move_to(top, PORT_MAIN);
        d.layout();
        let revision = publish(p, &d.kernel);
        if let Some(rev) = &revision {
            let h = rev.header;
            p.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
        }
        let spent = start.elapsed();
        let (size, pairs) = revision.map_or((0, 0), |r| (r.size(), r.replaces.len()));
        (spent, size, pairs)
    };
    let moves = 300;
    let mut rounds: [Vec<Duration>; 2] = [Vec::new(), Vec::new()];
    let mut bytes = [0usize; 2];
    let mut pairs = [0usize; 2];
    for round in 0..9 {
        let mut runs = [boot(false), boot(true)];
        let mut spent = [Duration::ZERO; 2];
        for i in 1..=moves {
            let top = 40. * f64::from(i);
            for k in [round % 2, 1 - round % 2] {
                let (t, size, n) = step(&mut runs[k], top);
                spent[k] += t;
                if round == 0 {
                    bytes[k] += size;
                    pairs[k] += n;
                }
            }
        }
        for k in 0..2 {
            rounds[k].push(spent[k]);
        }
    }
    let median = |v: &mut Vec<Duration>| {
        v.sort();
        v[v.len() / 2]
    };
    let (off, on) = (median(&mut rounds[0]), median(&mut rounds[1]));
    let per = |d: Duration| d.as_secs_f64() * 1e6 / f64::from(moves);
    println!(
        "ROW_PAIRING off {:.2} us/move, on {:.2} us/move ({:+.2}%); bytes off {} on {} ({:+} B, {} pairs, {:.1} B/pair)",
        per(off),
        per(on),
        100. * (per(on) / per(off) - 1.),
        bytes[0],
        bytes[1],
        bytes[1] as i64 - bytes[0] as i64,
        pairs[1],
        (bytes[1] - bytes[0]) as f64 / pairs[1].max(1) as f64,
    );
}

/// Every receipt and revision of a run with pairing off, as encoded on the wire.
fn off_digest(run: &Run) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            hash = (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for r in &run.receipts {
        let fields = (
            r.epoch,
            &r.created,
            &r.destroyed,
            &r.touched,
            r.layout_invalidated,
            &r.display_changed,
            &r.renewed,
        );
        eat(format!("{fields:?}").as_bytes());
    }
    for r in &run.revisions {
        eat(&serde_json::to_vec(r).unwrap());
    }
    hash
}

fn off_is_mains(on: bool) {
    for (name, case) in [
        ("plain", Case::Plain),
        ("images", Case::Images),
        ("arms", Case::Arms),
        ("refused", Case::Refused),
    ] {
        let baseline = off_digest(&run(case, false, &steps()));
        let digest = off_digest(&run(case, on, &steps()));
        println!("OFF_DIGEST {name} {digest:016x}");
        assert_eq!(digest, baseline, "{name}: the receipts or revisions differ from main's");
    }
}

#[test]
fn pairing_off_publishes_mains_receipts_and_revisions() {
    off_is_mains(false);
}

/// Seed: pairs that reach what a run with pairing off publishes.
#[test]
#[should_panic(expected = "plain: the receipts or revisions differ from main's")]
fn seeded_pairs_in_the_off_publication() {
    off_is_mains(true);
}

/// The law: a one-row move compares one pair per row it builds, and the
/// comparison visits each node of the two rows once, in step (`texts + 1`
/// steps a pair, the column and its texts), whatever the list's length or the rows
/// it keeps. Counted at rows of 2 and 23 texts (3 and 24 nodes) and lists of 400 and 3,200;
/// development builds count.
#[cfg(debug_assertions)]
#[test]
fn pairing_compares_each_node_of_the_two_rows_once() {
    let mut counted = Vec::new();
    for texts in [2usize, 23] {
        for items in [400usize, 3200] {
            let mut d = ListDriver::boot(Case::RowsOf { items, texts }, true);
            let mut pairs = 0;
            for i in 1..=40 {
                let (receipt, _) = d.move_to(40. * f64::from(i), PORT_MAIN);
                pairs += pairs_of(&d.kernel, &receipt).len();
            }
            let nodes = d.compare_steps;
            println!("PAIR_LAW texts {texts} items {items}: {nodes} nodes compared, {pairs} pairs");
            assert!(pairs > 0, "the moves built rows");
            assert_eq!(nodes, pairs * (texts + 1), "each node of both rows once");
            counted.push(pairs);
        }
    }
    assert!(
        counted.windows(2).all(|w| w[0] == w[1]),
        "the list's length and the row's size change no count of rows: {counted:?}"
    );
}

/// The Swift reader, generated from the catalogue without the sparse colour
/// rows, numbers the row pairs as the Rust catalogue this host links does.
#[test]
fn the_swift_reader_numbers_the_row_pairs_as_rust_does() {
    let rust = exact_scene::Array::Replaces as u32;
    let case = format!("case `replaces` = {rust}\n");
    assert!(exact_scene::SWIFT.contains(&case), "Swift lacks `{}`", case.trim());
    assert_eq!(exact_scene::Array::of(rust), Some(exact_scene::Array::Replaces));
}
