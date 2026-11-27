//! The image mutator's run files: what an open reads of them, a run file or a part from
//! another store, and a failed run-file write.
use super::*;

/// The run files a history leaves, and the reads of run files an open of it makes: a
/// history of `batches` strict batches into run files sealed at 16 KiB, run out and closed.
fn open_reads(batches: u32, seed: exact_store_web::native::runs::Seed) -> (usize, usize) {
    let root = tempfile::tempdir().unwrap();
    let options = Options {
        freeze_bytes: 1,
        slice_bytes: 4096,
        ..Default::default()
    };
    let host = NativeDirectory::new(PARTITION, options)
        .with_seal(16 << 10)
        .with_seed(seed);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    for b in 0..batches {
        let ops = (0..16u32).map(|i| {
            let key = (b * 16 + i).wrapping_mul(2_654_435_761).to_be_bytes();
            Operation::Put(key.to_vec(), vec![b as u8; 4000])
        });
        h.commit(&Batch::new(ops).unwrap(), Durability::Strict)
            .unwrap();
        while h.maintain().unwrap() {}
    }
    host.close(h).unwrap();
    let run = |op: &NativeOp| match op {
        NativeOp::Read(p) => p
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('r')),
        _ => false,
    };
    let files = files(&Tree::take(root.path()).image())
        .iter()
        .filter(|n| file_role(n) == "run")
        .count();
    host.events.take();
    drop(host.open(root.path(), 2).unwrap());
    (
        files,
        host.events.take().iter().filter(|op| run(op)).count(),
    )
}

/// An open reads no run file but its table roots' and its spares' headers and its roots
/// (LLP 1172.026.004.002.001 §1, item 5, and §5): as many reads at eight times the run
/// files.
fn open_reads_hold(seed: exact_store_web::native::runs::Seed) -> Result<String, String> {
    let (small, large) = (open_reads(4, seed), open_reads(192, seed));
    let reading = format!("run files and an open's reads of them: {small:?} and {large:?}");
    if large.0 < 8 * small.0 {
        return Err(format!("{reading}: the history leaves too few run files"));
    }
    match large.1 <= small.1 + 6 {
        true => Ok(reading),
        false => Err(reading),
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
    println!("{}", open_reads_hold(seed).unwrap_err());
}

/// A run file whose header is the twin's: both decoders refuse it, and a writer seeded to
/// check the header's sum but not the identities it states opens the store.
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

/// A run file's write fails out of space, a new file's header (`staged`) or an append
/// past a published end: the call answers `HostFailure`, every later call answers the
/// same, and a reopen finds every acknowledged batch and nothing else.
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
    let header = exact_store_web::native::run_header(0, 0);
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
                false
            }
            NativeOp::Write(_, 0, b) => staged && b[..16] == header[..16],
            NativeOp::Write(ino, at, _) => !staged && *at >= UNIT && seen.borrow().contains(ino),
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
    for staged in [false, true] {
        println!(
            "seed: {}",
            failed_run_write(staged, Defect::RunWriteAbsorbed).unwrap_err()
        );
    }
}
