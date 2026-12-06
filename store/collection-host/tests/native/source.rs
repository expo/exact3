use super::*;
use crate::queue::{Kind, Queue, Request, Step, Store as QueueStore};
use exact_collection::storage::collection_prefix;
use exact_collection_api::{
    decode, Collection, Delta, DeltaEdit, Field, Holding, Projection, Resume, Row, Scalar,
    SourceState,
};
use exact_store_api::{Bound, Durability, Operation, Range, Space, StoreDirectory};
use exact_store_memory::{Directories, Memory};
use std::{cell::Cell, path::Path, time::Instant};

struct Counted {
    store: std::cell::RefCell<Memory>,
    outcome: Cell<Commit>,
    reads: Cell<usize>,
    coverage_ranges: Cell<usize>,
    job_ranges: Cell<usize>,
    commits: usize,
    busy: usize,
    owing: Cell<bool>,
    maintenance: Cell<usize>,
}

impl Counted {
    fn new() -> Self {
        Self {
            store: std::cell::RefCell::new(
                Directories::default().open(Path::new("queue"), 1).unwrap(),
            ),
            outcome: Cell::new(Commit::None),
            reads: Cell::new(0),
            coverage_ranges: Cell::new(0),
            job_ranges: Cell::new(0),
            commits: 0,
            busy: 0,
            owing: Cell::new(false),
            maintenance: Cell::new(0),
        }
    }
}

impl Source<Counted> {
    fn counted(&self) -> &Counted {
        self.0.store()
    }

    fn point_request<T>(&mut self, coverage_limit: usize, call: impl FnOnce(&mut Self) -> T) -> T {
        let coverage_before = self.counted().coverage_ranges.get();
        let jobs_before = self.counted().job_ranges.get();
        let reply = call(self);
        let coverage = self.counted().coverage_ranges.get() - coverage_before;
        assert!(
            coverage <= coverage_limit,
            "point request used {coverage} coverage ranges, limit {coverage_limit}"
        );
        assert_eq!(
            self.counted().job_ranges.get(),
            jobs_before,
            "a request reloaded reclaim jobs"
        );
        reply
    }
}

impl Store for Counted {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, StoreRefusal> {
        self.reads.set(self.reads.get() + 1);
        self.store.borrow().get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Vec<u8>>>, StoreRefusal> {
        self.reads.set(self.reads.get() + keys.len());
        self.store.borrow().get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StoreRefusal> {
        let Bound::Included(lo) = range.lo else {
            panic!("point request performed a range without an included lower bound: {range:?}");
        };
        let prefix = collection_prefix(1);
        match lo.strip_prefix(prefix.as_slice()) {
            Some([1, ..]) => panic!("point request ranged over the primary family"),
            Some([2, ..]) => panic!("point request ranged over the order family"),
            // The fixture has one order and an empty order prefix (LLP 1172.026.005 §4).
            Some([3, 0, 0, 0, 1]) => {
                assert!(
                    matches!(range.hi, Bound::Included(hi) if hi.starts_with(lo) && hi.len() > lo.len())
                        && range.reverse
                        && range.limit == 1,
                    "point coverage must use a reverse, limit-one predecessor range: {range:?}"
                );
                self.coverage_ranges.set(self.coverage_ranges.get() + 1);
            }
            Some([4]) => {
                let end = [prefix.as_slice(), &[5]].concat();
                assert!(
                    matches!(range.hi, Bound::Excluded(hi) if hi == end)
                        && !range.reverse
                        && range.limit == usize::MAX,
                    "engine open must range over exactly the job family: {range:?}"
                );
                self.job_ranges.set(self.job_ranges.get() + 1);
            }
            _ => panic!("point request performed an unexpected range: {range:?}"),
        }
        self.store.borrow().range(range, visit)
    }

    fn commit(&mut self, batch: &StoreBatch, durability: Durability) -> Result<(), StoreRefusal> {
        let price = batch_price(batch, &self.outcome)?;
        if self.busy > 0 && price.packet > LIGHT {
            self.busy -= 1;
            self.owing.set(true);
            return Err(StoreRefusal::Busy);
        }
        self.store.get_mut().commit(batch, durability)?;
        self.outcome.set(Commit::Accepted(price.packet));
        self.commits += 1;
        Ok(())
    }

    fn maintain(&mut self) -> Result<bool, StoreRefusal> {
        Ok(false)
    }

    fn space(&self) -> Result<Space, StoreRefusal> {
        self.store.borrow().space()
    }
}

impl SourceStore for Counted {
    fn take_commit(&self) -> Commit {
        self.outcome.take()
    }
}

struct Backend(Source<Counted>);

fn apply_points(store: &mut Source<Counted>, bytes: &[u8], light_only: bool) -> Applied<Answer> {
    let batch: Batch = decode(&SCHEMA, bytes).unwrap();
    // Each preparation reads at most one predecessor for the old position and one
    // for the new position. The light probe may perform one additional preparation.
    let per_preparation: usize = batch
        .deltas
        .iter()
        .map(|delta| match delta.edit {
            DeltaEdit::Put(_) => 2,
            DeltaEdit::Remove(_) => 1,
            DeltaEdit::Replace(_) | DeltaEdit::Mark(_) => panic!("expected a point batch"),
        })
        .sum();
    store.point_request(per_preparation * (1 + usize::from(light_only)), |store| {
        store.apply(1, bytes, light_only, &mut false)
    })
}

impl QueueStore for Backend {
    type Reply = Answer;

    fn read(&mut self, bytes: &[u8]) -> Answer {
        self.0.point_request(0, |store| store.read(RESUME, bytes))
    }

    fn barrier(&mut self, _: &[u8]) -> Result<Answer, Answer> {
        Ok(Ok(Vec::new()))
    }

    fn apply(&mut self, bytes: &[u8], light_only: bool) -> Applied<Answer> {
        apply_points(&mut self.0, bytes, light_only)
    }

    fn debt(&self, packet: usize) -> u32 {
        u32::from(self.0.counted().owing.get() && !(1..=LIGHT).contains(&packet))
    }

    fn maintain(&mut self) -> Option<bool> {
        let store = self.0.counted();
        store.owing.set(false);
        store.maintenance.set(store.maintenance.get() + 1);
        Some(false)
    }

    fn reclaim(&mut self) -> Option<bool> {
        None
    }
}

fn input(seq: u64, id: u64, bytes: usize) -> Vec<u8> {
    encode(
        &SCHEMA,
        &Batch {
            source: 1,
            seq,
            state: SourceState::Keep,
            durability: exact_collection_api::Durability::Strict,
            deltas: vec![Delta {
                collection: 1,
                edit: DeltaEdit::Put(Row {
                    shape: 1,
                    version: 1,
                    fields: vec![Value::Unsigned(id), Value::Bytes(vec![0; bytes])],
                }),
            }],
        },
    )
    .unwrap()
}

fn send(queue: &mut Queue<Answer>, ticket: u32, kind: Kind, bytes: Vec<u8>) {
    queue.push(Request {
        ticket,
        kind,
        bytes,
    });
}

fn reply<T: exact_collection_api::Record>(step: Step<Answer>, wanted: u32) -> T {
    let Step::Reply(ticket, Ok(bytes)) = step else {
        panic!("expected reply {wanted}: {step:?}")
    };
    assert_eq!(ticket, wanted);
    decode(&SCHEMA, &bytes).unwrap()
}

#[test]
fn retry_rechecks_the_real_head_between_indivisible_engine_applies() {
    for rows in [1000, 8000] {
        let mut store = Counted::new();
        let collection = SCHEMA.collection(1).unwrap();
        let controls = (100..100 + rows).map(|id| {
            let key =
                exact_collection::storage::primary_key(collection, &[Value::Unsigned(id)]).unwrap();
            Operation::Put(key, Vec::new())
        });
        store
            .store
            .get_mut()
            .commit(&StoreBatch::new(controls).unwrap(), Durability::Strict)
            .unwrap();
        let began = Instant::now();
        store.busy = 1;
        let mut backend = Backend(Source::open(store).unwrap());
        let mut queue = Queue::default();
        send(&mut queue, 1, Kind::Apply, input(1, 1, 4200));
        assert_eq!(queue.step(&mut backend), Step::Progress);
        send(&mut queue, 2, Kind::Apply, input(1, 2, 1));
        send(&mut queue, 3, Kind::Read, 1u32.to_be_bytes().into());
        assert_eq!(reply::<Resume>(queue.step(&mut backend), 3).head, 0);
        assert!(matches!(
            reply::<ApplyReply>(queue.step(&mut backend), 2),
            ApplyReply::Accepted(_)
        ));
        assert_eq!(queue.step(&mut backend), Step::Progress);
        assert_eq!(
            reply::<ApplyReply>(queue.step(&mut backend), 1),
            ApplyReply::Repeated(1),
            "retry accepted stale prepared bytes"
        );
        let key =
            exact_collection::storage::primary_key(collection, &[Value::Unsigned(1)]).unwrap();
        assert!(backend
            .0
            .counted()
            .store
            .borrow()
            .get(&key)
            .unwrap()
            .is_none());
        assert_eq!(backend.0.counted().commits, 1);
        assert_eq!(backend.0.counted().maintenance.get(), 1);
        // One read of the source head and one of the stored fields apart at open, two reads
        // per real preparation, two per resume, two for the light probe and one head read
        // after a retry reaches a repeated sequence.
        assert_eq!(
            backend.0.counted().reads.get(),
            11,
            "point key reads changed during the retry"
        );
        eprintln!(
            "{rows} retained rows: 11 key reads, {} coverage ranges, {} job ranges, 1 commit, 1 maintenance, {:?}",
            backend.0.counted().coverage_ranges.get(),
            backend.0.counted().job_ranges.get(),
            began.elapsed()
        );
    }
}

#[test]
fn real_packet_and_record_limits_price_head_and_point_entries() {
    let attempt = |store: &mut Source<Counted>, body, light_only| {
        apply_points(store, &input(1, 1, body), light_only)
    };
    let began = Instant::now();
    let mut sample = Source::open(Counted::new()).unwrap();
    let Applied::Answer {
        packet: Some(base), ..
    } = attempt(&mut sample, 0, false)
    else {
        panic!("could not price the control point")
    };
    let empty_remaining = LIGHT - base;
    let mut at = Source::open(Counted::new()).unwrap();
    assert!(
        matches!(
            attempt(&mut at, empty_remaining, true),
            Applied::Answer {
                packet: Some(LIGHT),
                ..
            }
        ),
        "4096-byte packet did not pass the held reply"
    );
    let mut over = Source::open(Counted::new()).unwrap();
    assert!(
        matches!(
            attempt(&mut over, empty_remaining + 1, true),
            Applied::Deferred
        ),
        "4097-byte packet passed the held reply"
    );
    assert_eq!(over.counted().commits, 0);

    let cap = 1 << 20;
    // A head, a primary and an order edit. The log header is 28 bytes larger and
    // each of the three entry headers is two bytes smaller than in the packet.
    let remaining = cap - (base + 28 - 6);
    let Applied::Answer {
        packet: None,
        reply: Ok(refused),
    } = attempt(&mut over, remaining + 1, false)
    else {
        panic!("1,048,577 log bytes accepted")
    };
    assert_eq!(
        decode::<ApplyReply>(&SCHEMA, &refused).unwrap(),
        ApplyReply::Refused(Refusal::OversizeBatch(Size {
            actual: (cap + 1) as u64,
            limit: cap as u64
        }))
    );
    assert_eq!(over.counted().commits, 0);
    assert!(matches!(
        attempt(&mut over, remaining, false),
        Applied::Answer {
            packet: Some(_),
            ..
        }
    ));
    assert_eq!(over.counted().commits, 1);

    let mut key = Vec::new();
    1u32.write(&mut key).unwrap();
    vec![Value::Unsigned(1)].write(&mut key).unwrap();
    let lookup = over.point_request(1, |store| store.read(LOOKUP, &key));
    assert_eq!(lookup.unwrap()[0], 1);
    assert_eq!(APPLY, 2);
    eprintln!(
        "packet and record limits: {} coverage ranges across {} opens, {:?}",
        sample.counted().coverage_ranges.get()
            + at.counted().coverage_ranges.get()
            + over.counted().coverage_ranges.get(),
        sample.counted().job_ranges.get()
            + at.counted().job_ranges.get()
            + over.counted().job_ranges.get(),
        began.elapsed()
    );
}

fn check_invalid_repeat(edit: DeltaEdit) {
    static TEXT_SCHEMA: Descriptor<'static> = Descriptor {
        sources: SCHEMA.sources,
        collections: &[Collection {
            id: 1,
            holding: Holding::Windowed,
            shape: 1,
            version: 1,
            fields: &[Field {
                number: 1,
                scalar: Scalar::Text,
                nullable: false,
                apart: None,
            }],
            primary: &[1],
            order: &[Projection {
                field: 1,
                descending: false,
            }],
            prefix_len: 0,
        }],
    };

    let mut store = Source(Engine::new(&TEXT_SCHEMA, Counted::new()).unwrap());
    let mut batch = Batch {
        source: 1,
        seq: 1,
        state: SourceState::Keep,
        durability: exact_collection_api::Durability::Strict,
        deltas: Vec::new(),
    };
    let empty = encode(&TEXT_SCHEMA, &batch).unwrap();
    let apply = |store: &mut Source<Counted>, bytes: &[u8]| {
        store.apply_with_schema(&TEXT_SCHEMA, 1, bytes, false, &mut false)
    };
    let Applied::Answer {
        reply: Ok(bytes),
        packet: Some(_),
    } = apply(&mut store, &empty)
    else {
        panic!("initial delivery must commit");
    };
    assert!(matches!(
        decode::<ApplyReply>(&TEXT_SCHEMA, &bytes).unwrap(),
        ApplyReply::Accepted(_)
    ));

    batch.deltas.push(Delta {
        collection: 1,
        edit,
    });
    let mut input = vec![1, Batch::TAG];
    batch.write(&mut input).unwrap();
    let reads = store.counted().reads.get();
    let Applied::Answer {
        reply,
        packet: None,
    } = apply(&mut store, &input)
    else {
        panic!("repeat must reply without committing a packet");
    };
    assert_eq!(
        reply.map(|bytes| decode::<ApplyReply>(&TEXT_SCHEMA, &bytes).unwrap()),
        Ok(ApplyReply::Repeated(1))
    );
    assert_eq!(store.counted().reads.get(), reads + 1);
    assert_eq!(store.counted().commits, 1);

    let assert_invalid = |store: &mut Source<Counted>, input: &[u8]| {
        assert!(matches!(
            apply(store, input),
            Applied::Answer {
                reply: Err("supply a valid collection batch"),
                packet: None,
            }
        ));
    };
    // Trailing bytes invalidate the frame before it can name a sequence.
    input.push(0);
    assert_invalid(&mut store, &input);
    input.pop();
    assert_eq!(store.counted().reads.get(), reads + 1);

    batch.seq = 2;
    let mut successor = vec![1, Batch::TAG];
    batch.write(&mut successor).unwrap();
    assert_invalid(&mut store, &successor);
    assert_eq!(store.counted().commits, 1);

    store.0.lose_reply();
    assert_invalid(&mut store, &input);
    assert_eq!(store.counted().reads.get(), reads + 2);
}

#[test]
fn repeat_skips_a_1025_byte_remove_key() {
    // Seven bytes of storage framing and two for the text terminator.
    check_invalid_repeat(DeltaEdit::Remove(vec![Value::Text("x".repeat(1016))]));
}

#[test]
fn repeat_skips_a_remove_key_of_the_wrong_type() {
    check_invalid_repeat(DeltaEdit::Remove(vec![Value::Unsigned(7)]));
}

#[test]
fn repeat_skips_a_put_that_fails_projection() {
    check_invalid_repeat(DeltaEdit::Put(Row {
        shape: 1,
        version: 1,
        fields: Vec::new(),
    }));
}
