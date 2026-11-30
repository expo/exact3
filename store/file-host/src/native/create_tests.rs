//! Creation and destroy (LLP 1172.026.004.002.001 §5, O6): what each writes, in the
//! design's steps.
use super::clean_tests::{count, take, Count};
use super::cuts_tests::{partition, selected, Base};
use super::explore_tests::Defect;
use super::*;
use exact_store_api::Operation;
use exact_store_conformance::next::{read_row, write_row};
use exact_store_faults::NativeOp;
use std::{cell::Cell, rc::Rc};

/// The file operations of a creation of the partition directory `p`, which exists first
/// when `present`.
fn creation(present: bool) -> Count {
    let root = tempfile::tempdir().unwrap();
    let p = root.path().join("p");
    if present {
        fs::create_dir(&p).unwrap();
    }
    let host = NativeDirectory::new(7, Default::default());
    let h = host.create(&p, 11, 1).unwrap();
    let c = count(&take(&host));
    drop(h);
    c
}

/// Creation's figures (§5): 4 barriers, 4 directory syncs, 3 files made (the slots, the
/// first log and the selector's staging name; no manifest), no unlink, and 3 renames, 4
/// when the partition directory was present.
#[test]
fn creation_costs_what_its_steps_write() {
    for (present, renames) in [(false, 3), (true, 4)] {
        let c = creation(present);
        println!("creation, partition present {present}: {c:?}");
        let got = (c.barriers, c.directories, c.made, c.unlinks, c.renames);
        assert_eq!(got, (4, 4, 3, 0, renames), "{c:?}");
    }
}

/// The directory double (§5, The check): the partition directory's sync after the
/// selector's rename fails, or with `parent` the parent's first sync; the double keeps the
/// names that sync was given only until a power cut, and reports a later sync successful.
/// The store is opened, or with `parent` creation retried, in the same process, a strict
/// commit is acknowledged and the power is cut. Answers how many cut images kept the
/// partition directory, its selector and the commit, or what one lost.
fn directory_double(parent: bool, defect: Defect) -> Result<usize, String> {
    let root = tempfile::tempdir().unwrap();
    let p = root.path().join("p");
    let host = NativeDirectory::new(7, Default::default());
    host.medium.borrow_mut().defect = defect;
    let base = Base::take(root.path().to_owned());
    let target = if parent {
        root.path().to_owned()
    } else {
        p.clone()
    };
    let failed = Rc::new(Cell::new(None));
    let (at, mut seen, mut renamed) = (failed.clone(), 0, parent);
    *host.fault.borrow_mut() = Some(Box::new(move |op: &NativeOp| {
        seen += 1;
        match op {
            NativeOp::Rename(_, _, to) if to.ends_with("selector") => renamed = true,
            NativeOp::Directory(d) if *d == target && renamed => {
                at.set(Some(seen - 1));
                return Some(io::ErrorKind::Other);
            }
            _ => {}
        }
        None
    }));
    if host.create(&p, 11, 1).is_ok() {
        return Err("the failed directory sync did not refuse the creation".into());
    }
    let again = match parent {
        true => host.create(&p, 11, 1),
        false => host.open(&p, 1),
    };
    let mut h = again.map_err(|e| format!("the retry refused: {e:?}"))?;
    let batch = Batch::new([Operation::Put(vec![1], vec![1; 20])]).unwrap();
    h.commit(&batch, Durability::Strict)
        .map_err(|e| format!("the commit refused: {e:?}"))?;
    let mut m = base.model();
    for (i, op) in take(&host).iter().enumerate() {
        match op {
            NativeOp::Directory(d) if Some(i) == failed.get() => m.lose_directory(d),
            op => m.step(op),
        }
    }
    let (mut images, mut lost) = (0, None);
    m.images(root.path(), |image| {
        images += 1;
        let what = match selected(&partition(&image)) {
            None if !image.contains_key("p/") => Some("the partition directory"),
            None => Some("the selector"),
            Some(_) => {
                let copy = super::explore_tests::materialize(&image);
                let host = NativeDirectory::new(7, Default::default());
                match host.open(&copy.path().join("p"), 2).map(|h| h.get(&[1])) {
                    Ok(Ok(Some(_))) => None,
                    _ => Some("the commit"),
                }
            }
        };
        if let Some(w) = what {
            lost.get_or_insert(format!("a cut lost {w}"));
        }
    });
    lost.map_or(Ok(images), Err)
}

/// O6 (§7): the open after a failed selector sync publishes the selector again; a seeded
/// open that only syncs the partition directory loses the selector at the cut.
#[test]
fn an_open_after_a_failed_selector_sync_publishes_it_again() {
    let images = directory_double(false, Defect::None).unwrap();
    let seeded = directory_double(false, Defect::SelectorSyncOnly).unwrap_err();
    assert_eq!(seeded, "a cut lost the selector");
    println!("{images} cut images kept the selector and the commit; seed: {seeded}");
}

/// O6 (§7): a creation retried after a failed parent sync keeps the partition directory
/// through a cut; a seeded creation that only syncs the parent loses it.
#[test]
fn a_creation_retried_after_a_failed_parent_sync_keeps_the_partition() {
    let images = directory_double(true, Defect::None).unwrap();
    let seeded = directory_double(true, Defect::ParentSyncOnly).unwrap_err();
    assert_eq!(seeded, "a cut lost the partition directory");
    println!("{images} cut images kept the partition and the commit; seed: {seeded}");
}

/// The names under the partition directory `p`, each with its bytes.
fn listing(p: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut dirs = vec![p.to_owned()];
    while let Some(d) = dirs.pop() {
        for e in fs::read_dir(d).unwrap() {
            let path = e.unwrap().path();
            match path.is_dir() {
                true => dirs.push(path.clone()),
                false => out.push((path.clone(), fs::read(&path).unwrap())),
            }
            out.push((path, Vec::new()));
        }
    }
    out.sort();
    out
}

#[test]
fn partition_creation_refuses_reserved_names_before_file_operations() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p.stage");
    let host = NativeDirectory::new(7, Default::default());
    NativeDirectory::take_work();
    for next in [true, false] {
        let result = if next {
            host.open_next(&path).map(|(handle, _)| handle)
        } else {
            host.create(&path, 0, 1)
        };
        assert_eq!(
            result.err(),
            Some(damage("a partition directory name ends in .stage"))
        );
        assert!(take(&host).is_empty());
        assert!(NativeDirectory::take_work()
            .by
            .iter()
            .all(|count| *count == Default::default()));
        assert!(listing(root.path()).is_empty());
    }
}

#[test]
fn partition_creation_preserves_a_finished_store_at_the_staged_name() {
    for (next, present) in [(true, false), (false, false), (true, true), (false, true)] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("p");
        let staged = root.path().join("p.stage");
        let host = NativeDirectory::new(7, Default::default());
        let (mut store, epoch) = host.open_next(&path).unwrap();
        assert_eq!(epoch, 1);
        write_row(&mut store);
        host.close(store).unwrap();
        fs::rename(&path, &staged).unwrap();
        if present {
            fs::create_dir(&path).unwrap();
        }
        let before = listing(root.path());
        let result = if next {
            host.open_next(&path)
        } else {
            host.create(&path, 0, 1).map(|handle| (handle, 1))
        };
        if let Ok((handle, epoch)) = &result {
            read_row(handle);
            panic!("creation adopted the staged store at epoch {epoch}");
        }
        assert!(matches!(result, Err(Refusal::CannotRecover(_))));
        assert_eq!(listing(root.path()), before);
        read_row(&host.open(&staged, 1).unwrap());
    }
}

/// A creation that finds a store whose selector was lost, beside a leftover staged
/// selector, under `defect`: its answer, and whether the partition is as it was.
fn lost_selector(defect: Defect) -> (Result<(), Refusal>, bool) {
    let root = tempfile::tempdir().unwrap();
    let p = root.path().join("p");
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(&p, 11, 1).unwrap();
    let batch = Batch::new([Operation::Put(vec![1], vec![1; 20])]).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    host.close(h).unwrap();
    fs::rename(p.join("selector"), p.join("selector.stage")).unwrap();
    let before = listing(&p);
    let host = NativeDirectory::new(7, Default::default());
    host.medium.borrow_mut().defect = defect;
    let answer = host.create(&p, 11, 1).map(drop);
    (answer, listing(&p) == before)
}

/// A refused creation removes nothing (§5, Resumption): a store whose selector was lost
/// is preserved with the staged selector beside it; a seeded resumption that removes what
/// it judged before it judges the rest removes the staged selector.
#[test]
fn a_creation_refused_over_a_lost_selector_removes_nothing() {
    let preserved = "an incarnation without a selector holds a store; it is preserved";
    let refused = Err(Refusal::CannotRecover(preserved.into()));
    assert_eq!(lost_selector(Defect::None), (refused.clone(), true));
    let seeded = lost_selector(Defect::RemovesBeforeJudging);
    assert_eq!(seeded, (refused, false));
    println!(
        "seed: refused {:?} and removed the staged selector",
        seeded.0
    );
}
