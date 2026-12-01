//! The three readers on every cut image (LLP 1172.026.004.002 §3, §4; LLP
//! 1172.026.004.002.001 §7). Each history is cut before every operation that changes what
//! a cut leaves and after its last, under every image the cut model gives. On each image
//! the reader in another process, the independent reader and a writer's open with its
//! first maintenance slice and a scan run; one unit that nothing needs is damaged and the
//! three run again and must answer alike. Coverage is spent by cell (`cells_tests`): an
//! image whose leg holds a cell judged fewer times than the quota is cut again at each
//! operation of its open and slices whose cell is under it, with the three readers on the
//! images of that second cut; on a quota of each first cut's cell the leg runs through its
//! first job, so second cuts fall inside it. Exactly the findings pinned in `findings.txt`
//! under `readers` occur.
use super::*;
use exact_store_web::native::{read_head, HEADS, SLOTS};
use judge_tests::{damaged, dead_units, laws, live_unit, Leg, Prefixes, Promise, Reading, Seed};

mod cells_tests;
mod head_sync_tests;
mod hourly_tests;
pub(super) mod judge_tests;
pub(super) mod window_tests;

/// One call of a history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Strict,
    Relaxed,
    /// Maintenance until it reports nothing owed.
    Maintain,
    Close,
    /// The writer killed without a close.
    Kill,
    /// An open after a close or a kill.
    Open,
    /// Maintenance until a job holds appends, then calls without space until one discards
    /// the holder (`held_tests::refuse`).
    Full,
}

/// A history and the store it runs on.
#[derive(Clone)]
struct History {
    name: &'static str,
    calls: Vec<Call>,
    key: fn(usize) -> u8,
    value: fn(usize) -> Vec<u8>,
    host: fn() -> NativeDirectory,
}

fn layout_options() -> Options {
    Options {
        level_bytes: 200,
        level_ratio: std::num::NonZeroU64::new(2).unwrap(),
        ..Default::default()
    }
}

pub(super) fn layout_host() -> NativeDirectory {
    let options = Options {
        freeze_bytes: 1,
        ..layout_options()
    };
    NativeDirectory::new(PARTITION, options).with_seal(32 << 10)
}

fn relocation_host() -> NativeDirectory {
    // Freeze every commit by entries while preserving the normal byte charge.
    let options = Options {
        freeze_entries: 0,
        ..layout_options()
    };
    NativeDirectory::new(PARTITION, options).with_seal(32 << 10)
}
fn sliced_host() -> NativeDirectory {
    let starts = [6u8, 11, 16].map(|n| vec![n]).to_vec();
    let limits = exact_store_web::native::parts::Limits::default();
    layout_host().with_families(starts).with_parts(limits, 1)
}
fn plain_host() -> NativeDirectory {
    NativeDirectory::new(PARTITION, Default::default())
}

/// Every odd commit's value 4 KiB, kept apart in a value file by a flush.
fn split(n: usize) -> Vec<u8> {
    vec![n as u8; if n % 2 == 1 { 4096 } else { 50 }]
}
/// Every odd commit's value from 1,024 to 4,095 bytes, each kept apart by a flush.
fn short_apart(n: usize) -> Vec<u8> {
    vec![n as u8; 1_024 + n * 1_181 % 3_072]
}
/// Every odd commit's value 6,000 bytes, so a file's dead values pay for a relocation.
fn relocated(n: usize) -> Vec<u8> {
    vec![n as u8; if n % 2 == 1 { 6_000 } else { 50 }]
}
fn small(n: usize) -> Vec<u8> {
    vec![n as u8; 50]
}

/// Twenty strict commits under a small level size and seal, each followed by maintenance
/// to rest: freezes, flush publications, joins and level merges, spares made and first
/// used, run files retired by an unlink and its directory sync.
fn layout(name: &'static str, key: fn(usize) -> u8, value: fn(usize) -> Vec<u8>) -> History {
    let calls = (0..20)
        .flat_map(|_| [Call::Strict, Call::Maintain])
        .collect();
    History {
        name,
        calls,
        key,
        value,
        host: layout_host,
    }
}

/// The held cut explorer's history (`held_tests`): jobs whose appends span calls, and a
/// holder discarded after `Full`.
fn held() -> History {
    use super::super::held_tests::{self as held, Call as Held};
    let calls = (held::history().into_iter())
        .map(|c| match c {
            Held::Commit => Call::Strict,
            Held::Rest => Call::Maintain,
            Held::Full => Call::Full,
        })
        .collect();
    History {
        name: "held appends",
        calls,
        key: held::key,
        value: held::value,
        host: held::host,
    }
}

/// Every history: the layout's, its values apart under 4 KiB, values relocated by cleaning, merges sliced across four
/// key families, a close followed by commits whose heads a cut tears, a kill followed by a
/// recovery, and jobs whose appends span calls.
fn histories() -> Vec<History> {
    use Call::*;
    let mut sliced = layout(
        "sliced merges",
        |n| ((n - 1) % 4 * 5 + (n - 1) / 4 + 1) as u8,
        split,
    );
    sliced.host = sliced_host;
    let mut relocation = layout("relocation", |n| ((n - 1) % 5 + 1) as u8, relocated);
    relocation.host = relocation_host;
    vec![
        layout("layout", |n| n as u8, split),
        layout(
            "short values apart",
            |n| n as u8,
            |n| match n % 2 {
                1 => short_apart(n),
                _ => small(n),
            },
        ),
        relocation,
        sliced,
        closes(),
        History {
            name: "recovery",
            calls: vec![
                Strict, Strict, Relaxed, Kill, Open, Strict, Relaxed, Kill, Open, Maintain, Strict,
            ],
            key: |n| n as u8,
            value: small,
            host: plain_host,
        },
        held(),
        #[cfg(all(target_os = "linux", feature = "observe"))]
        History {
            name: "written room",
            calls: vec![Strict, Maintain],
            key: |n| n as u8,
            value: small,
            host: plain_host,
        },
    ]
}

/// A close, then a commit whose head a cut tears, twice, with relaxed commits between.
fn closes() -> History {
    use Call::*;
    History {
        name: "close then a torn head",
        calls: vec![
            Strict, Relaxed, Strict, Close, Open, Strict, Relaxed, Close, Open, Relaxed, Strict,
        ],
        key: |n| n as u8,
        value: small,
        host: plain_host,
    }
}

/// Which commits a cut keeps a claim on, carried across a history's calls: the commits a
/// completed barrier covers, and the commits each head slot names.
#[derive(Clone, Default)]
struct Track {
    barriered: usize,
    /// The commit count each inode's last write holds, for a log.
    written: BTreeMap<u64, usize>,
    heads: [usize; SLOTS - HEADS],
    pending: [Option<usize>; SLOTS - HEADS],
}
impl Track {
    /// A later write does not lower the reader's floor until a sync returns.
    fn head(&self) -> usize {
        self.heads.into_iter().max().unwrap_or(0)
    }
    /// `class` is the operation's role; `commit` the count its writes to a log hold.
    fn step(&mut self, class: &str, op: &NativeOp, commit: usize) {
        match (class, op) {
            ("write log" | "write staged", NativeOp::Write(id, ..)) => {
                self.written.insert(*id, commit);
            }
            ("sync log" | "sync staged", NativeOp::Sync(id)) => {
                let covered = self.written.get(id).copied().unwrap_or(0);
                self.barriered = self.barriered.max(covered);
            }
            ("write head", NativeOp::Write(_, at, _)) => {
                self.pending[at / UNIT - HEADS] = Some(self.barriered);
            }
            ("sync slots", _) => {
                for i in 0..self.heads.len() {
                    if let Some(c) = self.pending[i].take() {
                        self.heads[i] = c;
                    }
                }
            }
            _ => {}
        }
    }
    /// The heads an image holds, all durable: each names what the reader in another process
    /// reads under it, with only its own head and the one it names present.
    fn of(image: &Image, chain: usize) -> Self {
        let mut t = Self {
            barriered: chain,
            ..Self::default()
        };
        let Some((selector, _)) = super::super::cuts_tests::selected(image) else {
            return t;
        };
        let dir = exact_store_reader::native_directory(PARTITION, &selector).unwrap() + "/0";
        let Some(bytes) = image.get(&dir).filter(|b| b.len() == SLOTS * UNIT) else {
            return t;
        };
        let store = read_selector(&selector).unwrap().store;
        for (i, head) in bytes[HEADS * UNIT..].chunks_exact(UNIT).enumerate() {
            let Some(head) = read_head(head, store) else {
                continue;
            };
            let mut alone = image.clone();
            for (at, other) in alone.get_mut(&dir).unwrap()[HEADS * UNIT..]
                .chunks_exact_mut(UNIT)
                .enumerate()
            {
                if at != i && read_head(other, store).is_none_or(|h| h.generation != head.durable) {
                    other.fill(0);
                }
            }
            if let Ok((_, c)) = judge_tests::synced(&alone, Seed::None) {
                t.heads[i] = (c as usize).min(chain);
            }
        }
        t
    }
}

/// How much of the product the run explores.
#[derive(Clone, Copy)]
struct Bounds {
    /// Histories' calls past this one are not run.
    calls: usize,
    /// A second cut judges at most this many images of each cell, chosen by digest among
    /// those of one operation; an image whose leg holds a cell judged fewer times is cut
    /// again; none at 0.
    quota: usize,
    /// The initial allowance of through-legs for each first-cut cell.
    through: usize,
    seed: Seed,
    /// The seed of the cell floors: no image of this cell is judged.
    drop: Option<&'static str>,
}

/// Counts of one run.
#[derive(Default, Debug)]
struct Counts {
    images: usize,
    unique: usize,
    writers: usize,
    mutated: BTreeMap<&'static str, usize>,
    reopened: usize,
    second: usize,
    second_unique: usize,
    /// Images explored by the kind of call cut.
    by_call: BTreeMap<String, usize>,
    /// Legs run through their first job, by first cut's cell.
    through: BTreeMap<String, usize>,
    /// Files the writer's legs had written in their directory, and bytes written to them.
    files: usize,
    bytes: u64,
    cells: cells_tests::Cells,
    /// Images cut after an unlink and before the directory sync that carries it, by the
    /// kind of file unlinked; and files no root named that a writer's leg removed, by kind.
    uncarried: BTreeMap<String, usize>,
    swept: BTreeMap<&'static str, usize>,
}

/// Each changing operation of a leg before `end`: its index in the leg and its class.
fn classes(leg: &Leg, end: usize) -> Vec<(usize, String)> {
    let Some(before) = &leg.before else {
        return Vec::new();
    };
    let mut roles = Roles::of(before);
    (leg.ops.iter().enumerate())
        .filter(|(_, op)| op.changes())
        .map(|(i, op)| (i, roles.class(&before.root, op)))
        .filter(|(i, _)| *i < end)
        .collect()
}

/// Where a first cut was made: the call's index and kind, the operation's index among
/// those that change and its class.
struct At {
    s: usize,
    k: usize,
    call: String,
    class: String,
}
impl At {
    fn cell(&self) -> String {
        cells_tests::first(&self.call, &self.class)
    }
}

const SLICED_MERGE_RETIREMENT: &str = "second | merge root | write root | first job | unlink run";

/// One run's state: the history's prefixes, the readings cached by image, the violations.
struct Run<'a> {
    history: &'a History,
    bounds: Bounds,
    prefix: Prefixes,
    cache: BTreeMap<u64, Reading>,
    found: Vec<Violation>,
    counts: Counts,
    scratch: judge_tests::Scratch,
    /// The last sliced-merges root-write boundary given a through-leg.
    last_merge_root_through: Option<(usize, usize)>,
    /// The names unlinked and not yet carried where the image under judgement was cut.
    uncarried: Vec<String>,
}

impl Run<'_> {
    fn violation(&mut self, law: &'static str, group: String, reproduction: &str, detail: String) {
        self.found.push(Violation {
            instrument: "readers",
            law,
            group,
            reproduction: reproduction.to_owned(),
            detail,
        });
    }

    /// The writer's host, with the seed it carries.
    /// The three readings of `image`, and the writer's leg when it ran now, charged to
    /// `cell`.
    fn read(&mut self, image: &Image, d: u64, cell: &str, through: bool) -> (Reading, Option<Leg>) {
        if let Some(r) = self.cache.get(&d) {
            return (r.clone(), None);
        }
        let host = (self.history.host)();
        let seed = self.bounds.seed;
        let leg = judge_tests::writer_leg(image, &host, seed, &mut self.scratch, through);
        self.counts.cells.get(cell).legs += 1;
        let reading = Reading {
            synced: judge_tests::synced(image, self.bounds.seed),
            independent: judge_tests::independent(image),
            written: leg.reading.clone(),
            written_commit: leg.commit,
        };
        self.counts.writers += 1;
        self.cache.insert(d, reading.clone());
        (reading, Some(leg))
    }

    /// Judges one image under `p`: the three readers, the dead-unit mutation, and, where
    /// the leg wrote and holds a cell under the quota, a second cut.
    fn judge(&mut self, image: &Image, p: &Promise, place: &str, group: &str, at: &At) {
        let d = digest(image);
        let reproduction = format!("{} {place} image {d:016x}", self.history.name);
        let cell = at.cell();
        if self.bounds.drop == Some(cell.as_str()) {
            return;
        }
        let c = self.counts.cells.get(&cell);
        c.judged += 1;
        c.places.insert((at.s, at.k, 0));
        let ran = self.counts.through.get(&cell).copied().unwrap_or(0);
        // A single boundary can spend the allowance on variants whose first merge
        // keeps every run file. Try one fresh leg at each later boundary until a
        // first job retires a run and its second cuts meet the floor.
        let merge_root_place = (self.history.name == "sliced merges"
            && at.call == "merge root"
            && at.class == "write root")
            .then_some((at.s, at.k));
        let extra = self.bounds.through > 0
            && ran >= self.bounds.through
            && merge_root_place.is_some()
            && merge_root_place != self.last_merge_root_through
            && self.counts.cells.judged(SLICED_MERGE_RETIREMENT)
                < self.bounds.quota.min(cells_tests::FLOOR);
        let through = self.bounds.quota > 0 && (ran < self.bounds.through || extra);
        let (reading, leg) = self.read(image, d, &cell, through);
        let fresh = leg.is_some();
        for (law, detail) in laws(&reading, p, &self.prefix) {
            self.violation(law, group.into(), &reproduction, detail);
        }
        let Some(leg) = leg else { return };
        if through && merge_root_place.is_some() {
            self.last_merge_root_through = merge_root_place;
        }
        for (law, detail) in &leg.broken {
            // A leftover whose unlink this cut left uncarried is a retired file a cut
            // returned, which the sweep must remove (LLP 1172.026.004.002.003 §10).
            let returned = (self.uncarried.iter()).any(|n| detail.contains(&format!(" {n},")));
            let law = match (*law, returned) {
                ("unnamed-file-swept", true) => "returned-file-left",
                _ => law,
            };
            self.violation(law, group.into(), &reproduction, detail.clone());
        }
        for kind in &leg.swept {
            *self.counts.swept.entry(kind).or_default() += 1;
        }
        self.counts.unique += usize::from(fresh);
        self.mutate(image, d, &reading, group, &reproduction, &cell);
        let held = self.hold(&leg, at);
        if through && held.iter().any(|c| c.contains(cells_tests::FIRST_JOB)) {
            *self.counts.through.entry(cell).or_default() += 1;
        }
        let quota = self.bounds.quota;
        let wanted = held.iter().any(|c| self.counts.cells.judged(c) < quota);
        if wanted && reading.written.is_ok() {
            self.second_cut(image, p, leg, &reading, &reproduction, at);
        }
    }

    /// Each second-cut cell `leg`, a first cut's at `at`, holds, cut or not.
    fn hold(&mut self, leg: &Leg, at: &At) -> BTreeSet<String> {
        let mut held = BTreeSet::new();
        for (i, class) in classes(leg, leg.ops.len()) {
            let phase = cells_tests::phase(&leg.slices, leg.opened, i);
            held.insert(cells_tests::second(&at.call, &at.class, phase, &class));
        }
        if !held.is_empty() {
            held.insert(cells_tests::second(
                &at.call,
                &at.class,
                "the end",
                "after the leg",
            ));
        }
        for cell in &held {
            self.counts.cells.get(cell).held += 1;
        }
        held
    }

    /// One dead unit of `image` damaged: nothing any of the three readers returns changes.
    fn mutate(
        &mut self,
        image: &Image,
        d: u64,
        reading: &Reading,
        group: &str,
        reproduction: &str,
        cell: &str,
    ) {
        let units = match self.bounds.seed {
            Seed::LiveUnit => live_unit(image).into_iter().collect(),
            _ => dead_units(image),
        };
        if units.is_empty() {
            return;
        }
        let (class, file, at) = units[(d % units.len() as u64) as usize].clone();
        *self.counts.mutated.entry(class).or_default() += 1;
        let mutant = damaged(image, &file, at);
        let host = (self.history.host)();
        let leg = judge_tests::writer_leg(&mutant, &host, Seed::None, &mut self.scratch, false);
        self.counts.cells.get(cell).legs += 1;
        let after = Reading {
            synced: judge_tests::synced(&mutant, self.bounds.seed),
            independent: judge_tests::independent(&mutant),
            written: leg.reading,
            written_commit: leg.commit,
        };
        for (reader, same) in [
            ("reader in another process", after.synced == reading.synced),
            (
                "independent reader",
                after.independent == reading.independent,
            ),
            (
                "writer",
                after.written == reading.written && after.written_commit == reading.written_commit,
            ),
        ] {
            if !same {
                let detail = format!("{class}: {file} at {at}: the {reader} answered otherwise");
                let law = "dead-unit-changed";
                self.violation(
                    law,
                    format!("{group}, {class}, {reader}"),
                    reproduction,
                    detail,
                );
            }
        }
    }

    /// Cuts the leg of `image` at each operation whose cell is judged fewer times than the
    /// quota; each image the cut model gives there, by digest until the cell meets the
    /// quota, is judged by the three readers, holding every row the open returned once it
    /// returned.
    fn second_cut(
        &mut self,
        image: &Image,
        p: &Promise,
        leg: Leg,
        reading: &Reading,
        reproduction: &str,
        at: &At,
    ) {
        self.counts.reopened += 1;
        let mut leg = leg;
        if self.bounds.seed == Seed::RootBeforeSync {
            sync_after_root(&mut leg);
        }
        let before = leg.before.unwrap();
        let chain = reading
            .independent
            .as_ref()
            .map_or(p.offered, |r| r.1 as usize);
        let mut track = Track::of(image, chain);
        let mut roles = Roles::of(&before);
        let mut m = before.model();
        let returned = reading.written.clone().ok();
        let changing: Vec<(usize, &NativeOp)> = (leg.ops.iter().enumerate())
            .filter(|(_, op)| op.changes())
            .collect();
        for k in 0..=changing.len() {
            let after_open = k == changing.len() || changing[k].0 >= leg.opened;
            let q = Promise {
                barriered: chain.max(track.barriered),
                head: track.head().min(chain),
                returned: if after_open {
                    returned.clone()
                } else {
                    p.returned.clone()
                },
                ..p.clone()
            };
            let class = changing.get(k).map_or("the end".to_string(), |(_, op)| {
                roles.class(&before.root, op)
            });
            let (phase, op) = match changing.get(k) {
                Some((i, _)) => (
                    cells_tests::phase(&leg.slices, leg.opened, *i),
                    class.as_str(),
                ),
                None => ("the end", "after the leg"),
            };
            let cell = cells_tests::second(&at.call, &at.class, phase, op);
            let mut images = Vec::new();
            let dropped = self.bounds.drop == Some(cell.as_str());
            if self.counts.cells.judged(&cell) < self.bounds.quota && !dropped {
                m.images(&before.root, |j| images.push((digest(&j), j)));
                images.sort_by_key(|(d, _)| *d);
            }
            for (dj, j) in images {
                if self.counts.cells.judged(&cell) >= self.bounds.quota {
                    break;
                }
                self.counts.second += 1;
                let unique = !self.cache.contains_key(&dj);
                self.counts.second_unique += usize::from(unique);
                let place = format!("{reproduction}, then its open cut before {class} ({k})");
                let group = format!("second cut, {phase}, before {class}");
                let c = self.counts.cells.get(&cell);
                c.judged += 1;
                c.places.insert((at.s, at.k, k + 1));
                let (r, leg) = self.read(&j, dj, &cell, false);
                for (law, detail) in laws(&r, &q, &self.prefix) {
                    self.violation(law, group.clone(), &place, detail);
                }
                for (law, detail) in leg.iter().flat_map(|l| l.broken.clone()) {
                    self.violation(law, group.clone(), &place, detail);
                }
            }
            if let Some((_, op)) = changing.get(k) {
                track.step(&class, op, chain);
                m.step(op);
            }
        }
    }
}

/// Moves each run file's unlink to before the barrier of the preceding flagged head.
fn unlink_before_head(ops: &mut Vec<(NativeOp, String)>, slots: u64, store: u128) {
    let mut at = 0;
    while at < ops.len() {
        if matches!(&ops[at].0, NativeOp::Unlink(path) if super::super::cuts_tests::run_file(path))
        {
            let head = ops[..at].iter().rposition(|op| match &op.0 {
                NativeOp::Write(id, to, bytes) if *id == slots && *to >= HEADS * UNIT => {
                    read_head(bytes, store).is_some_and(|h| h.synced)
                }
                _ => false,
            });
            let synced = head.and_then(|h| {
                (h..at).find(|&i| matches!(&ops[i].0, NativeOp::Sync(id) if *id == slots))
            });
            if let Some(to) = synced {
                let op = ops.remove(at);
                ops.insert(to, op);
            }
        }
        at += 1;
    }
}

/// Moves each run file's sync in the leg's first job to the job's end, after its root.
fn sync_after_root(leg: &mut Leg) {
    let in_job = |i: usize| cells_tests::phase(&leg.slices, leg.opened, i) == "first job";
    let syncs: Vec<usize> = (classes(leg, leg.ops.len()).into_iter())
        .filter(|(i, class)| class == "sync run" && in_job(*i))
        .map(|(i, _)| i)
        .collect();
    let jobs = leg.slices.iter().filter(|s| cells_tests::in_job(&s.1));
    let Some(end) = jobs.map(|s| s.0).max() else {
        return;
    };
    for &i in syncs.iter().rev() {
        let op = leg.ops.remove(i);
        leg.ops.insert(end - 1, op);
    }
}

/// Runs `history` under `bounds`: every call's operations cut, each image judged.
fn explore(history: &History, bounds: Bounds) -> (Vec<Violation>, Counts) {
    let host = (history.host)();
    let root = tempfile::tempdir().unwrap();
    let mut h = Some(host.create(root.path(), 11, 1).unwrap());
    let slots = fs::metadata(host.active(root.path()).unwrap().join("0"))
        .unwrap()
        .ino();
    let store = read_selector(&fs::read(root.path().join("selector")).unwrap())
        .unwrap()
        .store;
    let mut prefix: Prefixes = vec![Vec::new()];
    let mut rows = BTreeMap::new();
    for n in 1..=history
        .calls
        .iter()
        .filter(|c| matches!(c, Call::Strict | Call::Relaxed))
        .count()
    {
        rows.insert(vec![(history.key)(n)], (history.value)(n));
        prefix.push(rows.clone().into_iter().collect());
    }
    let mut run = Run {
        history,
        bounds,
        prefix,
        cache: BTreeMap::new(),
        found: Vec::new(),
        counts: Counts::default(),
        scratch: judge_tests::Scratch::new(),
        last_merge_root_through: None,
        uncarried: Vec::new(),
    };
    let (mut track, mut offered, mut promised, mut returned) = (Track::default(), 0, 0, None);
    let tag = |ops: &mut Vec<(NativeOp, String)>, kind: &str| {
        ops.extend(
            host.events
                .take()
                .into_iter()
                .map(|op| (op, kind.to_owned())),
        );
    };
    for (s, &call) in history.calls.iter().enumerate().take(bounds.calls) {
        let base = Tree::take(root.path());
        host.events.take();
        let (was, kept) = (promised, returned.clone());
        let mut ops = Vec::new();
        match call {
            Call::Strict | Call::Relaxed => {
                offered += 1;
                let row = Operation::Put(vec![(history.key)(offered)], (history.value)(offered));
                let durability = match call {
                    Call::Strict => Durability::Strict,
                    _ => Durability::Relaxed,
                };
                let batch = Batch::new([row]).unwrap();
                h.as_mut().unwrap().commit(&batch, durability).unwrap();
                if call == Call::Strict {
                    promised = offered;
                }
                tag(&mut ops, &format!("{call:?} reply").to_lowercase());
            }
            Call::Maintain => loop {
                let h = h.as_mut().unwrap();
                let was = cells_tests::service(h);
                let more = h.maintain().unwrap();
                tag(&mut ops, &cells_tests::kind(&was, &cells_tests::service(h)));
                if !more {
                    break;
                }
            },
            Call::Full => {
                let h = h.as_mut().unwrap();
                let mut was = cells_tests::service(h);
                super::super::held_tests::refuse(h, &host, |h, _| {
                    let now = cells_tests::service(h);
                    tag(&mut ops, &cells_tests::kind(&was, &now));
                    was = now;
                })
                .unwrap();
            }
            Call::Close => {
                host.close(h.take().unwrap()).unwrap();
                promised = offered;
                tag(&mut ops, "close");
            }
            Call::Kill => drop(h.take()),
            Call::Open => {
                let opened = host.open(root.path(), 1).unwrap();
                returned = Some(all_rows(&opened).unwrap());
                h = Some(opened);
                tag(&mut ops, "open");
            }
        }
        if bounds.seed == Seed::UnlinkBeforeHead {
            unlink_before_head(&mut ops, slots, store);
        }
        let label = format!("{call:?}").to_lowercase();
        let mut m = base.model();
        let mut roles = Roles::of(&base);
        let changing: Vec<&(NativeOp, String)> = ops.iter().filter(|op| op.0.changes()).collect();
        let end_kind = ops.last().map_or(label.clone(), |op| op.1.clone());
        let mut images = 0;
        // Unlinks no directory sync has carried yet, by their directory and kind.
        let mut uncarried: Vec<(PathBuf, String, String)> = Vec::new();
        for k in 0..=changing.len() {
            let last = k == changing.len();
            let p = Promise {
                promised: if last { promised } else { was },
                offered,
                barriered: track.barriered,
                head: track.head(),
                returned: if last { returned.clone() } else { kept.clone() },
            };
            let class = changing
                .get(k)
                .map_or("the end".to_string(), |op| roles.class(root.path(), &op.0));
            let at = At {
                s,
                k,
                call: changing.get(k).map_or(end_kind.clone(), |op| op.1.clone()),
                class: class.clone(),
            };
            let mut cut = Vec::new();
            m.images(root.path(), |image| cut.push(image));
            for (_, kind, _) in &uncarried {
                *run.counts.uncarried.entry(kind.clone()).or_default() += cut.len();
            }
            run.uncarried = uncarried.iter().map(|u| u.2.clone()).collect();
            for image in cut {
                images += 1;
                let place = format!("call {s} ({label}) cut before {class} ({k})");
                let group = format!("{label}, before {class}");
                run.judge(&image, &p, &place, &group, &at);
            }
            if let Some(op) = changing.get(k) {
                track.step(&class, &op.0, offered);
                m.step(&op.0);
                match &op.0 {
                    NativeOp::Unlink(p) if p.parent().is_some() => {
                        let name = p.file_name().unwrap_or_default().to_string_lossy();
                        let dir = p.parent().unwrap().to_owned();
                        uncarried.push((dir, class.clone(), name.into_owned()));
                    }
                    NativeOp::Directory(d) => uncarried.retain(|u| &u.0 != d),
                    _ => {}
                }
            }
        }
        run.counts.images += images;
        *run.counts.by_call.entry(label).or_default() += images;
    }
    run.counts.files = run.scratch.files;
    run.counts.bytes = run.scratch.bytes;
    (run.found, run.counts)
}

/// The violations of `history` under `bounds`, grouped, its counts, and a line of them.
fn reading(history: &History, bounds: Bounds) -> (Vec<Violation>, Counts, String) {
    let t = std::time::Instant::now();
    let (found, c) = explore(history, bounds);
    let mut line = format!(
        "{}: {} images ({} unique, {} writer legs); by call {:?}; mutated {:?}; {} second cuts of {} images ({} unique); {} files written, {} bytes; {:?}",
        history.name,
        c.images,
        c.unique,
        c.writers,
        c.by_call,
        c.mutated,
        c.reopened,
        c.second,
        c.second_unique,
        c.files,
        c.bytes,
        t.elapsed()
    );
    let legs = |f: &dyn Fn(&str) -> bool| -> usize {
        (c.cells.0.iter())
            .filter(|(n, _)| f(n))
            .map(|(_, c)| c.legs)
            .sum()
    };
    let through: usize = c.through.values().sum();
    line += &format!(
        "\n  legs: {} on first cuts and their mutants, {} on second cuts, {} of them inside a \
         first job after a restart; {through} legs run through their first job",
        legs(&|n| n.starts_with("first |")),
        legs(&|n| n.starts_with("second |")),
        legs(&|n| n.contains(cells_tests::FIRST_JOB)),
    );
    line += &format!(
        "\n  images cut between an unlink and the sync carrying it {:?}; swept by a writer's leg {:?}",
        c.uncarried, c.swept
    );
    (grouped(found), c, line)
}

/// A reading of one history named by `READERS_HISTORY`, its calls, its quota and through
/// count (`READERS_QUOTA`, `READERS_THROUGH`) and a seed from the environment, printing every violation; nothing without the name.
#[test]
#[ignore = "a reading, by hand"]
fn readers_reading() {
    let var = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let Ok(name) = std::env::var("READERS_HISTORY") else {
        return println!("READERS_HISTORY names no history: nothing read");
    };
    let seed = match std::env::var("READERS_SEED").unwrap_or_default().as_str() {
        "ReaderPastHead" => Seed::ReaderPastHead,
        "SweepNamed" => Seed::SweepNamed,
        "LiveUnit" => Seed::LiveUnit,
        "UnlinkBeforeHead" => Seed::UnlinkBeforeHead,
        "RetireEarly" => Seed::RetireEarly,
        "FrozenAtHeadEnd" => Seed::FrozenAtHeadEnd,
        "RootBeforeSync" => Seed::RootBeforeSync,
        "SweepKeepsRuns" => Seed::SweepKeepsRuns,
        "NewestRoot" => Seed::NewestRoot,
        "SlotCommitOnly" => Seed::SlotCommitOnly,
        _ => Seed::None,
    };
    let bounds = Bounds {
        calls: var("READERS_CALLS", 1000) as usize,
        quota: var("READERS_QUOTA", 8) as usize,
        through: var("READERS_THROUGH", 4) as usize,
        seed,
        drop: None,
    };
    for history in histories().iter().filter(|h| h.name == name) {
        let (found, counts, line) = reading(history, bounds);
        println!("{line}\n{}", counts.cells.table());
        for v in &found {
            println!(
                "{} | {} | {} | {} | {}",
                v.instrument, v.law, v.group, v.reproduction, v.detail
            );
        }
    }
}
