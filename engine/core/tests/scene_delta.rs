#[path = "keyed/support.rs"]
mod common;
use common::*;
use exact_core::{
    keyed::KeyedEdit,
    splices::{
        coalesce_splices, ChildOrder, D2Splice, PendingSplices, SceneBase, SpliceEdit, TurnSplices,
    },
    CoreFault, SlotId,
};
fn id(i: u32) -> SlotId {
    SlotId {
        slot: i,
        generation: 3,
    }
}
fn apply_d2(order: &mut Vec<SlotId>, p: SlotId, records: impl IntoIterator<Item = D2Splice>) {
    for r in records {
        assert_eq!(r.parent, p);
        let i = r.index as usize;
        order.splice(i..i + r.remove_count as usize, r.inserted_slice);
    }
}
fn wire(r: &D2Splice) -> Vec<u8> {
    let mut b = vec![9];
    for word in [
        r.parent.slot,
        r.parent.generation,
        r.index,
        r.remove_count,
        r.inserted_slice.len() as u32,
    ] {
        b.extend(word.to_le_bytes());
    }
    for h in &r.inserted_slice {
        b.extend(h.slot.to_le_bytes());
        b.extend(h.generation.to_le_bytes());
    }
    b
}
#[test]
fn two_splices_move_before_ack() {
    let (mut s, p) = mount(false);
    apply(&mut s, p, (0..9).map(|i| insert(i, i)).collect());
    let base_reader = s.reader();
    let prefix = s.take_revision().unwrap();
    let frozen = prefix.delta.encode().unwrap();
    let mut projected = Vec::new();
    apply_d2(&mut projected, p, prefix.delta.child_splices());
    let mut oracle = projected.clone();
    apply(&mut s, p, vec![insert(2, 20), insert(3, 21)]);
    let inserted: Vec<_> = s.collection(p).unwrap().iter().skip(2).take(2).collect();
    oracle.splice(2..2, inserted);
    let removal = oracle.remove(7);
    apply(&mut s, p, vec![KeyedEdit::Delete(removal), insert(7, 22)]);
    let replaced = s.collection(p).unwrap().order().select_logical(7).unwrap();
    oracle.insert(7, replaced);
    let moved = oracle.remove(3);
    oracle.insert(8, moved);
    apply(
        &mut s,
        p,
        vec![KeyedEdit::Move {
            id: moved,
            dest_after_removal: 8,
        }],
    );
    assert!(s.take_revision().is_none());
    assert_eq!(prefix.delta.encode().unwrap(), frozen);
    s.acknowledge(prefix.epoch).unwrap();
    let suffix = s.take_revision().unwrap();
    assert_eq!(suffix.base, prefix.epoch);
    // Independent diff: the two fresh handles at 2/3 straddle a base deletion
    // after the second insertion and the move through the replaced range.
    let expected = vec![
        D2Splice {
            parent: p,
            index: 2,
            remove_count: 0,
            inserted_slice: vec![oracle[2]],
        },
        D2Splice {
            parent: p,
            index: 6,
            remove_count: 1,
            inserted_slice: vec![replaced],
        },
        D2Splice {
            parent: p,
            index: 8,
            remove_count: 0,
            inserted_slice: vec![moved],
        },
    ];
    let suffix_records: Vec<_> = suffix.delta.child_splices().collect();
    assert_eq!(expected, suffix_records);
    let mut image = std::collections::BTreeMap::new();
    for i in 0..base_reader.len() {
        let node = base_reader.node_at(i).unwrap();
        image.insert(
            node.id,
            (node.text.try_string().unwrap(), node.layout.unwrap()),
        );
    }
    let old = image.clone();
    let template = image[&projected[0]].1;
    image.remove(&removal);
    for (id, key) in [(oracle[2], 20), (moved, 21), (replaced, 22)] {
        image.insert(id, (format!("Note {key}"), template));
    }
    image.get_mut(&p).unwrap().1.rect.height = oracle.len() as i32 * template.rect.height;
    for (index, id) in oracle.iter().enumerate() {
        image.get_mut(id).unwrap().1.rect.y = index as i32 * template.rect.height;
    }
    let mut expected_bytes = Vec::new();
    let keys: std::collections::BTreeSet<_> = old.keys().chain(image.keys()).collect();
    for id in keys {
        if image.get(id) == old.get(id) {
            continue;
        }
        let tag = if !image.contains_key(id) {
            8
        } else if old.contains_key(id) {
            5
        } else {
            7
        };
        expected_bytes.push(tag);
        expected_bytes.extend(id.slot.to_le_bytes());
        expected_bytes.extend(id.generation.to_le_bytes());
        if let Some((text, layout)) = image.get(id) {
            expected_bytes.extend((text.len() as u32).to_le_bytes());
            expected_bytes.extend(text.as_bytes());
            let parent = layout.parent.unwrap_or(SlotId {
                slot: u32::MAX,
                generation: 0,
            });
            expected_bytes.extend(parent.slot.to_le_bytes());
            expected_bytes.extend(parent.generation.to_le_bytes());
            for v in [
                layout.rect.x,
                layout.rect.y,
                layout.rect.width,
                layout.rect.height,
                layout.baseline,
                layout.font_size,
            ] {
                expected_bytes.extend(v.to_le_bytes());
            }
            expected_bytes.extend(layout.color.to_le_bytes());
            expected_bytes.extend([layout.direction as u8, layout.display as u8]);
        }
    }
    expected_bytes.extend(expected.iter().flat_map(wire));
    assert_eq!(suffix.delta.encode().unwrap(), expected_bytes);
    apply_d2(&mut projected, p, suffix_records);
    assert_eq!(projected, oracle);
    let head = s.reader().child_order(p);
    assert_eq!(
        (0..head.len())
            .map(|i| head.get(i).unwrap())
            .collect::<Vec<_>>(),
        oracle
    );
}
#[test]
fn overlapping_deletes_required_anchors_and_stale_heads() {
    let base = SceneBase {
        acknowledged: 1,
        frozen: None,
        head: 2,
    };
    let p = id(90);
    let empty = PendingSplices::new(base, p, ChildOrder::default());
    let fresh = coalesce_splices(
        &empty,
        TurnSplices {
            base,
            parent: p,
            anchors: &[],
            edits: &[SpliceEdit::Replace {
                index: 0,
                remove: 0,
                insert: (0..10).map(id).collect(),
            }],
            head: 3,
        },
    )
    .unwrap();
    let base = SceneBase {
        head: 3,
        frozen: Some(3),
        ..base
    };
    let before = PendingSplices::new(base, p, fresh.order().clone());
    let edits = [
        SpliceEdit::Replace {
            index: 2,
            remove: 3,
            insert: vec![],
        },
        SpliceEdit::Replace {
            index: 1,
            remove: 3,
            insert: vec![],
        },
    ];
    let turn = || TurnSplices {
        base,
        parent: p,
        anchors: &[(
            2,
            SlotId {
                slot: 2,
                generation: 3,
            },
        )],
        edits: &edits,
        head: 4,
    };
    let after = coalesce_splices(&before, turn()).unwrap();
    assert_eq!(
        after.records(),
        [D2Splice {
            parent: p,
            index: 1,
            remove_count: 6,
            inserted_slice: vec![]
        }]
    );
    for bad in [
        TurnSplices {
            parent: id(91),
            ..turn()
        },
        TurnSplices {
            base: SceneBase { head: 8, ..base },
            ..turn()
        },
        TurnSplices {
            base: SceneBase {
                acknowledged: 0,
                ..base
            },
            ..turn()
        },
        TurnSplices {
            anchors: &[(
                2,
                SlotId {
                    slot: 2,
                    generation: 2,
                },
            )],
            ..turn()
        },
    ] {
        assert!(matches!(
            coalesce_splices(&before, bad),
            Err(CoreFault::StaleBase)
        ));
    }
    assert_eq!(before.order().len(), 10);
    assert!(before.records().is_empty());
}
#[test]
fn unsent_cancellation_and_quarantine() {
    let (mut s, p) = mount(false);
    settle(&mut s);
    apply(&mut s, p, vec![insert(0, 1)]);
    let h = s.collection(p).unwrap().order().select_logical(0).unwrap();
    apply(&mut s, p, vec![KeyedEdit::Delete(h)]);
    assert!(s.take_revision().is_none());
    apply(&mut s, p, vec![insert(0, 2)]);
    let h = s.collection(p).unwrap().order().select_logical(0).unwrap();
    let sent = s.take_revision().unwrap();
    apply(&mut s, p, vec![KeyedEdit::Delete(h), insert(0, 3)]);
    let new = s.collection(p).unwrap().order().select_logical(0).unwrap();
    assert_ne!(new.slot, h.slot);
    s.acknowledge(sent.epoch).unwrap();
    let suffix = s.take_revision().unwrap();
    assert_eq!(
        suffix.delta.child_splices().collect::<Vec<_>>(),
        [D2Splice {
            parent: p,
            index: 0,
            remove_count: 1,
            inserted_slice: vec![new]
        }]
    );
    s.acknowledge(suffix.epoch).unwrap();
    apply(&mut s, p, vec![insert(1, 4)]);
    let reused = s.collection(p).unwrap().order().select_logical(1).unwrap();
    assert_eq!(reused.slot, h.slot);
    assert_ne!(reused.generation, h.generation);
}
#[cfg(debug_assertions)]
#[test]
fn empty_and_blocked_take_full_tree_walk() {
    use std::time::Instant;

    fn quiet(
        s: &mut exact_core::CoreSession,
        take: impl FnOnce(&mut exact_core::CoreSession) -> bool,
    ) -> bool {
        let before = s.counters();
        take(s) && s.counters() == before
    }
    fn full_walk(s: &mut exact_core::CoreSession) -> bool {
        let reader = s.reader();
        for i in 0..reader.len() {
            std::hint::black_box(reader.node_at(i));
        }
        s.take_revision().is_none()
    }

    for n in [1_000, 10_000] {
        let (mut s, p) = mount(false);
        apply(&mut s, p, (0..n).map(|i| insert(i, i)).collect());
        let flight = s.take_revision().unwrap();
        apply(&mut s, p, vec![insert(n, n)]);
        let start = Instant::now();
        assert!(
            quiet(&mut s, |s| s.take_revision().is_none()),
            "blocked take at {n}"
        );
        println!(
            "{n} rows, blocked take: 0 counted work, {:?}",
            start.elapsed()
        );
        assert!(!quiet(&mut s, full_walk), "blocked-walk seed at {n}");
        s.acknowledge(flight.epoch).unwrap();
        let suffix = s.take_revision().unwrap();
        assert_eq!(suffix.delta.child_splices().next().unwrap().index, n);
        s.acknowledge(suffix.epoch).unwrap();
        let start = Instant::now();
        assert!(
            quiet(&mut s, |s| s.take_revision().is_none()),
            "empty take at {n}"
        );
        println!(
            "{n} rows, empty take: 0 counted work, {:?}",
            start.elapsed()
        );
        assert!(!quiet(&mut s, full_walk), "empty-walk seed at {n}");
    }
}

#[test]
fn returning_a_moved_base_span_elides_the_unsent_permutation() {
    let (mut s, p) = mount(false);
    apply(&mut s, p, (0..10).map(|i| insert(i, i)).collect());
    settle(&mut s);
    let id = s.collection(p).unwrap().order().select_logical(3).unwrap();
    for dest in [7, 3] {
        apply(
            &mut s,
            p,
            vec![KeyedEdit::Move {
                id,
                dest_after_removal: dest,
            }],
        );
    }
    assert!(s.take_revision().is_none());
}

#[test]
fn scene_base_and_source_base_are_independent() {
    let (mut s, p) = mount(false);
    apply(&mut s, p, vec![insert(0, 1)]);
    let before = s.scene_base();
    let candidate = receipt(&s, p, vec![insert(1, 2)]);
    let prefix = s.take_revision().unwrap();
    assert_eq!(
        s.turn(|t| t.apply_keyed_against(before, candidate.clone())),
        Err(exact_core::CoreVerdict::Refused(
            exact_core::RefusalCause::Fault(CoreFault::StaleBase)
        ))
    );
    let base = s.scene_base();
    s.limits().committed_effects = 0;
    let bytes = prefix.delta.encode().unwrap();
    assert!(s
        .turn(|t| {
            t.apply_keyed_against(base, candidate.clone())?;
            t.propose_effect(7)
        })
        .is_err());
    assert_eq!(s.collection(p).unwrap().base(), candidate.base);
    assert_eq!(s.reader().child_order(p).len(), 1);
    assert_eq!(prefix.delta.encode().unwrap(), bytes);
    s.acknowledge(prefix.epoch).unwrap();
    assert!(s.take_revision().is_none());
}

#[test]
fn mixed_static_and_repeated_siblings_share_the_published_parent() {
    use exact_core::{
        keyed::{RowBinding, RowSchema},
        layout_seam::{Constraints, LayoutKind::*},
        CoreSession,
    };
    let mut s = CoreSession::new(5);
    let space = Constraints::new(64000, 64000);
    let (p, first, last) = s
        .turn(|t| {
            let p = t.layout_node("", None, Container, space, Default::default())?;
            let first = t.layout_node("prefix", Some(p), Text, space, Default::default())?;
            t.mount_collection(
                p,
                RowSchema {
                    desc: DESC,
                    key_field: 0,
                },
                RowBinding::text(1),
            )?;
            let last = t.layout_node("suffix", Some(p), Text, space, Default::default())?;
            Ok((p, first, last))
        })
        .unwrap();
    apply(&mut s, p, vec![insert(0, 0), insert(1, 1)]);
    let rows: Vec<_> = s.collection(p).unwrap().iter().collect();
    let mut oracle = Vec::new();
    let published = s.take_revision().unwrap();
    apply_d2(&mut oracle, p, published.delta.child_splices());
    assert_eq!(oracle, [first, rows[0], rows[1], last]);
    s.acknowledge(published.epoch).unwrap();
    s.turn(|t| t.remove(p)).unwrap();
    assert!(s.collection(p).is_none());
    let suffix = s.take_revision().unwrap();
    apply_d2(&mut oracle, p, suffix.delta.child_splices());
    assert!(oracle.is_empty());
    let promoted: Vec<_> = suffix
        .delta
        .records()
        .filter_map(|(_, sp)| sp.and_then(|v| v.inserted))
        .collect();
    assert_eq!(promoted, [first, last, rows[0], rows[1]]);
    #[cfg(debug_assertions)]
    assert_eq!(
        suffix.delta.encode().unwrap().len() as u64
            + published.delta.encode().unwrap().len() as u64,
        s.counters().published_bytes
    );
}
