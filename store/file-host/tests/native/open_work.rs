//! What an open of native format 2 reads, by count (LLP 1172.026.004.002.001 §1, item 5,
//! and §3): its opens, positioned reads and their bytes, length calls and directory
//! listings, by the file they name, with the bytes CRC-32 and CRC-32C sum and the
//! allocations, after a close that leaves the log empty and after a sealing close that
//! leaves records in it.
use crate::pace::{commits, History};
use exact_store_api::{Batch, Durability, Operation, Refusal, Store, StoreDirectory};
use exact_store_file_host::Handle;
use exact_store_file_host::NativeDirectory;
use exact_store_web::native::runs::take_read_work;
use exact_store_web::Options;
use std::path::Path;

use crate::read_work::measure;

/// One open's work, by count.
#[derive(Clone, Debug)]
pub(crate) struct Opened {
    pub work: String,
    pub run_ops: u64,
    pub total: [u64; 5],
    pub crc32: u64,
    pub crc32c: usize,
    pub allocations: usize,
    pub run_files: u64,
    pub micros: u128,
}

/// Opens the store at `path` and counts what the open did.
pub(crate) fn counted(host: &NativeDirectory, path: &Path) -> (Handle, Opened) {
    NativeDirectory::take_work();
    exact_store_web::native::take_crc32_bytes();
    take_read_work();
    let (h, allocation, time) = measure::measured(0, || host.open(path, 1).unwrap());
    let work = NativeDirectory::take_work();
    let crc32 = exact_store_web::native::take_crc32_bytes();
    let crc32c = take_read_work().1.iter().sum();
    let t = work.by.iter().fold([0; 5], |t, c| {
        [
            t[0] + c.opens,
            t[1] + c.reads,
            t[2] + c.read_bytes,
            t[3] + c.lengths,
            t[4] + c.listings,
        ]
    });
    let kinds = [
        "partition",
        "selector",
        "slots",
        "manifest",
        "log",
        "run",
        "incarnation",
        "random",
    ];
    let by = (work.by.iter().zip(kinds))
        .filter(|(c, _)| **c != Default::default())
        .map(|(c, k)| {
            format!(
                "{k} {}o {}r {}B {}l {}d",
                c.opens, c.reads, c.read_bytes, c.lengths, c.listings
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let run = work.by[5];
    let opened = Opened {
        work: by,
        run_ops: run.opens + run.reads + run.lengths,
        total: t,
        crc32,
        crc32c,
        allocations: allocation.calls,
        run_files: h.layout_counts().run_files[0],
        micros: time.as_micros(),
    };
    (h, opened)
}

fn control(n: u64) -> Operation {
    Operation::Put((n * 8).to_be_bytes().to_vec(), vec![1; 88])
}

/// A store of `rows` control rows of 88 bytes, committed strictly 2,000 a batch and
/// maintained to idle after each; closed with its log empty.
pub(crate) fn controls(host: &NativeDirectory, path: &Path, rows: u64) {
    let mut h = host.create(path, 11, 1).unwrap();
    for first in (0..rows).step_by(2_000) {
        let batch = Batch::new((first..(first + 2_000).min(rows)).map(control)).unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
    }
    host.close(h).unwrap();
}

/// A store of `rows` mixed rows by the scattered history, maintained to idle.
pub(crate) fn mixed(host: &NativeDirectory, path: &Path, rows: u32) {
    let mut h = host.create(path, 11, 1).unwrap();
    for (batch, mode) in commits(History::Scattered, rows) {
        while h.commit(&batch, mode) == Err(Refusal::Busy) {
            h.maintain().unwrap();
        }
    }
    while h.maintain().unwrap() {}
    host.close(h).unwrap();
}

/// The scaled store of the list-page tests: run files sealed at 4 KiB, grown by batches
/// of ten rows of 120 bytes, each run out, until it names `files` run files.
pub(crate) fn scaled() -> NativeDirectory {
    let options = Options {
        freeze_bytes: 1,
        level_bytes: 24 << 10,
        level_ratio: std::num::NonZeroU64::new(8).unwrap(),
        ..Default::default()
    };
    let limits = exact_store_web::native::parts::Limits {
        cap: 2_560,
        floor: 530,
    };
    NativeDirectory::new(7, options)
        .with_seal(4096)
        .with_parts(limits, 8 << 10)
}

pub(crate) fn grown(host: &NativeDirectory, path: &Path, files: u64) {
    let mut h = host.create(path, 11, 1).unwrap();
    let mut next = 0u64;
    while h.layout_counts().run_files[0] < files {
        let batch = Batch::new((0..10).map(|_| {
            next += 1;
            Operation::Put(
                format!("k{next:08}").into_bytes(),
                vec![(next % 251) as u8; 120],
            )
        }))
        .unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
    }
    host.close(h).unwrap();
}

/// Records left in the log by a sealing close: `bytes` of control rows past the store's
/// own, committed strictly 100 a batch with no maintenance.
pub(crate) fn sealed_with_records(host: &NativeDirectory, path: &Path, bytes: u64) {
    let mut h = host.open(path, 1).unwrap();
    let mut n = 1 << 40;
    let mut written = 0;
    while written < bytes {
        let batch = Batch::new((0..100).map(|i| control(n + i))).unwrap();
        n += 100;
        written += 100 * 96;
        h.commit(&batch, Durability::Strict).unwrap();
    }
    host.close(h).unwrap();
}

fn line(name: &str, o: &Opened) -> String {
    format!(
        "{name}: {} run files; total {} opens, {} reads, {} B, {} lengths, {} listings; \
         run-file ops {}; CRC-32 {} B, CRC-32C {} B; {} allocations; {} us; by file: {}",
        o.run_files,
        o.total[0],
        o.total[1],
        o.total[2],
        o.total[3],
        o.total[4],
        o.run_ops,
        o.crc32,
        o.crc32c,
        o.allocations,
        o.micros,
        o.work
    )
}

/// The open at the four stores of the brief, empty log and sealed with 840 KB of records.
#[test]
#[ignore = "an open's operations at four stores, a reading"]
fn open_work_at_four_stores() {
    let root = tempfile::tempdir().unwrap();
    let plain = NativeDirectory::new(
        7,
        Options {
            freeze_bytes: 1,
            ..Default::default()
        },
    );
    let wide = scaled();
    let stores: [(&str, &NativeDirectory, &dyn Fn(&Path)); 4] = [
        ("64,000 control rows", &plain, &|p| {
            controls(&plain, p, 64_000)
        }),
        ("512,000 control rows", &plain, &|p| {
            controls(&plain, p, 512_000)
        }),
        ("24,000 mixed rows", &plain, &|p| mixed(&plain, p, 24_000)),
        ("past the slot", &wide, &|p| grown(&wide, p, 150)),
    ];
    for (i, (name, host, fill)) in stores.into_iter().enumerate() {
        let path = root.path().join(format!("s{i}"));
        fill(&path);
        // The first open after the fill, then a warm one of the same store.
        let (h, first) = counted(host, &path);
        println!("{}", line(&format!("{name}, empty log, first"), &first));
        host.close(h).unwrap();
        let (h, again) = counted(host, &path);
        println!("{}", line(&format!("{name}, empty log"), &again));
        host.close(h).unwrap();
        sealed_with_records(host, &path, 840_000);
        let (h, sealed) = counted(host, &path);
        println!("{}", line(&format!("{name}, sealed, 840 KB"), &sealed));
        host.close(h).unwrap();
    }
}
