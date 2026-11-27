//! What a job does for each entry of its slices (LLP 1172.026.004 §5; W10). A slice is cut
//! by bytes, so a slice of short entries holds many, and a call costs by them. Counted:
//! the pairs of keys put in order, and the bytes taken through the checksum's tables.
use super::{ahead::runs, churn::Volume, *};
use exact_store_api::Operation;

const ORDERED: &str = "a job put more pairs of keys in order than an input for each entry";
const SUMMED: &str = "a job summed more than its files and each key it read once";

/// The join of `inputs` runs of `rows` entries each, whose keys fall between one
/// another's, under values of `value` bytes. The law, for E entries read from I inputs
/// of B blocks, into an output of O blocks: at most I E + (I + 2) (B + O) + I pairs of
/// keys are put in order, one an entry as its block is read, one less than the inputs
/// that hold a key as the least is chosen, and two a block and a choice more where a
/// block is full; and the bytes summed sixteen a step are at most the files read and
/// written and the keys once, since a key's checksum sets its filter bits in the block
/// it is read from and in the block it is written to.
fn joined(
    inputs: usize,
    rows: usize,
    value: usize,
    defect: Defect,
) -> Result<[u64; 2], &'static str> {
    merged(inputs, rows, value, false, defect)
}

/// The same with the frozen memtable where `frozen`: a flush that takes every run with
/// it, of `rows` keys more, each beside a key of the runs. The memtable is an input, so
/// I is one more; its entries are read from no block and its keys are summed once.
fn merged(
    inputs: usize,
    rows: usize,
    value: usize,
    frozen: bool,
    defect: Defect,
) -> Result<[u64; 2], &'static str> {
    let (volume, mut store) = runs(&vec![vec![value; rows]; inputs]);
    if frozen {
        let beside = |row| {
            let mut key = super::run_law::key_bytes(row as u32);
            key[5] = 1;
            Operation::Put(key.to_vec(), vec![9; value])
        };
        let batch = Batch::new((0..rows).map(beside)).unwrap();
        store.commit(&batch, Durability::Relaxed).unwrap();
    }
    store.defect = defect;
    let blocks = |store: &WebStore<Volume>| -> u64 {
        let files = &mut *store.files.borrow_mut();
        store
            .runs
            .iter()
            .map(|run| run.blocks(files).len() as u64)
            .sum()
    };
    let lengths =
        |store: &WebStore<Volume>| store.runs.iter().map(|run| run.file.length).sum::<u64>();
    let (read, files) = (blocks(&store), lengths(&store));
    let all = inputs + usize::from(frozen);
    let keys = (all * rows * super::run_law::key_bytes(0).len()) as u64;
    let chosen = [Chosen::Join(inputs), Chosen::Flush(inputs)][usize::from(frozen)];
    assert!(store.choose_job(chosen));
    super::parts::compares();
    super::parts::taken();
    while {
        volume.serve(&store);
        store.maintain().unwrap()
    } {}
    let (ordered, [_, summed]) = (super::parts::compares(), super::parts::taken());
    assert_eq!(
        (store.runs.len(), store.runs[0].rows),
        (1, (all * rows) as u64)
    );
    let (entries, inputs) = ((all * rows) as u64, all as u64);
    let pairs = inputs * entries + (inputs + 2) * (read + blocks(&store)) + inputs;
    let bytes = files + lengths(&store) + keys;
    println!(
        "a join of {inputs} runs of {rows} entries under {value} B: {ordered} pairs of keys of {pairs}, \
         {summed} B summed of {bytes}, {keys} B of keys"
    );
    if ordered > pairs {
        return Err(ORDERED);
    }
    if summed > bytes {
        return Err(SUMMED);
    }
    Ok([ordered, summed])
}

/// At 250 and at 2,000 entries an input, of three inputs, under no value and under 300
/// bytes: the pairs and the bytes grow with the entries and stay inside the law.
#[test]
fn a_job_orders_an_input_for_each_entry_and_sums_each_key_once() {
    for value in [0, 300] {
        let small = joined(3, 250, value, Defect::None).unwrap();
        let large = joined(3, 2_000, value, Defect::None).unwrap();
        assert!(
            large[0] >= 7 * small[0] && large[0] <= 9 * small[0],
            "{small:?} {large:?}"
        );
    }
    assert!(joined(2, 2_000, 0, Defect::None).is_ok());
    for rows in [250, 2_000] {
        assert!(merged(2, rows, 0, true, Defect::None).is_ok());
    }
}

/// A run of two blocks of two one-byte keys each, read by a cursor; `patch` is put over
/// the first key of the first block, under a block checksum that holds.
fn read(keys: [[u8; 2]; 2], patch: Option<u8>, defect: Defect) -> Result<(), Refusal> {
    let mut tree = crate::run::Tree::default();
    let (mut bytes, mut first) = (crate::format::header(3), 0);
    for keys in keys {
        let mut block = crate::run::BlockBuilder::default();
        (keys.iter()).for_each(|key| block.push(&[*key], Some(&[1]), None, None));
        bytes.extend(block.finish(bytes.len() as u64, &mut tree, None)?);
        first = [first, bytes.len()][usize::from(first == 0)];
    }
    if let Some(key) = patch {
        // The first block begins at 16: an entry's header of six bytes, then its key.
        bytes[22] = key;
        let sum = crate::format::checksum(&[&bytes[16..first - 4]]);
        bytes[first - 4..first].copy_from_slice(&sum.to_le_bytes());
    }
    while let Some(page) = tree.page(bytes.len() as u64) {
        bytes.extend(page);
    }
    let (footer, checksum) = tree.footer(bytes.len() as u64, (4, 0), 1, 1).unwrap();
    bytes.extend(footer);
    let (number, length) = (9, bytes.len() as u64);
    let mut files = Volume::new();
    files.bytes.borrow_mut().insert(number, bytes);
    let file = crate::run::File {
        number,
        length,
        checksum,
    };
    let run = crate::run::Run::open(&mut files, file, (Err(2), false, 0), 0, defect)?;
    let mut cursor = crate::run::Cursor::new(false, false, [None, None], 0);
    let all = (
        exact_store_api::Bound::Unbounded,
        exact_store_api::Bound::Unbounded,
    );
    cursor.load(&run, &mut files, all, defect)
}

fn bounds() -> Result<(), Refusal> {
    Err(Refusal::CannotRecover(
        "run block entries are out of bounds".into(),
    ))
}

/// The comparison that holds a block below the block after it is made once, behind the
/// block's last key, and refuses the block as the comparison an entry did: the first
/// block holds `c`, and the second begins at `b`.
#[test]
fn a_block_that_reaches_the_block_after_it_is_refused() {
    assert_eq!(read([*b"ac", *b"bd"], None, Defect::None), bounds());
}

#[test]
fn seeded_read_that_holds_no_block_below_the_next_is_refused() {
    assert_eq!(
        read([*b"ac", *b"bd"], None, Defect::BlockPastTheNext),
        Ok(())
    );
}

/// The one comparison of a block's first entry is with the key that names the block,
/// and holds it equal: a first key below that key and one above it are both refused
/// there, before the block's filter is looked at.
#[test]
fn a_block_whose_first_key_is_not_the_key_that_names_it_is_refused() {
    assert_eq!(read([*b"bd", *b"fh"], None, Defect::None), Ok(()));
    for key in *b"ac" {
        assert_eq!(read([*b"bd", *b"fh"], Some(key), Defect::None), bounds());
    }
}

#[test]
fn seeded_read_that_takes_a_first_key_below_its_name_is_refused() {
    let read = read([*b"bd", *b"fh"], Some(b'a'), Defect::FirstKeyBelowItsName);
    assert!(read.is_err() && read != bounds(), "{read:?}");
}

#[test]
fn seeded_job_that_orders_its_inputs_in_three_passes_is_refused() {
    assert_eq!(joined(3, 250, 0, Defect::ComparesEachPass), Err(ORDERED));
    assert_eq!(
        joined(3, 2_000, 300, Defect::ComparesEachPass),
        Err(ORDERED)
    );
}

#[test]
fn seeded_job_that_sums_a_key_again_as_it_writes_it_is_refused() {
    assert_eq!(joined(3, 250, 0, Defect::HashesAtEachWrite), Err(SUMMED));
    assert_eq!(joined(3, 2_000, 0, Defect::HashesAtEachWrite), Err(SUMMED));
}

/// The keys every input may hold, and the inputs: three runs, oldest first, and the
/// frozen memtable.
const SHARED: u32 = 243;
const HOLDERS: usize = 4;
const OLDER: &str = "a read answered what is not the newest holder's";
const ABSENT: &str = "a get answered absent for a key that is there";
const TWICE: &str = "a range showed a key twice";

/// What input `holder` holds for the key `row`, by the digits of `row % 81` in base
/// three: nothing, a put of a value of its own, or a delete. So each order of age (a
/// put over a delete over a put, a delete over two puts, a key of one input alone) is
/// there three times, 81 keys apart, in blocks of some eight keys.
fn held(row: u32, holder: usize) -> Option<Option<Vec<u8>>> {
    match row % 81 / 3u32.pow(holder as u32) % 3 {
        0 => None,
        1 => Some(Some(vec![holder as u8 + 1; 300 - 7 * holder])),
        _ => Some(None),
    }
}

/// What a read answers for `row`: the value of its newest holder, where that is a put.
fn newest(row: u32) -> Option<Vec<u8>> {
    ((0..HOLDERS).rev().find_map(|holder| held(row, holder))).flatten()
}

/// A `get` of every key and a range over all, against the newest holder of each: every
/// kind of failure found. A key a block holds and its filter does not admit is absent.
fn shown(store: &WebStore<Volume>) -> Vec<String> {
    let mut failed = Vec::new();
    for row in 0..SHARED {
        match (store.get(&super::run_law::key_bytes(row)), newest(row)) {
            (Err(refusal), _) => failed.push(format!("a get was refused: {refusal:?}")),
            (Ok(None), Some(_)) => failed.push(ABSENT.into()),
            (Ok(found), newest) if found != newest => failed.push(OLDER.into()),
            _ => {}
        }
    }
    let mut rows = Vec::new();
    let all = exact_store_api::Range {
        lo: exact_store_api::Bound::Unbounded,
        hi: exact_store_api::Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    };
    let ranged = store.range(all, &mut |key, value| {
        rows.push((key.to_vec(), value.to_vec()));
        true
    });
    let live = |row| Some((super::run_law::key_bytes(row).to_vec(), newest(row)?));
    if let Err(refusal) = ranged {
        failed.push(format!("a range was refused: {refusal:?}"));
    } else if rows.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
        failed.push(TWICE.into());
    } else if rows != (0..SHARED).filter_map(live).collect::<Vec<_>>() {
        failed.push(OLDER.into());
    }
    failed.sort_unstable();
    failed.dedup();
    failed
}

/// The flush of the frozen memtable with the newest `runs` of three runs, in slices of
/// `slice` bytes, where every input holds the keys `held` gives it. The law is the
/// join's, with each key chosen once: for E entries read from I inputs of B blocks, D
/// keys among them and an output of O blocks, at most E + (I - 1) D + (I + 2) (B + O)
/// + I pairs of keys are put in order; and the bytes summed are at most the files read
///   and written, the key of each entry read from a run, and the key of each entry that
///   the memtable alone holds.
fn flushed(
    runs: usize,
    slice: usize,
    defect: Defect,
) -> Result<(Volume, WebStore<Volume>), &'static str> {
    let volume = Volume::new();
    let options = super::tree_law::options();
    let directory = WebDirectory::with_options(volume.clone(), options).unwrap();
    let mut store = directory.open(Path::new(""), 1).unwrap();
    for holder in 0..HOLDERS {
        let edit = |row| {
            let key = super::run_law::key_bytes(row).to_vec();
            Some(match held(row, holder)? {
                Some(value) => Operation::Put(key, value),
                None => Operation::Delete(key),
            })
        };
        let batch = Batch::new((0..SHARED).filter_map(edit)).unwrap();
        store.commit(&batch, Durability::Strict).unwrap();
        if holder + 1 < HOLDERS {
            assert!(store.choose_job(Chosen::Flush(0)));
            while {
                volume.serve(&store);
                store.maintain().unwrap()
            } {}
            volume.serve(&store);
        }
    }
    assert_eq!(store.runs.len(), HOLDERS - 1);
    (store.options.slice_bytes, store.defect) = (slice, defect);
    let blocks = |store: &WebStore<Volume>, runs: usize| -> Vec<u64> {
        let files = &mut *store.files.borrow_mut();
        let blocks = |run: &crate::run::Run| run.blocks(files).len() as u64;
        store.runs[..runs].iter().map(blocks).collect()
    };
    let lengths = |store: &WebStore<Volume>, runs: usize| -> u64 {
        store.runs[..runs].iter().map(|run| run.file.length).sum()
    };
    let (read, files) = (blocks(&store, runs), lengths(&store, runs));
    let from = HOLDERS - 1 - runs;
    let holds = |row: u32, holder: usize| held(row, holder).is_some();
    let count = |held: &dyn Fn(u32) -> bool| (0..SHARED).filter(|&row| held(row)).count() as u64;
    let entries: u64 = store.runs[..runs].iter().map(|run| run.rows).sum();
    let frozen = count(&|row| holds(row, HOLDERS - 1));
    let alone = count(&|row| (from..HOLDERS).all(|at| holds(row, at) == (at == HOLDERS - 1)));
    let keys = count(&|row| (from..HOLDERS).any(|holder| holds(row, holder)));
    assert!(store.choose_job(Chosen::Flush(runs)));
    super::parts::compares();
    super::parts::taken();
    let mut calls = 0;
    while {
        volume.serve(&store);
        calls += 1;
        store.maintain().unwrap()
    } {}
    let (ordered, [_, summed]) = (super::parts::compares(), super::parts::taken());
    let (written, inputs) = (blocks(&store, 1)[0], runs as u64 + 1);
    // The equal keys cross the blocks of every input and of the output, and the slices.
    assert!(read.iter().all(|&blocks| blocks >= 4) && written >= 4 && calls >= 4);
    let pairs = entries
        + frozen
        + (inputs - 1) * keys
        + (inputs + 2) * (read.iter().sum::<u64>() + written)
        + inputs;
    let key = super::run_law::key_bytes(0).len() as u64;
    let bytes = files + lengths(&store, 1) + key * (entries + alone);
    println!(
        "a flush with {runs} runs of {entries} entries and {frozen} of the memtable, {keys} keys, in {calls} calls \
         of {slice} B: {ordered} pairs of keys of {pairs}, {summed} B summed of {bytes}"
    );
    if ordered > pairs {
        return Err(ORDERED);
    }
    if summed > bytes {
        return Err(SUMMED);
    }
    Ok((volume, store))
}

/// A key every input holds is taken once, from its newest holder, at the least slice
/// and at the default's: with every run the output is the oldest and holds the newest
/// puts and no delete; with the oldest run left behind the output holds each delete
/// whose key that run holds, so no read shows what the delete hid.
#[test]
fn a_job_takes_a_key_its_inputs_share_once_from_the_newest_holder() {
    let none = Vec::<String>::new();
    for slice in [manifest::MAX_BYTES, 32 << 10] {
        let (_, store) = flushed(3, slice, Defect::None).unwrap();
        assert_eq!(shown(&store), none);
        let live = (0..SHARED).filter(|&row| newest(row).is_some()).count() as u64;
        let run = &store.runs[0];
        assert_eq!((store.runs.len(), run.rows, run.deletes), (1, live, 0));
        let (_, store) = flushed(2, slice, Defect::None).unwrap();
        assert_eq!(shown(&store), none);
        let hides = |row: &u32| {
            let above = (1..HOLDERS).rev().find_map(|holder| held(*row, holder));
            above == Some(None) && held(*row, 0).is_some_and(|held| held.is_some())
        };
        let (hidden, run) = ((0..SHARED).filter(hides).count() as u64, &store.runs[0]);
        assert!(store.runs.len() == 2 && hidden > 0 && run.deletes >= hidden);
    }
}

#[test]
fn seeded_jobs_over_shared_keys_that_order_in_three_passes_or_sum_at_each_write_are_refused() {
    for runs in [3, 2] {
        let ordered = flushed(runs, 32 << 10, Defect::ComparesEachPass).map(drop);
        assert_eq!(ordered, Err(ORDERED));
        let summed = flushed(runs, 32 << 10, Defect::HashesAtEachWrite).map(drop);
        assert_eq!(summed, Err(SUMMED));
    }
}

/// How a writer chooses among the inputs that hold one key, and whose checksum it takes.
#[derive(Clone, Copy, PartialEq)]
enum Wrote {
    /// As the job does: the newest holder, once, under its own key's checksum.
    Sound,
    /// A selection that keeps the first holder of an equal key and leaves the others
    /// where they are: each is the least in its turn.
    EachHolder,
    /// The same where it writes no key twice: the put under the newest holder's delete.
    UnderADelete,
    /// The checksum of the entry the newest run's cursor is on, whatever its key.
    FirstCursor,
}

/// The run that the flush of every input writes, built entry by entry as `wrote` says
/// and read in the place of the run the job published. The job's selection and its
/// choice of checksum have no seam, so the seeds are in what it would write.
fn rewritten(wrote: Wrote) -> Result<Vec<String>, Refusal> {
    let (volume, mut store) = flushed(3, 32 << 10, Defect::None).unwrap();
    let sum = |row: u32| crate::format::checksum(&[&super::run_law::key_bytes(row)]);
    let mut tree = crate::run::Tree::default();
    let (mut bytes, mut rows) = (crate::format::header(3), 0);
    let mut block = crate::run::BlockBuilder::default();
    for row in 0..SHARED {
        let key = super::run_law::key_bytes(row);
        let holders = (0..HOLDERS).rev().filter_map(|holder| held(row, holder));
        let taken = [1, HOLDERS][usize::from(wrote == Wrote::EachHolder)];
        let puts = [HOLDERS, 1][usize::from(wrote == Wrote::UnderADelete)];
        let taken = [taken, HOLDERS][usize::from(wrote == Wrote::UnderADelete)];
        // No run is behind the output, so a delete is dropped.
        for value in holders.take(taken).flatten().take(puts) {
            let cursor = (row..SHARED).find(|&next| held(next, HOLDERS - 2).is_some());
            let other = cursor.filter(|_| wrote == Wrote::FirstCursor);
            if !block.fits(&key, Some(&value)) {
                let full = std::mem::take(&mut block);
                bytes.extend(full.finish(bytes.len() as u64, &mut tree, None)?);
            }
            block.push(&key, Some(&value), Some(sum(other.unwrap_or(row))), None);
            rows += 1;
        }
    }
    bytes.extend(block.finish(bytes.len() as u64, &mut tree, None)?);
    while let Some(page) = tree.page(bytes.len() as u64) {
        bytes.extend(page);
    }
    let (number, last) = (store.runs[0].file.number, store.runs[0].last);
    let key = super::run_law::key_bytes(0).len();
    let (footer, checksum) = tree
        .footer(bytes.len() as u64, (rows, 0), key, last)
        .unwrap();
    bytes.extend(footer);
    let length = bytes.len() as u64;
    volume.bytes.borrow_mut().insert(number, bytes);
    let file = crate::run::File {
        number,
        length,
        checksum,
    };
    let (newer, cache) = ((Err(last + 1), true, 0), store.options.index_cache_bytes);
    let run = crate::run::Run::open(
        &mut *store.files.borrow_mut(),
        file,
        newer,
        cache,
        Defect::None,
    )?;
    store.runs[0] = run;
    Ok(shown(&store))
}

fn refused(read: &str, reason: &str) -> String {
    format!("a {read} was refused: CannotRecover({reason:?})")
}

/// The run built as the job writes it is read as the job's own. One built by a
/// selection that takes each holder of a shared key in its turn holds a key twice and
/// is refused as it is read, since a block's keys rise; and where it writes no key
/// twice it writes the put under a delete, which a `get` and the range then answer.
#[test]
fn seeded_writer_that_takes_each_holder_of_a_shared_key_in_its_turn_is_refused() {
    assert_eq!(rewritten(Wrote::Sound), Ok(Vec::new()));
    let bounds = "run block entries are out of bounds";
    assert_eq!(
        rewritten(Wrote::EachHolder),
        Ok(vec![refused("get", bounds), refused("range", bounds)])
    );
    assert_eq!(rewritten(Wrote::UnderADelete), Ok(vec![OLDER.into()]));
}

/// A key written under the checksum of the entry another input's cursor is on is not
/// admitted by its block's filter where the keys differ: a `get` answers absent for a
/// key the block holds, and a read that takes the block refuses it by that filter.
#[test]
fn seeded_writer_that_sums_the_key_of_another_inputs_entry_is_refused() {
    let filter = "run block is empty or its filter is not its keys'";
    assert_eq!(
        rewritten(Wrote::FirstCursor),
        Ok(vec![
            ABSENT.into(),
            refused("get", filter),
            refused("range", filter)
        ])
    );
}
