use exact_core::{order_tree::CountedOrderTree, SlotId};

#[test]
fn rendered_rank_counts_contributions() {
    let mut tree = CountedOrderTree::default();
    for n in [10, 100, 1_000, 10_000] {
        for i in tree.len()..n {
            tree.insert_at(
                i,
                SlotId {
                    slot: i,
                    generation: 1,
                },
                i % 3,
            )
            .unwrap();
        }
        let mut rank = 0;
        for i in 0..n {
            let id = SlotId {
                slot: i,
                generation: 1,
            };
            assert_eq!(tree.rank_rendered(id).unwrap(), rank);
            for j in 0..i % 3 {
                assert_eq!(tree.select_rendered(rank + j).unwrap(), (id, j));
            }
            rank += i % 3;
        }
    }
}

#[path = "keyed/support.rs"]
mod common;
use common::*;
use exact_core::{
    keyed::{KeyedEdit, Scalar},
    CoreFault, CoreVerdict, RefusalCause,
};

#[test]
fn duplicate_handles_and_transactional_refusal() {
    let (mut s, p) = mount(true);
    apply(&mut s, p, (0..100).map(|i| insert(i, 7)).collect());
    settle(&mut s);
    let ids: Vec<_> = s.collection(p).unwrap().iter().collect();
    s.turn(|t| t.set_local_count(p, ids[1], 81)).unwrap();
    let stale = receipt(&s, p, vec![KeyedEdit::Delete(ids[1])]);
    apply(
        &mut s,
        p,
        vec![
            KeyedEdit::Delete(ids[0]),
            KeyedEdit::Move {
                id: ids[1],
                dest_after_removal: 48,
            },
        ],
    );
    let c = s.collection(p).unwrap();
    assert_eq!(c.order().select_logical(48).unwrap(), ids[1]);
    assert_eq!(c.row(ids[1]).unwrap().local_count, 81);
    assert_eq!(s.reader().get(ids[1]).unwrap().text, "Note 7 at 48 (81)");
    let old = c.base();
    let epoch = s.reader().epoch();
    let refused = Err(CoreVerdict::Refused(RefusalCause::Fault(
        CoreFault::StaleBase,
    )));
    assert_eq!(s.turn(|t| t.apply_keyed(stale)), refused);
    let r = receipt(
        &s,
        p,
        vec![KeyedEdit::Delete(ids[1]), KeyedEdit::Delete(ids[0])],
    );
    assert_eq!(s.turn(|t| t.apply_keyed(r)), refused);
    assert_eq!(s.reader().epoch(), epoch);
    let c = s.collection(p).unwrap();
    assert_eq!(c.base(), old);
    assert_eq!(c.order().select_logical(48).unwrap(), ids[1]);
    assert_eq!(c.row(ids[1]).unwrap().local_count, 81);
}

#[test]
fn position_binding_can_use_a_different_display_expression() {
    let (mut s, p) = mount_with_binding(exact_core::keyed::RowBinding::positioned(
        1,
        |field, count, position| Ok(format!("{position}:{field}:{count}")),
    ));
    apply(&mut s, p, vec![insert(0, 1)]);
    let id = s.collection(p).unwrap().order().select_logical(0).unwrap();
    s.turn(|t| t.set_local_count(p, id, 12)).unwrap();
    apply(&mut s, p, vec![insert(0, 2)]);
    assert_eq!(s.reader().get(id).unwrap().text, "1:Note 1:12");
}

#[test]
fn only_real_position_readers_run_on_head_insert() {
    for positioned in [false, true] {
        let (mut s, p) = mount(positioned);
        apply(&mut s, p, (0..100).map(|i| insert(i, i)).collect());
        #[cfg(debug_assertions)]
        let before = s.collection(p).unwrap().visits();
        apply(&mut s, p, vec![insert(0, 100)]);
        let c = s.collection(p).unwrap();
        #[cfg(debug_assertions)]
        assert_eq!(c.visits() - before, if positioned { 101 } else { 1 });
        let id = c.order().select_logical(100).unwrap();
        assert_eq!(c.row(id).unwrap().fields()[0], Scalar::U32(99));
        if positioned {
            assert_eq!(s.reader().get(id).unwrap().text, "Note 99 at 100 (0)");
        }
    }
}

#[test]
fn moves_splits_and_merges_preserve_both_counts() {
    let mut tree = CountedOrderTree::default();
    let mut oracle = Vec::new();
    let mut seed = 99u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed
    };
    for i in 0..2400 {
        let at = random() as usize % (oracle.len() + 1);
        let id = SlotId {
            slot: i,
            generation: 11,
        };
        let width = random() % 4;
        tree.insert_at(at as u32, id, width).unwrap();
        oracle.insert(at, (id, width));
    }
    for i in 0..4800 {
        let at = random() as usize % oracle.len();
        let (id, w) = oracle.remove(at);
        let start: u32 = oracle[..at].iter().map(|v| v.1).sum();
        let before = tree.counters().tree_steps;
        if i % 2 == 0 {
            let dest = random() as usize % (oracle.len() + 1);
            let rank = oracle[..dest].iter().map(|v| v.1).sum();
            assert_eq!(
                tree.move_to_post_removal(id, dest as u32).unwrap(),
                (start, rank, w)
            );
            oracle.insert(dest, (id, w));
        } else {
            assert_eq!(tree.remove(id).unwrap(), (start, w));
        }
        assert!(tree.counters().tree_steps - before < 128);
    }
    assert!(tree.is_empty());
    #[cfg(debug_assertions)]
    assert!(tree.counters().nodes_split_or_merged > 32);
}

#[test]
fn multi_child_moves_encode_post_removal_rendered_coordinates() {
    use exact_core::splices::*;
    let handle = |slot| SlotId {
        slot,
        generation: 7,
    };
    let mut tree = CountedOrderTree::default();
    let base = SceneBase {
        acknowledged: 0,
        frozen: None,
        head: 0,
    };
    let parent = handle(99);
    let input = PendingSplices::new(base, parent, Default::default());
    let mut edits = Vec::new();
    for (i, ids) in [vec![0], vec![], vec![1, 2, 3], vec![4]]
        .into_iter()
        .enumerate()
    {
        edits.extend(
            tree.insert_contribution(
                i as u32,
                handle(i as u32 + 10),
                ids.into_iter().map(handle).collect(),
            )
            .unwrap(),
        );
    }
    let prefix = coalesce_splices(
        &input,
        TurnSplices {
            base,
            parent,
            head: 1,
            edits: &edits,
            anchors: &[],
        },
    )
    .unwrap();
    let base = SceneBase {
        acknowledged: 1,
        head: 1,
        frozen: None,
    };
    let input = PendingSplices::new(base, parent, prefix.order().clone());
    let mut edits = Vec::new();
    edits.extend(tree.move_contribution(handle(11), 3).unwrap());
    edits.extend(tree.move_contribution(handle(12), 2).unwrap());
    assert_eq!(edits.len(), 1);
    let next = coalesce_splices(
        &input,
        TurnSplices {
            base,
            parent,
            head: 2,
            edits: &edits,
            anchors: &[],
        },
    )
    .unwrap();
    let mut order: Vec<_> = (0..5).map(handle).collect();
    for sp in next.records() {
        let i = sp.index as usize;
        order.splice(i..i + sp.remove_count as usize, sp.inserted_slice);
    }
    assert_eq!(order, [0, 4, 1, 2, 3].map(handle));
}

#[path = "support/notes.rs"]
mod notes;

#[test]
fn notes_draft_survives_back_and_follows_its_key() {
    use exact_core::layout_seam::Constraints;
    let (mut s, p) = mount(false);
    let mut notes = notes::Notes::default();
    apply(&mut s, p, vec![insert(0, 1), insert(1, 2)]);
    let ids: Vec<_> = s.collection(p).unwrap().iter().collect();
    let open = |notes: &mut notes::Notes, s: &mut exact_core::CoreSession, id| {
        notes
            .turn(s, |notes, t| {
                let d = notes.open_note(t, p, id, Constraints::new(64000, 64000))?;
                notes.note_reply(t, d.frame, "source")?;
                Ok(d)
            })
            .unwrap()
    };
    let d = open(&mut notes, &mut s, ids[0]);
    let refused = notes.turn(&mut s, |notes, t| {
        notes.type_note(t, d.frame, "refused draft")?;
        Err::<(), _>(CoreFault::InvalidPhase)
    });
    assert_eq!(
        refused,
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::InvalidPhase
        )))
    );
    assert_eq!(s.reader().get(d.input).unwrap().text, "source");
    assert_eq!(notes.detail().unwrap().input, d.input);

    let limit = s.limits().committed_effects;
    s.limits().committed_effects = 0;
    let aborted = notes.turn(&mut s, |notes, t| {
        notes.type_note(t, d.frame, "aborted draft")?;
        t.propose_effect(1)
    });
    s.limits().committed_effects = limit;
    assert_eq!(
        aborted,
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::AllocationRefused
        )))
    );
    assert_eq!(s.reader().get(d.input).unwrap().text, "source");
    assert!(s.effects().is_empty());
    notes
        .turn(&mut s, |notes, t| notes.back_from_note(t, d.frame))
        .unwrap();
    let d = open(&mut notes, &mut s, ids[0]);
    assert_eq!(s.reader().get(d.input).unwrap().text, "source");
    notes
        .turn(&mut s, |notes, t| {
            notes.type_note(t, d.frame, "draft")?;
            notes.back_from_note(t, d.frame)
        })
        .unwrap();
    for (id, text) in [(ids[1], "source"), (ids[0], "draft")] {
        let d = open(&mut notes, &mut s, id);
        assert_eq!(s.reader().get(d.input).unwrap().text, text);
        notes
            .turn(&mut s, |notes, t| notes.back_from_note(t, d.frame))
            .unwrap();
    }
}

#[test]
fn handle_addressed_move_in_a_ten_thousand_duplicate_run() {
    let (mut s, p) = mount(false);
    apply(&mut s, p, (0..10_000).map(|i| insert(i, 3)).collect());
    let c = s.collection(p).unwrap();
    let first = c.order().select_logical(0).unwrap();
    let kept = c.order().select_logical(1).unwrap();
    s.turn(|t| t.set_local_count(p, kept, 71)).unwrap();
    apply(&mut s, p, vec![KeyedEdit::Delete(first)]);
    let c = s.collection(p).unwrap();
    let before = c.order().counters();
    apply(
        &mut s,
        p,
        vec![KeyedEdit::Move {
            id: kept,
            dest_after_removal: 8_000,
        }],
    );
    let c = s.collection(p).unwrap();
    assert!(c.order().counters().tree_steps - before.tree_steps < 128);
    assert_eq!(c.order().select_logical(8_000).unwrap(), kept);
    assert_eq!(c.row(kept).unwrap().local_count, 71);
}
