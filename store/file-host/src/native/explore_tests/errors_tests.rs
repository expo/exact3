//! The error explorer: each file or directory operation of a short history through the
//! public API fails in turn; the history goes on, reopens in the same process, and is
//! then cut through the cut model and opened again.
use super::*;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug)]
enum Step {
    Create,
    Commit(u8, Durability, usize),
    /// Maintenance until nothing is owed.
    Maintain,
    Close,
    Open(Epoch),
    Destroy,
    /// The free space the live volume reports, in units, or the volume's own.
    Free(Option<u64>),
}
use Durability::{Relaxed, Strict};
use Step::*;

struct History {
    name: &'static str,
    options: Options,
    steps: Vec<Step>,
    /// Where run files are sealed; zero for 16 MiB.
    seal: u64,
}
fn maintained() -> Options {
    Options {
        freeze_bytes: 1,
        slice_bytes: 4096,
        ..Default::default()
    }
}
/// Smallest first: a group's reproduction is taken from the first history that shows it.
fn histories() -> Vec<History> {
    let h = |name, options, steps| History {
        name,
        options,
        steps,
        seal: 0,
    };
    let d = Options::default;
    vec![
        h("create", d(), vec![Create, Commit(1, Strict, 20), Close]),
        h(
            "reopen-same",
            d(),
            vec![
                Create,
                Commit(1, Strict, 20),
                Close,
                Open(1),
                Commit(2, Strict, 20),
                Close,
            ],
        ),
        h(
            "reopen-higher",
            d(),
            vec![
                Create,
                Commit(1, Strict, 20),
                Close,
                Open(2),
                Commit(2, Strict, 20),
                Close,
            ],
        ),
        h(
            "relaxed-strict",
            d(),
            vec![
                Create,
                Commit(1, Relaxed, 20),
                Commit(2, Strict, 20),
                Commit(3, Relaxed, 20),
                Close,
            ],
        ),
        h(
            "large",
            d(),
            vec![
                Create,
                Commit(1, Strict, 80_000),
                Commit(2, Strict, 20),
                Close,
            ],
        ),
        h(
            "edge",
            d(),
            vec![
                Create,
                Commit(1, Strict, 20),
                Free(Some(2)),
                Commit(2, Strict, 20),
                Free(Some(1)),
                Commit(3, Strict, 20),
                Free(None),
                Close,
            ],
        ),
        h(
            "maintain",
            maintained(),
            vec![
                Create,
                Commit(1, Strict, 20),
                Maintain,
                Commit(2, Relaxed, 20),
                Commit(3, Strict, 20),
                Maintain,
                Close,
            ],
        ),
        h(
            "destroy",
            d(),
            vec![
                Create,
                Commit(1, Strict, 20),
                Close,
                Destroy,
                Open(1),
                Commit(2, Strict, 20),
                Close,
            ],
        ),
        h(
            "long",
            maintained(),
            vec![
                Create,
                Commit(1, Strict, 20),
                Commit(2, Relaxed, 2_000),
                Commit(3, Strict, 70_000),
                Maintain,
                Commit(4, Relaxed, 20),
                Commit(5, Strict, 20),
                Close,
                Open(1),
                Commit(6, Strict, 20),
                Maintain,
                Close,
            ],
        ),
        // Flushes write values of 4 KiB and more to a value file, merges under a small
        // level size move their pointers, and a reopen reads them.
        h(
            "values",
            Options {
                level_bytes: 200,
                level_ratio: std::num::NonZeroU64::new(2).unwrap(),
                ..maintained()
            },
            vec![
                Create,
                Commit(1, Strict, 5_000),
                Maintain,
                Commit(2, Strict, 4_096),
                Maintain,
                Commit(3, Strict, 20),
                Maintain,
                Close,
                Open(1),
                Commit(4, Strict, 6_000),
                Maintain,
                Close,
            ],
        ),
        // Of two values in a value file of a 64 KiB seal, one is overwritten apart and the
        // other inline, so cleaning relocates the new value and retires the file (LLP
        // 1172.026.004.002.002 §2.6).
        History {
            seal: 64 << 10,
            ..h(
                "relocate",
                Options {
                    level_bytes: 200,
                    level_ratio: std::num::NonZeroU64::new(2).unwrap(),
                    ..maintained()
                },
                vec![
                    Create,
                    Commit(1, Strict, 6_000),
                    Commit(2, Strict, 6_000),
                    Maintain,
                    Commit(1, Strict, 4_100),
                    Commit(2, Strict, 20),
                    Maintain,
                    Close,
                ],
            )
        },
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Full,
    Io,
    /// A sync that fails once and drops its pages; later syncs report success.
    Lost,
}
impl Kind {
    fn error(self) -> io::ErrorKind {
        match self {
            Kind::Full => io::ErrorKind::StorageFull,
            _ => io::ErrorKind::Other,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Kind::Full => "full",
            Kind::Io => "io",
            Kind::Lost => "lost-sync",
        }
    }
}

fn call(step: Step) -> &'static str {
    match step {
        Create => "create",
        Commit(_, Strict, _) => "strict-commit",
        Commit(_, Relaxed, _) => "relaxed-commit",
        Maintain => "maintain",
        Close => "close",
        Open(_) => "open",
        Destroy => "destroy",
        Free(_) => "free",
    }
}
fn definite(e: &Refusal) -> bool {
    matches!(e, Refusal::Full | Refusal::Busy | Refusal::BatchOutOfBounds)
}

#[test]
fn fill_checks_refuse_a_swallowed_required_write() {
    let history = &histories()[0];
    for zero_write in [true, false] {
        let fault = Fault {
            at: 0,
            kind: Kind::Io,
        };
        let mut run = Run::new(history, Some(fault), &Cache::default());
        let file = tempfile::tempfile().unwrap();
        file.set_len(UNIT as u64).unwrap();
        let mut names = run.host.names();
        if zero_write {
            assert!(names
                .optionally(|n| n.try_fill(&file, 0, UNIT as u64))
                .is_err());
        } else {
            assert!(names.put(&file, 0, b"required").is_err());
            names.inject(|op| matches!(op, NativeOp::Sync(_)).then_some(io::ErrorKind::Other));
            assert!(names.optionally(|n| n.try_barrier(&file)).is_err());
        }
        assert_eq!(run.fired.get(), Some(0));
        run.answered(0, Maintain, &Ok(()), true);
        let laws: Vec<_> = run.violations.iter().map(|(law, _)| *law).collect();
        let expected: &[_] = if zero_write {
            &[]
        } else {
            &["failure-answered-success"]
        };
        assert_eq!(laws, expected, "zero write: {zero_write}");
    }
}

/// One operation to fail: its index among all the history's operations, and how.
#[derive(Clone, Copy)]
struct Fault {
    at: usize,
    kind: Kind,
}

/// The fault-free run's operations: (step, class, nth of that class in the step).
struct Plan {
    ops: Vec<(usize, String, usize)>,
    /// Bytes under the partition after each step.
    bytes: Vec<u64>,
}

fn tree_bytes(root: &Path) -> u64 {
    let mut dirs = vec![root.to_owned()];
    let mut bytes = 0;
    while let Some(dir) = dirs.pop() {
        for e in fs::read_dir(&dir).unwrap() {
            let meta = e.as_ref().unwrap().metadata().unwrap();
            if meta.is_dir() {
                dirs.push(e.unwrap().path());
            } else {
                bytes += meta.len();
            }
        }
    }
    bytes
}

/// The published state a later open reads: the selector, the slots, logs, runs.
fn published(root: &Path) -> BTreeMap<String, Vec<u8>> {
    Tree::take(root)
        .image()
        .into_iter()
        .filter(|(name, _)| {
            let leaf = name.rsplit('/').next().unwrap();
            name == "selector"
                || leaf == "0"
                || (leaf.starts_with(['l', 'm', 'r']) && !leaf.ends_with(".stage"))
        })
        .collect()
}
/// What a refused open changed of the published state; a name it left beside it is debris.
fn changed(
    before: &BTreeMap<String, Vec<u8>>,
    after: &BTreeMap<String, Vec<u8>>,
) -> BTreeSet<String> {
    before
        .iter()
        .filter(|(k, v)| after.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect()
}

/// What each decoder made of an image, by the image's digest, shared by a history's runs.
type Cache =
    Rc<std::cell::RefCell<BTreeMap<u64, (Result<(Rows, u64), String>, Result<Rows, String>)>>>;

/// A defect seeded in a double of the host at the driver's boundary.
#[derive(Clone, Copy, PartialEq)]
enum Seed {
    /// A refused open writes a head slot.
    HeadAfterRefusedOpen,
    /// A strict commit answers `Full` after its row is durable.
    FullAfterDurable,
}

struct Run<'a> {
    history: &'a History,
    fault: Option<Fault>,
    /// Free units at creation, falling as files grow.
    space: Option<u64>,
    seed: Option<Seed>,
    root: tempfile::TempDir,
    host: NativeDirectory,
    handle: Option<Handle>,
    epoch: Epoch,
    created: bool,
    /// Rows a strict acknowledgement covers.
    promised: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The value of each key's refused commit.
    refused: BTreeMap<Vec<u8>, Vec<u8>>,
    /// Every value submitted for each key, in order: a key may be overwritten.
    submitted: BTreeMap<Vec<u8>, Vec<Vec<u8>>>,
    /// The stop: a `HostFailure` the read after it repeated, which every later call answers.
    stop: Option<Refusal>,
    /// A definite refusal the last call answered, after which the next call succeeds.
    definite: Option<Refusal>,
    /// The class of the failed operation.
    class: String,
    violations: Vec<(&'static str, String)>,
    fired: Rc<Cell<Option<usize>>>,
    cache: Cache,
    /// The writer opens one cut image in this many; the reader reads every one.
    writer_every: u64,
    /// The step during which the fault fired.
    failed_step: Option<usize>,
    bytes: Vec<u64>,
}

impl<'a> Run<'a> {
    fn new(history: &'a History, fault: Option<Fault>, cache: &Cache) -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut host = NativeDirectory::new(PARTITION, history.options);
        if history.seal != 0 {
            host = host.with_seal(history.seal);
        }
        let fired = Rc::new(Cell::new(None));
        if let Some(f) = fault {
            let (seen, mut i) = (fired.clone(), 0);
            *host.fault.borrow_mut() = Some(Box::new(move |_op| {
                i += 1;
                (i == f.at + 1).then(|| {
                    seen.set(Some(f.at));
                    f.kind.error()
                })
            }));
        }
        Self {
            history,
            fault,
            space: None,
            seed: None,
            root,
            host,
            handle: None,
            epoch: 1,
            created: false,
            promised: BTreeMap::new(),
            refused: BTreeMap::new(),
            submitted: BTreeMap::new(),
            stop: None,
            definite: None,
            class: String::new(),
            violations: Vec::new(),
            fired,
            cache: cache.clone(),
            writer_every: 1,
            failed_step: None,
            bytes: Vec::new(),
        }
    }
    fn path(&self) -> &Path {
        self.root.path()
    }
    fn violation(&mut self, law: &'static str, detail: String) {
        self.violations.push((law, detail));
    }
    /// Whether this step is the one during which the fault fired.
    fn during(&mut self, i: usize) -> bool {
        let refused = self.host.medium.borrow().refused;
        if self.failed_step.is_none() && (self.fired.get().is_some() || refused) {
            self.failed_step = Some(i);
            if self.fault.is_none() {
                // Out of space: the step, not an operation, is what fired.
                self.fired.set(Some(i));
            }
            return true;
        }
        false
    }
    fn answered(&mut self, i: usize, step: Step, answer: &Result<(), Refusal>, mutating: bool) {
        let during = self.during(i);
        let optional = std::mem::take(&mut self.host.medium.borrow_mut().optional_zero_failure);
        if during && answer.is_ok() && !optional {
            self.violation(
                "failure-answered-success",
                format!("step {i} {} answered Ok", call(step)),
            );
        }
        if !mutating {
            return;
        }
        let what = call(step);
        if let Some(stop) = self.stop.clone() {
            if *answer != Err(stop.clone()) {
                let law = "answer-after-failure";
                self.violation(
                    law,
                    format!("step {i} {what} answered {answer:?} after {stop:?}"),
                );
            }
            return;
        }
        if let (Some(first), Err(e)) = (self.definite.take(), answer) {
            // Out of space, a call may be refused again for want of it: a commit's `Busy`
            // for the debt of a refused slice is followed by that slice's `Full`.
            let starved = *e == Refusal::Full && (first == Refusal::Full || self.space.is_some());
            if !starved {
                self.violation(
                    "answer-after-failure",
                    format!("step {i} {what} answered {e:?} after the definite {first:?}"),
                );
            }
        }
    }
    /// Judges a refused call by LLP 1172.026.004.002.001 §4 through a read on the handle:
    /// a refusal the read repeats is the stop, a `HostFailure` every later call answers;
    /// any other is definite and left every file as it was.
    fn settled(&mut self, i: usize, step: Step, answer: &Result<(), Refusal>, before: &Image) {
        let (Err(e), None, Some(h)) = (answer, &self.stop, &self.handle) else {
            return;
        };
        let what = call(step);
        // What an open or a reader relies on: the selector, the slots and every log there
        // was. A new name no root names, or a run's bytes past its published
        // end, is not a visible write.
        let after = published(self.path());
        let moved: Vec<&String> = before
            .iter()
            .filter(|(name, bytes)| {
                let leaf = name.rsplit('/').next().unwrap();
                !leaf.starts_with('r') && after.get(*name).is_some_and(|b| b != *bytes)
            })
            .map(|(name, _)| name)
            .collect();
        let unchanged = moved.is_empty();
        match h.get(&[PROBE]) {
            Err(p) if p == *e => {
                if !matches!(e, Refusal::HostFailure(_)) {
                    let law = "stop-not-host-failure";
                    self.violation(law, format!("step {i} {what} stopped with {e:?}"));
                }
                if self.space.is_some() && self.fault.is_none() {
                    let law = "full-after-write";
                    self.violation(law, format!("step {i} {what} stopped out of space: {e:?}"));
                }
                if unchanged
                    && ["read ", "exists ", "claim "]
                        .iter()
                        .any(|c| self.class.starts_with(c))
                {
                    let law = "read-stopped";
                    self.violation(law, format!("step {i} {what} stopped at a failed read with every file as it was: {e:?}"));
                }
                self.stop = Some(e.clone());
            }
            Err(p) => {
                let law = "answer-after-failure";
                self.violation(
                    law,
                    format!("step {i} a read after {what} answered {p:?} after {e:?}"),
                );
            }
            Ok(_) => {
                if !unchanged {
                    let law = "refusal-changed";
                    self.violation(
                        law,
                        format!("step {i} {what} answered {e:?} and changed {moved:?}"),
                    );
                }
                self.definite = Some(e.clone());
            }
        }
    }
    fn strict_covers(&mut self) {
        if let Some(h) = &self.handle {
            if let Ok(rows) = all_rows(h) {
                self.promised.extend(rows);
            }
        }
    }
    fn step(&mut self, i: usize, step: Step) {
        match step {
            Create => {
                let answer = self.host.create(self.path(), 11, 1).map(|h| {
                    self.handle = Some(h);
                });
                self.answered(i, step, &answer, false);
                // A creation that failed resumes when tried again in the same process.
                if let Err(e) = answer {
                    // Creation that published its selector is opened, not created again.
                    let again = self.host.create(self.path(), 11, 1).or_else(|e| match e {
                        Refusal::CannotRecover(_) => self.host.open(self.path(), 1),
                        e => Err(e),
                    });
                    match again {
                        Ok(h) => self.handle = Some(h),
                        // A creation with no room refuses again for want of it.
                        Err(Refusal::Full) if self.space.is_some() => return,
                        Err(again) => {
                            self.violation(
                                "create-retry-refused",
                                format!("step {i}: {e:?}, then {again:?}"),
                            );
                            return;
                        }
                    }
                }
                self.created = true;
            }
            Commit(key, mode, size) => {
                let before = published(self.path());
                let Some(h) = &mut self.handle else { return };
                let batch = put(&[key], size);
                let submitted = value(&[key], size);
                (self.submitted.entry(vec![key]).or_default()).push(submitted.clone());
                let mut answer = h.commit(&batch, mode);
                let fired = self.fired.get().is_some();
                if self.seed == Some(Seed::FullAfterDurable) && answer.is_ok() && mode == Strict {
                    answer = Err(Refusal::Full);
                }
                if let Err(e) = &answer {
                    if definite(e) {
                        self.refused.insert(vec![key], submitted.clone());
                        if h.get(&[key]).ok().flatten() == Some(submitted) {
                            self.violation(
                                "refusal-applied",
                                format!("step {i}: {e:?}, yet the row is read at once"),
                            );
                        }
                    }
                } else if mode == Strict {
                    self.strict_covers();
                }
                if !fired && self.fault.is_some() && self.fired.get().is_some() {
                    // The fault refused the explorer's own read after the call, not the call.
                    self.failed_step.get_or_insert(i);
                }
                self.answered(i, step, &answer, true);
                self.settled(i, step, &answer, &before);
            }
            Maintain => {
                let path = self.path().to_owned();
                let mut before = published(&path);
                let Some(h) = &mut self.handle else { return };
                let mut answer = Ok(());
                // Each slice is a call: a refused one is judged against the files before it.
                for _ in 0..200 {
                    before = published(&path);
                    match h.maintain() {
                        Ok(true) => continue,
                        Ok(false) => break,
                        Err(e) => {
                            answer = Err(e);
                            break;
                        }
                    }
                }
                self.answered(i, step, &answer, true);
                self.settled(i, step, &answer, &before);
            }
            Close => {
                let Some(h) = self.handle.take() else { return };
                let answer = self.host.close(h);
                let during = self.during(i);
                if during && answer.is_ok() {
                    self.violation(
                        "failure-answered-success",
                        format!("step {i} close answered Ok"),
                    );
                }
                if let Some(stop) = self.stop.take().filter(|s| answer != Err(s.clone())) {
                    self.violation(
                        "answer-after-failure",
                        format!("step {i} close answered {answer:?} after {stop:?}"),
                    );
                }
                if let (Some(first), Err(e)) = (self.definite.take(), &answer) {
                    self.violation(
                        "answer-after-failure",
                        format!("step {i} close answered {e:?} after the definite {first:?}"),
                    );
                }
            }
            Open(epoch) => {
                self.handle = None;
                (self.stop, self.definite) = (None, None);
                self.epoch = epoch;
                let before = published(self.path());
                let answer = self.host.open(self.path(), epoch).map(|h| {
                    self.handle = Some(h);
                });
                let during = self.during(i);
                if during && answer.is_ok() {
                    self.violation(
                        "failure-answered-success",
                        format!("step {i} open answered Ok"),
                    );
                }
                if let (Err(_), Some(Seed::HeadAfterRefusedOpen)) = (&answer, self.seed) {
                    let slots = self.host.active(self.path()).unwrap().join("0");
                    let mut b = fs::read(&slots).unwrap();
                    b.copy_within(..UNIT, 3 * UNIT);
                    fs::write(&slots, b).unwrap();
                }
                if let Err(e) = &answer {
                    // From its first visible write on, an open's outcome is unknown (§4):
                    // it may have changed the store, which the next open reads whole.
                    let unknown =
                        matches!(e, Refusal::HostFailure(t) if t.ends_with("reopen the store"));
                    let changed = changed(&before, &published(self.path()));
                    if !changed.is_empty() && !unknown {
                        self.violation(
                            "refused-open-changed",
                            format!("step {i} open answered {e:?} and changed {changed:?}"),
                        );
                    }
                    // A second open in the same process needs no more space than the first.
                    let second = self.host.open(self.path(), epoch);
                    match second {
                        Ok(h) => {
                            self.handle = Some(h);
                            let used = tree_bytes(self.path());
                            if let Some(&plan) = self.bytes.get(i) {
                                if used > plan {
                                    self.violation(
                                        "second-open-space",
                                        format!("step {i}: {used} bytes after the second open, {plan} after a first"),
                                    );
                                }
                            }
                        }
                        Err(e) if self.created => self.violation(
                            "reopen-refused",
                            format!("step {i}: a second open answered {e:?}"),
                        ),
                        Err(_) => {}
                    }
                }
            }
            Destroy => {
                self.handle = None;
                let answer = self.host.destroy(self.path());
                // A failed destroy may have taken effect: nothing it held stays promised.
                self.promised.clear();
                if answer.is_ok() {
                    self.promised.clear();
                    self.refused.clear();
                    self.submitted.clear();
                    self.epoch = 0;
                }
                self.answered(i, step, &answer, false);
            }
            Free(units) => {
                self.host.medium.borrow_mut().free = units.map(|u| u * UNIT as u64);
            }
        }
    }

    /// Runs the history, reopens in the same process, then judges every cut image.
    fn go(mut self, plan_bytes: &[u64], cut: bool) -> (Vec<(&'static str, String)>, Vec<u64>) {
        self.bytes = plan_bytes.to_vec();
        self.host.medium.borrow_mut().free = self.space.map(|u| u * UNIT as u64);
        let steps = self.history.steps.clone();
        let mut after = Vec::new();
        for (i, &s) in steps.iter().enumerate() {
            self.step(i, s);
            after.push(tree_bytes(self.path()));
        }
        if self.fault.is_none() && self.space.is_none() {
            return (self.violations, after);
        }
        drop(self.handle.take());
        self.host.medium.borrow_mut().free = None;
        self.reopen();
        if cut {
            self.cut();
        }
        (self.violations, after)
    }

    fn reopen(&mut self) {
        let path = self.root.path().to_owned();
        if !self.created && !path.join("selector").exists() {
            return;
        }
        match self.host.open(&path, self.epoch.max(1)) {
            Ok(mut h) => {
                let rows: BTreeMap<_, _> = all_rows(&h).unwrap_or_default().into_iter().collect();
                self.judge_rows("in the same process", &rows);
                let key = vec![200];
                (self.submitted.entry(key.clone()).or_default()).push(value(&key, 20));
                if h.commit(&put(&key, 20), Strict).is_ok() {
                    self.handle = Some(h);
                    self.strict_covers();
                    let h = self.handle.take().unwrap();
                    let _ = self.host.close(h);
                }
            }
            Err(e) => {
                let detail = format!("the reopen in the same process answered {e:?}");
                if self.promised.is_empty() {
                    self.violation("reopen-refused", detail);
                } else {
                    self.violation("acknowledged-lost", detail);
                }
            }
        }
    }

    fn judge_rows(&mut self, at: &str, rows: &BTreeMap<Vec<u8>, Vec<u8>>) {
        // A promise is kept by its value or by a value submitted for its key after it.
        let kept = |k: &Vec<u8>, promised: &Vec<u8>| {
            let values = self.submitted.get(k).map_or(&[][..], Vec::as_slice);
            let from = values
                .iter()
                .rposition(|v| v == promised)
                .unwrap_or(values.len());
            rows.get(k)
                .is_some_and(|v| v == promised || values[from..].contains(v))
        };
        if let Some((k, _)) = self.promised.iter().find(|(k, v)| !kept(k, v)) {
            self.violation("acknowledged-lost", format!("row {k:?} is missing {at}"));
        }
        if let Some((k, _)) = (self.refused.iter()).find(|(k, v)| rows.get(*k) == Some(v)) {
            self.violation(
                "refusal-applied",
                format!("refused row {k:?} is present {at}"),
            );
        }
        let submitted =
            |k: &Vec<u8>, v: &Vec<u8>| self.submitted.get(k).is_some_and(|s| s.contains(v));
        if let Some((k, _)) = rows.iter().find(|(k, v)| !submitted(k, v)) {
            self.violation(
                "unsubmitted-row",
                format!("row {k:?} {at} was never submitted"),
            );
        }
    }

    /// Every image the cut model allows of the run's operations, opened by both decoders.
    fn cut(&mut self) {
        let events = self.host.events.take();
        let mut m = Tree {
            root: self.path().to_owned(),
            files: Vec::new(),
            folders: Vec::new(),
        }
        .model();
        for (i, op) in events.iter().enumerate() {
            if let Some(fault) = self.fault.filter(|f| f.at == i) {
                // The failed operation never reached the file system.
                if let (Kind::Lost, NativeOp::Sync(id)) = (fault.kind, op) {
                    m.lose(*id);
                }
                continue;
            }
            m.step(op);
        }
        let mut seen = BTreeSet::new();
        let mut images = Vec::new();
        m.images(self.path(), |image| {
            if seen.insert(digest(&image)) {
                images.push(image);
            }
        });
        for image in images {
            if !image.contains_key("selector") {
                if !self.promised.is_empty() {
                    self.violation("acknowledged-lost", "a cut lost the selector".into());
                }
                continue;
            }
            let (read, written) = self
                .cache
                .borrow_mut()
                .entry(digest(&image))
                .or_insert_with(|| {
                    let read = reader(&image);
                    let every = self.writer_every;
                    let written = if digest(&image) % every == 0 {
                        writer(&image, 100).0
                    } else {
                        read.clone().map(|r| r.0)
                    };
                    (read, written)
                })
                .clone();
            match (&read, &written) {
                (Ok((r, _)), Ok(w)) if r == w => {
                    let rows = w.iter().cloned().collect();
                    self.judge_rows("after a cut", &rows);
                }
                (Ok(_), Ok(_)) => self.violation(
                    "cut-disagree",
                    "the decoders recovered different rows".into(),
                ),
                (Err(e), Ok(_)) => self.violation("cut-reader-refused", e.clone()),
                (Ok(_), Err(e)) => self.violation("cut-writer-refused", e.clone()),
                (Err(r), Err(w)) => {
                    if !self.promised.is_empty() {
                        self.violation(
                            "acknowledged-lost",
                            format!("both decoders refused a cut: {r}; {w}"),
                        );
                    } else {
                        self.violation("cut-refused", format!("{r}; {w}"));
                    }
                }
            }
        }
    }
}

/// The fault-free run, with each operation's step and class.
fn plan(history: &History) -> Plan {
    let run = Run::new(history, None, &Cache::default());
    let root = run.path().to_owned();
    let events = run.host.events.clone();
    let mut ops = Vec::new();
    let mut roles = Roles::default();
    let mut counts = BTreeMap::new();
    let (mut run, mut bytes) = (run, Vec::new());
    for (i, &s) in history.steps.iter().enumerate() {
        run.step(i, s);
        bytes.push(tree_bytes(&root));
        for op in events.take() {
            let class = roles.class(&root, &op);
            let nth = counts.entry((i, class.clone())).or_insert(0);
            *nth += 1;
            ops.push((i, class, *nth));
        }
    }
    assert!(
        run.violations.is_empty(),
        "{}: the fault-free history broke a law: {:?}",
        history.name,
        run.violations
    );
    Plan { ops, bytes }
}

fn kinds(class: &str) -> &'static [Kind] {
    if ["read ", "exists ", "claim "]
        .iter()
        .any(|k| class.starts_with(k))
    {
        &[Kind::Io]
    } else if class.starts_with("sync") {
        &[Kind::Full, Kind::Io, Kind::Lost]
    } else {
        &[Kind::Full, Kind::Io]
    }
}

/// Runs one history with each operation failed in turn, or only the reproductions given.
fn explore(
    history: &History,
    only: Option<&[(usize, String, usize, Kind)]>,
    cut: Option<u64>,
) -> (Vec<Violation>, usize) {
    let plan = plan(history);
    let mut out = Vec::new();
    let mut runs = 0;
    let cache = Cache::default();
    for (at, (step, class, nth)) in plan.ops.iter().enumerate() {
        for &kind in kinds(class) {
            if let Some(only) = only {
                if !only.contains(&(*step, class.clone(), *nth, kind)) {
                    continue;
                }
            }
            runs += 1;
            let mut run = Run::new(history, Some(Fault { at, kind }), &cache);
            run.class.clone_from(class);
            run.writer_every = cut.unwrap_or(1);
            let (violations, _) = run.go(&plan.bytes, cut.is_some());
            let what = call(history.steps[*step]);
            for (law, detail) in violations {
                out.push(Violation {
                    instrument: "errors",
                    law,
                    group: what.into(),
                    reproduction: format!("{} {step} {class}#{nth} {}", history.name, kind.name()),
                    detail,
                });
            }
        }
    }
    // Free space set at creation to every unit count up to what the history holds.
    let units = plan.bytes.iter().max().unwrap_or(&0).div_ceil(UNIT as u64) + 1;
    for free in 0..=units {
        let at = (0, "space".to_string(), free as usize, Kind::Full);
        if only.is_some_and(|o| !o.contains(&at)) {
            continue;
        }
        runs += 1;
        let mut run = Run::new(history, None, &cache);
        run.space = Some(free);
        run.writer_every = cut.unwrap_or(1);
        let fired = run.fired.clone();
        let (violations, _) = run.go(&plan.bytes, cut.is_some());
        let what = fired.get().map_or("no call", |i| call(history.steps[i]));
        for (law, detail) in violations {
            out.push(Violation {
                instrument: "errors",
                law,
                group: format!("{what} out of space"),
                reproduction: format!("{} 0 space#{free} full", history.name),
                detail,
            });
        }
    }
    (out, runs)
}

fn parse(reproduction: &str) -> (String, usize, String, usize, Kind) {
    let (name, rest) = reproduction.split_once(' ').unwrap();
    let (step, rest) = rest.split_once(' ').unwrap();
    let (class, kind) = rest.rsplit_once(' ').unwrap();
    let (class, nth) = class.rsplit_once('#').unwrap();
    let kind = match kind {
        "full" => Kind::Full,
        "io" => Kind::Io,
        "lost-sync" => Kind::Lost,
        other => panic!("unknown fault kind {other}"),
    };
    (
        name.into(),
        step.parse().unwrap(),
        class.into(),
        nth.parse().unwrap(),
        kind,
    )
}

/// The whole exploration: every history, every operation, every kind, with the cut.
/// A strict commit admitted with `units` free grows the live log, with the seal it owes
/// and writes at close, by at most that many units.
fn edge(size: usize, units: u64, defect: Defect) -> Option<Violation> {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(PARTITION, Default::default());
    host.medium.borrow_mut().defect = defect;
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&put(&[1], 20), Strict).unwrap();
    let active = host.active(root.path()).unwrap();
    let log = || {
        let e = fs::read_dir(&active)
            .unwrap()
            .map(Result::unwrap)
            .find(|e| e.file_name().to_string_lossy().starts_with('l'))
            .unwrap();
        e.metadata().unwrap().len().next_multiple_of(UNIT as u64)
    };
    let before = log();
    host.medium.borrow_mut().free = Some(units * UNIT as u64);
    let answer = h.commit(&put(&[2], size), Strict);
    let closed = host.close(h);
    let grown = (log() - before) / UNIT as u64;
    (answer.is_ok() && (grown > units || closed.is_err())).then(|| Violation {
        instrument: "errors",
        law: "edge-overcommitted",
        group: format!("strict-commit of {size} bytes at the edge of the space"),
        reproduction: format!("space-edge {size} {units}"),
        detail: format!(
            "admitted with {units} free units, the log grew {grown} units by close ({closed:?})"
        ),
    })
}
fn edges(only: Option<&[(usize, u64)]>) -> Vec<Violation> {
    let mut out = Vec::new();
    for size in [20, 80_000] {
        for units in 0..32 {
            if only.is_none_or(|o| o.contains(&(size, units))) {
                out.extend(edge(size, units, Defect::None));
            }
        }
    }
    out
}

fn everything() -> (Vec<Violation>, usize) {
    let (mut all, mut runs) = (edges(None), 64);
    // Each history is explored on its own thread; results keep the histories' order.
    let results: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = histories()
            .into_iter()
            .map(|h| {
                scope.spawn(move || {
                    let t = std::time::Instant::now();
                    let (v, n) = explore(&h, None, Some(1));
                    println!(
                        "{}: {n} failed operations, {} violations in {:?}",
                        h.name,
                        v.len(),
                        t.elapsed()
                    );
                    (v, n)
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    for (v, n) in results {
        all.extend(v);
        runs += n;
    }
    (grouped(all), runs)
}

fn report(found: &[Violation], failures: &[String]) -> String {
    let mut s = String::new();
    for v in found {
        s += &format!(
            "{} | {} | {} | {} | {}\n",
            v.instrument, v.law, v.group, v.reproduction, v.detail
        );
    }
    s + &failures.join("\n")
}

#[test]
#[ignore = "hourly: every operation of every history fails in turn"]
fn hourly_every_failed_operation_keeps_the_api_promises() {
    let t = std::time::Instant::now();
    let (found, runs) = everything();
    let failures = compare("errors", &found, &|_| true);
    println!(
        "error explorer: {runs} failed operations, {} findings in {:?}",
        found.len(),
        t.elapsed()
    );
    assert!(failures.is_empty(), "{}", report(&found, &failures));
}

#[test]
fn a_full_run_slice_refuses_before_the_first_append() {
    let histories = histories();
    let long = histories.iter().find(|h| h.name == "long").unwrap();
    let reproduction = "long 0 space#264 full";
    let (_, step, class, nth, kind) = parse(reproduction);
    let (found, runs) = explore(long, Some(&[(step, class, nth, kind)]), Some(1));
    assert_eq!(runs, 1);
    assert!(found.is_empty(), "{}", report(&found, &[]));

    let plan = plan(long);
    let mut seeded = Run::new(long, None, &Cache::default());
    seeded.space = Some(nth as u64);
    seeded.host.medium.borrow_mut().defect = Defect::UnreservedRunSlice;
    let (found, _) = seeded.go(&plan.bytes, true);
    let (_, detail) = found
        .iter()
        .find(|(law, _)| *law == "full-after-write")
        .expect("the unreserved slice must stop the writer");
    assert!(
        found.iter().any(|(law, _)| *law == "reopen-refused"),
        "{found:?}"
    );
    println!("seed UnreservedRunSlice, image {reproduction}: {detail}");
}

/// The histories the gate explores whole, without the cut; the hourly test explores
/// every history and cuts each image.
const IN_GATE: [&str; 3] = ["create", "edge", "relaxed-strict"];

/// Every operation of the gate's histories fails in turn and the history goes on and
/// reopens in the same process; no law breaks that is not pinned.
#[test]
fn failed_operations_of_short_histories_keep_the_answers_in_process() {
    let t = std::time::Instant::now();
    let (mut found, mut runs) = (Vec::new(), 0);
    for h in histories().iter().filter(|h| IN_GATE.contains(&h.name)) {
        let (v, n) = explore(h, None, None);
        found.extend(v);
        runs += n;
    }
    let found = grouped(found);
    let failures = compare("errors", &found, &|_| false);
    println!(
        "in process: {runs} failed operations, {} findings in {:?}",
        found.len(),
        t.elapsed()
    );
    assert!(runs > 300, "{runs} failed operations");
    assert!(failures.is_empty(), "{}", report(&found, &failures));
}

/// The gate's subset: each pinned reproduction still breaks its law, and breaks no law
/// that is not pinned.
#[test]
fn failed_operations_find_exactly_the_pinned_findings() {
    let histories = histories();
    let pins = pinned("errors");
    let mut found = Vec::new();
    let edge_pins: Vec<(usize, u64)> = pins
        .iter()
        .filter_map(|p| p.reproduction.strip_prefix("space-edge "))
        .map(|r| {
            r.split_once(' ')
                .map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap()))
                .unwrap()
        })
        .collect();
    found.extend(edges(Some(&edge_pins)));
    for p in pins
        .iter()
        .filter(|p| !p.reproduction.starts_with("space-edge "))
    {
        let (name, step, class, nth, kind) = parse(&p.reproduction);
        let h = histories.iter().find(|h| h.name == name).unwrap();
        let only = [(step, class, nth, kind)];
        // The cut runs only for a law no answer in the same process shows.
        let (quick, _) = explore(h, Some(&only), None);
        let shown = quick
            .iter()
            .any(|v| (v.law, v.group.as_str()) == (p.law.as_str(), p.group.as_str()));
        found.extend(if shown {
            quick
        } else {
            explore(h, Some(&only), Some(64)).0
        });
    }
    let found = grouped(found);
    // A pin is expected here when its reproduction ran.
    let failures = compare("errors", &found, &|_| true);
    assert!(failures.is_empty(), "{}", report(&found, &failures));
}

/// Each law of the explorer refuses its seeded double: a head written after a refused open,
/// and `Full` answered for a strict commit whose row is durable.
#[test]
fn the_error_explorer_refuses_its_seeds() {
    let histories = histories();
    let reopen = histories.iter().find(|h| h.name == "reopen-same").unwrap();
    let plan = plan(reopen);
    // The first operation of the reopen, failed, refuses the open before it writes.
    let at = plan
        .ops
        .iter()
        .position(|(step, ..)| matches!(reopen.steps[*step], Open(_)))
        .unwrap();
    let mut seeded = Run::new(
        reopen,
        Some(Fault { at, kind: Kind::Io }),
        &Cache::default(),
    );
    seeded.seed = Some(Seed::HeadAfterRefusedOpen);
    let (violations, _) = seeded.go(&plan.bytes, false);
    let refused = violations
        .iter()
        .find(|v| v.0 == "refused-open-changed")
        .expect("the seeded head is refused");
    let sound = Run::new(
        reopen,
        Some(Fault { at, kind: Kind::Io }),
        &Cache::default(),
    )
    .go(&plan.bytes, false)
    .0;
    assert!(
        sound.iter().all(|v| v.0 != "refused-open-changed"),
        "{sound:?}"
    );
    let mut seeded = Run::new(&histories[0], None, &Cache::default());
    seeded.seed = Some(Seed::FullAfterDurable);
    let (violations, _) = seeded.go(&plan.bytes, false);
    let applied = violations
        .iter()
        .find(|v| v.0 == "refusal-applied")
        .expect("the seeded refusal is refused");
    println!(
        "seeds: {}: {}; {}: {}",
        refused.0, refused.1, applied.0, applied.1
    );
}

/// One run of `history` with the operation of class `class` failed, under a seeded defect.
fn seeded(history: &History, step: usize, class: &str, kind: Kind, defect: Defect) -> Vec<String> {
    let plan = plan(history);
    let at = plan
        .ops
        .iter()
        .position(|(s, c, _)| *s == step && c == class)
        .unwrap_or_else(|| panic!("{} has no {class} at step {step}", history.name));
    let mut run = Run::new(history, Some(Fault { at, kind }), &Cache::default());
    run.class = class.into();
    run.host.medium.borrow_mut().defect = defect;
    let (violations, _) = run.go(&plan.bytes, false);
    violations
        .into_iter()
        .map(|(law, detail)| format!("{law}: {detail}"))
        .collect()
}

/// The stop record's laws (LLP 1172.026.004.002.001 §7, O3 and O4) each refuse a seeded
/// defect and hold without it: a failed read before the first visible write leaves the
/// handle usable; reads answer the stop after a failed write; admission keeps two units.
#[test]
fn the_stop_record_refuses_its_seeds() {
    let histories = histories();
    let named = |name| histories.iter().find(|h| h.name == name).unwrap();
    let (maintain, create) = (named("maintain"), named("create"));
    let cases = [
        (
            maintain,
            4,
            "read run",
            Kind::Io,
            Defect::ReadStops,
            "read-stopped",
        ),
        (
            create,
            1,
            "sync log",
            Kind::Io,
            Defect::ReadsAfterStop,
            "refusal-changed",
        ),
    ];
    for (history, step, class, kind, defect, law) in cases {
        let refused = seeded(history, step, class, kind, defect);
        let words = refused
            .iter()
            .find(|v| v.starts_with(law))
            .unwrap_or_else(|| panic!("{defect:?} is not refused: {refused:?}"));
        println!("{defect:?}: {words}");
        let sound = seeded(history, step, class, kind, Defect::None);
        assert!(sound.iter().all(|v| !v.starts_with(law)), "{sound:?}");
    }
    // A commit that ends within two units of the log's first 1 MiB step: the two kept
    // units decide whether the allocation grows, and with no free space it cannot.
    let sizes = (0..16).map(|i| 1_000_000 + i * UNIT);
    let spent = sizes
        .clone()
        .find_map(|size| edge(size, 0, Defect::SpendsKeptUnits))
        .expect("spent units are refused");
    println!("SpendsKeptUnits: {}: {}", spent.law, spent.detail);
    assert!(sizes
        .into_iter()
        .all(|size| edge(size, 0, Defect::None).is_none()));
}
