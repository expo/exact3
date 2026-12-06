use crate::fixture::*;
use exact_collection::Engine;
use exact_collection_api::{ApplyReply, Coverage, Cut, DeltaEdit, Page, Span};
use exact_store_api::{Batch, Durability, Range, Refusal, Space, Store, StoreDirectory, Value};
use exact_store_file_host::{Directory, Handle};
use std::path::Path;
use std::time::Instant;

// The generic checks in the acceptance suite live beside their original callers.
#[allow(dead_code)]
mod point_cases {
    include!("../model/point.rs");

    pub(super) fn real() {
        for (name, schema) in [
            ("messages", &SCHEMA),
            ("mixed", &MIXED_SCHEMA),
            ("messages apart", &APART_SCHEMA),
            ("mixed apart", &MIXED_APART_SCHEMA),
        ] {
            super::with_store(|open| compare("files", name, schema, &open, drop));
        }
    }
}

#[allow(dead_code)]
mod mark_cases {
    include!("../model/marks.rs");

    pub(super) fn real() {
        for schema in [&SCHEMA, &APART_SCHEMA] {
            let mut accepted = 0;
            for variant in 0..6 {
                for drain_at in std::iter::once(None).chain((0..=7).map(Some)) {
                    super::with_store(|open| {
                        accepted += compare(schema, variant, drain_at, &open, drop)
                    });
                }
            }
            assert_eq!(accepted, 378);
            println!("numbered files: {accepted} accepted mark batches");
        }
    }
}

#[allow(dead_code)]
mod page_cases {
    include!("../model/page_candidate.rs");

    pub(super) fn real() {
        for schema in [&SCHEMA, &APART_SCHEMA] {
            for variant in 0..4 {
                super::with_store(|open| {
                    let (accepted, refused) = compare(schema, &open, drop, variant);
                    println!("numbered files: page variant {variant}, {accepted} accepted, {refused} refused");
                });
            }
        }
        super::with_store(|open| projected_pages(open(), drop));
    }
}

mod window_cases {
    include!("../model/window_candidate.rs");

    pub(super) fn real() {
        super::with_store(|open| compare(&open, drop));
    }

    pub(super) fn work(sizes: [u32; 2]) {
        for n in sizes {
            for (distribution, multiplier) in [("sequential", 1), ("scattered", 7919)] {
                super::with_store(|open| {
                    check_work(open(), n, distribution, multiplier, WorkSeed::None).unwrap()
                });
            }
        }
        super::with_store(|open| {
            let error =
                check_work(open(), sizes[0], "sequential", 1, WorkSeed::ReadOverlap).unwrap_err();
            assert_eq!(error, "refill fetched a retained body");
            println!("{error}");
        });
    }
}

mod point_law {
    include!("../model/point_work.rs");

    pub(super) fn real(work: Counts, d: usize) -> Result<(), &'static str> {
        check_apply(
            (
                work.seeks,
                work.returned,
                work.submitted,
                work.order_submitted,
                work.maintenance,
            ),
            d,
        )
    }
}

mod page_law {
    include!("../model/page_work.rs");

    pub(super) fn real(
        work: Work,
        d: usize,
        spans: usize,
        cuts: usize,
    ) -> Result<(), &'static str> {
        check(work, d, spans, cuts)
    }
}

mod marks_law {
    include!("../model/mark_work.rs");

    pub(super) fn real(hole: Counts, slice: Counts) {
        hole_law(hole).unwrap();
        slice_law(slice).unwrap();
    }
}

/// Fields apart against inline on two stores of this backend, a reopen between.
fn apart_cases() {
    let roots = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let directory = Directory::default();
    let open = |apart: bool| open_store(&directory, roots[usize::from(apart)].path());
    let steps = crate::apart::compare(&open, &drop, crate::apart::Seed::None).unwrap();
    println!("files: {steps} steps, fields apart scan as inline");
}

fn with_store(run: impl FnOnce(&dyn Fn() -> StoreHandle)) {
    let root = tempfile::tempdir().unwrap();
    let directory = Directory::default();
    run(&|| open_store(&directory, root.path()));
}

// The comparison models keep several engines on one debug test thread.
struct StoreHandle(Box<Handle>);

fn open_store(directory: &Directory, path: &Path) -> StoreHandle {
    StoreHandle(Box::new(directory.open(path, 1).unwrap()))
}

impl Store for StoreHandle {
    fn opened_durable(&self) -> bool {
        self.0.opened_durable()
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.0.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.0.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.0.range(range, visit)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        self.0.commit(batch, durability)
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.0.maintain()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.0.space()
    }
}

pub(super) fn acceptance() {
    point_cases::real();
    mark_cases::real();
    page_cases::real();
    window_cases::real();
    apart_cases();
}

fn accepted(reply: ApplyReply) {
    assert!(matches!(reply, ApplyReply::Accepted(_)), "{reply:?}");
}

pub(super) fn work() {
    use crate::{
        counted::Counted,
        durable::{Fault, FaultStore},
        marks::{cut, mark, put},
    };
    for n in [1_000, 8_000] {
        with_store(|open| {
            let mut engine = Engine::new(&SCHEMA, FaultStore::new(Counted::new(open()))).unwrap();
            let mut seq = 0;
            for start in (0..n).step_by(1_000) {
                while engine.maintain().unwrap() {}
                seq += 1;
                accepted(engine.source_grant(0).apply(&batch(
                    seq,
                    (start..(start + 1_000).min(n)).map(|i| put(&i.to_string(), f64::from(i))),
                )));
            }
            while engine.maintain().unwrap() {}
            engine.store().inner().take();
            let start = Instant::now();
            let mut body = message("0", 0.0);
            body.fields[4] = exact_collection_api::Value::Text("updated".into());
            seq += 1;
            accepted(
                engine
                    .source_grant(0)
                    .apply(&batch(seq, [delta(DeltaEdit::Put(body))])),
            );
            let point = engine.store().inner().take();
            point_law::real(point, 1).unwrap();
            assert_eq!(point.order_submitted, 0);
            println!("{n} rows, point {:?}: {point:?}", start.elapsed());

            // Same point check, powered by the existing count-violating boundary double.
            engine.store().fault.set(Fault::ScanPrimary);
            seq += 1;
            accepted(
                engine
                    .source_grant(0)
                    .apply(&batch(seq, [put("seed", 0.0)])),
            );
            let seeded = engine.store().inner().take();
            assert_eq!(
                point_law::real(seeded, 1),
                Err("point edit returned entries beyond 4+8d")
            );

            let start = Instant::now();
            let span = Span {
                lo: cut("10", 10.0),
                hi: cut("20", 20.0),
                ..all()
            };
            let ticket = engine.source_grant(1).begin_page(MESSAGES, span).unwrap();
            engine.store().inner().take();
            seq += 1;
            accepted(engine.source_grant(1).apply(&batch(
                seq,
                [delta(DeltaEdit::Replace(Page {
                    ticket,
                    served_position: None,
                    rows: vec![message("15", 15.0)],
                }))],
            )));
            let page = engine.store().inner().take();
            assert!(page.order_reads >= 9 && page.order_reads <= 11);
            page_law::real(page, 12, 1, 2).unwrap();
            println!("{n} rows, page {:?}: {page:?}", start.elapsed());

            let start = Instant::now();
            seq += 1;
            accepted(
                engine
                    .source_grant(0)
                    .apply(&batch(seq, [mark(Cut::Low, Cut::High, Coverage::Hole)])),
            );
            let hole = engine.store().inner().take();
            engine.reclaim().unwrap();
            let slice = engine.store().inner().take();
            assert!(slice.order_reads > 0);
            marks_law::real(hole, slice);
            println!(
                "{n} rows, hole and reclaim {:?}: {hole:?} / {slice:?}",
                start.elapsed()
            );
        });
    }
    window_cases::work([1_000, 8_000]);
}
