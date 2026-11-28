//! What the root carries in place of a manifest file (LLP 1172.026.004.002.003 §4, §15): a
//! store of header version 2 is refused at open with nothing written; no operation of a
//! creation, a freeze, a clean open, a recovery or maintenance names a manifest; and after
//! a cut at any operation of a freeze, no file the store makes takes a number below the
//! next file number of the root its open selected, a cut that returns a retired file's name
//! among them (§10).
use super::super::volume::own_name;
use super::readers_tests::{layout_host, window_tests::decode};
use super::*;

/// A store written by `main`'s code before the root carried the next file number: a
/// relaxed row, then a strict one, under header version 2 with its manifest file `m1`.
const VERSION_TWO: &str = include_str!("../../../tests/fixtures/format-2/version-2.txt");

/// Every file of a tree with its inode and bytes, and every directory, in order.
fn listing(root: &Path) -> (Vec<(PathBuf, u64, Vec<u8>)>, Vec<PathBuf>) {
    let mut t = Tree::take(root);
    t.files.sort();
    t.folders.sort();
    (t.files, t.folders)
}

/// The open of the version 2 store under `defect`: refused `UnsupportedFormat { version:
/// 2 }`, and the tree, names, inodes and bytes, as it was.
fn version_two(defect: Defect) -> Result<String, String> {
    let root = materialize(&decode(VERSION_TWO));
    let before = listing(root.path());
    let host = NativeDirectory::new(PARTITION, Default::default());
    host.medium.borrow_mut().defect = defect;
    let answer = host.open(root.path(), 2).map(drop);
    if listing(root.path()) != before {
        return Err(format!("the open answered {answer:?} and changed the tree"));
    }
    match answer {
        Err(Refusal::UnsupportedFormat { version: 2 }) => Ok(format!(
            "refused UnsupportedFormat {{ version: 2 }}; {} files unchanged",
            before.0.len()
        )),
        other => Err(format!("the open of a version 2 store answered {other:?}")),
    }
}

#[test]
fn a_store_of_version_two_is_refused_with_nothing_written() {
    println!("{}", version_two(Defect::None).unwrap());
    let seeded = version_two(Defect::VersionUnchecked).unwrap_err();
    assert!(seeded.contains("answered Err(CannotRecover"), "{seeded}");
    println!("seed VersionUnchecked: {seeded}");
}

/// Operations on a manifest's name over a creation, freezes and flushes to rest, a close
/// and a clean open, a kill and the recovering open, and maintenance after it, under
/// `defect`: none, or the first kind of operation named.
fn manifest_operations(defect: Defect) -> Result<String, String> {
    let host = layout_host();
    host.medium.borrow_mut().defect = defect;
    let root = tempfile::tempdir().unwrap();
    NativeDirectory::take_work();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let row = |n: u8| Batch::new([Operation::Put(vec![n], vec![n; 50])]).unwrap();
    for n in 1..=6 {
        h.commit(&row(n), Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
    }
    host.close(h).unwrap();
    let mut h = host.open(root.path(), 1).unwrap();
    h.commit(&row(7), Durability::Strict).unwrap();
    h.commit(&row(8), Durability::Relaxed).unwrap();
    drop(h);
    let mut h = host.open(root.path(), 1).unwrap();
    while h.maintain().unwrap() {}
    let work = NativeDirectory::take_work();
    let freezes = work.by[4].creates;
    let m = work.by[3];
    let named = [
        ("opened", m.opens),
        ("read", m.reads),
        ("asked the length of", m.lengths),
        ("made", m.creates),
        ("unlinked", m.unlinks),
    ];
    if let Some((what, n)) = named.iter().find(|(_, n)| *n != 0) {
        return Err(format!("the store {what} a manifest's name {n} times"));
    }
    if freezes < 6 {
        return Err(format!("{freezes} logs made: too few freezes"));
    }
    Ok(format!(
        "{freezes} logs made, {} run files made and {} files unlinked, no manifest",
        work.by[5].creates,
        work.by[4].unlinks + work.by[5].unlinks
    ))
}

#[test]
fn no_operation_names_a_manifest() {
    println!("{}", manifest_operations(Defect::None).unwrap());
    let seeded = manifest_operations(Defect::OpenReadsManifest).unwrap_err();
    assert!(
        seeded.starts_with("the store opened a manifest's name"),
        "{seeded}"
    );
    println!("seed OpenReadsManifest: {seeded}");
}

/// The file operations a handle's directory made since the last call.
fn events(h: &Handle) -> Vec<NativeOp> {
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    v.borrow().names.events.take()
}

/// The next file number of an image's selected root, above every file a root names.
fn next_of(image: &Image) -> Option<u32> {
    let (selector, files) = super::super::cuts_tests::selected(image)?;
    let s = read_selector(&selector).ok()?;
    Some(read_slots(files.get("0")?, s.store).ok()?.root.next)
}

/// From `image`, an open, a strict commit and maintenance to rest: the files it makes, or
/// the first below the selected root's next file number.
fn made_again(image: &Image, defect: Defect) -> Result<usize, String> {
    let Some(next) = next_of(image) else {
        return Ok(0);
    };
    let root = materialize(image);
    let host = layout_host();
    host.medium.borrow_mut().defect = defect;
    let mut h = host
        .open(root.path(), 1)
        .map_err(|e| format!("open refused: {e:?}"))?;
    let row = Batch::new([Operation::Put(vec![99], vec![9; 50])]).unwrap();
    h.commit(&row, Durability::Strict)
        .map_err(|e| format!("{e:?}"))?;
    while h.maintain().map_err(|e| format!("{e:?}"))? {}
    let mut made = 0;
    for op in events(&h) {
        let NativeOp::Create(_, path) = op else {
            continue;
        };
        let leaf = path.file_name().unwrap().to_string_lossy().into_owned();
        let Some(n) = leaf[1..].parse::<u32>().ok().filter(|_| own_name(&leaf)) else {
            continue;
        };
        made += 1;
        if n < next {
            return Err(format!(
                "made {leaf} below the selected root's next file number {next}"
            ));
        }
    }
    Ok(made)
}

/// Every image of every operation of a freeze, its flush, its spares and its retirement:
/// what the restarted store makes is numbered at or past the selected root's next file
/// number. Answers the images, those that hold a retired name an unlink left uncarried, and
/// the files made, or the first number made again.
fn freeze_cuts(defect: Defect) -> Result<String, String> {
    let host = layout_host();
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let row = |n: u8| Batch::new([Operation::Put(vec![n], vec![n; 50])]).unwrap();
    for n in 1..=2 {
        h.commit(&row(n), Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
    }
    let base = super::super::cuts_tests::Base::take(root.path().to_owned());
    events(&h);
    h.commit(&row(3), Durability::Strict).unwrap();
    while h.maintain().unwrap() {}
    let ops = events(&h);
    let logs = ops.iter().filter(|op| {
        matches!(op, NativeOp::Create(_, p) if p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('l')))
    });
    assert!(logs.count() >= 1, "the commit's maintenance freezes");
    let (mut images, mut made, mut m) = (0, 0, base.model());
    let mut returned = BTreeMap::<char, usize>::new();
    // Names unlinked that no directory sync has carried yet.
    let mut unlinked: Vec<String> = Vec::new();
    let mut each = |m: &NativeCut, unlinked: &[String]| {
        let mut error = None;
        m.images(root.path(), |image| {
            let back = unlinked
                .iter()
                .find(|n| image.keys().any(|k| k.ends_with(&**n)));
            if let Some(name) = back {
                *returned.entry(name.chars().nth(1).unwrap()).or_default() += 1;
            }
            if error.is_none() {
                images += 1;
                match made_again(&image, defect) {
                    Ok(n) => made += n,
                    Err(e) => error = Some(format!("{e}, on image {images}")),
                }
            }
        });
        error.map_or(Ok(()), Err)
    };
    for op in ops.iter().filter(|op| op.changes()) {
        each(&m, &unlinked)?;
        m.step(op);
        match op {
            NativeOp::Unlink(p) => {
                unlinked.push(format!("/{}", p.file_name().unwrap().to_string_lossy()))
            }
            NativeOp::Directory(_) => unlinked.clear(),
            _ => {}
        }
    }
    each(&m, &unlinked)?;
    if returned.len() < 2 {
        return Err(format!(
            "no image holds both a retired log's and a retired run file's name: {returned:?}"
        ));
    }
    Ok(format!(
        "{images} images, of them holding a retired name an unlink left uncarried {returned:?}; {made} files made after a restart"
    ))
}

#[test]
#[ignore = "every cut of a freeze, its flush and its spares, each image restarted, hourly"]
fn no_file_number_repeats_after_a_cut_at_any_operation_of_a_freeze() {
    println!("{}", freeze_cuts(Defect::None).unwrap());
    let seeded = freeze_cuts(Defect::NextFromListing).unwrap_err();
    assert!(
        seeded.contains("below the selected root's next file number"),
        "{seeded}"
    );
    println!("seed NextFromListing: {seeded}");
    let seeded = freeze_cuts(Defect::NextBelowRoot).unwrap_err();
    assert!(
        seeded.contains("below the selected root's next file number"),
        "{seeded}"
    );
    println!("seed NextBelowRoot: {seeded}");
}
