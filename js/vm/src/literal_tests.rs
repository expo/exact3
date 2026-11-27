use super::*;
use std::time::Instant;

struct Local;

impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request")
    }
}

fn appended(size: usize, duplicate: bool) -> [usize; 3] {
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.remaining = 1 << 20;
    let source = realm
        .record(K::Array, &vec![V::int(2); size], None)
        .unwrap();
    realm.root(source).unwrap();
    let start = Instant::now();
    for _ in 0..=usize::from(duplicate) {
        let target = realm.record(K::Array, &[V::int(1); 8], None).unwrap();
        realm.root(target).unwrap();
        let iter = realm.iterator_record(source, &mut Local).unwrap();
        realm.root(iter).unwrap();
        realm.append_iterator(target, iter, &mut Local).unwrap();
        assert_eq!(realm.array_length(target).unwrap(), 8 + size);
        assert_eq!(realm.element(target, 7).unwrap(), Some(V::int(1)));
        assert_eq!(
            realm.element(target, 8 + size - 1).unwrap(),
            Some(V::int(2))
        );
    }
    println!(
        "spread items={size} seed={duplicate} work={:?} elapsed={:?}",
        realm.spread_words,
        start.elapsed()
    );
    realm.spread_words
}

#[test]
fn seeded_spread_stages_each_item_before_one_array_write() {
    for size in [16, 128] {
        let bound = |work| work == [size + 1, 8, size + 8];
        assert!(bound(appended(size, false)));
        assert!(!bound(appended(size, true)));
    }
}
