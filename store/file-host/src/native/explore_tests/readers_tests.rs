//! The three readers on every cut image (LLP 1172.026.004.002 §3, §4; LLP
//! 1172.026.004.002.001 §7). Each history is cut before every operation that changes what
//! a cut leaves and after its last, under every image the cut model gives. On each image
//! the reader in another process, the independent reader and a writer's open with its
//! first maintenance slice and a scan run; one unit that nothing needs is damaged and the
//! three run again and must answer alike; and an image whose open writes is cut again at
//! every operation of that open and slice, by a seeded sample, with the three readers on
//! each image of that second cut. Exactly the findings pinned in `findings.txt` under
//! `readers` occur.
use super::*;
use judge_tests::{damaged, dead_units, laws, live_unit, Leg, Prefixes, Promise, Reading, Seed};

mod hourly_tests;
mod judge_tests;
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

pub(super) fn layout_host() -> NativeDirectory {
    let options = Options {
        freeze_bytes: 1,
        level_bytes: 200,
        level_ratio: std::num::NonZeroU64::new(2).unwrap(),
        ..Default::default()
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

/// Every history: the layout's, values relocated by cleaning, merges sliced across four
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
    vec![
        layout("layout", |n| n as u8, split),
        layout("relocation", |n| ((n - 1) % 5 + 1) as u8, relocated),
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
    heads: [usize; 2],
    pending: [Option<usize>; 2],
}
impl Track {
    /// The newest head made durable that no write since has begun to overwrite.
    fn head(&self) -> usize {
        (0..2)
            .filter(|&i| self.pending[i].is_none())
            .map(|i| self.heads[i])
            .max()
            .unwrap_or(0)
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
                self.pending[at / UNIT - 3] = Some(self.barriered);
            }
            ("sync slots", _) => {
                for i in 0..2 {
                    if let Some(c) = self.pending[i].take() {
                        self.heads[i] = c;
                    }
                }
            }
            _ => {}
        }
    }
    /// The heads an image holds, all durable: each names what the reader in another process
    /// reads under it, with the other head slot cleared.
    fn of(image: &Image, chain: usize) -> Self {
        let mut t = Self {
            barriered: chain,
            ..Self::default()
        };
        let Some((selector, _)) = super::super::cuts_tests::selected(image) else {
            return t;
        };
        let dir = exact_store_reader::native_directory(PARTITION, &selector).unwrap() + "/0";
        if image.get(&dir).is_none_or(|b| b.len() != 5 * UNIT) {
            return t;
        }
        for i in 0..2 {
            let mut alone = image.clone();
            let other = (4 - i) * UNIT;
            alone.get_mut(&dir).unwrap()[other..other + UNIT].fill(0);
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
    /// A second cut explores one image in this many of those whose open writes, chosen by
    /// the image's digest, the first of each call, and any whose open or first slice holds
    /// a kind of operation no second cut of the history has cut before; none at 0.
    second: u64,
    seed: Seed,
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
    /// Writing legs whose open or first slice holds each kind of operation.
    kinds: BTreeMap<String, usize>,
    /// Second cuts made before each kind of operation.
    cut: BTreeMap<String, usize>,
    /// Files the writer's legs had written in their directory, and bytes written to them.
    files: usize,
    bytes: u64,
    /// Images cut after an unlink and before the directory sync that carries it, by the
    /// kind of file unlinked; and files no root named that a writer's leg removed, by kind.
    uncarried: BTreeMap<String, usize>,
    swept: BTreeMap<&'static str, usize>,
}

impl Counts {
    /// The kinds of operation writing opens hold that no second cut was made before.
    fn uncut(&self) -> Vec<&String> {
        self.kinds
            .keys()
            .filter(|k| !self.cut.contains_key(*k))
            .collect()
    }
}

/// The kinds of each changing operation of a leg: `open` or `slice`, then its class.
fn kinds(leg: &Leg) -> Vec<String> {
    let Some(before) = &leg.before else {
        return Vec::new();
    };
    let mut roles = Roles::of(before);
    (leg.ops.iter().enumerate())
        .filter(|(_, op)| op.changes())
        .map(|(i, op)| {
            let call = if i < leg.opened { "open" } else { "slice" };
            format!("{call}: {}", roles.class(&before.root, op))
        })
        .collect()
}

/// One run's state: the history's prefixes, the readings cached by image, the violations.
struct Run<'a> {
    history: &'a History,
    bounds: Bounds,
    prefix: Prefixes,
    cache: BTreeMap<u64, Reading>,
    found: Vec<Violation>,
    counts: Counts,
    scratch: judge_tests::Scratch,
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

    /// The three readings of `image`, and the writer's leg when it ran now.
    fn read(&mut self, image: &Image, d: u64) -> (Reading, Option<Leg>) {
        if let Some(r) = self.cache.get(&d) {
            return (r.clone(), None);
        }
        let host = (self.history.host)();
        let leg = judge_tests::writer_leg(image, &host, self.bounds.seed, &mut self.scratch);
        let reading = Reading {
            synced: judge_tests::synced(image, self.bounds.seed),
            independent: judge_tests::independent(image),
            written: leg.reading.clone(),
        };
        self.counts.writers += 1;
        self.cache.insert(d, reading.clone());
        (reading, Some(leg))
    }

    /// Judges one image under `p`: the three readers, the dead-unit mutation, and, where
    /// `second` and the open wrote, a second cut at every operation of the open and slice.
    fn judge(&mut self, image: &Image, p: &Promise, place: &str, group: &str, second: bool) {
        let d = digest(image);
        let reproduction = format!("{} {place} image {d:016x}", self.history.name);
        let (reading, leg) = self.read(image, d);
        let fresh = leg.is_some();
        for (law, detail) in laws(&reading, p, &self.prefix) {
            self.violation(law, group.into(), &reproduction, detail);
        }
        let Some(leg) = leg else { return };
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
        self.mutate(image, d, &reading, group, &reproduction);
        let writes = leg.ops.iter().any(NativeOp::changes);
        let chosen = self.bounds.second > 0 && d % self.bounds.second == 0;
        let mut kinds = kinds(&leg);
        kinds.sort();
        kinds.dedup();
        let uncut = kinds.iter().any(|k| !self.counts.cut.contains_key(k));
        for k in kinds {
            *self.counts.kinds.entry(k).or_default() += 1;
        }
        let second = (second || uncut) && self.bounds.second > 0;
        if writes && (second || chosen) && reading.written.is_ok() {
            self.second_cut(image, p, leg, &reading, &reproduction);
        }
    }

    /// One dead unit of `image` damaged: nothing any of the three readers returns changes.
    fn mutate(
        &mut self,
        image: &Image,
        d: u64,
        reading: &Reading,
        group: &str,
        reproduction: &str,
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
        let leg = judge_tests::writer_leg(&mutant, &host, Seed::None, &mut self.scratch);
        let after = Reading {
            synced: judge_tests::synced(&mutant, self.bounds.seed),
            independent: judge_tests::independent(&mutant),
            written: leg.reading,
        };
        for (reader, same) in [
            ("reader in another process", after.synced == reading.synced),
            (
                "independent reader",
                after.independent == reading.independent,
            ),
            ("writer", after.written == reading.written),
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

    /// Cuts the open and first slice of `image` at each operation; each image the cut model
    /// gives is judged by the three readers, holding every row the open returned once it
    /// returned.
    fn second_cut(&mut self, image: &Image, p: &Promise, leg: Leg, reading: &Reading, at: &str) {
        self.counts.reopened += 1;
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
            if let Some((i, _)) = changing.get(k) {
                let call = if *i < leg.opened { "open" } else { "slice" };
                *self
                    .counts
                    .cut
                    .entry(format!("{call}: {class}"))
                    .or_default() += 1;
            }
            let mut images = Vec::new();
            m.images(&before.root, |j| images.push(j));
            for j in images {
                self.counts.second += 1;
                let dj = digest(&j);
                let unique = !self.cache.contains_key(&dj);
                self.counts.second_unique += usize::from(unique);
                let place = format!("{at}, then its open cut before {class} ({k})");
                let group = format!("second cut, before {class}");
                let (r, leg) = self.read(&j, dj);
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

/// Moves each run file's unlink to before the sync of the first head written ahead of it.
fn unlink_before_head(ops: &mut Vec<NativeOp>, slots: u64) {
    let mut at = 0;
    while at < ops.len() {
        if matches!(&ops[at], NativeOp::Unlink(path) if super::super::cuts_tests::run_file(path)) {
            let head = ops[..at].iter().rposition(
                |op| matches!(op, NativeOp::Write(id, to, _) if *id == slots && *to >= 3 * UNIT),
            );
            let synced = head.and_then(|h| {
                (h..at).find(|&i| matches!(&ops[i], NativeOp::Sync(id) if *id == slots))
            });
            if let Some(to) = synced {
                let op = ops.remove(at);
                ops.insert(to, op);
            }
        }
        at += 1;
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
        uncarried: Vec::new(),
    };
    let (mut track, mut offered, mut promised, mut returned) = (Track::default(), 0, 0, None);
    for (s, &call) in history.calls.iter().enumerate().take(bounds.calls) {
        let base = Tree::take(root.path());
        host.events.take();
        let (was, kept) = (promised, returned.clone());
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
            }
            Call::Maintain => while h.as_mut().unwrap().maintain().unwrap() {},
            Call::Full => {
                let h = h.as_mut().unwrap();
                super::super::held_tests::refuse(h, &host, |_, _| {}).unwrap();
            }
            Call::Close => {
                host.close(h.take().unwrap()).unwrap();
                promised = offered;
            }
            Call::Kill => drop(h.take()),
            Call::Open => {
                let opened = host.open(root.path(), 1).unwrap();
                returned = Some(all_rows(&opened).unwrap());
                h = Some(opened);
            }
        }
        let mut ops = host.events.take();
        if bounds.seed == Seed::UnlinkBeforeHead {
            unlink_before_head(&mut ops, slots);
        }
        let label = format!("{call:?}").to_lowercase();
        let mut m = base.model();
        let mut roles = Roles::of(&base);
        let changing: Vec<&NativeOp> = ops.iter().filter(|op| op.changes()).collect();
        let (mut images, reopened) = (0, run.counts.reopened);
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
                .map_or("the end".to_string(), |op| roles.class(root.path(), op));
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
                // Each call's first image whose open writes is cut again.
                let second = run.counts.reopened == reopened;
                run.judge(&image, &p, &place, &group, second);
            }
            if let Some(op) = changing.get(k) {
                track.step(&class, op, offered);
                m.step(op);
                match op {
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
        history.name, c.images, c.unique, c.writers, c.by_call, c.mutated, c.reopened, c.second, c.second_unique, c.files, c.bytes, t.elapsed()
    );
    line += &format!(
        "\n  images cut between an unlink and the sync carrying it {:?}; swept by a writer's leg {:?}",
        c.uncarried, c.swept
    );
    for (kind, legs) in &c.kinds {
        let cut = c.cut.get(kind).copied().unwrap_or(0);
        line += &format!("\n  {kind}: in {legs} writing legs, {cut} second cuts before it");
    }
    (grouped(found), c, line)
}

/// A reading of one history named by `READERS_HISTORY`, its calls, its second-cut rate and
/// a seed from the environment, printing every violation; nothing without the name.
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
        "SweepKeepsRuns" => Seed::SweepKeepsRuns,
        "NewestRoot" => Seed::NewestRoot,
        _ => Seed::None,
    };
    let bounds = Bounds {
        calls: var("READERS_CALLS", 1000) as usize,
        second: var("READERS_SECOND", 1),
        seed,
    };
    for history in histories().iter().filter(|h| h.name == name) {
        let (found, _, line) = reading(history, bounds);
        println!("{line}");
        for v in &found {
            println!(
                "{} | {} | {} | {} | {}",
                v.instrument, v.law, v.group, v.reproduction, v.detail
            );
        }
    }
}
