//! The worker's service on format 2 (LLP 1172.026.004.002.002 §3.3): a commit call pays
//! only for itself, slices are owed by the records committed, and at most eight requests
//! go ahead of owed work.
use super::*;
use debt::{Request, SLICE_RECORDS};
use exact_store_api::Operation;
use exact_store_web::native::{FRAME, UNIT};

fn mixed(key: u32, revision: u32) -> Operation {
    let mut value = vec![(key % 251) as u8; if key % 2 == 0 { 100 } else { 16 << 10 }];
    let tail = value.len() - 4;
    value[tail..].copy_from_slice(&revision.to_be_bytes());
    Operation::Put(key.to_be_bytes().to_vec(), value)
}

/// What the driver saw: offers refused while the logs had room and those refused at
/// their bound, the slices owed against the records' 256 KiB units (twice them near a
/// bound), and the most a strict batch of 100 wrote and synced in its call.
#[derive(Debug, Default)]
struct Calls {
    refused: u64,
    waits: u64,
    owed: u64,
    units: u64,
    strict: (u64, u64),
}

/// A mixed strict batch writes an engine record, framing for both logs, and one head
/// unit. The engine record can start mid-unit, while the strict host frame starts at
/// a tear unit. At the three-batch cadence the engine can cross one more boundary.
fn strict_write_bound(request: &Request) -> u64 {
    let unit = UNIT as u64;
    let continuation = 8;
    let record = request.record();
    let framed = record + continuation * record.div_ceil(unit - continuation) + FRAME as u64;
    let host = continuation * framed.saturating_sub(unit).div_ceil(unit - continuation);
    framed + host + unit
}

/// One request offered at one worker opportunity an offer, the least supply: a slice,
/// then the offer, again while it is refused. Every call is checked to run no
/// maintenance, and every refusal to come from the logs' bound.
fn offer(h: &mut Handle, batch: &Batch, mode: Durability, calls: &mut Calls) -> Result<(), String> {
    let request = Request::measure(batch);
    let entries = request.entries as usize;
    loop {
        h.maintain().unwrap();
        let room = request.admit(h.store.log_occupancy(), &h.options, mode);
        let (before, owed) = (h.store.written().maintained, h.owed_slices());
        let written = h.layout_counts().written;
        h.take_io();
        let reply = h.commit(batch, mode);
        let io = h.take_io();
        if io.maintenance_slices != 0
            || h.store.written().maintained != before
            || h.layout_counts().written != written
        {
            return Err("a commit call wrote a maintenance byte".into());
        }
        match reply {
            Ok(()) => {
                // Twice the units near a bound, read where the commit reads it.
                if h.owed_slices() > owed {
                    calls.owed += h.owed_slices() - owed;
                    let near = u8::from(h.near_bound());
                    calls.units += request.record().div_ceil(SLICE_RECORDS) << near;
                }
                if entries == 100 && mode == Durability::Strict {
                    calls.strict.0 = calls.strict.0.max(io.write_bytes);
                    calls.strict.1 = calls.strict.1.max(io.sync_calls);
                    let bound = strict_write_bound(&request);
                    if io.write_bytes > bound || io.sync_calls != 1 || io.directory_syncs != 0 {
                        return Err(format!(
                            "a strict batch of 100 wrote {} B (bound {bound}), with {} file barriers and {} directory syncs",
                            io.write_bytes, io.sync_calls, io.directory_syncs
                        ));
                    }
                }
                return Ok(());
            }
            Err(Refusal::Busy) if room.is_err() => calls.waits += 1,
            Err(Refusal::Busy) => calls.refused += 1,
            Err(error) => return Err(format!("{error:?}")),
        }
    }
}

/// A mixed fill of `rows` in batches of 350, every tenth strict, then 100 strict batches
/// of 100 scattered rows, under the worker's service.
fn served(rows: u32, seed: ServiceSeed) -> Result<Calls, String> {
    let root = tempfile::tempdir().unwrap();
    let mut h = NativeDirectory::new(1, Options::default())
        .create(root.path(), 1, 1)
        .unwrap();
    h.seed_service(seed);
    let mut calls = Calls::default();
    for (n, at) in (0..rows).step_by(350).enumerate() {
        let batch = Batch::new((at..rows.min(at + 350)).map(|key| mixed(key, 0))).unwrap();
        let mode = match (n + 1) % 10 {
            0 => Durability::Strict,
            _ => Durability::Relaxed,
        };
        offer(&mut h, &batch, mode, &mut calls)?;
    }
    for n in 0..100 {
        let keys =
            (n * 100..(n + 1) * 100).map(|at| (u64::from(at) * 7_919 % u64::from(rows)) as u32);
        let batch = Batch::new(keys.map(|key| mixed(key, n + 1))).unwrap();
        offer(&mut h, &batch, Durability::Strict, &mut calls)?;
    }
    if calls.refused != 0 {
        return Err(format!("{} offers refused with room", calls.refused));
    }
    if calls.owed != calls.units {
        return Err(format!(
            "{} slices owed for {} units",
            calls.owed, calls.units
        ));
    }
    Ok(calls)
}

fn commit_calls(rows: u32) {
    let calls = served(rows, ServiceSeed::None).unwrap();
    println!("{rows} mixed rows: {calls:?}");
    let gated = served(rows, ServiceSeed::DebtGate).unwrap_err();
    assert!(gated.ends_with(" offers refused with room"), "{gated}");
    let flat = served(rows, ServiceSeed::OnePerCommit).unwrap_err();
    assert!(flat.contains(" slices owed for "), "{flat}");
    println!("seeds: {gated}; {flat}");
}

#[test]
fn a_commit_call_pays_only_for_itself_at_3_000_mixed_rows() {
    commit_calls(3_000);
}

#[test]
#[ignore = "24,000 mixed rows, hourly"]
fn a_commit_call_pays_only_for_itself_at_24_000_mixed_rows() {
    commit_calls(24_000);
}

/// A bulk request waits behind owed slices while 64 reads are queued: at most eight go in
/// a row before an owed slice or the bulk request.
fn jumps(seed: ServiceSeed) -> Result<(), String> {
    let root = tempfile::tempdir().unwrap();
    let mut h = NativeDirectory::new(1, Options::default())
        .create(root.path(), 1, 1)
        .unwrap();
    h.seed_service(seed);
    let page = |key: u32, n: u32| Batch::new((0..100).map(|at| mixed(key + at, n))).unwrap();
    h.commit(&page(0, 0), Durability::Strict).unwrap();
    let bulk = page(200, 0);
    let request = Request::measure(&bulk);
    let (bytes, entries) = (request.bytes as usize, request.entries as usize);
    assert!(h.commit_held(bytes, entries), "no slice is owed");
    let (mut queued, mut run, mut slices) = (64, 0, 0);
    loop {
        if queued > 0 && h.jump(true) {
            h.get(&3u32.to_be_bytes()).unwrap();
            queued -= 1;
            run += 1;
            if run > 8 {
                return Err(format!("{run} requests jumped owed work"));
            }
            continue;
        }
        run = 0;
        if h.commit_held(bytes, entries) {
            h.maintain().unwrap();
            slices += 1;
            continue;
        }
        h.commit(&bulk, Durability::Strict).unwrap();
        break;
    }
    if queued == 0 {
        return Err("a bulk request behind 64 reads".into());
    }
    println!(
        "bulk served after {slices} slices, {} requests ahead",
        64 - queued
    );
    Ok(())
}

#[test]
fn eight_requests_jump_owed_work_and_no_more() {
    jumps(ServiceSeed::None).unwrap();
    let refusal = jumps(ServiceSeed::UnlimitedJumps).unwrap_err();
    assert_eq!(refusal, "9 requests jumped owed work");
    println!("{refusal}");
}
