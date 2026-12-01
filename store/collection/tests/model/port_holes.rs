use crate::{counted::Counted, fixture::*};
use exact_collection::{Engine, View};
use exact_collection_api::*;
use exact_store_api::{Range, Store, StoreDirectory};
use exact_store_memory::{Directories, Memory};
use std::{ops::Bound, path::Path};

type Partition = Engine<'static, Counted<Memory>>;
const GRANT: u64 = 17;
static BY_KEY: Descriptor<'static> = Descriptor {
    sources: &[Source {
        id: CHAT,
        collections: &[MESSAGES],
    }],
    collections: &[Collection {
        order: &[Projection {
            field: 10,
            descending: false,
        }],
        prefix_len: 0,
        ..APART_SCHEMA.collections[0]
    }],
};

fn open(dirs: &Directories, schema: &'static Descriptor<'static>) -> Partition {
    let (store, _) = dirs.open_next(Path::new("port-holes")).unwrap();
    Engine::new(schema, Counted::new(store)).unwrap()
}

fn id(i: usize) -> String {
    format!("{i:04}")
}

fn mark(span: Span, coverage: Coverage) -> Delta {
    delta(DeltaEdit::Mark(Mark { span, coverage }))
}

fn apply(engine: &mut Partition, input: &Batch) -> Ack {
    match engine.source_grant_for(CHAT, GRANT).apply(input) {
        ApplyReply::Accepted(ack) => ack,
        reply => panic!("expected one accepted source turn, got {reply:?}"),
    }
}

fn fill(engine: &mut Partition, prefix: Key, n: usize) {
    let loaded = mark(
        Span {
            prefix,
            lo: Cut::Low,
            hi: Cut::High,
        },
        Coverage::Loaded,
    );
    apply(
        engine,
        &batch(
            1,
            std::iter::once(loaded)
                .chain((0..n).map(|i| delta(DeltaEdit::Put(message(&id(i), i as f64))))),
        ),
    );
}

fn finite_key(i: usize) -> Cut {
    let key = key(&id(i));
    Cut::Before(Position {
        order: key.clone(),
        key,
    })
}

fn stored_charge(prefix: usize, low: usize, high: usize, source: bool) -> usize {
    // Two entries with a versioned coverage key and its state plus generation.
    let cuts = (6 + 19 + prefix + low + 9) + (6 + 19 + prefix + high + 9);
    // The job holds three length-prefixed byte strings and the displaced generation.
    let job = 6 + 15 + (3 * 4 + prefix + low + high + 8);
    let counter = 6 + 7 + 8;
    let head = if source { 6 + 10 + 8 } else { 0 };
    cuts + job + counter + head
}

#[test]
fn hole_marks_charge_by_span() {
    let key_range = Span {
        prefix: vec![],
        lo: finite_key(0),
        hi: finite_key(2_000),
    };
    // Each finite cut has two tags and the four decimal digits twice, each with a
    // two-byte terminator. The whole prefix has one escaped zero and two end tags.
    let finite = 2 + 2 * (4 + 2);
    let prefix = "room\0".len() + 1 + 2;
    for (schema, span, (p, lo, hi)) in [
        (&BY_KEY, key_range, (0, finite, finite)),
        (&APART_SCHEMA, all(), (prefix, 1, 1)),
    ] {
        for from_source in [false, true] {
            let expected = stored_charge(p, lo, hi, from_source);
            let observed = [100, 2_000].map(|n| {
                let mut engine = open(&Directories::default(), schema);
                fill(&mut engine, span.prefix.clone(), n);
                engine.store().take();
                if from_source {
                    apply(&mut engine, &batch(2, [mark(span.clone(), Coverage::Hole)]));
                } else {
                    engine.mark_hole(MESSAGES, &span).unwrap();
                }
                let work = engine.store().take();
                assert_eq!(work.commits, 1);
                assert_eq!(work.submitted_bytes, expected, "span {span:?}, rows {n}");
                assert_eq!(work.submitted, 4 + usize::from(from_source));
                assert_eq!(work.order_reads + work.primary_seeks, 0);
                assert!(expected + 2 * work.submitted + 4 <= 4_096);
                work.submitted_bytes
            });
            assert_eq!(observed, [expected; 2]);
        }
    }
}

fn assert_hole(view: &View) {
    assert_eq!(view.rows().len(), 0);
    assert_eq!(view.anchor, None);
    assert_eq!(view.low.state, EdgeState::Hole);
    assert_eq!(view.high.state, EdgeState::Hole);
    assert_eq!(view.head, 2);
}

#[test]
fn hole_mark_hides_rows_before_reclaim_and_repeats_once() {
    let mut engine = open(&Directories::default(), &APART_SCHEMA);
    fill(&mut engine, all().prefix, 12);
    let ticket = engine
        .source_grant_for(CHAT, GRANT)
        .begin_page(MESSAGES, all())
        .unwrap();
    let lease = engine.open(demand(Anchor::Start)).unwrap();
    assert!(engine.current(lease.lease).unwrap().rows().len() > 0);
    let input = batch(2, [mark(all(), Coverage::Hole)]);
    assert_eq!(apply(&mut engine, &input).seq, 2);
    assert_eq!(engine.current(lease.lease).unwrap().head, 1);
    assert!(engine.take_receipt(lease.lease).unwrap().is_none());

    for i in 0..12 {
        assert_eq!(engine.lookup(MESSAGES, &key(&id(i))).unwrap(), None);
    }
    let span = all();
    for (cut, before) in [(&span.lo, false), (&span.hi, true)] {
        assert_eq!(
            engine.coverage(MESSAGES, &span.prefix, cut, before),
            Ok(Coverage::Hole)
        );
    }
    let updated = engine
        .return_credit(lease.lease, lease.next)
        .unwrap()
        .expect("a leased window refreshes for the committed hole");
    assert_eq!(updated.head, 2);
    assert_hole(engine.current(lease.lease).unwrap());
    engine.close(lease.lease).unwrap();
    let fresh = engine.open(demand(Anchor::End)).unwrap();
    assert_hole(engine.current(fresh.lease).unwrap());
    assert_eq!(row_entries(&engine), [12; 3]);

    engine.store().take();
    assert_eq!(
        engine.source_grant_for(CHAT, GRANT).apply(&input),
        ApplyReply::Repeated(2)
    );
    let stale = delta(DeltaEdit::Replace(Page {
        ticket,
        served_position: None,
        rows: vec![message(&id(0), 0.0)],
    }));
    assert_eq!(
        engine
            .source_grant_for(CHAT, GRANT)
            .apply(&batch(3, [stale])),
        ApplyReply::Refused(Refusal::StaleTicket)
    );
    let work = engine.store().take();
    assert_eq!((work.commits, work.submitted_bytes), (0, 0));
    assert_eq!(engine.resume(CHAT).unwrap().head, 2);
}

fn row_entries(engine: &Partition) -> [usize; 3] {
    let mut counts = [0; 3];
    engine
        .store()
        .store_ref()
        .range(
            Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                limit: usize::MAX,
                reverse: false,
            },
            &mut |key, _| {
                if key.starts_with(b"C\x01") {
                    match key.get(6) {
                        Some(1) => counts[0] += 1,
                        Some(2) => counts[1] += 1,
                        Some(6) => counts[2] += 1,
                        _ => {}
                    }
                }
                true
            },
        )
        .unwrap();
    counts
}

fn reclaim(engine: &mut Partition) -> bool {
    engine.store().take();
    let more = engine.reclaim().unwrap();
    let work = engine.store().take();
    assert!(work.order_reads + work.cut_reads <= 1_000, "{work:?}");
    assert_eq!(work.primary_seeks + work.primary_bytes, 0);
    assert_eq!(work.commits, 1);
    // At most 1,000 pairs with a field key each, at 91 charged bytes per row,
    // plus the cut deletes and the job cursor for this fixed-width fixture.
    assert!((1..=100_000).contains(&work.submitted_bytes), "{work:?}");
    more
}

#[test]
fn hole_reclaim_is_bounded_and_finishes_after_reopen() {
    let dirs = Directories::default();
    let mut engine = open(&dirs, &APART_SCHEMA);
    fill(&mut engine, all().prefix, 2_000);
    apply(&mut engine, &batch(2, [mark(all(), Coverage::Hole)]));
    assert_eq!(row_entries(&engine), [2_000; 3]);
    assert!(reclaim(&mut engine));
    let remaining = row_entries(&engine);
    assert!((1_000..2_000).contains(&remaining[0]), "{remaining:?}");
    assert_eq!(remaining, [remaining[0]; 3]);
    drop(engine);

    let mut engine = open(&dirs, &APART_SCHEMA);
    assert_eq!(engine.resume(CHAT).unwrap().head, 2);
    let mut slices = 1;
    loop {
        slices += 1;
        if !reclaim(&mut engine) {
            break;
        }
        assert!(slices < 4, "reclaim failed to make progress");
    }
    assert_eq!(row_entries(&engine), [0; 3]);
    assert!(!engine.reclaim().unwrap());
    assert!(!engine.maintain().unwrap());
    assert_eq!(engine.resume(CHAT).unwrap().head, 2);
    let receipt = engine.open(demand(Anchor::Start)).unwrap();
    assert_hole(engine.current(receipt.lease).unwrap());
}
