//! Row pairs (LLP 1078): with pairing on, a list destroys and builds rows
//! exactly as with it off, and the revision names which removed row root
//! each created one may take its views from. Every pair is checked here by a
//! walk of the consumer's own tables, never by the engine's comparison.
use exact_kernel::{Kernel, Offer};
use exact_runner::{CollectionFeedback, Runner};
use exact_scene_images::*;
use std::collections::{BTreeMap, BTreeSet};

const PLAIN: &str = "component App
  view
    list virtualized=true height=320 width=320 estimated-item-height=40 testId=\"list\"
      for i in range(400) key=i
        column height=40
          text `row ${i}`
          text \"fixed\"
";

const IMAGES: &str = "component App
  view
    list virtualized=true height=320 width=320 estimated-item-height=40 testId=\"list\"
      for i in range(400) key=i
        row height=40
          image `assets/${i}.png` width=10 height=10
          text `row ${i}`
";

/// Rows whose `if` takes either arm: only rows on the same arm pair.
const ARMS: &str = "component App
  view
    list virtualized=true height=320 width=320 estimated-item-height=40 testId=\"list\"
      for i in range(400) key=i
        column height=40
          if i % 3 == 0
            text `third ${i}`
          else
            row
              text `row ${i}`
              text \"other\"
";

/// Every row holds a site today's rule refuses: nothing pairs.
const REFUSED: &str = "component App
  state words = \"\"
  action write(v: string)
    words = v
  view
    list virtualized=true height=320 width=320 estimated-item-height=40 testId=\"list\"
      for i in range(400) key=i
        column height=40
          text `row ${i}`
          input value=words input=write aria-label=\"Name\"
";

/// A list a `scrollIntoView` seeks across more rows than its window.
const SEEK: &str = "component App
  action go(n: number)
    scrollIntoView(\"feed\", n, block=\"start\")
  view
    list id=\"feed\" virtualized=true height=320 width=320 estimated-item-height=40 testId=\"list\"
      for i in range(400) key=i
        column height=40
          text `row ${i}`
          text \"fixed\"
";

/// A list mounted under a dialog. Hostless, the dialog is not presented
/// (showing it is a host's command); its subtree, the list's rows with it,
/// is in the kernel and the scene all the same.
const DIALOG: &str = "component App
  view
    column
      text \"behind\"
      dialog id=\"rows\" aria-label=\"Rows\" width=360 height=360
        list virtualized=true height=320 width=320 estimated-item-height=40 testId=\"list\"
          for i in range(400) key=i
            column height=40
              text `row ${i}`
";

/// One run of `source` through `offsets`, pairing `on` or off: each
/// revision published after each report, and the receipts.
struct Run {
    revisions: Vec<Revision>,
    receipts: Vec<exact_kernel::CommitReceipt>,
    /// The pairs recorded beside each receipt, read when it landed.
    pairs: Vec<Vec<(exact_kernel::NodeKey, exact_kernel::NodeKey)>>,
}

/// The pairs the kernel recorded beside `receipt`'s commit.
fn pairs_of(
    r: &Runner<()>,
    receipt: &exact_kernel::CommitReceipt,
) -> Vec<(exact_kernel::NodeKey, exact_kernel::NodeKey)> {
    let since = r.kernel().replaced_since(receipt.epoch.saturating_sub(1));
    since.filter(|(e, _)| *e == receipt.epoch).flat_map(|(_, p)| p.to_vec()).collect()
}

/// What a plan with a list publishes: its producer's change names the row pairs.
fn publish(p: &mut Producer, kernel: &Kernel) -> Option<Revision> {
    p.publish_paired(kernel, &Facts::default(), &BTreeMap::new()).unwrap()
}

fn run(source: &str, on: bool, offsets: &[f64]) -> Run {
    let plan = contract::compile(source).unwrap();
    let mut r = Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    r.set_row_pairing(on);
    let mut producer = Producer::new(7, 1).unwrap();
    let mut out = Run { revisions: Vec::new(), receipts: Vec::new(), pairs: Vec::new() };
    let mut publish = |r: &mut Runner<()>, out: &mut Run| {
        for root in r.roots() {
            r.kernel_mut().compute_layout(root, Offer::definite(640., 320.)).unwrap();
        }
        if let Some(revision) = publish(&mut producer, r.kernel()) {
            let h = revision.header;
            producer
                .acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation))
                .unwrap();
            out.revisions.push(revision);
        }
    };
    publish(&mut r, &mut out);
    for &top in offsets {
        if top < 0. {
            // A seek to row `-top` by the app's own `scrollIntoView`.
            let receipt = r.act("go", vec![exact_plan::Value::Number(-top)]).unwrap();
            out.pairs.push(pairs_of(&r, &receipt));
            out.receipts.push(receipt);
            publish(&mut r, &mut out);
            continue;
        }
        let c = &r.collections()[0];
        let facts = CollectionFeedback {
            view: c.view,
            revision: c.revision,
            scroll_sequence: c.scroll_sequence + 1,
            offset: top,
            port_cross: 640.,
            port_main: 320.,
            cross: 640.,
            padding: [0.0; 2],
            measurements: vec![],
            focus_view: None,
            interaction_view: None,
        };
        let result = r.collection_feedback(facts).unwrap();
        assert!(result.error.is_none(), "{:?}", result.error);
        for t in result.receipts {
            out.pairs.push(pairs_of(&r, &t.receipt));
            out.receipts.push(t.receipt);
        }
        publish(&mut r, &mut out);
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
    for (name, source, floor, steps) in [
        ("plain", PLAIN, 40, steps()),
        ("images", IMAGES, 40, steps()),
        ("arms", ARMS, 10, steps()),
        ("refused", REFUSED, 0, steps()),
        ("seek", SEEK, 10, seeks()),
        ("dialog", DIALOG, 40, steps()),
    ] {
        let (off, on) = (run(source, false, &steps), run(source, true, &steps));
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
    receipt_pairs: Vec<(exact_kernel::NodeKey, exact_kernel::NodeKey)>,
}

/// Reports at `offsets`; after report `i` the producer publishes when
/// `marks[i]` is `'p'` and the consumer presents it, or `'r'` and the
/// consumer refuses it; `'.'` publishes nothing, so commits coalesce.
fn coalesced(source: &str, offsets: &[f64], marks: &str) -> Coalesced {
    let plan = contract::compile(source).unwrap();
    let mut r = Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    r.set_row_pairing(true);
    let mut producer = Producer::new(7, 1).unwrap();
    let mut out = Coalesced { applied: Vec::new(), refused: Vec::new(), receipt_pairs: Vec::new() };
    let layout = |r: &mut Runner<()>| {
        for root in r.roots() {
            r.kernel_mut().compute_layout(root, Offer::definite(640., 320.)).unwrap();
        }
    };
    layout(&mut r);
    let first = publish(&mut producer, r.kernel()).unwrap();
    let h = first.header;
    producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
    out.applied.push(first);
    for (&top, mark) in offsets.iter().zip(marks.chars()) {
        let c = &r.collections()[0];
        let facts = CollectionFeedback {
            view: c.view,
            revision: c.revision,
            scroll_sequence: c.scroll_sequence + 1,
            offset: top,
            port_cross: 640.,
            port_main: 320.,
            cross: 640.,
            padding: [0.0; 2],
            measurements: vec![],
            focus_view: None,
            interaction_view: None,
        };
        let result = r.collection_feedback(facts).unwrap();
        out.receipt_pairs.extend(result.receipts.iter().flat_map(|t| pairs_of(&r, &t.receipt)));
        layout(&mut r);
        if mark == '.' {
            continue;
        }
        let Some(revision) = publish(&mut producer, r.kernel()) else {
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
    let run = coalesced(PLAIN, &offsets, marks);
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

/// Rows that gain a child when the app shows more.
const MORE: &str = "component App
  state more = false
  action show
    more = true
  view
    list virtualized=true height=320 width=320 estimated-item-height=40 testId=\"list\"
      for i in range(400) key=i
        column height=40
          text `row ${i}`
          if more
            text \"more\"
";

/// One commit pairs a leaving row with an entering one; a second, before the revision is
/// published, gives the entering row a child. The revision covering both names no pair
/// whose two subtrees differ, though the first commit recorded one.
#[test]
fn a_pair_whose_created_row_changed_before_publication_is_not_published() {
    let plan = contract::compile(MORE).unwrap();
    let mut r = Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    r.set_row_pairing(true);
    let mut producer = Producer::new(7, 1).unwrap();
    let layout = |r: &mut Runner<()>| {
        for root in r.roots() {
            r.kernel_mut().compute_layout(root, Offer::definite(640., 320.)).unwrap();
        }
    };
    layout(&mut r);
    let first = publish(&mut producer, r.kernel()).unwrap();
    let h = first.header;
    producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
    let c = &r.collections()[0];
    let facts = CollectionFeedback {
        view: c.view,
        revision: c.revision,
        scroll_sequence: c.scroll_sequence + 1,
        offset: 400.,
        port_cross: 640.,
        port_main: 320.,
        cross: 640.,
        padding: [0.0; 2],
        measurements: vec![],
        focus_view: None,
        interaction_view: None,
    };
    let moved = r.collection_feedback(facts).unwrap();
    let recorded: usize = moved.receipts.iter().map(|t| pairs_of(&r, &t.receipt).len()).sum();
    assert!(recorded > 0, "the move recorded no pair");
    layout(&mut r);
    r.act("show", vec![]).unwrap();
    layout(&mut r);
    let second = publish(&mut producer, r.kernel()).unwrap();
    assert_eq!(second.header.whole, 0, "the covering revision is a change");
    assert!(second.removals.iter().any(|x| x.table == Table::Node as u32), "a row left");
    check_pairs(&[first, second]);
}

/// Rows whose field the app hides and shows again.
const FIELDS: &str = "component App
  state field = true
  state words = \"\"
  action hide
    field = false
  action show
    field = true
  action write(v: string)
    words = v
  view
    list virtualized=true height=320 width=320 estimated-item-height=40 testId=\"list\"
      for i in range(400) key=i
        column height=40
          text `row ${i}`
          if field
            input value=words input=write aria-label=\"Name\"
";

/// The host's report of a window of `port` points at `top`.
fn report_at(r: &Runner<()>, top: f64, port: f64) -> CollectionFeedback {
    let c = &r.collections()[0];
    CollectionFeedback {
        view: c.view,
        revision: c.revision,
        scroll_sequence: c.scroll_sequence + 1,
        offset: top,
        port_cross: 640.,
        port_main: port,
        cross: 640.,
        padding: [0.0; 2],
        measurements: vec![],
        focus_view: None,
        interaction_view: None,
    }
}

/// Three commits before one publication: the app hides the field the published rows hold,
/// a move pairs two rows without one, and the app shows the field again. The held row and
/// the created one then have the same shape, and both hold a field. The first revision and
/// the one covering the three.
fn field_hidden_moved_and_shown() -> (Revision, Revision) {
    let plan = contract::compile(FIELDS).unwrap();
    let mut r = Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    r.set_row_pairing(true);
    let mut producer = Producer::new(7, 1).unwrap();
    let layout = |r: &mut Runner<()>| {
        for root in r.roots() {
            r.kernel_mut().compute_layout(root, Offer::definite(640., 320.)).unwrap();
        }
    };
    layout(&mut r);
    let first = publish(&mut producer, r.kernel()).unwrap();
    let h = first.header;
    producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
    assert!(first.nodes.iter().any(|n| n.kind == Kind::Field as u32), "rows show a field");
    r.act("hide", vec![]).unwrap();
    layout(&mut r);
    let moved = r.collection_feedback(report_at(&r, 400., 320.)).unwrap();
    let recorded: usize = moved.receipts.iter().map(|t| pairs_of(&r, &t.receipt).len()).sum();
    assert!(recorded > 0, "the move paired no row without a field");
    layout(&mut r);
    r.act("show", vec![]).unwrap();
    layout(&mut r);
    let second = publish(&mut producer, r.kernel()).unwrap();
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
    use exact_kernel::{NodeType, Op, PropId};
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
    let mut run = coalesced(PLAIN, &offsets, marks);
    let at = run.applied.iter().position(|r| r.header.whole != 0 && r.header.revision > 1);
    let at = at.expect("the revision after the refusal is whole");
    run.applied[at].replaces = run.refused[0].replaces.clone();
    check_pairs(&run.applied);
}

#[test]
#[should_panic(expected = "the consumer lacks")]
fn seeded_a_pair_from_a_root_made_and_destroyed_inside_one_revision() {
    let (offsets, marks) = walk();
    let mut run = coalesced(PLAIN, &offsets, marks);
    // A row built by one covered commit and destroyed by the next is a
    // chain in the receipts; its root was never published, so a pair from
    // it names a node the consumer never held.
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
    let mut on = run(ARMS, true, &steps());
    // Pair a row on one arm with a created row on the other.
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
    let mut on = run(PLAIN, true, &steps());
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
        let plan = contract::compile(IMAGES).unwrap();
        let mut r =
            Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
        r.set_row_pairing(on);
        let mut p = Producer::new(7, 1).unwrap();
        for root in r.roots() {
            r.kernel_mut().compute_layout(root, Offer::definite(640., 320.)).unwrap();
        }
        let first = publish(&mut p, r.kernel()).unwrap();
        let h = first.header;
        p.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
        (r, p)
    };
    let step = |(r, p): &mut (Runner<()>, Producer), top: f64| -> (Duration, usize, usize) {
        let c = &r.collections()[0];
        let facts = CollectionFeedback {
            view: c.view,
            revision: c.revision,
            scroll_sequence: c.scroll_sequence + 1,
            offset: top,
            port_cross: 640.,
            port_main: 320.,
            cross: 640.,
            padding: [0.0; 2],
            measurements: vec![],
            focus_view: None,
            interaction_view: None,
        };
        let start = Instant::now();
        r.collection_feedback(facts).unwrap();
        for root in r.roots() {
            r.kernel_mut().compute_layout(root, Offer::definite(640., 320.)).unwrap();
        }
        let revision = publish(p, r.kernel());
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
            // Interleaved, and each round starts with the other one.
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

/// Every receipt and revision of a run with pairing off, as `main` encodes
/// them: the receipt's fields before pairs existed, and each revision's
/// JSON, whose empty pair list is not written.
fn off_digest(run: &Run) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            hash = (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for r in &run.receipts {
        let fields = (
            (r.batch, r.root_id, r.epoch, &r.created, &r.destroyed, &r.touched),
            (r.layout_invalidated, &r.exits, &r.handoffs, &r.display_changed),
            (&r.timelines, &r.renewed, &r.revealed),
        );
        eat(format!("{fields:?}").as_bytes());
    }
    for r in &run.revisions {
        eat(&serde_json::to_vec(r).unwrap());
    }
    hash
}

/// The digests `main` printed for these runs, before pairs existed.
const MAINS: [(&str, &str, u64); 4] = [
    ("plain", PLAIN, 0xad38_1021_a388_01e2),
    ("images", IMAGES, 0x4497_bced_4515_527c),
    ("arms", ARMS, 0x106f_8165_f769_2690),
    ("refused", REFUSED, 0xfd7f_c886_3e6a_4e8d),
];

fn off_is_mains(on: bool) {
    for (name, source, main) in MAINS {
        let digest = off_digest(&run(source, on, &steps()));
        println!("OFF_DIGEST {name} {digest:016x}");
        assert_eq!(digest, main, "{name}: the receipts or revisions differ from main's");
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

/// A list of `items` rows, each a column of `texts` texts.
#[cfg(debug_assertions)]
fn rows_of(items: u32, texts: usize) -> String {
    let mut s = format!(
        "component App
  view
    list virtualized=true height=320 width=320 estimated-item-height=40 testId=\"list\"
      for i in range({items}) key=i
        column height=40
"
    );
    for t in 0..texts {
        s.push_str(&format!("          text `{t} ${{i}}`\n"));
    }
    s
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
        for items in [400u32, 3200] {
            let plan = contract::compile(&rows_of(items, texts)).unwrap();
            let mut r =
                Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
            r.set_row_pairing(true);
            let mut pairs = 0;
            for i in 1..=40 {
                let c = &r.collections()[0];
                let facts = CollectionFeedback {
                    view: c.view,
                    revision: c.revision,
                    scroll_sequence: c.scroll_sequence + 1,
                    offset: 40. * f64::from(i),
                    port_cross: 640.,
                    port_main: 320.,
                    cross: 640.,
                    padding: [0.0; 2],
                    measurements: vec![],
                    focus_view: None,
                    interaction_view: None,
                };
                let result = r.collection_feedback(facts).unwrap();

                pairs +=
                    result.receipts.iter().map(|t| pairs_of(&r, &t.receipt).len()).sum::<usize>();
            }
            let nodes = r.row_pair_steps();
            println!("PAIR_LAW texts {texts} items {items}: {nodes} nodes compared, {pairs} pairs");
            assert!(pairs > 0, "the moves built rows");
            // Every row has one shape, so each comparison pairs: as many
            // steps as the pairs' rows have nodes is one comparison a pair.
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
