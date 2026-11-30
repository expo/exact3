//! The open's laws (LLP 1172.026.004.002.001 §7, slice 3), each run sound and under the
//! seeded defect it refuses: a second cut at every operation of an unclean open, the
//! epoch a returned open grants, a recovery that keeps nothing, a retry after an
//! uncertified recovery, the space a recovery needs, files no root names, and the units
//! a close keeps.
use super::clean_tests::{count, take};
use super::cuts_tests::Base;
use super::explore_tests::{all_rows, materialize, writer, Defect, Image, Rows, Tree};
use super::*;
use exact_store_api::Operation;
use exact_store_faults::NativeOp;
use std::os::unix::fs::MetadataExt;

fn put(key: u8, size: usize) -> Batch {
    Batch::new([Operation::Put(vec![key], vec![key; size])]).unwrap()
}
fn row(key: u8, size: usize) -> (Vec<u8>, Vec<u8>) {
    (vec![key], vec![key; size])
}
fn live(root: &Path, host: &NativeDirectory) -> PathBuf {
    let active = host.active(root).unwrap();
    let slots = fs::read(active.join("0")).unwrap();
    let store = read_selector(&fs::read(root.join("selector")).unwrap())
        .unwrap()
        .store;
    active.join(read_slots(&slots, store).unwrap().root.log_name(1))
}

/// A store whose writer was killed: two strict commits and a relaxed one past them.
fn killed(host: &NativeDirectory) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&put(1, 50), Durability::Strict).unwrap();
    h.commit(&put(2, 50), Durability::Strict).unwrap();
    h.commit(&put(3, 50), Durability::Relaxed).unwrap();
    drop(h);
    root
}

/// Every image the cut model gives at every operation of an unclean open: the writer
/// returns the acknowledged rows, and once the open returned, every row it returned.
/// Answers the images judged, or the first loss.
fn cuts_of_an_unclean_open(defect: Defect) -> Result<usize, String> {
    let host = NativeDirectory::new(7, Default::default());
    let root = killed(&host);
    let base = Base::take(root.path().to_owned());
    take(&host);
    host.medium.borrow_mut().defect = defect;
    let h = host.open(root.path(), 1).map_err(|e| format!("{e:?}"))?;
    let returned = all_rows(&h).unwrap();
    drop(h);
    let ops = take(&host);
    assert!(
        count(&ops).made >= 1,
        "the open is a recovery: {:?}",
        count(&ops)
    );
    let acknowledged = vec![row(1, 50), row(2, 50)];
    let mut m = base.model();
    let (mut images, mut error) = (0, None);
    let last = ops.len();
    for (i, op) in ops.iter().map(Some).chain([None]).enumerate() {
        m.images(&base.root, |image| {
            images += 1;
            if error.is_some() {
                return;
            }
            let need: &Rows = if i == last { &returned } else { &acknowledged };
            match writer(&image, 1).0 {
                Ok(rows) if need.iter().all(|r| rows.contains(r)) => {}
                other => {
                    error = Some(format!(
                        "a cut before operation {i} of {last} left {:?}",
                        other.map(|r| r.len())
                    ))
                }
            }
        });
        if let Some(e) = error.take() {
            return Err(e);
        }
        if let Some(op) = op {
            m.step(op);
        }
    }
    Ok(images)
}

/// O0 nothing overwritten and O1 unclean open: no cut inside an unclean open loses an
/// acknowledged row or a row the open returned. Refused: a recovery that rewrites the
/// kept records over the log it read, one that unlinks the replaced log before its root,
/// and one that writes its root over the anchor's slot.
#[test]
fn no_cut_inside_an_unclean_open_loses_a_row() {
    let images = cuts_of_an_unclean_open(Defect::None).unwrap();
    println!("{images} images of second cuts inside an unclean open");
    for seed in [
        Defect::RewriteInPlace,
        Defect::RetireEarly,
        Defect::RootOverAnchor,
    ] {
        let refused = cuts_of_an_unclean_open(seed).expect_err("the seed loses a row");
        println!("{seed:?}: {refused}");
    }
}

/// Every image of the operations of an open at epoch 2 of a clean store, taken once the
/// open returned, refuses an open at epoch 1.
fn epoch_cuts(defect: Defect) -> Result<usize, String> {
    let host = NativeDirectory::new(7, Default::default());
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&put(1, 50), Durability::Strict).unwrap();
    host.close(h).unwrap();
    let base = Base::take(root.path().to_owned());
    take(&host);
    host.medium.borrow_mut().defect = defect;
    drop(host.open(root.path(), 2).unwrap());
    let mut m = base.model();
    for op in take(&host) {
        m.step(&op);
    }
    let (mut images, mut error) = (0, None);
    m.images(&base.root, |image| {
        images += 1;
        let dir = materialize(&image);
        let answer = NativeDirectory::new(7, Default::default()).open(dir.path(), 1);
        if !matches!(answer, Err(Refusal::Superseded { .. })) && error.is_none() {
            error = Some(format!("a cut readmits epoch 1: {:?}", answer.map(drop)));
        }
    });
    error.map_or(Ok(images), Err)
}

/// O1 epoch: no cut readmits an epoch below one an open returned at. Refused: a
/// higher-epoch open that returns before its root and first head are synced.
#[test]
fn no_cut_readmits_an_epoch_below_a_returned_open() {
    let images = epoch_cuts(Defect::None).unwrap();
    let refused = epoch_cuts(Defect::UnsyncedCertification).expect_err("the seed readmits");
    println!("{images} images; UnsyncedCertification: {refused}");
}

/// An `open_next` writes the epoch it claims in its root before its first head. One that
/// fails at that head as a host failure has recorded the epoch: the store keeps every
/// row, refuses the epoch below it and gives the next writer the one above
/// (LLP 1172.026.004 §2, "What a refused open leaves").
#[test]
fn a_failed_open_next_may_leave_its_epoch_recorded() {
    let host = NativeDirectory::new(7, Default::default());
    let canonical = std::env::temp_dir().canonicalize().unwrap();
    let root = tempfile::tempdir_in(canonical).unwrap();
    let path = root.path().join("notes");
    let mut store = host.create(&path, 0, 1).unwrap();
    store.commit(&put(1, 50), Durability::Strict).unwrap();
    drop(store);
    let slots = host.active(&path).unwrap().join("0");
    let ino = fs::metadata(slots).unwrap().ino();
    let mut seen_root = false;
    *host.fault.borrow_mut() = Some(Box::new(move |op| match op {
        NativeOp::Write(i, at, _) if *i == ino && *at < 3 * UNIT => {
            seen_root = true;
            None
        }
        NativeOp::Write(i, at, _) if *i == ino && *at >= 3 * UNIT && seen_root => {
            Some(io::ErrorKind::Other)
        }
        _ => None,
    }));
    let failed = host.open_next(&path).map(drop);
    assert!(matches!(failed, Err(Refusal::HostFailure(_))), "{failed:?}");
    *host.fault.borrow_mut() = None;
    assert_eq!(
        host.open(&path, 1).map(drop),
        Err(Refusal::Superseded {
            requested: 1,
            recorded: 2
        })
    );
    let (next, epoch) = host.open_next(&path).unwrap();
    assert_eq!(epoch, 3);
    assert_eq!(all_rows(&next).unwrap(), [row(1, 50)]);
}

/// A store whose live log holds a dead session's torn bytes and no group: the open keeps
/// nothing; a strict commit, a kill and an open follow.
fn empty_recovery(defect: Defect) -> Result<(), String> {
    let host = NativeDirectory::new(7, Default::default());
    let root = tempfile::tempdir().unwrap();
    host.close(host.create(root.path(), 11, 1).unwrap())
        .unwrap();
    let log = live(root.path(), &host);
    let file = OpenOptions::new().write(true).open(&log).unwrap();
    file.write_all_at(&[0x5a; 100], UNIT as u64 + 8).unwrap();
    host.medium.borrow_mut().defect = defect;
    let mut h = host
        .open(root.path(), 1)
        .map_err(|e| format!("open: {e:?}"))?;
    h.commit(&put(1, 50), Durability::Strict)
        .map_err(|e| format!("commit: {e:?}"))?;
    drop(h);
    host.medium.borrow_mut().defect = Defect::None;
    let h = host
        .open(root.path(), 1)
        .map_err(|e| format!("reopen: {e:?}"))?;
    match all_rows(&h) {
        Ok(rows) if rows == [row(1, 50)] => Ok(()),
        other => Err(format!("rows {other:?}")),
    }
}

/// O1 empty recovery: a recovery that keeps nothing writes a header-only log, which a
/// strict commit, a kill and an open keep. Refused: one that writes a floor with no group.
#[test]
fn a_recovery_that_keeps_nothing_writes_a_header_only_log() {
    empty_recovery(Defect::None).unwrap();
    let refused = empty_recovery(Defect::EmptyFloor).expect_err("the seed is refused");
    println!("EmptyFloor: {refused}");
}

/// An unclean open failed at its new root's first head, then retried with `free` bytes.
fn retry(defect: Defect, free: u64) -> Result<Count, String> {
    let host = NativeDirectory::new(7, Default::default());
    let root = killed(&host);
    let slots = host.active(root.path()).unwrap().join("0");
    let ino = fs::metadata(&slots).unwrap().ino();
    // A reader in another process holds the log the recovery replaces.
    let replaced = fs::metadata(live(root.path(), &host)).unwrap().ino();
    host.medium.borrow_mut().pinned.push(replaced);
    let mut seen_root = false;
    *host.fault.borrow_mut() = Some(Box::new(move |op| match op {
        NativeOp::Write(i, at, _) if *i == ino && *at < 3 * UNIT => {
            seen_root = true;
            None
        }
        NativeOp::Write(i, at, _) if *i == ino && *at >= 3 * UNIT && seen_root => {
            Some(io::ErrorKind::Other)
        }
        _ => None,
    }));
    let first = host.open(root.path(), 1);
    assert!(first.is_err(), "the first open fails at its first head");
    *host.fault.borrow_mut() = None;
    take(&host);
    let mut m = host.medium.borrow_mut();
    (m.defect, m.free) = (defect, Some(free));
    drop(m);
    let h = host.open(root.path(), 1).map_err(|e| format!("{e:?}"))?;
    let rows = all_rows(&h).unwrap();
    assert!(rows.contains(&row(1, 50)) && rows.contains(&row(2, 50)));
    Ok(count(&take(&host)))
}

/// O1 second recovery: with a reader pinning the replaced log and room for no new log, a
/// retry after a written, uncertified recovery root certifies it and copies nothing.
/// Refused: a retry that recovers again.
#[test]
fn a_retry_after_an_uncertified_recovery_copies_nothing() {
    let free = 4 * UNIT as u64;
    let counts = retry(Defect::None, free).unwrap();
    assert_eq!((counts.made, counts.writes, counts.barriers), (0, 3, 2));
    let refused = retry(Defect::RecoverAgain, free).expect_err("the seed needs a log's room");
    println!("retry {counts:?}; RecoverAgain: {refused}");
}

/// An unclean store beside a 1 MiB file no root names, opened with a little room.
fn space(defect: Defect) -> Result<(), String> {
    let host = NativeDirectory::new(7, Default::default());
    let root = killed(&host);
    let leftover = host.active(root.path()).unwrap().join("l99");
    File::create(&leftover).unwrap().set_len(STEP).unwrap();
    let mut m = host.medium.borrow_mut();
    (m.defect, m.free) = (defect, Some(4 * UNIT as u64));
    drop(m);
    let h = host.open(root.path(), 1).map_err(|e| format!("{e:?}"))?;
    assert!(!leftover.exists());
    assert_eq!(all_rows(&h).unwrap().len(), 3);
    Ok(())
}

/// O1 space: the open removes what no root names before it allocates, so it needs no
/// more room than the store's own files. Refused: an open that allocates first.
#[test]
fn an_open_removes_what_no_root_names_before_it_allocates() {
    space(Defect::None).unwrap();
    let refused = space(Defect::AllocateBeforeRemove).expect_err("the seed runs out of room");
    println!("AllocateBeforeRemove: {refused}");
}

/// A clean store beside files no root names: what its open writes and what remains after
/// the session's first maintenance slice.
fn leftovers(defect: Defect) -> (Count, Vec<String>) {
    let host = NativeDirectory::new(7, Default::default());
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&put(1, 50), Durability::Strict).unwrap();
    host.close(h).unwrap();
    let active = host.active(root.path()).unwrap();
    for name in ["l99", "m99", "r99", "notes"] {
        fs::write(active.join(name), b"left").unwrap();
    }
    host.medium.borrow_mut().defect = defect;
    take(&host);
    let mut h = host.open(root.path(), 1).unwrap();
    let opened = count(&take(&host));
    h.maintain().unwrap();
    drop(h);
    let left = ["l99", "m99", "r99", "notes"]
        .into_iter()
        .filter(|n| active.join(n).exists())
        .map(String::from)
        .collect();
    (opened, left)
}

/// O1 leftovers: a clean open writes nothing beside files no root names, and the
/// session's first maintenance slice removes every one of the host's names among them and
/// no other name. A manifest's name, which no store of this version makes, is not the
/// host's: it stays, as `notes` does. Refused: a slice that does not list the directory.
#[test]
fn the_first_maintenance_slice_removes_what_no_root_names() {
    let (opened, left) = leftovers(Defect::None);
    assert_eq!((opened.writes, opened.barriers), (0, 0));
    assert_eq!(left, ["m99", "notes"]);
    let (_, kept) = leftovers(Defect::NoSweep);
    assert_eq!(kept.len(), 4, "the seed leaves them: {kept:?}");
    println!("NoSweep left {kept:?}");
}

/// A strict commit of `size` bytes, which owes a floor, then one of 20 bytes admitted
/// with no free space, then a close: the close's answer where the commit was admitted.
fn close_at_the_edge(size: usize, defect: Defect) -> Option<Result<(), Refusal>> {
    let host = NativeDirectory::new(7, Default::default());
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&put(1, size), Durability::Strict).unwrap();
    let mut m = host.medium.borrow_mut();
    (m.defect, m.free) = (defect, Some(0));
    drop(m);
    h.commit(&put(2, 20), Durability::Strict).ok()?;
    Some(host.close(h))
}

/// O4 reservations: a commit admitted with no free space leaves the two units its
/// close's floor needs. Refused: an admission that spends them, whose close then fails.
#[test]
fn a_close_has_the_units_admission_kept() {
    let sizes = (0..16).map(|i| 1_000_000 + i * UNIT);
    for size in sizes.clone() {
        assert!(!matches!(
            close_at_the_edge(size, Defect::None),
            Some(Err(_))
        ));
    }
    let failed = sizes
        .filter_map(|size| close_at_the_edge(size, Defect::SpendsKeptUnits))
        .find_map(Result::err)
        .expect("a seeded close fails after its first write");
    println!("SpendsKeptUnits: the close answered {failed:?}");
}

use super::clean_tests::Count;

/// A strict row, a relaxed row, then a strict commit whose barrier fails: what a reader in
/// another process reads of the store the stopped writer left.
fn reader_after_a_failed_barrier(defect: Defect) -> Result<usize, String> {
    let host = NativeDirectory::new(7, Default::default());
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&put(1, 50), Durability::Strict).unwrap();
    host.medium.borrow_mut().defect = defect;
    h.commit(&put(2, 50), Durability::Relaxed).unwrap();
    let ino = fs::metadata(live(root.path(), &host)).unwrap().ino();
    *host.fault.borrow_mut() = Some(Box::new(move |op| {
        matches!(op, NativeOp::Sync(i) if *i == ino).then_some(io::ErrorKind::Other)
    }));
    assert!(h.commit(&put(3, 50), Durability::Strict).is_err());
    drop(h);
    let image = super::explore_tests::Tree::take(root.path()).image();
    let (selector, files) = super::cuts_tests::selected(&image).unwrap();
    match exact_store_reader::read_native_synced(7, &selector, &files) {
        exact_store_reader::Outcome::Store(s) if s.rows == [row(1, 50)] => Ok(s.rows.len()),
        exact_store_reader::Outcome::Store(s) => Err(format!(
            "the reader returned {} rows, past the synced end",
            s.rows.len()
        )),
        other => Err(format!("{other:?}")),
    }
}

/// Heads: a reader in another process returns no row past the synced end its head gives.
/// Refused: a head that advertises the chain's end, which shows a row whose barrier failed.
#[test]
fn a_reader_returns_no_row_past_the_synced_end() {
    reader_after_a_failed_barrier(Defect::None).unwrap();
    let refused = reader_after_a_failed_barrier(Defect::HeadAtChainEnd)
        .expect_err("the seeded head shows the row");
    println!("HeadAtChainEnd: {refused}");
}

/// The generation of the newest valid root with a valid head under it: the anchor.
fn anchored(image: &Image) -> Option<u64> {
    let (selector, files) = super::cuts_tests::selected(image)?;
    let store = read_selector(&selector).ok()?.store;
    let s = read_slots(files.get("0")?, store).ok()?;
    let under = |g: u64| s.heads.iter().flatten().any(|h| h.root == g);
    s.roots
        .iter()
        .flatten()
        .map(|r| r.generation)
        .filter(|&g| under(g))
        .max()
}

/// An open at `epoch`, in a fresh process, of the store `image` holds, killed at its
/// first sync of the slots file: the images a cut then leaves, each once.
fn killed_open(image: &Image, epoch: Epoch, defect: Defect, out: &mut Vec<Image>) {
    let dir = materialize(image);
    let host = NativeDirectory::new(7, Default::default());
    let base = Base::take(dir.path().to_owned());
    let ino = fs::metadata(host.active(dir.path()).unwrap().join("0"))
        .unwrap()
        .ino();
    host.medium.borrow_mut().defect = defect;
    let slots = move |op: &NativeOp| matches!(op, NativeOp::Sync(i) if *i == ino);
    *host.fault.borrow_mut() = Some(Box::new(move |op| {
        slots(op).then_some(io::ErrorKind::Other)
    }));
    drop(host.open(dir.path(), epoch));
    let mut ops = take(&host);
    // The failed sync is not stepped: what it was given may or may not have landed.
    ops.truncate(ops.iter().position(slots).unwrap_or(ops.len()));
    let mut m = base.model();
    for op in &ops {
        m.step(op);
    }
    m.images(&base.root, |cut| {
        if !out.contains(&cut) {
            out.push(cut);
        }
    });
}

/// Three opens at raised epochs, each killed before its root's sync and cut: every image
/// keeps an anchor at least as new as the closed store's, and the committed row.
fn anchor_through_killed_opens(defect: Defect) -> Result<usize, String> {
    let host = NativeDirectory::new(7, Default::default());
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&put(1, 50), Durability::Strict).unwrap();
    host.close(h).unwrap();
    let first = Tree::take(root.path()).image();
    let floor = anchored(&first).unwrap();
    let (mut level, mut judged) = (vec![first], 0);
    for epoch in 2..5 {
        let mut next = Vec::new();
        for image in &level {
            killed_open(image, epoch, defect, &mut next);
        }
        for cut in &next {
            judged += 1;
            match anchored(cut) {
                Some(g) if g >= floor => {}
                other => {
                    return Err(format!(
                        "open {} of 3, killed before its root's sync, left the anchor at {other:?}, below {floor}",
                        epoch - 1
                    ))
                }
            }
        }
        level = next;
    }
    for image in &level {
        match writer(image, 1).0 {
            Ok(rows) if rows.contains(&row(1, 50)) => {}
            other => return Err(format!("the cut store answered {other:?}")),
        }
    }
    Ok(judged)
}

/// A certification, then two strict commits whose heads a cut may lose: every image keeps
/// an anchor at least as new as the certified root.
fn anchor_through_lost_heads(defect: Defect) -> Result<usize, String> {
    let host = NativeDirectory::new(7, Default::default());
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&put(1, 50), Durability::Strict).unwrap();
    host.close(h).unwrap();
    let mut h = host.open(root.path(), 2).unwrap();
    let floor = anchored(&Tree::take(root.path()).image()).unwrap();
    let base = Base::take(root.path().to_owned());
    take(&host);
    host.medium.borrow_mut().defect = defect;
    h.commit(&put(2, 50), Durability::Strict).unwrap();
    h.commit(&put(3, 50), Durability::Strict).unwrap();
    drop(h);
    let (mut m, mut judged, mut error) = (base.model(), 0, None);
    for op in take(&host).iter().map(Some).chain([None]) {
        m.images(&base.root, |image| {
            judged += 1;
            let g = anchored(&image);
            if !g.is_some_and(|g| g >= floor) && error.is_none() {
                error = Some(format!(
                    "a cut after the certification left the anchor at {g:?}, below {floor}"
                ));
            }
        });
        if let Some(e) = error.take() {
            return Err(e);
        }
        if let Some(op) = op {
            m.step(op);
        }
    }
    Ok(judged)
}

/// O0 the anchor: three opens killed before their root's sync and a cut, and two strict
/// commits whose heads are lost to a cut after a certification, never leave the store
/// without its anchor. Refused: a root written to the slot holding neither of the two
/// newest roots, and a head written over the anchor's first head.
#[test]
fn no_cut_leaves_the_store_without_its_anchor() {
    let opens = anchor_through_killed_opens(Defect::None).unwrap();
    let heads = anchor_through_lost_heads(Defect::None).unwrap();
    println!("{opens} images of killed opens, {heads} after a certification");
    let refused = anchor_through_killed_opens(Defect::NeitherNewest).expect_err("loses it");
    println!("NeitherNewest: {refused}");
    let refused = anchor_through_lost_heads(Defect::HeadOverFirst).expect_err("loses it");
    println!("HeadOverFirst: {refused}");
}

/// A killed store whose recovery wrote its first head and failed that head's sync; a
/// reopen in the same boot and a strict commit; a cut; two certifications, each killed
/// before its sync and cut: a reader in another process keeps every row the reopen
/// returned, and the writer the commit.
fn first_head_newest(defect: Defect) -> Result<usize, String> {
    let host = NativeDirectory::new(7, Default::default());
    let root = killed(&host);
    let base = Base::take(root.path().to_owned());
    take(&host);
    let ino = fs::metadata(host.active(root.path()).unwrap().join("0"))
        .unwrap()
        .ino();
    let mut head = false;
    *host.fault.borrow_mut() = Some(Box::new(move |op| match op {
        NativeOp::Write(i, at, _) if *i == ino && *at >= 3 * UNIT => {
            head = true;
            None
        }
        NativeOp::Sync(i) if *i == ino && head => Some(io::ErrorKind::Other),
        _ => None,
    }));
    assert!(host.open(root.path(), 1).is_err(), "the head's sync fails");
    let mut ops = take(&host);
    let failed = ops
        .iter()
        .rposition(|op| matches!(op, NativeOp::Sync(i) if *i == ino));
    ops.remove(failed.unwrap());
    host.medium.borrow_mut().defect = defect;
    let mut h = host.open(root.path(), 1).map_err(|e| format!("{e:?}"))?;
    let returned = all_rows(&h).unwrap();
    h.commit(&put(9, 50), Durability::Strict).unwrap();
    drop(h);
    ops.extend(take(&host));
    let mut m = base.model();
    for op in &ops {
        m.step(op);
    }
    let mut level = Vec::new();
    m.images(&base.root, |cut| level.push(cut));
    // A reader in another process, reading to the ends the heads give, keeps what the
    // reopen returned.
    for image in &level {
        let (selector, files) = super::cuts_tests::selected(image).unwrap();
        match exact_store_reader::read_native_synced(7, &selector, &files) {
            exact_store_reader::Outcome::Store(s)
                if returned.iter().all(|r| s.rows.contains(r)) => {}
            exact_store_reader::Outcome::Store(s) => {
                return Err(format!(
                    "a reader after the cut returned {} of the {} rows the reopen returned",
                    s.rows.len(),
                    returned.len()
                ))
            }
            other => return Err(format!("a reader after the cut answered {other:?}")),
        }
    }
    let mut judged = level.len();
    for _ in 0..2 {
        let mut next = Vec::new();
        for image in &level {
            killed_open(image, 1, Defect::None, &mut next);
        }
        judged += next.len();
        level = next;
    }
    for image in &level {
        match writer(image, 1).0 {
            Ok(rows) if rows.contains(&row(9, 50)) => {}
            other => {
                return Err(format!(
                    "after two killed certifications the store answered {:?}",
                    other.map(|r| r.len())
                ))
            }
        }
    }
    Ok(judged)
}

/// O1 first head newest: a writer killed between a first head and its sync, a reopen in
/// the same boot that acknowledges a commit, a cut, two killed certifications and a cut
/// lose nothing. Refused: an open that rests on the first head unsynced, whose cut leaves
/// the recovered log named by no head, so a reader in another process reads none of it.
#[test]
fn an_open_never_rests_on_an_unsynced_first_head() {
    let judged = first_head_newest(Defect::None).unwrap();
    println!("{judged} images");
    let refused = first_head_newest(Defect::RestsOnFirstHead).expect_err("loses the commit");
    println!("RestsOnFirstHead: {refused}");
}

/// A clean store; an open at epoch 2 whose root's sync fails and drops it; a reopen at
/// epoch 2 in the same boot and a strict commit: every image a cut then leaves refuses
/// epoch 1 and keeps both rows.
fn over_a_dropped_root(defect: Defect) -> Result<usize, String> {
    let host = NativeDirectory::new(7, Default::default());
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&put(1, 50), Durability::Strict).unwrap();
    host.close(h).unwrap();
    let base = Base::take(root.path().to_owned());
    take(&host);
    let ino = fs::metadata(host.active(root.path()).unwrap().join("0"))
        .unwrap()
        .ino();
    let slots = move |op: &NativeOp| matches!(op, NativeOp::Sync(i) if *i == ino);
    *host.fault.borrow_mut() = Some(Box::new(move |op| {
        slots(op).then_some(io::ErrorKind::Other)
    }));
    assert!(host.open(root.path(), 2).is_err(), "the root's sync fails");
    let mut m = base.model();
    for op in take(&host).iter().filter(|op| !slots(op)) {
        m.step(op);
    }
    m.lose(ino);
    host.medium.borrow_mut().defect = defect;
    let mut h = host.open(root.path(), 2).map_err(|e| format!("{e:?}"))?;
    h.commit(&put(2, 50), Durability::Strict).unwrap();
    drop(h);
    for op in take(&host) {
        m.step(&op);
    }
    let (mut judged, mut error) = (0, None);
    m.images(&base.root, |image| {
        judged += 1;
        let dir = materialize(&image);
        let below = NativeDirectory::new(7, Default::default()).open(dir.path(), 1);
        if !matches!(below, Err(Refusal::Superseded { .. })) && error.is_none() {
            error = Some(format!("a cut readmits epoch 1: {:?}", below.map(drop)));
        }
        let rows = writer(&image, 2).0;
        if !rows.as_ref().is_ok_and(|r| r.contains(&row(2, 50))) && error.is_none() {
            error = Some(format!("a cut left {:?}", rows.map(|r| r.len())));
        }
    });
    error.map_or(Ok(judged), Err)
}

/// O1 clean open: an open over a root whose sync failed is not clean, though the newer
/// head names the live log at its end; it certifies. Refused: a clean test that takes a
/// head under any root, which opens over the dropped root and loses its epoch at the cut.
#[test]
fn an_open_over_a_root_with_no_head_is_not_clean() {
    let judged = over_a_dropped_root(Defect::None).unwrap();
    let refused = over_a_dropped_root(Defect::AnyRootsHead).expect_err("the seed is refused");
    println!("{judged} images; AnyRootsHead: {refused}");
}

#[path = "next_tests.rs"]
mod next_tests;
