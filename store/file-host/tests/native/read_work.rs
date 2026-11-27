use super::*;
use exact_store_api::{Bound, Range};
use exact_store_file_host::{Handle, NativeDirectory};
use exact_store_web::{
    native::runs::{take_read_work, Seed},
    observe, Options,
};
use std::path::Path;

#[path = "../../../web/tests/measure/mod.rs"]
pub(crate) mod measure;

fn key(n: u64) -> [u8; 8] {
    n.to_be_bytes()
}

fn range(limit: usize) -> Range<'static> {
    Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit,
        reverse: false,
    }
}

fn print<T>(h: Option<&Handle>, name: &str, operation: impl FnOnce() -> T) -> T {
    take_read_work();
    if let Some(h) = h {
        h.take_io();
    }
    observe::start();
    let (answer, allocations, _) = measure::measured(0, operation);
    let profile = observe::finish();
    let (table, crc) = take_read_work();
    let io = h.map(Handle::take_io);
    println!(
        "{name}: table {table}, crc {crc:?}, blocks read and summed {}, alloc {}, I/O {io:?}",
        profile.spans[4], allocations.calls
    );
    answer
}

fn fill(path: &Path, native: Option<&NativeDirectory>, files: &Directory, rows: u64) {
    let mut h = match native {
        Some(host) => host.create(path, 11, 1).unwrap(),
        None => files.open(path, 1).unwrap(),
    };
    let tail = 2_000;
    let base = rows - 5 * tail;
    for first in (0..base).step_by(2_000) {
        let batch = Batch::new(
            (first..(first + 2_000).min(base))
                .map(|n| Operation::Put(key(n * 8).to_vec(), vec![1; 88])),
        )
        .unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
    }
    for lane in 1..=5 {
        let descriptor = h.layout_counts();
        let batch = Batch::new((0..tail).map(|n| {
            Operation::Put(
                key(n * (base / tail) * 8 + lane).to_vec(),
                vec![lane as u8; 88],
            )
        }))
        .unwrap();
        let result = h.commit(&batch, Durability::Strict);
        if result == Err(Refusal::Busy) {
            while h.maintain().unwrap() {}
            h.commit(&batch, Durability::Strict).unwrap();
        } else {
            result.unwrap();
        }
        if native.is_some() {
            // A freeze watermark of one byte: an ordinary slice freezes the lane's log.
            while h.layout_counts().written[0] == descriptor.written[0] {
                assert!(h.maintain().unwrap());
            }
        } else {
            while h.maintain().unwrap() {}
        }
    }
    match native {
        Some(host) => host.close(h).unwrap(),
        None => files.close(h).unwrap(),
    }
}

#[test]
fn native_read_work() {
    let root = tempfile::tempdir().unwrap();
    let options = Options {
        freeze_bytes: 1,
        level_bytes: 1 << 20,
        ..Options::default()
    };
    let one = Directory::with_options(options);
    let two = NativeDirectory::new(7, options).with_parts(
        exact_store_web::native::parts::Limits {
            cap: 16 << 10,
            floor: 4 << 10,
        },
        256 << 10,
    );
    let two = two.with_draws(3301);
    for (path, native) in [
        (root.path().join("one"), None),
        (root.path().join("two"), Some(&two)),
    ] {
        fill(&path, native, &one, 64_000);
        if let Some(base) = std::env::var_os("EXACT_READ_IMAGE") {
            let image = Path::new(&base).join(path.file_name().unwrap());
            std::fs::create_dir_all(&image).unwrap();
            copy_image(&path, &image);
        }
        let open = || match native {
            Some(host) => host.open(&path, 1).unwrap(),
            None => one.open(&path, 1).unwrap(),
        };
        let h = print(None, "open", open);
        println!("open I/O {:?}", h.take_io());
        let absent = key(10_000 * 8 + 7);
        let present = key(10_000 * 8);
        assert_eq!(h.get(&absent).unwrap(), None);
        assert_eq!(h.get(&present).unwrap(), Some(vec![1; 88]));
        assert!(print(Some(&h), "absent", || h.get(&absent))
            .unwrap()
            .is_none());
        assert!(print(Some(&h), "present", || h.get(&present))
            .unwrap()
            .is_some());
        let keys: Vec<_> = (10_000..10_064).map(|n| key(n * 8)).collect();
        let ask: Vec<_> = keys.iter().rev().map(|k| k.as_slice()).collect();
        assert!(print(Some(&h), "gather", || h.get_many(&ask))
            .unwrap()
            .iter()
            .all(Option::is_some));
        print(Some(&h), "range 1000", || {
            h.range(range(1_000), &mut |_, _| true)
        })
        .unwrap();
        drop(h);
        let h = print(None, "cold open", open);
        println!("cold open I/O {:?}", h.take_io());
        print(Some(&h), "first 50", || {
            h.range(range(50), &mut |_, _| true)
        })
        .unwrap();
    }
}

fn copy_image(source: &Path, output: &Path) {
    for item in source.read_dir().unwrap() {
        let item = item.unwrap();
        let out = output.join(item.file_name());
        if item.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&out).unwrap();
            copy_image(&item.path(), &out);
        } else {
            std::fs::copy(item.path(), out).unwrap();
        }
    }
}

fn check_points(h: &Handle, attempts: usize) -> Result<(), &'static str> {
    let absent = key(10_000 * 8 + 7);
    let present = key(10_000 * 8);
    let before = h.layout_counts().reads[0];
    take_read_work();
    let start = std::time::Instant::now();
    for _ in 0..attempts {
        assert_eq!(h.get(&absent).unwrap(), None);
        assert_eq!(h.get(&present).unwrap().as_deref(), Some(&[1; 88][..]));
    }
    let (sums, _) = take_read_work();
    let read = h.layout_counts().reads[0] - before;
    println!(
        "{attempts} absent and present pairs: {sums} table sums, {read} file reads, {:?}",
        start.elapsed()
    );
    if sums != 0 || read != 0 {
        return Err("a resident table page was read and summed again");
    }
    Ok(())
}

fn check_gather(h: &Handle, data: &[[u8; 8]], parts: u64, blocks: u64) -> Result<(), &'static str> {
    let request: Vec<_> = data.iter().rev().map(|k| k.as_slice()).collect();
    let before = h.layout_counts().table_visits;
    let start = std::time::Instant::now();
    observe::start();
    let answer = h.get_many(&request).unwrap();
    let block_reads = observe::finish().spans[4];
    let pages = h.layout_counts().table_visits - before;
    println!(
        "gather {} keys in {parts} parts: {pages} page visits, {block_reads} data blocks, {:?}",
        answer.len(),
        start.elapsed()
    );
    assert!(answer.iter().all(|v| v.as_deref() == Some(&[1; 88][..])));
    // One root and at most one leaf visit per reached part in each of six runs. A run
    // whose next leaf starts above all the keys does not need to read that leaf.
    if pages > 6 * (1 + parts) || block_reads > blocks {
        return Err("the gather walked a table or read a block once per key");
    }
    Ok(())
}

fn check_range(h: &Handle, limit: usize) -> Result<(), &'static str> {
    let mut visited = 0;
    let (read, allocated, time) = measure::measured(0, || {
        h.range(range(limit), &mut |_, _| {
            visited += 1;
            true
        })
    });
    read.unwrap();
    assert_eq!(visited, limit);
    println!(
        "range {limit} warmed rows: {} allocations, {time:?}",
        allocated.calls
    );
    // This protects allocations in the merge as rows grow. Each of the parts crossed
    // may still open its cursor and allocate its block and its entry index.
    if allocated.calls > 256 {
        return Err("the merge allocated candidates per row");
    }
    Ok(())
}

fn check_first_window(h: &Handle) -> Result<(), &'static str> {
    let roots = h.layout_counts().reads[0];
    let mut first = 0;
    let start = std::time::Instant::now();
    h.range(range(50), &mut |_, _| {
        first += 1;
        true
    })
    .unwrap();
    let reads = h.layout_counts().reads[0] - roots;
    println!(
        "cold first 50: {reads} table reads beyond the open, {:?}",
        start.elapsed()
    );
    assert_eq!(first, 50);
    // The fixture crosses at most the first part of each run for this window.
    if reads > 6 {
        return Err("a first window read the whole part table");
    }
    Ok(())
}

fn check_bounded_ranges(h: &Handle, rows: u64, lo: u64, hi: u64) {
    let stride = (rows - 10_000) / 2_000;
    for reverse in [false, true] {
        for inclusive in [false, true] {
            let limit = |key| {
                if inclusive {
                    Bound::Included(key)
                } else {
                    Bound::Excluded(key)
                }
            };
            let (start, stop) = (key(lo), key(hi));
            let mut seen = Vec::new();
            h.range(
                Range {
                    lo: limit(start.as_slice()),
                    hi: limit(stop.as_slice()),
                    limit: 1_000,
                    reverse,
                },
                &mut |key, value| {
                    seen.push((u64::from_be_bytes(key.try_into().unwrap()), value[0]));
                    true
                },
            )
            .unwrap();
            let mut expected: Vec<_> = (lo..=hi)
                .filter(|&n| inclusive || (n > lo && n < hi))
                .filter_map(|n| match n % 8 {
                    0 => Some((n, 1)),
                    lane @ 1..=5 if (n / 8) % stride == 0 && n / 8 < stride * 2_000 => {
                        Some((n, lane as u8))
                    }
                    _ => None,
                })
                .collect();
            if reverse {
                expected.reverse();
            }
            assert_eq!(seen, expected);
        }
    }
}

#[test]
fn native_read_laws_hold_and_refuse_the_seeds() {
    let root = tempfile::tempdir().unwrap();
    let options = Options {
        freeze_bytes: 1,
        level_bytes: 1 << 20,
        ..Options::default()
    };
    let files = Directory::with_options(options);
    let host = |seed| {
        NativeDirectory::new(7, options)
            .with_parts(
                exact_store_web::native::parts::Limits {
                    cap: 16 << 10,
                    floor: 4 << 10,
                },
                256 << 10,
            )
            .with_seed(seed)
    };
    // The open reads each stream's spare's header: four, the value stream's among them.
    for (rows, open_reads) in [(64_000, 18), (512_000, 20)] {
        let path = root.path().join(rows.to_string());
        let native = host(Seed::None);
        fill(&path, Some(&native), &files, rows);
        let open = |seed| host(seed).open(&path, 1).unwrap();
        let mut sample = open(Seed::None);
        let tables = sample.layout_tables().unwrap();
        assert_eq!(tables.len(), 6);
        // The oldest run holds the unpatched keys. Choose 64 adjacent keys well inside
        // a part that begins above the replay's fixed point probes.
        let oldest = tables.last().unwrap();
        let first = |p: &exact_store_web::native::parts::Part| {
            u64::from_be_bytes(p.first.as_slice().try_into().unwrap())
        };
        let part = oldest
            .iter()
            .find(|p| first(p) > 90_000 && p.rows >= 100)
            .unwrap();
        let one: Vec<_> = (0..64).map(|i| key(first(part) + (i + 5) * 8)).collect();
        assert!(one.last().unwrap().as_slice() <= part.last.as_slice());
        let across: Vec<_> = oldest
            .iter()
            .filter(|p| p.rows >= 100)
            .take(64)
            .map(|p| key(first(p) + 8))
            .collect();
        assert_eq!(across.len(), 64);
        let parts: usize = tables.iter().map(Vec::len).sum();
        drop(sample);
        println!("{rows} retained rows across {parts} parts");

        check_first_window(&open(Seed::None)).unwrap();
        assert_eq!(
            check_first_window(&open(Seed::EagerRangeTable)),
            Err("a first window read the whole part table")
        );

        let h = open(Seed::None);
        let io = h.take_io();
        assert_eq!(
            h.layout_counts().reads[0],
            6,
            "the open read outside its roots"
        );
        assert_eq!((io.read_calls, io.write_calls), (open_reads, 0));
        check_bounded_ranges(&h, rows, first(&oldest[47]), first(&oldest[50]));
        for part in tables.iter().flatten() {
            assert!(h.get(&part.first).unwrap().is_some());
        }
        let _ = h.get(&key(10_000 * 8 + 7)).unwrap();
        let _ = h.get(&key(10_000 * 8)).unwrap();
        check_points(&h, 10_000).unwrap();
        check_gather(&h, &one, 1, 12).unwrap();
        check_gather(&h, &across, 64, 64 * 6).unwrap();
        h.range(range(1_000), &mut |_, _| true).unwrap();
        check_range(&h, 1).unwrap();
        check_range(&h, 1_000).unwrap();
        let mut visited = 0;
        h.range(range(rows as usize), &mut |_, _| {
            visited += 1;
            true
        })
        .unwrap();
        assert_eq!(visited, rows);
        let peak = h.layout_counts().table_peak;
        println!("table cache peak {peak} bytes");
        assert!((1..=1 << 20).contains(&peak));
        drop(h);

        let unheld = open(Seed::UnheldTable);
        unheld.get(&key(10_000 * 8 + 7)).unwrap();
        unheld.get(&key(10_000 * 8)).unwrap();
        assert_eq!(
            check_points(&unheld, 256),
            Err("a resident table page was read and summed again")
        );
        drop(unheld);
        assert_eq!(
            check_gather(&open(Seed::ScalarGather), &one, 1, 12),
            Err("the gather walked a table or read a block once per key")
        );
        let row_local = open(Seed::RowLocalCandidates);
        row_local.range(range(1_000), &mut |_, _| true).unwrap();
        assert_eq!(
            check_range(&row_local, 1_000),
            Err("the merge allocated candidates per row")
        );
    }
}

#[test]
fn first_reads_reject_corrupt_pages_and_blocks_with_both_checksums() {
    use exact_store_web::native::{read_selector, read_slots};
    use std::io::{Seek, SeekFrom, Write};

    fn flip(path: &Path, offset: u64) {
        use std::io::Read;
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        file.seek(SeekFrom::Start(offset)).unwrap();
        let mut byte = [0];
        file.read_exact(&mut byte).unwrap();
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.write_all(&[byte[0] ^ 1]).unwrap();
    }

    for seed in [Seed::None, Seed::PortableReads] {
        let root = tempfile::tempdir().unwrap();
        let options = Options {
            freeze_bytes: 1,
            ..Options::default()
        };
        let host = NativeDirectory::new(7, options).with_seed(seed);
        let mut h = host.create(root.path(), 11, 1).unwrap();
        let batch = Batch::new([Operation::Put(b"key".to_vec(), vec![1; 88])]).unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
        let tables = h.layout_tables().unwrap();
        let part = &tables[0][0];
        host.close(h).unwrap();
        let active = host.active(root.path()).unwrap();
        let slots = std::fs::read(active.join("0")).unwrap();
        let selector =
            read_selector(&std::fs::read(root.path().join("selector")).unwrap()).unwrap();
        let table = read_slots(&slots, selector.store).unwrap().layout.tables[0];
        let open = || host.open(root.path(), 1);
        let h = open().unwrap();
        take_read_work();
        assert_eq!(h.get(b"key").unwrap().as_deref(), Some(&[1; 88][..]));
        let (_, crc) = take_read_work();
        #[cfg(target_arch = "aarch64")]
        let instructions = std::arch::is_aarch64_feature_detected!("crc");
        #[cfg(target_arch = "x86_64")]
        let instructions = std::arch::is_x86_feature_detected!("sse4.2");
        #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
        let instructions = false;
        let selected = if seed == Seed::PortableReads || !instructions {
            1
        } else {
            2
        };
        assert!(
            crc[selected] >= 88,
            "{seed:?} did not select its checksum: {crc:?}"
        );
        println!("{seed:?}: checksum form {selected}, bytes {crc:?}");
        drop(h);

        let block = active.join(format!("r{}", part.file));
        let offset = part.offset + 16 + 6 + 3;
        flip(&block, offset);
        let h = open().unwrap();
        let error = h.get(b"key").unwrap_err();
        assert!(
            error.to_string().contains("run block checksum failed"),
            "{error}"
        );
        println!("{seed:?}: {error}");
        drop(h);
        flip(&block, offset);

        let page = active.join(format!("r{}", table.file));
        flip(&page, table.offset + 20);
        let error = open().err().expect("damaged root page opened");
        assert!(
            error
                .to_string()
                .contains("a part table page fails its checksum"),
            "{error}"
        );
        println!("{seed:?}: {error}");
    }
}
