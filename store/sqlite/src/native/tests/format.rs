use super::*;

const LARGE: usize = 16 * 1024;
const LINKS: &str = "SELECT (SELECT count(*) FROM bodies), count(DISTINCT bodies.id),
    count(CASE WHEN typeof(kv.v)='integer' THEN 1 END)
    FROM kv LEFT JOIN bodies ON typeof(kv.v)='integer' AND bodies.id=kv.v";

pub(super) fn check_links(db: &Connection, expected: i64) {
    let counts: (i64, i64, i64) = db
        .query_row(LINKS, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap();
    assert_eq!(
        counts,
        (expected, expected, expected),
        "side rows and references disagree"
    );
}

fn side_id(db: &Connection, key: &[u8]) -> Option<i64> {
    db.query_row(
        "SELECT CASE WHEN typeof(v)='integer' THEN v END FROM kv WHERE k=?1",
        [key],
        |row| row.get(0),
    )
    .optional()
    .unwrap()
    .flatten()
}

fn overflow(db: &Connection) -> i64 {
    scalar(
        db,
        "SELECT count(*) FROM dbstat WHERE name='kv' AND pagetype='overflow'",
    )
    .unwrap()
}

fn put_bytes(store: &mut Sqlite, key: &[u8], length: usize) {
    let batch = Batch::new([Operation::Put(key.to_vec(), vec![17; length])]).unwrap();
    store.commit(&batch, Durability::Strict).unwrap();
    assert_eq!(store.get(key), Ok(Some(vec![17; length])));
}

#[test]
fn format_places_each_record_at_its_local_limit() {
    for (page, reserved, local) in [(4096, 0, 1002), (4096, 32, 993), (8192, 0, 2030)] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let db = Connection::open(dir.join(FILE)).unwrap();
        let mut reserve = reserved;
        db.file_control(
            Some("main"),
            rusqlite::FileControl::ReserveBytes(&mut reserve),
        )
        .unwrap();
        db.pragma_update(None, "page_size", page).unwrap();
        db.execute_batch(
            "CREATE TABLE kv (k BLOB PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID;
            CREATE TABLE bodies (id INTEGER PRIMARY KEY, v BLOB NOT NULL);
            PRAGMA application_id=1163416404; PRAGMA user_version=2",
        )
        .unwrap();
        write_epoch(&db, 1, 0).unwrap();
        db.close().unwrap();
        let mut store = SqliteDirectory::open_exclusive(dir, 1).unwrap();
        for (key_len, header_len) in [(24, 4), (58, 5)] {
            let key = vec![5; key_len];
            let edge = local - key_len - header_len;
            put_bytes(&mut store, &key, edge);
            assert_eq!(side_id(&store.db, &key), None, "last local record");
            assert_eq!(overflow(&store.db), 0);
            put_bytes(&mut store, &key, edge + 1);
            let id =
                side_id(&store.db, &key).expect("first record over the local limit is a reference");
            assert_eq!(overflow(&store.db), 0);
            check_links(&store.db, 1);
            put_bytes(&mut store, &key, LARGE);
            assert_eq!(side_id(&store.db, &key), Some(id));
            put_bytes(&mut store, &key, edge);
            check_links(&store.db, 0);
        }
        let longest = vec![255; MAX_KEY_BYTES];
        put_bytes(&mut store, &longest, 0);
        assert_eq!(side_id(&store.db, &longest), None);
        assert_eq!(overflow(&store.db), i64::from(page == 4096));
        put_bytes(&mut store, &longest, 1);
        assert_eq!(side_id(&store.db, &longest).is_some(), page == 4096);
        assert_eq!(overflow(&store.db), i64::from(page == 4096));
        store
            .commit(
                &Batch::new([Operation::Delete(longest)]).unwrap(),
                Durability::Strict,
            )
            .unwrap();
        check_links(&store.db, 0);
        assert_eq!(overflow(&store.db), 0);
    }
}

#[test]
fn seeded_invalid_reserved_bytes_refuse_open_before_epoch_advance() {
    for exclusive in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut store = exclusive::open_mode(exclusive, dir, 1).unwrap();
        put_bytes(&mut store, &[1], 100);
        let page_size = scalar::<i32>(&store.db, "PRAGMA page_size").unwrap();
        SqliteDirectory.close(store).unwrap();
        let before = fs::read(dir.join(FILE)).unwrap();

        for (reserved, expected) in [
            (page_size - 104, "store page has no local payload"),
            (-1, "store page has invalid reserved bytes"),
            (page_size, "store page has invalid reserved bytes"),
            (page_size + 1, "store page has invalid reserved bytes"),
        ] {
            let refusal = open_with_reserve(
                dir,
                Some(2),
                super::opening::mode(exclusive),
                |_| {},
                |_| Ok(reserved),
            )
            .err();
            assert_eq!(refusal, Some(damaged(expected)), "reserved {reserved}");
            println!("reserved {reserved}: {expected}");
            assert_eq!(fs::read(dir.join(FILE)).unwrap(), before);
            let store = exclusive::open_mode(exclusive, dir, 1).unwrap();
            assert_eq!(store.get(&[1]), Ok(Some(vec![17; 100])));
            SqliteDirectory.close(store).unwrap();
        }
    }
}

#[test]
fn seeded_damaged_cells_are_refused_by_every_read() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = SqliteDirectory.open(temp.path(), 1).unwrap();
    for seed in [
        "UPDATE kv SET v=12345 WHERE k=X'01'",
        "UPDATE kv SET v='text' WHERE k=X'01'",
        "UPDATE kv SET v=1.5 WHERE k=X'01'",
        "UPDATE bodies SET v='text' WHERE id=(SELECT v FROM kv WHERE k=X'01')",
    ] {
        put_bytes(&mut store, &[1], LARGE);
        store.db.execute(seed, []).unwrap();
        assert!(
            matches!(store.get(&[1]), Err(Refusal::CannotRecover(_))),
            "get accepted {seed}"
        );
        assert!(
            matches!(
                store.get_many(&[&[1], &[1]]),
                Err(Refusal::CannotRecover(_))
            ),
            "gather accepted {seed}"
        );
        for reverse in [false, true] {
            let result = store.range(
                Range {
                    lo: Bound::Unbounded,
                    hi: Bound::Unbounded,
                    limit: 1,
                    reverse,
                },
                &mut |_, _| panic!("range delivered a damaged cell"),
            );
            assert!(
                matches!(result, Err(Refusal::CannotRecover(_))),
                "range accepted {seed}"
            );
            assert_eq!(
                store.db.transaction_state(Some("main")).unwrap(),
                TransactionState::None
            );
        }
        println!("rejected damaged cell: {seed}");
        store
            .db
            .execute_batch("DELETE FROM kv WHERE k=X'01'; DELETE FROM bodies")
            .unwrap();
    }
}

#[test]
fn seeded_abort_after_key_and_body_writes_leaves_no_orphans() {
    for exclusive in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut store = exclusive::open_mode(exclusive, dir, 1).unwrap();
        put_bytes(&mut store, &[2], LARGE);
        put_bytes(&mut store, &[3], LARGE);
        put_bytes(&mut store, &[4], LARGE);
        let stamp = read_epoch(&store.db).unwrap();
        let old = side_id(&store.db, &[2]).unwrap();
        store
            .db
            .execute_batch(
                "CREATE TRIGGER stop_stamp BEFORE INSERT ON kv
            WHEN length(new.k)=13 BEGIN SELECT raise(ABORT,'forced abort after both writes'); END",
            )
            .unwrap();
        let changes = Batch::new([
            put(1, vec![1; LARGE]),
            put(2, vec![2; LARGE]),
            put(3, vec![3]),
            Operation::Delete(vec![4]),
        ])
        .unwrap();
        let previous = [
            None,
            Some(vec![17; LARGE]),
            Some(vec![17; LARGE]),
            Some(vec![17; LARGE]),
        ];
        let keys: [&[u8]; 4] = [&[1], &[2], &[3], &[4]];
        let refusal = store.commit(&changes, Durability::Strict).unwrap_err();
        assert!(
            matches!(&refusal, Refusal::CannotRecover(reason) if reason.contains("forced abort after both writes"))
        );
        println!("{refusal}");
        assert_eq!(store.get_many(&keys).unwrap(), previous);
        check_links(&store.db, 3);
        assert_eq!(read_epoch(&store.db).unwrap(), stamp);
        store.db.execute_batch("DROP TRIGGER stop_stamp").unwrap();
        SqliteDirectory.close(store).unwrap();
        let mut store = exclusive::open_mode(exclusive, dir, 1).unwrap();
        assert_eq!(store.get_many(&keys).unwrap(), previous);
        check_links(&store.db, 3);
        store.commit(&changes, Durability::Strict).unwrap();
        check_links(&store.db, 2);
        assert_eq!(side_id(&store.db, &[2]), Some(old));
        assert_eq!(
            store.get_many(&keys).unwrap(),
            [
                Some(vec![1; LARGE]),
                Some(vec![2; LARGE]),
                Some(vec![3]),
                None
            ]
        );
    }
}

#[test]
fn seeded_open_requires_both_exact_definitions_and_no_extras() {
    for seed in [
        "DROP TABLE bodies",
        "ALTER TABLE bodies ADD COLUMN extra",
        "ALTER TABLE kv ADD COLUMN extra",
        "CREATE TABLE extra (v INTEGER)",
        "CREATE INDEX extra ON kv(v)",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let store = SqliteDirectory.open(dir, 1).unwrap();
        store.db.execute_batch(seed).unwrap();
        SqliteDirectory.close(store).unwrap();
        let refusal = SqliteDirectory.open(dir, 1).err().unwrap();
        assert!(matches!(&refusal, Refusal::CannotRecover(reason) if reason.contains("schema")));
        println!("{seed}: {refusal}");
    }
}

#[test]
fn format_one_is_refused_and_can_be_destroyed_for_refill() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let db = Connection::open(dir.join(FILE)).unwrap();
    db.execute_batch(
        "CREATE TABLE kv (k BLOB PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID;
        PRAGMA application_id=1163416404; PRAGMA user_version=1",
    )
    .unwrap();
    write_epoch(&db, 1, 0).unwrap();
    db.close().unwrap();
    let before = fs::read(dir.join(FILE)).unwrap();
    let refusal = SqliteDirectory.open(dir, 1).err().expect("format 1 opened");
    assert_eq!(refusal, Refusal::UnsupportedFormat { version: 1 });
    println!("{refusal}");
    assert_eq!(fs::read(dir.join(FILE)).unwrap(), before);
    SqliteDirectory.destroy(dir).unwrap();
    let store = SqliteDirectory.open(dir, 1).unwrap();
    check_links(&store.db, 0);
}

#[test]
fn same_epoch_handles_recheck_the_cell_and_stale_writes_leave_both_tables() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut first = SqliteDirectory::open_shared(dir, 1).unwrap();
    let mut second = SqliteDirectory::open_shared(dir, 1).unwrap();
    put_bytes(&mut first, &[1], LARGE);
    put_bytes(&mut second, &[1], 1);
    assert_eq!(first.get(&[1]), Ok(Some(vec![17])));
    check_links(&first.db, 0);
    put_bytes(&mut first, &[1], LARGE);
    let id = side_id(&first.db, &[1]);
    let next = SqliteDirectory::open_shared(dir, 2).unwrap();
    let batch = Batch::new([put(1, vec![1]), put(2, vec![2; LARGE])]).unwrap();
    let refusal = second.commit(&batch, Durability::Strict).unwrap_err();
    assert_eq!(
        refusal,
        Refusal::Superseded {
            requested: 1,
            recorded: 2
        }
    );
    assert_eq!(
        next.get_many(&[&[1], &[2]]).unwrap(),
        [Some(vec![17; LARGE]), None]
    );
    assert_eq!(side_id(&next.db, &[1]), id);
    check_links(&next.db, 1);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_statement_law_charges_only_the_keys_in_a_commit() {
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    for retained in [128_u32, 1024] {
        for exclusive in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let mut store = exclusive::open_mode(exclusive, temp.path(), 1).unwrap();
            let initial = Batch::new(
                (0..retained).map(|key| Operation::Put(key.to_be_bytes().to_vec(), vec![7; 100])),
            )
            .unwrap();
            store.commit(&initial, Durability::Strict).unwrap();
            let tiny = Batch::new(
                (retained..retained + 1000)
                    .map(|key| Operation::Put(key.to_be_bytes().to_vec(), vec![8; 100])),
            )
            .unwrap();
            let [statements, _] = statement_counts(&mut store.db);
            let mut measure = |batch: &Batch, bound, seed| {
                statements.store(0, Ordering::Relaxed);
                let start = Instant::now();
                if seed {
                    for (key, _) in batch.entries() {
                        old_id(&store.db, key).unwrap();
                    }
                }
                store.commit(batch, Durability::Strict).unwrap();
                let count = statements.load(Ordering::Relaxed);
                let elapsed = start.elapsed();
                println!("{retained} retained, exclusive {exclusive}: {count} statements in {elapsed:?}, bound {bound}");
                if count > bound {
                    Err(format!("{count} statements exceed {bound}"))
                } else {
                    Ok(count)
                }
            };
            assert_eq!(measure(&tiny, 1004, false), Ok(1004));
            assert_eq!(
                measure(&tiny, 1004, true).unwrap_err(),
                "2004 statements exceed 1004"
            );
            for (operation, count) in [
                (put(1, vec![1; LARGE]), 7),
                (put(1, vec![2; LARGE]), 6),
                (put(1, vec![3; 100]), 8),
                (put(1, vec![4; LARGE]), 7),
                (Operation::Delete(vec![1]), 6),
            ] {
                let batch = Batch::new([operation]).unwrap();
                assert_eq!(measure(&batch, count, false), Ok(count));
            }
            check_links(&store.db, 0);
        }
    }
}
