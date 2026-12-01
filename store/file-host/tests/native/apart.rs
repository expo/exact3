//! Values kept apart from their keys (LLP 1172.026.004.002.002, its third slice), each law
//! counted at 3,000 and 24,000 mixed rows, eightfold apart: the fills' bytes written a byte
//! input, one positioned read for each large value a read returns, a delete of large
//! values owing a merge, a sliced merge counting dropped pointers only at its boundary, and
//! an open that splits streams and spares from the root alone.
use super::*;
use crate::pace::{commits, serve, EditKind, History};
use exact_store_api::{Bound, Range};
use exact_store_web::native::runs::Seed;

const SIZES: [u32; 2] = [3_000, 24_000];

/// The fills' bounds, bytes written a byte input under the worker's service.
fn fills(sizes: &[u32], seed: Seed) -> Result<String, String> {
    let mut out = Vec::new();
    for &rows in sizes {
        for (history, bound) in [(History::Sequential, 2.2), (History::Scattered, 2.3)] {
            let s = serve(history, rows, None, EditKind::Stamp, seed);
            let ratio = s.written as f64 / s.input as f64;
            out.push(format!("{history:?} {rows}: {ratio:.3}"));
            if ratio > bound {
                return Err(format!(
                    "{history:?} {rows} wrote {ratio:.3} a byte, over {bound}"
                ));
            }
        }
    }
    Ok(out.join(", "))
}

#[test]
#[ignore = "the mixed fills at 3,000 and 24,000 rows, hourly"]
fn fills_write_at_most_their_bounds_with_values_apart() {
    println!("{}", fills(&SIZES, Seed::None).unwrap());
    // The seed: the threshold set to never, so every merge rewrites the values it meets.
    let refusal = fills(&SIZES[..1], Seed::NeverApart).unwrap_err();
    assert!(refusal.starts_with("Scattered 3000 wrote"), "{refusal}");
    println!("{refusal}");
}

/// A store filled with the scattered history at `rows`, then a tenth of its keys edited and
/// a tenth deleted, at rest, with its rows as a map holds them.
fn filled(
    rows: u32,
    seed: Seed,
) -> (
    tempfile::TempDir,
    exact_store_file_host::Handle,
    BTreeMap<Vec<u8>, Vec<u8>>,
) {
    let dir = tempfile::tempdir().unwrap();
    let mut h = NativeDirectory::new(1, Default::default())
        .with_seed(seed)
        .with_descriptors(8)
        .create(dir.path(), 1, 1)
        .unwrap();
    let mut map = BTreeMap::new();
    let mut apply = |h: &mut exact_store_file_host::Handle, batch: &Batch| {
        for (key, value) in batch.entries() {
            match value {
                Some(value) => map.insert(key.to_vec(), value.to_vec()),
                None => map.remove(key),
            };
        }
        loop {
            match h.commit(batch, Durability::Relaxed) {
                Ok(()) => break,
                Err(Refusal::Busy) => assert!(h.maintain().unwrap()),
                Err(error) => panic!("mixed fill: {error}"),
            }
        }
    };
    for (batch, _) in commits(History::Scattered, rows, EditKind::Stamp) {
        apply(&mut h, &batch);
    }
    for chunk in (0..rows / 10).collect::<Vec<u32>>().chunks(100) {
        let edits = chunk
            .iter()
            .map(|n| crate::pace::mixed(n * 7 % rows, 9, EditKind::Stamp));
        apply(&mut h, &Batch::new(edits).unwrap());
        let deletes = chunk.iter().map(|n| (n * 11 % rows).to_be_bytes().to_vec());
        apply(&mut h, &Batch::new(deletes.map(Operation::Delete)).unwrap());
    }
    // The read counts are for the stored values, including the ones in the last log.
    if h.log_occupancy().0 != 0 {
        let (page, request_bytes) = page_needing_empty_logs();
        assert_eq!(h.commit(&page, Durability::Relaxed), Err(Refusal::Busy));
        while h.log_occupancy().0 != 0 {
            assert!(h.maintain().unwrap());
        }
        h.withdraw(request_bytes, 1);
    }
    while h.maintain().unwrap() {}
    (dir, h, map)
}

/// Every get, gather and range agrees with the map, each large value it returns read once.
fn reads(rows: u32, seed: Seed) -> Result<String, String> {
    let (_dir, h, map) = filled(rows, seed);
    let large = |v: &Vec<u8>| v.len() >= 1024;
    let value_reads = || h.layout_counts().reads[2];
    let before = value_reads();
    let mut got = 0;
    for n in 0..rows {
        let key = n.to_be_bytes();
        let answer = h.get(&key).map_err(|e| format!("get {n}: {e:?}"))?;
        if answer.as_ref() != map.get(&key[..]) {
            return Err(format!("get {n} disagrees with the map"));
        }
        got += u64::from(answer.as_ref().is_some_and(large));
    }
    let gets = value_reads() - before;
    let keys: Vec<[u8; 4]> = (0..rows).map(u32::to_be_bytes).collect();
    let before = value_reads();
    for chunk in keys.chunks(64) {
        let asked: Vec<&[u8]> = chunk.iter().map(|k| &k[..]).collect();
        let answers = h.get_many(&asked).map_err(|e| format!("gather: {e:?}"))?;
        for (key, answer) in asked.iter().zip(answers) {
            if answer.as_ref() != map.get(*key) {
                return Err("a gather disagrees with the map".into());
            }
        }
    }
    let gathered = value_reads() - before;
    let before = value_reads();
    let mut ranged = Vec::new();
    let all = Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    };
    (h.range(all, &mut |k, v| {
        ranged.push((k.to_vec(), v.to_vec()));
        true
    }))
    .map_err(|e| format!("range: {e:?}"))?;
    if ranged != map.clone().into_iter().collect::<Vec<_>>() {
        return Err("a range disagrees with the map".into());
    }
    let ranges = value_reads() - before;
    let expected = map.values().filter(|v| large(v)).count() as u64;
    if (gets, gathered, ranges) != (got, expected, expected) {
        return Err(format!(
            "value reads {gets}, {gathered}, {ranges} for {got}, {expected}, {expected} large values"
        ));
    }
    Ok(format!(
        "{rows} rows: {expected} large values, one read each by get, gather and range"
    ))
}

/// One byte of the first value of each value file flipped on the medium: a read of its key
/// is refused by name, and nothing else is.
fn flipped(rows: u32, seed: Seed) -> Result<String, String> {
    let (dir, h, map) = filled(rows, seed);
    let mut flipped = 0;
    for (name, bytes) in image(dir.path()) {
        let leaf = name.rsplit('/').next().unwrap();
        if leaf.starts_with('r') && bytes.len() > 4096 && bytes[16] == 1 {
            let path = dir.path().join(&name);
            let mut bytes = bytes;
            bytes[4096 + 7] ^= 1;
            fs::write(path, bytes).unwrap();
            flipped += 1;
        }
    }
    let mut refused = 0;
    for n in 0..rows {
        let key = n.to_be_bytes();
        match h.get(&key) {
            Ok(answer) if answer.as_ref() == map.get(&key[..]) => {}
            Ok(_) => {
                return Err(format!(
                    "get {n} returned a value its pointer does not name"
                ))
            }
            Err(Refusal::CannotRecover(_)) => refused += 1,
            Err(e) => return Err(format!("get {n}: {e:?}")),
        }
    }
    if refused == 0 {
        return Err("no read refused a flipped value".into());
    }
    Ok(format!(
        "{rows} rows: {refused} reads of {flipped} flipped values refused"
    ))
}

#[test]
#[ignore = "reads of mixed stores at 3,000 and 24,000 rows, hourly"]
fn every_read_agrees_and_reads_each_large_value_once() {
    for rows in SIZES {
        println!("{}", reads(rows, Seed::None).unwrap());
        println!("{}", flipped(rows, Seed::None).unwrap());
    }
    // The seed: a read that skips the value's checksum returns the flipped byte.
    let refusal = flipped(SIZES[0], Seed::UncheckedValues).unwrap_err();
    assert!(
        refusal.contains("a value its pointer does not name"),
        "{refusal}"
    );
    println!("{refusal}");
}

/// 2,048 keys of 64 KiB values, then a run deleting each: whether a merge is owed once the
/// deletes are flushed, before any merge runs.
fn deletes_owe(seed: Seed) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    // Each batch is frozen and flushed as it commits, the deletes' among them.
    let options = exact_store_web::Options {
        freeze_bytes: 1,
        ..Default::default()
    };
    let mut h = NativeDirectory::new(1, options)
        .with_seed(seed)
        .with_descriptors(8)
        .create(dir.path(), 1, 1)
        .unwrap();
    let key = |n: u32| n.to_be_bytes().to_vec();
    for chunk in (0..2_048).collect::<Vec<u32>>().chunks(32) {
        let puts = chunk
            .iter()
            .map(|&n| Operation::Put(key(n), vec![n as u8; 64 << 10]));
        let batch = Batch::new(puts).unwrap();
        while h.commit(&batch, Durability::Relaxed) == Err(Refusal::Busy) {
            h.maintain().unwrap();
        }
    }
    while h.maintain().unwrap() {}
    let batch = Batch::new((0..2_048).map(|n| Operation::Delete(key(n)))).unwrap();
    h.commit(&batch, Durability::Relaxed).unwrap();
    while h.maintain().unwrap() {}
    // At rest, a merge the deletes owed has dropped the puts they hide.
    let tables = h.layout_tables().unwrap();
    let parts = tables.iter().flatten();
    let (rows, deletes) = parts.fold((0, 0), |(r, d), p| (r + p.rows, d + p.deletes));
    match rows == deletes {
        true => Ok(()),
        false => Err(format!(
            "a delete of 2,048 keys of 64 KiB owes no merge: {} runs list {} puts at rest",
            tables.len(),
            rows - deletes
        )),
    }
}

#[test]
#[ignore = "a delete of 128 MiB of values, hourly"]
fn a_delete_of_large_values_owes_a_merge() {
    deletes_owe(Seed::None).unwrap();
    // The seed: levels and deletes weighed by part bytes alone.
    let refusal = deletes_owe(Seed::PartBytesOnly).unwrap_err();
    assert!(refusal.contains("owes no merge"), "{refusal}");
    println!("{refusal}");
}

/// The open of a filled store: its run-file reads, writes and listed value files.
fn opened(rows: u32, seed: Seed) -> (u64, u64, usize) {
    let (dir, mut h, _) = filled(rows, Seed::None);
    let key = b"replay tail";
    let tail = Batch::new([Operation::Put(key.to_vec(), vec![1])]).unwrap();
    // An idle replacement may already have closed the log. Leave a tail in both stores.
    h.commit(&tail, Durability::Relaxed).unwrap();
    drop(h);
    let values = image(dir.path())
        .iter()
        .filter(|(name, bytes)| {
            let leaf = name.rsplit('/').next().unwrap();
            leaf.starts_with('r') && bytes.len() >= 4096 && bytes[16] == 1
        })
        .count();
    NativeDirectory::take_work();
    let h = NativeDirectory::new(1, Default::default())
        .with_seed(seed)
        .open(dir.path(), 1)
        .unwrap();
    let run_reads = NativeDirectory::take_work().by[5].reads;
    let writes = h.take_io().write_calls;
    assert_eq!(h.get(key), Ok(Some(vec![1])));
    (run_reads, writes, values)
}

/// Both opens take file kinds from the root. Each writes one recovered log, one slot root,
/// one flagged first head and one unflagged witness after the slots barrier.
fn opens(seed: Seed) -> Result<String, String> {
    let [small, large] = SIZES.map(|rows| opened(rows, seed));
    assert!(
        small.2 > 0 && large.2 > small.2,
        "value files: {small:?} {large:?}"
    );
    if large.0 > small.0 || [small.1, large.1] != [4, 4] {
        return Err(format!(
            "the opens read run files {} and {} times and wrote {} and {} for {} and {} value files",
            small.0, large.0, small.1, large.1, small.2, large.2
        ));
    }
    Ok(format!(
        "opens of {} and {} value files made {} and {} run-file reads, and {} and {} writes",
        small.2, large.2, small.0, large.0, small.1, large.1
    ))
}

#[test]
#[ignore = "opens of mixed stores at 3,000 and 24,000 rows, hourly"]
fn an_open_splits_streams_from_the_root_alone() {
    println!("{}", opens(Seed::None).unwrap());
    // The seed: each file's kind read from its header at the open.
    let refusal = opens(Seed::KindFromHeader).unwrap_err();
    assert!(refusal.starts_with("the opens read"), "{refusal}");
    println!("{refusal}");
}

/// Two revisions of `rows` scattered mixed rows under short slices, so merges that drop the
/// first revision's pointers stop mid-run: the independent reader reads the layout each
/// slice publishes, at most `samples` of them, and finds each value file listed and
/// referenced by the lengths its pointers name (§2.7).
fn sliced(rows: u32, samples: u32, seed: Seed) -> Result<String, String> {
    let root = tempfile::tempdir().unwrap();
    let options = exact_store_web::Options {
        freeze_bytes: 256 << 10,
        level_bytes: 1 << 20,
        ..Default::default()
    };
    let limits = exact_store_web::native::parts::Limits {
        cap: 16 << 10,
        floor: 4 << 10,
    };
    let mut h = NativeDirectory::new(7, options)
        .with_seed(seed)
        .with_descriptors(8)
        .with_seal(4 << 20)
        .with_parts(limits, 16 << 10)
        .create(root.path(), 11, 1)
        .unwrap();
    let mut map = BTreeMap::new();
    let (mut read, mut slices) = (0, 0);
    let scatter = |n: u32| (u64::from(n) * 7_919 % u64::from(rows)) as u32;
    for revision in 0..2 {
        for chunk in (0..rows).collect::<Vec<u32>>().chunks(100) {
            let puts: Vec<_> = (chunk.iter())
                .map(|&n| crate::pace::mixed(scatter(n), revision, EditKind::Stamp))
                .collect();
            for put in &puts {
                if let Operation::Put(k, v) = put {
                    map.insert(k.clone(), v.clone());
                }
            }
            let batch = Batch::new(puts).unwrap();
            while h.commit(&batch, Durability::Relaxed) == Err(Refusal::Busy) {
                h.maintain()
                    .map_err(|e| format!("the store refused a slice: {e:?}"))?;
                slices += u32::from(h.layout_counts().merging);
                if h.layout_counts().merging && read < samples {
                    read += 1;
                    if !matches!(
                        reference(root.path()),
                        exact_store_reader::Outcome::Store(_)
                    ) {
                        return Err(format!(
                            "the reader refused a slice of a merge at {rows} rows, revision {revision}"
                        ));
                    }
                }
            }
        }
    }
    while h
        .maintain()
        .map_err(|e| format!("the store refused a slice: {e:?}"))?
    {}
    let exact_store_reader::Outcome::Store(s) = reference(root.path()) else {
        return Err(format!(
            "the reader refused the store at rest at {rows} rows"
        ));
    };
    for (key, value) in &map {
        if h.get(key).map_err(|e| format!("get: {e:?}"))?.as_ref() != Some(value) {
            return Err(format!(
                "a get disagrees with the map at rest at {rows} rows"
            ));
        }
    }
    if s.rows != map.into_iter().collect::<Vec<_>>() {
        return Err(format!("the reader read other rows at rest at {rows} rows"));
    }
    if read == 0 {
        return Err(format!("no merge stopped mid-run at {rows} rows"));
    }
    Ok(format!(
        "{rows} rows: {slices} slices of merges, {read} read midway, {} values read at rest",
        h.layout_counts().reads[2]
    ))
}

#[test]
#[ignore = "sliced merges of mixed rows at 3,000 and 24,000 rows, hourly"]
fn a_sliced_merge_counts_dropped_pointers_at_its_boundary() {
    for rows in SIZES {
        println!("{}", sliced(rows, 24, Seed::None).unwrap());
    }
    // The seed: a slice subtracts every pointer the merge dropped, past its boundary too.
    let refusal = sliced(SIZES[0], 24, Seed::DropsAsMet).unwrap_err();
    assert!(refusal.contains("refused a slice"), "{refusal}");
    println!("{refusal}");
}
