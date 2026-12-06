use super::*;
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    BeforeHead,
    BeforeSync,
    BeforeWitness,
    Returned,
    Dropped,
}
use Stop::*;

pub(super) const CLOSE_STOPS: [Stop; 4] = [BeforeHead, BeforeSync, BeforeWitness, Returned];
pub(super) const OPEN_STOPS: [Stop; 5] = [BeforeHead, BeforeSync, BeforeWitness, Returned, Dropped];

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Floors {
    pub strict: u8,
    pub close: u8,
    pub open: u8,
    synced: u8,
}

impl Floors {
    fn caller(self) -> u8 {
        self.strict.max(self.close).max(self.open)
    }
}

#[derive(Debug)]
struct BelowSyncedVisit {
    calls: Vec<String>,
    operation: usize,
    frontier: String,
    visit: usize,
    floors: Floors,
    reading: judge_tests::Read,
}

impl BelowSyncedVisit {
    fn below_caller_floor(&self) -> bool {
        !covers(&self.reading, self.floors.caller())
    }

    fn size(&self) -> (usize, usize, usize) {
        (self.calls.len(), self.operation, self.visit)
    }
}

fn covers(reading: &judge_tests::Read, floor: u8) -> bool {
    reading
        .as_ref()
        .is_ok_and(|(found, _)| found.starts_with(&rows(floor)))
}

fn through(found: Rows) -> u8 {
    let n = u8::try_from(found.len()).unwrap();
    assert_eq!(found, rows(n));
    n
}

#[derive(Default)]
pub(super) struct Visits {
    pub images: usize,
    pub sampled: usize,
    below_close_floor: usize,
    first_close_loss: Option<String>,
    opened_durable: usize,
    opened_unknown: usize,
    below_open_floor: usize,
    first_open_loss: Option<String>,
    below_synced_head: Vec<BelowSyncedVisit>,
    below_strict_at_or_above_synced: usize,
    last_cut_floors: Option<Floors>,
    pub evidence: usize,
    pub unbacked: usize,
    first_unbacked: Option<String>,
}

impl Visits {
    pub fn returned_open(&mut self, history: &mut History, handle: &Handle) {
        let shown = through(all_rows(handle).unwrap());
        assert!(
            changes(&history.host).is_empty(),
            "observing the open writes nothing"
        );
        let durable = handle.opened_durable();
        if durable {
            self.opened_durable += 1;
            history.floors.open = history.floors.open.max(shown);
        } else {
            self.opened_unknown += 1;
        }
        history.calls.push(format!(
            "open returned rows through {shown}, durable {durable}"
        ));
    }

    pub fn check(&mut self, image: &Image, history: &History, frontier: &str, visit: usize) {
        let floors = history.floors;
        // Creation has no reader until its selector is present.
        if !image.contains_key("selector") {
            assert_eq!(floors.caller(), 0, "{frontier}");
            return;
        }
        self.images += 1;
        if visit == 1 {
            self.last_cut_floors = Some(floors);
        }
        let reading = judge_tests::synced(image, Seed::None);
        if !covers(&reading, floors.close) {
            self.below_close_floor += 1;
            self.first_close_loss.get_or_insert_with(|| {
                format!(
                    "{frontier}: close floor {}, image {:016x}, reader {reading:?}",
                    floors.close,
                    digest(image)
                )
            });
        }
        if floors.open != 0 && !covers(&reading, floors.open) {
            self.below_open_floor += 1;
            self.first_open_loss.get_or_insert_with(|| {
                format!(
                    "{frontier}: open floor {}, image {:016x}, reader {reading:?}, history {:?}",
                    floors.open,
                    digest(image),
                    history.calls,
                )
            });
        }
        if !covers(&reading, floors.synced) {
            self.below_synced_head.push(BelowSyncedVisit {
                calls: history.calls.clone(),
                operation: history.steps,
                frontier: frontier.into(),
                visit,
                floors,
                reading,
            });
        } else if floors.strict > floors.synced && !covers(&reading, floors.strict) {
            self.below_strict_at_or_above_synced += 1;
        }
    }

    pub fn finish(self, family: &str, started: Instant) {
        println!(
            "{family}: opened durable true {}, false {}, below the open floor {}/{}",
            self.opened_durable, self.opened_unknown, self.below_open_floor, self.images
        );
        let below_caller = self
            .below_synced_head
            .iter()
            .filter(|v| v.below_caller_floor())
            .count();
        let covers_callers = self.below_synced_head.len() - below_caller;
        println!(
            "{family}: below close floor {}/{}, below synced head {}/{} ({below_caller} below a caller floor, {covers_callers} cover every caller floor), at or above synced floor and below a returned strict reply {}, sampled {}, evidence absent {}/{}; {:?}",
            self.below_close_floor,
            self.images,
            self.below_synced_head.len(),
            self.images,
            self.below_strict_at_or_above_synced,
            self.sampled,
            self.unbacked,
            self.evidence,
            started.elapsed()
        );
        let first_caller_loss = self
            .below_synced_head
            .iter()
            .find(|v| v.below_caller_floor());
        for (kind, below_caller) in [
            ("below a caller floor", true),
            ("covering every caller floor", false),
        ] {
            if let Some(smallest) = self
                .below_synced_head
                .iter()
                .filter(|v| v.below_caller_floor() == below_caller)
                .min_by_key(|v| v.size())
            {
                println!(
                    "{family}, below the synced head and {kind}: {:?}; operation {}, {} cut visit {}; {:?}; reader {:?}",
                    smallest.calls,
                    smallest.operation,
                    smallest.frontier,
                    smallest.visit,
                    smallest.floors,
                    smallest.reading,
                );
            }
        }
        assert!(self.images > 0, "{family} must visit a readable partition");
        assert_eq!(
            self.below_close_floor, 0,
            "{family}: below the close floor at {:?}",
            self.first_close_loss
        );
        assert_eq!(
            self.below_open_floor, 0,
            "{family}: below the open floor at {:?}",
            self.first_open_loss
        );
        assert_eq!(
            below_caller, 0,
            "{family}: below a caller floor among visits below the synced head: {first_caller_loss:?}"
        );
        assert_eq!(self.unbacked, 0, "{family}: {:?}", self.first_unbacked);
    }
}

pub(super) enum Frontiers {
    End,
    Heads,
    All,
}

pub(super) struct History {
    pub root: tempfile::TempDir,
    pub host: NativeDirectory,
    pub medium: NativeCut,
    pub inode: u64,
    store: u128,
    pub floors: Floors,
    calls: Vec<String>,
    syncs: Rc<RefCell<Vec<(Slot, u8)>>>,
    close_writer: fn(&mut Self, Handle, Stop) -> (Result<(), Refusal>, Vec<NativeOp>),
    pub steps: usize,
}

impl History {
    pub fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let host = plain_host().with_draws(101);
        committed(&host, root.path(), 1);
        let mut h = Self::from_tree(root, host);
        h.floors = Floors {
            strict: 1,
            close: 1,
            open: 0,
            synced: 1,
        };
        h.calls
            .push("initial strict reply and close at row 1".into());
        h
    }

    pub fn reboot(&self, image: &Image) -> Self {
        let root = materialize(image);
        let host =
            plain_host().with_draws(self.host.draws.load(std::sync::atomic::Ordering::Relaxed));
        let mut h = Self::from_tree(root, host);
        h.floors = self.floors;
        h.steps = self.steps;
        h.calls = self.calls.clone();
        h.calls
            .push(format!("reboot from cut {:016x}", digest(image)));
        h
    }

    pub fn from_tree(root: tempfile::TempDir, host: NativeDirectory) -> Self {
        let inode = fs::metadata(slots_path(&host, root.path())).unwrap().ino();
        let store = read_selector(&fs::read(root.path().join("selector")).unwrap())
            .unwrap()
            .store;
        let medium = Tree::take(root.path()).model();
        host.events.take();
        Self {
            root,
            host,
            medium,
            inode,
            store,
            floors: Floors::default(),
            calls: Vec::new(),
            syncs: Default::default(),
            close_writer: Self::call_close,
            steps: 0,
        }
    }

    pub fn cuts(&self, visits: &mut Visits, label: &str) {
        let before = self.medium.sampled();
        let mut visit = 0;
        self.medium.images(self.root.path(), |image| {
            visit += 1;
            visits.check(&image, self, label, visit);
        });
        visits.sampled += self.medium.sampled() - before;
    }

    pub fn reboot_images(&self, visits: &mut Visits, label: &str) -> BTreeSet<Image> {
        let mut images = BTreeSet::new();
        let before = self.medium.sampled();
        let mut visit = 0;
        self.medium.images(self.root.path(), |image| {
            visit += 1;
            visits.check(&image, self, label, visit);
            images.insert(image);
        });
        visits.sampled += self.medium.sampled() - before;
        images
    }

    pub fn without_witness(&self, visits: &mut Visits, label: &str) -> Image {
        self.reboot_images(visits, label)
            .into_iter()
            .find(|image| {
                let (selector, files) = selected(image).unwrap();
                let store = read_selector(&selector).unwrap().store;
                read_slots(&files["0"], store).unwrap().view.class.is_some()
            })
            .expect("a cut must be able to lose the witness with H and D intact")
    }

    fn arm(&self, stop: Stop) {
        let inode = self.inode;
        let store = self.store;
        let root = self.root.path().to_owned();
        let syncs = Rc::clone(&self.syncs);
        assert!(syncs.borrow().is_empty());
        let mut head = false;
        let mut pending = None;
        *self.host.fault.borrow_mut() = Some(Box::new(move |op| match op {
            NativeOp::Write(i, at, bytes) if *i == inode && *at >= HEADS * UNIT => {
                let abort = (BeforeHead == stop && !head) || (BeforeWitness == stop && head);
                head = true;
                pending = Some(read_head(bytes, store).unwrap());
                abort.then_some(io::ErrorKind::Interrupted)
            }
            NativeOp::Sync(i) if *i == inode => {
                if head && matches!(stop, BeforeSync | Dropped) {
                    return Some(io::ErrorKind::Interrupted);
                }
                if let Some(covered) = pending.take().filter(|head| head.synced) {
                    // Read the flagged head's view before a witness or certification can replace it.
                    let image = Tree::take(&root).image();
                    let (selector, files) = selected(&image).unwrap();
                    let head = exact_store_reader::native_head(&selector, &files["0"]).unwrap();
                    assert_eq!(
                        (head.generation, head.ends),
                        (covered.generation, covered.ends)
                    );
                    assert!(covered
                        .files
                        .iter()
                        .filter(|&&n| n != 0)
                        .all(|n| files.contains_key(&format!("l{n}"))));
                    let found = judge_tests::synced(&image, Seed::None).unwrap().0;
                    syncs.borrow_mut().push((covered, through(found)));
                }
                None
            }
            _ => None,
        }));
    }

    fn changes(&mut self, stop: Stop, success: bool) -> Vec<NativeOp> {
        let armed = self.host.fault.borrow_mut().take().is_some();
        let mut ops = changes(&self.host);
        assert_eq!(
            success, armed,
            "a fault failed before the requested {stop:?}"
        );
        if !success {
            let attempted = ops.pop().unwrap();
            match stop {
                BeforeHead | BeforeWitness => assert!(
                    matches!(attempted, NativeOp::Write(i, at, _) if i == self.inode && at >= HEADS * UNIT)
                ),
                BeforeSync | Dropped => {
                    assert!(matches!(attempted, NativeOp::Sync(i) if i == self.inode));
                    if stop == Dropped {
                        self.replay(
                            &ops,
                            &mut Visits::default(),
                            "before dropped sync",
                            Frontiers::End,
                        );
                        self.calls.push(format!(
                            "file-0 sync drops pending writes at operation {}",
                            self.steps
                        ));
                        self.medium.lose(self.inode);
                        return Vec::new();
                    }
                }
                Returned => unreachable!(),
            }
        }
        ops
    }

    fn replay(&mut self, ops: &[NativeOp], visits: &mut Visits, label: &str, frontiers: Frontiers) {
        let mut advertised = None;
        let syncs = std::mem::take(&mut *self.syncs.borrow_mut());
        let mut syncs = syncs.into_iter();
        for op in ops {
            let writes_head = match op {
                NativeOp::Write(i, at, bytes) if *i == self.inode && *at >= HEADS * UNIT => {
                    advertised = Some(read_head(bytes, self.store).unwrap());
                    true
                }
                _ => false,
            };
            let syncs_head =
                matches!(op, NativeOp::Sync(i) if *i == self.inode) && advertised.is_some();
            let cut = match frontiers {
                Frontiers::All => true,
                Frontiers::Heads => writes_head || syncs_head,
                Frontiers::End => false,
            };
            if cut {
                self.cuts(visits, label);
            }
            self.medium.step(op);
            self.steps += 1;
            if syncs_head {
                if let Some(head) = advertised.take().filter(|h| h.synced) {
                    let (covered, rows) =
                        syncs.next().expect("a completed head sync has a reading");
                    assert_eq!(head, covered);
                    self.floors.synced = self.floors.synced.max(rows);
                }
            }
        }
        assert!(syncs.next().is_none());
    }

    pub fn open(
        &mut self,
        stop: Stop,
        visits: &mut Visits,
        frontiers: Frontiers,
    ) -> Option<Handle> {
        let label = format!("open {stop:?} at operation {}", self.steps);
        self.calls.push(label.clone());
        self.arm(stop);
        let result = self.host.open(self.root.path(), 1);
        let ops = self.changes(stop, result.is_ok());
        self.replay(&ops, visits, &label, frontiers);
        if let Ok(h) = &result {
            visits.returned_open(self, h);
        }
        self.cuts(visits, &label);
        match result {
            Ok(h) => Some(h),
            Err(Refusal::HostFailure(_)) if stop != Returned => None,
            Err(e) => panic!("{label}: {e:?}"),
        }
    }

    pub fn continue_open(&mut self, visits: &mut Visits, frontiers: Frontiers) -> Handle {
        self.open(Returned, visits, frontiers)
            .expect("open returns")
    }

    fn call_close(&mut self, handle: Handle, stop: Stop) -> (Result<(), Refusal>, Vec<NativeOp>) {
        self.arm(stop);
        let result = self.host.close(handle);
        let ops = self.changes(stop, result.is_ok());
        (result, ops)
    }

    pub fn close(&mut self, h: Handle, stop: Stop, visits: &mut Visits, frontiers: Frontiers) {
        let label = format!("close {stop:?} at operation {}", self.steps);
        self.calls.push(label.clone());
        let shown = (stop == Returned).then(|| through(all_rows(&h).unwrap()));
        let (result, ops) = (self.close_writer)(self, h, stop);
        self.replay(&ops, visits, &label, frontiers);
        match result {
            Ok(()) => {
                let shown = shown.unwrap();
                self.floors.close = self.floors.close.max(shown);
                self.calls
                    .push(format!("close returned rows through {shown}"));
            }
            Err(Refusal::HostFailure(_)) if stop != Returned => (),
            Err(e) => panic!("{label}: {e:?}"),
        }
        self.cuts(visits, &label);
    }

    pub fn offer(
        &mut self,
        h: &mut Handle,
        key: u8,
        durability: Durability,
        visits: &mut Visits,
        frontiers: Frontiers,
    ) {
        let label = format!("offer {key} {durability:?} at operation {}", self.steps);
        self.calls.push(label.clone());
        self.arm(Returned);
        h.commit(&put(key), durability).unwrap();
        let ops = self.changes(Returned, true);
        self.replay(&ops, visits, &label, frontiers);
        if durability == Durability::Strict {
            self.floors.strict = self.floors.strict.max(key);
            self.calls.push(format!("strict reply through {key}"));
            self.cuts(visits, &label);
        }
    }

    pub fn begin_close(&mut self, key: u8, stop: Stop, visits: &mut Visits, frontiers: Frontiers) {
        let mut h = self.continue_open(visits, Frontiers::End);
        self.offer(&mut h, key, Durability::Relaxed, visits, Frontiers::End);
        self.close(h, stop, visits, frontiers);
    }

    pub fn evidence(&self, visits: &mut Visits, label: &str) {
        let cache = Tree::take(self.root.path()).image();
        let (selector, files) = selected(&cache).unwrap();
        let store = read_selector(&selector).unwrap().store;
        let slots = read_slots(&files["0"], store).unwrap();
        let durable = slots.heads[slots.view.durable.unwrap()].unwrap().generation;
        let before = self.medium.sampled();
        let mut visit = 0;
        self.medium.images(self.root.path(), |image| {
            visit += 1;
            visits.check(&image, self, label, visit);
            let (_, files) = selected(&image).unwrap();
            visits.evidence += 1;
            let found = files["0"][HEADS * UNIT..]
                .chunks_exact(UNIT)
                .filter_map(|b| read_head(b, store))
                .any(|head| head.generation == durable);
            if !found {
                visits.unbacked += 1;
                visits.first_unbacked.get_or_insert_with(|| {
                    format!(
                        "{label}: cached durable generation {durable} absent from cut {:016x}",
                        digest(&image)
                    )
                });
            }
        });
        visits.sampled += self.medium.sampled() - before;
    }
}

#[test]
fn r4_sync_visits_measure_what_a_caller_was_shown() {
    let started = Instant::now();
    let mut h = History::start();
    let mut visits = Visits::default();
    drop(h.continue_open(&mut visits, Frontiers::End));
    assert_eq!(h.floors.open, 1);

    // Feed the real single-row read to the judge with a two-row sync record.
    h.floors.synced = 2;
    h.cuts(&mut visits, "seeded sync floor");
    let [visit] = visits.below_synced_head.as_mut_slice() else {
        panic!("the sync floor seed must produce one lower reading");
    };
    assert_eq!(visit.reading.as_ref().unwrap().0, rows(1));

    let observed = visit.floors;
    for floors in [
        Floors {
            strict: 2,
            ..observed
        },
        Floors {
            close: 2,
            ..observed
        },
        Floors {
            open: 2,
            ..observed
        },
    ] {
        visit.floors = floors;
        assert!(
            visit.below_caller_floor(),
            "seed must expose lost caller rows: {visit:?}"
        );
    }
    visit.floors = observed;
    visits.finish("seeded sync floor", started);
}

#[test]
fn r4_close_floor_refuses_a_return_before_the_slots_barrier() {
    let started = Instant::now();
    let mut h = History::start();
    h.host.medium.borrow_mut().counted = false;
    let mut writer = h.host.open(h.root.path(), 1).unwrap();
    writer.commit(&put(2), Durability::Relaxed).unwrap();
    changes(&h.host);
    let (result, ops) = h.call_close(writer, Returned);
    result.unwrap();
    let slots_barriers = ops
        .iter()
        .filter(|op| matches!(op, NativeOp::Sync(inode) if *inode == h.inode))
        .count();
    assert_eq!(slots_barriers, 1);
    let image = Tree::take(h.root.path()).image();
    assert_eq!(judge_tests::synced(&image, Seed::None).unwrap().0, rows(2));

    let mut h = History::start();
    h.host.medium.borrow_mut().counted = false;
    h.close_writer = |history, handle, stop| {
        // Run the real close up to the flagged head, then answer as if it returned there.
        assert_eq!(stop, Returned);
        let (result, ops) = history.call_close(handle, BeforeSync);
        assert!(matches!(result, Err(Refusal::HostFailure(_))));
        (Ok(()), ops)
    };
    let mut visits = Visits::default();
    h.begin_close(2, Returned, &mut visits, Frontiers::End);
    let refusal = std::panic::catch_unwind(|| visits.finish("early close reply", started))
        .expect_err("the harness accepted a close that returned before the slots barrier");
    let message = refusal.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("below the close floor at Some(\"close Returned")
            && message.contains("close floor 2"),
        "{message}"
    );
}

#[test]
fn r4_open_floor_applies_to_the_returned_opens_own_cuts() {
    let mut h = History::start();
    let mut visits = Visits::default();
    let writer = h.continue_open(&mut visits, Frontiers::End);
    assert_eq!(all_rows(&writer).unwrap(), rows(1));
    assert!(writer.opened_durable());
    assert_eq!((visits.opened_durable, visits.opened_unknown), (1, 0));
    assert_eq!(visits.last_cut_floors.unwrap().open, 1);
}

#[test]
fn r4_strict_floor_applies_to_the_replys_own_cuts() {
    let mut h = History::start();
    h.host.medium.borrow_mut().counted = false;
    let mut writer = h.continue_open(&mut Visits::default(), Frontiers::End);

    let mut visits = Visits::default();
    h.offer(
        &mut writer,
        2,
        Durability::Strict,
        &mut visits,
        Frontiers::End,
    );
    assert_eq!(visits.last_cut_floors.unwrap().strict, 2);
}
