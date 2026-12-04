//! W1 tests for host-admitted `NativeStorage`, exclusive `SqliteReservation`,
//! and `NativeLifecycleCoordinator` (`ActivePrewarm=1` and synchronous
//! suspension hooks) (LLP 1203 D2, Slice S1).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use exact_grants::GrantSet;
use exact_store_api::{Batch, Durability, Operation, Refusal, Store, StoreDirectory};
use exact_store_sqlite::{
    NativeLifecycle, NativeLifecycleCoordinator, NativeStorage, NativeStorageError,
    SqliteDirectory, SqliteReservation,
};
use tempfile::TempDir;

fn make_storage(root: &TempDir, grant_spec: &str) -> NativeStorage {
    let data = root.path().join("data");
    let cache = root.path().join("cache");
    let tmp = root.path().join("tmp");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::create_dir_all(&tmp).unwrap();
    let grants = GrantSet::parse(grant_spec).expect("valid grant spec");
    NativeStorage::new(data, cache, tmp, grants)
}

#[test]
fn seeded_ungranted_and_invalid_sqlite_paths_are_refused() {
    let root = TempDir::new().unwrap();
    let storage = make_storage(&root, "sqlite.open app:/data/allowed");

    // Empty, traversal, and non-app:/data/ paths are refused as invalid.
    for bad in [
        "",
        "app:/data",
        "app:/data/",
        "app:/data/../allowed/store.sqlite",
        "app:/data/allowed/./store.sqlite",
        "app:/cache/allowed/store.sqlite",
        "/tmp/escape.sqlite",
        "relative/store.sqlite",
        "app:/data/allowed\\store.sqlite",
    ] {
        let err = storage
            .reserve_sqlite(bad)
            .expect_err(&format!("path `{bad}` must be refused"));
        assert!(
            matches!(err, NativeStorageError::InvalidPath { .. }),
            "path `{bad}` expected InvalidPath, got {err:?}"
        );
    }

    // Well-formed app:/data/ path without a matching sqlite.open grant is denied.
    let denied = storage
        .reserve_sqlite("app:/data/forbidden/store.sqlite")
        .expect_err("ungranted path must be refused");
    assert!(
        matches!(denied, NativeStorageError::PermissionDenied { .. }),
        "expected PermissionDenied, got {denied:?}"
    );

    // Sibling prefix lookalike must not pass whole-component prefix check.
    let lookalike = storage
        .reserve_sqlite("app:/data/allowed2/store.sqlite")
        .expect_err("prefix lookalike must be refused");
    assert!(matches!(
        lookalike,
        NativeStorageError::PermissionDenied { .. }
    ));

    // Granted path succeeds.
    let reservation = storage
        .reserve_sqlite("app:/data/allowed/store.sqlite")
        .expect("granted path should reserve");
    assert_eq!(reservation.app_path(), "app:/data/allowed/store.sqlite");
    assert!(reservation
        .host_path()
        .ends_with("data/allowed/store.sqlite"));
}

#[test]
fn seeded_reserved_sqlite_path_blocks_sqlite_directory_and_second_reservation_until_drop() {
    let root = TempDir::new().unwrap();
    let storage = make_storage(&root, "sqlite.open app:/data/notes");
    let store_dir = storage.data_root().join("notes");
    let sqlite_dir = SqliteDirectory::with_reservations(storage.reservations().clone());

    let reservation = storage
        .reserve_sqlite("app:/data/notes/store.sqlite")
        .expect("first reservation succeeds");

    // A second concurrent reserve_sqlite on the same path is refused.
    let second = storage
        .reserve_sqlite("app:/data/notes/store.sqlite")
        .expect_err("second concurrent reservation must fail");
    assert!(matches!(second, NativeStorageError::PathReserved { .. }));

    // A parent directory reservation covering the file is also refused.
    let parent = storage
        .reserve_sqlite("app:/data/notes")
        .expect_err("overlapping parent reservation must fail");
    assert!(matches!(parent, NativeStorageError::PathReserved { .. }));

    // Exact's own SqliteDirectory refuses open, open_exclusive, and destroy while reserved.
    assert!(matches!(sqlite_dir.open(&store_dir, 1), Err(Refusal::Busy)));
    assert!(matches!(
        sqlite_dir.open_exclusive(&store_dir, 1),
        Err(Refusal::Busy)
    ));
    assert!(matches!(sqlite_dir.destroy(&store_dir), Err(Refusal::Busy)));

    // Dropping the guard immediately allows SqliteDirectory to open, write, and close.
    drop(reservation);

    let mut handle = sqlite_dir
        .open(&store_dir, 1)
        .expect("open succeeds immediately after reservation drop");
    let batch = Batch::new([Operation::Put(b"k".to_vec(), b"v".to_vec())]).unwrap();
    handle.commit(&batch, Durability::Strict).unwrap();
    assert_eq!(handle.get(b"k").unwrap().as_deref(), Some(b"v".as_slice()));
    sqlite_dir.close(handle).unwrap();

    // Re-reserving succeeds after release.
    let reacquired = storage
        .reserve_sqlite("app:/data/notes/store.sqlite")
        .expect("re-reservation succeeds");
    assert!(storage.reservations().is_reserved(reacquired.host_path()));
}

#[test]
fn sessions_keep_independent_reservation_registries() {
    // P12: no process-wide mutable state; two distinct sessions own distinct registries.
    let root_a = TempDir::new().unwrap();
    let root_b = TempDir::new().unwrap();
    let session_a = make_storage(&root_a, "sqlite.open app:/data/db");
    let session_b = make_storage(&root_b, "sqlite.open app:/data/db");

    let _res_a = session_a
        .reserve_sqlite("app:/data/db/store.sqlite")
        .expect("session A reserves");
    let _res_b = session_b
        .reserve_sqlite("app:/data/db/store.sqlite")
        .expect("session B reserves independently");
}

struct MockStoragePackage {
    prewarm: bool,
    storage: NativeStorage,
    app_path: String,
    reservation: Option<SqliteReservation>,
    suspend_count: Arc<AtomicUsize>,
    resume_count: Arc<AtomicUsize>,
    fail_on_suspend: bool,
}

impl MockStoragePackage {
    fn open_now(&mut self) -> Result<(), String> {
        if self.reservation.is_none() {
            let guard = self
                .storage
                .reserve_sqlite(&self.app_path)
                .map_err(|e| e.to_string())?;
            self.reservation = Some(guard);
        }
        Ok(())
    }
}

impl NativeLifecycle for MockStoragePackage {
    fn prewarm_safe(&self) -> bool {
        self.prewarm
    }

    fn on_suspend(&mut self) -> Result<(), String> {
        self.suspend_count.fetch_add(1, Ordering::SeqCst);
        // Close handles and drop reservation synchronously before OS suspension.
        self.reservation.take();
        if self.fail_on_suspend {
            return Err("seeded suspend failure".to_owned());
        }
        Ok(())
    }

    fn on_resume(&mut self) -> Result<(), String> {
        self.resume_count.fetch_add(1, Ordering::SeqCst);
        self.open_now()
    }
}

#[test]
fn seeded_lifecycle_coordinator_gates_prewarm_and_drops_reservations_on_suspend() {
    let root = TempDir::new().unwrap();
    let storage = make_storage(
        &root,
        "sqlite.open app:/data/pkg_a\nsqlite.open app:/data/pkg_b",
    );
    let sqlite_dir = storage.sqlite_directory();

    let a_suspends = Arc::new(AtomicUsize::new(0));
    let a_resumes = Arc::new(AtomicUsize::new(0));
    let b_suspends = Arc::new(AtomicUsize::new(0));
    let b_resumes = Arc::new(AtomicUsize::new(0));

    let mut pkg_a = MockStoragePackage {
        prewarm: true,
        storage: storage.clone(),
        app_path: "app:/data/pkg_a/store.sqlite".to_owned(),
        reservation: None,
        suspend_count: a_suspends.clone(),
        resume_count: a_resumes.clone(),
        fail_on_suspend: false,
    };
    pkg_a.open_now().unwrap();

    let mut pkg_b = MockStoragePackage {
        prewarm: false,
        storage: storage.clone(),
        app_path: "app:/data/pkg_b/store.sqlite".to_owned(),
        reservation: None,
        suspend_count: b_suspends.clone(),
        resume_count: b_resumes.clone(),
        fail_on_suspend: false,
    };
    pkg_b.open_now().unwrap();

    let mut coordinator = NativeLifecycleCoordinator::new();
    coordinator
        .register("pkg-a", Box::new(pkg_a))
        .expect("register pkg-a");
    coordinator
        .register("pkg-b", Box::new(pkg_b))
        .expect("register pkg-b");

    // Duplicate registration is refused loudly.
    assert!(coordinator
        .register(
            "pkg-a",
            Box::new(MockStoragePackage {
                prewarm: true,
                storage: storage.clone(),
                app_path: "app:/data/pkg_a/store.sqlite".to_owned(),
                reservation: None,
                suspend_count: Arc::new(AtomicUsize::new(0)),
                resume_count: Arc::new(AtomicUsize::new(0)),
                fail_on_suspend: false,
            })
        )
        .is_err());

    // Under ActivePrewarm=1, only prewarm_safe packages start; pkg-b is skipped.
    let prewarm_started = coordinator.start(true);
    assert_eq!(prewarm_started, vec!["pkg-a"]);
    assert!(coordinator.is_started("pkg-a"));
    assert!(!coordinator.is_started("pkg-b"));

    // Foreground launch starts remaining packages.
    let fg_started = coordinator.start(false);
    assert_eq!(fg_started, vec!["pkg-b"]);
    assert!(coordinator.is_started("pkg-b"));

    // While active, both paths are reserved and block SqliteDirectory opens.
    assert!(matches!(
        sqlite_dir.open(&storage.data_root().join("pkg_a"), 1),
        Err(Refusal::Busy)
    ));
    assert!(matches!(
        sqlite_dir.open(&storage.data_root().join("pkg_b"), 1),
        Err(Refusal::Busy)
    ));

    // Background suspension calls on_suspend synchronously on every active package,
    // dropping their SqliteReservation guards before suspension completes.
    coordinator.suspend_all().expect("suspend_all succeeds");
    assert!(coordinator.is_suspended());
    assert_eq!(a_suspends.load(Ordering::SeqCst), 1);
    assert_eq!(b_suspends.load(Ordering::SeqCst), 1);

    let handle_b = sqlite_dir
        .open(&storage.data_root().join("pkg_b"), 1)
        .expect("path is openable once on_suspend dropped reservation");
    sqlite_dir.close(handle_b).unwrap();

    // Foreground resume invokes on_resume on every active package, re-acquiring reservations.
    coordinator.resume_all().expect("resume_all succeeds");
    assert!(!coordinator.is_suspended());
    assert_eq!(a_resumes.load(Ordering::SeqCst), 1);
    assert_eq!(b_resumes.load(Ordering::SeqCst), 1);
    assert!(matches!(
        sqlite_dir.open(&storage.data_root().join("pkg_b"), 1),
        Err(Refusal::Busy)
    ));
}

#[test]
fn seeded_suspend_reports_every_failure_without_skipping_other_packages() {
    let root = TempDir::new().unwrap();
    let storage = make_storage(
        &root,
        "sqlite.open app:/data/one\nsqlite.open app:/data/two",
    );
    let sqlite_dir = storage.sqlite_directory();

    let two_suspends = Arc::new(AtomicUsize::new(0));
    let mut one = MockStoragePackage {
        prewarm: true,
        storage: storage.clone(),
        app_path: "app:/data/one/store.sqlite".to_owned(),
        reservation: None,
        suspend_count: Arc::new(AtomicUsize::new(0)),
        resume_count: Arc::new(AtomicUsize::new(0)),
        fail_on_suspend: true,
    };
    one.open_now().unwrap();

    let mut two = MockStoragePackage {
        prewarm: true,
        storage: storage.clone(),
        app_path: "app:/data/two/store.sqlite".to_owned(),
        reservation: None,
        suspend_count: two_suspends.clone(),
        resume_count: Arc::new(AtomicUsize::new(0)),
        fail_on_suspend: false,
    };
    two.open_now().unwrap();

    let mut coordinator = NativeLifecycleCoordinator::new();
    coordinator.register("one", Box::new(one)).unwrap();
    coordinator.register("two", Box::new(two)).unwrap();
    coordinator.start(false);

    let failures = coordinator
        .suspend_all()
        .expect_err("seeded failure must be reported loudly");
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].package, "one");
    assert!(failures[0].message.contains("seeded suspend failure"));
    // Even though `one` failed, `two` still ran on_suspend and released its reservation.
    assert_eq!(two_suspends.load(Ordering::SeqCst), 1);
    let handle = sqlite_dir
        .open(&storage.data_root().join("two"), 1)
        .expect("second package still dropped its reservation");
    sqlite_dir.close(handle).unwrap();
}
