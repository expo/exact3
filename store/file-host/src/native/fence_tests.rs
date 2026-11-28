use super::*;
use exact_store_api::Operation;
use exact_store_faults::NativeOp;

fn volume(h: &Handle) -> std::cell::RefMut<'_, Volume> {
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    v.borrow_mut()
}
fn fail(h: &Handle, mut f: impl FnMut(&NativeOp) -> bool + 'static) {
    volume(h)
        .names
        .inject(move |op| f(op).then_some(std::io::ErrorKind::Other));
}
fn batch(key: &[u8], size: usize) -> Batch {
    Batch::new([Operation::Put(key.to_vec(), vec![7; size])]).unwrap()
}
fn live(active: &Path) -> PathBuf {
    fs::read_dir(active)
        .unwrap()
        .map(Result::unwrap)
        .find(|e| e.file_name().to_string_lossy().starts_with('l'))
        .unwrap()
        .path()
}

/// A failed barrier leaves the outcome unknown. On Linux a second sync after a writeback
/// error reports success with the failed pages gone, so nothing may witness that group.
#[test]
fn failed_sync_fences_the_writer_until_reopen() {
    let mut failures = Vec::new();
    for after in ["close", "commit", "maintain"] {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(7, Default::default());
        let mut h = host.create(root.path(), 11, 1).unwrap();
        h.commit(&batch(b"small", 20), Durability::Strict).unwrap();
        let log = live(&host.active(root.path()).unwrap());
        let kept = fs::metadata(&log).unwrap().len() as usize;
        fail(&h, |op| matches!(op, NativeOp::Sync(_)));
        assert!(h
            .commit(&batch(b"large", 80_000), Durability::Strict)
            .is_err());
        // The kernel dropped the group's dirty pages with the error.
        let mut b = fs::read(&log).unwrap();
        b[kept..].fill(0);
        fs::write(&log, b).unwrap();
        let answer = if after == "close" {
            host.close(h)
        } else {
            let answer = match after {
                "commit" => h.commit(&batch(b"next", 20), Durability::Strict),
                _ => h.maintain().map(drop),
            };
            drop(h);
            answer
        };
        if answer.is_ok() {
            failures.push(format!("{after} succeeded after a failed sync"));
        }
        match host.open(root.path(), 2) {
            Ok(h) if h.get(b"small").unwrap().is_some() => {}
            Ok(_) => failures.push(format!("{after}: reopen lost the acknowledged row")),
            Err(e) => failures.push(format!("{after}: reopen refused: {e:?}")),
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn failed_directory_sync_at_retirement_fences_the_writer() {
    let root = tempfile::tempdir().unwrap();
    let options = Options {
        freeze_bytes: 1,
        ..Default::default()
    };
    let host = NativeDirectory::new(7, options);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&batch(b"a", 20), Durability::Strict).unwrap();
    let mut unlinked = false;
    // Every directory sync after a retired log's or run's unlink fails. A staging's sync
    // that would carry it refuses the staging and stops nothing (LLP 1172.026.004.002.003
    // §10); retirement's own sync, at idle at the latest, stops the writer.
    fail(&h, move |op| {
        unlinked |= matches!(op, NativeOp::Unlink(p)
            if p.file_name().unwrap().to_string_lossy().starts_with(['l', 'r']));
        unlinked && matches!(op, NativeOp::Directory(_))
    });
    let mut failed = None;
    for _ in 0..80 {
        match h.maintain() {
            Ok(true) => {}
            Ok(false) => break,
            Err(Refusal::HostFailure(m)) if !m.contains("stopped") => {}
            Err(e) => {
                failed = Some(e);
                break;
            }
        }
    }
    let failed = failed.expect("maintenance retires a file and syncs its directory");
    let mut failures = Vec::new();
    if h.commit(&batch(b"b", 20), Durability::Strict).is_ok() {
        failures.push(format!("a commit was admitted after {failed:?}"));
    }
    if let Err(e) = h.maintain() {
        if !matches!(&e, Refusal::HostFailure(m) if m.contains("stopped")) {
            failures.push(format!("maintenance retried the retirement: {e:?}"));
        }
    }
    drop(h);
    let h = host.open(root.path(), 2).unwrap();
    assert_eq!(h.get(b"a").unwrap(), Some(vec![7; 20]));
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A commit admitted at the edge of the space fits whole, its owed seal included.
#[test]
fn admission_reserves_an_owed_seal() {
    let mut failures = Vec::new();
    for units in 0..8u64 {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(7, Default::default());
        let mut h = host.create(root.path(), 11, 1).unwrap();
        h.commit(&batch(b"large", 80_000), Durability::Strict)
            .unwrap();
        let log = live(&host.active(root.path()).unwrap());
        let before = fs::metadata(&log)
            .unwrap()
            .len()
            .next_multiple_of(UNIT as u64);
        volume(&h).names.medium.borrow_mut().free = Some(units * UNIT as u64);
        let answer = h.commit(&batch(b"small", 20), Durability::Strict);
        let grown = fs::metadata(&log)
            .unwrap()
            .len()
            .next_multiple_of(UNIT as u64)
            - before;
        match answer {
            Err(Refusal::Full) if grown == 0 => {}
            Ok(()) if grown <= units * UNIT as u64 => {}
            _ => failures.push(format!(
                "{units} free units: {answer:?} after the log grew {grown} bytes"
            )),
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A writeback error is reported through the descriptor that wrote, so every staged file,
/// slots file and selector is synced through it before its rename.
#[test]
fn staged_files_sync_through_the_descriptor_that_wrote() {
    let root = tempfile::tempdir().unwrap();
    let options = Options {
        freeze_bytes: 1,
        ..Default::default()
    };
    let host = NativeDirectory::new(7, options);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    for n in 0..3u8 {
        h.commit(&batch(&[n], 20), Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
    }
    drop(h);
    drop(host.open(root.path(), 2).unwrap());
    let reopened = host.by_name.get();
    assert_eq!(
        reopened, 0,
        "{reopened} syncs went through a descriptor opened only to sync"
    );
}
