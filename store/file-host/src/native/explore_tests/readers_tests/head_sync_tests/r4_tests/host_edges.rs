use super::frontiers::{Frontiers::End, History, Stop::Returned, Visits};
use super::*;

#[test]
fn r4_reader_keeps_the_returned_close_when_its_witness_is_lost() {
    let mut h = History::start();
    let mut visits = Visits::default();
    h.begin_close(2, Returned, &mut visits, End);
    let mut image = h.without_witness(&mut visits, "returned close with O and D intact");
    let before = image.clone();
    assert_eq!(judge_tests::synced(&image, Seed::None).unwrap().0, rows(2));
    assert!(image == before);

    let (selector, files) = selected(&image).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let slots = read_slots(&files["0"], store).unwrap();
    let (newest, oldest) = slots.view.class.unwrap();
    assert_eq!(newest, oldest);
    let at = (HEADS + newest) * UNIT;
    let name = exact_store_reader::native_directory(PARTITION, &selector).unwrap();
    image.get_mut(&format!("{name}/0")).unwrap()[at..at + UNIT].fill(0);
    assert_eq!(judge_tests::synced(&image, Seed::None).unwrap().0, rows(1));
}

#[test]
fn r4_a_flagged_head_with_its_predecessor_gone_opens_without_head_work() {
    let mut h = History::start();
    let mut visits = Visits::default();
    h.begin_close(2, Returned, &mut visits, End);
    let cut = h
        .reboot_images(&mut visits, "returned close, torn witness")
        .into_iter()
        .find(|image| {
            let (selector, files) = selected(image).unwrap();
            let store = read_selector(&selector).unwrap().store;
            let s = read_slots(&files["0"], store).unwrap();
            let newest = s
                .heads
                .iter()
                .flatten()
                .max_by_key(|head| head.generation)
                .unwrap();
            newest.synced && s.view.class.is_none()
        })
        .expect("a torn witness must be able to destroy D while leaving H");
    let next = h.reboot(&cut);
    let writer = next.host.open(next.root.path(), 1).unwrap();
    assert!(changes(&next.host).is_empty());
    assert_eq!(all_rows(&writer).unwrap(), rows(2));
}

#[test]
fn r4_reader_uses_the_durable_root_if_a_newer_heads_file_is_missing() {
    let mut h = History::start();
    let mut visits = Visits::default();
    let mut writer = h.continue_open(&mut visits, End);
    h.offer(&mut writer, 2, Durability::Strict, &mut visits, End);
    drop(writer);
    crate::native::opens_tests::dirty_tail(h.root.path(), &h.host);
    assert!(h
        .open(frontiers::Stop::BeforeWitness, &mut visits, End)
        .is_none());
    let (selector, mut files) = selected(&Tree::take(h.root.path()).image()).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let slots = read_slots(&files["0"], store).unwrap();
    let newest = slots.heads[slots.view.class.unwrap().0].unwrap();
    let prior = slots.heads[slots.view.durable.unwrap()].unwrap();
    assert_ne!(newest.files[1], prior.files[1]);
    let read = |files: &Image| exact_store_reader::read_native_synced(PARTITION, &selector, files);
    let Outcome::Store(latest) = read(&files) else {
        panic!("the advertised replacement must be readable");
    };
    assert_eq!(latest.rows, rows(2));

    assert!(files.remove(&newest.log_name(1)).is_some());
    let fallback = read(&files);
    assert!(matches!(&fallback, Outcome::Store(s) if s.rows == rows(1)));
    let mut reads = 0;
    let moving = exact_store_reader::read_native_moving(
        PARTITION,
        &selector,
        exact_store_reader::NATIVE_READ_ATTEMPTS,
        || {
            reads += 1;
            files.clone()
        },
    );
    assert_eq!((moving, reads), (fallback, 3));
}

#[test]
fn r4_close_syncs_a_floor_that_an_ordinary_head_already_advertises() {
    let mut h = History::start();
    let mut visits = Visits::default();
    let mut writer = h.continue_open(&mut visits, End);
    let value = vec![2; (64 << 10) + 1];
    let batch = Batch::new([Operation::Put(vec![2], value.clone())]).unwrap();
    writer.commit(&batch, Durability::Strict).unwrap();
    for _ in 0..8 {
        assert_eq!(writer.get(&[1]).unwrap(), Some(vec![1; 5]));
    }
    changes(&h.host).iter().for_each(|op| h.medium.step(op));
    writer.disk.head().unwrap();
    let advertised = changes(&h.host);
    assert_eq!(
        (count(&advertised).writes, count(&advertised).barriers),
        (1, 0)
    );
    advertised.iter().for_each(|op| h.medium.step(op));

    h.host.close(writer).unwrap();
    let closed = changes(&h.host);
    assert_eq!((count(&closed).writes, count(&closed).barriers), (2, 1));
    closed.iter().for_each(|op| h.medium.step(op));
    let mut images = 0;
    h.medium.images(h.root.path(), |image| {
        let (found, _) = judge_tests::synced(&image, Seed::None).unwrap();
        assert_eq!(found, vec![(vec![1], vec![1; 5]), (vec![2], value.clone())]);
        images += 1;
    });
    assert!(images > 1);
    println!("close of an advertised floor: {images} cut visits");
}

const CHILD_PATH: &str = "EXACT_R4_READER_TEST_PATH";
const CHILD_FLOOR: &str = "EXACT_R4_READER_TEST_FLOOR";

fn child_read(image: &Image, floor: u8) {
    let root = materialize(image);
    let test = concat!(
        module_path!(),
        "::r4_recovery_creation_and_retirement_cut_frontiers"
    );
    let test = test.split_once("::").unwrap().1;
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--include-ignored", "--exact", test])
        .env(CHILD_PATH, root.path())
        .env(CHILD_FLOOR, floor.to_string())
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}",
        String::from_utf8_lossy(&output.stdout),
    );
}

fn cut_at(h: &History, visits: &mut Visits, name: &str, count: &mut usize) {
    let before = h.medium.sampled();
    let mut first = None;
    let mut visit = 0;
    h.medium.images(h.root.path(), |image| {
        visit += 1;
        visits.check(&image, h, name, visit);
        if first.is_none() && image.contains_key("selector") {
            first = Some(image);
        }
    });
    visits.sampled += h.medium.sampled() - before;
    if let Some(image) = first {
        child_read(&image, h.floors.close);
        *count += 1;
    }
}

/// Judge both sides of each file-0 write or barrier, and each copy, unlink and
/// directory barrier that makes a log replacement visible.
fn replay(
    h: &mut History,
    ops: &[NativeOp],
    visits: &mut Visits,
    name: &str,
) -> (usize, usize, usize) {
    let (mut head_writes, mut barriers, mut processes) = (0, 0, 0);
    for op in ops {
        let at_head = match op {
            NativeOp::Write(ino, _, _) if *ino == h.inode => {
                head_writes += 1;
                true
            }
            NativeOp::Sync(ino) if *ino == h.inode => {
                barriers += 1;
                true
            }
            NativeOp::Create(..)
            | NativeOp::Rename(..)
            | NativeOp::Directory(_)
            | NativeOp::Unlink(_) => true,
            _ => false,
        };
        if at_head {
            cut_at(h, visits, name, &mut processes);
        }
        h.medium.step(op);
        if at_head {
            cut_at(h, visits, name, &mut processes);
        }
    }
    (head_writes, barriers, processes)
}

fn recovery_after_failed_log_sync(visits: &mut Visits) {
    let mut h = History::start();
    let mut writer = h.continue_open(visits, End);
    let slots = h.inode;
    *h.host.fault.borrow_mut() = Some(Box::new(move |op| match op {
        NativeOp::Sync(ino) if *ino != slots => Some(io::ErrorKind::Other),
        _ => None,
    }));
    assert!(matches!(
        writer.commit(&put(2), Durability::Strict),
        Err(Refusal::HostFailure(_))
    ));
    let mut failed = changes(&h.host);
    let Some(NativeOp::Sync(log)) = failed.pop() else {
        panic!("the log barrier must be the failing operation");
    };
    failed.iter().for_each(|op| h.medium.step(op));
    h.medium.lose(log);
    drop(writer);
    let mut writer = h.host.open(h.root.path(), 1).unwrap();
    assert_eq!(all_rows(&writer).unwrap(), rows(2));
    let recovered = changes(&h.host);
    assert!(recovered.iter().any(|op| matches!(op, NativeOp::Unlink(_))));
    let recovery = replay(
        &mut h,
        &recovered,
        visits,
        "recover after lost log writeback",
    );
    visits.returned_open(&mut h, &writer);
    h.cuts(visits, "open returned after lost log writeback");
    h.offer(&mut writer, 3, Durability::Relaxed, visits, End);
    h.host.close(writer).unwrap();
    let closed = changes(&h.host);
    let close = replay(&mut h, &closed, visits, "close after recovery");
    h.floors.close = 3;
    let mut processes = 0;
    cut_at(&h, visits, "close returned after recovery", &mut processes);
    assert_eq!(processes, 1);
    let writer = h.host.open(h.root.path(), 1).unwrap();
    assert!(changes(&h.host).is_empty());
    assert_eq!(all_rows(&writer).unwrap(), rows(3));
    visits.returned_open(&mut h, &writer);
    cut_at(
        &h,
        visits,
        "clean open after recovery and close",
        &mut processes,
    );
    assert_eq!(
        (recovery.0, recovery.1, close.0, close.1, processes),
        (3, 2, 2, 1, 2)
    );
    println!(
        "failed log sync: recovery {recovery:?}, close {close:?}, final reader runs {processes}"
    );
}

fn first_heads(visits: &mut Visits) {
    let root = tempfile::tempdir().unwrap();
    let base = Tree::take(root.path());
    let host = plain_host().with_draws(101);
    let writer = host.create(root.path(), 0, 1).unwrap();
    let creation = changes(&host);
    let mut h = History::from_tree(root, host);
    h.medium = base.model();
    let created = replay(&mut h, &creation, visits, "creation");
    assert_eq!((created.0, created.1), (5, 2));
    assert!(created.2 > 0);
    visits.returned_open(&mut h, &writer);
    h.cuts(visits, "creation returned");
    drop(writer);

    let writer = h.host.open(h.root.path(), 2).unwrap();
    let certified = changes(&h.host);
    assert_eq!(all_rows(&writer).unwrap(), rows(0));
    let certified = replay(&mut h, &certified, visits, "certification");
    assert_eq!((certified.0, certified.1), (3, 2));
    assert!(certified.2 > 0);
    visits.returned_open(&mut h, &writer);
    h.cuts(visits, "higher-epoch open returned");

    let (selector, files) = selected(&Tree::take(h.root.path()).image()).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let s = read_slots(&files["0"], store).unwrap();
    let root = s.roots[s.anchor].unwrap().generation;
    let first = s
        .heads
        .iter()
        .flatten()
        .filter(|head| head.root == root)
        .min_by_key(|head| head.generation)
        .unwrap();
    let durable = s.heads[s.view.durable.unwrap()].unwrap();
    assert_eq!(first.generation, durable.generation);
    println!("first heads: creation {created:?}, certification {certified:?}");
}

fn retries_with_the_anchor_as_predecessor(visits: &mut Visits) {
    let mut h = History::start();
    let mut writer = h.host.open(h.root.path(), 2).unwrap();
    let certified = changes(&h.host);
    replay(
        &mut h,
        &certified,
        visits,
        "certification before a stopped close",
    );
    visits.returned_open(&mut h, &writer);
    h.cuts(visits, "higher-epoch open before a stopped close returned");
    let (selector, files) = selected(&Tree::take(h.root.path()).image()).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let s = read_slots(&files["0"], store).unwrap();
    let predecessor = s.view.durable.unwrap();
    let first = s.heads[predecessor].unwrap();
    assert_eq!(first.root, s.root.generation);
    assert_eq!(
        s.heads
            .iter()
            .flatten()
            .filter(|head| head.root == first.root)
            .map(|head| head.generation)
            .min(),
        Some(first.generation),
    );

    h.offer(&mut writer, 2, Durability::Relaxed, visits, End);
    h.close(writer, frontiers::Stop::BeforeSync, visits, End);
    let (_, files) = selected(&Tree::take(h.root.path()).image()).unwrap();
    let s = read_slots(&files["0"], store).unwrap();
    let (newest, oldest) = s.view.class.unwrap();
    let original = s.heads[oldest].unwrap();
    assert_eq!(newest, oldest);
    assert_eq!(s.view.durable, Some(predecessor));
    let ino = h.inode;
    let mut scratch = None;
    for _ in 0..3 {
        *h.host.fault.borrow_mut() = Some(Box::new(move |op| {
            matches!(op, NativeOp::Sync(i) if *i == ino).then_some(io::ErrorKind::Interrupted)
        }));
        assert!(matches!(
            h.host.open(h.root.path(), 2),
            Err(Refusal::HostFailure(_))
        ));
        let mut ops = changes(&h.host);
        assert!(matches!(ops.pop(), Some(NativeOp::Sync(i)) if i == ino));
        assert_eq!(ops.len(), 1);
        let NativeOp::Write(_, offset, _) = &ops[0] else {
            unreachable!()
        };
        assert_eq!(*offset, *scratch.get_or_insert(*offset));
        replay(
            &mut h,
            &ops,
            visits,
            "stopped restatement with F equal to D",
        );
        let (_, files) = selected(&Tree::take(h.root.path()).image()).unwrap();
        let s = read_slots(&files["0"], store).unwrap();
        assert_eq!(s.heads[predecessor], Some(first));
        assert_eq!(s.heads[oldest], Some(original));
        assert_eq!(s.view.class, Some((offset / UNIT - HEADS, oldest)));
    }
    let writer = h.host.open(h.root.path(), 2).unwrap();
    assert_eq!(all_rows(&writer).unwrap(), rows(2));
    let resolved = changes(&h.host);
    assert_eq!(resolved.len(), 3);
    assert!(matches!(resolved[0], NativeOp::Write(_, offset, _) if Some(offset) == scratch));
    assert!(matches!(resolved[1], NativeOp::Sync(ino) if ino == h.inode));
    assert!(matches!(&resolved[2], NativeOp::Write(_, offset, bytes)
        if *offset != (HEADS + predecessor) * UNIT && Some(*offset) != scratch
            && !read_head(bytes, store).unwrap().synced));
    replay(
        &mut h,
        &resolved,
        visits,
        "returned restatement with F equal to D",
    );
    visits.returned_open(&mut h, &writer);
    h.cuts(visits, "restatement with F equal to D returned");
}

fn file_retirement(visits: &mut Visits) {
    let mut h = History::start();
    let mut writer = h.continue_open(visits, End);
    h.offer(&mut writer, 2, Durability::Strict, visits, End);
    drop(writer);
    // A nonzero tail makes recovery replace the log holding both strict rows.
    let torn = crate::native::opens_tests::dirty_tail(h.root.path(), &h.host);
    h.medium.step(&torn);
    let writer = h.host.open(h.root.path(), 1).unwrap();
    let recovered = changes(&h.host);
    let at = recovered
        .iter()
        .position(|op| matches!(op, NativeOp::Unlink(_)))
        .unwrap();
    let Some(NativeOp::Unlink(old)) = recovered.get(at) else {
        unreachable!()
    };
    assert!(!old.exists());
    assert_eq!(all_rows(&writer).unwrap(), rows(2));
    let last_head = recovered[..at]
        .iter()
        .rposition(
            |op| matches!(op, NativeOp::Write(i, pos, _) if *i == h.inode && *pos >= HEADS * UNIT),
        )
        .unwrap();
    let (_, files) = selected(&Tree::take(h.root.path()).image()).unwrap();
    let store = read_selector(&fs::read(h.root.path().join("selector")).unwrap())
        .unwrap()
        .store;
    let NativeOp::Write(_, _, bytes) = &recovered[last_head] else {
        unreachable!()
    };
    assert!(
        !read_head(bytes, store).unwrap().synced,
        "retirement follows the witness"
    );
    assert_eq!(files["0"].len(), SLOTS * UNIT);
    let counted = replay(&mut h, &recovered, visits, "recovery retires the old log");
    visits.returned_open(&mut h, &writer);
    h.cuts(visits, "open that retires the old log returned");
    assert_eq!((counted.0, counted.1), (3, 2));
    println!("file retirement: {counted:?} writes to file 0, barriers on file 0, reader processes");
}

#[test]
#[ignore = "starts a reader process on each readable creation, recovery and retirement frontier"]
fn r4_recovery_creation_and_retirement_cut_frontiers() {
    if let Some(path) = std::env::var_os(CHILD_PATH).map(PathBuf::from) {
        let floor = std::env::var(CHILD_FLOOR).unwrap().parse().unwrap();
        let image = Tree::take(&path).image();
        let found = judge_tests::synced(&image, Seed::None).unwrap().0;
        assert!(rows(floor).iter().all(|row| found.contains(row)));
        assert!(Tree::take(&path).image() == image);
        return;
    }
    for (name, run) in [
        (
            "failed log sync",
            recovery_after_failed_log_sync as fn(&mut Visits),
        ),
        ("first heads", first_heads),
        ("file retirement", file_retirement),
        (
            "shared anchor and durable slot",
            retries_with_the_anchor_as_predecessor,
        ),
    ] {
        let started = Instant::now();
        let mut visits = Visits::default();
        run(&mut visits);
        visits.finish(name, started);
    }
}

#[test]
fn r4_head_writer_refuses_an_unresolved_class_without_writing() {
    let root = tempfile::tempdir().unwrap();
    let host = plain_host();
    committed(&host, root.path(), 1);
    stalled(&host, root.path(), 2);
    let selector = read_selector(&fs::read(root.path().join("selector")).unwrap()).unwrap();
    let mut volume = Volume::load(
        host.active(root.path()).unwrap(),
        selector,
        host.lock(root.path()).unwrap(),
        host.names(),
        1,
    )
    .unwrap();
    assert!(volume.head_resolution.is_some());
    assert!(changes(&host).is_empty());
    let before = Tree::take(root.path()).image();

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        volume.write_head(volume.head_slot())
    }));
    let remedy = "resolve the native head class before writing a head";
    match outcome {
        Ok(result) => {
            let refusal = result.expect_err("an unresolved class must refuse a head write");
            assert_eq!(refusal.kind(), io::ErrorKind::InvalidData);
            assert_eq!(refusal.to_string(), remedy);
        }
        Err(panic) => {
            let text = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied());
            assert_eq!(text, Some(remedy));
        }
    }
    assert!(changes(&host).is_empty());
    assert!(Tree::take(root.path()).image() == before);
}

fn check_refusal(
    host: &NativeDirectory,
    root: &Path,
    expected: Refusal,
    rule: exact_store_reader::Rule,
) {
    let before = Tree::take(root).image();
    let (selector, files) = selected(&before).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let writer = host.open(root, 1).err();
    assert!(changes(host).is_empty());
    assert!(Tree::take(root).image() == before);
    let reader = Outcome::CannotRecover(rule);
    let inspected = exact_store_reader::native_head(&selector, &files["0"]);
    assert_eq!(
        (
            writer,
            read_slots(&files["0"], store).err(),
            read_native(PARTITION, &selector, &files),
            exact_store_reader::read_native_synced(PARTITION, &selector, &files),
            inspected,
        ),
        (
            Some(expected.clone()),
            Some(expected),
            reader.clone(),
            reader,
            None
        ),
    );
}

#[test]
fn r4_entry_points_refuse_exhausted_counters_above_a_valid_head() {
    for counter in ["epoch", "last commit"] {
        let h = History::start();
        let path = slots_path(&h.host, h.root.path());
        let selector = fs::read(h.root.path().join("selector")).unwrap();
        let store = read_selector(&selector).unwrap().store;
        let mut bytes = fs::read(&path).unwrap();
        let slots = read_slots(&bytes, store).unwrap();
        let mut root = slots.root;
        root.generation += 1;
        if counter == "epoch" {
            root.epoch = u64::MAX;
        } else {
            root.commit = u64::MAX;
        }
        let scratch = slots.roots.iter().position(Option::is_none).unwrap();
        bytes[scratch * UNIT..(scratch + 1) * UNIT].copy_from_slice(&layout_slot_bytes(
            root,
            false,
            &slots.layout,
        ));
        fs::write(path, bytes).unwrap();

        check_refusal(
            &h.host,
            h.root.path(),
            damage(&format!("the {counter} cannot advance")),
            exact_store_reader::Rule::Sequence,
        );
    }
}

#[test]
fn r4_entry_points_refuse_a_foreign_root() {
    let h = History::start();
    let path = slots_path(&h.host, h.root.path());
    let selector = fs::read(h.root.path().join("selector")).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let mut bytes = fs::read(&path).unwrap();
    let slots = read_slots(&bytes, store).unwrap();
    let index = slots
        .roots
        .iter()
        .position(|r| *r == Some(slots.root))
        .unwrap();
    let unit = &mut bytes[index * UNIT..(index + 1) * UNIT];
    let mut foreign = slots.root;
    foreign.store ^= 1;
    let mut layout = slots.layout;
    layout.store = foreign.store;
    unit.copy_from_slice(&layout_slot_bytes(foreign, false, &layout));
    assert_eq!(exact_store_web::native::read_root(unit), Some(foreign));
    fs::write(path, bytes).unwrap();

    check_refusal(
        &h.host,
        h.root.path(),
        damage("root does not identify the selected store"),
        exact_store_reader::Rule::Manifest,
    );
}

#[test]
fn r4_entry_points_refuse_a_head_above_every_root() {
    let h = History::start();
    let path = slots_path(&h.host, h.root.path());
    let selector = fs::read(h.root.path().join("selector")).unwrap();
    let store = read_selector(&selector).unwrap().store;
    let mut bytes = fs::read(&path).unwrap();
    let slots = read_slots(&bytes, store).unwrap();
    let (index, mut head) = slots
        .heads
        .into_iter()
        .enumerate()
        .filter_map(|(i, h)| Some((i, h?)))
        .max_by_key(|(_, h)| h.generation)
        .unwrap();
    let at = (HEADS + index) * UNIT;
    let unit = &mut bytes[at..at + UNIT];
    let layout = exact_store_web::native::head_layout(unit).unwrap();
    head.root = slots.root.generation + 1;
    unit.copy_from_slice(&layout_slot_bytes(head, true, &layout));
    fs::write(path, bytes).unwrap();

    check_refusal(
        &h.host,
        h.root.path(),
        damage("a head names a root above every valid root slot: the root slot was damaged"),
        exact_store_reader::Rule::Manifest,
    );
}

#[test]
fn r4_failed_close_witness_keeps_its_rows_before_and_after_a_cut() {
    let mut h = History::start();
    let mut visits = Visits::default();
    h.begin_close(2, frontiers::Stop::BeforeWitness, &mut visits, End);
    let images = h.reboot_images(&mut visits, "close fails writing its witness");
    assert_eq!(images.len(), 1, "the head barrier carried all prior writes");
    let image = images.first().unwrap();
    let (selector, files) = selected(image).unwrap();
    let store = read_selector(&selector).unwrap().store;
    assert!(read_slots(&files["0"], store).unwrap().view.class.is_some());
    let restarted = h.reboot(image);

    for history in [&h, &restarted] {
        let writer = history.host.open(history.root.path(), 1).unwrap();
        assert_eq!(all_rows(&writer).unwrap(), rows(2));
    }
}

#[test]
fn r4_reopen_resolves_head_class_with_overflow_run_file_list() {
    use exact_store_web::native::runs::{list, RunFile};

    let root = tempfile::tempdir().unwrap();
    let host = plain_host();
    committed(&host, root.path(), 1);
    stalled(&host, root.path(), 2);

    let dir = host.active(root.path()).unwrap();
    let selector_bytes = fs::read(root.path().join("selector")).unwrap();
    let selector = read_selector(&selector_bytes).unwrap();
    let path = dir.join("0");
    let mut bytes = fs::read(&path).unwrap();
    let slots = read_slots(&bytes, selector.store).unwrap();
    let (newest_idx, _) = slots.view.class.expect("stalled head class");

    // Build an overflow run-file list with 100 overflow entries and 70 inline entries (K < M).
    let list_file_no = slots.root.next;
    let list_file_id = 0x5eed_0000_0000_0001u64;
    let mut list_file_bytes =
        exact_store_web::native::run_header(selector.store, list_file_id, false);
    list_file_bytes.resize(UNIT, 0);
    let overflow_files: Vec<RunFile> = (0..100u32)
        .map(|i| RunFile {
            number: list_file_no + 1 + i,
            id: 0x5eed_1000 + u64::from(i),
            end: (UNIT * 2) as u64,
            referenced: 0,
            values: false,
        })
        .collect();
    let inline_files: Vec<RunFile> = (0..70u32)
        .map(|i| RunFile {
            number: list_file_no + 101 + i,
            id: 0x5eed_2000 + u64::from(i),
            end: (UNIT * 2) as u64,
            referenced: 0,
            values: false,
        })
        .collect();
    let mut write_page = |page: &[u8]| {
        let offset = list_file_bytes.len() as u64;
        list_file_bytes.extend_from_slice(page);
        Ok((list_file_no, offset))
    };
    let tree = list::rebuild(
        &list::Tree::default(),
        overflow_files.clone(),
        selector.store,
        &|_| false,
        &mut write_page,
    )
    .unwrap();
    fs::write(dir.join(format!("r{list_file_no}")), &list_file_bytes).unwrap();

    let mut full_layout = slots.layout.clone();
    full_layout.files.push(RunFile {
        number: list_file_no,
        id: list_file_id,
        end: list_file_bytes.len() as u64,
        referenced: 0,
        values: false,
    });
    full_layout.files.extend(overflow_files);
    full_layout.files.extend(inline_files);
    full_layout.files.sort_unstable_by_key(|f| f.number);
    full_layout.list = tree;
    assert!(exact_store_web::native::fits(&full_layout));

    let next_num = full_layout.files.last().unwrap().number + 1;
    let root_idx = slots
        .roots
        .iter()
        .position(|r| *r == Some(slots.root))
        .unwrap();
    let mut updated_root = slots.root;
    updated_root.next = next_num;
    bytes[root_idx * UNIT..(root_idx + 1) * UNIT].copy_from_slice(&layout_slot_bytes(
        updated_root,
        false,
        &full_layout,
    ));
    let head_at = (HEADS + newest_idx) * UNIT;
    let mut updated_head = slots.heads[newest_idx].unwrap();
    updated_head.next = next_num;
    bytes[head_at..head_at + UNIT].copy_from_slice(&layout_slot_bytes(
        updated_head,
        true,
        &full_layout,
    ));
    fs::write(&path, &bytes).unwrap();

    let writer = host.open(root.path(), 1).unwrap();
    assert_eq!(all_rows(&writer).unwrap(), rows(2));
}
