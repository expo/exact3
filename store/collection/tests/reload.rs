//! A later load of a paged collection stages in its own load space and its final page makes
//! that space the one reads see (LLP 1172.026.005, pages).

#![cfg(not(target_arch = "wasm32"))]

#[path = "reload/crash.rs"]
mod crash;
#[path = "reload/fixture.rs"]
mod fixture;
#[path = "reload/law.rs"]
mod law;
#[path = "reload/spaces.rs"]
mod spaces;

use exact_collection_api::{Refusal, Row, Value};
use exact_store_api::MAX_BATCH_BYTES;
use fixture::*;

/// Load 1 is twelve rows; the reload drops six, keeps six in a new order and adds six.
pub fn loads() -> (Vec<Vec<Row>>, Vec<Vec<Row>>) {
    (paged(0..12, 4, "a"), paged((6..18).rev(), 4, "b"))
}

/// While a reload stages, every read shows the previous load and every refused post leaves
/// the whole store as it was; the final page shows the new load.
fn isolation(order: Order, seed: Seed) -> Result<(), String> {
    let store = Log::new(order, seed);
    let mut pages = attach(order, store.clone());
    let (first, second) = loads();
    load(&mut pages, 1, &first).unwrap();
    let before = expected(order, &first);
    let records = served(&store.entries(), order)?;
    for (index, rows) in second[..2].iter().enumerate() {
        let page = index as u32 + 1;
        post(&mut pages, 2, page, false, rows.clone()).unwrap();
        if visible(&pages) != before {
            return Err(format!(
                "mid-reload read differs from load 1 after page {page}"
            ));
        }
        if served(&store.entries(), order)? != records {
            return Err(format!("served records changed after page {page}"));
        }
    }
    let refused = [
        (2, 4, false, "a page past the next one"),
        (2, 2, false, "the page just staged, with other rows"),
        (3, 3, false, "the next ID past page one"),
        (4, 1, false, "an ID two past the reload"),
        (1, 1, false, "load 1 again"),
        (1, 3, true, "a page of load 1"),
    ];
    for (id, page, last, what) in refused {
        let kept = store.entries();
        let answer = post(&mut pages, id, page, last, second[2].clone());
        if answer != Err(Refusal::StatePrecondition) {
            return Err(format!("{what} answered {answer:?}"));
        }
        if store.entries() != kept {
            return Err(format!("{what} changed the store"));
        }
    }
    post(&mut pages, 2, 3, true, second[2].clone()).unwrap();
    match visible(&pages) == expected(order, &second) {
        true => Ok(()),
        false => Err("the final page did not show the reload".into()),
    }
}

#[test]
fn reload_keeps_the_prior_load_live_until_its_final_page() {
    for order in ORDERS {
        isolation(order, Seed::None).unwrap();
    }
}

#[test]
fn seeded_reload_rows_written_live_before_the_final_page_are_refused() {
    for order in ORDERS {
        let failure = isolation(order, Seed::LeakLive).unwrap_err();
        assert_eq!(failure, "mid-reload read differs from load 1 after page 1");
        println!("{order:?}: {failure}");
    }
}

/// After the final page and reclaim, the store holds exactly the new load's records and
/// order entries, and a read shows exactly the new load.
fn omitted(order: Order, seed: Seed) -> Result<(), String> {
    let cases = [
        (paged(0..10, 4, "a"), paged(5..15, 3, "b")),
        (paged(0..10, 4, "a"), paged([], 4, "b")),
        (paged(0..10, 10, "a"), paged([3], 1, "b")),
    ];
    for (first, second) in cases {
        let store = Log::new(order, seed);
        let mut pages = attach(order, store.clone());
        load(&mut pages, 1, &first).unwrap();
        load(&mut pages, 2, &second).unwrap();
        if visible(&pages) != expected(order, &second) {
            return Err("a read after the final page is not the reload".into());
        }
        reclaim(&mut pages, MAX_BATCH_BYTES);
        let mut want: Vec<_> = second.iter().flatten().map(key_of).collect();
        want.sort();
        let entries = store.entries();
        let left = retired(&entries, order);
        if served(&entries, order)? != want || left != 0 {
            return Err(format!(
                "load 1 rows the reload omitted remain: {left} keys outside the active space"
            ));
        }
        if visible(&pages) != expected(order, &second) {
            return Err("a read after reclaim is not the reload".into());
        }
    }
    Ok(())
}

#[test]
fn reload_removes_rows_the_new_load_omits() {
    for order in ORDERS {
        omitted(order, Seed::None).unwrap();
    }
}

#[test]
fn seeded_reload_that_never_retires_the_prior_space_is_refused() {
    for order in ORDERS {
        let failure = omitted(order, Seed::ForgetRetired).unwrap_err();
        assert!(
            failure.starts_with("load 1 rows the reload omitted remain"),
            "{failure}"
        );
        println!("{order:?}: {failure}");
    }
}

/// After every completed reload and its reclaim, the collection holds the keys a first load
/// of the same row count holds: no abandoned or superseded space is left behind.
fn reclamation(order: Order, seed: Seed, reloads: u64) -> Result<usize, String> {
    let rows = 24;
    let store = Log::new(order, seed);
    let mut pages = attach(order, store.clone());
    load(&mut pages, 1, &pages_of(0, rows)).unwrap();
    let baseline = census(&store.entries()).spaces[&0].clone();
    let mut id = 1;
    for reload in 1..=reloads {
        let load_rows = pages_of(reload * 7, rows);
        // An attempt dies after two pages; the next restarts it, or replaces it with the
        // next ID, from page one.
        id += 1;
        post(&mut pages, id, 1, false, load_rows[0].clone()).unwrap();
        post(&mut pages, id, 2, false, load_rows[1].clone()).unwrap();
        if reload % 2 == 0 {
            id += 1;
        }
        post(&mut pages, id, 1, false, pages_of(500, rows)[0].clone()).unwrap();
        post(&mut pages, id, 1, false, load_rows[0].clone()).unwrap();
        resume(&mut pages, id, 2, &load_rows).unwrap();
        while pages.maintain().unwrap() {}
        let mut now = census(&store.entries());
        let active = checkpoint(&store.entries(), order).unwrap().active;
        // The active space keeps the receipts of its staged pages, one each, until it retires.
        let receipts = now
            .spaces
            .get_mut(&active)
            .and_then(|space| space.remove(&RECEIPTS));
        let staged = Some(load_rows.len() - 1);
        if now.spaces.len() != 1
            || now.spaces.get(&active) != Some(&baseline)
            || now.jobs != 0
            || receipts != staged
        {
            return Err(format!(
                "store keys grew after reload {reload}: {baseline:?} became {now:?}"
            ));
        }
        if visible(&pages) != expected(order, &load_rows) {
            return Err(format!("reload {reload} shows other rows"));
        }
    }
    Ok(store.entries().len())
}

fn pages_of(start: u64, rows: u64) -> Vec<Vec<Row>> {
    paged((start..start + rows).rev(), 8, &format!("r{start}"))
}

#[test]
fn repeated_reloads_keep_store_keys_bounded() {
    for order in ORDERS {
        let once = reclamation(order, Seed::None, 1).unwrap();
        let eight = reclamation(order, Seed::None, 8).unwrap();
        println!("{order:?}: {once} keys after one reload, {eight} after eight");
        assert_eq!(once, eight);
    }
}

#[test]
fn seeded_abandoned_spaces_left_unreclaimed_are_refused() {
    for order in ORDERS {
        let failure = reclamation(order, Seed::ForgetRetired, 8).unwrap_err();
        assert!(
            failure.starts_with("store keys grew after reload 1"),
            "{failure}"
        );
        println!("{order:?}: {failure}");
    }
}

#[test]
fn reload_ids_and_pages_follow_one_rule() {
    let order = Order::Served;
    let (first, second) = loads();
    let store = Log::new(order, Seed::None);
    let mut pages = attach(order, store.clone());
    // A reload waits for load 1 to complete.
    post(&mut pages, 1, 1, false, first[0].clone()).unwrap();
    let refused = post(&mut pages, 2, 1, false, second[0].clone());
    assert_eq!(refused, Err(Refusal::StatePrecondition));
    post(&mut pages, 1, 2, false, first[1].clone()).unwrap();
    post(&mut pages, 1, 3, true, first[2].clone()).unwrap();
    // A complete load admits only the next ID at page one.
    for (id, page) in [(1, 1), (1, 4), (3, 1), (2, 2)] {
        let refused = post(&mut pages, id, page, false, second[0].clone());
        assert_eq!(refused, Err(Refusal::StatePrecondition), "{id}/{page}");
    }
    post(&mut pages, 2, 1, false, second[0].clone()).unwrap();
    let saved = pages.page().unwrap().checkpoint().unwrap();
    assert_eq!((saved.id, saved.page, saved.next), (2, 1, true));
    assert!(saved.matches_rows(&second[0]).unwrap());
    assert!(!saved.matches_rows(&second[1]).unwrap());
    // Page one with other rows restarts the reload in a fresh space.
    post(&mut pages, 2, 1, false, second[1].clone()).unwrap();
    let restarted = checkpoint(&store.entries(), order).unwrap();
    assert_eq!((restarted.active, restarted.staging), (0, 2));
    // An unfinished reload gives way to the next ID, and only at page one.
    post(&mut pages, 2, 2, false, second[1].clone()).unwrap();
    for (id, page) in [(3, 2), (4, 1), (1, 1)] {
        let refused = post(&mut pages, id, page, false, second[0].clone());
        assert_eq!(refused, Err(Refusal::StatePrecondition), "{id}/{page}");
    }
    load(&mut pages, 3, &second).unwrap();
    assert_eq!(visible(&pages), expected(order, &second));
    let published = checkpoint(&store.entries(), order).unwrap();
    assert_eq!((published.active, published.staging), (3, 0));
    assert_eq!(census(&store.entries()).jobs, 3);
    reclaim(&mut pages, MAX_BATCH_BYTES);
    assert_eq!(retired(&store.entries(), order), 0);
}

/// Posting the page just committed again, with the same rows, is acknowledged and changes
/// nothing: every key and value and the source head stay as they were.
fn retries(order: Order, seed: Seed) -> Result<(), String> {
    let (first, second) = loads();
    let store = Log::new(order, seed);
    let mut pages = attach(order, store.clone());
    load(&mut pages, 1, &first).unwrap();
    for (page, last) in [(1, false), (2, false), (3, true)] {
        let rows = second[page as usize - 1].clone();
        post(&mut pages, 2, page, last, rows.clone()).unwrap();
        let (kept, head, commits) = (
            store.entries(),
            pages.page().unwrap().head(),
            store.log().len(),
        );
        let answer = post(&mut pages, 2, page, last, rows);
        let unchanged = store.entries() == kept
            && pages.page().unwrap().head() == head
            && store.log().len() == commits;
        if answer.is_err() || !unchanged {
            return Err(format!(
                "a retry of page {page} changed the store or was refused: {answer:?}"
            ));
        }
    }
    match visible(&pages) == expected(order, &second) {
        true => Ok(()),
        false => Err("the retried reload does not show the new load".into()),
    }
}

#[test]
fn a_retried_reload_page_is_acknowledged_without_a_write() {
    for order in ORDERS {
        retries(order, Seed::None).unwrap();
    }
}

#[test]
fn seeded_retry_without_its_stored_digest_is_refused() {
    for order in ORDERS {
        let failure = retries(order, Seed::ForgetDigest).unwrap_err();
        assert!(
            failure.starts_with("a retry of page 1 changed the store"),
            "{failure}"
        );
        println!("{order:?}: {failure}");
    }
}

/// Page one posted again after page two of its reload was staged (pages 1, 2, retry 1, 3)
/// matches the receipt page one left in the staging space: it is acknowledged, every key and
/// value and the head stay as they were, and page 3 follows and publishes the whole load.
fn late_retry(order: Order, seed: Seed) -> Result<(), String> {
    let (first, second) = loads();
    let store = Log::new(order, seed);
    let mut pages = attach(order, store.clone());
    load(&mut pages, 1, &first).unwrap();
    post(&mut pages, 2, 1, false, second[0].clone()).unwrap();
    post(&mut pages, 2, 2, false, second[1].clone()).unwrap();
    let (kept, head) = (store.entries(), pages.page().unwrap().head());
    let answer = post(&mut pages, 2, 1, false, second[0].clone());
    if answer.is_err() || store.entries() != kept || pages.page().unwrap().head() != head {
        return Err(format!(
            "the late retry of page 1 changed the store or was refused: {answer:?}"
        ));
    }
    let answer = post(&mut pages, 2, 3, true, second[2].clone());
    answer.map_err(|why| format!("page 3 after the late retry: {why:?}"))?;
    if visible(&pages) != expected(order, &second) {
        return Err("page 3 did not publish the whole reload".into());
    }
    reclaim(&mut pages, MAX_BATCH_BYTES);
    match retired(&store.entries(), order) {
        0 => Ok(()),
        left => Err(format!("{left} retired keys remain")),
    }
}

#[test]
fn a_late_retry_of_page_one_keeps_the_staged_reload() {
    for order in ORDERS {
        late_retry(order, Seed::None).unwrap();
    }
}

#[test]
fn seeded_staged_pages_without_receipts_are_refused() {
    for order in ORDERS {
        let failure = late_retry(order, Seed::ForgetReceipt).unwrap_err();
        assert_eq!(
            failure,
            "the late retry of page 1 changed the store or was refused: Ok(())"
        );
        println!("{order:?}: {failure}");
    }
}

/// Page one whose rows or next flag differ from its receipt still restarts the reload in a
/// fresh space.
#[test]
fn a_page_one_unlike_its_receipt_restarts_the_reload() {
    for order in ORDERS {
        let (first, second) = loads();
        let store = Log::new(order, Seed::None);
        let mut pages = attach(order, store.clone());
        load(&mut pages, 1, &first).unwrap();
        post(&mut pages, 2, 1, false, second[0].clone()).unwrap();
        post(&mut pages, 2, 2, false, second[1].clone()).unwrap();
        post(&mut pages, 2, 1, false, second[1].clone()).unwrap();
        let saved = checkpoint(&store.entries(), order).unwrap();
        assert_eq!((saved.page, saved.active, saved.staging), (1, 0, 2));
        assert_eq!(visible(&pages), expected(order, &first));
        post(&mut pages, 2, 2, false, second[2].clone()).unwrap();
        // The rows page one staged, now final: a one-page reload.
        post(&mut pages, 2, 1, true, second[1].clone()).unwrap();
        let saved = checkpoint(&store.entries(), order).unwrap();
        assert_eq!((saved.page, saved.active, saved.staging), (1, 3, 0));
        assert_eq!(visible(&pages), expected(order, &second[1..2]));
        reclaim(&mut pages, MAX_BATCH_BYTES);
        assert_eq!(retired(&store.entries(), order), 0);
    }
}

#[test]
fn reloads_of_every_size_on_every_order() {
    for order in ORDERS {
        let store = Log::new(order, Seed::None);
        let mut pages = attach(order, store.clone());
        load(&mut pages, 1, &paged(0..9, 3, "a")).unwrap();
        let reloads = [
            paged([4, 1, 30], 8, "single"),
            paged((0..20).rev(), 3, "multi"),
            paged([], 1, "empty"),
            paged((40..43).rev(), 1, "after empty"),
        ];
        for (index, second) in reloads.iter().enumerate() {
            let id = index as u64 + 2;
            load(&mut pages, id, second).unwrap();
            assert_eq!(visible(&pages), expected(order, second), "{order:?} {id}");
            reclaim(&mut pages, MAX_BATCH_BYTES);
            assert_eq!(retired(&store.entries(), order), 0);
        }
        // A key repeated on a later page keeps the served rank of its first page.
        let repeated = vec![
            vec![row(5, "x"), row(6, "x")],
            vec![row(7, "y"), row(5, "y")],
            vec![row(6, "z")],
        ];
        load(&mut pages, 6, &repeated).unwrap();
        let mut want = expected(order, &[vec![row(5, "y"), row(6, "z"), row(7, "y")]]);
        if order != Order::Key {
            want[2].fields[2] = Value::Unsigned(2);
        }
        assert_eq!(visible(&pages), want, "{order:?}");
    }
}

/// The real store, closed and reopened between the pages of a reload, after its final page
/// and during reclaim.
#[test]
fn reloads_survive_reopen_on_sqlite() {
    use exact_store_sqlite::SqliteDirectory;
    let order = Order::Apart;
    let directory = tempfile::tempdir().unwrap();
    let open = || {
        attach(
            order,
            SqliteDirectory::open_exclusive(directory.path(), 1).unwrap(),
        )
    };
    let (first, second) = loads();
    let mut pages = open();
    load(&mut pages, 1, &first).unwrap();
    post(&mut pages, 2, 1, false, second[0].clone()).unwrap();
    post(&mut pages, 2, 2, false, second[1].clone()).unwrap();
    drop(pages.into_store());
    let mut pages = open();
    assert_eq!(visible(&pages), expected(order, &first));
    post(&mut pages, 2, 3, true, second[2].clone()).unwrap();
    assert_eq!(visible(&pages), expected(order, &second));
    assert!(pages.reclaim(200).unwrap());
    drop(pages.into_store());
    let mut pages = open();
    assert_eq!(visible(&pages), expected(order, &second));
    assert!(reclaim(&mut pages, 200) > 1);
    let third = paged(100..105, 2, "c");
    load(&mut pages, 3, &third).unwrap();
    while pages.maintain().unwrap() {}
    assert!(!pages.reclaim(MAX_BATCH_BYTES).unwrap());
    drop(pages.into_store());
    let mut pages = open();
    assert_eq!(visible(&pages), expected(order, &third));
    let saved = pages.page().unwrap().checkpoint().unwrap();
    assert_eq!((saved.id, saved.page, saved.next), (3, 3, false));
}
