use crate::counted::Counts;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Limit {
    pub seeks: usize,
    pub returned: usize,
    pub submitted: usize,
}

impl Limit {
    pub const fn apply(d: usize, s: usize, b: usize) -> Self {
        Self {
            seeks: 4 + 6 * d + 6 * s + 3 * b,
            returned: 4 + 8 * d + 8 * s + 4 * b,
            submitted: 2 + 3 * d + 5 * s + 2 * b,
        }
    }

    pub const fn window(e: usize, g: usize) -> Self {
        Self {
            seeks: 8 + 3 * g + 3 * e,
            returned: 10 + 4 * g + 4 * e,
            submitted: 0,
        }
    }

    pub const fn reclaim(r: usize, c: usize) -> Self {
        Self {
            seeks: 5 + 3 * r + 4 * c,
            returned: 5 + 3 * r + 4 * c,
            submitted: 2 * r + c + 1,
        }
    }

    fn observed(work: Counts) -> Self {
        Self {
            seeks: work.seeks,
            returned: work.returned,
            submitted: work.submitted,
        }
    }

    fn add(&mut self, value: Self) {
        self.seeks += value.seeks;
        self.returned += value.returned;
        self.submitted += value.submitted;
    }

    fn check(self, name: &str, actual: Self) -> Result<(), String> {
        for (field, count, limit) in [
            ("seeks", actual.seeks, self.seeks),
            ("returned entries", actual.returned, self.returned),
            ("submitted entries", actual.submitted, self.submitted),
        ] {
            if count > limit {
                return Err(format!("{name}: {count} {field} exceeds {limit}"));
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Work {
    pub actual: Limit,
    pub limit: Limit,
    pub logical_bytes: usize,
    pub commits: usize,
    pub barriers: usize,
    pub maintenance: usize,
    pub receipts: usize,
    pub receipt_bytes: usize,
    pub point_max: Limit,
}

impl Work {
    pub fn record(&mut self, name: &str, counts: Counts, limit: Limit) -> Result<(), String> {
        assert_eq!(
            counts.maintenance,
            usize::from(name == "store maintenance slice"),
            "{name} ran an unexpected number of maintenance calls"
        );
        let actual = Limit::observed(counts);
        limit.check(name, actual)?;
        self.actual.add(actual);
        self.limit.add(limit);
        self.logical_bytes += counts.seek_bytes + counts.returned_bytes + counts.submitted_bytes;
        self.commits += counts.commits;
        self.barriers += counts.barriers;
        self.maintenance += counts.maintenance;
        self.receipts += counts.receipts;
        self.receipt_bytes += counts.receipt_bytes;
        Ok(())
    }

    pub fn through_rest(&self, entry_bytes: usize) {
        self.limit.check("through rest", self.actual).unwrap();
        let Limit {
            seeks,
            returned,
            submitted,
        } = self.limit;
        assert!(
            self.logical_bytes <= (2 * seeks + returned + submitted) * entry_bytes + 6 * submitted
        );
    }
}

pub(super) fn point(work: &mut Work, counts: Counts) -> Result<(), String> {
    work.record("point edit", counts, Limit::apply(1, 0, 0))?;
    work.point_max.seeks = work.point_max.seeks.max(counts.seeks);
    work.point_max.returned = work.point_max.returned.max(counts.returned);
    work.point_max.submitted = work.point_max.submitted.max(counts.submitted);
    if counts.order_submitted != 0 {
        return Err("point edit rewrote an order entry".into());
    }
    Ok(())
}

pub(super) fn page(work: &mut Work, counts: Counts, d: usize) -> Result<(), String> {
    if counts.order_reads != 0 {
        return Err(format!(
            "fill reread {} applied order entries outside its unfilled span",
            counts.order_reads
        ));
    }
    work.record("fill", counts, Limit::apply(d, 1, 0))
}

#[test]
fn seeded_first_sync_work() {
    use crate::{
        counted::Counted,
        durable::{Fault, FaultStore},
        fixture::*,
    };
    use exact_collection::Engine;
    use exact_collection_api::{ApplyReply, Cut, DeltaEdit, Page, Span};
    use exact_store_api::StoreDirectory;
    use exact_store_memory::Directories;
    use std::path::Path;

    let store = Directories::default()
        .open(Path::new("fill work"), 1)
        .unwrap();
    let mut engine = Engine::new(&SCHEMA, FaultStore::new(Counted::new(store))).unwrap();
    let collection = SCHEMA.collection(MESSAGES).unwrap();
    let split = Cut::Before(collection.position(&message("64", 64.0)).unwrap());
    let commit_span = Span {
        hi: split.clone(),
        ..all()
    };
    let ticket = engine
        .source_grant(1)
        .begin_page(MESSAGES, commit_span)
        .unwrap();
    let input = batch(
        1,
        [delta(DeltaEdit::Replace(Page {
            ticket,
            served_position: None,
            rows: (0..64)
                .map(|i| message(&format!("{i:02}"), f64::from(i)))
                .collect(),
        }))],
    );
    assert!(matches!(
        engine.source_grant(1).apply(&input),
        ApplyReply::Accepted(_)
    ));
    engine.store().inner().take();

    engine.store().fault.set(Fault::ScanPrimary);
    let edit = batch(2, [delta(DeltaEdit::Put(message("00", 0.0)))]);
    assert!(matches!(
        engine.source_grant(1).apply(&edit),
        ApplyReply::Accepted(_)
    ));
    let error = point(&mut Work::default(), engine.store().inner().take()).unwrap_err();
    assert_eq!(error, "point edit: 66 returned entries exceeds 12");
    println!("{error}");

    let span = Span { lo: split, ..all() };
    let ticket = engine.source_grant(1).begin_page(MESSAGES, span).unwrap();
    engine.store().inner().take();
    engine.store().fault.set(Fault::ScanPagePrefix);
    let fill = batch(
        3,
        [delta(DeltaEdit::Replace(Page {
            ticket,
            served_position: None,
            rows: vec![message("64", 64.0)],
        }))],
    );
    assert!(matches!(
        engine.source_grant(1).apply(&fill),
        ApplyReply::Accepted(_)
    ));
    let error = page(&mut Work::default(), engine.store().inner().take(), 1).unwrap_err();
    assert_eq!(
        error,
        "fill reread 64 applied order entries outside its unfilled span"
    );
    println!("{error}");
}
