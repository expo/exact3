use super::*;
use exact_store_api::Operation;
use exact_store_faults::{NativeCut, NativeOp};
use exact_store_reader::{read_native, Outcome};
use std::{collections::BTreeSet, os::unix::fs::MetadataExt};

pub(super) struct Base {
    pub(super) root: PathBuf,
    pub(super) files: Vec<(PathBuf, u64, Vec<u8>)>,
    folders: Vec<PathBuf>,
    owner: Option<Vec<u8>>,
}
/// The selector and the store directory it names, from a cut's image of the partition.
pub(super) fn selected(
    image: &BTreeMap<String, Vec<u8>>,
) -> Option<(Vec<u8>, BTreeMap<String, Vec<u8>>)> {
    let selector = image.get("selector")?.clone();
    let dir = exact_store_reader::native_directory(7, &selector)? + "/";
    let files = image
        .iter()
        .filter_map(|(p, b)| Some((p.strip_prefix(&dir)?.to_owned(), b.clone())))
        .collect();
    Some((selector, files))
}
impl Base {
    pub(super) fn take(root: PathBuf) -> Self {
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for e in fs::read_dir(&dir).unwrap() {
                let e = e.unwrap();
                if e.file_type().unwrap().is_dir() {
                    folders.push(e.path());
                    dirs.push(e.path());
                } else {
                    let ino = e.metadata().unwrap().ino();
                    files.push((e.path(), ino, fs::read(e.path()).unwrap()));
                }
            }
        }
        Self {
            root,
            files,
            folders,
            owner: None,
        }
    }
    pub(super) fn model(&self) -> NativeCut {
        let mut m = NativeCut::default();
        if let Some(owner) = &self.owner {
            m.previous_owner(owner.clone());
        }
        for folder in &self.folders {
            m.folder(folder.clone());
        }
        for (path, id, b) in &self.files {
            m.existing(path.clone(), *id, b.clone());
        }
        m
    }
    fn check(
        &self,
        m: &NativeCut,
        range: std::ops::RangeInclusive<usize>,
        restart: bool,
        seen: &mut BTreeSet<u64>,
    ) -> Result<usize, &'static str> {
        let mut count = 0;
        let mut error = None;
        m.images(&self.root, |image| {
            if error.is_some() {
                return;
            }
            count += 1;
            // An image already judged under the same promise needs no second restart.
            let restart = restart && seen.insert(digest(&image));
            let Some((selector, files)) = selected(&image) else {
                error = Some("the selector was lost");
                return;
            };
            let Outcome::Store(s) = read_native(7, &selector, &files) else {
                error = Some("published root names unavailable bytes");
                return;
            };
            let n = s.last_commit as usize;
            if !range.contains(&n) {
                error = Some("reply preceded its log barrier");
                return;
            }
            let expected = (1..=n)
                .map(|i| (vec![i as u8], vec![i as u8; 50]))
                .collect::<Vec<_>>();
            if s.rows != expected {
                error = Some("recovered rows are not the submitted prefix");
                return;
            }
            if restart {
                let root = tempfile::tempdir().unwrap();
                for (name, b) in &image {
                    let path = root.path().join(name);
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    if name.ends_with('/') {
                        fs::create_dir_all(path).unwrap();
                    } else {
                        fs::write(path, b).unwrap();
                    }
                }
                let h = NativeDirectory::new(7, Default::default())
                    .open(root.path(), 1)
                    .expect("writer restarts from the surviving root");
                let mut actual = Vec::new();
                let all = Range {
                    lo: exact_store_api::Bound::Unbounded,
                    hi: exact_store_api::Bound::Unbounded,
                    limit: usize::MAX,
                    reverse: false,
                };
                h.range(all, &mut |k, v| {
                    actual.push((k.to_vec(), v.to_vec()));
                    true
                })
                .unwrap();
                assert_eq!(
                    actual, expected,
                    "writer and reader recovered different prefixes"
                );
                drop(h);
                let after = Base::take(root.path().to_owned());
                let image = after
                    .files
                    .into_iter()
                    .map(|(path, _, bytes)| {
                        let name = path.strip_prefix(root.path()).unwrap();
                        (name.to_str().unwrap().to_owned(), bytes)
                    })
                    .collect();
                let (selector, files) = selected(&image).unwrap();
                let outcome = read_native(7, &selector, &files);
                assert!(matches!(outcome, Outcome::Store(s) if s.last_commit as usize == n));
            }
        });
        error.map_or(Ok(count), Err)
    }
}
fn events(store: &Handle) -> Vec<NativeOp> {
    let Disk::Two(v) = &store.disk else {
        unreachable!()
    };
    v.borrow().names.events.take()
}
fn put(h: &mut Handle, n: u8, mode: Durability) {
    h.commit(
        &Batch::new([Operation::Put(vec![n], vec![n; 50])]).unwrap(),
        mode,
    )
    .unwrap();
}
fn schedule(
    base: &Base,
    ops: &[NativeOp],
    before: std::ops::RangeInclusive<usize>,
    floor: usize,
    restart: bool,
) -> Result<usize, &'static str> {
    let mut m = base.model();
    let (mut images, mut seen) = (0, BTreeSet::new());
    for op in ops {
        // A failed sync may leave any of the partial states before the successful barrier.
        images += base.check(&m, before.clone(), restart, &mut seen)?;
        m.step(op);
    }
    images += base.check(&m, floor..=*before.end(), restart, &mut seen)?;
    Ok(images)
}

/// Cuts the final strict reply at full mixed-batch occupancy, including loss of its
/// unsynced head. The writer's open must keep the synced rows within the replay bound.
fn fullest_mixed_replay(host: &NativeDirectory, batches: u32) -> Result<(usize, u64, u64), String> {
    // Three mixed batches occupy at most three 1 MiB allocation steps across both logs.
    // Recovery can read that extent once more from its freshly published log.
    const READ_BOUND: u64 = 6 << 20;
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let mixed = |batch: u32| {
        Batch::new((batch * 100..(batch + 1) * 100).map(|key| {
            let bytes = if key % 2 == 0 { 100 } else { 16 << 10 };
            Operation::Put(key.to_be_bytes().to_vec(), vec![1; bytes])
        }))
        .unwrap()
    };
    while h.maintain().unwrap() {}
    for batch in 0..batches - 1 {
        h.commit(&mixed(batch), Durability::Strict).unwrap();
        if batch == 1 {
            h.maintain().unwrap();
        }
    }
    let mut model = Base::take(root.path().to_owned()).model();
    events(&h);
    h.commit(&mixed(batches - 1), Durability::Strict).unwrap();
    for op in events(&h) {
        model.step(&op);
    }
    let mut most = (0, 0, 0);
    let mut rejected = None;
    model.images(root.path(), |image| {
        let image = super::explore_tests::materialize(&image);
        NativeDirectory::take_work();
        let h = host.open(image.path(), 1).unwrap();
        let io = NativeDirectory::take_work().by[4];
        let (records, entries, _) = h.log_occupancy();
        // The loader reads each named log once per pass. A recovery replaces the
        // live log, preserves the frozen one, and replays the same strict prefix.
        let logs = h.witnesses().logs.len() as u64;
        assert_eq!(io.reads % logs, 0);
        let passes = io.reads / logs;
        assert!((1..=2).contains(&passes));
        let applied = passes * entries;
        most = (most.0 + 1, most.1.max(io.read_bytes), most.2.max(applied));
        if io.read_bytes > READ_BOUND || records > 3 << 20 || applied > 600 || entries > 300 {
            rejected.get_or_insert(format!(
                "fullest mixed replay read {} B, applied {applied} entries, and kept {entries} entries ({records} B of records), beyond its bound",
                io.read_bytes
            ));
        }
        assert_eq!(entries, u64::from(batches * 100));
        let last = (batches * 100 - 1).to_be_bytes();
        assert_eq!(h.get(&last).unwrap(), Some(vec![1; 16 << 10]));
    });
    assert!(most.0 > 1, "no cut variant of the unsynced strict head");
    rejected.map_or(Ok(most), Err)
}

#[test]
fn every_cut_of_a_full_mixed_log_keeps_replay_bounded() {
    let options = Options::default();
    let native = NativeDirectory::new(7, options);
    watermark_bound(&native).unwrap();
    assert_eq!(native.options.freeze_bytes, 2 << 20);
    let seed = watermark_bound(&NativeDirectory::with_options(
        7,
        Options {
            freeze_bytes: 4 << 20,
            ..options
        },
    ))
    .unwrap_err();
    assert_eq!(
        seed,
        "4194304 B freeze watermark exceeds 3145728 B of log records"
    );
    println!("4 MiB seed: {seed}");
    let control = NativeDirectory::with_options(
        7,
        Options {
            freeze_bytes: 1 << 20,
            ..options
        },
    );
    for host in [control, native] {
        let watermark = host.options.freeze_bytes;
        let (images, bytes, entries) = fullest_mixed_replay(&host, 3).unwrap();
        println!("{watermark} B watermark: {images} cut images, up to {bytes} log bytes read and {entries} entry applications");
    }
    let seed = fullest_mixed_replay(
        &NativeDirectory::new(
            7,
            Options {
                replay_bytes: 4 << 20,
                ..options
            },
        ),
        4,
    )
    .unwrap_err();
    assert!(seed.contains("kept 400 entries"), "{seed}");
    println!("replay seed: {seed}");
}

fn watermark_bound(host: &NativeDirectory) -> Result<(), String> {
    const LOG_RECORDS: u64 = 3 << 20;
    let Options {
        freeze_bytes,
        replay_bytes,
        ..
    } = host.options;
    if replay_bytes != LOG_RECORDS {
        return Err(format!(
            "log record ceiling is {replay_bytes} B, expected {LOG_RECORDS} B"
        ));
    }
    if freeze_bytes >= LOG_RECORDS {
        return Err(format!(
            "{freeze_bytes} B freeze watermark exceeds {LOG_RECORDS} B of log records"
        ));
    }
    Ok(())
}

#[test]
fn cut_preserves_promised_prefix() {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let dir = host.active(root.path()).unwrap();
    let base = Base::take(root.path().to_owned());
    events(&h);
    put(&mut h, 1, Durability::Relaxed);
    put(&mut h, 2, Durability::Strict);
    let ops = events(&h);
    let count = schedule(&base, &ops, 0..=2, 2, true).unwrap();
    let barrier = ops
        .iter()
        .position(|op| matches!(op, NativeOp::Sync(_)))
        .expect("a strict log barrier");
    let early = &ops[..barrier];
    assert_eq!(
        schedule(&base, early, 0..=2, 2, false),
        Err("reply preceded its log barrier")
    );
    let second = Base::take(root.path().to_owned());
    put(&mut h, 3, Durability::Relaxed);
    put(&mut h, 4, Durability::Strict);
    let later = schedule(&second, &events(&h), 2..=4, 4, true).unwrap();
    println!("{later} cuts of a second group retained the first strict reply");
    drop(h);
    // A post-barrier tear of one copy forces a replacement on open.
    let log = fs::read_dir(&dir)
        .unwrap()
        .map(Result::unwrap)
        .find(|e| e.file_name().to_string_lossy().starts_with('l'))
        .unwrap()
        .path();
    let mut bytes = fs::read(&log).unwrap();
    let last = bytes.windows(50).rposition(|w| w == [4; 50]).unwrap();
    bytes[last] ^= 1;
    fs::write(&log, bytes).unwrap();
    let base = Base::take(root.path().to_owned());
    let h = host.open(root.path(), 1).unwrap();
    let repair = events(&h);
    let restarts = schedule(&base, &repair, 4..=4, 4, true).unwrap();
    let slots = fs::metadata(dir.join("0")).unwrap().ino();
    let root_write = repair
        .iter()
        .position(|e| matches!(e,NativeOp::Write(id,at,_) if *id==slots && *at<3*UNIT))
        .unwrap();
    let mut premature = repair.clone();
    let publish = premature.remove(root_write);
    premature.insert(0, publish);
    let mut retire = repair.clone();
    let drop_at = retire
        .iter()
        .position(|e| matches!(e,NativeOp::Unlink(p) if *p==log))
        .unwrap();
    let unlink = retire.remove(drop_at);
    retire.insert(root_write, unlink);
    let no_dirs = repair
        .iter()
        .filter(|op| !matches!(op, NativeOp::Directory(_)))
        .cloned()
        .collect::<Vec<_>>();
    for (name, seed) in [
        ("root before durable files", premature),
        ("retired file before root sync", retire),
        ("host never syncs a directory", no_dirs),
    ] {
        let failure = schedule(&base, &seed, 4..=4, 4, false).unwrap_err();
        assert_eq!(failure, "published root names unavailable bytes", "{name}");
        println!("{name}: {failure}");
    }
    println!("reply before barrier: reply preceded its log barrier; {count} commit cuts, {restarts} restarted recovery cuts");
}

impl Names {
    pub(super) fn note(&mut self, op: NativeOp) -> io::Result<()> {
        let kind = self.fail.borrow_mut().as_mut().and_then(|f| f(&op));
        self.events.borrow_mut().push(op);
        if let Some(kind) = kind {
            *self.fail.borrow_mut() = None;
            return Err(io::Error::new(kind, "uncertain native sync"));
        }
        Ok(())
    }
    pub(super) fn inject(&self, f: impl FnMut(&NativeOp) -> Option<io::ErrorKind> + 'static) {
        *self.fail.borrow_mut() = Some(Box::new(f));
    }
}

#[test]
fn failed_barrier_fences_writes_until_a_fresh_log_is_published() {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(root.path(), 11, 1).unwrap();
    put(&mut h, 1, Durability::Strict);
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    v.borrow_mut()
        .names
        .inject(|op| matches!(op, NativeOp::Sync(_)).then_some(io::ErrorKind::Other));
    let batch = Batch::new([Operation::Put(vec![2], vec![2; 50])]).unwrap();
    let err = h.commit(&batch, Durability::Strict).unwrap_err();
    assert!(matches!(&err,Refusal::HostFailure(msg) if msg.contains("uncertain native sync")));
    let again = h.commit(&batch, Durability::Strict);
    assert!(matches!(again, Err(Refusal::HostFailure(_))), "{again:?}");
    drop(h);
    let active = host.active(root.path()).unwrap();
    let live = || {
        fs::read_dir(&active)
            .unwrap()
            .map(Result::unwrap)
            .find(|e| e.file_name().to_string_lossy().starts_with('l'))
            .unwrap()
            .path()
    };
    let old = live();
    let mut recovered = host.open(root.path(), 1).unwrap();
    assert_ne!(old, live());
    assert_eq!(recovered.get(&[1]).unwrap(), Some(vec![1; 50]));
    put(&mut recovered, 3, Durability::Strict);
}

#[test]
fn flush_publication_pays_for_its_new_and_retired_names() {
    for size in [8, 64] {
        let dir = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(
            7,
            Options {
                freeze_bytes: 1,
                ..Default::default()
            },
        );
        let mut h = host.create(dir.path(), 11, 1).unwrap();
        let batch = Batch::new((0..size).map(|n| Operation::Put(vec![n], vec![5; 8]))).unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        events(&h);
        let t = std::time::Instant::now();
        let (mut counted, mut spares) = ([0; 4], 0);
        loop {
            let more = h.maintain().unwrap();
            let mut call = [0; 4];
            let mut spare = false;
            for e in events(&h) {
                match e {
                    NativeOp::Sync(_) => call[0] += 1,
                    NativeOp::Create(_, to) => spare |= run_file(&to),
                    NativeOp::Rename(..) => call[1] += 1,
                    NativeOp::Directory(_) => call[2] += 1,
                    NativeOp::Unlink(_) => call[3] += 1,
                    _ => {}
                }
            }
            // A call that stages run files does nothing else: one directory sync names
            // them, and nothing is synced or published (LLP 1172.026.004.002.003 §10).
            if spare {
                assert_eq!(call, [0, 0, 1, 0], "a staging's call");
                spares += 1;
            } else {
                (0..4).for_each(|i| counted[i] += call[i]);
            }
            if !more {
                break;
            }
        }
        // Freeze publishes a log, made at its final name, and syncs one root carrying the
        // next file number and its first head; it makes no manifest. The flush syncs what it
        // appended and then the root alone and its first head (LLP 1172.026.004.002.000
        // §2.6), and retires the frozen log. One staging makes two spares for each of the
        // four streams, the value stream's among them, and the flush's stream keeps one.
        // Nothing is renamed.
        assert_eq!(
            (counted, spares),
            ([6, 0, 2, 1], 1),
            "freeze and flush barriers"
        );
        let [syncs, renamed, directories, retired] = counted;
        println!("freeze and flush {size} entries: {syncs} file syncs, {renamed} renames, {directories} directory syncs, {retired} unlinks, and {spares} stagings in {:?}",t.elapsed());
    }
}

pub(super) fn digest(image: &BTreeMap<String, Vec<u8>>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    image.hash(&mut h);
    h.finish()
}

/// The partition `p` of a cut's image of its parent, by names within it.
pub(super) fn partition(image: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    (image.iter())
        .filter_map(|(k, b)| Some((k.strip_prefix("p/")?.to_owned(), b.clone())))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

/// A cut of the partition `p`'s parent opens with what its selector names, after which the
/// first maintenance slice leaves only the selector and its incarnation; or it has no
/// selector, `open` refuses, and creation resumes to a store that opens.
pub(super) fn after_cut(
    image: &BTreeMap<String, Vec<u8>>,
    kept: Option<u128>,
) -> Result<(), String> {
    let root = tempfile::tempdir().unwrap();
    for (name, b) in image {
        let path = root.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if name.ends_with('/') {
            fs::create_dir_all(path).unwrap();
        } else {
            fs::write(path, b).unwrap();
        }
    }
    let p = root.path().join("p");
    let host = NativeDirectory::new(7, Default::default());
    let Some((selector, files)) = selected(&partition(image)) else {
        if host.open(&p, 2).is_ok() {
            return Err("a partition without a selector opened".into());
        }
        let mut h = host
            .create(&p, 13, 1)
            .map_err(|e| format!("creation cannot resume: {e:?}"))?;
        put(&mut h, 1, Durability::Strict);
        drop(h);
        let h = host
            .open(&p, 2)
            .map_err(|e| format!("the resumed store refused: {e:?}"))?;
        return match h.get(&[1]).unwrap() {
            Some(_) => Ok(()),
            None => Err("the resumed store lost its commit".into()),
        };
    };
    let commits = u64::from(Some(read_selector(&selector).unwrap().store) == kept);
    match read_native(7, &selector, &files) {
        Outcome::Store(s) if s.last_commit == commits => {}
        other => return Err(format!("the reader found {other:?}")),
    }
    let mut h = host
        .open(&p, 2)
        .map_err(|e| format!("the writer refused: {e:?}"))?;
    if h.get(&[1]).unwrap().is_some() != (commits == 1) {
        return Err("the writer and reader disagree".into());
    }
    h.maintain()
        .map_err(|e| format!("maintenance refused: {e:?}"))?;
    let active = exact_store_reader::native_directory(7, &selector).unwrap();
    let mut left: Vec<String> = fs::read_dir(&p)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n != "selector" && *n != active)
        .collect();
    left.sort();
    match left.is_empty() {
        true => Ok(()),
        false => Err(format!("the first maintenance slice left {left:?}")),
    }
}

/// Every cut of a creation, with the partition directory absent and present, and of a
/// destroy; answers the images of each and every failure.
pub(super) fn creation_cuts(
    host: &NativeDirectory,
    runs: std::ops::Range<usize>,
) -> ([usize; 3], Vec<String>) {
    let mut failures = Vec::new();
    let mut explored = [0; 3];
    for run in runs {
        let call = ["creation", "creation in a present directory", "destroy"][run];
        let root = tempfile::tempdir().unwrap();
        let p = root.path().join("p");
        if run > 0 {
            fs::create_dir(&p).unwrap();
        }
        if run == 2 {
            let mut h = host.create(&p, 11, 1).unwrap();
            put(&mut h, 1, Durability::Strict);
        }
        let base = Base::take(root.path().to_owned());
        let kept = (run == 2).then(|| {
            let selector = fs::read(p.join("selector")).unwrap();
            read_selector(&selector).unwrap().store
        });
        host.events.take();
        if run == 2 {
            host.destroy(&p).unwrap();
        } else {
            drop(host.create(&p, 11, 1).unwrap());
        }
        let ops = host.events.take();
        let mut m = base.model();
        let (mut images, mut seen) = (0, BTreeSet::new());
        for op in ops.iter().map(Some).chain([None]) {
            m.images(root.path(), |image| {
                images += 1;
                if !seen.insert(digest(&image)) {
                    return;
                }
                if let Err(e) = after_cut(&image, kept) {
                    failures.push(format!("{call}, before {op:?}: {e}"));
                }
            });
            if let Some(op) = op {
                m.step(op);
            }
        }
        explored[run] = images;
    }
    failures.dedup_by(|a, b| a.split(": ").last() == b.split(": ").last());
    (explored, failures)
}

/// O6 (§7): every cut image of a creation and of a destroy opens or resumes.
#[test]
fn creation_and_destroy_cuts_open_or_resume() {
    let (explored, failures) = creation_cuts(&NativeDirectory::new(7, Default::default()), 0..3);
    println!(
        "creation cuts {}, in a present directory {}, destroy cuts {}",
        explored[0], explored[1], explored[2]
    );
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The seed: a creation that publishes its selector before the incarnation has its name
/// leaves a cut whose selector names no incarnation.
#[test]
fn seeded_selector_before_the_incarnation_is_named_is_refused() {
    let host = NativeDirectory::new(7, Default::default());
    host.medium.borrow_mut().defect = super::explore_tests::Defect::SelectorFirst;
    let (_, failures) = creation_cuts(&host, 0..1);
    let refused = failures
        .iter()
        .find(|f| f.contains("the reader found CannotRecover"));
    println!("seed: {}", refused.expect("the seeded creation is refused"));
}

/// Units a log allocates may hold an earlier version's bytes until its own writes land.
#[test]
fn an_earlier_logs_bytes_in_new_units_never_return() {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(root.path(), 11, 1).unwrap();
    put(&mut h, 1, Durability::Strict);
    // A relaxed commit holds no promise; a cut may leave part of it.
    let lost = Batch::new([Operation::Put(vec![2], vec![9; 50])]).unwrap();
    h.commit(&lost, Durability::Relaxed).unwrap();
    drop(h);
    let active = host.active(root.path()).unwrap();
    let logs = |dir: &Path| {
        let mut l = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with('l'))
            .collect::<Vec<_>>();
        l.sort();
        l
    };
    let [log] = &logs(&active)[..] else {
        panic!("one log")
    };
    let earlier = fs::read(log).unwrap();
    let second = 3 * UNIT;
    assert_eq!(&earlier[second..second + 8], b"ExGroup2");
    let torn = second as u64 + 40;
    fs::OpenOptions::new()
        .write(true)
        .open(log)
        .unwrap()
        .set_len(torn)
        .unwrap();
    // Reopen repairs the torn tail into a new version of the log.
    let mut h = host.open(root.path(), 2).unwrap();
    assert_ne!(
        logs(&active),
        [log.clone()],
        "the repair kept the torn version"
    );
    let mut base = Base::take(root.path().to_owned());
    base.owner = Some(earlier);
    host.events.take();
    put(&mut h, 2, Durability::Strict);
    let ops = host.events.take();
    let images = schedule(&base, &ops, 1..=2, 2, false).unwrap();
    println!("{images} cuts over an earlier version's units kept only submitted rows");
}

/// Whether `path` names a run file.
pub(super) fn run_file(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with('r'))
}

/// A restart from `image` under `seed`, with `defect` seeded in its open: the reader in
/// another process reads what the open wrote, the writer's first slice counts each run file
/// at its length on the medium, it recovers `expected` and, once its maintenance has served
/// the open's requests, leaves no log or run file its root does not name.
pub(super) fn restart(
    image: &BTreeMap<String, Vec<u8>>,
    expected: &[(Vec<u8>, Vec<u8>)],
    seed: exact_store_web::native::runs::Seed,
    defect: super::explore_tests::Defect,
) -> Result<(), String> {
    let root = super::explore_tests::materialize(image);
    let host = NativeDirectory::new(7, Default::default()).with_seed(seed);
    host.medium.borrow_mut().defect = defect;
    let mut h = host
        .open(root.path(), 1)
        .map_err(|e| format!("the writer refused the surviving root: {e:?}"))?;
    host.medium.borrow_mut().defect = Default::default();
    // A head the open certified is one the reader in another process reads under.
    let opened = super::explore_tests::Tree::take(root.path()).image();
    let (selector, files) = selected(&opened).ok_or("the open lost the selector")?;
    let synced = exact_store_reader::read_native_synced(7, &selector, &files);
    if !matches!(synced, Outcome::Store(_)) {
        return Err(format!(
            "the reader in another process refused what the open wrote: {synced:?}"
        ));
    }
    // A tail a cut left past a file's published end is counted, as dead bytes, by the
    // session's first slice (§2.7).
    let refused = |e| format!("the restarted writer's maintenance refused: {e:?}");
    h.maintain().map_err(refused)?;
    let counts = h.layout_counts();
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    let active = host.active(root.path()).unwrap();
    let physical = |n: u32| fs::metadata(active.join(format!("r{n}"))).unwrap().len();
    let lengths: u64 = (v.borrow().layout.files.iter())
        .map(|f| f.end.max(physical(f.number)).saturating_sub(UNIT as u64))
        .sum();
    let counted = counts.dead.iter().sum::<u64>() + counts.files[1];
    if counted != lengths {
        return Err(format!(
            "the first slice counted {counted} B of run files {lengths} B long past their headers"
        ));
    }
    while h.maintain().map_err(refused)? {}
    let mut actual = Vec::new();
    let all = Range {
        lo: exact_store_api::Bound::Unbounded,
        hi: exact_store_api::Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    };
    h.range(all, &mut |k, v| {
        actual.push((k.to_vec(), v.to_vec()));
        true
    })
    .map_err(|e| format!("the restarted writer's scan refused: {e:?}"))?;
    if actual != expected {
        return Err("the restarted writer recovered other rows".into());
    }
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    let files = v.borrow().layout.files.clone();
    let named: Vec<u32> = files.iter().map(|f| f.number).collect();
    // Roots list no spare: a staged file is named by its first use (LLP
    // 1172.026.004.002.003 §10).
    let header = exact_store_web::native::RUN_HEADER as u64;
    if files.iter().any(|f| f.end <= header) {
        return Err(format!("at rest the layout names a spare: {files:?}"));
    }
    let staged = (v.borrow().files.iter())
        .filter(|(n, e)| {
            !named.contains(n) && matches!(e.contents, super::volume::Contents::Run(_))
        })
        .count();
    // A name a cut returned, of a retired log or run file, is swept with the rest.
    let logs = v.borrow().root.logs;
    let active = host.active(root.path()).unwrap();
    for e in fs::read_dir(active).unwrap() {
        let name = e.unwrap().file_name().to_string_lossy().into_owned();
        let number = name.strip_prefix(['l', 'r']).and_then(|n| n.parse().ok());
        let made = number.is_some_and(|n| v.borrow().files.contains_key(&n));
        let reached = |n: &u32| named.contains(n) || logs.contains(n);
        if number.is_some_and(|n| !reached(&n)) && !made {
            return Err(format!("open left {name}, which no root reaches"));
        }
    }
    // The session stages again: each of the four streams holds one or two spares at rest.
    if !(4..=8).contains(&staged) {
        return Err(format!("at rest the session holds {staged} staged spares"));
    }
    Ok(())
}

/// Each image the model gives for a cut now: the reader finds a prefix of the rows ending
/// in `range`, and a restart from the first two images not seen before agrees.
pub(super) fn explore(
    m: &NativeCut,
    root: &Path,
    range: std::ops::RangeInclusive<usize>,
    seen: &mut BTreeSet<u64>,
    (key, value): (fn(usize) -> u8, fn(usize) -> Vec<u8>),
    seed: exact_store_web::native::runs::Seed,
    defect: super::explore_tests::Defect,
) -> Result<usize, String> {
    let (mut count, mut restarts) = (0, 0);
    let mut error = None;
    m.images(root, |image| {
        if error.is_some() {
            return;
        }
        count += 1;
        let Some((selector, files)) = selected(&image) else {
            error = Some("the selector was lost".to_string());
            return;
        };
        let Outcome::Store(s) = read_native(7, &selector, &files) else {
            error = Some(format!(
                "the reader refused a cut image {:016x}",
                digest(&image)
            ));
            return;
        };
        let n = s.last_commit as usize;
        // A later commit's value of a key replaces an earlier one's.
        let rows: BTreeMap<_, _> = (1..=n).map(|i| (vec![key(i)], value(i))).collect();
        let expected: Vec<_> = rows.into_iter().collect();
        if !range.contains(&n) || s.rows != expected {
            error = Some(format!(
                "the reader found {} rows through commit {n}",
                s.rows.len()
            ));
            return;
        }
        // Two restarts a cut keep the explorer's time in bounds; the reader sees every image.
        if restarts < 2 && seen.insert(digest(&image)) {
            restarts += 1;
            error = (restart(&image, &expected, seed, defect).err())
                .map(|e| format!("{e}, from image {:016x}", digest(&image)));
        }
    });
    error.map_or(Ok(count), Err)
}

/// Commit `n`'s value: every odd commit's 4 KiB, so a flush keeps it apart in a value file
/// (LLP 1172.026.004.002.002 §2.1).
fn value(n: usize) -> Vec<u8> {
    vec![n as u8; if n % 2 == 1 { 4096 } else { 50 }]
}

/// Commit `n`'s value where values are relocated: every odd commit's 6,000 bytes, so a
/// file's dead values pay for a relocation's padding.
fn relocated(n: usize) -> Vec<u8> {
    vec![n as u8; if n % 2 == 1 { 6_000 } else { 50 }]
}

/// The layout's crash explorer (LLP 1172.026.004.002.000 §4): rows committed one by one
/// under a small level size and seal, so flushes, joins, level merges, merges into the
/// oldest run, run files created and run files retired all occur, with a cut at each
/// write and sync under every mode the model gives. Answers the images explored and the
/// work covered.
fn layout_cuts(seed: exact_store_web::native::runs::Seed, sliced: bool) -> Result<String, String> {
    layout_cuts_with(seed, sliced, false)
}

/// The explorer, with `early` the seeded mutation of the order a call's operations reach the
/// model: each run file's unlink before the root slot's last sync ahead of it.
fn layout_cuts_with(
    seed: exact_store_web::native::runs::Seed,
    sliced: bool,
    early: bool,
) -> Result<String, String> {
    layout_cuts_in(seed, sliced, early, false)
}

/// The explorer, with `relocating` a history of five keys each written four times, so value
/// files die in part and cleaning relocates them (LLP 1172.026.004.002.002 §2.6).
fn layout_cuts_in(
    seed: exact_store_web::native::runs::Seed,
    sliced: bool,
    early: bool,
    relocating: bool,
) -> Result<String, String> {
    let options = Options {
        freeze_bytes: 1,
        level_bytes: 200,
        level_ratio: std::num::NonZeroU64::new(2).unwrap(),
        ..Default::default()
    };
    let root = tempfile::tempdir().unwrap();
    let mut host = NativeDirectory::new(7, options)
        .with_seed(seed)
        .with_seal(32 << 10);
    // Sliced, each commit's key lies in the next of four key families, so a merge's
    // output is parts a slice can stop between.
    let key: fn(usize) -> u8 = match (sliced, relocating) {
        (true, _) => |n| ((n - 1) % 4 * 5 + (n - 1) / 4 + 1) as u8,
        (false, true) => |n| ((n - 1) % 5 + 1) as u8,
        (false, false) => |n| n as u8,
    };
    let body: fn(usize) -> Vec<u8> = if relocating { relocated } else { value };
    if sliced {
        let starts = [6u8, 11, 16].map(|n| vec![n]).to_vec();
        let limits = exact_store_web::native::parts::Limits::default();
        host = host.with_families(starts).with_parts(limits, 1);
    }
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let slots = fs::metadata(host.active(root.path()).unwrap().join("0"))
        .unwrap()
        .ino();
    let (mut images, mut seen, mut created, mut retired) = (0, BTreeSet::new(), 0, 0);
    let started = std::time::Instant::now();
    for n in 1..=20u8 {
        let base = Base::take(root.path().to_owned());
        events(&h);
        let row = Operation::Put(vec![key(n.into())], body(n.into()));
        h.commit(&Batch::new([row]).unwrap(), Durability::Strict)
            .unwrap();
        while h.maintain().map_err(|e| format!("{e:?}"))? {}
        let mut ops = events(&h);
        if early {
            unlink_early(&mut ops, slots);
        }
        for op in &ops {
            match op {
                NativeOp::Rename(_, _, to) if run_file(to) => created += 1,
                NativeOp::Unlink(path) if run_file(path) => retired += 1,
                _ => {}
            }
        }
        let n = usize::from(n);
        let mut m = base.model();
        for op in ops.iter().filter(|op| op.changes()) {
            images += explore(
                &m,
                root.path(),
                n - 1..=n,
                &mut seen,
                (key, body),
                seed,
                super::explore_tests::Defect::None,
            )?;
            m.step(op);
        }
        images += explore(
            &m,
            root.path(),
            n..=n,
            &mut seen,
            (key, body),
            seed,
            super::explore_tests::Defect::None,
        )?;
    }
    let counts = h.layout_counts();
    let reading = format!(
        "{images} images, {} restarts; jobs {:?}, {} publications of jobs and cleaning; {created} run files created, {retired} retired; {} cleaning publications emptied {} files; {} relocation slices retired {} value files; {:?}",
        seen.len(),
        counts.jobs,
        counts.slices,
        counts.cleanings,
        counts.emptied,
        counts.values[6],
        counts.values[2],
        started.elapsed()
    );
    let jobs: u64 = counts.jobs.iter().sum();
    if relocating && counts.values[2] == 0 {
        return Err(format!("{reading}: no value file was relocated"));
    }
    if sliced && counts.slices < jobs + 8 {
        return Err(format!("{reading}: too few merges were sliced"));
    }
    if counts.emptied == 0 || counts.created < 4 {
        return Err(format!("{reading}: too little cleaning or file creation"));
    }
    Ok(reading)
}

/// Moves each run file's unlink before the sync of the last root written ahead of it. A
/// root is written to one of the slots file's first three units, and its first head after
/// its sync.
pub(super) fn unlink_early(ops: &mut Vec<NativeOp>, slots: u64) {
    let mut at = 0;
    while at < ops.len() {
        if matches!(&ops[at], NativeOp::Unlink(path) if run_file(path)) {
            let root = ops[..at].iter().rposition(
                |op| matches!(op, NativeOp::Write(id, to, _) if *id == slots && *to < 3 * UNIT),
            );
            let synced = root.and_then(|r| {
                (r..at).find(|&i| matches!(&ops[i], NativeOp::Sync(id) if *id == slots))
            });
            if let Some(to) = synced {
                let op = ops.remove(at);
                ops.insert(to, op);
            }
        }
        at += 1;
    }
}

#[test]
#[ignore = "every cut of twenty commits of jobs, hourly"]
fn every_cut_of_a_layout_publication_keeps_each_acknowledged_row() {
    let reading = layout_cuts(exact_store_web::native::runs::Seed::None, false).unwrap();
    println!("{reading}");
}

#[test]
#[ignore = "every cut of twenty commits that relocate value files, hourly"]
fn every_cut_of_a_relocation_keeps_each_acknowledged_row() {
    let seed = exact_store_web::native::runs::Seed::None;
    println!("{}", layout_cuts_in(seed, false, false, true).unwrap());
}

#[test]
#[ignore = "every cut of twenty commits that relocate value files, hourly"]
fn seeded_relocation_root_before_its_value_file_is_synced_is_refused() {
    let seed = exact_store_web::native::runs::Seed::RelocationBeforeValues;
    // The host refuses a root naming a relocation's file not synced.
    let refusal = layout_cuts_in(seed, false, false, true).unwrap_err();
    assert!(refusal.contains("invalid data"), "{refusal}");
    println!("{refusal}");
}

#[test]
#[ignore = "every cut of twenty commits of sliced merges, hourly"]
fn every_cut_of_a_sliced_merge_keeps_each_acknowledged_row() {
    let reading = layout_cuts(exact_store_web::native::runs::Seed::None, true).unwrap();
    println!("{reading}");
}

#[test]
fn seeded_slice_root_before_its_appended_file_is_synced_is_refused() {
    let seed = exact_store_web::native::runs::Seed::SlotBeforeSync;
    println!("{}", layout_cuts(seed, true).unwrap_err());
}

#[test]
fn seeded_root_slot_before_its_appended_file_is_synced_is_refused() {
    let seed = exact_store_web::native::runs::Seed::SlotBeforeSync;
    println!("{}", layout_cuts(seed, false).unwrap_err());
}

#[test]
fn seeded_unlink_before_the_root_that_drops_its_file_is_synced_is_refused() {
    let seed = exact_store_web::native::runs::Seed::None;
    println!("{}", layout_cuts_with(seed, false, true).unwrap_err());
}

#[test]
fn seeded_root_before_its_value_file_is_synced_is_refused() {
    let seed = exact_store_web::native::runs::Seed::RootBeforeValues;
    // The host refuses a root naming a file not synced, before any cut is explored.
    let refusal = layout_cuts(seed, false).unwrap_err();
    assert!(refusal.contains("invalid data"), "{refusal}");
    println!("{refusal}");
}

#[test]
fn seeded_tail_counted_at_its_published_end_is_refused() {
    let seed = exact_store_web::native::runs::Seed::PublishedTails;
    let refusal = layout_cuts(seed, false).unwrap_err();
    assert!(refusal.contains("the first slice counted"), "{refusal}");
    println!("{refusal}");
}

#[test]
fn seeded_append_below_the_published_end_is_refused() {
    let seed = exact_store_web::native::runs::Seed::AppendBelowEnd;
    println!("{}", layout_cuts(seed, false).unwrap_err());
}

/// A publication that appends parts creates no file (LLP 1172.026.004.002.000 §2.6): over
/// the calls that append it and its root's (LLP 1172.026.004.002.003 §9), it makes one
/// barrier a run file it appended to, and its root call one for the slot and one for its
/// head, with no rename and no directory sync beyond a retirement's. A run file is made, at
/// its final name, by a call that appends nothing. Answers the publications seen and the
/// run files created.
fn publications(seed: exact_store_web::native::runs::Seed) -> Result<String, String> {
    let options = Options {
        freeze_bytes: 1,
        level_bytes: 200,
        level_ratio: std::num::NonZeroU64::new(2).unwrap(),
        ..Default::default()
    };
    let seal = 64 << 10;
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, options)
        .with_seed(seed)
        .with_seal(seal);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let slots = fs::metadata(host.active(root.path()).unwrap().join("0"))
        .unwrap()
        .ino();
    events(&h);
    let (mut runs, mut created, mut plain) = (BTreeSet::new(), 0, 0);
    // The run files the held publication has appended to, and their barriers so far.
    let (mut held, mut held_syncs) = (BTreeSet::new(), 0);
    for n in 1..=40u8 {
        put(&mut h, n, Durability::Strict);
        events(&h);
        loop {
            let roots = h.layout_counts().steps[2];
            let more = h.maintain().map_err(|e| format!("{e:?}"))?;
            let root_call = h.layout_counts().steps[2] > roots;
            let ops = events(&h);
            let (mut appended, mut renames, mut dirs, mut unlinks, mut syncs) =
                (BTreeSet::new(), 0, 0, 0, 0);
            let (mut slot, mut made) = (false, 0);
            for op in &ops {
                match op {
                    NativeOp::Create(id, to) if run_file(to) => {
                        runs.insert(*id);
                        (created, made) = (created + 1, made + 1);
                    }
                    NativeOp::Rename(..) => renames += 1,
                    NativeOp::Write(id, at, _) if runs.contains(id) && *at >= UNIT => {
                        appended.insert(*id);
                    }
                    NativeOp::Sync(id) => {
                        syncs += 1;
                        slot |= *id == slots;
                        held_syncs += usize::from(held.contains(id) || appended.contains(id));
                    }
                    NativeOp::Directory(_) => dirs += 1,
                    NativeOp::Unlink(_) => unlinks += 1,
                    _ => {}
                }
            }
            if !appended.is_empty() && (renames > 0 || dirs != unlinks) {
                return Err(format!(
                    "a call appending to {} run files made {renames} renames and {} directory syncs beyond its retirements",
                    appended.len(),
                    dirs - unlinks
                ));
            }
            // A staging makes run files and appends to none (LLP 1172.026.004.002.003 §10).
            if made > 0 && !appended.is_empty() {
                return Err(format!("a call appending to run files made {made} of them"));
            }
            held.extend(appended);
            if root_call && !held.is_empty() {
                plain += 1;
                // Each appended file, then the root and the root's first head.
                if held_syncs != held.len() || !slot || syncs != 2 {
                    return Err(format!(
                        "a publication appending to {} files made {held_syncs} barriers on them and {syncs} in its root call",
                        held.len(),
                    ));
                }
            }
            if root_call {
                (held, held_syncs) = (BTreeSet::new(), 0);
            }
            if !more {
                break;
            }
        }
    }
    let reading = format!(
        "{plain} publications appended parts and created no file; {created} run files staged"
    );
    if plain == 0 || created < 4 {
        return Err(format!("{reading}: too few"));
    }
    Ok(reading)
}

#[test]
fn a_publication_that_creates_no_file_renames_nothing() {
    let seed = exact_store_web::native::runs::Seed::None;
    println!("{}", publications(seed).unwrap());
}

#[test]
fn seeded_job_making_its_file_inline_is_refused() {
    let seed = exact_store_web::native::runs::Seed::FreshFile;
    let refusal = publications(seed).unwrap_err();
    assert!(refusal.contains("renames"), "{refusal}");
    println!("{refusal}");
}
