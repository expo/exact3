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
/// logs, the slots and the lease. A call adds at most one more for as long as it syncs a
/// directory or reads a list page, so the handle's whole ceiling is one above this.
const BETWEEN_CALLS: u64 = CAP as u64 + 4;

pub(super) fn volume(h: &Handle) -> &Rc<RefCell<Volume>> {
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
        // The laws count the run files a read reaches, so the block cache holds nothing.
        let host = host.with_descriptors(cap).with_blocks(1);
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
    g.host = g.host.with_blocks(0);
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

#[test]
fn refused_run_read_leaves_the_handle_usable() {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(
        7,
        Options {
            freeze_bytes: 1,
            ..Options::default()
        },
    );
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let value = vec![11; 1024];
    let batch = Batch::new([Operation::Put(vec![1], value.clone())]).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    while h.maintain().unwrap() {}

    for (kind, refusal) in [
        (
            io::ErrorKind::Other,
            Refusal::HostFailure("uncertain native sync".into()),
        ),
        (
            io::ErrorKind::PermissionDenied,
            Refusal::AccessDenied("uncertain native sync".into()),
        ),
    ] {
        volume(&h).borrow().names.inject(move |op| {
            matches!(op, exact_store_faults::NativeOp::Read(p) if super::cuts_tests::run_file(p))
                .then_some(kind)
        });
        assert_eq!(h.get(&[1]), Err(refusal));
        assert_eq!(h.get(&[1]).unwrap().as_ref(), Some(&value));
    }
    host.close(h).unwrap();
}

#[test]
fn advice_failure_leaves_range_and_gather_readable() {
    for failure in [None, Some(io::ErrorKind::InvalidInput)] {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(
            7,
            Options {
                freeze_bytes: 1,
                ..Options::default()
            },
        );
        let mut h = host.create(root.path(), 11, 1).unwrap();
        let expected = [(vec![1], vec![11; 1024]), (vec![2], vec![22; 1024])];
        let batch =
            Batch::new(expected.iter().cloned().map(|(k, v)| Operation::Put(k, v))).unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
        volume(&h).borrow_mut().names.advice_failure = failure;

        let mut range = Vec::new();
        h.range(all(), &mut |k, v| {
            range.push((k.to_vec(), v.to_vec()));
            true
        })
        .expect("advice must not refuse a range");
        assert_eq!(range, expected);
        // The two values lie end to end in one value file: one extent.
        assert_eq!(h.take_io().advised, 1);

        let keys = [&[1][..], &[2][..]];
        let gathered = h.get_many(&keys).expect("advice must not refuse a gather");
        assert_eq!(gathered, expected.map(|(_, v)| Some(v)));
        assert_eq!(h.take_io().advised, 1);
    }
}

#[test]
fn a_range_refuses_a_damaged_value_only_when_the_visitor_reaches_it() {
    use std::os::unix::fs::FileExt;

    const VALUE: usize = 4096;
    for rows in [2u8, 64] {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(
            7,
            Options {
                freeze_bytes: 1,
                ..Options::default()
            },
        );
        let mut h = host.create(root.path(), 11, 1).unwrap();
        let batch =
            Batch::new((1..=rows).map(|n| Operation::Put(vec![n], vec![n; VALUE]))).unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
        let values = volume(&h)
            .borrow()
            .layout
            .files
            .iter()
            .find(|f| f.values)
            .unwrap()
            .number;
        drop(h);
        let h = host.open(root.path(), 1).unwrap();
        for _ in 0..2 {
            h.take_io();
            let before = h.layout_counts().reads[2];
            let mut visited = 0;
            h.range(all(), &mut |k, v| {
                assert_eq!(k, [1]);
                assert_eq!(v, [1; VALUE]);
                visited += 1;
                false
            })
            .unwrap();
            let reads = h.take_io().read_calls;
            let values = h.layout_counts().reads[2] - before;
            assert_eq!((visited, values), (1, 1));
            println!("{rows} intact rows: {reads} positioned reads, {values} values");
        }
        let path = volume(&h).borrow().files[&values].path.clone();
        OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .write_all_at(&[0], UNIT as u64 + VALUE as u64)
            .unwrap();

        for stop in [true, false] {
            h.record_reads();
            let mut seen = Vec::new();
            let reply = h.range(all(), &mut |k, v| {
                seen.push(k[0]);
                assert_eq!(v, [k[0]; VALUE]);
                !stop
            });
            let positioned = h
                .take_reads()
                .extents
                .iter()
                .filter(|&&(advice, n, at, _)| !advice && n == values && at >= UNIT as u64)
                .count();
            println!("{rows} rows, stop {stop}, saw {seen:?}, {positioned} value reads, {reply:?}");
            assert_eq!(seen, [1]);
            // The first window's two values lie end to end: one positioned read takes both,
            // and the second's checksum is compared only when the visitor reaches it.
            assert_eq!(positioned, 1);
            if stop {
                assert_eq!(reply, Ok(()));
            } else {
                assert!(
                    matches!(reply, Err(Refusal::CannotRecover(message)) if message.contains("pointer's checksum"))
                );
            }
        }
    }
}

#[test]
fn range_and_gather_bound_each_window_before_the_next_value() {
    let mut oversized = Vec::new();
    for (count, small) in [(1u8, 1024), (63, 16 * 1024)] {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(
            7,
            Options {
                freeze_bytes: 1,
                ..Options::default()
            },
        );
        let mut h = host.create(root.path(), 11, 1).unwrap();
        let batch = Batch::new((0..=count).map(|n| {
            let len = if n == count { 2 << 20 } else { small };
            Operation::Put(vec![n], vec![n; len])
        }))
        .unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
        for gather in [false, true] {
            h.record_reads();
            if gather {
                let keys: Vec<_> = (0..=count).map(|n| [n]).collect();
                let keys: Vec<_> = keys.iter().map(|k| k.as_slice()).collect();
                let rows = h.get_many(&keys).unwrap();
                for ((_, expected), row) in batch.entries().zip(&rows) {
                    assert_eq!(row.as_deref(), expected);
                }
            } else {
                let mut expected = batch.entries();
                h.range(all(), &mut |k, v| {
                    assert_eq!(expected.next(), Some((k, Some(v))));
                    true
                })
                .unwrap();
                assert_eq!(expected.next(), None);
            }
            let trace = h.take_reads();
            let advised: u64 = trace.advice.iter().map(|&(_, bytes)| bytes).sum();
            // A range's window that holds one value reads it without advice: the 2 MiB value
            // closes its window alone, and so does the first of 16 KiB, or the one of 1 KiB
            // before a value too long to join it.
            let alone = (2 << 20) + u64::from(count == 1 || small >= 16 << 10) * small as u64;
            assert_eq!(
                advised,
                u64::from(count) * small as u64 + (2 << 20) - u64::from(!gather) * alone,
                "gather {gather}: missing advice"
            );
            for &(extents, bytes) in &trace.advice {
                if extents > 1 && bytes > 1 << 20 {
                    oversized.push((gather, extents, bytes));
                }
            }
        }
    }
    assert!(
        oversized.is_empty(),
        "windows over 1 MiB (gather, extents, bytes): {oversized:?}"
    );
}

#[test]
fn a_cached_part_refuses_missing_and_replaced_files_after_its_descriptor_closes() {
    for (size, replace) in [(100, false), (100, true), (1024, false), (1024, true)] {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(
            7,
            Options {
                freeze_bytes: 1,
                ..Options::default()
            },
        )
        .with_descriptors(1);
        let mut h = host.create(root.path(), 11, 1).unwrap();
        let batch = Batch::new([
            Operation::Put(b"a".to_vec(), vec![13; size]),
            Operation::Put(b"b".to_vec(), vec![27; 1024]),
        ])
        .unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
        let part = h.layout_tables().unwrap()[0][0].file;
        drop(h);
        let h = host.open(root.path(), 1).unwrap();
        assert_eq!(h.get(b"a").unwrap(), Some(vec![13; size]));
        assert!(h.layout_counts().block_peak > 0);
        assert_eq!(h.get(b"b").unwrap(), Some(vec![27; 1024]));
        let path = {
            let v = volume(&h).borrow();
            let part = &v.files[&part];
            assert!(part.file.is_closed());
            part.path.clone()
        };
        if replace {
            let copy = path.with_extension("copy");
            fs::copy(&path, &copy).unwrap();
            fs::rename(copy, &path).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        let answer = h.get(b"a");
        assert!(
            matches!(answer, Err(Refusal::CannotRecover(_))),
            "cache served a part whose closed file was {}: {answer:?}",
            if replace { "replaced" } else { "removed" }
        );
    }
}

#[test]
fn a_merge_probing_older_parts_leaves_the_query_block_cache_alone() {
    for rows in [1800u32, 14_400] {
        let root = tempfile::tempdir().unwrap();
        let options = Options {
            freeze_bytes: 1,
            level_bytes: 128 << 10,
            ..Options::default()
        };
        let host = NativeDirectory::new(7, options).with_blocks(8 << 10);
        let mut h = host.create(root.path(), 11, 1).unwrap();
        let key = |n: u32| {
            let mut key = [0; 144];
            key[..4].copy_from_slice(&n.to_be_bytes());
            key
        };
        let old =
            Batch::new((0..rows).map(|n| Operation::Put(key(n).to_vec(), vec![7; 120]))).unwrap();
        h.commit(&old, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
        let middle = rows / 2;
        for operations in [
            vec![Operation::Delete(key(middle).to_vec())],
            vec![
                Operation::Put(key(middle - 2).to_vec(), vec![8]),
                Operation::Put(key(middle + 2).to_vec(), vec![9]),
            ],
        ] {
            h.commit(&Batch::new(operations).unwrap(), Durability::Strict)
                .unwrap();
            while h.maintain().unwrap() {}
        }
        drop(h);
        let mut h = host.open(root.path(), 1).unwrap();
        let before = h.layout_counts();
        h.commit(
            &Batch::new([Operation::Put(key(rows + 1).to_vec(), vec![10])]).unwrap(),
            Durability::Strict,
        )
        .unwrap();
        while h.maintain().unwrap() {}
        let after = h.layout_counts();
        assert!(after.jobs[1] > before.jobs[1], "{rows} rows: no merge ran");
        let probes = after.delete_probes - before.delete_probes;
        assert!(probes > 0, "{rows} rows: no merge delete probe");
        let [inserted, evicted] =
            std::array::from_fn(|n| after.block_changes[n] - before.block_changes[n]);
        println!(
            "{rows} rows: {probes} delete probes, {inserted} insertions and {evicted} evictions"
        );
        assert_eq!([inserted, evicted], [0, 0], "a job changed the query cache");
        assert_eq!(h.get(&key(rows / 2)).unwrap(), None);
        assert_eq!(h.get(&key(rows / 2 + 1)).unwrap(), Some(vec![7; 120]));
    }
}

#[test]
fn run_space_counts_the_value_files_reserved_tail_in_a_warm_and_reopened_store() {
    use std::os::unix::fs::MetadataExt;

    let mut differences = Vec::new();
    for length in [1024usize, 4096] {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(
            7,
            Options {
                freeze_bytes: 1,
                ..Options::default()
            },
        );
        let mut h = host.create(root.path(), 11, 1).unwrap();
        let batch = Batch::new([Operation::Put(b"key".to_vec(), vec![1; length])]).unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
        for reopened in [false, true] {
            let (reserved, published) = {
                let v = volume(&h).borrow();
                let f = v.layout.files.iter().find(|f| f.values).unwrap();
                let meta = fs::metadata(&v.files[&f.number].path).unwrap();
                (meta.blocks() * 512, f.end)
            };
            let (_, used, referenced, _) = h.value_files()[0];
            assert_eq!(referenced, length as u64);
            assert!(
                reserved >= published,
                "the platform did not reserve the append"
            );
            let counted = used + UNIT as u64;
            println!("{length} B, reopened {reopened}: {published} B published, {reserved} B reserved, {counted} B counted");
            if counted != reserved {
                differences.push((length, reopened, reserved, counted));
            }
            if !reopened {
                drop(h);
                h = host.open(root.path(), 1).unwrap();
                while h.maintain().unwrap() {}
            }
        }
    }
    assert!(
        differences.is_empty(),
        "reserved bytes missing (length, reopen, reserved, counted): {differences:?}"
    );
}

#[test]
fn strict_single_row_commits_stay_inside_the_run_space_bound() {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Options::default());
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let mut most_over = i64::MIN;
    for n in 0..2000u32 {
        let batch = Batch::new([Operation::Put(
            n.to_be_bytes().to_vec(),
            vec![n as u8; 1024],
        )])
        .unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
        let (runs, _) = h.store.run_space().unwrap();
        let live = u64::from(n + 1) * (4 + 1024);
        most_over = most_over.max(runs as i64 - (2 * live + (16 << 20)) as i64);
    }
    let (runs, referenced) = h.store.run_space().unwrap();
    assert!(referenced > 0, "no run reached the default watermark");
    let live = 2000 * (4 + 1024);
    let mut rows = 0;
    h.range(all(), &mut |k, v| {
        assert_eq!(k, (rows as u32).to_be_bytes());
        assert_eq!(v, [rows as u8; 1024]);
        rows += 1;
        true
    })
    .unwrap();
    assert_eq!(rows, 2000);
    let [values, parts, ..] = h.layout_counts().values;
    println!("{runs} B runs over {live} B live; peak excess {most_over} B; relocation {:.3} B values and {:.3} B parts a commit", values as f64 / 2000.0, parts as f64 / 2000.0);
    assert!(
        most_over <= 0,
        "run space exceeded the bound by {most_over} B"
    );
}

#[test]
fn advice_accounts_for_singletons_across_the_query() {
    let options = Options {
        freeze_bytes: 1,
        ..Options::default()
    };
    let host = NativeDirectory::new(7, options);
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    for n in [0, 1] {
        let batch = Batch::new([Operation::Put(vec![n], vec![n; 1024])]).unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
    }
    assert_eq!(h.layout_tables().unwrap().len(), 2);
    h.record_reads();
    assert_eq!(
        h.get_many(&[&[1], &[0]]).unwrap(),
        [Some(vec![1; 1024]), Some(vec![0; 1024])]
    );
    let gather = h.take_reads().advice;

    let other = tempfile::tempdir().unwrap();
    let mut h = host.create(other.path(), 11, 1).unwrap();
    let batch = Batch::new((0..67u8).map(|n| Operation::Put(vec![n], vec![n; 1024]))).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    while h.maintain().unwrap() {}
    let mut ranges = Vec::new();
    for limit in [1, 65, 67] {
        h.record_reads();
        let mut seen = 0;
        h.range(Range { limit, ..all() }, &mut |key, value| {
            assert_eq!(key, [seen as u8]);
            assert_eq!(value, [seen as u8; 1024]);
            seen += 1;
            true
        })
        .unwrap();
        assert_eq!(seen, limit);
        ranges.push(h.take_reads().advice);
    }
    h.record_reads();
    assert_eq!(h.get_many(&[&[0]]).unwrap(), [Some(vec![0; 1024])]);
    assert!(
        h.take_reads().advice.is_empty(),
        "a gather of one value advised"
    );
    assert_eq!(
        gather,
        [(2, 2048)],
        "the two-run gather's advice: {gather:?}; ranges: {ranges:?}"
    );
    // One flush wrote the 67 values end to end, so each window advises one extent: a range
    // of more than 64 rows begins with a window of 16 KiB, then 32 KiB, then the rest.
    assert_eq!(
        ranges,
        [
            vec![],
            vec![(1, 16 * 1024), (1, 32 * 1024), (1, 17 * 1024)],
            vec![(1, 16 * 1024), (1, 32 * 1024), (1, 19 * 1024)]
        ]
    );
}

/// The positioned reads of values apart a range of `count` values of 1,024 B, written end to
/// end by one flush, makes: one for each window.
fn value_reads_of_a_range(count: u16, seed: exact_store_web::native::runs::Seed) -> usize {
    let options = Options {
        freeze_bytes: 1,
        ..Options::default()
    };
    let host = NativeDirectory::new(7, options).with_seed(seed);
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let put = |n: u16| Operation::Put(n.to_be_bytes().to_vec(), vec![n as u8; 1024]);
    let batch = Batch::new((0..count).map(put)).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    while h.maintain().unwrap() {}
    let values: Vec<u32> = h.value_files().iter().map(|f| f.0).collect();
    h.record_reads();
    let mut seen = 0u16;
    h.range(all(), &mut |key, value| {
        assert_eq!(key, seen.to_be_bytes());
        assert_eq!(value, [seen as u8; 1024]);
        seen += 1;
        true
    })
    .unwrap();
    assert_eq!(seen, count);
    let trace = h.take_reads();
    let reads = trace.extents.iter();
    reads
        .filter(|&&(advice, n, at, _)| !advice && values.contains(&n) && at >= UNIT as u64)
        .count()
}

#[test]
fn a_reverse_range_stops_at_its_checked_blocks_first_key() {
    let root = tempfile::tempdir().unwrap();
    let options = Options {
        freeze_bytes: 1,
        ..Options::default()
    };
    let mut store = NativeDirectory::new(7, options)
        .create(root.path(), 11, 1)
        .unwrap();
    let batch = Batch::new(
        (0..320u16).map(|key| Operation::Put(key.to_be_bytes().into(), vec![key as u8; 1024])),
    )
    .unwrap();
    store.commit(&batch, Durability::Strict).unwrap();
    while store.maintain().unwrap() {}

    // Each 4 KiB block holds 146 of these 28-byte rows. Warm the block at
    // the lower bound while leaving its predecessor cold.
    let first = 146u16;
    let key = first.to_be_bytes();
    let value = [first as u8; 1024];
    assert_eq!(store.get(&key).unwrap().as_deref(), Some(value.as_slice()));
    store.take_io();

    let mut visited = 0;
    store
        .range(
            Range {
                lo: Bound::Included(&key),
                hi: Bound::Included(&key),
                limit: 2,
                reverse: true,
            },
            &mut |seen, bytes| {
                assert_eq!(seen, key);
                assert_eq!(bytes, value);
                visited += 1;
                true
            },
        )
        .unwrap();
    assert_eq!(visited, 1);
    let io = store.take_io();
    assert_eq!((io.read_calls, io.read_bytes), (1, 1024));
}

#[test]
fn a_range_reads_values_lying_end_to_end_together() {
    use exact_store_web::native::runs::Seed;
    // Windows of 16, 32 and then 19 rows.
    assert_eq!(value_reads_of_a_range(67, Seed::None), 3);
    // The seed: each value read with a positioned read of its own.
    assert_eq!(value_reads_of_a_range(67, Seed::ValuesReadAlone), 67);
}

#[test]
fn a_range_doubles_its_windows() {
    use exact_store_web::native::runs::Seed;
    // Windows of 16, 32, 64, 128 and then 60 rows.
    assert_eq!(value_reads_of_a_range(300, Seed::None), 5);
    // The seed: every window of 16 rows.
    assert_eq!(value_reads_of_a_range(300, Seed::FixedWindows), 19);
}

/// The positioned reads of part files a get makes on a reopened store of one part: the
/// part's header, its footer with its root page, and a block.
fn part_reads_of_a_cold_get(seed: exact_store_web::native::runs::Seed) -> usize {
    let options = Options {
        freeze_bytes: 1,
        ..Options::default()
    };
    let host = NativeDirectory::new(7, options).with_seed(seed);
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let batch = Batch::new((0..100u8).map(|n| Operation::Put(vec![n], vec![n; 100]))).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    while h.maintain().unwrap() {}
    host.close(h).unwrap();
    let h = host.open(root.path(), 1).unwrap();
    let parts: Vec<u32> = h.part_files().iter().map(|f| f.0).collect();
    h.record_reads();
    assert_eq!(h.get(&[7]).unwrap(), Some(vec![7; 100]));
    let trace = h.take_reads();
    let reads = trace.extents.iter();
    reads
        .filter(|&&(advice, n, _, _)| !advice && parts.contains(&n))
        .count()
}

#[test]
fn a_query_reads_a_parts_footer_and_root_page_together() {
    use exact_store_web::native::runs::Seed;
    let reads = part_reads_of_a_cold_get(Seed::None);
    // The seed: the footer and the root page read apart.
    let seeded = part_reads_of_a_cold_get(Seed::FooterAndRootApart);
    assert_eq!((reads, seeded), (3, 4));
}

/// The positioned reads of values apart a range of the 32 even keys makes, of 64 values of
/// 1,024 B written end to end by one flush whose odd keys are then deleted.
fn value_reads_across_gaps(seed: exact_store_web::native::runs::Seed) -> usize {
    let options = Options {
        freeze_bytes: 1,
        ..Options::default()
    };
    let host = NativeDirectory::new(7, options).with_seed(seed);
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let batch = Batch::new((0..64u8).map(|n| Operation::Put(vec![n], vec![n; 1024]))).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    while h.maintain().unwrap() {}
    let odd = (0..64u8).filter(|n| n % 2 == 1);
    let batch = Batch::new(odd.map(|n| Operation::Delete(vec![n]))).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    while h.maintain().unwrap() {}
    let values: Vec<u32> = h.value_files().iter().map(|f| f.0).collect();
    h.record_reads();
    let mut seen = 0u8;
    h.range(Range { limit: 32, ..all() }, &mut |key, value| {
        assert_eq!(key, [2 * seen]);
        assert_eq!(value, [2 * seen; 1024]);
        seen += 1;
        true
    })
    .unwrap();
    assert_eq!(seen, 32);
    let trace = h.take_reads();
    let reads = trace.extents.iter();
    reads
        .filter(|&&(advice, n, at, _)| !advice && values.contains(&n) && at >= UNIT as u64)
        .count()
}

#[test]
fn a_range_joins_reads_across_small_gaps() {
    use exact_store_web::native::runs::Seed;
    // One read of the 32 values and the 31 deleted ones between them.
    assert_eq!(value_reads_across_gaps(Seed::None), 1);
    // The seed: only values that lie end to end are joined.
    assert_eq!(value_reads_across_gaps(Seed::NoGaps), 32);
}
