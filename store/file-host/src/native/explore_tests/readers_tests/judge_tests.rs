//! The three readers of one image, and the unit an image holds that nothing needs.
use super::super::*;
use super::cells_tests;
use exact_store_reader::read_native_synced;
use exact_store_web::native::Slots;
use std::os::unix::fs::FileExt;

/// What a history promises at one cut, in commits numbered from one.
#[derive(Clone, Debug)]
pub struct Promise {
    /// Every commit through this one was acknowledged strict, or covered by one that was.
    pub promised: usize,
    /// No commit past this one was offered.
    pub offered: usize,
    /// No commit past this one had a completed barrier: a head names no more.
    pub barriered: usize,
    /// The newest head a completed barrier made durable names this commit.
    pub head: usize,
    /// Rows an open of this store returned before the cut.
    pub returned: Option<Rows>,
}

/// The rows each commit count leaves: `prefix[c]` after commits `1..=c`.
pub type Prefixes = Vec<Rows>;

/// A reading's outcome, comparable between an image and its mutant.
pub type Read = Result<(Rows, u64), String>;

/// What the three readers found in one image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// The reader in another process: each log to the end its head names.
    pub synced: Read,
    /// The independent reader, offline, over every log's whole chain.
    pub independent: Read,
    /// The writer's open, its first maintenance slice and a scan.
    pub written: Result<Rows, String>,
    pub written_commit: Option<u64>,
}

/// The writer's leg, with what its open and first slice did to the image.
pub struct Leg {
    pub reading: Result<Rows, String>,
    pub commit: Option<u64>,
    /// The partition before the open, with inodes, for a second cut.
    pub before: Option<Tree>,
    /// The open's operations, then the first slice's.
    pub ops: Vec<NativeOp>,
    pub opened: usize,
    /// Each maintenance call's end in `ops` and its kind (`cells_tests::kind`).
    pub slices: Vec<(usize, String)>,
    /// Laws the leg broke after its open returned.
    pub broken: Vec<(&'static str, String)>,
    /// What the leg removed of the files no root named before its open, by kind.
    pub swept: Vec<&'static str>,
}

/// A mutation the instrument's seeds make in place of the sound one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Seed {
    #[default]
    None,
    /// The reader in another process reads every log to its chain's end.
    ReaderPastHead,
    /// After the first slice a file the selected root names is gone, as a sweep that
    /// removed it would leave it.
    SweepNamed,
    /// The dead-unit mutation damages the selected root's live log's first unit instead.
    LiveUnit,
    /// Each run file's unlink comes before the sync of its retiring root's first head.
    UnlinkBeforeHead,
    /// The writer's open recovers with the replaced log unlinked before its root.
    RetireEarly,
    /// The writer's open certifies a root that names its frozen log to the newest head's
    /// end, not its chain's.
    FrozenAtHeadEnd,
    /// A second cut's first job after a restart syncs its run files after its root.
    RootBeforeSync,
    /// The writer's first slice sweeps logs and spares and leaves written run files no root
    /// names.
    SweepKeepsRuns,
    /// The reader in another process reads under the newest valid root with the newer
    /// valid head, whatever root that head was written under.
    NewestRoot,
    /// The writer reports only the commit in its layout and omits accepted replay.
    SlotCommitOnly,
}

fn store_of(o: Outcome) -> Read {
    match o {
        Outcome::Store(s) => Ok((s.rows, s.last_commit)),
        other => Err(format!("{other:?}")),
    }
}

/// The reader in another process, by LLP 1172.026.004.002 §4: it reads the newest head,
/// opens every file, and reads the head again, retrying while the head moves. An image
/// is still: a file missing under an unchanged head is a refusal.
pub fn synced(image: &Image, seed: Seed) -> Read {
    let (selector, files) =
        super::super::super::cuts_tests::selected(image).ok_or("no selector")?;
    match seed {
        Seed::ReaderPastHead => store_of(read_native(PARTITION, &selector, &files)),
        Seed::NewestRoot => newest_root(&selector, &files),
        _ => store_of(read_native_synced(PARTITION, &selector, &files)),
    }
}

/// The seeded pairing: each log the newest valid root names, read to the end the newer
/// valid head gives it when that head names it, and to its header otherwise.
fn newest_root(selector: &[u8], files: &Image) -> Read {
    let store = read_selector(selector).map_err(|e| format!("{e:?}"))?.store;
    let Some(Ok(slots)) = files.get("0").map(|b| read_slots(b, store)) else {
        return store_of(read_native(PARTITION, selector, files));
    };
    let head = slots.heads.iter().flatten().max_by_key(|h| h.generation);
    let mut view = files.clone();
    let root = slots.root;
    for i in (0..2).filter(|&i| root.logs[i] != 0) {
        let named = head.and_then(|h| {
            (0..2)
                .find(|&j| (h.logs[j], h.ids[j]) == (root.logs[i], root.ids[i]))
                .map(|j| h.ends[j] as usize)
        });
        if let Some(log) = view.get_mut(&root.log_name(i)) {
            log.truncate(named.unwrap_or(UNIT));
        }
    }
    store_of(read_native(PARTITION, selector, &view))
}

/// The independent reader, offline.
pub fn independent(image: &Image) -> Read {
    let (selector, files) =
        super::super::super::cuts_tests::selected(image).ok_or("no selector")?;
    store_of(read_native(PARTITION, &selector, &files))
}

/// The one directory a run's writer legs share. Each image is placed over what the last leg
/// left there: a name the image lacks is removed, a file whose bytes differ is written again
/// with its zero tail given as length rather than written, and a file the image holds alike
/// is left as it is. The writer finds the same names and bytes a fresh copy would hold.
pub struct Scratch {
    dir: tempfile::TempDir,
    /// What the directory holds, as the last leg left it.
    left: Image,
    /// Files written, and the bytes written to them before each zero tail.
    pub files: usize,
    pub bytes: u64,
    /// The seed: a name the image lacks is left in place.
    stale: bool,
}

impl Scratch {
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            left: Image::new(),
            files: 0,
            bytes: 0,
            stale: false,
        }
    }

    /// Places `image` and answers the tree the writer finds, with each file's inode.
    fn place(&mut self, image: &Image) -> Tree {
        let root = self.dir.path().to_owned();
        // In reverse order a directory's entries come before the directory itself.
        let gone = self.left.keys().rev().filter(|n| !image.contains_key(*n));
        for name in gone.filter(|_| !self.stale) {
            match name.ends_with('/') {
                true => fs::remove_dir(root.join(name)).unwrap(),
                false => fs::remove_file(root.join(name)).unwrap(),
            }
        }
        let mut tree = Tree {
            root: root.clone(),
            files: Vec::new(),
            folders: Vec::new(),
        };
        for (name, b) in image {
            let path = root.join(name);
            if name.ends_with('/') {
                fs::create_dir_all(&path).unwrap();
                tree.folders.push(path);
                continue;
            }
            if self.left.get(name) != Some(b) {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                let file = fs::File::create(&path).unwrap();
                let end = written_end(b);
                file.write_all_at(&b[..end], 0).unwrap();
                file.set_len(b.len() as u64).unwrap();
                self.files += 1;
                self.bytes += end as u64;
            }
            let ino = fs::metadata(&path).unwrap().ino();
            tree.files.push((path, ino, b.clone()));
        }
        tree
    }
}

/// The end of `b` past which every byte is zero, in whole pages but for the last.
fn written_end(b: &[u8]) -> usize {
    const ZERO: [u8; 4096] = [0; 4096];
    let mut end = b.len();
    while end > 0 {
        let page = (end - 1) / ZERO.len() * ZERO.len();
        if b[page..end] != ZERO[..end - page] {
            break;
        }
        end = page;
    }
    end
}

/// The writer opens `image` placed in `scratch`, scans, runs its first maintenance slice
/// (the sweep among it), and where `through`, further slices until its first job has
/// published or ended; it scans again and is killed. The independent reader then reads what
/// the slices left, and a second open must return every row the first returned.
pub fn writer_leg(
    image: &Image,
    host: &NativeDirectory,
    seed: Seed,
    scratch: &mut Scratch,
    through: bool,
) -> Leg {
    let before = scratch.place(image);
    let (leg, after) = leg(before, host, seed, through);
    scratch.left = after.unwrap_or_else(|| Tree::take(scratch.dir.path()).image());
    leg
}

/// The leg, and the directory it leaves when nothing after the slice's reading changed it.
fn leg(before: Tree, host: &NativeDirectory, seed: Seed, through: bool) -> (Leg, Option<Image>) {
    let root = before.root.clone();
    host.events.take();
    match seed {
        Seed::RetireEarly => host.medium.borrow_mut().defect = Defect::RetireEarly,
        Seed::FrozenAtHeadEnd => host.medium.borrow_mut().defect = Defect::FrozenAtHeadEnd,
        _ => {}
    }
    let open = || match host.open(&root, 1) {
        Err(Refusal::Superseded { recorded, .. }) => host.open(&root, recorded),
        other => other,
    };
    let opened = std::panic::catch_unwind(std::panic::AssertUnwindSafe(open));
    host.medium.borrow_mut().defect = Defect::None;
    let mut leg = Leg {
        reading: Err(String::new()),
        commit: None,
        before: Some(before),
        ops: Vec::new(),
        opened: 0,
        slices: Vec::new(),
        broken: Vec::new(),
        swept: Vec::new(),
    };
    let mut h = match opened {
        Ok(Ok(h)) => h,
        Ok(Err(e)) => {
            leg.reading = Err(format!("open refused: {e:?}"));
            leg.ops = host.events.take();
            leg.opened = leg.ops.len();
            return (leg, None);
        }
        Err(_) => {
            leg.reading = Err("open panicked".into());
            return (leg, None);
        }
    };
    let rows = match all_rows(&h) {
        Ok(rows) => rows,
        Err(e) => {
            leg.reading = Err(format!("scan refused: {e:?}"));
            return (leg, None);
        }
    };
    leg.ops = host.events.take();
    leg.opened = leg.ops.len();
    leg.reading = Ok(rows.clone());
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    leg.commit = Some(match seed {
        Seed::SlotCommitOnly => v.borrow().root.commit,
        _ => v.borrow().opened_commit,
    });
    // The first slice; where `through`, more until a job has published or ended.
    loop {
        let was = cells_tests::service(&h);
        if seed == Seed::SweepKeepsRuns && leg.slices.is_empty() {
            host.medium.borrow_mut().defect = Defect::SweepKeepsRuns;
        }
        let answer = h.maintain();
        host.medium.borrow_mut().defect = Defect::None;
        leg.ops.extend(host.events.take());
        let kind = cells_tests::kind(&was, &cells_tests::service(&h));
        let ended = cells_tests::ends_job(&kind);
        leg.slices.push((leg.ops.len(), kind));
        if leg.slices.len() == 1 {
            swept(&mut leg, &Tree::take(&root).image());
        }
        let more = match answer {
            Err(e) => {
                leg.broken.push(("slice-refused", format!("{e:?}")));
                break;
            }
            Ok(more) => more,
        };
        match all_rows(&h) {
            Ok(after) if after == rows => {}
            other => leg.broken.push((
                "slice-changed-rows",
                format!(
                    "the scan after slice {} found {:?}",
                    leg.slices.len(),
                    other.map(|r| r.len())
                ),
            )),
        }
        leg.ops.extend(host.events.take());
        if !through || ended || !more || leg.slices.len() == THROUGH_SLICES {
            break;
        }
    }
    drop(h);
    if seed == Seed::SweepNamed {
        remove_named(&root);
    }
    // Every file the selected root names still exists: the independent reader reads it.
    let after = Tree::take(&root).image();
    match independent(&after) {
        Ok((r, _)) if r == rows => {}
        other => leg.broken.push((
            "named-file-missing",
            format!(
                "after the slice the reader found {:?}",
                other.map(|r| r.0.len())
            ),
        )),
    }
    match host.open(&root, 1).map(|h| all_rows(&h)) {
        Ok(Ok(again)) if rows.iter().all(|r| again.contains(r)) => {}
        other => leg.broken.push((
            "second-open-lost",
            format!(
                "a second open answered {:?}",
                other.map(|r| r.map(|r| r.len()))
            ),
        )),
    }
    let quiet = !host.events.take().iter().any(NativeOp::changes);
    (leg, quiet.then_some(after))
}

/// The most slices a leg run through its first job takes.
const THROUGH_SLICES: usize = 16;

/// Once the sweep, in the first slice, has run, every file of the store is one its root
/// names or one the leg made: a name a cut returned, of a retired log or run file, a staged
/// or handed-back spare, is gone (LLP 1172.026.004.002.003 §10). Judged on `after`, the
/// directory the first slice left, before a leg run through its first job writes more.
fn swept(leg: &mut Leg, after: &Image) {
    let made: Vec<String> = (leg.ops.iter())
        .filter_map(|op| match op {
            NativeOp::Create(_, p) => Some(p.file_name()?.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    for (name, _) in unnamed(after).iter().filter(|(n, _)| !made.contains(n)) {
        let detail = format!("after the sweep the directory holds {name}, which no root names");
        leg.broken.push(("unnamed-file-swept", detail));
    }
    if let Some(before) = &leg.before {
        let gone = unnamed(&before.image());
        let left = unnamed(after);
        let removed = gone.iter().filter(|(n, _)| !left.iter().any(|l| &l.0 == n));
        leg.swept = removed.map(|(n, b)| kind(n, b)).collect();
    }
}

/// The files of the selected incarnation its selected root does not name, by leaf name.
fn unnamed(image: &Image) -> Vec<(String, Vec<u8>)> {
    let Some((selector, files)) = super::super::super::cuts_tests::selected(image) else {
        return Vec::new();
    };
    let Ok(s) = read_selector(&selector) else {
        return Vec::new();
    };
    let Some(Ok(slots)) = files.get("0").map(|b| read_slots(b, s.store)) else {
        return Vec::new();
    };
    let root = slots.root;
    let mut named: Vec<String> = (0..2)
        .filter(|&i| root.logs[i] != 0)
        .map(|i| root.log_name(i))
        .collect();
    named.extend(slots.layout.files.iter().map(|f| format!("r{}", f.number)));
    (files.into_iter())
        .filter(|(n, _)| super::super::super::volume::own_name(n) && !named.contains(n))
        .collect()
}

/// The kind of a file no root names: a log, a staged spare (empty), a value file or a
/// part file, by its header.
fn kind(name: &str, b: &[u8]) -> &'static str {
    match (name.starts_with('l'), b.len(), b.get(16)) {
        (true, ..) => "log",
        (false, 0, _) => "spare",
        (false, _, Some(1)) => "value file",
        _ => "part file",
    }
}

/// The live log the selected root names, removed from a partition directory.
fn remove_named(root: &Path) {
    let image = Tree::take(root).image();
    let (selector, files) = super::super::super::cuts_tests::selected(&image).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let slots = read_slots(&files["0"], store).unwrap();
    let dir = exact_store_reader::native_directory(PARTITION, &selector).unwrap();
    fs::remove_file(root.join(dir).join(slots.root.log_name(1))).unwrap();
}

/// Laws the three readings break under `p`; `prefix` holds each commit count's rows.
pub fn laws(r: &Reading, p: &Promise, prefix: &Prefixes) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    // The commit count whose rows these are, at or below `offered`.
    let count = |rows: &Rows| (0..=p.offered).rev().find(|&c| prefix[c] == *rows);
    let returned = |rows: &Rows| {
        let lost = p.returned.iter().flatten().filter(|r| !rows.contains(r));
        lost.count()
    };
    match &r.synced {
        Err(e) => out.push(("synced-refused", e.clone())),
        Ok((rows, c)) => {
            let c = *c as usize;
            if count(rows) != Some(c) {
                out.push((
                    "synced-not-prefix",
                    format!("{} rows at commit {c}", rows.len()),
                ));
            } else if c > p.barriered {
                out.push((
                    "synced-past-barrier",
                    format!("commit {c} > {}", p.barriered),
                ));
            } else if c < p.head {
                out.push(("synced-below-head", format!("commit {c} < {}", p.head)));
            }
        }
    }
    match &r.independent {
        Err(e) => out.push(("reader-refused", e.clone())),
        Ok((rows, c)) => {
            let c = *c as usize;
            if count(rows) != Some(c) {
                out.push((
                    "reader-not-prefix",
                    format!("{} rows at commit {c}", rows.len()),
                ));
            } else if c < p.promised {
                out.push((
                    "reader-lost-acknowledged",
                    format!("commit {c} < {}", p.promised),
                ));
            } else if returned(rows) > 0 {
                out.push(("reader-lost-returned", format!("{} rows", returned(rows))));
            }
            if r.written.is_ok() && r.written_commit != Some(c as u64) {
                out.push((
                    "writer-commit-disagrees",
                    format!("writer {:?}, reader {c}", r.written_commit),
                ));
            }
        }
    }
    match &r.written {
        Err(e) => out.push(("writer-refused", e.clone())),
        Ok(rows) => match count(rows) {
            None => out.push(("writer-not-prefix", format!("{} rows", rows.len()))),
            Some(c) if c < p.promised => out.push((
                "writer-lost-acknowledged",
                format!("commit {c} < {}", p.promised),
            )),
            Some(_) if returned(rows) > 0 => {
                out.push(("writer-lost-returned", format!("{} rows", returned(rows))))
            }
            Some(_) => {}
        },
    }
    out
}

/// A unit of an image no live record, live root or owed replay needs, by class: bytes past
/// a run file's published end, a file neither the selected root nor the newest valid
/// head's root names, a zero unit past the last written unit of a log the root names, and
/// a root slot older than the selected root that no valid head is under. Answers (class,
/// file, offset) for each.
pub fn dead_units(image: &Image) -> Vec<(&'static str, String, usize)> {
    let mut out = Vec::new();
    let Some((selector, files)) = super::super::super::cuts_tests::selected(image) else {
        return out;
    };
    let Ok(s) = read_selector(&selector) else {
        return out;
    };
    let Some(slots) = files.get("0").and_then(|b| read_slots(b, s.store).ok()) else {
        return out;
    };
    let dir = format!("{:032x}/", s.store);
    let root = slots.root;
    let mut named = vec!["0".to_string()];
    for f in &slots.layout.files {
        let name = format!("r{}", f.number);
        let end = (f.end as usize).next_multiple_of(UNIT);
        if files.get(&name).is_some_and(|b| b.len() > end) {
            out.push(("past a run file's published end", dir.clone() + &name, end));
        }
    }
    let mut listed = true;
    for under in [Some(&slots), headed(&files["0"], &slots, s.store).as_ref()]
        .into_iter()
        .flatten()
    {
        named.extend(
            (0..2)
                .filter(|&i| under.root.logs[i] != 0)
                .map(|i| under.root.log_name(i)),
        );
        named.extend(under.layout.files.iter().map(|f| format!("r{}", f.number)));
        listed &= under.layout.list.root.is_none();
    }
    for (name, b) in &files {
        if !name.contains('/') && !named.contains(name) && !b.is_empty() && listed {
            out.push(("a file the root does not name", dir.clone() + name, 0));
        }
    }
    for i in (0..2).filter(|&i| root.logs[i] != 0) {
        let name = root.log_name(i);
        let Some(b) = files.get(&name) else { continue };
        let units = b.len() / UNIT;
        let last = (0..units)
            .rev()
            .find(|&u| b[u * UNIT..(u + 1) * UNIT].iter().any(|&x| x != 0));
        if let Some(u) = last.map(|u| u + 1).filter(|&u| u < units) {
            out.push((
                "a zero unit past a log's last written unit",
                dir.clone() + &name,
                u * UNIT,
            ));
        }
    }
    // In a continuous file, both roots can start after the segment the flush retired.
    // The header remains live, and the earliest named segment bounds the dead prefix.
    let advertised = headed(&files["0"], &slots, s.store);
    let roots = [Some(&slots), advertised.as_ref()];
    for i in (0..2).filter(|&i| root.files[i] != 0) {
        let file = root.files[i];
        let name = root.log_name(i);
        let Some(bytes) = files.get(&name) else {
            continue;
        };
        let start = roots
            .iter()
            .flatten()
            .flat_map(|slots| {
                (0..2)
                    .filter(|&j| slots.root.files[j] == file)
                    .map(|j| slots.root.frames[j])
            })
            .min()
            .unwrap_or(UNIT as u64) as usize;
        for at in (UNIT..start.min(bytes.len())).step_by(UNIT) {
            let class = match bytes.get(at + 48..at + 56) {
                Some(raw) if raw == u64::MAX.to_le_bytes() => "a dropped segment frame",
                _ => "a flushed record unit",
            };
            if !bytes[at..(at + UNIT).min(bytes.len())]
                .iter()
                .all(|&b| b == 0)
                && !out
                    .iter()
                    .any(|(_, file, offset)| *offset == at && *file == dir.clone() + &name)
            {
                out.push((class, dir.clone() + &name, at));
                if out.iter().any(|(c, _, _)| *c == "a dropped segment frame")
                    && out.iter().any(|(c, _, _)| *c == "a flushed record unit")
                {
                    break;
                }
            }
        }
    }
    let heads: Vec<u64> = slots.heads.iter().flatten().map(|h| h.root).collect();
    for (i, r) in slots.roots.iter().enumerate() {
        let Some(r) = r else { continue };
        let older = r.generation < root.generation && i != slots.anchor;
        if older && heads.iter().all(|&h| r.generation < h) {
            out.push((
                "a root slot older than the selected and every head's",
                dir.clone() + "0",
                i * UNIT,
            ));
        }
    }
    out
}

/// The slots as the newest valid head's root reads them, when that root is not the
/// selected one: the reader in another process reads under it.
fn headed(file: &[u8], slots: &Slots, store: u128) -> Option<Slots> {
    let head = slots.heads.iter().flatten().max_by_key(|h| h.generation)?;
    if head.root == slots.root.generation {
        return None;
    }
    let mut only = file.to_vec();
    for (i, r) in slots.roots.iter().enumerate() {
        if r.as_ref().is_some_and(|r| r.generation != head.root) {
            only[i * UNIT..(i + 1) * UNIT].fill(0);
        }
    }
    read_slots(&only, store).ok()
}

/// `image` with 64 bytes at `at` of `file` changed.
pub fn damaged(image: &Image, file: &str, at: usize) -> Image {
    let mut m = image.clone();
    let b = m.get_mut(file).unwrap();
    let end = (at + 64).min(b.len());
    b[at..end].iter_mut().for_each(|x| *x ^= 0x5a);
    m
}

/// The unit a seeded mutation aims at instead: the selected root's live log's first unit,
/// which is live.
pub fn live_unit(image: &Image) -> Option<(&'static str, String, usize)> {
    let (selector, files) = super::super::super::cuts_tests::selected(image)?;
    let s = read_selector(&selector).ok()?;
    let slots = read_slots(files.get("0")?, s.store).ok()?;
    let name = format!("{:032x}/{}", s.store, slots.root.log_name(1));
    Some(("a live log's first unit (seeded)", name, 0))
}

/// Where placing `images` in turn in one scratch directory, then a writer's leg on a store's
/// image, leaves the directory otherwise than a fresh copy would hold it: names, bytes,
/// zero tails and inodes. The seed `stale` leaves a name an image lacks.
fn placement_differs(stale: bool) -> Vec<String> {
    let tail = |head: &[u8], len: usize| {
        let mut b = head.to_vec();
        b.resize(len, 0);
        b
    };
    let image = |files: &[(&str, Vec<u8>)]| -> Image {
        files
            .iter()
            .map(|(n, b)| (n.to_string(), b.clone()))
            .collect()
    };
    let images = [
        image(&[
            ("d/", vec![]),
            ("d/x", tail(&[1, 2], 9000)),
            ("d/y", vec![5; 10]),
            ("z", vec![7]),
        ]),
        image(&[
            ("d/", vec![]),
            ("d/x", tail(&[1, 2, 3], 5000)),
            ("z", vec![7]),
        ]),
        image(&[("e/", vec![]), ("e/w", tail(&[], 4096)), ("z", vec![0, 7])]),
    ];
    let mut scratch = Scratch::new();
    scratch.stale = stale;
    let mut out = Vec::new();
    for (i, image) in images.iter().enumerate() {
        let tree = scratch.place(image);
        scratch.left = image.clone();
        let found = Tree::take(scratch.dir.path());
        if found.image() != *image {
            out.push(format!(
                "image {i}: the directory holds {:?}",
                found.image().keys()
            ));
        }
        let inodes = |t: &Tree| -> BTreeMap<PathBuf, u64> {
            t.files
                .iter()
                .map(|(p, ino, _)| (p.clone(), *ino))
                .collect()
        };
        if inodes(&tree) != inodes(&found) {
            out.push(format!("image {i}: the placed tree's inodes differ"));
        }
    }
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(PARTITION, Default::default());
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&put(&[1], 50), Durability::Strict).unwrap();
    drop(h);
    let store = Tree::take(root.path()).image();
    let leg = writer_leg(&store, &host, Seed::None, &mut scratch, true);
    if leg.reading.as_ref().map(Vec::len) != Ok(1) || !leg.broken.is_empty() {
        out.push(format!(
            "the leg read {:?}, broke {:?}",
            leg.reading, leg.broken
        ));
    }
    if scratch.left != Tree::take(scratch.dir.path()).image() {
        out.push("after the leg the directory is not what the scratch recorded".into());
    }
    out
}

#[test]
fn a_placed_image_is_what_a_fresh_copy_holds() {
    let differs = placement_differs(false);
    assert!(differs.is_empty(), "{differs:#?}");
}

#[test]
fn seeded_placement_that_leaves_a_stale_name_is_refused() {
    let differs = placement_differs(true);
    assert!(!differs.is_empty(), "the stale placement is not refused");
    println!("stale placement refused: {differs:?}");
}
