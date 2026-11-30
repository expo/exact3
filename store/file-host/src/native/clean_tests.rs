//! What an open and a close write (LLP 1172.026.004.002.001 §3, §7 "O1 clean open"):
//! a close leaves the store clean, and an open of a clean store writes nothing.
use super::explore_tests::all_rows;
use super::*;
use exact_store_api::Operation;
use exact_store_faults::NativeOp;

/// File operations by kind: writes, barriers, directory syncs, files made, renames,
/// unlinks, and bytes written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Count {
    pub writes: usize,
    pub barriers: usize,
    pub directories: usize,
    pub made: usize,
    pub renames: usize,
    pub unlinks: usize,
    pub bytes: usize,
}
pub(super) fn count(ops: &[NativeOp]) -> Count {
    let mut c = Count::default();
    for op in ops {
        match op {
            NativeOp::Write(_, _, b) => (c.writes, c.bytes) = (c.writes + 1, c.bytes + b.len()),
            NativeOp::Sync(_) => c.barriers += 1,
            NativeOp::Directory(_) => c.directories += 1,
            NativeOp::Create(..) => c.made += 1,
            NativeOp::Rename(..) => c.renames += 1,
            NativeOp::Unlink(_) => c.unlinks += 1,
            _ => {}
        }
    }
    c
}
pub(super) fn take(host: &NativeDirectory) -> Vec<NativeOp> {
    std::mem::take(&mut *host.events.borrow_mut())
}

/// A store of `rows` rows of 20 bytes in strict commits of 1,000, closed; the counts of
/// its close, of an open at the same epoch, of a second close and of an open at a higher
/// epoch, with the rows each open returned.
pub(super) fn opens(rows: usize, host: &NativeDirectory) -> ([Count; 4], [usize; 2]) {
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    for start in (0..rows).step_by(1_000) {
        let ops = (start..(start + 1_000).min(rows))
            .map(|i| Operation::Put((i as u32).to_be_bytes().to_vec(), vec![7; 20]));
        h.commit(&Batch::new(ops).unwrap(), Durability::Strict)
            .unwrap();
        while h.maintain().unwrap() {}
    }
    take(host);
    host.close(h).unwrap();
    let close = count(&take(host));
    let h = host.open(root.path(), 1).unwrap();
    let same = count(&take(host));
    let read = all_rows(&h).unwrap().len();
    host.close(h).unwrap();
    let second = count(&take(host));
    let h = host.open(root.path(), 2).unwrap();
    let raised = count(&take(host));
    let higher = all_rows(&h).unwrap().len();
    drop(h);
    ([close, same, second, raised], [read, higher])
}

/// O1: an open of a cleanly closed store writes nothing and issues no barrier; a close
/// whose session wrote nothing writes nothing; an open at a higher epoch certifies its
/// root and writes its witness: three writes and two barriers.
#[test]
fn an_open_of_a_cleanly_closed_store_writes_nothing() {
    let host = NativeDirectory::new(7, Default::default());
    let ([close, same, second, raised], read) = opens(1_000, &host);
    println!("close {close:?}\nopen {same:?}\nsecond close {second:?}\nraised {raised:?}");
    assert_eq!(read, [1_000, 1_000]);
    assert_eq!((same.writes, same.barriers, same.directories), (0, 0, 0));
    assert_eq!(second, Count::default());
    assert_eq!((raised.writes, raised.barriers, raised.made), (3, 2, 0));
    // The seeded open that writes a head is refused.
    let seeded = NativeDirectory::new(7, Default::default());
    seeded.medium.borrow_mut().defect = super::explore_tests::Defect::OpenWritesHead;
    let ([_, same, ..], _) = opens(1_000, &seeded);
    assert_ne!((same.writes, same.barriers), (0, 0));
    println!("OpenWritesHead: the open made {same:?}");
}

/// As above at 512,000 rows: the open's cost does not grow with the store.
#[test]
fn an_open_of_a_large_cleanly_closed_store_writes_nothing() {
    let host = NativeDirectory::new(7, Default::default());
    let ([close, same, second, raised], read) = opens(512_000, &host);
    println!("close {close:?}\nopen {same:?}\nsecond close {second:?}\nraised {raised:?}");
    assert_eq!(read, [512_000, 512_000]);
    assert_eq!((same.writes, same.barriers, same.directories), (0, 0, 0));
    assert_eq!((raised.writes, raised.barriers, raised.made), (3, 2, 0));
}
