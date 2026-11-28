//! The cut model at every operation of a staging and of a staged spare's first use (LLP
//! 1172.026.004.002.003 §10 and §14, C7). Each image is read by the independent reader and
//! opened by the writer, whose maintenance runs to rest, its first slice's sweep included,
//! before it reads every row; the reader then reads the image the session left. No image
//! may be refused, lose an acknowledged row, or name a file missing or with a torn header;
//! and after the session no number names two files and every file is named by the root or
//! was made by the session.
use super::cuts_tests::{run_file, selected, Base};
use super::explore_tests::{digest, materialize, Defect};
use super::*;
use exact_store_api::Operation;
use exact_store_faults::NativeOp;
use exact_store_reader::{read_native, Outcome};
use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;

/// Commit `n`'s key and value: every odd commit's value 4 KiB, which a flush keeps apart in
/// a value file, so all four streams take spares.
fn row(n: usize) -> (Vec<u8>, Vec<u8>) {
    (
        vec![n as u8],
        vec![n as u8; if n % 2 == 1 { 4096 } else { 50 }],
    )
}

/// The history's strict commits.
const COMMITS: usize = 12;

fn rows(n: usize) -> Vec<(Vec<u8>, Vec<u8>)> {
    (1..=n).map(row).collect()
}

fn events(h: &Handle) -> Vec<NativeOp> {
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    v.borrow().names.events.take()
}

fn scan(h: &Handle) -> Result<Vec<(Vec<u8>, Vec<u8>)>, String> {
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
    .map_err(|e| format!("the writer's scan refused: {e:?}"))?;
    Ok(actual)
}

/// The independent reader's last commit on `image`, its rows checked against the history.
fn read(image: &BTreeMap<String, Vec<u8>>) -> Result<usize, String> {
    let (selector, files) = selected(image).ok_or("the selector was lost")?;
    let Outcome::Store(s) = read_native(7, &selector, &files) else {
        return Err(format!(
            "the independent reader refused: {:?}",
            read_native(7, &selector, &files)
        ));
    };
    let n = s.last_commit as usize;
    if s.rows != rows(n) {
        return Err(format!(
            "the independent reader found other rows through commit {n}"
        ));
    }
    Ok(n)
}

/// An operation as a refusal names it: a write by its file, offset and length.
fn shown(op: &NativeOp) -> String {
    match op {
        NativeOp::Write(id, at, b) => format!("write of {} B at {at} to inode {id}", b.len()),
        op => format!("{op:?}"),
    }
}

/// A digest of `image` without the run files that hold no more than their header unit,
/// which no root names, and the count of those files.
fn named(image: &BTreeMap<String, Vec<u8>>) -> (u64, usize) {
    let unnamed = |(name, bytes): &(&String, &Vec<u8>)| {
        run_file(Path::new(name.as_str())) && bytes.len() <= UNIT
    };
    let count = image.iter().filter(|e| unnamed(e)).count();
    let kept = image.iter().filter(|e| !unnamed(e));
    let kept: BTreeMap<_, _> = kept.map(|(k, v)| (k.clone(), v.clone())).collect();
    (digest(&kept), count)
}

/// The writer on `image` under `defect`: open, maintenance to rest, every row read; then
/// the store's directory and, by the independent reader, the image the session left.
fn reopen(image: &BTreeMap<String, Vec<u8>>, n: usize, defect: Defect) -> Result<(), String> {
    let root = materialize(image);
    let host = NativeDirectory::new(7, Default::default());
    host.medium.borrow_mut().defect = defect;
    let mut h = (host.open(root.path(), 1)).map_err(|e| format!("the writer refused: {e:?}"))?;
    while h
        .maintain()
        .map_err(|e| format!("the writer's slice refused: {e:?}"))?
    {}
    if scan(&h)? != rows(n) {
        return Err(format!(
            "the writer did not read the rows through commit {n}"
        ));
    }
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    let (named, made): (BTreeSet<u32>, BTreeMap<PathBuf, u32>) = {
        let v = v.borrow();
        let named = v.layout.files.iter().map(|f| f.number).collect();
        let made = (v.files.iter())
            .map(|(n, e)| (e.path.clone(), *n))
            .collect();
        (named, made)
    };
    let header = exact_store_web::native::RUN_HEADER as u64;
    let layout = v.borrow().layout.files.clone();
    if let Some(f) = layout.iter().find(|f| f.end <= header) {
        return Err(format!(
            "a root names r{}, which holds nothing past its header",
            f.number
        ));
    }
    let (mut numbers, mut staged) = (BTreeMap::new(), 0);
    let active = host.active(root.path()).unwrap();
    for e in fs::read_dir(&active).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        // A log or a run file; the slots and the manifests are numbered apart.
        let number = name
            .strip_prefix(['l', 'r'])
            .and_then(|n| n.parse::<u32>().ok());
        let Some(number) = number else {
            continue;
        };
        if let Some(other) = numbers.insert(number, name.clone()) {
            return Err(format!("{other} and {name} share file number {number}"));
        }
        match made.get(&path) {
            None => return Err(format!("the session left {name}, which no root names")),
            Some(_) if run_file(&path) && !named.contains(&number) => staged += 1,
            _ => {}
        }
    }
    // At rest each of the four streams holds one or two staged spares.
    if !(4..=8).contains(&staged) {
        return Err(format!("at rest the session holds {staged} staged spares"));
    }
    drop(h);
    let after = Base::take(root.path().to_owned());
    let image: BTreeMap<String, Vec<u8>> = (after.files.into_iter())
        .map(|(path, _, bytes)| {
            let name = path.strip_prefix(root.path()).unwrap();
            (name.to_str().unwrap().to_owned(), bytes)
        })
        .collect();
    match read(&image)? {
        m if m == n => Ok(()),
        m => Err(format!(
            "after the session the reader found commit {m}, not {n}"
        )),
    }
}

/// `COMMITS` strict commits under a 32 KiB seal, each followed by maintenance to rest;
/// every image before and after each operation of a staging and of a staged spare's first
/// use is judged: read by the independent reader once for each distinct image of the files
/// a root can name, and opened by the writer once for each of those and each count of
/// unnamed files beside them. The model gives every subset of a staging's pending names
/// with every subset of its unsynced headers, 65,536 images at a directory sync naming
/// eight, alike but for files no root names. `defect` seeds the host. Answers the images
/// explored and the calls.
fn explore(defect: Defect) -> Result<String, String> {
    let options = Options {
        freeze_bytes: 1,
        level_bytes: 200,
        level_ratio: std::num::NonZeroU64::new(2).unwrap(),
        ..Default::default()
    };
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, options).with_seal(32 << 10);
    host.medium.borrow_mut().defect = defect;
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let slots = fs::metadata(host.active(root.path()).unwrap().join("0"))
        .unwrap()
        .ino();
    let (mut runs, mut synced) = (BTreeSet::new(), BTreeSet::new());
    let (mut images, mut seen, mut stagings, mut first_uses) = (0, BTreeSet::new(), 0, 0);
    let (mut read_once, mut later) = (BTreeMap::new(), false);
    let started = std::time::Instant::now();
    events(&h);
    for n in 1..=COMMITS {
        let base = Base::take(root.path().to_owned());
        let (key, value) = row(n);
        let batch = Batch::new([Operation::Put(key, value)]).unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().map_err(|e| format!("commit {n}: {e:?}"))? {}
        let ops: Vec<NativeOp> = events(&h).into_iter().filter(|op| op.changes()).collect();
        // The operations judged: a staging's, from its first file made through its
        // directory sync; and a first use's, from the first append to a staged file never
        // synced through the head its publication syncs after the root.
        let mut window = vec![false; ops.len()];
        let (mut staging, mut using) = (false, None::<u32>);
        for (at, op) in ops.iter().enumerate() {
            match op {
                NativeOp::Create(id, path) if run_file(path) => {
                    // The session's first staging, eight files at once, is judged by the
                    // later ones, which make at most five.
                    stagings += u64::from(later && !staging);
                    staging |= later;
                    runs.insert(*id);
                }
                NativeOp::Write(id, to, _)
                    if *to >= UNIT && runs.contains(id) && !synced.contains(id) =>
                {
                    using.get_or_insert(0);
                }
                NativeOp::Sync(id) if runs.contains(id) && synced.insert(*id) => {
                    first_uses += 1;
                }
                _ => {}
            }
            window[at] = staging || using.is_some();
            match op {
                NativeOp::Directory(_) => {
                    staging = false;
                    later = !runs.is_empty();
                }
                NativeOp::Sync(id) if *id == slots => {
                    using = using.map(|syncs| syncs + 1).filter(|&syncs| syncs < 2);
                }
                _ => {}
            }
        }
        let mut m = base.model();
        for (at, op) in ops.iter().enumerate() {
            // The image before each judged operation, and after the last of a window.
            let judged = window[at] || (at > 0 && window[at - 1]);
            let mut error = None;
            let mut k = 0;
            if judged {
                m.images(root.path(), |image| {
                    k += 1;
                    if error.is_some() {
                        return;
                    }
                    images += 1;
                    let (named, unnamed) = named(&image);
                    let answer = read_once.entry(named).or_insert_with(|| read(&image));
                    let judged = answer.clone().and_then(|m| match m {
                        m if m + 1 < n || m > n => Err(format!("the reader found commit {m}")),
                        m if seen.insert((named, unnamed)) => reopen(&image, m, defect),
                        _ => Ok(()),
                    });
                    error = judged.err();
                });
            }
            if let Some(error) = error {
                return Err(format!(
                    "commit {n}, operation {at} ({}), image {k}: {error}",
                    shown(op)
                ));
            }
            m.step(op);
        }
    }
    let reading = format!(
        "{images} images, {} opened; {stagings} calls staged, {first_uses} staged spares first used; {:?}",
        seen.len(),
        started.elapsed()
    );
    if stagings < 2 || first_uses < 8 {
        return Err(format!("{reading}: too few stagings or first uses"));
    }
    Ok(reading)
}

/// A staged spare left as an empty directory at its name, as the image mutator damages
/// one: the next session's sweep removes it as it removes the file, and the writer opens,
/// stages again at that number and reads every row, as the independent reader does.
#[test]
fn a_staged_name_made_a_directory_is_swept() {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default()).with_seal(32 << 10);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    for n in 1..=4 {
        let (key, value) = row(n);
        let batch = Batch::new([Operation::Put(key, value)]).unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
    }
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    let named: BTreeSet<u32> = v.borrow().layout.files.iter().map(|f| f.number).collect();
    let staged = (v.borrow().files.iter())
        .find(|(n, e)| run_file(&e.path) && !named.contains(n))
        .map(|(_, e)| e.path.clone())
        .expect("a staged spare");
    drop(h);
    fs::remove_file(&staged).unwrap();
    fs::create_dir(&staged).unwrap();
    let mut h = host.open(root.path(), 1).unwrap();
    while h.maintain().unwrap() {}
    assert_eq!(scan(&h).unwrap(), rows(4));
    assert!(
        !staged.is_dir(),
        "{} is still a directory",
        staged.display()
    );
}

#[test]
#[ignore = "every image of every staging and first use, hourly"]
fn every_cut_of_a_staging_and_a_first_use_keeps_each_acknowledged_row() {
    println!("{}", explore(Defect::None).unwrap());
}

/// Runs `defect` and answers the explorer's refusal, which names the image.
fn refused(defect: Defect) -> String {
    let refusal = explore(defect).expect_err("the seed was not refused");
    println!("{defect:?}: {refusal}");
    refusal
}

#[test]
#[ignore = "every image of every staging and first use, hourly"]
fn seeded_first_use_published_without_the_spares_sync_is_refused() {
    let refusal = refused(Defect::FirstUseUnsynced);
    assert!(refusal.contains("independent reader refused"), "{refusal}");
}

#[test]
#[ignore = "every image of every staging and first use, hourly"]
fn seeded_sweep_removing_a_spare_the_newest_root_named_is_refused() {
    let refusal = refused(Defect::SweepBehind);
    assert!(refusal.contains("image"), "{refusal}");
}

#[test]
#[ignore = "every image of every staging and first use, hourly"]
fn seeded_number_reused_while_a_returned_name_exists_is_refused() {
    let refusal = refused(Defect::SweepNothing);
    let law = ["share file number", "which no root names"];
    assert!(law.iter().any(|l| refusal.contains(l)), "{refusal}");
}

/// Strict commits on `host`, each run to rest, under a staging that skips its directory
/// sync: answers the refusal, after a session on the same directory without the seed reads
/// every acknowledged row and its own staging covers the names.
fn unsynced_staging(host: NativeDirectory) -> String {
    let root = tempfile::tempdir().unwrap();
    host.medium.borrow_mut().defect = Defect::StagingUnsynced;
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let mut acknowledged = 0;
    let refusal = (1..=400).find_map(|n| {
        let (key, value) = row(n);
        let batch = Batch::new([Operation::Put(key, value)]).unwrap();
        if let Err(e) = h.commit(&batch, Durability::Strict) {
            return Some(format!("commit {n}: {e:?}"));
        }
        acknowledged = n;
        loop {
            match h.maintain() {
                Ok(true) => {}
                Ok(false) => return None,
                Err(e) => return Some(format!("commit {n}: {e:?}")),
            }
        }
    });
    let refusal = refusal.expect("the seeded staging was not refused");
    drop(h);
    host.medium.borrow_mut().defect = Defect::None;
    let mut h = host.open(root.path(), 1).unwrap();
    while h.maintain().unwrap() {}
    assert_eq!(scan(&h).unwrap(), rows(acknowledged), "{refusal}");
    refusal
}

/// A root never names a file whose name no directory sync has covered, held by the volume:
/// a staging that skips its directory sync is refused at the first publication that would
/// name one of its files, before the root is written, by a message naming the file, on the
/// explorer's history, on a store grown past the run-file slot and on a store of default
/// levels and seal.
#[test]
fn seeded_staging_without_its_directory_sync_is_refused_by_the_volume() {
    let options = Options {
        freeze_bytes: 1,
        level_bytes: 200,
        level_ratio: std::num::NonZeroU64::new(2).unwrap(),
        ..Default::default()
    };
    let hosts = [
        NativeDirectory::new(7, options).with_seal(32 << 10),
        super::list_tests::host(exact_store_web::native::runs::Seed::None),
        NativeDirectory::new(
            7,
            Options {
                freeze_bytes: 1,
                ..Default::default()
            },
        ),
    ];
    for host in hosts {
        let refusal = unsynced_staging(host);
        println!("{refusal}");
        let (before, _) = (refusal.split_once(" is named by no directory sync"))
            .unwrap_or_else(|| panic!("{refusal}"));
        let file = before.rsplit(['(', ' ', '"']).next().unwrap_or_default();
        let number = file.strip_prefix('r').and_then(|n| n.parse::<u32>().ok());
        assert!(number.is_some(), "the refusal names no file: {refusal}");
    }
}

/// A staged spare holds no descriptor until its first use (LLP 1172.026.004.002.001 §5):
/// a staging leaves every file it staged closed, and the first use opens it by name and
/// checks it is the file the staging made, so a name replaced between the two is refused
/// as the cap's reopen refuses one. Answers what it saw.
fn staged_descriptors(defect: Defect) -> Result<String, String> {
    let root = tempfile::tempdir().unwrap();
    let options = Options {
        freeze_bytes: 1,
        ..Default::default()
    };
    let host = NativeDirectory::new(7, options).with_seal(32 << 10);
    host.medium.borrow_mut().defect = defect;
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let (key, value) = row(1);
    let batch = Batch::new([Operation::Put(key, value)]).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    while h.staged_spares()[0][0].is_none() {
        h.maintain()
            .map_err(|e| format!("before the staging: {e:?}"))?;
    }
    let staged: Vec<u32> = h.staged_spares().into_iter().flatten().flatten().collect();
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    let held: Vec<u32> = (staged.iter().copied())
        .filter(|n| v.borrow().files.get(n).is_some_and(|e| e.file.is_open()))
        .collect();
    if !held.is_empty() {
        return Err(format!(
            "staged spares {held:?} of {staged:?} hold descriptors"
        ));
    }
    // Every staged name, now another empty file, made while the staged one exists so the
    // two cannot share an inode.
    for n in &staged {
        let path = v.borrow().files.get(n).map(|e| e.path.clone()).unwrap();
        let other = path.with_extension("other");
        fs::write(&other, b"").unwrap();
        fs::rename(&other, &path).unwrap();
    }
    let refused = loop {
        match h.maintain() {
            Ok(true) => {}
            Ok(false) => {
                let c = h.layout_counts();
                return Err(format!(
                    "no replaced spare of {staged:?} was used: {} first uses, {:?} steps, {:?}",
                    c.first_uses,
                    c.steps,
                    h.staged_spares()
                ));
            }
            Err(e) => break format!("{e:?}"),
        }
    };
    if !refused.starts_with("CannotRecover") {
        return Err(format!("a replaced spare's first use answered {refused}"));
    }
    Ok(format!(
        "{} staged spares, none holding a descriptor; each replaced, the first use: {refused}",
        staged.len()
    ))
}

#[test]
fn a_staged_spare_holds_no_descriptor_until_its_first_use() {
    println!("{}", staged_descriptors(Defect::None).unwrap());
    let refusal = staged_descriptors(Defect::StagedHeld).unwrap_err();
    assert!(refusal.contains("hold descriptors"), "{refusal}");
    println!("seed StagedHeld: {refusal}");
}
