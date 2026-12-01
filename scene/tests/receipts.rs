//! The retained producer is judged by the whole-walk definition after every kernel turn.
#[path = "receipts/product.rs"]
mod product;
#[path = "../../engine/host/tests/support/receipt_reference.rs"]
mod reference;
use exact_kernel::{Kernel, NodeType, Offer, Op, PropId, StyleId, StyleProps, StyleValue};
use exact_scene::*;

// Exhaustive fields make a changed kernel operation vocabulary reopen the product.
fn operation(op: &Op) -> usize {
    match op {
        Op::CreateView { id: _, node_type: _ } => 0,
        Op::DestroyView { id: _ } => 1,
        Op::SetProp { id: _, prop: _, value: _ } => 2,
        Op::ClearProp { id: _, prop: _ } => 3,
        Op::SetStyle { id: _, patch: _ } => 4,
        Op::ClearStyle { id: _, mask: _, written: _ } => 5,
        Op::SetChildren { id: _, children: _ } => 6,
        Op::AttachRoot { id: _ } => 7,
        Op::SetLooks { id: _, looks: _ } => 8,
    }
}
fn text(id: u32, value: &str) -> Op {
    Op::SetProp { id, prop: PropId::Text, value: value.into() }
}
fn style(id: u32, field: StyleId, value: StyleValue) -> Op {
    let mut patch = StyleProps::default();
    patch.set_dynamic(field, &value).unwrap();
    Op::SetStyle { id, patch: Box::new(patch) }
}
fn fixture() -> Kernel {
    let mut k = Kernel::with_monospace();
    let mut ops: Vec<_> = (1..=7)
        .map(|id| Op::CreateView {
            id,
            node_type: if id >= 4 { NodeType::Text } else { NodeType::View },
        })
        .collect();
    ops.extend([
        Op::SetChildren { id: 1, children: vec![2, 3] },
        Op::SetChildren { id: 2, children: vec![4, 5] },
        Op::SetChildren { id: 3, children: vec![6, 7] },
        text(4, "four"),
        text(5, "five"),
        text(6, "six"),
        text(7, "seven"),
        Op::AttachRoot { id: 1 },
    ]);
    for op in &ops {
        assert!(operation(op) < 9);
    }
    k.apply(0, 0, &ops).unwrap();
    k.compute_layout(1, Offer::definite(300., 500.)).unwrap();
    k
}
fn ack(r: &Revision) -> Acknowledgement {
    Acknowledgement::new(r.header.session, r.header.revision, r.header.generation)
}
fn bytes(r: &Option<Revision>) -> Vec<u8> {
    serde_json::to_vec(r).unwrap()
}
struct Differential {
    actual: Producer,
    reference: reference::Producer,
    turns: usize,
}
impl Differential {
    fn new() -> Self {
        Self {
            actual: Producer::new(1, 1).unwrap(),
            reference: reference::Producer::new(1, 1).unwrap(),
            turns: 0,
        }
    }
    fn turn(&mut self, k: &Kernel, take: bool) -> Option<Revision> {
        self.turn_against(k, k, take)
    }
    fn turn_against(&mut self, k: &Kernel, oracle: &Kernel, take: bool) -> Option<Revision> {
        let facts = Facts::default();
        let mut a = self.actual.publish(k, &facts).unwrap();
        let b = self.reference.publish(oracle, &facts).unwrap();
        if std::env::var_os("EXACT_SCENE_STUB_OMITS_MOVED").is_some() && self.turns > 0 {
            if let Some(r) = &mut a {
                r.nodes.pop();
            }
        }
        assert!(
            bytes(&a) == bytes(&b),
            "turn {}\nactual: {}\nreference: {}",
            self.turns,
            serde_json::to_string(&a).unwrap(),
            serde_json::to_string(&b).unwrap()
        );
        self.turns += 1;
        if take {
            if let Some(r) = &a {
                self.actual.acknowledge(&ack(r)).unwrap();
                self.reference.acknowledge(&ack(r)).unwrap();
            }
        }
        a
    }
}
fn mutation(op: usize) -> Vec<Op> {
    match op {
        0 => vec![text(4, "changed")],
        1 => vec![Op::SetChildren { id: 2, children: vec![5, 4] }],
        2 => vec![
            Op::SetChildren { id: 2, children: vec![5] },
            Op::SetChildren { id: 3, children: vec![6, 4, 7] },
        ],
        3 => vec![style(2, StyleId::Height, StyleValue::Number(95.))],
        4 => vec![style(4, StyleId::BackgroundColor, StyleValue::Text("red".into()))],
        5 => vec![Op::SetProp { id: 4, prop: PropId::AccessibilityLabel, value: "named".into() }],
        6 => vec![Op::ClearProp { id: 4, prop: PropId::AccessibilityLabel }],
        7 => vec![Op::SetProp { id: 4, prop: PropId::TestId, value: "unpublished".into() }],
        8 => vec![
            Op::CreateView { id: 8, node_type: NodeType::Text },
            text(8, "new"),
            Op::SetChildren { id: 3, children: vec![6, 7, 8] },
        ],
        9 => vec![Op::DestroyView { id: 3 }],
        10 => vec![Op::SetChildren { id: 1, children: vec![3, 2] }],
        12 => vec![Op::SetLooks { id: 4, looks: vec![] }],
        13 => vec![Op::ClearStyle {
            id: 2,
            mask: exact_kernel::StyleMask::of(StyleId::Height),
            written: false,
        }],
        14 => vec![style(4, StyleId::Opacity, StyleValue::Number(0.5))],
        _ => vec![Op::SetChildren { id: 1, children: vec![1] }],
    }
}
#[test]
fn generated_kernel_product_equals_the_whole_walk() {
    let started = std::time::Instant::now();
    let mut turns = 0;
    for first in 0..15 {
        for second in 0..15 {
            let mut k = fixture();
            let mut oracle = fixture();
            let mut d = Differential::new();
            d.turn(&k, true);
            for op in [first, second] {
                let ops = mutation(op);
                for op in &ops {
                    assert!(operation(op) < 9);
                }
                let _ = k.apply(0, d.turns as u64, &ops);
                let _ = oracle.apply(0, d.turns as u64, &ops);
                let offer = Offer::definite(300., 500.);
                if k.needs_layout(1, offer).unwrap() {
                    k.compute_layout(1, offer).unwrap();
                }
                oracle.compute_layout(1, offer).unwrap();
                d.turn_against(&k, &oracle, true);
                d.turn_against(&k, &oracle, true);
            }
            turns += d.turns;
        }
    }
    println!("225 words, {turns} turns, {:.3} seconds", started.elapsed().as_secs_f64());
}
#[test]
fn late_acknowledgement_and_refusal_keep_receipts() {
    let mut k = fixture();
    let mut d = Differential::new();
    let first = d.turn(&k, false).unwrap();
    k.apply(0, 2, &[text(4, "late")]).unwrap();
    d.turn(&k, false);
    d.actual.acknowledge(&ack(&first)).unwrap();
    d.reference.acknowledge(&ack(&first)).unwrap();
    let second = d.turn(&k, false).unwrap();
    k.apply(0, 3, &[text(5, "refused")]).unwrap();
    d.actual.refused();
    d.reference.refused();
    let whole = d.turn(&k, true).unwrap();
    assert_eq!(whole.header.whole, 1);
    assert!(whole.header.revision > second.header.revision);
}

#[derive(Clone, Copy, Debug)]
enum Seed {
    Moved,
    FrameParent,
    Descendant,
    Unchanged,
    RefusedCoverage,
}
fn seeded(seed: Seed) -> Result<(), String> {
    let mut k = fixture();
    let mut actual = Producer::new(1, 1)?;
    let mut reference = reference::Producer::new(1, 1)?;
    let first =
        actual.publish(&k, &Facts::default()).expect("unmodified producer publishes").unwrap();
    reference.publish(&k, &Facts::default()).expect("unmodified reference publishes");
    actual.acknowledge(&ack(&first))?;
    reference.acknowledge(&ack(&first))?;
    let ops = match seed {
        Seed::Moved => vec![
            Op::SetChildren { id: 2, children: vec![5] },
            Op::SetChildren { id: 3, children: vec![6, 7, 4] },
        ],
        Seed::FrameParent => vec![style(2, StyleId::Height, StyleValue::Number(95.))],
        Seed::Descendant => vec![Op::DestroyView { id: 3 }],
        Seed::Unchanged => {
            vec![Op::SetProp { id: 4, prop: PropId::TestId, value: "not a row".into() }]
        }
        Seed::RefusedCoverage => vec![text(4, "refused revision")],
    };
    k.apply(0, 2, &ops).unwrap();
    k.compute_layout(1, Offer::definite(300., 500.)).unwrap();
    let a = actual.publish(&k, &Facts::default()).expect("unmodified producer publishes");
    let mut b = reference.publish(&k, &Facts::default()).expect("unmodified reference publishes");
    assert_eq!(bytes(&a), bytes(&b), "unmodified {seed:?}");
    let mut a = a.clone();
    match seed {
        Seed::Moved => a.as_mut().unwrap().nodes.retain(|n| n.node != 4),
        Seed::FrameParent => a.as_mut().unwrap().nodes.retain(|n| n.node != 2),
        Seed::Descendant => a
            .as_mut()
            .unwrap()
            .removals
            .retain(|r| r.table != Table::Node as u32 || r.key as u32 != 7),
        Seed::Unchanged => {
            let mut wrong = first.clone();
            wrong.header.revision += 1;
            wrong.header.base = first.header.revision;
            wrong.header.whole = 0;
            a = Some(wrong);
        }
        Seed::RefusedCoverage => {
            // Advancing acknowledged coverage on a refusal loses the whole resend.
            actual.acknowledge(&ack(a.as_ref().unwrap()))?;
            reference.refused();
            a = actual.publish(&k, &Facts::default())?;
            b = reference.publish(&k, &Facts::default())?;
        }
    }
    if bytes(&a) == bytes(&b) {
        Ok(())
    } else {
        Err(format!("{seed:?}: revision differs from the fresh walk"))
    }
}
#[test]
fn seeded_receipt_violations_are_refused_by_the_same_differential() {
    for seed in
        [Seed::Moved, Seed::FrameParent, Seed::Descendant, Seed::Unchanged, Seed::RefusedCoverage]
    {
        assert!(seeded(seed).is_err(), "{seed:?} escaped");
    }
}
#[test]
fn layout_only_multiple_roots_navigation_and_history_expiry_equal_the_walk() {
    let mut k = fixture();
    let mut d = Differential::new();
    d.turn(&k, true);
    for width in [200., 100., 400.] {
        k.compute_layout(1, Offer::definite(width, 500.)).unwrap();
        d.turn(&k, true);
    }
    k.apply(
        0,
        3,
        &[
            Op::CreateView { id: 9, node_type: NodeType::Text },
            text(9, "another root"),
            Op::AttachRoot { id: 9 },
            Op::SetProp { id: 2, prop: PropId::NavigationBack, value: "back".into() },
            Op::SetProp { id: 4, prop: PropId::NavigationKey, value: "7".into() },
        ],
    )
    .unwrap();
    let visits = [(7, "/detail".into()), (8, "/pending".into())];
    for v in [&visits[..], &visits[..1], &visits[..0]] {
        let facts = Facts { visits: v, ..Facts::default() };
        let a = d.actual.publish(&k, &facts).unwrap();
        let b = d.reference.publish(&k, &facts).unwrap();
        assert!(bytes(&a) == bytes(&b));
        if let Some(r) = a {
            d.actual.acknowledge(&ack(&r)).unwrap();
            d.reference.acknowledge(&ack(&r)).unwrap();
        }
    }
    for n in 0..70 {
        k.apply(0, n, &[text(4, &format!("expired {n}"))]).unwrap();
    }
    d.turn(&k, true);
    k.apply(0, 80, &[text(5, "evicted by empty commits")]).unwrap();
    for n in 0..70 {
        k.apply(0, n, &[]).unwrap();
    }
    d.turn(&k, true);
    for n in 0..70 {
        k.compute_layout(1, Offer::definite(100. + n as f32, 500.)).unwrap();
    }
    d.turn(&k, true);
}

#[test]
fn the_receipt_and_walk_publish_the_same_back_guard_bits() {
    let mut k = fixture();
    k.apply(
        0,
        2,
        &[
            Op::SetProp { id: 2, prop: PropId::NavigationBack, value: "back".into() },
            Op::SetProp { id: 4, prop: PropId::NavigationKey, value: "8".into() },
            Op::SetProp { id: 5, prop: PropId::NavigationKey, value: "7".into() },
        ],
    )
    .unwrap();
    let visits = [(8, "/guarded".into()), (7, "/other".into())];
    let guard = |node, outlet| node == 4 && outlet == 2;
    let unselected = Facts { visits: &visits, ..Facts::default() };
    let selected = Facts { back_guard: Some(&guard), ..unselected };
    let mut d = Differential::new();
    let a = d.actual.publish(&k, &selected).unwrap();
    let b = d.reference.publish(&k, &selected).unwrap();
    assert_eq!(bytes(&a), bytes(&b));
    let revision = a.unwrap();
    let guarded = revision.entries.iter().find(|e| e.visit == 8).unwrap();
    let other = revision.entries.iter().find(|e| e.visit == 7).unwrap();
    assert!(guarded.back_guarded(), "both writers omitted bit 31");
    assert_eq!((guarded.stack_order(), other.order), (0, 1));
    let mut snapshot = Snapshot::default();
    snapshot.apply(&revision).unwrap();
    assert_eq!(snapshot.entries()[0].0.visit, 8);
    assert!(snapshot.inert(guarded.node));
    assert!(!snapshot.inert(other.node));
    let seeded = Producer::new(1, 1).unwrap().publish(&k, &unselected).unwrap();
    assert_ne!(bytes(&seeded), bytes(&b), "comparison accepted discarded guard bits");
}

#[test]
fn a_refused_record_keeps_coverage_and_an_outlet_can_gain_existing_keys() {
    let mut k = fixture();
    let mut d = Differential::new();
    d.turn(&k, true);
    k.apply(
        0,
        2,
        &[Op::SetProp { id: 4, prop: PropId::AccessibilityRole, value: "unsupported-role".into() }],
    )
    .unwrap();
    assert!(d.actual.publish(&k, &Facts::default()).is_err());
    assert!(d.reference.publish(&k, &Facts::default()).is_err());
    k.apply(
        0,
        3,
        &[Op::ClearProp { id: 4, prop: PropId::AccessibilityRole }, text(5, "still covered")],
    )
    .unwrap();
    d.turn(&k, true);
    for (batch, op) in [
        Op::SetProp { id: 4, prop: PropId::NavigationKey, value: "7".into() },
        Op::SetProp { id: 2, prop: PropId::NavigationBack, value: "back".into() },
        Op::ClearProp { id: 2, prop: PropId::NavigationBack },
    ]
    .into_iter()
    .enumerate()
    {
        k.apply(0, batch as u64 + 4, &[op]).unwrap();
        let visits = [(7, "/detail".into())];
        let facts = Facts { visits: &visits, ..Facts::default() };
        let a = d.actual.publish(&k, &facts).unwrap();
        let b = d.reference.publish(&k, &facts).unwrap();
        assert_eq!(bytes(&a), bytes(&b));
        if let Some(r) = a {
            d.actual.acknowledge(&ack(&r)).unwrap();
            d.reference.acknowledge(&ack(&r)).unwrap();
        }
    }
}

#[test]
fn a_recreated_stacking_node_resends_its_side_rows() {
    let mut k = fixture();
    let mut d = Differential::new();
    d.turn(&k, true);
    k.apply(0, 2, &[style(4, StyleId::Opacity, StyleValue::Number(0.5))]).unwrap();
    d.turn(&k, true);
    k.apply(
        0,
        3,
        &[
            Op::DestroyView { id: 4 },
            Op::CreateView { id: 4, node_type: NodeType::Text },
            text(4, "four"),
            style(4, StyleId::Opacity, StyleValue::Number(0.5)),
            Op::SetChildren { id: 2, children: vec![4, 5] },
        ],
    )
    .unwrap();
    k.compute_layout(1, Offer::definite(300., 500.)).unwrap();
    d.turn(&k, true);
}

#[cfg(exact_native)]
#[test]
fn native_cross_node_side_tables_stay_in_sync_with_walk() {
    let publish_both = |d: &mut Differential, k: &Kernel, facts: &Facts| -> Option<Revision> {
        let a = d.actual.publish(k, facts).unwrap();
        let b = d.reference.publish(k, facts).unwrap();
        assert_eq!(
            bytes(&a),
            bytes(&b),
            "turn {}\nactual: {}\nreference: {}",
            d.turns,
            serde_json::to_string(&a).unwrap(),
            serde_json::to_string(&b).unwrap(),
        );
        d.turns += 1;
        if let Some(r) = &a {
            d.actual.acknowledge(&ack(r)).unwrap();
            d.reference.acknowledge(&ack(r)).unwrap();
        }
        a
    };

    // 1. DialogPart preservation on child edit/layout, Dialog.title update, and cleanup on dialog removal.
    {
        let mut k = Kernel::with_monospace();
        k.apply(
            0,
            1,
            &[
                Op::CreateView { id: 1, node_type: NodeType::View },
                Op::CreateView { id: 2, node_type: NodeType::View },
                Op::CreateView { id: 3, node_type: NodeType::Text },
                Op::CreateView { id: 4, node_type: NodeType::Control },
                Op::AttachRoot { id: 1 },
                Op::SetChildren { id: 1, children: vec![2] },
                Op::SetChildren { id: 2, children: vec![3, 4] },
                Op::SetProp { id: 2, prop: PropId::SemanticTag, value: "dialog".into() },
                Op::SetProp { id: 2, prop: PropId::AccessibilityRole, value: "alertdialog".into() },
                Op::SetProp { id: 2, prop: PropId::Id, value: "confirm".into() },
                text(3, "Old title"),
                Op::SetProp { id: 4, prop: PropId::Type, value: "button".into() },
                Op::SetProp { id: 4, prop: PropId::Commandfor, value: "confirm".into() },
                Op::SetProp { id: 4, prop: PropId::Command, value: "close".into() },
            ],
        )
        .unwrap();
        k.compute_layout(1, Offer::definite(390., 844.)).unwrap();
        let mut d = Differential::new();
        let facts = Facts::default();
        publish_both(&mut d, &k, &facts).unwrap();
        assert!(d.actual.snapshot().row::<DialogPart>(4).is_some());

        // Toggle disabled on the dialog's child button: DialogPart must stay intact.
        k.apply(0, 2, &[Op::SetProp { id: 4, prop: PropId::Disabled, value: true.into() }])
            .unwrap();
        let rev = publish_both(&mut d, &k, &facts).unwrap();
        assert!(
            !rev.removals.iter().any(|r| r.table == Table::DialogPart as u32),
            "dialog child edit must not remove DialogPart: {:?}",
            rev.removals
        );
        assert!(d.actual.snapshot().row::<DialogPart>(4).is_some());

        // Layout-only change on child button must also preserve DialogPart.
        k.apply(0, 3, &[style(4, StyleId::Height, StyleValue::Number(44.))]).unwrap();
        k.compute_layout(1, Offer::definite(390., 844.)).unwrap();
        publish_both(&mut d, &k, &facts);
        assert!(d.actual.snapshot().row::<DialogPart>(4).is_some());

        // Edit dialog text child: Dialog.title updates and text DialogPart remains.
        k.apply(0, 4, &[text(3, "New title")]).unwrap();
        publish_both(&mut d, &k, &facts).unwrap();
        assert_eq!(d.actual.snapshot().row::<Dialog>(2).unwrap().1, "New title");
        assert!(d.actual.snapshot().row::<DialogPart>(3).is_some());

        // Clearing dialog status removes both Dialog and descendant DialogPart rows.
        k.apply(
            0,
            5,
            &[
                Op::ClearProp { id: 2, prop: PropId::SemanticTag },
                Op::ClearProp { id: 2, prop: PropId::AccessibilityRole },
            ],
        )
        .unwrap();
        publish_both(&mut d, &k, &facts).unwrap();
        assert!(d.actual.snapshot().row::<Dialog>(2).is_none());
        assert!(d.actual.snapshot().row::<DialogPart>(3).is_none());
        assert!(d.actual.snapshot().row::<DialogPart>(4).is_none());
    }

    // 2. Chrome.title on header descendant edit and Chrome.bar on visits / presented changes.
    {
        let mut k = Kernel::with_monospace();
        k.apply(
            0,
            1,
            &[
                Op::CreateView { id: 1, node_type: NodeType::View },
                Op::CreateView { id: 2, node_type: NodeType::View },
                Op::CreateView { id: 3, node_type: NodeType::View },
                Op::CreateView { id: 4, node_type: NodeType::Text },
                Op::AttachRoot { id: 1 },
                Op::SetChildren { id: 1, children: vec![2] },
                Op::SetChildren { id: 2, children: vec![3] },
                Op::SetChildren { id: 3, children: vec![4] },
                // The outlet that holds the route names Back, as the compiler names the root's.
                Op::SetProp { id: 1, prop: PropId::NavigationBack, value: "back".into() },
                Op::SetProp { id: 2, prop: PropId::NavigationKey, value: "7".into() },
                Op::SetProp { id: 3, prop: PropId::SemanticTag, value: "header".into() },
                Op::SetProp { id: 4, prop: PropId::AccessibilityRole, value: "heading".into() },
                text(4, "Old"),
            ],
        )
        .unwrap();
        k.compute_layout(1, Offer::definite(390., 844.)).unwrap();
        let mut d = Differential::new();
        let root_visits = [(7, "/detail".into())];
        let pushed_visits = [(1, "/".into()), (7, "/detail".into())];
        publish_both(&mut d, &k, &Facts { visits: &root_visits, ..Facts::default() }).unwrap();
        assert_eq!(d.actual.snapshot().row::<Chrome>(2).unwrap().1, "Old");

        // Heading text edit inside header updates Chrome.title without touching the route.
        k.apply(0, 2, &[text(4, "New")]).unwrap();
        publish_both(&mut d, &k, &Facts { visits: &root_visits, ..Facts::default() }).unwrap();
        assert_eq!(d.actual.snapshot().row::<Chrome>(2).unwrap().1, "New");

        // Changing facts.visits so route 2 becomes pushed updates Chrome.bar without any commit.
        publish_both(&mut d, &k, &Facts { visits: &pushed_visits, ..Facts::default() }).unwrap();
        let bar_pushed = d.actual.snapshot().row::<Chrome>(2).unwrap().0.bar;

        // Changing facts.presented so visit 7 is a stack root flips Chrome.bar back.
        let roots_set = std::collections::BTreeSet::from([7]);
        let presented = PresentedStack { route: 1, visits: &[7], roots: &roots_set };
        publish_both(
            &mut d,
            &k,
            &Facts { visits: &pushed_visits, presented: Some(presented), ..Facts::default() },
        );
        let empty_roots = std::collections::BTreeSet::new();
        let presented_pushed = PresentedStack { route: 1, visits: &[1, 7], roots: &empty_roots };
        publish_both(
            &mut d,
            &k,
            &Facts {
                visits: &pushed_visits,
                presented: Some(presented_pushed),
                ..Facts::default()
            },
        );
        assert_eq!(d.actual.snapshot().row::<Chrome>(2).unwrap().0.bar, bar_pushed);
    }

    // 3. SnapArea updates on SnapPort resize and scroll-snap-type changes.
    {
        let mut k = Kernel::with_monospace();
        k.apply(
            0,
            1,
            &[
                Op::CreateView { id: 1, node_type: NodeType::ScrollView },
                Op::CreateView { id: 2, node_type: NodeType::View },
                Op::AttachRoot { id: 1 },
                Op::SetChildren { id: 1, children: vec![2] },
                style(1, StyleId::Width, StyleValue::Number(200.)),
                style(1, StyleId::Height, StyleValue::Number(200.)),
                style(1, StyleId::ScrollSnapType, StyleValue::Text("y mandatory".into())),
                style(2, StyleId::Width, StyleValue::Number(100.)),
                style(2, StyleId::Height, StyleValue::Number(50.)),
                style(2, StyleId::ScrollSnapAlign, StyleValue::Text("center".into())),
            ],
        )
        .unwrap();
        k.compute_layout(1, Offer::definite(390., 844.)).unwrap();
        let mut d = Differential::new();
        let facts = Facts::default();
        publish_both(&mut d, &k, &facts).unwrap();
        assert_eq!(d.actual.snapshot().row::<SnapArea>(2).unwrap().0.y_from, -75.0);

        // Resize SnapPort while fixed-size child's frame is unchanged.
        k.apply(0, 2, &[style(1, StyleId::Height, StyleValue::Number(400.))]).unwrap();
        k.compute_layout(1, Offer::definite(390., 844.)).unwrap();
        publish_both(&mut d, &k, &facts).unwrap();
        assert_eq!(d.actual.snapshot().row::<SnapArea>(2).unwrap().0.y_from, -175.0);

        // Disable snapping on port: SnapArea must be removed.
        k.apply(0, 3, &[style(1, StyleId::ScrollSnapType, StyleValue::Text("none".into()))])
            .unwrap();
        publish_both(&mut d, &k, &facts).unwrap();
        assert!(d.actual.snapshot().row::<SnapArea>(2).is_none());

        // Re-enable snapping on port: SnapArea must be restored.
        k.apply(0, 4, &[style(1, StyleId::ScrollSnapType, StyleValue::Text("y mandatory".into()))])
            .unwrap();
        publish_both(&mut d, &k, &facts).unwrap();
        assert_eq!(d.actual.snapshot().row::<SnapArea>(2).unwrap().0.y_from, -175.0);
    }

    // 4. Invocation target updates when target id moves or target popover role changes.
    {
        let mut k = Kernel::with_monospace();
        k.apply(
            0,
            1,
            &[
                Op::CreateView { id: 1, node_type: NodeType::View },
                Op::CreateView { id: 2, node_type: NodeType::Pressable },
                Op::CreateView { id: 3, node_type: NodeType::View },
                Op::CreateView { id: 4, node_type: NodeType::View },
                Op::AttachRoot { id: 1 },
                Op::SetChildren { id: 1, children: vec![2, 3, 4] },
                Op::SetProp { id: 2, prop: PropId::Commandfor, value: "target".into() },
                Op::SetProp { id: 2, prop: PropId::Command, value: "show-modal".into() },
                Op::SetProp { id: 3, prop: PropId::SemanticTag, value: "dialog".into() },
                Op::SetProp { id: 3, prop: PropId::Id, value: "target".into() },
                Op::SetProp { id: 4, prop: PropId::SemanticTag, value: "dialog".into() },
            ],
        )
        .unwrap();
        k.compute_layout(1, Offer::definite(390., 844.)).unwrap();
        let mut d = Differential::new();
        let facts = Facts::default();
        publish_both(&mut d, &k, &facts).unwrap();
        assert_eq!(d.actual.snapshot().row::<Invocation>(2).unwrap().0.target, 3);

        // Move id="target" from node 3 to node 4 without touching the invoker button.
        k.apply(
            0,
            2,
            &[
                Op::ClearProp { id: 3, prop: PropId::Id },
                Op::SetProp { id: 4, prop: PropId::Id, value: "target".into() },
            ],
        )
        .unwrap();
        publish_both(&mut d, &k, &facts).unwrap();
        assert_eq!(d.actual.snapshot().row::<Invocation>(2).unwrap().0.target, 4);

        // Alert popovertarget refusal propagates when target loses alertdialog role.
        let mut kp = Kernel::with_monospace();
        kp.apply(
            0,
            1,
            &[
                Op::CreateView { id: 1, node_type: NodeType::View },
                Op::CreateView { id: 2, node_type: NodeType::Pressable },
                Op::CreateView { id: 3, node_type: NodeType::View },
                Op::AttachRoot { id: 1 },
                Op::SetChildren { id: 1, children: vec![2, 3] },
                Op::SetProp { id: 2, prop: PropId::Popovertarget, value: "pop".into() },
                Op::SetProp { id: 2, prop: PropId::Popovertargetaction, value: "hide".into() },
                Op::SetProp { id: 3, prop: PropId::Id, value: "pop".into() },
                Op::SetProp { id: 3, prop: PropId::Popover, value: "auto".into() },
                Op::SetProp { id: 3, prop: PropId::AccessibilityRole, value: "alertdialog".into() },
            ],
        )
        .unwrap();
        kp.compute_layout(1, Offer::definite(390., 844.)).unwrap();
        let mut dp = Differential::new();
        let pop_facts =
            Facts { dialog_popovers: Some(exact_scene::read_dialog_popover), ..Facts::default() };
        publish_both(&mut dp, &kp, &pop_facts).unwrap();
        assert_eq!(dp.actual.snapshot().row::<Invocation>(2).unwrap().0.target, 3);
        kp.apply(0, 2, &[Op::ClearProp { id: 3, prop: PropId::AccessibilityRole }]).unwrap();
        assert!(dp.actual.publish(&kp, &pop_facts).is_err());
        assert!(dp.reference.publish(&kp, &pop_facts).is_err());
    }
}

#[cfg(exact_typography)]
#[test]
fn ancestor_text_decoration_line_updates_descendant_text_styles() {
    let mut k = Kernel::with_monospace();
    k.apply(
        0,
        1,
        &[
            Op::CreateView { id: 1, node_type: NodeType::View },
            Op::CreateView { id: 2, node_type: NodeType::View },
            Op::CreateView { id: 3, node_type: NodeType::Text },
            Op::CreateView { id: 4, node_type: NodeType::TextInput },
            Op::CreateView { id: 5, node_type: NodeType::View },
            Op::CreateView { id: 6, node_type: NodeType::Text },
            Op::AttachRoot { id: 1 },
            Op::SetChildren { id: 1, children: vec![2, 5] },
            Op::SetChildren { id: 2, children: vec![3, 4] },
            Op::SetChildren { id: 5, children: vec![6] },
            text(3, "hello"),
            text(6, "moved"),
        ],
    )
    .unwrap();
    k.compute_layout(1, Offer::definite(300., 500.)).unwrap();
    let mut d = Differential::new();
    d.turn(&k, true).unwrap();
    assert_eq!(d.actual.snapshot().row::<TextStyle>(3).unwrap().0.decoration, 0);
    assert_eq!(d.actual.snapshot().row::<TextStyle>(4).unwrap().0.decoration, 0);

    // Setting text-decoration-line on ancestor View(2) updates Text(3) and TextInput(4).
    k.apply(0, 2, &[style(2, StyleId::TextDecorationLine, StyleValue::Text("underline".into()))])
        .unwrap();
    d.turn(&k, true).unwrap();
    assert_eq!(d.actual.snapshot().row::<TextStyle>(3).unwrap().0.decoration, 1);
    assert_eq!(d.actual.snapshot().row::<TextStyle>(4).unwrap().0.decoration, 1);

    // Reparenting View(5) -> Text(6) under decorated View(2) propagates decoration to Text(6).
    k.apply(
        0,
        3,
        &[
            Op::SetChildren { id: 1, children: vec![2] },
            Op::SetChildren { id: 2, children: vec![3, 4, 5] },
        ],
    )
    .unwrap();
    k.compute_layout(1, Offer::definite(300., 500.)).unwrap();
    d.turn(&k, true).unwrap();
    assert_eq!(d.actual.snapshot().row::<TextStyle>(6).unwrap().0.decoration, 1);

    // Clearing text-decoration-line on View(2) clears decoration on all descendants.
    k.apply(
        0,
        4,
        &[Op::ClearStyle {
            id: 2,
            mask: exact_kernel::StyleMask::of(StyleId::TextDecorationLine),
            written: false,
        }],
    )
    .unwrap();
    d.turn(&k, true).unwrap();
    assert_eq!(d.actual.snapshot().row::<TextStyle>(3).unwrap().0.decoration, 0);
    assert_eq!(d.actual.snapshot().row::<TextStyle>(4).unwrap().0.decoration, 0);
    assert_eq!(d.actual.snapshot().row::<TextStyle>(6).unwrap().0.decoration, 0);
}
