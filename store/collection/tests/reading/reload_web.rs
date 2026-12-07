//! Reclaim of a retired load space on the native web store at a fixed allowance, filled
//! until it refuses a put as full.

use super::web::Native;
use crate::reload_fixture::*;
use exact_store_api::{
    Batch, Bound, Durability, Operation, Range, Refusal as StoreRefusal, Store, MAX_BATCH_BYTES,
};

fn entries(store: &impl Store) -> Entries {
    let mut entries = Entries::new();
    let all = Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    };
    store
        .range(all, &mut |key, value| {
            entries.insert(key.to_vec(), value.to_vec());
            true
        })
        .unwrap();
    entries
}

/// More than 1,000 retired keys drain to none while the store refuses every put.
pub fn reclaim_at_allowance() {
    let order = Order::Apart;
    let dir = tempfile::tempdir().unwrap();
    let allowance = 256 * 1024;
    let mut pages = attach(order, Native::at_allowance(dir.path(), allowance, false));
    load(&mut pages, 1, &paged(0..400, 100, "a")).unwrap();
    let second = paged(0..4, 4, "b");
    load(&mut pages, 2, &second).unwrap();
    let owed = retired(&entries(pages.store()), order);
    assert!(owed > 1_000, "{owed} keys owed");
    let mut store = pages.into_store();
    while store.maintain().unwrap() {}
    let mut filled = 0;
    for n in 0_u32..256 {
        let key = [b"ballast".as_slice(), &n.to_be_bytes()].concat();
        let put = Batch::new([Operation::Put(key, vec![0; 3000])]).unwrap();
        let mut answer = store.commit(&put, Durability::Strict);
        if answer == Err(StoreRefusal::Busy) {
            while store.maintain().unwrap() {}
            answer = store.commit(&put, Durability::Strict);
        }
        match answer {
            Err(StoreRefusal::Full) => break,
            Ok(()) => filled += 1,
            Err(error) => panic!("{error}"),
        }
    }
    assert!(
        (1..256).contains(&filled),
        "the allowance must stop the ballast"
    );
    let mut pages = attach(order, store);
    let mut calls = 0;
    let mut busy = 0;
    loop {
        match pages.maintain() {
            Ok(true) => calls += 1,
            Ok(false) => break,
            Err(exact_collection_api::Refusal::Busy) => busy += 1,
            Err(why) => panic!(
                "reclaim stalled after {calls} calls, {} keys owed: {why:?}",
                retired(&entries(pages.store()), order)
            ),
        }
        assert!(calls + busy < 2_000, "reclaim does not finish");
    }
    let left = entries(pages.store());
    assert_eq!((retired(&left, order), census(&left).jobs), (0, 0));
    assert_eq!(visible(&pages), expected(order, &second));
    assert!(!pages.reclaim(MAX_BATCH_BYTES).unwrap());
    println!(
        "native web allowance {allowance} bytes: {filled} ballast puts, {owed} retired keys \
         reclaimed in {calls} calls ({busy} busy)"
    );
}
