#![cfg(debug_assertions)]

use exact_core::{
    keyed::{KeyedEdit, Scalar},
    scene_delta::CoreCounters,
};
#[path = "keyed/support.rs"]
mod common;
use common::*;

#[test]
fn selective_publication_and_acknowledgement() {
    for n in [10, 100, 1000, 10000] {
        let (mut s, p) = mount(false);
        apply(&mut s, p, (0..n).map(|i| insert(i, i)).collect());
        settle(&mut s);
        for i in [0, n / 2, n - 1] {
            let c = s.collection(p).unwrap();
            let id = c.order().select_logical(i).unwrap();
            let before = s.counters();
            let visits = c.visits();
            apply(
                &mut s,
                p,
                vec![KeyedEdit::Update {
                    id,
                    fields: vec![Scalar::U32(i), Scalar::Utf8("edit".into())],
                }],
            );
            assert_eq!(s.collection(p).unwrap().visits() - visits, 1);
            let layout = s.layout_counters();
            assert_eq!(
                (
                    layout.nodes_measured,
                    layout.containers_laid_out,
                    layout.child_visits
                ),
                (1, 0, 0)
            );
            let after = s.counters();
            assert_eq!(
                (
                    after.arena_row_visits - before.arena_row_visits,
                    after.settlement_row_visits - before.settlement_row_visits
                ),
                (1, 1)
            );
            let rev = s.take_revision().unwrap();
            assert_eq!(rev.delta.records().count(), 1);
            assert_eq!(rev.delta.child_splices().count(), 0);
            let clean: CoreCounters = s.counters();
            assert!(s.take_revision().is_none());
            s.acknowledge(rev.epoch).unwrap();
            assert!(s.take_revision().is_none());
            assert_eq!(clean, s.counters());
        }
    }
}
