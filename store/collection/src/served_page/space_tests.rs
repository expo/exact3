use super::*;
use exact_store_api::{Operation, StoreDirectory};
use exact_store_memory::{Directories, Memory};
use std::path::Path;

const ID: CollectionId = 7;

fn own(family: u8, rest: &[u8]) -> Vec<u8> {
    [&collection_prefix(ID)[..], &[family], rest].concat()
}

fn keys(
    store: &impl Store,
    lo: Bound<&[u8]>,
    hi: Bound<&[u8]>,
) -> Result<Vec<Vec<u8>>, StoreRefusal> {
    let mut seen = Vec::new();
    let range = Range {
        lo,
        hi,
        limit: 10,
        reverse: false,
    };
    store.range(range, &mut |key, value| {
        seen.push([key, value].concat());
        true
    })?;
    Ok(seen)
}

#[test]
fn a_shown_space_renames_its_families_and_refuses_a_range_across_them() {
    let (memory, _) = Directories::default()
        .open_next(Path::new("/spaces"))
        .unwrap();
    let mut store = Spaces::<Memory>::new(memory, ID);
    let writes = [
        Operation::Put(own(1, b"k"), b"0".to_vec()),
        Operation::Put(physical(ID, 1, own(1, b"k")), b"1".to_vec()),
        Operation::Put(own(7, b""), b"layout".to_vec()),
    ];
    let batch = Batch::new(writes).unwrap();
    store.commit(&batch, Durability::Strict).unwrap();
    let [first, end] = [own(1, b""), own(7, b"")];
    let span = (Bound::Included(&first[..]), Bound::Excluded(&end[..]));
    assert_eq!(store.get(&own(1, b"k")).unwrap(), Some(b"0".to_vec()));
    assert_eq!(keys(&store, span.0, span.1).unwrap(), [own(1, b"k0")]);
    store.show(1);
    assert_eq!(store.get(&own(1, b"k")).unwrap(), Some(b"1".to_vec()));
    assert_eq!(store.get(&own(7, b"")).unwrap(), Some(b"layout".to_vec()));
    assert_eq!(keys(&store, span.0, span.1).unwrap(), [own(1, b"k1")]);
    let staging = store.within(2, |store| store.get(&own(1, b"k")));
    assert_eq!(staging.unwrap(), None);
    assert_eq!(store.get(&own(1, b"k")).unwrap(), Some(b"1".to_vec()));
    // A range with one bound in the space and one outside it would mix two loads.
    let jobs = own(JOBS, b"");
    for (lo, hi) in [
        (Bound::Included(&first[..]), Bound::Excluded(&jobs[..])),
        (Bound::Unbounded, Bound::Excluded(&end[..])),
        (
            Bound::Included(&collection_prefix(ID)[..]),
            Bound::Excluded(&jobs[..]),
        ),
    ] {
        assert!(matches!(
            keys(&store, lo, hi),
            Err(StoreRefusal::HostFailure(_))
        ));
    }
}
