use super::*;
use exact_store_web::native::{layout_slot_bytes, SLOTS};
use std::time::Instant;

mod admission_tests;

fn changes(host: &NativeDirectory) -> Vec<NativeOp> {
    host.events
        .take()
        .into_iter()
        .filter(NativeOp::changes)
        .collect()
}

fn slots_path(host: &NativeDirectory, dir: &Path) -> PathBuf {
    host.active(dir).unwrap().join("0")
}

fn committed(host: &NativeDirectory, dir: &Path, n: u8) {
    let mut h = host.create(dir, 0, 1).unwrap();
    for key in 1..=n {
        h.commit(&put(key), Durability::Strict).unwrap();
    }
    host.close(h).unwrap();
    changes(host);
}

fn stalled(host: &NativeDirectory, dir: &Path, key: u8) -> u64 {
    let inode = fs::metadata(slots_path(host, dir)).unwrap().ino();
    let mut h = host.open(dir, 1).unwrap();
    h.commit(&put(key), Durability::Relaxed).unwrap();
    *host.fault.borrow_mut() = Some(Box::new(move |op| {
        matches!(op, NativeOp::Sync(i) if *i == inode).then_some(io::ErrorKind::Interrupted)
    }));
    assert!(matches!(host.close(h), Err(Refusal::HostFailure(_))));
    host.fault.borrow_mut().take();
    changes(host);
    inode
}

#[test]
fn r4_open_classes_keep_their_write_and_barrier_counts() {
    fn io(host: &NativeDirectory) -> (usize, usize, usize) {
        let measured = count(&changes(host));
        (measured.writes, measured.barriers, measured.directories)
    }

    let baseline = [(7, 4, 4), (0, 0, 0), (2, 1, 0), (4, 3, 2), (3, 2, 0)];
    for retained in [1, 8] {
        let root = tempfile::tempdir().unwrap();
        let host = plain_host();
        let path = root.path();
        let mut writer = host.create(path, 0, 1).unwrap();
        let created = io(&host);
        assert!(writer.opened_durable());
        for key in 1..=retained {
            writer.commit(&put(key), Durability::Strict).unwrap();
        }
        host.close(writer).unwrap();
        changes(&host);

        let writer = host.open(path, 1).unwrap();
        let clean = io(&host);
        assert!(writer.opened_durable());
        drop(writer);

        stalled(&host, path, retained + 1);
        let writer = host.open(path, 1).unwrap();
        let restated = io(&host);
        assert!(writer.opened_durable());
        drop(writer);

        let mut writer = host.open(path, 1).unwrap();
        changes(&host);
        writer
            .commit(&put(retained + 2), Durability::Relaxed)
            .unwrap();
        drop(writer);
        changes(&host);
        let writer = host.open(path, 1).unwrap();
        let recovered = io(&host);
        assert!(writer.opened_durable());
        assert_eq!(all_rows(&writer).unwrap(), rows(retained + 2));
        host.close(writer).unwrap();
        changes(&host);

        let writer = host.open(path, 2).unwrap();
        let raised = io(&host);
        assert!(writer.opened_durable());
        assert_eq!(all_rows(&writer).unwrap(), rows(retained + 2));
        drop(writer);

        host.medium.borrow_mut().defect = Defect::OpenWritesHead;
        let writer = host.open(path, 2).unwrap();
        let seeded = io(&host);
        drop(writer);
        assert_eq!([created, clean, restated, recovered, raised], baseline);
        assert_eq!(seeded, (2, 1, 0));
        assert_ne!(seeded, baseline[1]);
        println!(
            "{retained} retained: create {created:?}, clean {clean:?}, restate {restated:?}, recover {recovered:?}, raise epoch {raised:?}, added head seed {seeded:?}"
        );
    }
}

#[test]
fn r4_real_head_work_is_bounded() {
    let bound = [(0, 0), (2, 1), (3, 1), (1, 0), (3, 2), (4, 3)];
    for retained in [1, 8] {
        let root = tempfile::tempdir().unwrap();
        let host = plain_host();
        host.medium.borrow_mut().counted = retained != 1;
        committed(&host, root.path(), retained);
        let started = Instant::now();
        let sample = || {
            let measured = count(&changes(&host));
            (measured.writes, measured.barriers)
        };
        let mut h = host.open(root.path(), 1).unwrap();
        let clean = sample();
        h.commit(&put(retained + 1), Durability::Strict).unwrap();
        let strict = sample();
        host.close(h).unwrap();
        let close_strict = sample();
        let mut h = host.open(root.path(), 1).unwrap();
        assert_eq!(sample(), (0, 0));
        h.commit(&put(retained + 2), Durability::Relaxed).unwrap();
        let relaxed = sample();
        host.close(h).unwrap();
        let close_relaxed = sample();
        stalled(&host, root.path(), retained + 3);
        let mut h = host.open(root.path(), 1).unwrap();
        let restates = sample();
        let observed = [
            clean,
            restates,
            strict,
            relaxed,
            close_strict,
            close_relaxed,
        ];
        println!(
            "{retained} retained rows: {observed:?}, {:?}",
            started.elapsed()
        );
        assert_eq!(observed, bound);
        assert_eq!(
            fs::metadata(slots_path(&host, root.path())).unwrap().len(),
            28_672
        );
        assert_eq!(all_rows(&h).unwrap().len(), retained as usize + 3);
        h.commit(&put(retained + 4), Durability::Strict).unwrap();
        assert_eq!(sample(), (3, 1));
        host.close(h).unwrap();
        changes(&host);
        host.medium.borrow_mut().defect = Defect::OpenWritesHead;
        let h = host.open(root.path(), 1).unwrap();
        let seeded = sample();
        println!("{retained} retained rows, unnecessary head seed: {seeded:?}");
        assert_eq!(seeded, (2, 1));
        assert_ne!(seeded, bound[0]);
        drop(h);
    }
}

#[test]
fn r4_refused_restatement_leaves_the_class_for_a_retry() {
    for error in [io::ErrorKind::StorageFull, io::ErrorKind::PermissionDenied] {
        let root = tempfile::tempdir().unwrap();
        let host = plain_host();
        committed(&host, root.path(), 1);
        let inode = stalled(&host, root.path(), 2);
        let before = Tree::take(root.path()).image();
        *host.fault.borrow_mut() = Some(Box::new(move |op| {
            matches!(op, NativeOp::Write(i, at, _) if *i == inode && *at >= HEADS * UNIT)
                .then_some(error)
        }));
        let refusal = host
            .open(root.path(), 1)
            .err()
            .expect("restatement must refuse");
        assert!(matches!(refusal, Refusal::HostFailure(_)));
        assert!(refusal.to_string().contains("uncertain native sync"));
        let attempted = changes(&host);
        assert!(
            matches!(attempted.as_slice(), [NativeOp::Write(i, at, _)] if *i == inode && *at >= HEADS * UNIT)
        );
        assert!(Tree::take(root.path()).image() == before);
        assert_eq!(judge_tests::synced(&before, Seed::None).unwrap().0, rows(2));
        host.fault.borrow_mut().take();
        let h = host.open(root.path(), 1).unwrap();
        let retried = count(&changes(&host));
        assert_eq!((retried.writes, retried.barriers), (2, 1));
        assert_eq!(all_rows(&h).unwrap(), rows(2));
    }
}

#[test]
fn r4_three_slot_file_is_refused_without_a_write() {
    let image = super::super::window_tests::decode(include_str!("r4_tests/three-head-slots.txt"));
    let root = materialize(&image);
    let before = Tree::take(root.path()).image();
    let host = plain_host();
    let refusal = host
        .open(root.path(), 1)
        .err()
        .expect("old layout must refuse");
    assert_eq!(
        refusal,
        Refusal::UnsupportedFormat {
            version: VERSION.into()
        }
    );
    assert!(refusal.to_string().contains("use a compatible build"));
    assert!(changes(&host).is_empty());
    assert!(Tree::take(root.path()).image() == before);
    let (selector, files) = selected(&before).unwrap();
    assert_eq!(
        exact_store_reader::read_native_synced(PARTITION, &selector, &files),
        Outcome::Unsupported {
            format: VERSION.into()
        }
    );
}

#[test]
fn r4_unequal_class_is_refused_without_a_write() {
    let root = tempfile::tempdir().unwrap();
    let host = plain_host();
    committed(&host, root.path(), 1);
    stalled(&host, root.path(), 2);
    let path = slots_path(&host, root.path());
    let mut bytes = fs::read(&path).unwrap();
    let (selector, files) = selected(&Tree::take(root.path()).image()).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let slots = read_slots(&files["0"], store).unwrap();
    let (newest, oldest) = slots.view.class.unwrap();
    assert_eq!(newest, oldest);
    let mut head = slots.heads[newest].unwrap();
    let d = slots.view.durable.unwrap();
    let first = slots
        .heads
        .iter()
        .enumerate()
        .filter_map(|(i, h)| Some((i, (*h)?)))
        .filter(|(_, h)| h.root == slots.roots[slots.anchor].unwrap().generation)
        .min_by_key(|(_, h)| h.generation)
        .unwrap()
        .0;
    let other = (0..SLOTS - HEADS)
        .find(|i| ![newest, d, first].contains(i))
        .unwrap();
    head.generation += 1;
    head.ends[1] += UNIT as u64;
    let at = (HEADS + other) * UNIT;
    bytes[at..at + UNIT].copy_from_slice(&layout_slot_bytes(head, true, &slots.layout));
    fs::write(path, bytes).unwrap();
    changes(&host);
    let before = Tree::take(root.path()).image();
    let refusal = host
        .open(root.path(), 1)
        .err()
        .expect("unequal class must refuse");
    assert_eq!(refusal, damage("a native head class has unequal ends"));
    assert!(changes(&host).is_empty());
    assert!(Tree::take(root.path()).image() == before);
    assert!(judge_tests::synced(&before, Seed::None).is_err());
}

fn rows(through: u8) -> Rows {
    (1..=through).map(|key| (vec![key], vec![key; 5])).collect()
}

#[test]
fn r4_second_process_cannot_open_during_restatement() {
    const CHILD: &str = "EXACT_R4_LEASE_TEST_PATH";
    if let Some(path) = std::env::var_os(CHILD).map(PathBuf::from) {
        let host = plain_host();
        let before = Tree::take(&path).image();
        assert_eq!(host.open(&path, 1).err(), Some(Refusal::Busy));
        assert!(changes(&host).is_empty());
        assert_eq!(judge_tests::synced(&before, Seed::None).unwrap().0, rows(2));
        assert!(Tree::take(&path).image() == before);
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let host = plain_host();
    committed(&host, root.path(), 1);
    let inode = stalled(&host, root.path(), 2);
    let path = root.path().to_owned();
    let mut visited = false;
    *host.fault.borrow_mut() = Some(Box::new(move |op| {
        if matches!(op, NativeOp::Sync(i) if *i == inode) {
            assert!(!visited);
            visited = true;
            let test = concat!(
                module_path!(),
                "::r4_second_process_cannot_open_during_restatement"
            );
            let test = test.split_once("::").unwrap().1;
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test])
                .env(CHILD, &path)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        }
        None
    }));
    let h = host.open(root.path(), 1).unwrap();
    let io = count(&changes(&host));
    assert_eq!((io.writes, io.barriers), (2, 1));
    assert_eq!(all_rows(&h).unwrap(), rows(2));
}

mod families;
mod frontiers;
mod host_edges;
mod resume_cuts;
