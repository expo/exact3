//! A process stop keeps the cache but does not carry pending writes to the medium.
use super::*;
use crate::native::clean_tests::count;
use crate::native::cuts_tests::selected;

fn put(key: u8) -> Batch {
    Batch::new([Operation::Put(vec![key], vec![key; 5])]).unwrap()
}

/// A common cache history. Replaying or omitting `sync` describes the two media histories.
struct Trace {
    base: Tree,
    slots: u64,
    store: u128,
    anchor: usize,
    anchor_head: Slot,
    previous: usize,
    previous_head: Slot,
    closing: usize,
    before_sync: Vec<NativeOp>,
    sync: NativeOp,
    witness: Option<NativeOp>,
    reopens: Vec<NativeOp>,
    replies: Vec<Vec<NativeOp>>,
    last_close: Vec<NativeOp>,
    after_last_close: Vec<NativeOp>,
}

fn trace_with_replies(opens: usize, completed: bool, reply_count: u8) -> Trace {
    let root = tempfile::tempdir().unwrap();
    let host = plain_host().with_draws(31);
    let mut h = host.create(root.path(), 0, 1).unwrap();
    h.commit(&put(1), Durability::Strict).unwrap();
    host.events.take();
    host.close(h).unwrap();
    println!("close after a strict put: {:?}", count(&host.events.take()));
    let base = Tree::take(root.path());
    let slots = fs::metadata(host.active(root.path()).unwrap().join("0"))
        .unwrap()
        .ino();
    let (selector, files) = selected(&base.image()).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let decoded = read_slots(&files["0"], store).unwrap();
    let anchored = decoded.roots[decoded.anchor].unwrap().generation;
    let heads = decoded
        .heads
        .iter()
        .enumerate()
        .filter_map(|(i, h)| Some((i, (*h)?)));
    let (anchor, anchor_head) = heads
        .clone()
        .filter(|(_, h)| h.root == anchored)
        .min_by_key(|(_, h)| h.generation)
        .unwrap();
    let previous = decoded.view.durable.unwrap();
    let previous_head = decoded.heads[previous].unwrap();

    host.events.take();
    let mut h = host.open(root.path(), 1).unwrap();
    assert_eq!(count(&host.events.take()), Default::default());
    h.commit(&put(2), Durability::Relaxed).unwrap();
    let mut before_sync = host.events.take();
    println!("relaxed reply: {:?}", count(&before_sync));
    if !completed {
        *host.fault.borrow_mut() = Some(Box::new(move |op| match op {
            NativeOp::Sync(n) if *n == slots => Some(io::ErrorKind::Interrupted),
            _ => None,
        }));
    }
    assert_eq!(host.close(h).is_ok(), completed);
    host.fault.borrow_mut().take();
    let close: Vec<_> = host
        .events
        .take()
        .into_iter()
        .filter(NativeOp::changes)
        .collect();
    println!("close after a relaxed put, attempted: {:?}", count(&close));
    let limit = close.len() - usize::from(completed);
    let (sync, writes) = close[..limit].split_last().unwrap();
    assert!(matches!(sync, NativeOp::Sync(n) if *n == slots));
    let Some(NativeOp::Write(n, offset, _)) = writes.last() else {
        panic!("the close did not end with a head and its sync");
    };
    assert_eq!(*n, slots);
    let closing = offset / UNIT - HEADS;
    before_sync.extend_from_slice(writes);

    // Each writer starts afresh over the same cache. Carry only the test identity draws
    // so the same schedule gives the same cut images on another run.
    let reopen = |draw| {
        let host = plain_host().with_draws(draw);
        let h = host.open(root.path(), 1).unwrap();
        let ops = host
            .events
            .take()
            .into_iter()
            .filter(NativeOp::changes)
            .collect::<Vec<_>>();
        (host, h, ops)
    };
    let (mut host, mut h, mut reopens) =
        reopen(host.draws.load(std::sync::atomic::Ordering::Relaxed));
    let open = count(&reopens);
    assert_eq!(
        (open.writes, open.barriers),
        if completed { (0, 0) } else { (2, 1) }
    );
    for _ in 1..opens {
        let draw = host.draws.load(std::sync::atomic::Ordering::Relaxed);
        drop(h);
        let (next_host, next_handle, ops) = reopen(draw);
        assert!(ops.is_empty());
        (host, h) = (next_host, next_handle);
        reopens.extend(ops);
    }
    println!(
        "{opens} same-boot opens, {} writes and {} barriers",
        open.writes, open.barriers
    );
    let replies = (3..3 + reply_count)
        .map(|key| {
            h.commit(&put(key), Durability::Strict).unwrap();
            let ops: Vec<_> = host
                .events
                .take()
                .into_iter()
                .filter(NativeOp::changes)
                .collect();
            assert!(ops
                .iter()
                .all(|op| !matches!(op, NativeOp::Sync(n) if *n == slots)));
            ops
        })
        .collect();
    host.close(h).unwrap();
    let mut last_close: Vec<_> = host
        .events
        .take()
        .into_iter()
        .filter(NativeOp::changes)
        .collect();
    assert!(
        matches!(last_close.pop(), Some(NativeOp::Write(n, at, _)) if n == slots && at >= HEADS * UNIT)
    );
    let (host, mut h, ops) = reopen(host.draws.load(std::sync::atomic::Ordering::Relaxed));
    assert!(ops.is_empty());
    h.commit(&put(3 + reply_count), Durability::Strict).unwrap();
    let after_last_close = host
        .events
        .take()
        .into_iter()
        .filter(NativeOp::changes)
        .collect();
    Trace {
        base,
        slots,
        store,
        anchor,
        anchor_head,
        previous,
        previous_head,
        closing,
        before_sync,
        sync: sync.clone(),
        witness: close.get(limit).cloned(),
        reopens,
        replies,
        last_close,
        after_last_close,
    }
}

impl Trace {
    fn medium(&self, completed: bool) -> NativeCut {
        let mut medium = self.base.model();
        for op in &self.before_sync {
            medium.step(op);
        }
        if completed {
            medium.step(&self.sync);
            medium.step(self.witness.as_ref().unwrap());
        }
        for op in &self.reopens {
            medium.step(op);
        }
        medium
    }
}

impl Trace {
    fn for_model(mut self) -> Self {
        let bytes = &mut self
            .base
            .files
            .iter_mut()
            .find(|(_, n, _)| *n == self.slots)
            .unwrap()
            .2;
        let first_root = exact_store_web::native::read_root(&bytes[..UNIT]).unwrap();
        let genesis = Slot {
            generation: 1,
            root: first_root.generation,
            ends: [0, UNIT as u64],
            synced: true,
            ..first_root
        };
        self.anchor_head.generation = 2;
        self.anchor_head.durable = 0;
        self.previous_head.generation = 4;
        self.previous_head.durable = 0;
        (self.anchor, self.previous, self.closing) = (1, 2, 0);
        for (i, head) in [genesis, self.anchor_head, self.previous_head]
            .into_iter()
            .enumerate()
        {
            let at = (HEADS + i) * UNIT;
            bytes[at..at + UNIT].copy_from_slice(&exact_store_web::native::slot_bytes(head, true));
        }
        bytes[(HEADS + 3) * UNIT..].fill(0);
        self
    }

    fn before_witness(&self, sync: bool) -> NativeCut {
        let mut medium = self.base.model();
        for op in &self.before_sync {
            if let NativeOp::Write(n, at, bytes) = op {
                if *n == self.slots && *at >= HEADS * UNIT {
                    let head = Slot {
                        generation: 5,
                        durable: 0,
                        ..read_head(bytes, self.store).unwrap()
                    };
                    medium.step(&NativeOp::Write(
                        *n,
                        (HEADS + self.closing) * UNIT,
                        exact_store_web::native::slot_bytes(head, true),
                    ));
                    continue;
                }
            }
            medium.step(op);
        }
        if sync {
            medium.step(&self.sync);
        }
        medium
    }
}

fn model_trace(replies: u8) -> Trace {
    trace_with_replies(1, true, replies).for_model()
}

#[derive(Default)]
struct Cuts {
    rows: BTreeMap<(usize, usize), usize>,
    failures: BTreeMap<u64, String>,
    failed: usize,
    images: usize,
}

fn judge(medium: &NativeCut, root: &Path, floor: u8, detail: bool, cuts: &mut Cuts) {
    medium.images(root, |image| {
        cuts.images += 1;
        let synced = judge_tests::synced(&image, Seed::None);
        if let Ok((rows, _)) = &synced {
            if detail {
                let replay = judge_tests::independent(&image).unwrap().0.len();
                *cuts.rows.entry((rows.len(), replay)).or_default() += 1;
            }
            if (1..=floor).all(|key| rows.contains(&(vec![key], vec![key; 5]))) {
                return;
            }
        }
        cuts.failed += 1;
        if detail {
            cuts.failures.insert(digest(&image), format!("{synced:?}"));
        }
    });
}

fn search(completed: bool, opens: usize) -> usize {
    let trace = trace_with_replies(opens, completed, 1);
    let floor = if completed { 2 } else { 1 };
    let mut medium = trace.medium(completed);
    let mut before = Cuts::default();
    let reply = &trace.replies[0];
    for op in reply {
        judge(&medium, &trace.base.root, floor, false, &mut before);
        medium.step(op);
    }
    let mut after = Cuts::default();
    let sampled = medium.sampled();
    judge(&medium, &trace.base.root, floor, true, &mut after);
    println!(
        "{opens} opens, strict reply {:?}: {}/{} below floor {floor} or refused, reader/replay rows {:?}, {} sampled searches at this cut",
        count(reply), after.failed, after.images, after.rows, medium.sampled() - sampled
    );
    println!(
        "{opens} opens, before reply operations: {}/{} below floor {floor} or refused",
        before.failed, before.images
    );
    if !after.failures.is_empty() {
        println!("failing image digests and outcomes: {:?}", after.failures);
    }
    before.failed + after.failed
}

#[test]
#[ignore = "judges every cut of a whole close; the default regression covers the interrupted one"]
fn a_whole_close_keeps_its_reader_floor() {
    assert_eq!(search(true, 1), 0);
}

#[test]
fn readers_reading_after_interrupted_head_sync() {
    assert_eq!(search(true, 3), 0);
    assert_eq!(
        search(false, 3),
        0,
        "a cut lost the last completed head's view"
    );
}

/// A clean open sees no distinction between the media histories. Check each slot it
/// could give the next head while protecting the anchor's first head.
#[test]
#[ignore = "a model of the three-slot rule this format replaced: evidence for the fourth slot, not a check of the writer"]
fn neither_scratch_slot_works_for_both_close_outcomes() {
    let trace = model_trace(3);
    assert_eq!(
        BTreeSet::from([trace.anchor, trace.previous, trace.closing]),
        BTreeSet::from([0, 1, 2])
    );
    for (slot, completed, loses) in [
        (trace.previous, false, true),
        (trace.previous, true, false),
        (trace.closing, false, false),
        (trace.closing, true, true),
    ] {
        let floor = if completed { 2 } else { 1 };
        let mut medium = trace.before_witness(completed);
        for op in &trace.replies[0] {
            match op {
                NativeOp::Write(n, at, bytes) if *n == trace.slots && *at >= HEADS * UNIT => {
                    let head = Slot {
                        generation: 6,
                        durable: 0,
                        ..read_head(bytes, trace.store).unwrap()
                    };
                    medium.step(&NativeOp::Write(
                        *n,
                        (HEADS + slot) * UNIT,
                        exact_store_web::native::slot_bytes(head, true),
                    ));
                }
                _ => medium.step(op),
            }
        }
        let mut cuts = Cuts::default();
        judge(&medium, &trace.base.root, floor, true, &mut cuts);
        println!("close completed={completed}, write slot {slot}, floor {floor}: {}/{} failures, reader/replay rows {:?}, {} sampled searches", cuts.failed, cuts.images, cuts.rows, medium.sampled());
        assert_eq!(cuts.failed > 0, loses);
    }
}

#[derive(Clone, Copy, Debug)]
enum CloseStop {
    BeforeSync,
    BeforeWitness,
    Whole,
}

#[derive(Clone, Copy)]
struct CachedHead {
    head: Slot,
    durable: u64,
}

struct WitnessModel {
    slots: u64,
    store: u128,
    anchor: usize,
    cache: [Option<CachedHead>; 3],
}

impl WitnessModel {
    fn new(trace: &Trace, medium: &mut NativeCut) -> Self {
        let mut cache = [None; 3];
        cache[trace.anchor] = Some(CachedHead {
            head: trace.anchor_head,
            durable: 0,
        });
        cache[trace.previous] = Some(CachedHead {
            head: trace.previous_head,
            durable: trace.anchor_head.generation,
        });
        let mut model = Self {
            slots: trace.slots,
            store: trace.store,
            anchor: trace.anchor,
            cache,
        };
        // The baseline already includes the previous close's completed sync.
        medium.step(&model.witness());
        model
    }

    fn newest(&self) -> CachedHead {
        self.cache
            .iter()
            .flatten()
            .max_by_key(|h| h.head.generation)
            .copied()
            .unwrap()
    }

    fn index(&self, generation: u64) -> usize {
        self.cache
            .iter()
            .position(|h| h.is_some_and(|h| h.head.generation == generation))
            .unwrap()
    }

    fn scratch(&self, durable: u64) -> usize {
        let protected = self.index(durable);
        (0..3)
            .find(|&slot| slot != self.anchor && slot != protected)
            .unwrap()
    }

    fn write(&mut self, head: Slot, flagged: bool) -> NativeOp {
        let latest = self.newest();
        assert!(
            !latest.head.synced,
            "a flagged head needs its barrier first"
        );
        self.put(head, self.scratch(latest.durable), latest.durable, flagged)
    }

    fn put(&mut self, head: Slot, at: usize, durable: u64, flagged: bool) -> NativeOp {
        assert_ne!(at, self.anchor);
        assert_ne!(at, self.index(durable));
        let head = Slot {
            generation: self.newest().head.generation + 1,
            synced: flagged,
            durable: 0,
            ..head
        };
        self.cache[at] = Some(CachedHead { head, durable });
        // The reader uses the old codec here because it does not consult the link.
        NativeOp::Write(
            self.slots,
            (HEADS + at) * UNIT,
            exact_store_web::native::slot_bytes(head, true),
        )
    }

    fn head(&self, op: &NativeOp) -> Option<Slot> {
        let NativeOp::Write(n, at, bytes) = op else {
            return None;
        };
        (*n == self.slots && *at >= HEADS * UNIT).then(|| read_head(bytes, self.store).unwrap())
    }

    fn witness(&mut self) -> NativeOp {
        let latest = self.newest();
        assert!(latest.head.synced);
        let previous = self.index(latest.durable);
        let durable = latest.head.generation;
        let at = if previous == self.anchor {
            self.scratch(durable)
        } else {
            previous
        };
        self.put(latest.head, at, durable, false)
    }
}

#[test]
#[ignore = "judges every cut of three opens after each close stop: 15 s of processor"]
fn witness_model_keeps_the_reader_floor() {
    let trace = model_trace(3);
    for stop in [
        CloseStop::BeforeSync,
        CloseStop::BeforeWitness,
        CloseStop::Whole,
    ] {
        let mut medium = trace.base.model();
        let mut model = WitnessModel::new(&trace, &mut medium);
        let mut cuts = Cuts::default();
        let mut floor = 1;
        let (head, prefix) = trace.before_sync.split_last().unwrap();
        for op in prefix {
            medium.step(op);
        }
        judge(&medium, &trace.base.root, floor, true, &mut cuts);
        assert_eq!(model.scratch(model.newest().durable), trace.closing);
        let head = model.head(head).unwrap();
        medium.step(&model.write(head, true));
        judge(&medium, &trace.base.root, floor, true, &mut cuts);
        if !matches!(stop, CloseStop::BeforeSync) {
            medium.step(&trace.sync);
            floor = 2;
            judge(&medium, &trace.base.root, floor, true, &mut cuts);
        }
        if matches!(stop, CloseStop::Whole) {
            medium.step(&model.witness());
        }
        // Three opens see only the cache state. The first finishes a pending
        // close, and the others see its witness.
        for _ in 0..3 {
            if model.newest().head.synced {
                judge(&medium, &trace.base.root, floor, true, &mut cuts);
                medium.step(&trace.sync);
                floor = 2;
                judge(&medium, &trace.base.root, floor, true, &mut cuts);
                medium.step(&model.witness());
            }
            judge(&medium, &trace.base.root, floor, true, &mut cuts);
        }
        for reply in &trace.replies {
            for op in reply {
                judge(&medium, &trace.base.root, floor, true, &mut cuts);
                if let Some(head) = model.head(op) {
                    medium.step(&model.write(head, false));
                } else {
                    medium.step(op);
                }
            }
            judge(&medium, &trace.base.root, floor, true, &mut cuts);
        }
        println!(
            "witness model {stop:?}: {}/{} failures, {} sampled searches, images {:?}",
            cuts.failed,
            cuts.images,
            medium.sampled(),
            cuts.failures
        );
        assert_eq!(cuts.failed, 0);
    }
}

#[test]
#[ignore = "the witness model over three close stops; the hourly row runs it with the full model"]
fn witness_model_keeps_the_floor_across_three_close_stops() {
    let trace = model_trace(3);
    let mut medium = trace.base.model();
    let mut model = WitnessModel::new(&trace, &mut medium);
    let mut cuts = Cuts::default();
    let (head, prefix) = trace.before_sync.split_last().unwrap();

    // The first close stops before H. The cache still holds only the prior view's
    // evidence. The next close supplies H with the ends the prefix just covered.
    for op in prefix {
        medium.step(op);
    }
    judge(&medium, &trace.base.root, 1, true, &mut cuts);
    let head = model.head(head).unwrap();
    medium.step(&model.write(head, true));
    // The second close stops before its barrier returns. Its opener completes it.
    judge(&medium, &trace.base.root, 1, true, &mut cuts);
    medium.step(&trace.sync);
    judge(&medium, &trace.base.root, 2, true, &mut cuts);
    medium.step(&model.witness());
    let (sync, closing) = trace.last_close.split_last().unwrap();
    assert!(matches!(sync, NativeOp::Sync(n) if *n == trace.slots));
    for op in trace.replies.iter().flatten().chain(closing) {
        if let Some(head) = model.head(op) {
            medium.step(&model.write(head, head.synced));
        } else {
            medium.step(op);
        }
    }
    medium.step(sync);
    // The third close stops after its barrier returns, before its witness.
    judge(&medium, &trace.base.root, 5, true, &mut cuts);
    println!(
        "witness model three close stops: {}/{} failures, {} sampled searches, images {:?}",
        cuts.failed,
        cuts.images,
        medium.sampled(),
        cuts.failures
    );
    assert_eq!(cuts.failed, 0);
}

#[test]
fn open_after_close_stops_before_its_head() {
    let root = tempfile::tempdir().unwrap();
    let host = plain_host().with_draws(31);
    let mut h = host.create(root.path(), 0, 1).unwrap();
    h.commit(&put(1), Durability::Strict).unwrap();
    host.close(h).unwrap();
    let slots = fs::metadata(host.active(root.path()).unwrap().join("0"))
        .unwrap()
        .ino();
    let mut h = host.open(root.path(), 1).unwrap();
    h.commit(&put(2), Durability::Relaxed).unwrap();
    host.events.take();
    *host.fault.borrow_mut() = Some(Box::new(move |op| match op {
        NativeOp::Write(n, at, _) if *n == slots && *at >= HEADS * UNIT => {
            Some(io::ErrorKind::Interrupted)
        }
        _ => None,
    }));
    assert!(host.close(h).is_err());
    let stop = host.events.take();
    assert!(matches!(
        stop.iter().filter(|op| op.changes()).last(),
        Some(NativeOp::Write(n, at, _)) if *n == slots && *at >= HEADS * UNIT
    ));

    let host = plain_host().with_draws(host.draws.load(std::sync::atomic::Ordering::Relaxed));
    let h = host.open(root.path(), 1).unwrap();
    let io = count(&host.events.take());
    println!("open after stopping immediately before H: {io:?}");
    assert!(io.writes > 0 && io.barriers > 0);
    assert_eq!(all_rows(&h).unwrap().len(), 2);
}

#[test]
fn witness_model_a_dropped_head_cannot_be_restored_by_a_barrier_alone() {
    let trace = model_trace(3);
    let mut medium = trace.base.model();
    let mut model = WitnessModel::new(&trace, &mut medium);
    let (head, prefix) = trace.before_sync.split_last().unwrap();
    for op in prefix {
        medium.step(op);
    }
    let head = model.head(head).unwrap();
    medium.step(&model.write(head, true));
    // The attempted sync drops the dirty pages. A fresh process still sees H
    // in the cache and follows the same protocol as a process stop.
    medium.lose(trace.slots);
    medium.step(&trace.sync);
    let mut before = Cuts::default();
    judge(&medium, &trace.base.root, 1, true, &mut before);
    assert_eq!(before.rows, BTreeMap::from([((1, 2), 1)]));

    medium.step(&model.witness());
    let mut after = Cuts::default();
    judge(&medium, &trace.base.root, 1, true, &mut after);
    println!(
        "failed writeback, floor 1, before witness: {}/{} failures; after witness: {}/{} failures, reader/replay rows {:?}, {} sampled searches, images {:?}",
        before.failed,
        before.images,
        after.failed,
        after.images,
        after.rows,
        medium.sampled(),
        after.failures
    );
    assert!(
        after.failed > 0,
        "the last actually covered view must be at risk"
    );
}

mod r4_tests;
mod rules_tests;
