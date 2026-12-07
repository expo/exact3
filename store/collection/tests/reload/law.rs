//! The cost law of a reload (LLP 1177.010 W10), in store work: keys read, range entries
//! visited and entries submitted, counted by the logging store. p is the rows of the page,
//! f is 1 when the collection stores a field apart, and o, the rows of the load being
//! replaced, appears in no page's bound.
//!
//! - Each row costs at most 4 + f: its record read, its coverage read, and its record, order
//!   entry and field apart put.
//! - A staging page after the first does at most 7 + (4 + f)p: the head, state and layout
//!   gather, their three puts and the page's receipt beside the rows.
//! - Page one does at most 12 + (4 + f)p: also the empty space's counter read and loaded
//!   mark (at most three entries) and up to two retired spaces' reclaim jobs.
//! - The final page does at most 8 + (4 + f)p: a staging page without its receipt and up
//!   to two reclaim jobs.
//! - A reclaim call that deletes k keys (the job's own included) does at most 5 + 2k: the
//!   checkpoint gather, the job's range, each key visited and deleted. A slice deletes at
//!   most 1,000 keys, so a space of K keys takes ceil(K / 1,000) calls and one more that
//!   finds no job. After the store refuses a slice as full, the port's next slices visit no
//!   key past what one delete-only record holds, so each of them keeps the same bound.

use super::fixture::*;
use exact_collection_api::Row;
use exact_store_api::{Batch, Durability, Operation, Store, MAX_BATCH_BYTES};

#[derive(Debug, PartialEq)]
pub struct Readings {
    pub first: usize,
    pub staging: usize,
    pub last: usize,
    /// Work of each reclaim call and the keys each deleted.
    pub reclaim: Vec<(usize, usize)>,
}

pub const PAGE: usize = 8;

pub fn readings(order: Order, seed: Seed, n: u64) -> Result<Readings, String> {
    let store = Log::new(order, seed);
    let mut pages = attach(order, store.clone());
    load(&mut pages, 1, &pages_of(0..n)).unwrap();
    // Half the old rows stay, in a new order; half are new.
    let second = pages_of((n / 2..n + n / 2).rev());
    let last = second.len() as u32;
    let p = PAGE;
    let mut readings = Readings {
        first: 0,
        staging: 0,
        last: 0,
        reclaim: Vec::new(),
    };
    store.take_work();
    for page in 1..=last {
        let rows = second[page as usize - 1].clone();
        post(&mut pages, 2, page, page == last, rows).unwrap();
        let work = store.take_work().total();
        let row = 4 + usize::from(order == Order::Apart);
        let (bound, what) = match page {
            1 => (12 + row * p, "page one"),
            _ if page == last => (8 + row * p, "final page"),
            _ => (7 + row * p, "staging page"),
        };
        if work > bound {
            return Err(format!(
                "{what} {page} work {work} exceeds {bound} at {n} rows"
            ));
        }
        match page {
            1 => readings.first = work,
            _ if page == last => readings.last = work,
            _ => readings.staging = readings.staging.max(work),
        }
    }
    if visible(&pages) != expected(order, &second) {
        return Err("the final page did not show the reload".into());
    }
    store.take_work();
    let mut deleted = store.entries().len();
    while pages.reclaim(MAX_BATCH_BYTES).unwrap() {
        let work = store.take_work().total();
        let now = store.entries().len();
        let k = deleted - now + 1;
        deleted = now;
        if work > 5 + 2 * k {
            return Err(format!("a reclaim slice of {k} keys did {work}"));
        }
        readings.reclaim.push((work, k));
    }
    readings.reclaim.push((store.take_work().total(), 0));
    Ok(readings)
}

fn pages_of(keys: impl IntoIterator<Item = u64>) -> Vec<Vec<exact_collection_api::Row>> {
    paged(keys, PAGE, "w")
}

#[test]
fn reload_work_is_bounded_by_its_rows() {
    for order in ORDERS {
        let small = readings(order, Seed::None, 32).unwrap();
        let large = readings(order, Seed::None, 256).unwrap();
        println!("{order:?}: 32 rows {small:?}");
        println!("{order:?}: 256 rows {large:?}");
        // No page's work grows with the load it replaces.
        assert_eq!(
            (small.first, small.staging, small.last),
            (large.first, large.staging, large.last)
        );
        assert_eq!(small.reclaim.len(), 2);
        assert_eq!(large.reclaim.len(), 2);
    }
}

#[test]
fn seeded_staging_pages_that_scan_the_served_rows_are_refused() {
    for order in ORDERS {
        let failure = readings(order, Seed::ScanServed, 256).unwrap_err();
        assert!(
            failure.starts_with("page one 1 work") && failure.ends_with("at 256 rows"),
            "{failure}"
        );
        println!("{order:?}: {failure}");
        // The scan is refused at page two as well, where no mark is staged.
        let small = readings(order, Seed::ScanServed, 32).unwrap_err();
        println!("{order:?}: {small}");
    }
}

/// Reclaims a retired space of 1,200 keys of about 1,000 bytes on a store that refuses every
/// commit but one delete-only record, and returns each call's work and the keys it deleted.
/// The first call learns the store is full; every later call must keep 5 + 2k, k the keys it
/// removed.
pub fn full_store_reclaim(seed: FullSeed) -> Result<Vec<(usize, usize)>, String> {
    let open = |store: Log| {
        exact_collection::PagedCollection::admit(text_keyed(), SOURCE, APP, NAME)
            .unwrap()
            .attach(store)
            .unwrap()
    };
    let store = Log::new(Order::Served, Seed::None);
    let mut pages = open(store.clone());
    let rows: Vec<Row> = (0..600)
        .map(|key| text_row(&format!("{key:04}{}", "k".repeat(960))))
        .collect();
    let first: Vec<Vec<Row>> = rows.chunks(100).map(<[Row]>::to_vec).collect();
    load(&mut pages, 1, &first).unwrap();
    load(&mut pages, 2, &[vec![text_row("short")]]).unwrap();
    let owed = retired(&store.entries(), Order::Served);
    assert!(owed > 1_100, "{owed} keys owed");
    store.fill();
    let mut deleted = store.entries().len();
    let mut readings = Vec::new();
    for call in 1.. {
        if seed == FullSeed::Forget {
            pages = open(pages.into_store());
        }
        let before = store.entries();
        store.take_work();
        let more = pages
            .reclaim(MAX_BATCH_BYTES)
            .map_err(|why| format!("reclaim call {call} refused: {why:?}"))?;
        if seed == FullSeed::CursorFirst {
            cursor_first(&store, &before);
        }
        let work = store.take_work().total();
        let now = store.entries().len();
        let k = deleted - now;
        deleted = now;
        if call > 1 && work > 5 + 2 * k {
            return Err(format!("reclaim call {call} of {k} keys did {work}"));
        }
        readings.push((work, k));
        if !more {
            break;
        }
    }
    let entries = store.entries();
    match (retired(&entries, Order::Served), census(&entries).jobs) {
        (0, 0) => Ok(readings),
        left => Err(format!("{left:?} retired keys and jobs left")),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum FullSeed {
    None,
    /// The port is reattached before each call, so it no longer knows the store is full.
    Forget,
    /// Each call first submits its deletes with the job's cursor put, as a slice whose store
    /// had room would, and the full store refuses it.
    CursorFirst,
}

/// Submit what the call deleted from `before`, with the surviving job's cursor put.
fn cursor_first(store: &Log, before: &Entries) {
    let after = store.entries();
    let job = named(0, &[JOBS]);
    let Some(cursor) = after.keys().find(|key| key.starts_with(&job)) else {
        return;
    };
    let deleted: Vec<_> = before
        .keys()
        .filter(|key| !after.contains_key(*key))
        .cloned()
        .collect();
    let last = deleted.last().cloned().unwrap_or_default();
    let mut operations: Vec<_> = deleted.into_iter().map(Operation::Delete).collect();
    operations.push(Operation::Put(cursor.clone(), last));
    let refused = store
        .clone()
        .commit(&Batch::new(operations).unwrap(), Durability::Strict);
    assert!(refused.is_err());
}

#[test]
fn reclaim_on_a_full_store_visits_only_what_one_delete_record_holds() {
    let readings = full_store_reclaim(FullSeed::None).unwrap();
    println!("{} calls: {:?}", readings.len(), &readings[..4]);
    // The first call visits a whole slice before the store refuses it as full.
    assert!(readings[0].0 > 1_000, "{:?}", readings[0]);
    // Until its job ends, each later call removes the four keys one record holds, at the bound.
    let held = readings[1..].iter().take_while(|reading| reading.1 == 4);
    assert!(
        held.clone().all(|&reading| reading == (13, 4)),
        "{readings:?}"
    );
    assert!(held.count() > 250, "{readings:?}");
}

#[test]
fn seeded_reclaim_that_forgets_the_full_store_is_refused() {
    let failure = full_store_reclaim(FullSeed::Forget).unwrap_err();
    assert!(failure.starts_with("reclaim call 2 of "), "{failure}");
    println!("{failure}");
}

#[test]
fn seeded_reclaim_that_submits_the_cursor_put_first_is_refused() {
    let failure = full_store_reclaim(FullSeed::CursorFirst).unwrap_err();
    assert_eq!(failure, "reclaim call 2 of 4 keys did 18");
}
