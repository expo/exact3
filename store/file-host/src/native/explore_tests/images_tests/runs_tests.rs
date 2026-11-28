//! The image mutator's run files: what an open reads of them, a run file or a part from
//! another store, and a failed run-file write.
use super::*;

/// What an open of a store grown to `files` run files does with them, after a close that
/// left its log empty: the run files named, then the open's length calls, opens and reads
/// of run files besides the list's pages past the slot.
fn open_work(files: u64, seed: exact_store_web::native::runs::Seed) -> [u64; 4] {
    use crate::native::open_work_tests::{opens, pages};
    let (named, [work, _]) = opens(files, seed, Defect::None);
    let (run, pages) = (work.by[5], pages(named));
    [named, run.lengths, run.opens - pages, run.reads - pages]
}

/// An open asks no run file's length at 6, 11, 19 and 150 run files, and opens and reads
/// at most the files its six table roots lie in, a header and a root page each, besides
/// the list's pages (LLP 1172.026.004.002.001 §1, item 5, and §5): the same bound at every
/// size, whatever files the tables lie in.
fn open_reads_hold(seed: exact_store_web::native::runs::Seed) -> Result<String, String> {
    let stores = [6, 11, 19, 150].map(|files| open_work(files, seed));
    let reading = format!("run files, and an open's lengths, opens and reads of them: {stores:?}");
    if stores.iter().any(|s| s[1] != 0) {
        return Err(format!("an open asked a run file's length: {reading}"));
    }
    match stores.iter().all(|s| s[2] <= 6 && s[3] <= 12) {
        true => Ok(reading),
        false => Err(format!("an open's work grew with the run files: {reading}")),
    }
}

#[test]
fn an_open_reads_as_much_at_eight_times_the_run_files() {
    println!(
        "{}",
        open_reads_hold(exact_store_web::native::runs::Seed::None).unwrap()
    );
}

#[test]
fn seeded_open_that_checks_every_run_file_is_refused() {
    let seed = exact_store_web::native::runs::Seed::OpenChecksAll;
    let refusal = open_reads_hold(seed).unwrap_err();
    assert!(refusal.starts_with("an open's work grew"), "{refusal}");
    println!("seed: {refusal}");
}

#[test]
fn seeded_open_that_asks_a_run_files_length_is_refused() {
    let seed = exact_store_web::native::runs::Seed::LengthAtOpen;
    let refusal = open_reads_hold(seed).unwrap_err();
    assert!(refusal.starts_with("an open asked"), "{refusal}");
    println!("seed: {refusal}");
}

#[test]
fn seeded_open_that_checks_only_a_run_files_sum_is_refused() {
    let base = bases(&|name| name == "parts").remove(0);
    let (name, _, _) = base.parts.iter().max_by_key(|p| p.2).unwrap();
    let mut m = base.image.clone();
    let twin = active(&base.twin) + name.rsplit('/').next().unwrap();
    m.get_mut(name).unwrap()[..64].copy_from_slice(&base.twin[&twin][..64]);
    assert!(judge(&base, &m, &super::reader).is_empty());
    let root = materialize(&m);
    let seed = exact_store_web::native::runs::Seed::SumOnly;
    let host = NativeDirectory::new(PARTITION, Default::default()).with_seed(seed);
    let rows = all_rows(&host.open(root.path(), 100).unwrap()).unwrap();
    let read = super::reader(&m).unwrap_err();
    println!("seed: reader {read}, writer {} rows", rows.len());
}

/// A value file cut to half, short of its published end: the open asks it nothing and
/// opens, and the first read of a value in it is refused as an open refused such a file
/// (LLP 1172.026.004.002.001 §5), never read short. Answers the refusal.
fn short_file(seed: exact_store_web::native::runs::Seed) -> Result<String, String> {
    let base = bases(&|name| name == "values").remove(0);
    let values = |b: &Vec<u8>| b.len() > 2 * UNIT && b[16] == 1;
    let (name, bytes) = (base.image.iter())
        .find(|(n, b)| file_role(n) == "run" && values(b))
        .ok_or("no value file")?;
    let cut = UNIT + (bytes.len() - UNIT) / 2;
    let mut m = base.image.clone();
    m.get_mut(name).unwrap().truncate(cut);
    let root = materialize(&m);
    let host = NativeDirectory::new(PARTITION, Default::default()).with_seed(seed);
    let h = (host.open(root.path(), 100)).map_err(|e| format!("the open refused: {e:?}"))?;
    let read = super::reader(&m).map(|r| r.0.len());
    let reading = format!("{name} cut to {cut} B: reader {read:?}");
    match all_rows(&h) {
        Err(Refusal::CannotRecover(e)) if e == "a run file is shorter than its published end" => {
            Ok(format!("{reading}, writer refused the first read: {e}"))
        }
        other => Err(format!("{reading}, writer {:?}", other.map(|r| r.len()))),
    }
}

#[test]
fn a_run_file_short_of_its_end_is_refused_at_its_first_read() {
    let seed = exact_store_web::native::runs::Seed::None;
    println!("{}", short_file(seed).unwrap());
}

#[test]
fn seeded_first_use_that_asks_no_length_is_refused() {
    let seed = exact_store_web::native::runs::Seed::UnmeasuredFiles;
    println!("seed: {}", short_file(seed).unwrap_err());
}

/// A part whose data block is the twin's: both decoders refuse it, and a writer seeded to
/// read a part's blocks without the sums its leaf entries state returns the twin's rows.
#[test]
fn seeded_part_reader_that_skips_the_leaf_block_sum_is_refused() {
    let base = bases(&|name| name == "parts").remove(0);
    let (name, offset, _) = base.parts.iter().max_by_key(|p| p.2).unwrap();
    let mut m = base.image.clone();
    let twin = active(&base.twin) + name.rsplit('/').next().unwrap();
    let (at, length) = blocks(&base.image[name][*offset..])[0];
    let block = offset + at..offset + at + length;
    m.get_mut(name).unwrap()[block.clone()].copy_from_slice(&base.twin[&twin][block]);
    assert!(judge(&base, &m, &super::reader).is_empty());
    let root = materialize(&m);
    let seed = exact_store_web::native::runs::Seed::UncheckedBlocks;
    let host = NativeDirectory::new(PARTITION, Default::default()).with_seed(seed);
    let rows = all_rows(&host.open(root.path(), 100).unwrap()).unwrap();
    let (k, _) = rows
        .iter()
        .find(|(k, v)| base.rows.get(k) != Some(v))
        .unwrap();
    println!("seed: row {k:?} was never acknowledged in this partition");
}

/// A run file fails out of space: a staging's making of it (`staged`), or its first write,
/// which for a staged file is its header at its first use. A write's failure stops the
/// writer: the call answers `HostFailure` and every later call the same. A staging writes
/// nothing a root names, so its failure is the call's answer and stops nothing (LLP
/// 1172.026.004.002.003 §10): a read is served, a job that needs a spare is refused once,
/// and maintenance then rests. Either way a reopen finds every acknowledged batch and
/// nothing else.
fn failed_run_write(staged: bool, defect: Defect) -> Result<String, String> {
    use std::{
        cell::{Cell, RefCell},
        collections::BTreeSet,
        rc::Rc,
    };
    let root = tempfile::tempdir().unwrap();
    let options = Options {
        freeze_bytes: 1,
        slice_bytes: 4096,
        ..Default::default()
    };
    let host = NativeDirectory::new(PARTITION, options).with_seal(16 << 10);
    host.medium.borrow_mut().defect = defect;
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let (runs, fired) = (
        Rc::new(RefCell::new(BTreeSet::new())),
        Rc::new(Cell::new(false)),
    );
    let (seen, done) = (runs.clone(), fired.clone());
    *host.fault.borrow_mut() = Some(Box::new(move |op: &NativeOp| {
        let hit = match op {
            NativeOp::Create(ino, to) | NativeOp::Rename(ino, _, to)
                if file_role(&to.to_string_lossy()) == "run" =>
            {
                seen.borrow_mut().insert(*ino);
                staged
            }
            NativeOp::Write(ino, _, _) => !staged && seen.borrow().contains(ino),
            _ => false,
        };
        let fire = hit && !done.replace(true);
        fire.then_some(std::io::ErrorKind::StorageFull)
    }));
    let mut rows = BTreeMap::new();
    let mut answer = Ok(true);
    for b in 0..64u32 {
        let batch: Vec<_> = (0..16u32)
            .map(|i| {
                (
                    (b * 16 + i)
                        .wrapping_mul(2_654_435_761)
                        .to_be_bytes()
                        .to_vec(),
                    vec![b as u8; 1000],
                )
            })
            .collect();
        let ops = batch
            .iter()
            .map(|(k, v)| Operation::Put(k.clone(), v.clone()));
        if h.commit(&Batch::new(ops).unwrap(), Durability::Strict)
            .is_err()
        {
            break;
        }
        rows.extend(batch);
        answer = Ok(true);
        while answer == Ok(true) {
            answer = h.maintain();
        }
        if answer.is_err() {
            break;
        }
    }
    let Err(first) = answer else {
        return Err(format!("no run-file write failed: {fired:?}"));
    };
    let mut seen = vec![format!("maintain answered {first:?}")];
    if staged {
        if first != Refusal::Full {
            return Err(format!("{} after a failed staging", seen[0]));
        }
        // A job that needs a spare is refused once, and the next slice stages again.
        let read = h.get(&[1]).err();
        let mut later = Vec::new();
        loop {
            let answer = h.maintain();
            if answer == Ok(false) || later.len() == 64 {
                break;
            }
            later.push(answer);
        }
        if read.is_some() || later.iter().filter(|a| a.is_err()).count() > 1 {
            return Err(format!("{}, then {read:?} and {later:?}", seen[0]));
        }
        drop(h);
        let again = NativeDirectory::new(PARTITION, options);
        let found = all_rows(&again.open(root.path(), 2).unwrap()).unwrap();
        if found.into_iter().collect::<BTreeMap<_, _>>() != rows {
            return Err(format!("{}; a reopen found other rows", seen[0]));
        }
        return Ok(format!("{}, later calls served", seen[0]));
    }
    if !matches!(first, Refusal::HostFailure(_)) {
        return Err(format!("{} after a failed run-file write", seen[0]));
    }
    let later = [
        h.commit(&put(&[PROBE], 20), Durability::Strict).err(),
        h.get(&[1]).err(),
        h.maintain().err(),
    ];
    if later.iter().any(|a| a.as_ref() != Some(&first)) {
        return Err(format!("{}, then {later:?}", seen[0]));
    }
    drop(h);
    let again = NativeDirectory::new(PARTITION, options);
    let found: BTreeMap<_, _> = all_rows(&again.open(root.path(), 2).unwrap())
        .unwrap()
        .into_iter()
        .collect();
    if found != rows {
        return Err(format!(
            "{}; a reopen found {} rows of {}",
            seen[0],
            found.len(),
            rows.len()
        ));
    }
    seen.push(format!(
        "and every later call the same; a reopen found {} rows",
        rows.len()
    ));
    Ok(seen.join(" "))
}

#[test]
fn a_failed_run_file_write_stops_the_writer() {
    println!("append: {}", failed_run_write(false, Defect::None).unwrap());
    println!("staged: {}", failed_run_write(true, Defect::None).unwrap());
}

#[test]
fn seeded_writer_that_answers_full_after_a_failed_run_file_write_is_refused() {
    println!(
        "seed: {}",
        failed_run_write(false, Defect::RunWriteAbsorbed).unwrap_err()
    );
}
