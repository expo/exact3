//! The run-file descriptors a handle holds (LLP 1172.026.004.002.001 §1, item 5, and §5):
//! never past the ceiling at 6, 19, 150 and 500 run files and through a relocation; a
//! reopen that finds the same file, and one refused where the name holds another; and the
//! opens the warm and cold paths of a read add. Each with the seed it refuses. The store
//! under a soft limit of 64, counted also by the kernel, is `tests/descriptors.rs`, in a
//! process of its own.
use super::handles::{Seed, CAP};
use super::list_tests::host_with;
use super::*;
use exact_store_api::{Bound, Operation, Range};

/// The descriptors a handle holds between calls: the run files' cap, the live and frozen
/// logs, the slots and the lease. A call adds at most one more for as long as it writes a
/// manifest, syncs a directory or reads a list page, so the handle's whole ceiling is one
/// above this.
const BETWEEN_CALLS: u64 = CAP as u64 + 4;

fn volume(h: &Handle) -> &Rc<RefCell<Volume>> {
    let Disk::Two(v) = &h.disk else {
        unreachable!("a native handle")
    };
    v
}

fn all() -> Range<'static> {
    Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    }
}

/// Opens of run files and their reopens, as one reading.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Opens {
    opens: u64,
    reopens: u64,
}

/// A store grown on the scaled host, where each flush's part opens a file of its own; its
/// rows, and the most descriptors seen.
struct Grown {
    root: tempfile::TempDir,
    host: NativeDirectory,
    h: Option<Handle>,
    map: BTreeMap<Vec<u8>, Vec<u8>>,
    next: u64,
    seed: Seed,
    cap: usize,
    /// Whether a count over the ceiling fails the history.
    bounded: bool,
    /// The most descriptors seen so far.
    most: u64,
    ceiling: u64,
    barriers: u64,
    /// Jobs, cleaning publications and value files relocation retired, in earlier sessions.
    work: [u64; 3],
    /// Whether each batch is one row over five keys whose values a relocation moves.
    relocating: bool,
}

impl Grown {
    fn new(cap: usize, seed: Seed) -> Self {
        let host = host_with(exact_store_web::native::runs::Seed::None, 8);
        Self::on(host, cap, seed)
    }
    /// The cut explorer's relocating store: small levels and a 32 KiB seal, so value files
    /// die in part and cleaning relocates them (LLP 1172.026.004.002.002 §2.6).
    fn relocating(cap: usize) -> Self {
        let options = Options {
            freeze_bytes: 1,
            level_bytes: 200,
            level_ratio: std::num::NonZeroU64::new(2).unwrap(),
            ..Default::default()
        };
        let host = NativeDirectory::new(7, options).with_seal(32 << 10);
        let mut g = Self::on(host, cap, Seed::None);
        g.relocating = true;
        g
    }
    fn on(host: NativeDirectory, cap: usize, seed: Seed) -> Self {
        let root = tempfile::tempdir().unwrap();
        let host = host.with_descriptors(cap);
        let h = host.create(root.path(), 11, 1).unwrap();
        volume(&h).borrow_mut().handles.seed = seed;
        let barriers = h.take_io().sync_calls;
        Self {
            root,
            host,
            h: Some(h),
            map: BTreeMap::new(),
            next: 0,
            seed,
            cap,
            bounded: true,
            most: 0,
            ceiling: BETWEEN_CALLS,
            barriers,
            work: [0; 3],
            relocating: false,
        }
    }
    fn h(&self) -> &Handle {
        self.h.as_ref().expect("an open store")
    }
    fn files(&self) -> u64 {
        self.h().layout_counts().run_files[0]
    }
    /// Jobs, cleaning publications and value files relocation retired, every session's.
    fn work(&self) -> [u64; 3] {
        let c = self.h().layout_counts();
        let now = [c.jobs.iter().sum(), c.cleanings, c.values[2]];
        [0, 1, 2].map(|i| self.work[i] + now[i])
    }
    /// After a call: the descriptors held never passed the ceiling. Answers the call's
    /// counts.
    fn check(&mut self, what: &str) -> Result<Io, String> {
        let io = self.h().take_io();
        self.barriers += io.sync_calls;
        let now = volume(self.h()).borrow().descriptors();
        let most = io.most_descriptors.max(now);
        self.most = self.most.max(most);
        // The cost of the cap (LLP 1177.010 W10): a call that uses at most the cap's run
        // files opens each at most once and closes none of them.
        let within = self.bounded && io.most_call_files <= self.cap as u64;
        if within && (io.call_closes > 0 || io.run_opens > io.most_call_files) {
            return Err(format!("{what} reopened inside the call: {io:?}"));
        }
        if most > self.ceiling && self.bounded {
            let v = volume(self.h()).borrow();
            let open: Vec<String> = (v.files.iter())
                .filter(|(_, e)| e.file.is_open())
                .map(|(n, e)| {
                    let kind = match e.contents {
                        super::volume::Contents::Log(_) => "log",
                        super::volume::Contents::Run(_) => "run",
                        super::volume::Contents::Empty => "empty",
                    };
                    format!("{n} {kind} synced {}", e.synced)
                })
                .collect();
            eprintln!("open: {open:?}");
            drop(v);
            return Err(format!(
                "{what} at {} run files held {most} descriptors, over {}",
                self.files(),
                self.ceiling
            ));
        }
        Ok(io)
    }
    /// One batch of ten rows: new sequential keys, each tenth a rewrite of an older key
    /// spread over the history so merges rewrite parts, and each fifth a 6,000-byte value
    /// over one of five keys, kept apart in a value file that a later batch kills; every
    /// fifth batch also deletes four older rows. Then maintenance to rest, each slice
    /// checked.
    fn batch(&mut self) -> Result<(), String> {
        let mut ops = Vec::new();
        if self.relocating {
            // Every odd commit's 6,000 bytes over one of five keys.
            let n = self.next;
            self.next += 1;
            let value = vec![n as u8; if n % 2 == 1 { 6_000 } else { 50 }];
            self.map.insert(vec![(n % 5) as u8 + 1], value.clone());
            ops.push(Operation::Put(vec![(n % 5) as u8 + 1], value));
        }
        for _ in 0..if self.relocating { 0 } else { 10 } {
            let n = self.next;
            self.next += 1;
            let older = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) % n.max(1);
            let (key, value) = match n % 10 {
                3 | 8 => (format!("v{}", n % 5), vec![(n % 251) as u8; 6_000]),
                5 => (format!("k{older:08}"), vec![(n % 251) as u8; 120]),
                _ => (format!("k{n:08}"), vec![(n % 251) as u8; 120]),
            };
            self.map.insert(key.clone().into_bytes(), value.clone());
            ops.push(Operation::Put(key.into_bytes(), value));
        }
        if self.next % 50 == 0 && !self.relocating {
            let old: Vec<Vec<u8>> = (self.map.keys())
                .filter(|k| k.starts_with(b"k"))
                .step_by(7)
                .take(4)
                .cloned()
                .collect();
            for key in old {
                self.map.remove(&key);
                ops.push(Operation::Delete(key));
            }
        }
        let batch = Batch::new(ops).unwrap();
        let h = self.h.as_mut().expect("an open store");
        h.commit(&batch, Durability::Strict)
            .map_err(|e| format!("commit: {e:?}"))?;
        self.check("a commit")?;
        loop {
            let more = (self.h.as_mut().expect("an open store").maintain())
                .map_err(|e| format!("a slice at {} run files: {e:?}", self.files()))?;
            self.check("a slice")?;
            if !more {
                return Ok(());
            }
        }
    }
    fn grow(&mut self, target: u64) -> Result<(), String> {
        while self.files() < target {
            self.batch()?;
        }
        Ok(())
    }
    /// Every row by a get, by gathers of 64 and by one range, and the space call, each
    /// checked and agreeing with the map. Answers the opens of the range.
    fn read_all(&mut self) -> Result<Opens, String> {
        let keys: Vec<Vec<u8>> = self.map.keys().cloned().collect();
        for key in &keys {
            let got = self.h().get(key).map_err(|e| format!("get: {e:?}"))?;
            if got.as_ref() != self.map.get(key) {
                return Err(format!("a get of {key:?} disagrees"));
            }
            self.check("a get")?;
        }
        for chunk in keys.chunks(64) {
            let asked: Vec<&[u8]> = chunk.iter().map(Vec::as_slice).collect();
            let got = self.h().get_many(&asked).map_err(|e| format!("{e:?}"))?;
            let want: Vec<Option<Vec<u8>>> =
                chunk.iter().map(|k| self.map.get(k).cloned()).collect();
            if got != want {
                return Err("a gather disagrees".into());
            }
            self.check("a gather")?;
        }
        let opens = self.scan()?;
        self.h().space().map_err(|e| format!("space: {e:?}"))?;
        self.check("a space call")?;
        Ok(opens)
    }
    /// One range over every row, agreeing with the map: answers its opens.
    fn scan(&mut self) -> Result<Opens, String> {
        let mut rows = Vec::new();
        (self.h().range(all(), &mut |k, v| {
            rows.push((k.to_vec(), v.to_vec()));
            true
        }))
        .map_err(|e| format!("range: {e:?}"))?;
        let want: Vec<_> = self
            .map
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if rows != want {
            return Err(format!(
                "a range of {} rows read {}",
                want.len(),
                rows.len()
            ));
        }
        let io = self.check("a range")?;
        Ok(Opens {
            opens: io.run_opens,
            reopens: io.reopens,
        })
    }
    /// Closes and opens the store again, its seed set again.
    fn reopen(&mut self) -> Result<(), String> {
        self.work = self.work();
        let h = self.h.take().expect("an open store");
        let disk = h.disk.clone();
        self.host.close(h).map_err(|e| format!("close: {e:?}"))?;
        self.barriers += disk.take_io().sync_calls;
        drop(disk);
        let h = (self.host.open(self.root.path(), 1)).map_err(|e| format!("open: {e:?}"))?;
        volume(&h).borrow_mut().handles.seed = self.seed;
        volume(&h).borrow_mut().handles.cap = self.cap;
        self.h = Some(h);
        self.check("an open")?;
        Ok(())
    }
    /// The warm path: a get, a gather and a range over the first 24 rows, each read twice;
    /// the second adds no open. Answers the opens of the second reads.
    fn warm(&mut self) -> Result<u64, String> {
        let keys: Vec<Vec<u8>> = self.map.keys().take(24).cloned().collect();
        let asked: Vec<&[u8]> = keys.iter().map(Vec::as_slice).collect();
        let first = Range { limit: 24, ..all() };
        let mut second = 0;
        for pass in 0..2 {
            self.h().get(&keys[0]).map_err(|e| format!("{e:?}"))?;
            self.h().get_many(&asked).map_err(|e| format!("{e:?}"))?;
            self.h()
                .range(first, &mut |_, _| true)
                .map_err(|e| format!("{e:?}"))?;
            let io = self.check("the warm reads")?;
            if pass == 1 {
                second = io.run_opens;
            }
        }
        Ok(second)
    }
}

/// The ceiling is the cap, the logs, the slots and the lease, and one more: this history's
/// first flush leaves three run files unsynced (its stream's two staged spares and a value
/// file), and no file with unsynced writes is closed.
fn small_descriptor_law(g: &mut Grown) -> Result<(), String> {
    g.ceiling = g.cap as u64 + 5;
    let initial_root = volume(g.h()).borrow().root.generation;
    g.grow(4)?;
    let publications = volume(g.h()).borrow().root.generation - initial_root;
    assert!(g.scan()?.reopens > 0, "no evicted file was reopened");
    g.reopen()?;
    g.scan()?;
    println!(
        "{} run files, {} rows, {} strict commits, {publications} root publications, {} file barriers",
        g.files(),
        g.map.len(),
        g.next / 10,
        g.barriers,
    );
    Ok(())
}

#[test]
fn a_small_store_reopens_after_descriptor_eviction() {
    let mut live = Grown::new(2, Seed::None);
    small_descriptor_law(&mut live).unwrap();
    assert!(live.barriers < 50, "{} file barriers", live.barriers);
    let mut seeded = Grown::new(2, Seed::NoEviction);
    let refusal = small_descriptor_law(&mut seeded).unwrap_err();
    assert!(refusal.ends_with("descriptors, over 7"), "{refusal}");
    println!(
        "seeded no eviction: {refusal} after {} file barriers",
        seeded.barriers
    );
}

/// One reading of a size: the cold scan's opens with the cap and without, the warm
/// reads' opens, and the most descriptors held.
fn law(cap: usize, seed: Seed) -> Result<Vec<String>, String> {
    let mut g = Grown::new(cap, seed);
    let mut out = Vec::new();
    for size in [6, 19, 150, 500] {
        g.grow(size)?;
        g.read_all()?;
        g.reopen()?;
        let cold = g.scan()?;
        let again = g.scan()?;
        let warm = g.warm()?;
        if warm != 0 {
            return Err(format!(
                "at {size} run files the warm reads opened {warm} run files"
            ));
        }
        let [jobs, cleanings, relocated] = g.work();
        out.push(format!(
            "{} run files, {} rows: cold scan {cold:?}, {} files it touches (its opens with no \
             cap), a second scan {again:?}, warm 0; most \
             descriptors {}; {jobs} jobs, {cleanings} cleanings, {relocated} value files \
             relocated",
            g.files(),
            g.map.len(),
            cold.opens - cold.reopens,
            g.most,
        ));
        if size == 500 && (jobs == 0 || cleanings == 0) {
            return Err(format!("too few jobs or cleanings: {}", out.join("; ")));
        }
    }
    Ok(out)
}

/// Twenty commits that relocate value files, under a cap of two: every call holds at most
/// the cap and the four descriptors besides it, and every row reads back.
fn relocation(cap: usize) -> Result<String, String> {
    let mut g = Grown::relocating(cap);
    while g.next < 20 {
        g.batch()?;
    }
    g.read_all()?;
    let ceiling = cap as u64 + 4;
    let [jobs, cleanings, relocated] = g.work();
    if relocated == 0 || g.most > ceiling {
        let most = g.most;
        return Err(format!(
            "{relocated} relocated, most descriptors {most} over {ceiling}"
        ));
    }
    Ok(format!(
        "relocation: {} run files, {jobs} jobs, {cleanings} cleanings, {relocated} value files \
         retired, most descriptors {} under a cap of {cap}",
        g.files(),
        g.most
    ))
}

#[test]
fn descriptors_stay_under_the_ceiling_at_6_19_150_and_500_run_files() {
    println!("{}", relocation(2).unwrap());
    let readings = law(CAP, Seed::None).unwrap();
    println!("{}", readings.join("\n"));
    let refused = law(CAP, Seed::NoEviction).unwrap_err();
    assert!(
        refused.contains("at 15") || refused.contains("over"),
        "{refused}"
    );
    println!("seeded no eviction: {refused}");
}

/// The cost of the cap (LLP 1177.010 W10): a use opens at most one descriptor and closes
/// at most one, and a warm read adds none, at every size; a cap of one, which closes the
/// file a read used before its next use, is refused.
#[test]
fn seeded_cap_of_one_adds_opens_to_the_warm_path() {
    let refused = law(1, Seed::None).unwrap_err();
    assert!(refused.contains("the warm reads opened"), "{refused}");
}

/// A reopen after the cap closed a file reads the same bytes; a name replaced by a copy of
/// the same bytes, or removed, between the close and the reopen is refused.
fn replaced(seed: Seed) -> Result<String, String> {
    let mut g = Grown::new(2, seed);
    g.grow(19)?;
    g.reopen()?;
    let first = g.scan()?;
    let again = g.scan()?;
    if again.reopens == 0 {
        return Err(format!("no file was reopened: {first:?}, {again:?}"));
    }
    // A closed run file's name, now another file with the same bytes.
    let path = {
        let v = volume(g.h()).borrow();
        let closed = (v.files.values())
            .filter(|e| matches!(e.contents, super::volume::Contents::Run(_)))
            .find(|e| e.file.is_closed());
        closed.ok_or("no run file is closed")?.path.clone()
    };
    let copy = path.with_extension("copy");
    fs::copy(&path, &copy).unwrap();
    fs::rename(&copy, &path).unwrap();
    let mut rows = 0;
    let read = g.h().range(all(), &mut |_, _| {
        rows += 1;
        true
    });
    match read {
        Err(Refusal::CannotRecover(m)) => {
            fs::remove_file(&path).unwrap();
            let gone = g.h().range(all(), &mut |_, _| true);
            match gone {
                Err(Refusal::CannotRecover(_)) => Ok(format!("{first:?}, {again:?}: {m}")),
                other => Err(format!("a removed name was not refused: {other:?}")),
            }
        }
        other => Err(format!("a replaced name read {rows} rows: {other:?}")),
    }
}

#[test]
fn a_reopen_reads_the_same_file_and_refuses_another_at_its_name() {
    println!("{}", replaced(Seed::None).unwrap());
    let refused = replaced(Seed::TrustsNames).unwrap_err();
    assert!(refused.contains("a replaced name read"), "{refused}");
    println!("seeded trust of the name: {refused}");
}

/// The run files one gather or range touches at 24,000 mixed rows (half with values of
/// 104 bytes, half of 16 KiB) and at 512,000 control rows of 204 bytes, on the default
/// layout: fewer than the cap, so no such call reopens a file.
#[test]
#[ignore = "fills 24,000 mixed and 512,000 control rows, hourly"]
fn a_gather_or_range_touches_fewer_run_files_than_the_cap() {
    for (rows, mixed) in [(24_000u32, true), (512_000, false)] {
        let root = tempfile::tempdir().unwrap();
        // The shipped cap, where unit tests otherwise hold eight.
        let host = NativeDirectory::new(7, Options::default()).with_descriptors(CAP);
        let mut h = host.create(root.path(), 11, 1).unwrap();
        let value = |id: u32| match (mixed, id % 2) {
            (true, 1) => vec![id as u8; 16 * 1024 + 4],
            (true, _) => vec![id as u8; 96],
            (false, _) => vec![id as u8; 196],
        };
        let chunk = if mixed { 350 } else { 1_000 };
        for first in (0..rows).step_by(chunk) {
            let ids = first..(first + chunk as u32).min(rows);
            let ops = ids.map(|id| Operation::Put(id.to_be_bytes().to_vec(), value(id)));
            h.commit(&Batch::new(ops).unwrap(), Durability::Relaxed)
                .unwrap();
            while h.maintain().unwrap() {}
        }
        drop(h);
        let h = host.open(root.path(), 1).unwrap();
        let files = h.layout_counts().run_files[0];
        h.take_io();
        let mut most = Vec::new();
        let mut read = |what: &str, io: Io| {
            assert_eq!(io.call_closes, 0, "{what}: {io:?}");
            most.push(format!("{what} {}", io.most_call_files));
            assert!(io.most_call_files < CAP as u64, "{what}: {io:?}");
        };
        let spread: Vec<[u8; 4]> = (0..64u32)
            .map(|i| (i * (rows / 64) + 1).to_be_bytes())
            .collect();
        let asked: Vec<&[u8]> = spread.iter().map(|k| k.as_slice()).collect();
        assert!(h.get_many(&asked).unwrap().iter().all(Option::is_some));
        read("a gather of 64 spread keys", h.take_io());
        let near: Vec<[u8; 4]> = (rows / 2..rows / 2 + 64).map(u32::to_be_bytes).collect();
        let asked: Vec<&[u8]> = near.iter().map(|k| k.as_slice()).collect();
        assert!(h.get_many(&asked).unwrap().iter().all(Option::is_some));
        read("a gather of 64 adjacent keys", h.take_io());
        let mut seen = 0;
        h.range(
            Range {
                limit: 1_000,
                ..all()
            },
            &mut |_, _| {
                seen += 1;
                true
            },
        )
        .unwrap();
        read("a range of 1,000", h.take_io());
        h.range(all(), &mut |_, _| {
            seen += 1;
            true
        })
        .unwrap();
        read("a range of every row", h.take_io());
        assert_eq!(seen, 1_000 + rows as usize);
        println!(
            "{rows} rows, mixed {mixed}: {files} run files; most run files a call touched: {}",
            most.join(", ")
        );
    }
}
