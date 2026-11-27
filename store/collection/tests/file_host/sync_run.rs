use super::{
    sync_clock::{self, Due, Input, Sample},
    sync_data::{archive, retired_row, token, Case, GRANT, RETIRED, VISIBLE},
    sync_reopen::{self, Archive, Ledger},
    sync_store::{SessionStore, StoreTime},
    sync_work::{self, Limit, Work},
};
use crate::{consumer::Consumer, fixture::*};
use exact_collection::Engine;
use exact_collection_api::*;
use exact_store_api::Store;
use std::{
    collections::VecDeque,
    ops::Range,
    time::{Duration, Instant},
};

pub(super) type Session<S> = Engine<'static, SessionStore<S>>;

/// How a first sync's inputs and maintenance are paced.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Pace {
    /// The wall clock places demands and edits; one maintenance slice follows each
    /// accepted commit. A reading, whose history moves with the machine's load.
    Wall,
    /// A counted clock, advanced 8 ms by each background step, places demands and edits;
    /// `slices` maintenance calls follow each accepted commit while it owes work (0 leaves
    /// maintenance to admission's refusals and the end, `usize::MAX` runs it out). The
    /// same commits and maintenance calls on every run and every machine.
    Counted { slices: usize },
}

/// The counted clock's advance a background step.
const TICK: Duration = Duration::from_millis(8);

/// The clock a driver reads: the wall's since the first fill, or the counted one.
enum Clock {
    Wall(Instant),
    Counted(Duration),
}

impl Clock {
    fn now(&self) -> Duration {
        match self {
            Self::Wall(started) => started.elapsed(),
            Self::Counted(now) => *now,
        }
    }

    /// `at`, a reading of the wall, on this clock.
    fn at(&self, at: Instant) -> Duration {
        match self {
            Self::Wall(started) => at.duration_since(*started),
            Self::Counted(now) => *now,
        }
    }
}

pub(super) fn accepted(reply: ApplyReply) -> Ack {
    let ApplyReply::Accepted(ack) = reply else {
        panic!("first sync source refused: {reply:?}");
    };
    ack
}

pub(super) fn setup<S: Store>(store: S) -> Session<S> {
    let mut engine = Engine::new(&SCHEMA, SessionStore::new(store)).unwrap();
    accepted(
        engine.source_grant(GRANT).apply(&batch(
            1,
            (0..RETIRED)
                .map(|index| archive(DeltaEdit::Put(retired_row(index))))
                .chain([archive(DeltaEdit::Mark(Mark {
                    span: all(),
                    coverage: Coverage::Loaded,
                }))]),
        )),
    );
    engine.maintain().unwrap();
    engine.store().take();
    engine
}

pub(super) fn capture<S: Store>(
    engine: &mut Session<S>,
    case: Case,
    ledger: &Ledger,
    rows: Range<usize>,
    durability: Durability,
    grant: u64,
) -> Batch {
    let ticket = engine
        .source_grant(grant)
        .begin_page(MESSAGES, case.span(rows.clone()))
        .unwrap();
    assert_eq!(ticket.captured_seq, ledger.head);
    let next = token(ledger.cursor + rows.len());
    Batch {
        source: CHAT,
        seq: ledger.head + 1,
        state: SourceState::Advance(Advance {
            expected: token(ledger.cursor),
            next: next.clone(),
        }),
        durability,
        deltas: vec![delta(DeltaEdit::Replace(Page {
            ticket,
            served_position: Some(next),
            rows: if case.reverse {
                rows.rev().map(|at| case.row(at, false)).collect()
            } else {
                rows.map(|at| case.row(at, false)).collect()
            },
        }))],
    }
}

pub(super) fn hole<S: Store>(engine: &mut Session<S>, ledger: &mut Ledger, work: &mut Work) {
    let input = batch(
        ledger.head + 1,
        [archive(DeltaEdit::Mark(Mark {
            span: all(),
            coverage: Coverage::Hole,
        }))],
    );
    accepted(engine.source_grant(GRANT).apply(&input));
    ledger.head += 1;
    ledger.archive = Archive::Detached(0);
    let counts = engine.store().take();
    assert_eq!(
        (
            counts.primary_seeks,
            counts.primary_bytes,
            counts.order_reads
        ),
        (0, 0, 0)
    );
    assert!(counts.submitted_bytes <= 4_096);
    work.record(
        "standalone hole",
        counts,
        Limit {
            seeks: 5,
            returned: 5,
            submitted: 5,
        },
    )
    .unwrap();
}

pub(super) fn reclaim<S: Store>(
    engine: &mut Session<S>,
    ledger: &mut Ledger,
    work: &mut Work,
) -> bool {
    let Archive::Detached(first) = ledger.archive else {
        panic!("no detached archive to reclaim");
    };
    let more = engine.reclaim().unwrap();
    let counts = engine.store().take();
    let (r, c) = (counts.order_reads, counts.cut_reads);
    assert!(r + c <= 1_000);
    assert_eq!(
        (counts.primary_seeks, counts.primary_bytes, counts.receipts),
        (0, 0, 0)
    );
    assert!(first + r <= RETIRED, "reclaim repeated a detached position");
    // The cut that governed a preceding slice is carried in its cursor. It
    // can be retired by this slice without another read.
    let carried_cut = usize::from(first != 0);
    work.record("reclaim slice", counts, Limit::reclaim(r, c + carried_cut))
        .unwrap();
    ledger.archive = if more {
        Archive::Detached(first + r)
    } else {
        assert_eq!(first + r, RETIRED);
        Archive::Drained
    };
    more
}

pub(super) struct Run<Io> {
    #[cfg(feature = "observe")]
    pub started: Instant,
    pub work: Work,
    pub bulk: usize,
    pub samples: Vec<Sample>,
    pub barrier: Duration,
    pub rest: Duration,
    pub apply: Duration,
    pub source: Duration,
    pub store: StoreTime,
    pub io: Io,
    pub input_bytes: usize,
    pub live_bytes: usize,
    pub min_packet: usize,
    pub max_packet: usize,
    pub max_record: usize,
    pub held_pages: usize,
    pub most_slices: usize,
    pub slice_bound: usize,
    /// The edits applied, each a strict commit between the pages.
    pub edits: usize,
}

#[derive(Debug)]
pub(super) struct BusyAtRest {
    pub cursor: usize,
    pub page_rows: usize,
    pub packet: usize,
    pub record: usize,
    pub slices: usize,
}

pub(super) struct NativeWorker<S> {
    pub held: fn(&S, usize, usize) -> bool,
    pub accepted_page: fn(&S),
    pub flush_log: fn(&S),
    pub slice_bound: fn(&S) -> u64,
}

struct PageOffer {
    rows: Range<usize>,
    input: Batch,
    capture: u64,
    slices: usize,
    bound: usize,
    last_offer: Option<usize>,
    flush_log: bool,
}

struct Driver<S> {
    case: Case,
    engine: Session<S>,
    ledger: Ledger,
    consumer: Consumer,
    lease: u64,
    work: Work,
    source: Duration,
    apply: Duration,
    min_packet: usize,
    max_packet: usize,
    bulk: usize,
    barrier: Option<Duration>,
    slice_due: bool,
    chunk: usize,
    worker: Option<NativeWorker<S>>,
    page: Option<PageOffer>,
    edits: VecDeque<(Due, Duration)>,
    refills: VecDeque<Due>,
    edit_request: (usize, usize),
    samples: Vec<Sample>,
    max_record: usize,
    held_pages: usize,
    most_slices: usize,
    slice_bound: usize,
    idle: bool,
    blocked: Option<BusyAtRest>,
    clock: Clock,
    per_commit: usize,
    owed: usize,
    edits_applied: usize,
}

impl<S: Store> Driver<S> {
    fn new(
        case: Case,
        mut engine: Session<S>,
        chunk: usize,
        worker: Option<NativeWorker<S>>,
        pace: Pace,
    ) -> Self {
        let demand = demand(Anchor::Start);
        let receipt = engine.open_for(GRANT, demand.clone()).unwrap();
        let lease = receipt.lease;
        let mut consumer = Consumer::default();
        present(&mut engine, &mut consumer, &demand, receipt, false);
        assert!(consumer.answer().unwrap().rows.is_empty());
        engine.store().take();
        Self {
            case,
            engine,
            ledger: Ledger::default(),
            consumer,
            lease,
            work: Work::default(),
            source: Duration::ZERO,
            apply: Duration::ZERO,
            min_packet: usize::MAX,
            max_packet: 0,
            bulk: 0,
            barrier: None,
            slice_due: false,
            chunk,
            worker,
            page: None,
            edits: VecDeque::new(),
            refills: VecDeque::new(),
            edit_request: (0, 0),
            samples: Vec::new(),
            max_record: 0,
            held_pages: 0,
            most_slices: 0,
            slice_bound: 0,
            idle: false,
            blocked: None,
            clock: match pace {
                Pace::Wall => Clock::Wall(Instant::now()),
                Pace::Counted { .. } => Clock::Counted(Duration::ZERO),
            },
            per_commit: match pace {
                Pace::Wall => 1,
                Pace::Counted { slices } => slices,
            },
            owed: 0,
            edits_applied: 0,
        }
    }

    /// Owes the maintenance slices the pace runs after an accepted commit.
    fn accepted_commit(&mut self) {
        self.owed = self.per_commit;
        self.slice_due = self.owed > 0;
    }

    fn fill(&mut self, count: usize, durability: Durability) {
        let rows = self.case.next(self.ledger.cursor, count);
        assert!(!rows.is_empty());
        let start = Instant::now();
        let input = capture(
            &mut self.engine,
            self.case,
            &self.ledger,
            rows.clone(),
            durability.clone(),
            GRANT,
        );
        self.source += start.elapsed();
        self.work
            .record(
                "page capture",
                self.engine.store().take(),
                Limit {
                    seeks: 1,
                    returned: 1,
                    submitted: 0,
                },
            )
            .unwrap();
        self.page = Some(PageOffer {
            rows,
            input,
            capture: self.ledger.head,
            slices: 0,
            bound: 0,
            last_offer: None,
            flush_log: false,
        });
        self.offer();
    }

    fn held(&self, bytes: usize, entries: usize) -> bool {
        self.worker.as_ref().is_some_and(|worker| {
            self.engine
                .store()
                .observe(|s| (worker.held)(s, bytes, entries))
        })
    }

    fn offer(&mut self) {
        let mut page = self.page.take().unwrap();
        assert!(
            page.last_offer.is_none_or(|last| page.slices > last),
            "bulk was offered twice without a slice"
        );
        // A person's edit may have advanced the source. The page and its ticket
        // still describe the same fetch and keep the original conflict stamp.
        page.input.seq = self.ledger.head + 1;
        let held = self.held(0, 0);
        let start = Instant::now();
        let reply = self.engine.source_grant(GRANT).apply(&page.input);
        self.apply += start.elapsed();
        let counts = self.engine.store().take();
        let packet = 4 + 2 * counts.submitted + counts.submitted_bytes;
        self.max_record = self.max_record.max(32 + counts.submitted_bytes);
        self.min_packet = self.min_packet.min(packet);
        self.max_packet = self.max_packet.max(packet);
        assert_eq!((counts.commits, counts.maintenance), (1, 0));
        sync_work::page(&mut self.work, counts, page.rows.len()).unwrap();
        if reply == ApplyReply::Refused(Refusal::Busy) && self.worker.is_some() {
            if self.idle && page.last_offer.is_some() && page.flush_log {
                self.blocked = Some(BusyAtRest {
                    cursor: self.ledger.cursor,
                    page_rows: page.rows.len(),
                    packet,
                    record: 32 + counts.submitted_bytes,
                    slices: page.slices,
                });
                return;
            }
            if page.last_offer.is_none() {
                self.held_pages += 1;
                let worker = self.worker.as_ref().unwrap();
                page.bound = self
                    .engine
                    .store()
                    .observe(worker.slice_bound)
                    .try_into()
                    .unwrap();
                self.slice_bound = self.slice_bound.max(page.bound);
            }
            page.last_offer = Some(page.slices);
            page.flush_log |= !held;
            self.page = Some(page);
            return;
        }
        self.idle = false;
        let ack = accepted(reply);
        assert_eq!(
            (ack.seq, ack.durability),
            (page.input.seq, page.input.durability)
        );
        let rows = page.rows;
        assert_eq!(
            ack.counts,
            Counts {
                inserted: rows.len() as u32,
                ..Counts::default()
            }
        );
        if let Some(worker) = &self.worker {
            self.engine.store().observe(worker.accepted_page);
        }
        self.ledger.accept_captured(rows, page.capture);
        self.most_slices = self.most_slices.max(page.slices);
        self.accepted_commit();
    }

    fn edit(&mut self) -> Option<Duration> {
        let at = if self.case.reverse {
            self.case.rows - 1
        } else {
            0
        };
        let changed = !self.ledger.edited(at);
        let input = batch(
            self.ledger.head + 1,
            [delta(DeltaEdit::Put(self.case.row(at, changed)))],
        );
        let ack = self.engine.source_grant(GRANT).apply(&input);
        let replied = self.clock.at(Instant::now());
        let counts = self.engine.store().take();
        self.edit_request = (
            4 + 2 * counts.submitted + counts.submitted_bytes,
            counts.submitted,
        );
        sync_work::point(&mut self.work, counts).unwrap();
        if ack == ApplyReply::Refused(Refusal::Busy) && self.worker.is_some() {
            assert!(!self.idle, "edit still busy after maintenance reached rest");
            return None;
        }
        let ack = accepted(ack);
        assert_eq!(
            ack.counts,
            Counts {
                edited: 1,
                ..Counts::default()
            }
        );
        assert_eq!((ack.seq, ack.durability), (input.seq, Durability::Strict));
        self.ledger.head = ack.seq;
        self.ledger.edit = Some((at, ack.seq, changed));
        assert_eq!(counts.maintenance, 0);
        self.idle = false;
        self.edits_applied += 1;
        self.accepted_commit();
        Some(replied)
    }

    fn service(&mut self, due: Due) {
        if self.blocked.is_some() {
            return;
        }
        let issued = self.clock.now();
        match due.input {
            Input::Demand => {
                self.refills.push_back(due);
                if self.ledger.cursor > 0 {
                    self.refill();
                }
            }
            Input::Edit => {
                if self.ledger.cursor > 0 && self.edits.is_empty() {
                    if let Some(reply) = self.edit() {
                        self.samples.push(due.reply(issued, reply));
                        return;
                    }
                }
                self.edits.push_back((due, issued));
            }
        }
    }

    fn refill(&mut self) {
        let due = self.refills.pop_front().unwrap();
        let issued = self.clock.now();
        let reply = self.demand(due.at.as_millis());
        self.samples.push(due.reply(issued, reply));
    }

    fn demand(&mut self, due_ms: u128) -> Duration {
        let visible = self
            .case
            .target(self.ledger.cursor, (due_ms / 250).is_multiple_of(2));
        let demand = self.case.demand(visible.clone());
        let previous = self.consumer.answer().unwrap().rows.len();
        let receipt = self
            .engine
            .move_to(self.lease, demand.clone())
            .unwrap()
            .expect("50-row move did not present a receipt");
        let presented = present(&mut self.engine, &mut self.consumer, &demand, receipt, true);
        let answer = self.consumer.answer().unwrap();
        let Anchor::At(at) = &demand.anchor else {
            unreachable!()
        };
        assert_eq!(answer.anchor.as_ref(), Some(at));
        let filled = self.case.filled(self.ledger.cursor);
        let mut found = 0;
        let mut last = None;
        for row in &answer.rows {
            let Value::Number(number) = row.at.position.order[1] else {
                unreachable!()
            };
            let index = number as usize;
            assert!(filled.contains(&index));
            assert!(last.is_none_or(|last| index == last + 1));
            last = Some(index);
            assert_eq!(row.row, self.case.row(index, self.ledger.edited(index)));
            assert_eq!(row.at.position, self.case.position(index));
            assert_eq!(row.at.identity.key, row.at.position.key);
            assert_eq!(row.at.identity.collection, MESSAGES);
            found += usize::from(visible.contains(&index));
        }
        assert_eq!(found, VISIBLE, "demand did not present all 50 rows");
        let cold = if self.case.reverse {
            visible.start.saturating_sub(129)..filled.end.min(visible.end + 51)
        } else {
            visible.start.saturating_sub(51)..filled.end.min(visible.end + 129)
        };
        let cold = cold.start.max(filled.start)..cold.end;
        let e = previous + cold.len();
        let g = self.ledger.pages.range(cold.clone()).count() + 2;
        let counts = self.engine.store().take();
        assert_eq!((counts.publication_attempts, counts.receipts), (1, 1));
        assert!(counts.receipt_bytes <= 128 + 8 * 1_024 + 2 * e * (entry_bytes(self.case) + 32));
        self.work
            .record("window move", counts, Limit::window(e, g))
            .unwrap();
        self.clock.at(presented)
    }

    fn maintenance(&mut self, flush_log: bool) -> bool {
        if let Some(worker) = &self.worker {
            if flush_log {
                self.engine.store().observe(worker.flush_log);
            }
        }
        let more = self.engine.store().debt();
        self.idle = !more;
        if let Some(page) = &mut self.page {
            page.slices += 1;
            assert!(
                page.slices <= page.bound,
                "bulk exceeded {} slices",
                page.bound
            );
        }
        let counts = self.engine.store().take();
        assert_eq!(counts.maintenance, 1);
        self.work
            .record("store maintenance slice", counts, Limit::default())
            .unwrap();
        more
    }

    fn background(&mut self) -> bool {
        if self.blocked.is_some() {
            return false;
        }
        if let Clock::Counted(now) = &mut self.clock {
            *now += TICK;
        }
        if self.ledger.cursor > 0 && !self.refills.is_empty() {
            self.refill();
        } else if let Some(&(due, issued)) = self.edits.front().filter(|_| self.ledger.cursor > 0) {
            let held =
                self.edit_request.0 != 0 && self.held(self.edit_request.0, self.edit_request.1);
            if !held {
                if let Some(reply) = self.edit() {
                    self.samples.push(due.reply(issued, reply));
                    self.edits.pop_front();
                    return true;
                }
            }
            self.maintenance(!held);
        } else if let Some(page) = &self.page {
            if page.last_offer == Some(page.slices) || self.held(0, 0) {
                self.maintenance(page.flush_log);
            } else {
                self.offer();
            }
        } else if self.ledger.cursor == self.case.rows && self.barrier.is_none() && !self.held(4, 0)
        {
            self.engine.store().barrier();
            self.barrier = Some(self.clock.now());
            let counts = self.engine.store().take();
            assert_eq!((counts.commits, counts.barriers), (1, 1));
            self.work
                .record("strict barrier", counts, Limit::default())
                .unwrap();
        } else if self.slice_due || (self.ledger.cursor == self.case.rows && self.barrier.is_none())
        {
            // Keep the next bulk batch behind the owed work. The queue can
            // still present a demand or attempt a strict edit between slices.
            let more = self.maintenance(false);
            self.owed = self.owed.saturating_sub(1);
            self.slice_due = more
                && (self.owed > 0 || self.worker.is_none() || self.ledger.cursor == self.case.rows);
        } else if self.ledger.cursor != self.case.rows {
            self.bulk += 1;
            let durability = if self.bulk.is_multiple_of(10) {
                Durability::Strict
            } else {
                Durability::Relaxed
            };
            let count = if self.bulk == 2 { 1 } else { self.chunk };
            self.idle = false;
            self.fill(count, durability);
        } else {
            match self.ledger.archive {
                Archive::Loaded => hole(&mut self.engine, &mut self.ledger, &mut self.work),
                Archive::Detached(_) => {
                    reclaim(&mut self.engine, &mut self.ledger, &mut self.work);
                }
                Archive::Drained => return self.maintenance(false),
            }
            self.slice_due = true;
        }
        true
    }
}

fn present<S: Store>(
    engine: &mut Session<S>,
    consumer: &mut Consumer,
    demand: &Demand,
    receipt: Receipt,
    counted: bool,
) -> Instant {
    let lease = receipt.lease;
    let generation = engine.demand_generation(lease).unwrap();
    let bytes = encode(&SCHEMA, &receipt).unwrap();
    consumer
        .apply(
            decode(&SCHEMA, &bytes).unwrap(),
            (GRANT, lease, generation),
            demand,
            consumer.base() + 1,
        )
        .unwrap();
    let presented = Instant::now();
    if counted {
        engine.store().receipt(&bytes);
    }
    assert!(engine
        .return_credit(lease, consumer.base())
        .unwrap()
        .is_none());
    presented
}

fn entry_bytes(case: Case) -> usize {
    case.body_bytes(1) + 3 * 1_024
}

pub(super) fn run<S: Store, Io>(
    case: Case,
    open: impl Fn() -> S,
    meter: impl Fn(&S) -> Io,
) -> Run<Io> {
    run_with_chunk(case, case.chunk(), open, meter)
}

pub(super) fn run_with_chunk<S: Store, Io>(
    case: Case,
    chunk: usize,
    open: impl Fn() -> S,
    meter: impl Fn(&S) -> Io,
) -> Run<Io> {
    run_queued(case, chunk, open, meter, None).unwrap_or_else(|busy| {
        panic!("page at row {} still busy at rest: {} rows, {} request bytes, {} record bytes, {} slices",
            busy.cursor, busy.page_rows, busy.packet, busy.record, busy.slices)
    })
}

pub(super) fn run_queued<S: Store, Io>(
    case: Case,
    chunk: usize,
    open: impl Fn() -> S,
    meter: impl Fn(&S) -> Io,
    worker: Option<NativeWorker<S>>,
) -> Result<Run<Io>, BusyAtRest> {
    run_paced(case, chunk, open, meter, worker, Pace::Wall)
}

/// A first sync whose inputs and maintenance `pace` places.
pub(super) fn run_paced<S: Store, Io>(
    case: Case,
    chunk: usize,
    open: impl Fn() -> S,
    meter: impl Fn(&S) -> Io,
    worker: Option<NativeWorker<S>>,
    pace: Pace,
) -> Result<Run<Io>, BusyAtRest> {
    let mut driver = Driver::new(case, setup(open()), chunk, worker, pace);
    driver.engine.store().observe(&meter);
    let setup_time = driver.engine.store().time();
    driver.engine.store().schedule_maintenance();
    let started = Instant::now();
    if pace == Pace::Wall {
        driver.clock = Clock::Wall(started);
    }
    // One initial batch gives the first demand a runway. Its time is charged
    // to the first inputs, and every later fill and slice passes the queue.
    let runway = chunk.max(VISIBLE + 2);
    // The following one-row page must land on a 100-byte body in either direction.
    let runway = if case.mixed {
        runway - runway % 2
    } else {
        runway
    };
    let first = runway - if case.reverse { 1 } else { 2 };
    driver.fill(first, Durability::Relaxed);
    driver.bulk = 1;
    let rest = sync_clock::drive(
        &mut driver,
        |driver| driver.clock.now(),
        |driver, due| driver.service(due),
        |driver| {
            let before = driver.work.maintenance;
            let more = driver.background();
            assert!(driver.work.maintenance - before <= 1);
            more
        },
    );
    if let Some(blocked) = driver.blocked {
        return Err(blocked);
    }
    let samples = driver.samples;
    sync_clock::verify(&samples, rest).unwrap();
    driver.work.through_rest(entry_bytes(case));
    assert!(driver.min_packet <= 4_096 && driver.max_packet > 4_096);
    let io = driver.engine.store().observe(meter);
    let store = driver.engine.store().time();
    drop(driver.engine);
    let reopened = Engine::new(&SCHEMA, open()).unwrap();
    let cursor = sync_reopen::resume(&reopened, &driver.ledger).unwrap();
    assert_eq!(cursor, case.rows);
    let live_bytes = sync_reopen::verify(&reopened, case, &driver.ledger);
    let input_bytes = (0..case.rows).map(|at| case.body_bytes(at)).sum();
    Ok(Run {
        #[cfg(feature = "observe")]
        started,
        work: driver.work,
        bulk: driver.bulk,
        samples,
        barrier: driver.barrier.unwrap(),
        rest,
        apply: driver.apply,
        source: driver.source,
        store: StoreTime {
            commit: store.commit - setup_time.commit,
            maintenance: store.maintenance - setup_time.maintenance,
        },
        io,
        input_bytes,
        live_bytes,
        min_packet: driver.min_packet,
        max_packet: driver.max_packet,
        max_record: driver.max_record,
        held_pages: driver.held_pages,
        most_slices: driver.most_slices,
        slice_bound: driver.slice_bound,
        edits: driver.edits_applied,
    })
}

#[test]
fn first_sync_controls() {
    use exact_store_api::StoreDirectory;
    use exact_store_file_host::Directory;
    use exact_store_sqlite::SqliteDirectory;

    for rows in [1_000, 8_000] {
        let case = Case {
            rows,
            mixed: false,
            scattered: rows == 8_000,
            reverse: rows == 8_000,
        };
        let directory = Directory::default();
        let files = tempfile::tempdir().unwrap();
        let sqlite = tempfile::tempdir().unwrap();
        let files = run(case, || directory.open(files.path(), 1).unwrap(), |_| ());
        let sqlite = run(
            case,
            || SqliteDirectory::open_exclusive(sqlite.path(), 1).unwrap(),
            |_| (),
        );
        for (backend, result) in [("files", files), ("sqlite", sqlite)] {
            assert!(result.max_record > 0);
            assert_eq!(
                (result.held_pages, result.most_slices, result.slice_bound),
                (0, 0, 0)
            );
            println!(
                "{} {backend}: {:?} / {:?} seeks, returns, writes in {:?} (barrier {:?}), {} bulk, {} inputs, {}/{} input/live bytes, packets {}–{} bytes, source {:?}, apply {:?}, commit {:?}, maintenance {:?}, io {:?}",
                case.label(), result.work.actual, result.work.limit, result.rest, result.barrier, result.bulk,
                result.samples.len(), result.input_bytes, result.live_bytes, result.min_packet, result.max_packet, result.source, result.apply,
                result.store.commit, result.store.maintenance, result.io
            );
        }
    }
}

#[cfg(feature = "observe")]
pub(super) fn reverse_edit_while_bulk_waits<'a>(
    case: Case,
    store: super::sync_meter::Metered<'a, exact_store_file_host::Handle>,
    worker: NativeWorker<super::sync_meter::Metered<'a, exact_store_file_host::Handle>>,
    seed_extra_slice: bool,
) -> Result<(), &'static str> {
    use super::sync_meter::Metered;
    let mut driver = Driver::new(case, setup(store), case.chunk(), Some(worker), Pace::Wall);
    driver.engine.store().schedule_maintenance();
    driver.fill(VISIBLE + 2, Durability::Relaxed);
    assert!(driver.page.is_none(), "edit runway was held");
    driver.fill(case.chunk(), Durability::Relaxed);
    assert!(
        driver.page.is_some(),
        "reverse page did not meet log pressure"
    );

    driver.engine.store().observe(Metered::take);
    if seed_extra_slice {
        driver.maintenance(true);
    }
    if driver.edit().is_none() {
        return Err("16 KiB reverse edit waited behind the held bulk page");
    }
    let (bytes, entries) = driver.edit_request;
    assert!((16_385..=65_536).contains(&bytes) && entries <= 32);
    let io = driver.engine.store().observe(Metered::take).total;
    if io.maintenance_slices != 0 {
        return Err("held reverse edit ran a maintenance slice");
    }
    assert_eq!((io.sync_calls, io.renames, io.directory_syncs), (1, 0, 0));
    assert!(driver.page.is_some());
    driver.demand(0);
    Ok(())
}
