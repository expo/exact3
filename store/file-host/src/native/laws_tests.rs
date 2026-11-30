//! The laws of native format 2's bytes the host keeps (LLP 1172.026.004.002.001 §7), each
//! with the seeded defect it refuses: one barrier a strict commit, heads that name only
//! what a barrier covered, roots and heads never written over the anchor's, damage a later
//! barrier witnesses refused, and another store's files never read as this one's.
use super::cuts_tests::{selected, Base};
use super::explore_tests::Defect;
use super::*;
use exact_store_api::Operation;
use exact_store_faults::NativeOp;
use exact_store_reader::{native_head, native_log_end, read_native, Outcome};
use exact_store_web::native::{read_slots, replay};

fn batch(n: u8, size: usize) -> Batch {
    Batch::new([Operation::Put(vec![n], vec![n; size])]).unwrap()
}
fn take(host: &NativeDirectory) -> Vec<NativeOp> {
    std::mem::take(&mut *host.events.borrow_mut())
}
fn syncs(ops: &[NativeOp]) -> usize {
    ops.iter()
        .filter(|op| matches!(op, NativeOp::Sync(_)))
        .count()
}

/// The barriers of a strict commit of 1,000 bytes, of 80,000, and of 1,000 with the floor
/// the larger one owes.
fn commit_barriers(defect: Defect) -> [usize; 3] {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(root.path(), 11, 1).unwrap();
    host.medium.borrow_mut().defect = defect;
    take(&host);
    let mut out = [0; 3];
    for (i, size) in [1_000, 80_000, 1_000].into_iter().enumerate() {
        h.commit(&batch(i as u8 + 1, size), Durability::Strict)
            .unwrap();
        out[i] = syncs(&take(&host));
    }
    out
}

/// O4: a strict commit at most and above 64 KiB issues one barrier, and one after a group
/// that owes a floor writes no floor first.
#[test]
fn a_strict_commit_issues_one_barrier() {
    assert_eq!(commit_barriers(Defect::None), [1, 1, 1]);
    let seeded = commit_barriers(Defect::FloorFirst);
    assert_eq!(seeded[2], 2, "the seed must write the owed floor first");
    println!("seed: a commit that writes the owed floor first issued {seeded:?} barriers");
}

/// Every image a cut of `ops` leaves: the newer valid head names, for each log, an end the
/// log's chain reaches.
fn heads_within_chains(base: &Base, ops: &[NativeOp]) -> Result<usize, String> {
    let mut m = base.model();
    let (mut images, mut error) = (0, None);
    for op in ops.iter().map(Some).chain([None]) {
        m.images(&base.root, |image| {
            images += 1;
            let Some((selector, files)) = selected(&image) else {
                return;
            };
            let store = read_selector(&selector).unwrap().store;
            let Some(head) = files.get("0").and_then(|b| native_head(&selector, b)) else {
                return;
            };
            for i in (0..2).filter(|&i| head.logs[i] != 0) {
                let (n, id) = (head.files[i], head.identities[i]);
                let from = (0..2)
                    .filter(|&j| head.files[j] == n && head.logs[j] != 0)
                    .map(|j| head.frames[j] as usize)
                    .min()
                    .unwrap_or(UNIT);
                // A frozen segment's file apart is read to the end its root names.
                if i == 0 && n != head.files[1] {
                    continue;
                }
                let Some(log) = files
                    .get(&format!("l{n}"))
                    .or_else(|| files.get(&format!("l{n}-{id:016x}")))
                else {
                    continue;
                };
                let ids = exact_store_web::native::Ids {
                    store,
                    file: id,
                    session: 0,
                };
                // Both decoders find the same end and the same zero tail past it.
                let reader = native_log_end(store.to_le_bytes(), id, from, log).ok();
                let writer = replay(log, &ids, from, None).ok();
                if writer.as_ref().map(|r| (r.end, r.zero)) != reader && error.is_none() {
                    error = Some(format!("the decoders end log {n} apart: {reader:?}"));
                }
                if let Some(r) = writer {
                    if head.ends[i] > r.end as u64 && error.is_none() {
                        error = Some(format!(
                            "head {} names end {} of log {n}, whose chain ends at {}",
                            head.generation, head.ends[i], r.end
                        ));
                    }
                }
            }
        });
        if let Some(e) = error {
            return Err(e);
        }
        if let Some(op) = op {
            m.step(op);
        }
    }
    Ok(images)
}

fn publication_over_a_relaxed_record(defect: Defect) -> Result<usize, String> {
    let root = tempfile::tempdir().unwrap();
    let options = Options {
        freeze_bytes: 1,
        ..Default::default()
    };
    let host = NativeDirectory::new(7, options);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    host.medium.borrow_mut().defect = defect;
    h.commit(&batch(1, 50), Durability::Strict).unwrap();
    h.maintain().unwrap();
    let base = Base::take(root.path().to_owned());
    take(&host);
    // A relaxed record in the live log, unsynced when the next publication writes its head.
    h.commit(&batch(2, 50), Durability::Relaxed).unwrap();
    while h.maintain().unwrap() {}
    heads_within_chains(&base, &take(&host))
}

/// A head names each log's synced end: no cut leaves a head that advertises a record no
/// barrier covered. The seeded head that names the chain's written end does.
#[test]
fn a_head_names_only_what_a_barrier_covered() {
    let images = publication_over_a_relaxed_record(Defect::None).unwrap();
    let seeded = publication_over_a_relaxed_record(Defect::HeadAtChainEnd)
        .expect_err("the seeded head must advertise the unsynced record");
    println!("{images} images; seed: {seeded}");
}

/// Every write to the slots file in `ops`, against the slots as the writes so far leave
/// them: none lands on the anchor's root slot or on the anchor's first head.
fn anchor_kept(base: &Base, store: u128, ops: &[NativeOp]) -> Result<usize, String> {
    let (_, ino, bytes) = base
        .files
        .iter()
        .find(|(p, _, _)| p.file_name() == Some("0".as_ref()))
        .unwrap();
    let mut slots = bytes.clone();
    let mut writes = 0;
    for op in ops {
        let NativeOp::Write(id, at, b) = op else {
            continue;
        };
        if id != ino {
            continue;
        }
        let s = read_slots(&slots, store).map_err(|e| format!("{e:?}"))?;
        let anchor = s.roots[s.anchor].unwrap().generation;
        let first = (0..s.heads.len())
            .filter(|&i| s.heads[i].is_some_and(|h| h.root == anchor))
            .min_by_key(|&i| s.heads[i].map(|h| h.generation));
        let unit = at / UNIT;
        if unit == s.anchor || first.is_some_and(|f| unit == 3 + f) {
            return Err(format!(
                "write {writes} to the slots file landed on unit {unit}, the anchor's (root slot {}, first head {first:?})",
                s.anchor
            ));
        }
        slots[*at..at + b.len()].copy_from_slice(b);
        writes += 1;
    }
    Ok(writes)
}

/// Publications, a close, an open at a raised epoch and an open that recovers.
fn history_of_roots(defect: Defect) -> Result<usize, String> {
    let root = tempfile::tempdir().unwrap();
    let options = Options {
        freeze_bytes: 1,
        ..Default::default()
    };
    let host = NativeDirectory::new(7, options);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let base = Base::take(root.path().to_owned());
    let store = read_selector(&fs::read(root.path().join("selector")).unwrap())
        .unwrap()
        .store;
    host.medium.borrow_mut().defect = defect;
    take(&host);
    for n in 1..4 {
        h.commit(&batch(n, 50), Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
    }
    host.close(h).unwrap();
    let mut h = host.open(root.path(), 2).unwrap();
    h.commit(&batch(4, 50), Durability::Strict).unwrap();
    drop(h);
    let reopened = host.open(root.path(), 2);
    let writes = anchor_kept(&base, store, &take(&host))?;
    drop(reopened.map_err(|e| format!("{defect:?} reopen: {e:?}"))?);
    Ok(writes)
}

/// The anchor laws as far as today's open reaches: a root goes to the older of the two
/// slots not holding the anchor, a head to the slot not holding the anchor's first head.
/// The seeded writer that puts a root over the anchor is refused.
#[test]
fn the_writer_never_writes_over_the_anchor() {
    let writes = history_of_roots(Defect::None).unwrap();
    let seeded = history_of_roots(Defect::RootOverAnchor)
        .expect_err("the seeded root over the anchor must be refused");
    let head = history_of_roots(Defect::HeadOverFirst)
        .expect_err("the seeded head over the anchor's first head must be refused");
    assert!(seeded.contains("the anchor's") && head.contains("the anchor's"));
    println!("{writes} writes to the slots file; seeds: {seeded}; {head}");
}

/// The store's partition image, with names relative to the partition.
fn image(root: &Path) -> BTreeMap<String, Vec<u8>> {
    Base::take(root.to_owned())
        .files
        .into_iter()
        .map(|(p, _, b)| {
            let name = p.strip_prefix(root).unwrap().to_str().unwrap().to_owned();
            (name, b)
        })
        .collect()
}
fn live_log(root: &Path) -> PathBuf {
    let b = image(root);
    let (selector, files) = selected(&b).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let s = read_slots(&files["0"], store).unwrap();
    root.join(format!("{store:032x}")).join(s.root.log_name(1))
}
/// Both decoders' answer for the store at `root`: its rows, or the refusal.
fn decoders(root: &Path) -> (Result<usize, String>, Result<usize, String>) {
    let b = image(root);
    let (selector, files) = selected(&b).unwrap();
    let reader = match read_native(7, &selector, &files) {
        Outcome::Store(s) => Ok(s.rows.len()),
        other => Err(format!("{other:?}")),
    };
    let writer = NativeDirectory::new(7, Default::default())
        .open(root, 1)
        .map(|h| {
            let mut rows = 0;
            let all = Range {
                lo: exact_store_api::Bound::Unbounded,
                hi: exact_store_api::Bound::Unbounded,
                limit: usize::MAX,
                reverse: false,
            };
            h.range(all, &mut |_, _| {
                rows += 1;
                true
            })
            .unwrap();
            rows
        })
        .map_err(|e| format!("{e:?}"));
    (writer, reader)
}

/// Floor debt: one unit damaged inside an uncopied group that a later group's barrier
/// witnesses is refused by both decoders, never read short. The codec's seeded chain that
/// ends quietly at the damage reads short (`group.rs`).
#[test]
fn damage_a_later_barrier_witnesses_is_refused_by_both_decoders() {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&batch(1, 80_000), Durability::Strict).unwrap();
    h.commit(&batch(2, 1_000), Durability::Strict).unwrap();
    drop(h);
    let log = live_log(root.path());
    let mut b = fs::read(&log).unwrap();
    b[5 * UNIT + 100] ^= 1;
    fs::write(&log, b).unwrap();
    let (writer, reader) = decoders(root.path());
    assert!(writer.is_err() && reader.is_err(), "{writer:?} {reader:?}");
}

/// O5: another store's log under this store's name, and another store's log body under
/// this log's first unit, give no row of the other store to either decoder. The codec's
/// seeded frame test that ignores identities reads them (`group.rs`).
#[test]
fn another_stores_log_is_never_read_as_this_ones() {
    let stores: Vec<_> = (1..3)
        .map(|seed| {
            let root = tempfile::tempdir().unwrap();
            let host = NativeDirectory::new(7, Default::default()).with_draws(seed);
            let mut h = host.create(root.path(), 11, 1).unwrap();
            for n in 0..seed as u8 {
                h.commit(&batch(n, 50), Durability::Strict).unwrap();
            }
            drop(h);
            root
        })
        .collect();
    let (ours, theirs) = (live_log(stores[0].path()), live_log(stores[1].path()));
    let (mine, other) = (fs::read(&ours).unwrap(), fs::read(&theirs).unwrap());
    assert_eq!(decoders(stores[0].path()), (Ok(1), Ok(1)));
    let mut body = mine[..UNIT].to_vec();
    body.extend(&other[UNIT..]);
    for log in [other.clone(), body] {
        fs::write(&ours, &log).unwrap();
        let (writer, reader) = decoders(stores[0].path());
        assert!(
            !matches!(writer, Ok(2)) && !matches!(reader, Ok(2)),
            "{writer:?} {reader:?}"
        );
    }
}
