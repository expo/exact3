#[allow(dead_code)]
#[path = "comparison/vfs.rs"]
mod vfs;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default)]
struct Io {
    calls: u64,
    bytes: u64,
    wal_calls: u64,
    wal_bytes: u64,
}

#[allow(dead_code)]
fn milliseconds(start: std::time::Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

#[test]
fn sqlite_next_matches_the_raised_open_sync_count() {
    use exact_store_api::{Batch, Durability, Operation, Store, StoreDirectory};
    use exact_store_sqlite::SqliteDirectory;
    let meter = vfs::Meter::new();
    let count = |rows, next| {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("sqlite");
        let mut store = SqliteDirectory.open(&path, 7).unwrap();
        let batch = Batch::new((1..=rows).map(|key| Operation::Put(vec![key], vec![9]))).unwrap();
        store.commit(&batch, Durability::Strict).unwrap();
        SqliteDirectory.close(store).unwrap();
        meter.take();
        let store = if next {
            SqliteDirectory.open_next(&path).unwrap().0
        } else {
            SqliteDirectory.open(&path, 8).unwrap()
        };
        let io = meter.take();
        SqliteDirectory.close(store).unwrap();
        (io.sync_calls, io.directory_syncs)
    };
    for rows in [1, 8] {
        let raised = count(rows, false);
        let next = count(rows, true);
        assert!(raised.0 > 0);
        assert_eq!(next, raised);
        println!("SQLite, {rows} rows: raised {raised:?}, next {next:?} (VFS file, dir)");
    }
}
