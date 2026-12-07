#![cfg(unix)]

#[path = "reading/mod.rs"]
mod reading;

#[test]
#[ignore = "run by collection-reading"]
fn controls() {
    reading::controls();
}

#[test]
#[ignore = "run by collection-reading-hourly"]
fn hourly() {
    reading::hourly();
}

#[test]
fn reclaim_on_native_web_store_at_allowance() {
    reading::reclaim_web();
}

#[test]
fn reload_reclaim_on_native_web_store_at_allowance() {
    reading::reload_web::reclaim_at_allowance();
}

#[allow(dead_code)]
#[path = "reload/fixture.rs"]
mod reload_fixture;

#[allow(dead_code)]
#[path = "origin/fixture.rs"]
mod origin_fixture;

#[test]
fn sqlite_origin_keeps_one_strict_head_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    origin_fixture::journey(|| {
        exact_store_sqlite::SqliteDirectory::open_exclusive(dir.path(), origin_fixture::EPOCH)
            .unwrap()
    })
    .unwrap();
}
