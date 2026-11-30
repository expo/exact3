use super::*;

fn block_changes(host: &NativeDirectory) {
    changes(host);
    *host.fault.borrow_mut() = Some(Box::new(|op| {
        op.changes().then_some(io::ErrorKind::Interrupted)
    }));
}

fn check_admission(
    host: &NativeDirectory,
    path: &Path,
    before: Image,
    actual: Result<(), Refusal>,
    expected: Refusal,
) {
    host.fault.borrow_mut().take();
    let attempted = changes(host);
    assert!(Tree::take(path).image() == before);
    assert!(
        attempted.is_empty(),
        "admission attempted {} changing operations and returned {actual:?}",
        attempted.len()
    );
    assert_eq!(actual, Err(expected));
}

#[test]
fn r4_open_admits_epoch_before_writing() {
    let root = tempfile::tempdir().unwrap();
    let host = plain_host();
    let mut writer = host.create(root.path(), 0, 6).unwrap();
    for key in 1..=3 {
        writer.commit(&put(key), Durability::Strict).unwrap();
    }
    host.close(writer).unwrap();
    let before = Tree::take(root.path()).image();
    block_changes(&host);
    let result = host.open(root.path(), u64::MAX).map(drop);
    check_admission(
        &host,
        root.path(),
        before,
        result,
        damage("the epoch cannot advance"),
    );
    let writer = host.open(root.path(), 6).unwrap();
    assert_eq!(all_rows(&writer).unwrap(), rows(3));
}

#[test]
fn r4_create_admits_epoch_before_writing() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("partition");
    let host = plain_host();
    let before = Tree::take(root.path()).image();
    block_changes(&host);
    let result = host.create(&path, 0, u64::MAX).map(drop);
    check_admission(
        &host,
        root.path(),
        before,
        result,
        damage("the epoch cannot advance"),
    );
    assert!(!path.exists());
    let writer = host.create(&path, 0, u64::MAX - 1).unwrap();
    host.close(writer).unwrap();
    assert!(all_rows(&host.open(&path, u64::MAX - 1).unwrap())
        .unwrap()
        .is_empty());
}

#[test]
fn r4_open_at_last_epoch_resumes_after_the_root_sync() {
    let root = tempfile::tempdir().unwrap();
    let host = plain_host();
    host.medium.borrow_mut().counted = false;
    committed(&host, root.path(), 3);
    let inode = fs::metadata(slots_path(&host, root.path())).unwrap().ino();
    *host.fault.borrow_mut() = Some(Box::new(move |op| {
        matches!(op, NativeOp::Write(i, at, _) if *i == inode && *at >= HEADS * UNIT)
            .then_some(io::ErrorKind::Interrupted)
    }));
    let epoch = u64::MAX - 1;
    let stopped = host.open(root.path(), epoch);
    host.fault.borrow_mut().take();
    assert!(matches!(stopped, Err(Refusal::HostFailure(_))));
    let ops = changes(&host);
    assert!(matches!(ops.as_slice(), [
        NativeOp::Write(i, root, _), NativeOp::Sync(j), NativeOp::Write(k, head, _)
    ] if *i == inode && *j == inode && *k == inode && *root < HEADS * UNIT && *head >= HEADS * UNIT));
    let (selector, files) = selected(&Tree::take(root.path()).image()).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let slots = read_slots(&files["0"], store).unwrap();
    assert_eq!(slots.root.epoch, epoch);
    assert!(slots
        .heads
        .iter()
        .flatten()
        .all(|h| h.root < slots.root.generation));
    let writer = host.open(root.path(), epoch).unwrap();
    assert_eq!(all_rows(&writer).unwrap(), rows(3));
    host.close(writer).unwrap();
    assert_eq!(
        all_rows(&host.open(root.path(), epoch).unwrap()).unwrap(),
        rows(3)
    );
}

#[test]
fn r4_close_admits_head_generations_before_writing() {
    for (retained, durability) in [(1, Durability::Relaxed), (8, Durability::Strict)] {
        let root = tempfile::tempdir().unwrap();
        let host = plain_host();
        committed(&host, root.path(), retained);
        let mut writer = host.open(root.path(), 1).unwrap();
        writer.commit(&put(retained + 1), durability).unwrap();
        let crate::disk::Disk::Two(volume) = &writer.disk else {
            unreachable!()
        };
        {
            let mut volume = volume.borrow_mut();
            if durability == Durability::Strict {
                // A durable head already covers the strict group. Only the floor is due.
                let slot = volume.head_slot();
                volume.sync_head(slot).unwrap();
                assert!(volume.durable_covers(volume.ends().unwrap()));
            }
            volume.head_generation = u64::MAX - 2;
        }
        let before = Tree::take(root.path()).image();
        block_changes(&host);
        let result = host.close(writer);
        check_admission(&host, root.path(), before, result, Refusal::Full);
        assert_eq!(
            all_rows(&host.open(root.path(), 1).unwrap()).unwrap(),
            rows(retained + 1)
        );
    }
}

#[test]
fn r4_close_uses_the_last_head_pair_and_reopens() {
    let root = tempfile::tempdir().unwrap();
    let host = plain_host();
    host.medium.borrow_mut().counted = false;
    committed(&host, root.path(), 1);
    let mut writer = host.open(root.path(), 1).unwrap();
    writer.commit(&put(2), Durability::Relaxed).unwrap();
    let crate::disk::Disk::Two(volume) = &writer.disk else {
        unreachable!()
    };
    volume.borrow_mut().head_generation = u64::MAX - 3;
    host.close(writer).unwrap();
    let (selector, files) = selected(&Tree::take(root.path()).image()).unwrap();
    let head = exact_store_reader::native_head(&selector, &files["0"]).unwrap();
    assert_eq!(
        (head.generation, head.durable),
        (u64::MAX - 1, u64::MAX - 2)
    );
    changes(&host);
    let writer = host.open(root.path(), 1).unwrap();
    assert_eq!(all_rows(&writer).unwrap(), rows(2));
    host.close(writer).unwrap();
    assert!(changes(&host).is_empty());
}

#[test]
fn r4_restatement_admits_head_generations_before_writing() {
    let root = tempfile::tempdir().unwrap();
    let host = plain_host();
    committed(&host, root.path(), 1);
    stalled(&host, root.path(), 2);
    let path = slots_path(&host, root.path());
    let mut bytes = fs::read(&path).unwrap();
    let selector = fs::read(root.path().join("selector")).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let slots = read_slots(&bytes, store).unwrap();
    let (newest, oldest) = slots.view.class.unwrap();
    assert_eq!(newest, oldest);
    let mut head = slots.heads[newest].unwrap();
    head.generation = u64::MAX - 2;
    let at = (HEADS + newest) * UNIT;
    let unit = &mut bytes[at..at + UNIT];
    let layout = exact_store_web::native::head_layout(unit).unwrap();
    unit.copy_from_slice(&layout_slot_bytes(head, true, &layout));
    fs::write(path, bytes).unwrap();
    let before = Tree::take(root.path()).image();
    block_changes(&host);
    let result = host.open(root.path(), 1).map(drop);
    check_admission(&host, root.path(), before, result, Refusal::Full);
    let after = Tree::take(root.path()).image();
    assert_eq!(judge_tests::synced(&after, Seed::None).unwrap().0, rows(2));
}

#[test]
fn r4_recovery_admits_head_generations_before_writing() {
    for retained in [1, 8] {
        let root = tempfile::tempdir().unwrap();
        let host = plain_host();
        host.medium.borrow_mut().counted = false;
        committed(&host, root.path(), retained);

        let path = slots_path(&host, root.path());
        let mut bytes = fs::read(&path).unwrap();
        let selector = fs::read(root.path().join("selector")).unwrap();
        let store = read_selector(&selector).unwrap().store;
        let slots = read_slots(&bytes, store).unwrap();
        let (newest, mut head) = slots
            .heads
            .into_iter()
            .enumerate()
            .filter_map(|(i, head)| Some((i, head?)))
            .max_by_key(|(_, head)| head.generation)
            .unwrap();
        assert!(!head.synced);
        head.generation = u64::MAX - 3;
        let at = (HEADS + newest) * UNIT;
        let unit = &mut bytes[at..at + UNIT];
        let layout = exact_store_web::native::head_layout(unit).unwrap();
        unit.copy_from_slice(&layout_slot_bytes(head, true, &layout));
        fs::write(path, bytes).unwrap();

        let mut writer = host.open(root.path(), 1).unwrap();
        assert!(changes(&host).is_empty(), "the clean open is write-free");
        writer
            .commit(&put(retained + 1), Durability::Strict)
            .unwrap();
        let before = Tree::take(root.path()).image();
        let (selector, files) = selected(&before).unwrap();
        let head = exact_store_reader::native_head(&selector, &files["0"]).unwrap();
        assert_eq!(head.generation, u64::MAX - 2);
        assert_eq!(
            judge_tests::synced(&before, Seed::None).unwrap().0,
            rows(retained + 1)
        );

        block_changes(&host);
        let result = host.close(writer);
        check_admission(&host, root.path(), before.clone(), result, Refusal::Full);

        for _ in 0..2 {
            block_changes(&host);
            let result = host.open(root.path(), 1).map(drop);
            check_admission(&host, root.path(), before.clone(), result, Refusal::Full);
            let after = Tree::take(root.path()).image();
            assert_eq!(
                judge_tests::synced(&after, Seed::None).unwrap().0,
                rows(retained + 1)
            );
        }
    }
}
