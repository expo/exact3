//! The cost of spares on the aged history (LLP 1172.026.004.002.003 §10, §14; LLP
//! 1177.010 W10). Workload: the strict batches of 100 mixed rows and the store's rows, at
//! 3,000 and 24,000. Counted work: each maintenance call that stages spares, its barriers
//! less the witnesses it wrote, and its directory syncs less retirement's own (an unlink
//! makes none: §10); and every barrier and directory sync of the history
//! through rest. Bound: a staging makes no barrier, and the stagings make at most 0.2
//! directory syncs a strict batch, two spares taken for each at least. A seeded staging of
//! one spare a directory sync is refused. Time is recorded beside the counts.
use super::pace::{commits, history_edits, History};
use exact_store_api::{Durability, Refusal, Store};
use exact_store_file_host::NativeDirectory;
use exact_store_web::native::runs::Seed;
use exact_store_web::Options;

/// What the aged history at `rows` counted: strict batches; barriers and directory syncs
/// in all, and those the stagings caused; the calls that staged, and their spares by
/// stream.
struct Spared {
    batches: u64,
    all: [u64; 2],
    spares: [u64; 2],
    stagings: u64,
    made: [u64; 4],
}

fn aged(rows: u32, seed: Seed) -> Spared {
    let dir = tempfile::tempdir().unwrap();
    let mut h = NativeDirectory::new(1, Options::default())
        .with_seed(seed)
        .create(dir.path(), 1, 1)
        .unwrap();
    for (batch, durability) in commits(History::Sequential, rows, Default::default()) {
        while h.commit(&batch, durability) == Err(Refusal::Busy) {
            h.maintain().unwrap();
        }
    }
    while h.maintain().unwrap() {}
    h.take_io();
    let before = h.layout_counts().made;
    let mut s = Spared {
        batches: 0,
        all: [0; 2],
        spares: [0; 2],
        stagings: 0,
        made: [0; 4],
    };
    let mut made = before;
    let witnessed = |h: &exact_store_file_host::Handle| h.witnesses().counts.iter().sum::<u64>();
    let retiring = |h: &exact_store_file_host::Handle| h.witnesses().retired.syncs;
    let mut call = |h: &mut exact_store_file_host::Handle, s: &mut Spared| {
        let (witnesses, retired) = (witnessed(h), retiring(h));
        let more = h.maintain().unwrap();
        let (witnesses, retired) = (witnessed(h) - witnesses, retiring(h) - retired);
        let io = h.take_io();
        let now = h.layout_counts().made;
        s.all[0] += io.sync_calls;
        s.all[1] += io.directory_syncs;
        if now != made {
            // A witness the live log owes may fall due in the same call.
            s.spares[0] += io.sync_calls - witnesses;
            // Retirement's own sync, past its cap or at idle, may fall in the same call.
            s.spares[1] += io.directory_syncs - retired;
            s.stagings += 1;
            made = now;
        }
        more
    };
    for (batch, durability) in commits(History::Aged, rows, history_edits()) {
        let bytes = 4
            + (batch.entries())
                .map(|(k, v)| 8 + k.len() + v.map_or(0, <[u8]>::len))
                .sum::<usize>();
        let entries = batch.entries().count();
        loop {
            while h.commit_held(bytes, entries) && call(&mut h, &mut s) {}
            let reply = h.commit(&batch, durability);
            let io = h.take_io();
            s.all[0] += io.sync_calls;
            s.all[1] += io.directory_syncs;
            match reply {
                Ok(()) => break,
                Err(Refusal::Busy) => assert!(call(&mut h, &mut s), "refused at rest"),
                Err(e) => panic!("refused {e:?}"),
            }
        }
        s.batches += u64::from(durability == Durability::Strict && entries > 0);
    }
    while call(&mut h, &mut s) {}
    s.made = std::array::from_fn(|i| made[i] - before[i]);
    s
}

/// The law at 3,000 and 24,000 rows under `seed`: answers the counts, or the first bound
/// broken with them.
fn law(seed: Seed) -> Result<String, String> {
    let mut readings = Vec::new();
    for rows in [3_000, 24_000] {
        let started = std::time::Instant::now();
        let s = aged(rows, seed);
        let n = s.batches as f64;
        let reading = format!(
            "{rows} rows, {} strict batches: all {:.3} barriers and {:.3} directory syncs a batch; {} stagings of {:?} spares by stream, {} barriers, {:.3} directory syncs a batch; {:?}",
            s.batches,
            s.all[0] as f64 / n,
            s.all[1] as f64 / n,
            s.stagings,
            s.made,
            s.spares[0],
            s.spares[1] as f64 / n,
            started.elapsed()
        );
        if s.spares[0] > 0 {
            return Err(format!("a staging made a barrier: {reading}"));
        }
        if s.spares[1] as f64 > 0.2 * n {
            return Err(format!(
                "stagings made over 0.2 directory syncs a batch: {reading}"
            ));
        }
        readings.push(reading);
    }
    Ok(readings.join("\n"))
}

#[test]
fn spares_make_no_barrier_and_a_fifth_of_a_directory_sync_a_strict_batch() {
    println!("{}", law(Seed::None).unwrap());
}

#[test]
fn seeded_staging_of_one_spare_a_directory_sync_is_refused() {
    let refusal = law(Seed::StageOne).unwrap_err();
    assert!(refusal.starts_with("stagings made over"), "{refusal}");
    println!("seed: {refusal}");
}
