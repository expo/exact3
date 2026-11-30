//! Compare reopen rules over recorded native I/O, with an independent reader at each cut.
use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    R0,
    R1,
    R2,
    R3,
    R4,
    R4Newer,
    R5,
}

impl Rule {
    fn restates(self) -> bool {
        matches!(self, Self::R4 | Self::R4Newer)
    }

    fn four_slots(self) -> bool {
        self == Self::R2 || self.restates()
    }

    fn close_stops(self) -> &'static [Stop] {
        if self == Self::R5 {
            &[
                Stop::BeforeHead,
                Stop::BeforeSync,
                Stop::BeforeWitness,
                Stop::BeforeWitnessSync,
                Stop::AfterWitness,
            ]
        } else {
            &CLOSE_STOPS
        }
    }
}

const RULES: [Rule; 4] = [Rule::R0, Rule::R1, Rule::R2, Rule::R3];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stop {
    BeforeHead,
    BeforeSync,
    Dropped,
    BeforeWitness,
    BeforeWitnessSync,
    WitnessDropped,
    AfterWitness,
}

const CLOSE_STOPS: [Stop; 4] = [
    Stop::BeforeHead,
    Stop::BeforeSync,
    Stop::BeforeWitness,
    Stop::AfterWitness,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Position {
    generation: u64,
    slot: usize,
}

#[derive(Clone, Copy, Debug)]
struct Head {
    slot: Slot,
    names: Position,
    boot: usize,
    rows: u8,
    witness: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeadWrite {
    Reply,
    Flagged,
    Witness,
}

struct Run<'a> {
    trace: &'a Trace,
    rule: Rule,
    medium: NativeCut,
    cache: Vec<Option<Head>>,
    written: BTreeMap<u64, Head>,
    durable: Position,
    boot: usize,
    steps: usize,
    writes: usize,
    barriers: usize,
    close_floor: u8,
    sync_floor: u8,
    evidence: Option<(Evidence, Position)>,
    history: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Evidence {
    NamedByLaterHead,
    PredecessorGone,
    ObservedSync,
    PriorBoot,
}

impl<'a> Run<'a> {
    fn new(trace: &'a Trace, rule: Rule) -> Self {
        let mut medium = NativeCut::default();
        let extra = usize::from(rule.four_slots());
        for path in &trace.base.folders {
            medium.folder(path.clone());
        }
        for (path, id, bytes) in &trace.base.files {
            let mut bytes = bytes.clone();
            if *id == trace.slots {
                bytes.resize((HEADS + 3 + extra) * UNIT, 0);
            }
            medium.existing(path.clone(), *id, bytes);
        }
        let mut cache = vec![None; 3 + extra];
        let first = Position {
            slot: trace.anchor,
            generation: trace.anchor_head.generation,
        };
        let (_, files) = selected(&trace.base.image()).unwrap();
        let slots = read_slots(&files["0"], trace.store).unwrap();
        for (i, slot) in slots.heads.into_iter().take(cache.len()).enumerate() {
            cache[i] = slot.map(|slot| Head {
                slot,
                names: first,
                boot: 0,
                rows: u8::from(i != first.slot),
                witness: false,
            });
        }
        let written = cache
            .iter()
            .flatten()
            .map(|h| (h.slot.generation, *h))
            .collect();
        let mut run = Self {
            trace,
            rule,
            medium,
            cache,
            written,
            durable: first,
            boot: 0,
            steps: 0,
            writes: 0,
            barriers: 0,
            close_floor: 1,
            sync_floor: 1,
            evidence: None,
            history: Vec::new(),
        };
        run.witness(false);
        if rule == Rule::R5 {
            run.step(&trace.sync);
        }
        run
    }

    fn at(&self, slot: usize) -> Position {
        Position {
            slot,
            generation: self.cache[slot].unwrap().slot.generation,
        }
    }

    fn latest(&self) -> Position {
        self.cache
            .iter()
            .enumerate()
            .filter_map(|(i, h)| h.map(|_| self.at(i)))
            .max_by_key(|p| p.generation)
            .unwrap()
    }

    fn head(&self, p: Position) -> Option<Head> {
        self.cache[p.slot].filter(|h| h.slot.generation == p.generation)
    }

    fn scratch(&self, keep_newer: bool) -> usize {
        let candidates = || {
            self.cache
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != self.trace.anchor && *i != self.durable.slot)
        };
        if self.rule.restates() {
            return self.restatement_rule_scratch(false);
        }
        if self.rule != Rule::R2 {
            return candidates().next().unwrap().0;
        }
        let unwitnessed = |h: Head| {
            h.slot.synced
                && h.slot.generation > self.durable.generation
                && !self.cache.iter().flatten().any(|later| {
                    later.slot.generation > h.slot.generation
                        && later.names.generation == h.slot.generation
                })
        };
        // Use a vacant or reusable slot first. With two candidates still
        // unwitnessed, preserve the older one across a stop of the newer close.
        if let Some((i, _)) = candidates()
            .filter(|(_, h)| h.is_none_or(|h| !unwitnessed(h)))
            .min_by_key(|(_, h)| h.map(|h| h.slot.generation))
        {
            return i;
        }
        candidates()
            .max_by_key(|(_, h)| {
                let generation = h.unwrap().slot.generation;
                if keep_newer {
                    u64::MAX - generation
                } else {
                    generation
                }
            })
            .unwrap()
            .0
    }

    fn restatement_rule_scratch(&self, newer: bool) -> usize {
        self.cache
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != self.trace.anchor && *i != self.durable.slot)
            .min_by_key(|(_, h)| {
                let generation = h.map_or(0, |h| h.slot.generation);
                if newer {
                    u64::MAX - generation
                } else {
                    generation
                }
            })
            .unwrap()
            .0
    }

    fn step(&mut self, op: &NativeOp) {
        self.medium.step(op);
        self.steps += 1;
        self.writes += usize::from(matches!(op, NativeOp::Write(..)));
        self.barriers += usize::from(matches!(op, NativeOp::Sync(_)));
    }

    fn put(&mut self, mut slot: Slot, rows: u8, at: usize, kind: HeadWrite) {
        assert_ne!(at, self.trace.anchor);
        assert_ne!(at, self.durable.slot);
        slot.generation = self.latest().generation + 1;
        slot.synced = kind == HeadWrite::Flagged;
        slot.durable = 0;
        let durable = self.head(self.durable).unwrap();
        // R5's witness is part of the close. It advances L-close only at
        // the second barrier, or when a subsequent operation relies on it.
        if at == durable.names.slot && !(self.rule == Rule::R5 && kind == HeadWrite::Witness) {
            self.close_floor = self.close_floor.max(durable.rows);
        }
        let head = Head {
            slot,
            names: self.durable,
            boot: self.boot,
            rows,
            witness: kind == HeadWrite::Witness,
        };
        self.cache[at] = Some(head);
        self.written.insert(slot.generation, head);
        self.step(&NativeOp::Write(
            self.trace.slots,
            (HEADS + at) * UNIT,
            exact_store_web::native::slot_bytes(slot, true),
        ));
    }

    fn witness(&mut self, returned: bool) {
        let p = self.latest();
        let h = self.head(p).unwrap();
        assert!(h.slot.synced);
        self.select_durable(p, Evidence::ObservedSync);
        let at = if h.names.slot == self.trace.anchor {
            self.scratch(false)
        } else {
            h.names.slot
        };
        self.put(h.slot, h.rows, at, HeadWrite::Witness);
        if returned {
            self.close_floor = self.close_floor.max(h.rows);
        }
    }

    fn sync(&mut self) {
        let h = self.head(self.latest()).unwrap();
        assert!(h.slot.synced);
        self.step(&self.trace.sync);
        self.sync_floor = self.sync_floor.max(h.rows);
        self.evidence = Some((Evidence::ObservedSync, self.latest()));
    }

    fn select_durable(&mut self, head: Position, evidence: Evidence) {
        self.durable = head;
        self.evidence = Some((evidence, head));
    }

    /// An unresolved class contains the newest head and every newer-than-D
    /// flagged head naming that same D. The oldest member is kept on every retry.
    fn class(&self) -> Vec<Position> {
        let newest = self.head(self.latest()).unwrap();
        if !newest.slot.synced || self.head(newest.names).is_none() {
            return Vec::new();
        }
        let mut members = Vec::new();
        for (i, _) in self.cache.iter().enumerate().filter(|(_, h)| h.is_some()) {
            let p = self.at(i);
            let h = self.head(p).unwrap();
            if h.slot.synced && p.generation > newest.names.generation && h.names == newest.names {
                assert_eq!(
                    (h.slot.root, h.slot.ends),
                    (newest.slot.root, newest.slot.ends),
                    "unequal R4 class at step {} in boot {}, slots {:?}, history {:?}",
                    self.steps,
                    self.boot,
                    self.cache,
                    self.history
                );
                members.push(p);
            }
        }
        members.sort_by_key(|p| p.generation);
        assert!(!members.is_empty());
        members
    }

    fn resolve(&mut self, class: &[Position], head: Head, stop: Stop) {
        self.select_durable(head.names, Evidence::NamedByLaterHead);
        if stop == Stop::BeforeHead {
            return;
        }
        let oldest = class[0];
        let spares = (0..self.cache.len())
            .filter(|&i| i != self.trace.anchor && i != head.names.slot && i != oldest.slot);
        // When the predecessor is F, keep it and keep using the restatement's
        // slot on retries. The first resolution can use the older spare.
        let scratch = if head.names.slot == self.trace.anchor && class.len() > 1 {
            class.last().unwrap().slot
        } else {
            spares
                .min_by_key(|&i| self.cache[i].map(|h| h.slot.generation))
                .unwrap()
        };
        self.put(head.slot, head.rows, scratch, HeadWrite::Flagged);
        match stop {
            Stop::BeforeSync => (),
            Stop::Dropped => self.drop_sync(&self.trace.sync),
            Stop::BeforeWitness => self.sync(),
            Stop::AfterWitness => {
                self.sync();
                self.witness(false);
            }
            _ => unreachable!(),
        }
    }

    fn open(&mut self, stop: Stop) -> bool {
        if self.rule.restates() {
            self.history.push(format!("open {stop:?}"));
        }
        let p = self.latest();
        let h = self.head(p).unwrap();
        if self.rule.restates() {
            let class = self.class();
            if !class.is_empty() {
                self.resolve(&class, h, stop);
                return true;
            }
        }
        if self.rule == Rule::R3 && h.boot < self.boot {
            self.select_durable(p, Evidence::PriorBoot);
        } else if self.head(h.names).is_none() {
            if self.rule.restates() || self.rule == Rule::R5 {
                assert!(
                    h.slot.synced,
                    "an unflagged head must still name a valid durable head"
                );
            }
            self.select_durable(p, Evidence::PredecessorGone);
        } else if !h.slot.synced || self.rule != Rule::R0 {
            self.select_durable(h.names, Evidence::NamedByLaterHead);
        } else {
            match stop {
                Stop::BeforeHead | Stop::BeforeSync => return true,
                Stop::Dropped => {
                    self.drop_sync(&self.trace.sync);
                    return true;
                }
                Stop::BeforeWitness | Stop::AfterWitness => self.sync(),
                _ => unreachable!(),
            }
            if stop == Stop::AfterWitness {
                self.witness(false);
            }
            return true;
        }
        false
    }

    fn drop_sync(&mut self, op: &NativeOp) {
        let NativeOp::Sync(inode) = op else {
            panic!("expected a file barrier");
        };
        self.medium.lose(*inode);
    }

    fn recorded_head(&self, op: &NativeOp) -> Option<Slot> {
        let NativeOp::Write(n, at, bytes) = op else {
            return None;
        };
        (*n == self.trace.slots && *at >= HEADS * UNIT)
            .then(|| read_head(bytes, self.trace.store).unwrap())
    }

    fn close(&mut self, prefix: &[NativeOp], head: &NativeOp, rows: u8, stop: Stop) {
        if self.rule.restates() {
            self.history
                .push(format!("close through row {rows} {stop:?}"));
            assert!(self.class().is_empty());
        }
        for op in prefix {
            assert!(self.recorded_head(op).is_none());
            self.step(op);
        }
        if stop == Stop::BeforeHead {
            return;
        }
        let head = self.recorded_head(head).unwrap();
        assert!(head.synced);
        let scratch = if self.rule == Rule::R4Newer {
            self.restatement_rule_scratch(true)
        } else {
            self.scratch(false)
        };
        self.put(head, rows, scratch, HeadWrite::Flagged);
        match stop {
            Stop::BeforeHead => unreachable!(),
            Stop::BeforeSync => (),
            Stop::Dropped => self.drop_sync(&self.trace.sync),
            Stop::BeforeWitness => self.sync(),
            Stop::BeforeWitnessSync | Stop::WitnessDropped | Stop::AfterWitness => {
                self.sync();
                self.witness(self.rule != Rule::R5);
                if self.rule == Rule::R5 {
                    match stop {
                        Stop::BeforeWitnessSync => (),
                        Stop::WitnessDropped => self.drop_sync(&self.trace.sync),
                        Stop::AfterWitness => {
                            self.step(&self.trace.sync);
                            self.close_floor = self.close_floor.max(rows);
                        }
                        _ => unreachable!(),
                    }
                }
            }
        }
    }

    fn reply(&mut self, op: &NativeOp, rows: u8, keep_newer: bool) {
        if let Some(head) = self.recorded_head(op) {
            assert!(!self.rule.restates() || self.class().is_empty());
            assert!(!head.synced);
            self.put(head, rows, self.scratch(keep_newer), HeadWrite::Reply);
        } else {
            self.step(op);
        }
    }

    fn slots_path(&self) -> &str {
        self.trace
            .base
            .files
            .iter()
            .find(|(_, id, _)| *id == self.trace.slots)
            .unwrap()
            .0
            .strip_prefix(&self.trace.base.root)
            .unwrap()
            .to_str()
            .unwrap()
    }

    fn reboot(&self, image: &Image) -> Self {
        let mut medium = NativeCut::default();
        for path in &self.trace.base.folders {
            assert!(image.contains_key(
                &(path
                    .strip_prefix(&self.trace.base.root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned()
                    + "/")
            ));
            medium.folder(path.clone());
        }
        for (path, id, _) in &self.trace.base.files {
            let name = path
                .strip_prefix(&self.trace.base.root)
                .unwrap()
                .to_str()
                .unwrap();
            medium.existing(path.clone(), *id, image[name].clone());
        }
        let file = &image[self.slots_path()];
        // Out-of-band metadata follows the decoded bytes onto the medium.
        // Slot reuse in the next boot cannot recover a head absent from this image.
        let cache: Vec<_> = file[HEADS * UNIT..]
            .chunks_exact(UNIT)
            .map(|bytes| {
                read_head(bytes, self.trace.store).map(|decoded| {
                    let head = &self.written[&decoded.generation];
                    assert!(exact_store_web::native::slot_bytes(head.slot, true) == bytes);
                    *head
                })
            })
            .collect();
        let written = cache
            .iter()
            .flatten()
            .map(|h| (h.slot.generation, *h))
            .collect();
        Self {
            trace: self.trace,
            rule: self.rule,
            medium,
            cache,
            written,
            durable: self.durable,
            boot: self.boot + 1,
            steps: self.steps,
            writes: self.writes,
            barriers: self.barriers,
            close_floor: self.close_floor,
            sync_floor: self.sync_floor,
            evidence: None,
            history: if self.rule.restates() {
                let mut history = self.history.clone();
                let heads = cache_generations(file, self.trace.store);
                history.push(format!("cut leaving slots {heads:?}"));
                history
            } else {
                Vec::new()
            },
        }
    }

    fn on_image(&self, image: &Image, head: Position) -> bool {
        let data = &image[self.slots_path()];
        let at = (HEADS + head.slot) * UNIT;
        read_head(&data[at..at + UNIT], self.trace.store)
            .is_some_and(|slot| slot.generation == head.generation)
    }

    fn read(&self, image: Image) -> judge_tests::Read {
        judge_tests::synced(&self.reader_image(image), Seed::None)
    }

    fn reader_image(&self, mut image: Image) -> Image {
        // Earlier rules used three slots. Pad their images for the current decoder.
        image
            .get_mut(self.slots_path())
            .unwrap()
            .resize(SLOTS * UNIT, 0);
        image
    }
}

fn cache_generations(file: &[u8], store: u128) -> Vec<Option<u64>> {
    file[HEADS * UNIT..]
        .chunks_exact(UNIT)
        .map(|bytes| read_head(bytes, store).map(|slot| slot.generation))
        .collect()
}

#[derive(Default)]
struct Cell {
    images: usize,
    sampled: usize,
    close: Law,
    sync: Law,
    readings: Option<HashMap<Image, judge_tests::Read>>,
}

#[derive(Default)]
struct Law {
    failures: usize,
    smallest: Option<(usize, String)>,
}

impl Law {
    fn see(&mut self, reading: &judge_tests::Read, floor: u8, steps: usize, place: &str) {
        if reading
            .as_ref()
            .is_ok_and(|(rows, _)| (1..=floor).all(|key| rows.contains(&(vec![key], vec![key; 5]))))
        {
            return;
        }
        self.failures += 1;
        if self.smallest.as_ref().is_none_or(|(at, _)| steps < *at) {
            let outcome = match reading {
                Ok((rows, commit)) => format!(
                    "commit {commit}, keys {:?}",
                    rows.iter().map(|(key, _)| key[0]).collect::<Vec<_>>()
                ),
                Err(e) => format!("refused ({e})"),
            };
            self.smallest = Some((steps, format!("{place}; floor {floor}; {outcome}")));
        }
    }
}

impl Cell {
    fn memoize_reads() -> Self {
        Self {
            readings: Some(HashMap::new()),
            ..Self::default()
        }
    }

    fn counts(&self) -> (usize, usize, usize, usize) {
        (
            self.close.failures,
            self.sync.failures,
            self.images,
            self.sampled,
        )
    }

    fn image(&mut self, run: &Run<'_>, image: Image, place: &str) {
        self.images += 1;
        let reading;
        let read = if let Some(readings) = &mut self.readings {
            let projected = run.reader_image(image);
            if let Some(cached) = readings.get(&projected) {
                cached
            } else {
                let outcome = judge_tests::synced(&projected, Seed::None);
                readings.entry(projected).or_insert(outcome)
            }
        } else {
            reading = run.read(image);
            &reading
        };
        self.close.see(read, run.close_floor, run.steps, place);
        self.sync.see(read, run.sync_floor, run.steps, place);
    }

    fn cuts(&mut self, run: &Run<'_>, place: &str) {
        let before = run.medium.sampled();
        run.medium.images(&run.trace.base.root, |image| {
            self.image(run, image, place);
        });
        self.sampled += run.medium.sampled() - before;
    }

    fn print(&self, rule: Rule, family: &str) {
        println!(
            "{rule:?} {family}: L-close {}/{}, L-sync {}/{}, sampled {}",
            self.close.failures, self.images, self.sync.failures, self.images, self.sampled,
        );
        if let Some((steps, place)) = &self.close.smallest {
            println!("  L-close after {steps} operations: {place}");
        }
        if let Some((steps, place)) = &self.sync.smallest {
            println!("  L-sync after {steps} operations: {place}");
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Search {
    Full,
    Short,
}

impl Search {
    fn start(self, trace: &Trace, rule: Rule) -> Run<'_> {
        let mut run = Run::new(trace, rule);
        if self == Self::Short {
            // The preceding close's witness has already reached the medium.
            // This leaves one fewer pending write without changing any cache slot.
            run.medium.step(&trace.sync);
        }
        run
    }

    fn strict(self, run: &mut Run<'_>, cell: &mut Cell, history: &str) {
        let count = if self == Self::Full { 3 } else { 1 };
        for (i, reply) in run.trace.replies.iter().take(count).enumerate() {
            let rows = 3 + i as u8;
            for (at, op) in reply.iter().enumerate() {
                if self == Self::Full || run.recorded_head(op).is_some() {
                    cell.cuts(
                        run,
                        &format!("{history}, strict {} before operation {}", i + 1, at + 1),
                    );
                }
                run.reply(op, rows, false);
            }
            cell.cuts(run, &format!("{history}, strict {} head written", i + 1));
        }
    }
}

fn close_stops(trace: &Trace, rule: Rule, search: Search) -> Cell {
    let (head, prefix) = trace.before_sync.split_last().unwrap();
    let mut cell = Cell::default();
    for &stop in rule.close_stops() {
        for opens in 1..=3 {
            let mut run = search.start(trace, rule);
            run.close(prefix, head, 2, stop);
            cell.cuts(&run, &format!("close {stop:?}"));
            for i in 1..=opens {
                run.open(Stop::AfterWitness);
                cell.cuts(&run, &format!("close {stop:?}, open {i}"));
            }
            search.strict(
                &mut run,
                &mut cell,
                &format!("close {stop:?}, {opens} opens"),
            );
        }
    }
    cell
}

fn dropped_writes(trace: &Trace, rule: Rule, search: Search) -> Cell {
    let (head, prefix) = trace.before_sync.split_last().unwrap();
    let mut cell = Cell::default();
    for stop in [Stop::Dropped, Stop::BeforeSync] {
        if stop == Stop::BeforeSync && rule != Rule::R0 && !rule.restates() {
            // There is no slots sync in these opens to fail.
            continue;
        }
        for opens in 1..=3 {
            let mut run = search.start(trace, rule);
            run.close(prefix, head, 2, stop);
            let site = if stop == Stop::Dropped {
                "close sync drops H"
            } else {
                assert!(run.open(Stop::Dropped));
                if rule.restates() {
                    "close stops before sync, open sync drops R and pending H"
                } else {
                    "close stops before sync, open sync drops H"
                }
            };
            cell.cuts(&run, site);
            for i in 1..=opens {
                run.open(Stop::AfterWitness);
                cell.cuts(&run, &format!("{site}, open {i}"));
            }
            search.strict(&mut run, &mut cell, &format!("{site}, {opens} opens"));
        }
    }
    cell
}

fn two_cuts(trace: &Trace, rule: Rule, search: Search) -> Cell {
    let (head, prefix) = trace.before_sync.split_last().unwrap();
    let mut run = search.start(trace, rule);
    run.close(prefix, head, 2, Stop::AfterWitness);
    let witness = run.latest();
    let h = run.durable;
    let previous = run.head(h).unwrap().names;
    let mut cell = Cell::default();
    let mut first = Cell::default();
    let mut kept_h_without_witness = 0;
    run.medium.images(&trace.base.root, |image| {
        first.images += 1;
        let mut again = run.reboot(&image);
        let reading = run.read(image);
        first.close.see(
            &reading,
            run.close_floor,
            run.steps,
            "whole close, first cut",
        );
        first.sync.see(
            &reading,
            run.sync_floor,
            run.steps,
            "whole close, first cut",
        );
        let witness_kept = again.head(witness).is_some();
        let h_kept = again.head(h).is_some();
        let previous_kept = again.head(previous).is_some();
        kept_h_without_witness += usize::from(h_kept && !witness_kept);
        let history = format!(
            "whole close, first cut (H {}, witness {}, prior D {}), new-boot open",
            if h_kept { "whole" } else { "lost" },
            if witness_kept { "whole" } else { "lost" },
            if previous_kept { "whole" } else { "lost" },
        );
        again.open(Stop::AfterWitness);
        for op in &trace.replies[0] {
            if again.recorded_head(op).is_some() {
                cell.cuts(
                    &again,
                    &format!("{history}, first strict reply before head write"),
                );
            }
            again.reply(op, 3, false);
        }
        cell.cuts(&again, &format!("{history}, first strict reply head write"));
    });
    println!(
        "{rule:?} first cut: H without witness {kept_h_without_witness}/{}, L-close {}/{}, L-sync {}/{}, sampled {}",
        first.images, first.close.failures, first.images, first.sync.failures, first.images, run.medium.sampled()
    );
    assert_eq!(kept_h_without_witness > 0, rule != Rule::R5);
    assert_eq!(first.close.failures + first.sync.failures, 0);
    cell.sampled += run.medium.sampled();
    cell
}

fn three_stops(trace: &Trace, rule: Rule, search: Search) -> Cell {
    let (head, prefix) = trace.before_sync.split_last().unwrap();
    let (sync, closing) = trace.last_close.split_last().unwrap();
    assert!(matches!(sync, NativeOp::Sync(n) if *n == trace.slots));
    let (last_head, last_prefix) = closing.split_last().unwrap();
    let mut cell = Cell::default();
    let floor = 2 + trace.replies.len() as u8;
    let stops = if search == Search::Full {
        rule.close_stops()
    } else {
        &CLOSE_STOPS
    };
    for &first in stops {
        for &second in stops.iter().filter(|&&p| p != first) {
            if search == Search::Short
                && !matches!(
                    (first, second),
                    (Stop::BeforeHead, Stop::BeforeSync)
                        | (Stop::BeforeSync | Stop::BeforeWitness, Stop::BeforeHead)
                        | (Stop::BeforeWitness, Stop::AfterWitness)
                        | (Stop::AfterWitness, Stop::BeforeWitness)
                )
            {
                continue;
            }
            let mut run = search.start(trace, rule);
            run.close(prefix, head, 2, first);
            let history = format!(
                "close {first:?}, open stops before return, reopen, second close {second:?}"
            );
            run.open(Stop::BeforeWitness);
            run.open(Stop::AfterWitness);
            for (i, reply) in trace.replies.iter().enumerate() {
                for op in reply {
                    run.reply(op, 3 + i as u8, false);
                }
            }
            run.close(last_prefix, last_head, floor, second);
            cell.cuts(&run, &history);
        }
    }

    // Two attempts around the first logical close's head, then a stop at a
    // different stage of the next close, all with one page cache.
    let mut run = search.start(trace, rule);
    run.close(prefix, head, 2, Stop::BeforeHead);
    run.open(Stop::AfterWitness);
    run.close(&[], head, 2, Stop::BeforeSync);
    run.open(Stop::AfterWitness);
    for (i, reply) in trace.replies.iter().enumerate() {
        for op in reply {
            run.reply(op, 3 + i as u8, false);
        }
    }
    run.close(last_prefix, last_head, floor, Stop::BeforeWitness);
    cell.cuts(
        &run,
        "close before H, retry stops before sync, second close before witness",
    );
    cell
}

fn open_stops(trace: &Trace, rule: Rule, search: Search) -> Cell {
    let (head, prefix) = trace.before_sync.split_last().unwrap();
    let mut cell = Cell::default();
    for close in [Stop::BeforeSync, Stop::BeforeWitness] {
        for stop in [Stop::BeforeSync, Stop::BeforeWitness, Stop::AfterWitness] {
            let mut run = search.start(trace, rule);
            run.close(prefix, head, 2, close);
            if !run.open(stop) {
                continue;
            }
            let history = format!("close {close:?}, open {stop:?}");
            cell.cuts(&run, &history);
            run.open(Stop::AfterWitness);
            cell.cuts(&run, &format!("{history}, reopen"));
        }
    }
    cell
}

type Family = (&'static str, fn(&Trace, Rule, Search) -> Cell);

const FAMILIES: [Family; 5] = [
    ("1 close stops", close_stops),
    ("2 dropped writes", dropped_writes),
    ("3 two cuts", two_cuts),
    ("4 three stops", three_stops),
    ("5 open stops", open_stops),
];

#[test]
#[ignore = "compares the native head rules at all scheduled cut frontiers"]
fn durable_view_rules() {
    let trace = model_trace(3);
    let short_trace = model_trace(1);
    let mut discrepancies = Vec::new();
    for rule in RULES {
        for (i, (name, family)) in FAMILIES.iter().enumerate() {
            let close_loses = matches!((rule, i + 1), (Rule::R0, 2) | (Rule::R1, 3));
            let sync_loses = close_loses || matches!((rule, i + 1), (Rule::R1 | Rule::R3, 1 | 4));
            let full = family(&trace, rule, Search::Full);
            full.print(rule, name);
            if (full.close.failures > 0, full.sync.failures > 0) != (close_loses, sync_loses)
                || (full.images == 0) != (i == 4 && rule != Rule::R0)
            {
                discrepancies.push(format!("{rule:?} {name}: unexpected full result"));
            }
            if full.sampled != 0 {
                let short = family(&short_trace, rule, Search::Short);
                short.print(rule, &format!("{name} (short)"));
                if short.sampled != 0
                    || (short.close.failures > 0, short.sync.failures > 0)
                        != (close_loses, sync_loses)
                    || short.images == 0
                {
                    discrepancies.push(format!("{rule:?} {name}: unexpected short result"));
                }
            }
        }
    }
    assert!(discrepancies.is_empty(), "{discrepancies:#?}");
}

/// A first cut can remove the witness and leave both H and the old D whole.
fn without_witness(run: &Run<'_>) -> Image {
    let witness = run.latest();
    let h = run.durable;
    let previous = run.head(h).unwrap().names;
    let mut found = None;
    let before = run.medium.sampled();
    run.medium.images(&run.trace.base.root, |image| {
        if found.is_none()
            && run.on_image(&image, h)
            && run.on_image(&image, previous)
            && !run.on_image(&image, witness)
        {
            found = Some(image);
        }
    });
    assert_eq!(run.medium.sampled(), before);
    found.expect("the cut can lose the witness and leave both flagged heads")
}

fn second_close<'a>(trace: &'a Trace, first: &Run<'a>, image: &Image, stop: Stop) -> Run<'a> {
    let mut run = first.reboot(image);
    run.open(Stop::AfterWitness);
    for (i, reply) in trace.replies.iter().enumerate() {
        for op in reply {
            run.reply(op, 3 + i as u8, false);
        }
    }
    let (_, closing) = trace.last_close.split_last().unwrap();
    let (head, prefix) = closing.split_last().unwrap();
    run.close(prefix, head, 2 + trace.replies.len() as u8, stop);
    run
}

fn reply_after_last_close(run: &mut Run<'_>, keep_newer: bool, history: &str) -> Cell {
    let mut cell = Cell::default();
    for op in &run.trace.after_last_close {
        run.reply(op, 3 + run.trace.replies.len() as u8, keep_newer);
    }
    cell.cuts(run, history);
    cell
}

fn after_two_unwitnessed(run: &mut Run<'_>, keep_newer: bool, history: &str) -> Cell {
    run.open(Stop::AfterWitness);
    let (older, newer) = (run.scratch(true), run.scratch(false));
    assert_ne!(older, newer);
    assert!(run.cache[older].unwrap().slot.synced);
    assert!(run.cache[newer].unwrap().slot.synced);
    reply_after_last_close(run, keep_newer, history)
}

#[test]
fn two_unwitnessed_heads_force_conflicting_scratch_choices() {
    let trace = model_trace(1);
    let (h, prefix) = trace.before_sync.split_last().unwrap();
    let mut first = Run::new(&trace, Rule::R2);
    first.close(prefix, h, 2, Stop::AfterWitness);
    let image = without_witness(&first);

    let whole = second_close(&trace, &first, &image, Stop::AfterWitness);
    let after_whole = without_witness(&whole);
    let mut earlier = second_close(&trace, &first, &image, Stop::Dropped);
    let later = whole.reboot(&after_whole);
    let slots = |run: &Run<'_>| {
        run.cache
            .iter()
            .map(|h| h.map(|h| (h.names, exact_store_web::native::slot_bytes(h.slot, true))))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        slots(&earlier),
        slots(&later),
        "the same valid heads in the same slots"
    );

    // In the same boot H2 may be left only in cache, and the other legal
    // scratch choice would destroy the prior close's H1.
    for keep_newer in [false, true] {
        let scratch = if keep_newer {
            "older scratch"
        } else {
            "newer scratch"
        };
        let mut later = whole.reboot(&after_whole);
        let late = after_two_unwitnessed(
            &mut later,
            keep_newer,
            &format!(
            "whole closes 1 and 2, cuts lose each witness, reopen, strict head write ({scratch})"
        ),
        );
        late.print(Rule::R2, "3 two unwitnessed, newer close returned");

        let early_history = format!(
            "whole close 1, cut loses its witness, close 2 sync drops H2, reopen, strict head write ({scratch})"
        );
        let early = after_two_unwitnessed(&mut earlier, keep_newer, &early_history);
        early.print(Rule::R2, "3 two unwitnessed, older close returned");
        assert_eq!(early.sampled + late.sampled, 0);
        assert_eq!(early.close.failures > 0, keep_newer, "{early_history}");
        assert_eq!(late.close.failures > 0, !keep_newer, "{scratch}");
        earlier = second_close(&trace, &first, &image, Stop::Dropped);
    }
}

#[test]
fn known_boot_keeps_the_close_floor_with_repeated_witness_loss() {
    let trace = model_trace(1);
    let (h, prefix) = trace.before_sync.split_last().unwrap();
    let mut first = Run::new(&trace, Rule::R3);
    first.close(prefix, h, 2, Stop::AfterWitness);
    let image = without_witness(&first);

    let whole = second_close(&trace, &first, &image, Stop::AfterWitness);
    let mut after_whole = whole.reboot(&without_witness(&whole));
    let mut after_drop = second_close(&trace, &first, &image, Stop::Dropped);
    for (run, history) in [
        (
            &mut after_whole,
            "whole closes 1 and 2, cuts lose each witness",
        ),
        (
            &mut after_drop,
            "whole close 1, cut loses its witness, close 2 sync drops H2",
        ),
    ] {
        run.open(Stop::AfterWitness);
        let result = reply_after_last_close(run, false, history);
        result.print(Rule::R3, "3 repeated witness loss");
        assert_eq!(
            result.close.failures + result.sync.failures + result.sampled,
            0,
            "{history}"
        );
    }
}

#[test]
fn durable_view_rule_costs() {
    let trace = model_trace(1);
    let (head, prefix) = trace.before_sync.split_last().unwrap();
    let (relaxed, close_prefix) = prefix.split_first().unwrap();
    let (_, closing) = trace.last_close.split_last().unwrap();
    let (last_head, last_prefix) = closing.split_last().unwrap();
    let io = |run: &Run<'_>| (run.writes, run.barriers);
    let delta =
        |run: &Run<'_>, before: (usize, usize)| (run.writes - before.0, run.barriers - before.1);

    for rule in RULES.into_iter().chain([Rule::R4, Rule::R4Newer, Rule::R5]) {
        let mut run = Run::new(&trace, rule);
        let before = io(&run);
        run.step(relaxed);
        let relaxed = delta(&run, before);
        let before = io(&run);
        run.close(close_prefix, head, 2, Stop::AfterWitness);
        let close_relaxed = delta(&run, before);
        let before = io(&run);
        run.open(Stop::AfterWitness);
        let clean_open = delta(&run, before);
        let before = io(&run);
        for op in &trace.replies[0] {
            run.reply(op, 3, false);
        }
        let strict = delta(&run, before);
        let before = io(&run);
        run.close(last_prefix, last_head, 3, Stop::AfterWitness);
        let close_strict = delta(&run, before);

        let mut stopped = Run::new(&trace, rule);
        stopped.close(prefix, head, 2, Stop::BeforeSync);
        let before = io(&stopped);
        stopped.open(Stop::AfterWitness);
        let unwitnessed_open = delta(&stopped, before);
        let two_members_open = if rule.restates() {
            let mut stopped = Run::new(&trace, rule);
            stopped.close(prefix, head, 2, Stop::BeforeSync);
            stopped.open(Stop::BeforeSync);
            assert_eq!(stopped.class().len(), 2);
            let before = io(&stopped);
            stopped.open(Stop::AfterWitness);
            Some(delta(&stopped, before))
        } else {
            None
        };
        let mut slot_bytes = 0;
        run.medium.images(&trace.base.root, |image| {
            slot_bytes = image[run.slots_path()].len();
        });
        println!("{rule:?} writes/barriers: clean open {clean_open:?}, unwitnessed open {unwitnessed_open:?}, two-member open {two_members_open:?}, strict {strict:?}, relaxed {relaxed:?}, close strict {close_strict:?}, close relaxed {close_relaxed:?}; file 0 {slot_bytes} B");
        let witness_sync = usize::from(rule == Rule::R5);
        assert_eq!(
            [clean_open, strict, relaxed, close_strict, close_relaxed],
            [
                (0, 0),
                (3, 1),
                (1, 0),
                (3, 2 + witness_sync),
                (4, 3 + witness_sync)
            ]
        );
        assert_eq!(
            unwitnessed_open,
            if rule.restates() {
                (2, 1)
            } else if rule == Rule::R0 {
                (1, 1)
            } else {
                (0, 0)
            }
        );
        assert_eq!(two_members_open, rule.restates().then_some((2, 1)));
        assert_eq!(slot_bytes, (6 + usize::from(rule.four_slots())) * UNIT);
    }
}

mod more_tests;
