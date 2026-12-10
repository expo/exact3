use super::*;

fn page(sum: u32) -> Rc<Decoded> {
    let mut bytes = [0; PAGE];
    bytes[2..4].copy_from_slice(&48u16.to_le_bytes());
    for row in 0..48 {
        let start = 60 + row * 82;
        let key = row as u8;
        bytes[start..start + 6].copy_from_slice(&[1, 0, key, 1, 0, key]);
    }
    Rc::new(Decoded::written(&bytes, sum).unwrap())
}

#[test]
fn table_cache_bounds_decoded_bytes_and_replaces_a_written_address() {
    let mut cache = PageCache::default();
    let check = |cache: &PageCache| {
        (cache.bytes() <= TABLE_BYTES)
            .then_some(())
            .ok_or("held table pages exceed the byte bound")
    };
    for file in 1..=TABLE_SLOTS as u32 {
        cache.insert((file, 0), page(file));
        check(&cache).unwrap();
    }
    let last = TABLE_SLOTS as u32;
    let at = |file, checksum| Ref {
        file,
        offset: 0,
        checksum,
    };
    assert!(cache.get(at(1, 1)).unwrap().is_none());
    assert!(cache.get(at(last, last)).unwrap().is_some());
    cache.insert((last, 0), page(last + 1));
    assert!(cache.get(at(last, last)).is_err());
    assert!(cache.get(at(last, last + 1)).unwrap().is_some());

    let mut unbounded = PageCache::default();
    for file in 1..=last {
        let decoded = page(file);
        unbounded.decoded += decoded.bytes();
        unbounded.entries.push(Slot {
            place: (file, 0),
            page: decoded,
            last_used: u64::from(file),
        });
    }
    assert_eq!(
        check(&unbounded),
        Err("held table pages exceed the byte bound")
    );
}

fn small_page(sum: u32) -> Rc<Decoded> {
    let mut bytes = [0; PAGE];
    bytes[2..4].copy_from_slice(&1u16.to_le_bytes());
    bytes[60..66].copy_from_slice(&[1, 0, 1, 1, 0, 1]);
    Rc::new(Decoded::written(&bytes, sum).unwrap())
}

#[test]
fn table_cache_keeps_alternating_low_address_hot_pages_after_cold_high_scan() {
    let mut cache = PageCache::default();
    for file in 1_000..1_000 + TABLE_SLOTS as u32 {
        cache.insert((file, 0), small_page(file));
    }
    assert_eq!(cache.entries.len(), TABLE_SLOTS);
    assert!(cache.bytes() <= TABLE_BYTES);

    let hot = [
        Ref {
            file: 1,
            offset: 0,
            checksum: 1,
        },
        Ref {
            file: 2,
            offset: 0,
            checksum: 2,
        },
    ];
    let mut hits = 0usize;
    let mut misses = 0usize;
    for step in 0..200usize {
        let target = hot[step % 2];
        if cache.get(target).unwrap().is_some() {
            hits += 1;
        } else {
            misses += 1;
            cache.insert((target.file, target.offset), small_page(target.checksum));
        }
        assert!(cache.entries.len() <= TABLE_SLOTS);
        assert!(cache.bytes() <= TABLE_BYTES);
    }
    assert_eq!(misses, 2, "each hot low-address page misses only once");
    assert_eq!(hits, 198, "remaining alternating lookups must hit");
    // The two oldest cold high-address pages (1000, 1001) were evicted, while 1002 stayed.
    assert!(cache
        .get(Ref {
            file: 1_000,
            offset: 0,
            checksum: 1_000,
        })
        .unwrap()
        .is_none());
    assert!(cache
        .get(Ref {
            file: 1_001,
            offset: 0,
            checksum: 1_001,
        })
        .unwrap()
        .is_none());
    assert!(cache
        .get(Ref {
            file: 1_002,
            offset: 0,
            checksum: 1_002,
        })
        .unwrap()
        .is_some());
}

#[test]
fn a_range_window_admits_a_row_only_while_its_keys_fit() {
    let window = 1 << 20;
    for unbounded in [false, true] {
        let mut held = Held {
            unbounded_keys: unbounded,
            ..Held::default()
        };
        let mut rows = 0;
        while held.admits(1000, 0, false, window) && rows < 4096 {
            held.hold(&[7; 1000], &[1], false, 0);
            rows += 1;
        }
        if unbounded {
            // The seed: keys are not counted, so only the rows bound stops the window.
            assert_eq!(rows, 4096);
        } else {
            // 1,048 keys of 1,000 bytes fit in 1 MiB; the 1,049th would not.
            assert_eq!((rows, held.keys), (1048, 1_048_000));
        }
    }
}

#[test]
fn a_range_window_admits_at_most_1024_values_apart_whatever_their_length() {
    let window = 1 << 20;
    let mut held = Held::default();
    let mut rows = 0;
    while held.admits(2, 1, true, window) && rows < 4096 {
        held.hold(&[7, 7], &[1; 20], true, 1);
        rows += 1;
    }
    assert_eq!((rows, held.apart), (1024, 1024));
    assert!(held.admits(2, 1, false, window), "an inline row still fits");
}
