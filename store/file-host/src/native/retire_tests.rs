//! What a retired file's uncarried unlink can break (LLP 1172.026.004.002.003 §10): the
//! space it holds until a directory sync carries it, a name a cut returns at the next
//! session's reopens under the descriptor cap, and a close with an unlink outstanding.
use super::explore_tests::{Defect, Tree};
use super::*;
use crate::ServiceSeed;
use exact_store_api::Operation;
use exact_store_faults::NativeOp;

/// Small levels and seal, so merges retire run files within a few commits.
fn layout_host() -> NativeDirectory {
    let options = Options {
        freeze_bytes: 1,
        level_bytes: 200,
        level_ratio: std::num::NonZeroU64::new(2).unwrap(),
        ..Default::default()
    };
    NativeDirectory::new(7, options).with_seal(32 << 10)
}

fn volume(h: &Handle) -> &Rc<RefCell<Volume>> {
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    v
}

fn rows(h: &Handle) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut out = Vec::new();
    let all = Range {
        lo: exact_store_api::Bound::Unbounded,
        hi: exact_store_api::Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    };
    h.range(all, &mut |k, v| {
        out.push((k.to_vec(), v.to_vec()));
        true
    })
    .unwrap();
    out
}

/// A store run until a maintenance call leaves a retired file's unlink outstanding, with
/// the name `wanted` accepts: the handle, the name, its bytes before that call, and the rows
/// committed.
struct Outstanding {
    root: tempfile::TempDir,
    host: NativeDirectory,
    h: Handle,
    name: String,
    bytes: Vec<u8>,
    rows: Vec<(Vec<u8>, Vec<u8>)>,
}

fn outstanding(host: NativeDirectory, wanted: fn(&str) -> bool, from: u8) -> Outstanding {
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let mut committed = BTreeMap::new();
    for n in 1..=60u8 {
        let value = vec![n; if n % 2 == 1 { 4096 } else { 50 }];
        committed.insert(vec![n], value.clone());
        let batch = Batch::new([Operation::Put(vec![n], value)]).unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        loop {
            let before = Tree::take(root.path());
            let more = h.maintain().unwrap();
            let left = volume(&h).borrow().retired().1;
            let found = left.iter().find(|u| wanted(&u.0)).filter(|_| n >= from);
            if let Some((name, _)) = found {
                let leaf = |p: &PathBuf| p.file_name().unwrap().to_string_lossy() == **name;
                let file = before.files.iter().find(|f| leaf(&f.0)).unwrap();
                return Outstanding {
                    root,
                    host,
                    h,
                    name: name.clone(),
                    bytes: file.2.clone(),
                    rows: committed.into_iter().collect(),
                };
            }
            if !more {
                break;
            }
        }
    }
    panic!("no maintenance call left a retired file's unlink outstanding");
}

/// The held bytes and the disk `space` reports fall by the outstanding unlinked lengths
/// once a directory sync carries them, and not before.
fn held_until_carried(defect: Defect) -> Result<String, String> {
    let o = outstanding(layout_host(), |_| true, 1);
    let v = volume(&o.h);
    v.borrow().names.medium.borrow_mut().defect = defect;
    let waiting: u64 = v.borrow().retired().1.iter().map(|u| u.1).sum();
    let held = v.borrow().held(false);
    let disk = o.h.space().unwrap().disk;
    v.borrow_mut().carry_unlinked().unwrap();
    let after = v.borrow().held(false);
    let disk_after = o.h.space().unwrap().disk;
    let reading =
        format!("{waiting} B outstanding: held {held} then {after}, disk {disk} then {disk_after}");
    match (held - after == waiting, disk - disk_after == waiting) {
        (true, true) if waiting > 0 => Ok(reading),
        _ => Err(reading),
    }
}

#[test]
fn retired_bytes_count_as_held_until_a_directory_sync_carries_them() {
    println!("{}", held_until_carried(Defect::None).unwrap());
    let seeded = held_until_carried(Defect::HeldWithoutUnlinked).unwrap_err();
    println!("seed HeldWithoutUnlinked: {seeded}");
}

/// A cut before the directory sync that carries a retired run file's unlink returns its
/// name. The next session, under a cap of two descriptors, reopens the files its root names
/// by name with their device and inode checked, never opens the returned one, whose number
/// no root names, removes it at its first slice and makes nothing at its number.
#[test]
fn a_returned_run_file_is_never_opened_and_the_sweep_removes_it() {
    let o = outstanding(layout_host(), |n| n.starts_with('r'), 40);
    let active = o.host.active(o.root.path()).unwrap();
    let path = active.join(&o.name);
    drop(o.h);
    fs::write(&path, &o.bytes).unwrap();
    let host = layout_host().with_descriptors(2);
    let mut h = host.open(o.root.path(), 1).unwrap();
    volume(&h).borrow_mut().take_io();
    assert_eq!(rows(&h), o.rows);
    assert_eq!(rows(&h), o.rows);
    let io = volume(&h).borrow_mut().take_io();
    assert!(io.reopens > 0, "the cap of two reopened nothing: {io:?}");
    while h.maintain().unwrap() {}
    let ops = host.events.take();
    let touched: Vec<_> = (ops.iter())
        .filter(|op| match op {
            NativeOp::Read(p) | NativeOp::Create(_, p) => *p == path,
            _ => false,
        })
        .collect();
    assert!(touched.is_empty(), "{} was used: {touched:?}", o.name);
    let swept = |op: &NativeOp| matches!(op, NativeOp::Unlink(p) if *p == path);
    assert!(ops.iter().any(swept), "no sweep");
    assert!(!path.exists(), "{} is still there", o.name);
    assert_eq!(rows(&h), o.rows);
    println!(
        "{} returned: {} reopens under a cap of two, swept at the first slice",
        o.name, io.reopens
    );
}

/// A close with an unlink outstanding syncs the directory after it; seeded, one that
/// leaves it is refused.
fn close_carries(seed: ServiceSeed) -> Result<String, String> {
    let mut o = outstanding(layout_host(), |_| true, 1);
    o.h.seed_service(seed);
    o.host.events.take();
    o.host.close(o.h).unwrap();
    let ops = o.host.events.take();
    let active = o.host.active(o.root.path()).unwrap();
    let synced = (ops.iter()).any(|op| matches!(op, NativeOp::Directory(d) if *d == active));
    let reading = format!("{} outstanding at close: {} operations", o.name, ops.len());
    match synced {
        true => Ok(reading),
        false => Err(format!("{reading}, no directory sync")),
    }
}

#[test]
fn a_close_carries_an_outstanding_unlink() {
    println!("{}", close_carries(ServiceSeed::None).unwrap());
    let seeded = close_carries(ServiceSeed::IdleKeepsUnlinked).unwrap_err();
    println!("seed IdleKeepsUnlinked: {seeded}");
}
