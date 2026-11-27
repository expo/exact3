//! What an open reads does not grow with the store (LLP 1172.026.004.002.001 §1, item 5):
//! at 6, about 20 and 150 run files, after a close that leaves the log empty and after a
//! sealing close that leaves records in it, an open makes the same opens, positioned reads
//! and listings of the files that are not run files, and of run files at most a fixed
//! number, the table roots' and the spares', besides the run-file list's pages past the
//! slot. Its length calls are the same but for one a run file, which the engine asks at
//! open (LLP 1172.026.004.002.002 §2.7).
use super::explore_tests::Defect;
use super::names::{Count, Work};
use super::*;
use exact_store_api::Operation;
use exact_store_web::native::runs::Seed;

/// The run files an open reads besides the list's pages: a header and a root page of each
/// of the six tables' files, and the headers of three spares.
const RUN_OPENS: u64 = 9;
const RUN_READS: u64 = 15;
const RUN_BYTES: u64 = 6 * 4096 + 9 * 64;
/// What an open after a close that left the log empty reads besides run files: the
/// selector, the slots, the manifest, the log's 1 MiB step, and 16 random bytes.
const EMPTY_BYTES: u64 = 64 + 5 * 4096 + 212 + (1 << 20) + 16;

/// The scaled store of the list-page tests: run files sealed at 4 KiB.
fn host(seed: Seed, defect: Defect) -> NativeDirectory {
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
    let host = NativeDirectory::new(7, options)
        .with_seed(seed)
        .with_seal(UNIT as u64)
        .with_parts(limits, 8 << 10);
    host.medium.borrow_mut().defect = defect;
    host
}

fn ten(next: &mut u64) -> Batch {
    Batch::new((0..10).map(|_| {
        *next += 1;
        let value = vec![(*next % 251) as u8; 120];
        Operation::Put(format!("k{next:08}").into_bytes(), value)
    }))
    .unwrap()
}

/// The open's work at a store grown to `files` run files, after a close that left its log
/// empty and after a sealing close with 64 KB of records; the run files it names.
fn opens(files: u64, seed: Seed, defect: Defect) -> (u64, [Work; 2]) {
    let root = tempfile::tempdir().unwrap();
    let host = host(seed, Defect::None);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let mut next = 0;
    while h.layout_counts().run_files[0] < files {
        h.commit(&ten(&mut next), Durability::Strict).unwrap();
        while h.maintain().unwrap() {}
    }
    let named = h.layout_counts().run_files[0];
    host.close(h).unwrap();
    host.medium.borrow_mut().defect = defect;
    let mut work = [Work::default(); 2];
    for (i, records) in [0, 640].into_iter().enumerate() {
        let mut h = host.open(root.path(), 1).unwrap();
        for _ in 0..records / 10 {
            h.commit(&ten(&mut next), Durability::Strict).unwrap();
        }
        host.close(h).unwrap();
        names::take_work();
        let h = host.open(root.path(), 1).unwrap();
        work[i] = names::take_work();
        host.close(h).unwrap();
    }
    (named, work)
}

/// Every kind's counts summed.
fn total(w: &Work) -> Count {
    w.by.iter().fold(Count::default(), |a, c| Count {
        opens: a.opens + c.opens,
        reads: a.reads + c.reads,
        read_bytes: a.read_bytes + c.read_bytes,
        lengths: a.lengths + c.lengths,
        listings: a.listings + c.listings,
    })
}

/// The list's pages an open may read past the slot: two a 145 files past it, for leaves
/// and the pages above them.
fn pages(files: u64) -> u64 {
    2 * files.saturating_sub(137).div_ceil(145)
}

/// The law at 6, 20 and 150 run files; answers the counts read.
fn law(seed: Seed, defect: Defect) -> Result<String, String> {
    let stores = [6, 20, 150].map(|files| opens(files, seed, defect));
    let (_, base) = stores[0];
    let mut out = Vec::new();
    for (files, work) in stores {
        for (log, w) in ["empty", "sealed"].into_iter().zip(work) {
            let (run, total) = (w.by[5], total(&w));
            let reading = format!(
                "{files} run files, {log} log: {} opens, {} reads, {} B, {} lengths, {} listings; \
                 of run files {} opens, {} reads, {} B",
                total.opens,
                total.reads,
                total.read_bytes,
                total.lengths,
                total.listings,
                run.opens,
                run.reads,
                run.read_bytes
            );
            let i = usize::from(log == "sealed");
            let others = |w: &Work| [0, 1, 2, 3, 4, 6, 7].map(|k| w.by[k]);
            let p = pages(files);
            let failure = if others(&w) != others(&base[i]) {
                Some("the files that are not run files were read otherwise")
            } else if run.opens > RUN_OPENS + p || run.reads > RUN_READS + p {
                Some("run-file opens or reads grew")
            } else if run.read_bytes > RUN_BYTES + 4096 * p {
                Some("run-file bytes grew")
            } else if run.lengths != files || total.listings != 0 {
                Some("length calls or listings grew past one a run file")
            } else if log == "empty" && total.read_bytes > EMPTY_BYTES + RUN_BYTES + 4096 * p {
                Some("an empty log's open read more than its bound")
            } else {
                None
            };
            if let Some(failure) = failure {
                return Err(format!("{failure}: {reading}"));
            }
            out.push(reading);
        }
    }
    Ok(out.join("\n"))
}

#[test]
fn an_open_reads_as_much_at_every_count_of_run_files() {
    let start = std::time::Instant::now();
    println!("{}", law(Seed::None, Defect::None).unwrap());
    println!("{:?}", start.elapsed());
    let refusal = law(Seed::OpenChecksAll, Defect::None).unwrap_err();
    assert!(
        refusal.starts_with("run-file opens or reads grew"),
        "{refusal}"
    );
    println!("seed: {refusal}");
    let refusal = law(Seed::None, Defect::OpensEveryRunFile).unwrap_err();
    assert!(
        refusal.starts_with("run-file opens or reads grew"),
        "{refusal}"
    );
    println!("seed: {refusal}");
}
