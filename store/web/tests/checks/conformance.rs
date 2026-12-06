use super::*;
use exact_store_api::Operation;
use exact_store_conformance::{drive, named_answers, same_epoch_answers};

struct WithMaintenance {
    driver: Driver,
    published: Rc<Cell<usize>>,
}

struct Maintained {
    store: WebStore<CountedFiles>,
    published: Rc<Cell<usize>>,
}

impl Maintained {
    fn serve(&self) {
        let files = self.store.files.borrow();
        serve(&files.disk, &self.store, files.writers.borrow().len() == 1);
    }
}

impl StoreDirectory for WithMaintenance {
    type Handle = Maintained;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Maintained, Refusal> {
        let store = Maintained {
            store: self.driver.open(dir, epoch)?,
            published: self.published.clone(),
        };
        store.serve();
        Ok(store)
    }

    fn open_next(&self, dir: &Path) -> Result<(Maintained, Epoch), Refusal> {
        let (store, epoch) = self.driver.open_next(dir)?;
        let store = Maintained {
            store,
            published: self.published.clone(),
        };
        store.serve();
        Ok((store, epoch))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        Ok(self
            .driver
            .open_next_when(dir, admit)?
            .map(|(store, epoch)| {
                let store = Maintained {
                    store,
                    published: self.published.clone(),
                };
                store.serve();
                (store, epoch)
            }))
    }

    fn close(&self, store: Maintained) -> Result<(), Refusal> {
        self.driver.close(store.store)
    }

    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        self.driver.destroy(dir)
    }
}

impl Store for Maintained {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.store.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.store.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.store.range(range, visit)
    }

    fn commit(&mut self, batch: &Batch, mode: Durability) -> Result<(), Refusal> {
        self.store.commit(batch, mode)?;
        self.serve();
        Ok(())
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        let previous = self.store.state.runs[0];
        let owes = self.store.maintain()?;
        if self.store.state.runs[0] != previous {
            self.published.set(self.published.get() + 1);
        }
        self.serve();
        Ok(owes)
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.store.space()
    }
}

fn seeds(seeds: u64) {
    let start = std::time::Instant::now();
    let mut publications = 0;
    for seed in 0..seeds {
        let mut driver = Driver::new(TestHost::default());
        driver.inner.options.freeze_bytes = 1;
        driver.inner.options.slice_bytes = 256 * 1024;
        let factory = WithMaintenance {
            driver,
            published: Rc::new(Cell::new(0)),
        };
        drive(&factory, Path::new("web"), seed, 400)
            .unwrap_or_else(|difference| panic!("{difference}"));
        let cycles = factory.published.get();
        assert!(cycles >= 4, "seed {seed} completed only {cycles} rewrites");
        publications += cycles;
    }
    println!(
        "web: {seeds} seeds, {} generated and {} scripted steps, {publications} publications, {:?} wall",
        seeds * 400,
        seeds * 4,
        start.elapsed()
    );
}

#[test]
fn web_against_reference() {
    seeds(8);
}

#[test]
fn web_named_answers() {
    named_answers(&Driver::new(TestHost::default()), Path::new("answers"));
}

#[test]
fn seeded_duplicate_writer() {
    let dir = Path::new("answers");
    let seeded = directory(TestHost::default(), Defect::DuplicateWriter);
    let failure = same_epoch_answers(&seeded, dir).unwrap_err();
    println!("{failure}");
    assert_eq!(failure.operation, "same-epoch read through second handle");
}

#[test]
fn failed_open_releases_its_writer_claim() {
    let dir = Path::new("");
    let disk = Files::default();
    let directory = Driver::new(TestHost::with_disk(disk.clone()));
    // Refuse the first manifest write, after acquiring the epoch.
    disk.fail_at(5, FileRefusal::NoSpace);
    assert!(matches!(directory.open(dir, 1), Err(Refusal::Full)));
    assert_eq!(directory.host.counts.get().writes, 1);
    let writer = directory.open(dir, 1).unwrap();
    let before = disk.crash();
    assert!(matches!(directory.open(dir, 1), Err(Refusal::Busy)));
    assert_eq!(disk.crash(), before);
    drop(writer);
    assert!(directory.open(dir, 1).is_ok());
}

fn repeat_failed_write(defect: Defect) -> Result<(), &'static str> {
    let dir = Path::new("");
    let disk = Files::default();
    let directory = directory(TestHost::with_disk(disk.clone()), defect);
    let mut writer = directory.open(dir, 1).unwrap();
    let before = directory.host.counts.get();
    // Two lengths and two reads fence the following log write.
    disk.fail_at(before.total() as usize + 5, FileRefusal::NoSpace);
    let batch = Batch::new([Operation::Put(vec![1], vec![7])]).unwrap();
    let uncertain = Err(Refusal::HostFailure(UNCERTAIN_SPACE.into()));
    assert_eq!(writer.commit(&batch, Durability::Strict), uncertain);
    let stopped = directory.host.counts.get();
    assert_eq!(stopped.writes, before.writes + 1);
    assert_eq!(stopped.flushes, before.flushes);
    if writer.commit(&batch, Durability::Strict) != uncertain {
        return Err("stopped writer changed its refusal");
    }
    assert_eq!(directory.host.counts.get(), stopped);
    assert_eq!(writer.get(&[1]), Ok(None));
    directory.close(writer).unwrap();
    let mut writer = directory.open(dir, 1).unwrap();
    assert_eq!(writer.commit(&batch, Durability::Strict), Ok(()));
    assert_eq!(writer.get(&[1]), Ok(Some(vec![7])));
    Ok(())
}

#[test]
fn failed_writer_repeats_its_refusal() {
    repeat_failed_write(Defect::None).unwrap();
}

#[test]
fn seeded_forgotten_refusal() {
    let failure = repeat_failed_write(Defect::ForgetRefusal).unwrap_err();
    println!("{failure}");
    assert_eq!(failure, "stopped writer changed its refusal");
    let seeded = directory(TestHost::default(), Defect::ForgetRefusal);
    let failure = drive(&seeded, Path::new("web"), 0, 400).unwrap_err();
    println!("{failure}");
    assert_eq!(failure.operation, "repeated superseded commit");
}

#[test]
#[ignore = "longer byte-store comparison"]
fn hourly_web_against_reference() {
    seeds(200);
}

#[test]
fn seeded_range_order() {
    let test = |defect| {
        drive(
            &directory(TestHost::default(), defect),
            Path::new("web"),
            0,
            400,
        )
    };
    test(Defect::None).unwrap();
    let failure = test(Defect::ForwardOnly).expect_err("accepted a forward-only range");
    println!("{failure}");
    assert_eq!(failure.operation, "range with reads");
}

#[test]
fn seeded_lower_epoch() {
    let test = |defect| {
        drive(
            &directory(TestHost::default(), defect),
            Path::new("web"),
            0,
            400,
        )
    };
    test(Defect::None).unwrap();
    let failure = test(Defect::LowerEpoch).expect_err("accepted a lower epoch");
    println!("{failure}");
    assert_eq!(failure.operation, "lower epoch open");
}

fn aborted_publication(defect: Defect) -> Result<(), &'static str> {
    let dir = Path::new("");
    let disk = Files::default();
    let directory = directory(TestHost::with_disk(disk.clone()), defect);
    let mut writer = directory.open(dir, 1).unwrap();
    writer
        .commit(
            &Batch::new([Operation::Put(vec![1], vec![7])]).unwrap(),
            Durability::Strict,
        )
        .unwrap();
    directory.close(writer).unwrap();
    directory.close(directory.open(dir, 2).unwrap()).unwrap();

    let start = directory.host.counts.get();
    directory.close(directory.open(dir, 2).unwrap()).unwrap();
    let end = directory.host.counts.get();
    // Start from a fresh image so host call indices are local to this open.
    let image = disk.crash().resolve("-").unwrap();
    let disk = Files::from_image(image);
    let directory = super::directory(TestHost::with_disk(disk.clone()), defect);
    let calls = end.total() - start.total();
    // The higher epoch adds its publication write and flush after recovery.
    disk.fail_at(calls as usize + 2, FileRefusal::NoSpace);
    assert!(matches!(directory.open(dir, 3), Err(Refusal::Full)));
    for (image, _) in disk.crash().states(0, 96, 16).images {
        let fresh = Driver::new(TestHost::with_disk(Files::from_image(image)));
        if !matches!(
            fresh.open(dir, 1),
            Err(Refusal::Superseded {
                recorded: 2 | 3,
                ..
            })
        ) {
            return Err("interrupted publication lost the latest recorded epoch");
        }
        assert_eq!(fresh.open(dir, 3).unwrap().get(&[1]), Ok(Some(vec![7])));
    }
    Ok(())
}

#[test]
fn seeded_overwrite_manifest() {
    aborted_publication(Defect::None).unwrap();
    let failure = aborted_publication(Defect::OverwriteManifest).unwrap_err();
    println!("{failure}");
    assert_eq!(
        failure,
        "interrupted publication lost the latest recorded epoch"
    );
}

#[test]
fn destroy_returns_a_zeroed_manifest_slot() {
    let dir = Path::new("");
    let mut disk = Files::default();
    let directory = Driver::new(TestHost::with_disk(disk.clone()));
    directory.close(directory.open(dir, 1).unwrap()).unwrap();
    let length = disk.len(0).unwrap();
    disk.write(0, 0, &vec![0; length as usize]).unwrap();
    disk.flush(0).unwrap();
    directory.close(directory.open(dir, 1).unwrap()).unwrap();
    directory.destroy(dir).unwrap();
    assert_eq!(disk.present(), [0, 1]);
    let mut new = directory.open(dir, 0).unwrap();
    new.commit(&Batch::default(), Durability::Strict).unwrap();
}

#[test]
fn older_foreign_manifest_does_not_hide_the_live_store() {
    let dir = Path::new("");
    let mut disk = Files::default();
    let directory = Driver::new(TestHost::with_disk(disk.clone()));
    let mut writer = directory.open(dir, 1).unwrap();
    let before = disk.crash().resolve("-").unwrap();
    disk.write(0, 0, &[before[&0][0] ^ 1]).unwrap();
    disk.flush(0).unwrap();

    let batch = Batch::new([Operation::Put(vec![1], vec![7])]).unwrap();
    let commit = writer.commit(&batch, Durability::Strict);
    directory.close(writer).unwrap();
    let open = directory.open(dir, 1).and_then(|mut writer| {
        assert_eq!(writer.get(&[1]), Ok(Some(vec![7])));
        writer.commit(&Batch::default(), Durability::Strict)?;
        directory.close(writer)
    });
    let destroy = directory.destroy(dir);
    assert_eq!((commit, open, destroy), (Ok(()), Ok(()), Ok(())));
    assert_eq!(disk.present(), [0, 1]);
}

#[test]
fn fence_sees_takeover_when_the_other_slot_did_not_change() {
    let dir = Path::new("");
    let mut disk = Files::default();
    let directory = Driver::new(TestHost::with_disk(disk.clone()));
    directory.close(directory.open(dir, 1).unwrap()).unwrap();
    let mut old = directory.open(dir, 2).unwrap();
    let first = Batch::new([Operation::Put(vec![1], vec![7])]).unwrap();
    old.commit(&first, Durability::Strict).unwrap();
    let before = disk.crash().resolve("-").unwrap();

    // Epoch 2 opened from slot 0. Recovery from slot 1 publishes in slot 0 again.
    disk.write(0, 0, &[before[&0][0] ^ 1]).unwrap();
    disk.flush(0).unwrap();
    let current = directory.open(dir, 3).unwrap();
    let after = disk.crash().resolve("-").unwrap();
    assert_eq!(before[&1], after[&1]);
    assert_ne!(before[&0], after[&0]);
    let stale = Batch::new([Operation::Put(vec![2], vec![8])]).unwrap();
    assert_eq!(
        old.commit(&stale, Durability::Strict),
        Err(Refusal::Superseded {
            requested: 2,
            recorded: 3,
        })
    );
    assert_eq!(
        current.get_many(&[&[1], &[2]]),
        Ok(vec![Some(vec![7]), None])
    );
    directory.close(old).unwrap();
    directory.close(current).unwrap();
    let reopened = directory.open(dir, 3).unwrap();
    assert_eq!(
        reopened.get_many(&[&[1], &[2]]),
        Ok(vec![Some(vec![7]), None])
    );
}

#[test]
fn fence_sees_takeover_after_further_publications() {
    let dir = Path::new("");
    for further in 1..=3 {
        let directory = Driver::new(TestHost::default());
        let mut old = directory.open(dir, 1).unwrap();
        let recorded = 2 + further;
        for epoch in 2..=recorded {
            directory
                .close(directory.open(dir, epoch).unwrap())
                .unwrap();
        }
        assert_eq!(
            old.commit(&Batch::default(), Durability::Strict),
            Err(Refusal::Superseded {
                requested: 1,
                recorded,
            })
        );
    }
}

fn destroy_images(defect: Defect) -> Result<usize, &'static str> {
    let dir = Path::new("");
    let disk = Files::default();
    let directory = directory(TestHost::with_disk(disk.clone()), defect);
    let mut writer = directory.open(dir, 1).unwrap();
    let batch = Batch::new([Operation::Put(vec![1], vec![7])]).unwrap();
    writer.commit(&batch, Durability::Strict).unwrap();
    directory.close(writer).unwrap();
    let requests = directory.inner.destroy_checked(dir).unwrap();
    assert_eq!(requests.finished(), [2]);
    assert_eq!(disk.present(), [0, 1, 2]);
    let mut images = 0;
    for (image, _) in disk.crash().states(17, 96, 16).images {
        images += 1;
        let fresh = Driver::new(TestHost::with_disk(Files::from_image(image)));
        let reopened = fresh.open(dir, 1).unwrap();
        if reopened.get(&[1]) != Ok(None) {
            return Err("a completed destroy reopened with its old rows");
        }
    }
    assert!(images > 0);
    Ok(images)
}

#[test]
fn destroy_is_durable_before_the_host_removes_files() {
    println!("destroy: {} images", destroy_images(Defect::None).unwrap());
}

#[test]
fn seeded_unflushed_destroy() {
    assert_eq!(
        destroy_images(Defect::UnflushedDestroy),
        Err("a completed destroy reopened with its old rows")
    );
}

#[test]
fn missing_bootstrap_file_defers_open() {
    let dir = Path::new("");
    let disk = Files::default();
    let directory = WebDirectory::new(TestHost::with_disk(disk.clone()));
    disk.create(0).unwrap();
    disk.create(1).unwrap();
    assert_eq!(directory.read_manifests(dir).unwrap().first_log(), Some(2));
    let before = disk.crash();
    assert!(matches!(directory.open(dir, 1), Err(Refusal::Busy)));
    assert_eq!(disk.crash(), before);
    disk.create(2).unwrap();
    let store = directory.open(dir, 1).unwrap();
    assert_eq!(store.needed(), [3, 4]);
    assert!(store.finished().is_empty());
}

#[test]
fn destroy_crash_and_refusal_at_each_file_call() {
    let dir = Path::new("");
    let source = Driver::new(TestHost::default());
    let mut writer = source.open(dir, 1).unwrap();
    let batch = Batch::new([Operation::Put(vec![1], vec![7])]).unwrap();
    writer.commit(&batch, Durability::Strict).unwrap();
    source.close(writer).unwrap();
    let image = source.prepare(dir).crash().resolve("-").unwrap();

    let control = Driver::new(TestHost::with_disk(Files::from_image(image.clone())));
    control.host.trace.replace(Some(Vec::new()));
    control.inner.destroy_checked(dir).unwrap();
    let cuts = control.host.trace.take().unwrap();
    // Two lengths and two reads of the slots, the named log's header, a write and a flush.
    assert_eq!(cuts.len(), 7);
    let images = crash_schedules::destroy_cuts(
        &image,
        cuts,
        |disk| {
            Driver::new(TestHost::with_disk(disk.clone()))
                .inner
                .destroy_checked(dir)
                .map(drop)
        },
        |image| {
            let fresh = Driver::new(TestHost::with_disk(Files::from_image(image)));
            let opened = fresh.open(dir, 1).unwrap();
            assert!(matches!(opened.get(&[1]), Ok(None) | Ok(Some(_))));
            if let Some(value) = opened.get(&[1]).unwrap() {
                assert_eq!(value, [7]);
            }
        },
    );
    println!("destroy: 7 cuts, 7 refusals, {images} images");
}

fn pressure_seeds(seeds: u64, cycles: usize) {
    let start = std::time::Instant::now();
    let dir = Path::new("pressure");
    for seed in 0..seeds {
        let mut driver = Driver::new(TestHost::default());
        driver.inner.options.backpressure_bytes = exact_store_api::MAX_BATCH_BYTES as u64 + 1;
        driver.inner.options = by_extent(driver.inner.options);
        driver.inner.options.slice_bytes = 512 * 1024;
        driver.inner = driver.inner.with_commit_slice_limit(64);
        let disk = driver.prepare(dir);
        let mut found = driver.inner.open(dir, 1).unwrap();
        let reference = exact_store_memory::Directories::default();
        let mut want = reference.open(dir, 1).unwrap();
        for cycle in 0..cycles {
            let phase = seed as u8 ^ cycle as u8;
            for (key, fill, durability) in [
                (vec![1], phase, Durability::Strict),
                (vec![2], !phase, Durability::Relaxed),
            ] {
                let size = 2_103_000 + usize::from(fill) * 11;
                let batch = Batch::new([Operation::Put(key, vec![fill; size])]).unwrap();
                assert_eq!(
                    found.commit(&batch, durability),
                    want.commit(&batch, durability)
                );
            }
            serve(&disk, &found, true);
            let batch = Batch::new([
                Operation::Put(vec![3], vec![phase]),
                Operation::Delete(vec![4]),
            ])
            .unwrap();
            assert_eq!(
                found.commit(&batch, Durability::Strict),
                want.commit(&batch, Durability::Strict)
            );
            assert_eq!(
                found.backpressure_count(),
                (cycle + 1) as u64,
                "seed {seed}"
            );
            for _ in 0..32 {
                serve(&disk, &found, true);
                if !found.maintain().unwrap() {
                    serve(&disk, &found, true);
                    break;
                }
            }
            let collect = |store: &dyn Store| {
                let mut rows = Vec::new();
                store
                    .range(ALL, &mut |key, value| {
                        rows.push((key.to_vec(), value.to_vec()));
                        true
                    })
                    .unwrap();
                rows
            };
            assert_eq!(collect(&found), collect(&want), "seed {seed} cycle {cycle}");
        }
    }
    println!(
        "pressure differential: {seeds} seeds, {cycles} counted cycles per seed, {:?} wall",
        start.elapsed()
    );
}

#[test]
#[ignore = "hourly: eight generated pressure scripts"]
fn generated_pressure_against_reference() {
    pressure_seeds(8, 2);
}

#[test]
#[ignore = "longer backpressure comparison"]
fn hourly_generated_pressure_against_reference() {
    pressure_seeds(24, 3);
}

#[test]
fn late_space_refusal_can_recover_the_whole_batch() {
    let dir = Path::new("");
    let driver = Driver::new(TestHost::default());
    let mut writer = driver.open(dir, 1).unwrap();
    let disk = driver.prepare(dir);
    disk.fail_at(
        driver.host.counts.get().total() as usize + 5,
        FileRefusal::NoSpace,
    );
    let batch = Batch::new([Operation::Put(vec![8], vec![80])]).unwrap();
    assert_eq!(
        writer.commit(&batch, Durability::Strict),
        Err(Refusal::HostFailure(UNCERTAIN_SPACE.into()))
    );
    assert_eq!(writer.get(&[8]), Ok(None));
    let mut kept = false;
    for (image, _) in disk.crash().states(17, 16, 0).images {
        let fresh = Driver::new(TestHost::with_disk(Files::from_image(image)));
        let reopened = fresh.open(dir, 1).unwrap();
        kept |= reopened.get(&[8]) == Ok(Some(vec![80]));
    }
    assert!(
        kept,
        "the fault model did not retain any whole refused write"
    );
}

const RESUMED_ROWS: &str = "a partial rewrite changed the reference view";

fn compare_small_slices(rows: u8, defect: Defect) -> Result<usize, &'static str> {
    let path = Path::new("resume");
    let mut driver = Driver::new(TestHost::default());
    driver.inner.options = Options {
        freeze_bytes: 1,
        slice_bytes: manifest::MAX_BYTES,
        ..Options::default()
    };
    let disk = driver.prepare(path);
    let mut store = driver.open(path, 1).unwrap();
    let memory = exact_store_memory::Directories::default();
    let mut expected = memory.open(path, 1).unwrap();
    let read = |store: &dyn Store| {
        let mut rows = Vec::new();
        store
            .range(ALL, &mut |key, value| {
                rows.push((key.to_vec(), value.to_vec()));
                true
            })
            .map(|_| rows)
    };
    let compare = |actual: &WebStore<CountedFiles>, model: &dyn Store| {
        if read(actual) == Ok(read(model).unwrap()) {
            Ok(())
        } else {
            Err(RESUMED_ROWS)
        }
    };
    let commit = |actual: &mut WebStore<CountedFiles>,
                  expected: &mut exact_store_memory::Memory,
                  ops: Vec<Operation>,
                  mode| {
        let batch = Batch::new(ops).unwrap();
        assert_eq!(actual.commit(&batch, mode), Ok(()));
        assert_eq!(expected.commit(&batch, mode), Ok(()));
        compare(actual, expected)
    };
    let key = |i| vec![i; 40];
    let put = |i, byte, size| Operation::Put(key(i), vec![byte; size]);
    commit(
        &mut store,
        &mut expected,
        (1..=rows)
            .map(|i| put(i, i, if i == 2 { 5_003 } else { 300 }))
            .collect(),
        Durability::Strict,
    )?;
    let mut comparisons = 1;
    for _ in 0..1536 {
        serve(&disk, &store, true);
        let owed = store.maintain().unwrap();
        compare(&store, &expected)?;
        comparisons += 1;
        if !owed {
            break;
        }
    }
    let previous = store.state.runs[0].unwrap();
    commit(
        &mut store,
        &mut expected,
        vec![put(1, 90, 300), Operation::Delete(key(3))],
        Durability::Strict,
    )?;
    // The flush of a full list, which takes the newest run with it: a rewrite of
    // every row, where a flush with a place writes only the two entries.
    assert!(store.choose_job(Chosen::Flush(1)));
    store.defect = defect;
    comparisons += 1;
    let mut resume_steps = 0;
    let mut edits = 0;
    let mut settled = false;
    for _ in 0..1536 {
        serve(&disk, &store, true);
        let writing = store
            .rewrite
            .as_ref()
            .is_some_and(|rewrite| rewrite.offset > 0 && rewrite.ready().is_none());
        let owed = store.maintain().unwrap();
        compare(&store, &expected)?;
        comparisons += 1;
        if writing {
            resume_steps += 1;
            if resume_steps % 11 == 0 && edits < 3 {
                edits += 1;
                commit(
                    &mut store,
                    &mut expected,
                    vec![put(rows + edits, 91 + edits, 50)],
                    if edits % 2 == 0 {
                        Durability::Relaxed
                    } else {
                        Durability::Strict
                    },
                )?;
                comparisons += 1;
            }
        }
        if !owed {
            settled = true;
            break;
        }
    }
    assert!(settled, "rewrite still owes work at the slice limit");
    assert_ne!(store.state.runs[0], Some(previous));
    assert!(
        resume_steps >= 32 && edits == 3,
        "{resume_steps} resumed, {edits} interleaved"
    );
    driver.close(store).unwrap();
    let store = driver.open(path, 2).unwrap();
    compare(&store, &expected)?;
    comparisons += 1;
    println!("{rows} rows at a 184-byte slice: {comparisons} comparisons, {resume_steps} resumed slices, {edits} interleaved commits");
    Ok(comparisons)
}

#[test]
fn minimum_slices_match_the_reference_during_resume() {
    for rows in [8, 64] {
        assert!(compare_small_slices(rows, Defect::None).unwrap() >= 32);
    }
}

#[test]
fn seeded_partial_rewrite_loses_a_resumed_row() {
    for rows in [8, 64] {
        assert_eq!(
            compare_small_slices(rows, Defect::SkipResumedRow),
            Err(RESUMED_ROWS)
        );
        println!("{rows} rows: {RESUMED_ROWS}");
    }
}

/// What the hook's jobs did under the reference's script. The kinds are a flush on top,
/// a flush with the newest run, a flush with every run of two or more, the two newest
/// runs, the two oldest, and the three newest as the join takes them.
#[derive(Debug, Default)]
struct JobCensus {
    started: [usize; 6],
    published: [usize; 6],
    /// Reads by the count of runs listed, and by each place above the oldest whose run
    /// held a delete.
    reads: [usize; 7],
    deletes: [usize; 3],
    /// Reads made while a job was under way.
    inside: usize,
}

struct WithJobs {
    driver: Driver,
    census: Rc<RefCell<JobCensus>>,
    word: Rc<Cell<u64>>,
}

struct Hooked {
    store: WebStore<CountedFiles>,
    census: Rc<RefCell<JobCensus>>,
    word: Rc<Cell<u64>>,
    /// The kind of the chosen job that has not published.
    pending: Option<usize>,
}

impl Hooked {
    fn pick(&self, below: u64) -> u64 {
        let mut word = self.word.get();
        word ^= word << 13;
        word ^= word >> 7;
        word ^= word << 17;
        self.word.set(word);
        word % below
    }

    fn serve(&self) {
        let files = self.store.files.borrow();
        serve(&files.disk, &self.store, files.writers.borrow().len() == 1);
    }

    fn read(&self) {
        let mut census = self.census.borrow_mut();
        let runs = &self.store.runs;
        census.reads[runs.len()] += 1;
        census.inside += usize::from(self.store.rewrite.is_some());
        for (place, run) in runs.iter().enumerate() {
            census.deletes[place.min(2)] += usize::from(run.deletes != 0);
        }
    }

    /// Up to `slices` slices of maintenance, and whether work is still owed.
    fn advance(&mut self, slices: u64) -> Result<bool, Refusal> {
        let mut owes = true;
        for _ in 0..slices {
            let listed = self.store.listed();
            owes = self.store.maintain()?;
            if self.store.listed() != listed {
                if let Some(kind) = self.pending.take() {
                    self.census.borrow_mut().published[kind] += 1;
                }
            }
            self.serve();
            if !owes {
                break;
            }
        }
        Ok(owes)
    }
}

impl StoreDirectory for WithJobs {
    type Handle = Hooked;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Hooked, Refusal> {
        let store = Hooked {
            store: self.driver.open(dir, epoch)?,
            census: self.census.clone(),
            word: self.word.clone(),
            pending: None,
        };
        store.serve();
        Ok(store)
    }

    fn open_next(&self, dir: &Path) -> Result<(Hooked, Epoch), Refusal> {
        let (store, epoch) = self.driver.open_next(dir)?;
        let store = Hooked {
            store,
            census: self.census.clone(),
            word: self.word.clone(),
            pending: None,
        };
        store.serve();
        Ok((store, epoch))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        Ok(self
            .driver
            .open_next_when(dir, admit)?
            .map(|(store, epoch)| {
                let store = Hooked {
                    store,
                    census: self.census.clone(),
                    word: self.word.clone(),
                    pending: None,
                };
                store.serve();
                (store, epoch)
            }))
    }

    fn close(&self, store: Hooked) -> Result<(), Refusal> {
        self.driver.close(store.store)
    }

    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        self.driver.destroy(dir)
    }
}

impl Store for Hooked {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.read();
        self.store.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.read();
        self.store.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.read();
        self.store.range(range, visit)
    }

    /// After a commit the hook chooses a job of a drawn kind where one can start, and a
    /// drawn count of slices runs, so the script's next reads fall at any point of a job.
    fn commit(&mut self, batch: &Batch, mode: Durability) -> Result<(), Refusal> {
        self.store.commit(batch, mode)?;
        self.serve();
        let runs = self.store.runs.len();
        let kind = [0, 0, 0, 0, 1, 2, 3, 4, 5, 6][self.pick(10) as usize];
        let chosen = match kind {
            0 => Some(Chosen::Flush(0)),
            1 => Some(Chosen::Flush(1)),
            2 if runs >= 2 => Some(Chosen::Flush(runs)),
            3 => Some(Chosen::Newest),
            4 => Some(Chosen::Oldest),
            5 => Some(Chosen::Join(3)),
            _ => None,
        };
        if self.pending.is_none() && chosen.is_some_and(|chosen| self.store.choose_job(chosen)) {
            self.census.borrow_mut().started[kind] += 1;
            self.pending = Some(kind);
        }
        let slices = self.pick(4);
        self.advance(slices).map(drop)
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.advance(64)
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.store.space()
    }
}

/// The reference's script with a job of a drawn kind chosen after its commits, in slices
/// small enough that reads fall inside the jobs.
fn hooked(seeds: u64, defect: Defect) -> Result<JobCensus, exact_store_conformance::Difference> {
    let census = Rc::new(RefCell::new(JobCensus::default()));
    for seed in 0..seeds {
        let mut driver = directory(TestHost::default(), defect);
        driver.inner.options.slice_bytes = 1024;
        let factory = WithJobs {
            driver,
            census: census.clone(),
            word: Rc::new(Cell::new(0x9e37_79b9_7f4a_7c15 ^ seed)),
        };
        drive(&factory, Path::new("web"), seed, 400)?;
    }
    Ok(census.take())
}

#[test]
#[ignore = "hourly: 32 scripts with jobs at random points"]
fn jobs_chosen_at_random_points_match_the_reference() {
    let start = std::time::Instant::now();
    let census = hooked(32, Defect::None).unwrap_or_else(|difference| panic!("{difference}"));
    println!(
        "jobs against the reference: {census:?}, {:?} wall",
        start.elapsed()
    );
    assert!(
        census.published.iter().all(|&jobs| jobs >= 16)
            && census.reads[1..].iter().all(|&reads| reads >= 1_000)
            && census.deletes.iter().all(|&reads| reads >= 1_000)
            && census.inside >= 1_000,
        "{census:?}"
    );
}

/// Each seed is a difference from the reference in the reads the script makes.
#[test]
fn seeded_jobs_differ_from_the_reference() {
    for (defect, name, operation) in [
        (
            Defect::MergeDropsDelete,
            "a merge drops a delete",
            "get_many",
        ),
        (
            Defect::AsksPastTheRunBehind,
            "a writer asks past the run behind its output",
            "get_many",
        ),
        (Defect::ReadPastDelete, "a get passes a delete", "get_many"),
        (Defect::RangePastDelete, "a range passes a delete", "range"),
    ] {
        let failure = hooked(32, defect).expect_err("a seeded job matched the reference");
        println!("{name}: {failure}");
        assert!(failure.operation.starts_with(operation), "{name}");
    }
}

#[test]
fn log_entry_length_sum_overflow_is_refused_without_panic() {
    let dir = Path::new("");
    let mut disk = Files::default();
    let driver = Driver::new(TestHost::with_disk(disk.clone()));
    let store = driver.open(dir, 1).unwrap();
    driver.close(store).unwrap();

    // Read the first log unit to chain a valid-CRC record whose key + value length overflows u32.
    let mut first = vec![0u8; format::UNIT as usize];
    disk.read(2, 0, &mut first).unwrap();
    let previous = format::checksum(&[&first]);

    let length: u32 = 14;
    let mut record = Vec::with_capacity(28 + 14 + 4);
    record.extend(length.to_le_bytes());
    record.extend((!length).to_le_bytes());
    record.extend(1u64.to_le_bytes()); // number
    record.extend(0u64.to_le_bytes()); // through
    record.extend(previous.to_le_bytes());
    record.extend(10u16.to_le_bytes()); // key_len = 10
    record.extend((u32::MAX - 1).to_le_bytes()); // val_len = 0xFFFF_FFFE (wraps to 8 in u32)
    record.extend([0x41u8; 8]); // 8 trailing bytes
    let crc = format::checksum(&[&record]);
    record.extend(crc.to_le_bytes());

    disk.write(2, format::UNIT, &record).unwrap();
    disk.flush(2).unwrap();
    let before = disk.crash();

    let refused = Driver::new(TestHost::with_disk(disk.clone()))
        .open(dir, 1)
        .err()
        .expect("expected CannotRecover on overflowing entry lengths");
    assert!(
        matches!(refused, Refusal::CannotRecover(ref why) if why.contains("invalid entries")),
        "{refused:?}"
    );
    assert_eq!(disk.crash(), before);
}
