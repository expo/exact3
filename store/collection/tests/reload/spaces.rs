//! What load spaces make possible and what they must refuse: a reload larger than one
//! commit, an abandoned space larger than one commit, fields apart, the version-2 reader of
//! an older writer, and a record stored under another key.

use super::fixture::*;
use exact_collection_api::{Refusal, Row, Value};
use exact_store_api::MAX_BATCH_BYTES;

fn wide(key: u64, tag: &str, bytes: usize) -> Row {
    let mut row = row(key, tag);
    row.fields[1] = Value::Text(format!("{tag}-{key}-{}", "x".repeat(bytes)));
    row
}

/// Five pages of about 1 MiB each: 5 MiB of rows, more than one commit may carry.
#[test]
fn a_reload_larger_than_one_commit_publishes_in_a_small_commit() {
    let order = Order::Served;
    let store = Log::new(order, Seed::None);
    let mut pages = attach(order, store.clone());
    load(&mut pages, 1, &paged(0..40, 8, "a")).unwrap();
    let big: Vec<Vec<Row>> = (0..5)
        .map(|page| {
            let keys = (20 + page * 16)..(36 + page * 16);
            keys.map(|key| wide(key, "big", 64 * 1024)).collect()
        })
        .collect();
    let start = store.log().len();
    load(&mut pages, 2, &big).unwrap();
    let charges: Vec<usize> = store.log()[start..]
        .iter()
        .map(|(_, ops)| charge(ops))
        .collect();
    let total: usize = charges.iter().sum();
    println!("reload commits charged {charges:?}, {total} bytes in all");
    assert!(total > 5 * 1024 * 1024, "{total}");
    assert!(
        charges.iter().all(|&bytes| bytes < 1_100_000),
        "{charges:?}"
    );
    // One window carries at most 4 MiB: read the first 40 rows and the last 40 (a view
    // holds its lead beyond them).
    let window = |anchor, before, after| {
        let demand = exact_collection_api::Demand {
            anchor,
            before,
            after,
            ..demand(1)
        };
        let (_, rows) = pages.read(demand, 80).unwrap();
        rows.into_iter()
            .map(|presented| presented.row)
            .collect::<Vec<_>>()
    };
    let mut shown = window(exact_collection_api::Anchor::Start, 0, 39);
    shown.truncate(40);
    let end = window(exact_collection_api::Anchor::End, 39, 0);
    shown.extend_from_slice(&end[end.len() - 40..]);
    let summary = |rows: &[Row]| -> Vec<(u64, usize, Value)> {
        rows.iter()
            .map(|row| match &row.fields[1] {
                Value::Text(text) => (key_of(row), text.len(), row.fields[2].clone()),
                _ => unreachable!(),
            })
            .collect()
    };
    let (got, want) = (summary(&shown), summary(&expected(order, &big)));
    let differ: Vec<_> = got.iter().zip(&want).filter(|(a, b)| a != b).collect();
    assert!(
        differ.is_empty() && got.len() == want.len(),
        "{} vs {}: {differ:?}",
        got.len(),
        want.len()
    );
    assert!(shown == expected(order, &big));
    reclaim(&mut pages, MAX_BATCH_BYTES);
    let entries = store.entries();
    let keys: Vec<u64> = (20..100).collect();
    assert_eq!(served(&entries, order).unwrap(), keys);
    assert_eq!(retired(&entries, order), 0);
}

/// A reload abandoned after eight pages owes more deletes than one commit at the limit may
/// carry. The next ID still starts and finishes at once in a fresh space, and reclaim
/// deletes the abandoned space in slices, none charged over the limit.
fn abandoned(seed: Seed) -> Result<usize, String> {
    let order = Order::Served;
    let limit = 2_000;
    let store = Log::new(order, seed);
    let mut pages = attach(order, store.clone());
    let post =
        |pages: &mut _, id, page, last, rows| post_limited(pages, id, page, last, rows, limit);
    for (index, rows) in paged(0..16, 8, "a").into_iter().enumerate() {
        post(&mut pages, 1, index as u32 + 1, index == 1, rows).unwrap();
    }
    let second = paged(100..164, 8, "b");
    for (index, rows) in second.into_iter().enumerate() {
        post(&mut pages, 2, index as u32 + 1, false, rows).unwrap();
    }
    let entries = store.entries();
    let owed: usize = entries
        .keys()
        .filter(|key| split(key).is_some_and(|(space, _)| space == 1))
        .map(|key| 6 + key.len())
        .sum();
    assert!(
        owed > 2 * limit,
        "the abandoned space owes only {owed} bytes"
    );
    let third = paged(200..216, 8, "c");
    post(&mut pages, 3, 1, false, third[0].clone()).unwrap();
    post(&mut pages, 3, 2, true, third[1].clone()).unwrap();
    if visible(&pages) != expected(order, &third) {
        return Err("the replacement reload does not show".into());
    }
    let before = store.log().len();
    let slices = reclaim(&mut pages, limit);
    for (_, ops) in &store.log()[before..] {
        if charge(ops) > limit {
            return Err(format!(
                "a reclaim commit charged {} over the limit {limit}",
                charge(ops)
            ));
        }
    }
    let entries = store.entries();
    if retired(&entries, order) != 0 || census(&entries).jobs != 0 {
        return Err("reclaim left keys behind".into());
    }
    if visible(&pages) != expected(order, &third) {
        return Err("reclaim changed what a read shows".into());
    }
    Ok(slices)
}

#[test]
fn an_abandoned_space_over_the_commit_limit_never_blocks_a_reload() {
    let slices = abandoned(Seed::None).unwrap();
    println!("{slices} reclaim slices of at most 2,000 bytes");
    assert!(slices > 2, "{slices}");
}

#[test]
fn seeded_reclaim_of_a_whole_space_in_one_commit_is_refused() {
    let failure = abandoned(Seed::WholeReclaim).unwrap_err();
    assert!(failure.starts_with("a reclaim commit charged"), "{failure}");
    println!("{failure}");
}

/// A reclaim limit too small for one delete and its cursor is refused and writes nothing.
#[test]
fn a_reclaim_limit_below_one_delete_is_refused_whole() {
    let order = Order::Served;
    let store = Log::new(order, Seed::None);
    let mut pages = attach(order, store.clone());
    load(&mut pages, 1, &paged(0..4, 4, "a")).unwrap();
    load(&mut pages, 2, &paged(0..4, 4, "b")).unwrap();
    let kept = store.entries();
    let answer = pages.reclaim(40);
    assert!(
        matches!(answer, Err(Refusal::OversizeBatch(_))),
        "{answer:?}"
    );
    assert_eq!(store.entries(), kept);
}

/// The checkpoint reader of a writer that knows only version 2, as it reads a layout.
fn legacy(layout: &[u8]) -> Result<(u64, u32), &'static str> {
    if layout.len() != 54 {
        return Err("damaged");
    }
    let [2, bytes @ ..] = &layout[4..] else {
        return Err("damaged");
    };
    let id = u64::from_be_bytes(bytes[..8].try_into().unwrap());
    let page = u32::from_be_bytes(bytes[8..12].try_into().unwrap());
    if id == 0 || page == 0 {
        return Err("damaged");
    }
    Ok((id, page))
}

fn downgrade(seed: Seed) -> Result<(), String> {
    let order = Order::Served;
    let store = Log::new(order, seed);
    let mut pages = attach(order, store.clone());
    let first = paged(0..8, 4, "a");
    let read = |store: &Log| legacy(&layout(&store.entries()).unwrap());
    post(&mut pages, 1, 1, false, first[0].clone()).unwrap();
    if read(&store) != Ok((1, 1)) {
        return Err("the version 2 reader refused an unfinished first load".into());
    }
    post(&mut pages, 1, 2, true, first[1].clone()).unwrap();
    if read(&store) != Ok((1, 2)) {
        return Err("the version 2 reader refused a complete first load".into());
    }
    let second = paged(4..12, 4, "b");
    post(&mut pages, 2, 1, false, second[0].clone()).unwrap();
    if read(&store).is_ok() {
        return Err("the version 2 reader accepted an unfinished reload".into());
    }
    post(&mut pages, 2, 2, true, second[1].clone()).unwrap();
    if read(&store).is_ok() {
        return Err("the version 2 reader accepted a published reload".into());
    }
    let reopened = attach(order, Log::from_entries(order, Seed::None, store.entries()));
    match visible(&reopened) == expected(order, &second) {
        true => Ok(()),
        false => Err("this reader does not reopen the published reload".into()),
    }
}

#[test]
fn a_version_2_reader_refuses_every_reload_checkpoint() {
    downgrade(Seed::None).unwrap();
}

#[test]
fn seeded_reload_checkpoint_stored_as_version_2_is_refused() {
    let failure = downgrade(Seed::LegacyVersion).unwrap_err();
    assert_eq!(
        failure,
        "the version 2 reader accepted an unfinished reload"
    );
    println!("{failure}");
}

/// A field stored apart (family 06) is written in the staging space with its record, is
/// what reads show once the space is active, and leaves with the space it was written in.
#[test]
fn fields_apart_live_and_leave_with_their_space() {
    let order = Order::Apart;
    let store = Log::new(order, Seed::None);
    let mut pages = attach(order, store.clone());
    let (first, second) = super::loads();
    load(&mut pages, 1, &first).unwrap();
    assert_eq!(census(&store.entries()).family(0, 6), 12);
    post(&mut pages, 2, 1, false, second[0].clone()).unwrap();
    let staged = census(&store.entries());
    assert_eq!((staged.family(0, 6), staged.family(1, 6)), (12, 4));
    assert_eq!(visible(&pages), expected(order, &first));
    super::resume(&mut pages, 2, 2, &second).unwrap();
    assert_eq!(visible(&pages), expected(order, &second));
    let published = census(&store.entries());
    assert_eq!((published.family(0, 6), published.family(1, 6)), (12, 12));
    reclaim(&mut pages, MAX_BATCH_BYTES);
    let reclaimed = census(&store.entries());
    assert_eq!((reclaimed.family(0, 6), reclaimed.family(1, 6)), (0, 12));
    assert_eq!(retired(&store.entries(), order), 0);
}

/// A record in the active space whose body names another key is damage, as in space 0.
#[test]
fn a_record_under_another_key_in_a_reload_space_is_damaged() {
    let order = Order::Served;
    let store = Log::new(order, Seed::None);
    let mut pages = attach(order, store.clone());
    load(&mut pages, 1, &paged(0..4, 4, "a")).unwrap();
    load(&mut pages, 2, &paged(10..14, 4, "b")).unwrap();
    let mut entries = store.entries();
    let records: Vec<Vec<u8>> = entries
        .keys()
        .filter(|key| split(key).is_some_and(|(space, rest)| space == 1 && rest[0] == 1))
        .cloned()
        .collect();
    let (a, b) = (entries[&records[0]].clone(), entries[&records[1]].clone());
    entries.insert(records[0].clone(), b);
    entries.insert(records[1].clone(), a);
    let pages = attach(order, Log::from_entries(order, Seed::None, entries));
    let answer = pages.read(demand(16), 16).map(|_| ());
    assert_eq!(answer, Err(Refusal::DamagedStore));
}

/// A text key that fits space 0 is 5 bytes too long for a reload's space: the reload's page
/// is refused as the wrong key and writes nothing.
#[test]
fn a_key_that_fits_only_space_0_is_refused_by_a_reload() {
    // The record key is 7 bytes of prefix and family, the text and its two terminator
    // bytes; its order entry is 23 bytes longer. That entry fills the store's limit.
    let long = "k".repeat(1_024 - 7 - 2 - 23);
    let store = Log::new(Order::Served, Seed::None);
    let mut pages = exact_collection::PagedCollection::admit(text_keyed(), SOURCE, APP, NAME)
        .unwrap()
        .attach(store.clone())
        .unwrap();
    post(&mut pages, 1, 1, true, vec![text_row(&long)]).unwrap();
    let kept = store.entries();
    let answer = post(&mut pages, 2, 1, true, vec![text_row(&long)]);
    assert_eq!(answer, Err(Refusal::WrongKey));
    assert_eq!(store.entries(), kept);
    post(&mut pages, 2, 1, true, vec![text_row("short")]).unwrap();
}

/// At a fixed allowance the store keeps room for one delete-only record of 4,096 bytes and
/// refuses every other commit as full. A retired space of more than 1,000 keys still drains:
/// each call commits the first deletes of its slice in one delete-only record, with no
/// cursor, and the next resumes at the first key that remains.
#[test]
fn reclaim_at_a_fixed_allowance_drains_in_delete_only_records() {
    let order = Order::Apart;
    let store = Log::new(order, Seed::None);
    let mut pages = attach(order, store.clone());
    load(&mut pages, 1, &paged(0..400, 100, "a")).unwrap();
    let second = paged(0..4, 4, "b");
    load(&mut pages, 2, &second).unwrap();
    let owed = retired(&store.entries(), order);
    assert!(owed > 1_000, "{owed} keys owed");
    store.fill();
    let before = store.log().len();
    let mut calls = 0;
    loop {
        match pages.reclaim(MAX_BATCH_BYTES) {
            Ok(true) => calls += 1,
            Ok(false) => break,
            Err(why) => panic!(
                "reclaim stalled after {calls} calls, {} keys owed: {why:?}",
                retired(&store.entries(), order)
            ),
        }
        assert!(calls < 1_000, "reclaim does not finish");
    }
    let log = store.log();
    for (_, ops) in &log[before..] {
        let record = delete_record(ops).expect("a reclaim commit at the allowance puts nothing");
        assert!(
            record <= exact_collection_api::DELETE_RECORD_BYTES,
            "{record}"
        );
    }
    let entries = store.entries();
    assert_eq!((retired(&entries, order), census(&entries).jobs), (0, 0));
    assert_eq!(visible(&pages), expected(order, &second));
    println!(
        "{owed} keys reclaimed in {} delete-only records",
        log.len() - before
    );
}

/// A checkpoint copied from a published reload and renamed page one of load 1 names no
/// space of its own: an empty collection stores it as version 2 and reopens it.
#[test]
fn a_copied_reload_checkpoint_starts_load_1_in_space_0() {
    let order = Order::Served;
    let store = Log::new(order, Seed::None);
    let mut pages = attach(order, store.clone());
    let (first, second) = super::loads();
    load(&mut pages, 1, &first).unwrap();
    load(&mut pages, 2, &second).unwrap();
    let mut copied = pages.page().unwrap().checkpoint().unwrap();
    (copied.id, copied.page) = (1, 1);
    let empty = Log::new(order, Seed::None);
    let mut fresh = attach(order, empty.clone());
    let mut attempt = fresh.page().unwrap();
    attempt.rank_rows(second[0].clone(), copied).unwrap();
    attempt.commit(None, MAX_BATCH_BYTES).unwrap();
    let entries = empty.entries();
    let saved = checkpoint(&entries, order).unwrap();
    assert_eq!((saved.version, saved.active, saved.staging), (2, 0, 0));
    let mut reopened = attach(order, Log::from_entries(order, Seed::None, entries));
    let saved = reopened
        .page()
        .map(|page| page.checkpoint().map(|saved| saved.id));
    assert!(matches!(saved, Ok(Some(1))));
    assert_eq!(visible(&reopened), expected(order, &second[..1]));
}
