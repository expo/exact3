//! The Keychain store over a Security double: only `errSecItemNotFound` is absent, a locked
//! Keychain is never signed out, a failed write keeps the prior value, items are scoped by app,
//! service and namespace, every handle for an app leases in one place, the lease excludes a
//! second handle at once whatever becomes of its file, a moved lease acts no more, and no
//! refusal names a value. The real Security framework is asked only where it cannot ask the
//! person.
use exact_apple_auth::{
    lease_directory, read_answer, refusal, Item, KeychainBackend, SecOps, DUPLICATE_ITEM,
    INTERACTION_NOT_ALLOWED, ITEM_NOT_FOUND, LEASE_FILE, LEASE_MARK, MISSING_ENTITLEMENT,
};
use exact_secrets::{CredentialLease, Flight, LeasedBackend, SecretError, TypedBackend};
use std::sync::atomic::Ordering;

mod support;
use support::Double;

const TOKEN: &str = "tok-7f3a-SECRET";
const STATUSES: [i32; 5] = [
    INTERACTION_NOT_ALLOWED,
    MISSING_ENTITLEMENT,
    DUPLICATE_ITEM,
    -50,
    -25293,
];

fn store(ops: &Double, dir: &std::path::Path) -> KeychainBackend<Double> {
    KeychainBackend::in_directory(ops.clone(), "com.exact.notebook", "exact.secrets", dir).unwrap()
}

type Map = fn(Result<Vec<u8>, i32>, &str) -> Result<Option<String>, SecretError>;

/// The read mapping's law: a value is read, only `errSecItemNotFound` is absent, and every other
/// status is a refusal of its kind, a locked Keychain `UnavailableBeforeFirstUnlock`.
fn read_mapping_holds(map: Map) -> Result<(), String> {
    let read = |copied| map(copied, "auth.access_token");
    if read(Ok(TOKEN.into())) != Ok(Some(TOKEN.into())) {
        return Err("a stored value is not read".into());
    }
    if read(Err(ITEM_NOT_FOUND)) != Ok(None) {
        return Err("errSecItemNotFound is not absent".into());
    }
    if !matches!(
        read(Err(INTERACTION_NOT_ALLOWED)),
        Err(SecretError::UnavailableBeforeFirstUnlock(_))
    ) {
        return Err("a Keychain locked before first unlock is not unavailable".into());
    }
    for status in STATUSES {
        if matches!(read(Err(status)), Ok(_)) {
            return Err(format!("OSStatus {status} reads as a value or as absent"));
        }
    }
    if !matches!(read(Ok(vec![0xff])), Err(SecretError::InvalidData(_))) {
        return Err("a value that is not UTF-8 is not refused".into());
    }
    Ok(())
}

#[test]
fn only_item_not_found_is_absent() {
    read_mapping_holds(read_answer).unwrap();
    assert!(matches!(
        refusal(MISSING_ENTITLEMENT, "read", "a"),
        SecretError::Unavailable(_)
    ));
    assert!(matches!(refusal(-50, "write", "a"), SecretError::Io(_)));
    assert_eq!(
        refusal(INTERACTION_NOT_ALLOWED, "read", "auth.slot.1").to_string(),
        "secret EUNAVAILABLE_LOCKED: keychain read auth.slot.1: OSStatus -25308"
    );
}

#[test]
fn seeded_a_locked_keychain_read_as_signed_out_is_refused() {
    fn signed_out(copied: Result<Vec<u8>, i32>, name: &str) -> Result<Option<String>, SecretError> {
        match copied {
            Err(INTERACTION_NOT_ALLOWED) => Ok(None),
            copied => read_answer(copied, name),
        }
    }
    let refused = read_mapping_holds(signed_out).unwrap_err();
    assert!(refused.contains("locked"), "{refused}");
}

#[test]
fn a_locked_keychain_keeps_its_value_and_never_reads_absent() {
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let keychain = store(&ops, dir.path());
    keychain.write_typed("auth.subject", Some("alice")).unwrap();
    ops.fail("copy", INTERACTION_NOT_ALLOWED);
    assert!(matches!(
        keychain.read_typed("auth.subject"),
        Err(SecretError::UnavailableBeforeFirstUnlock(_))
    ));
    let lease = keychain.try_lease().unwrap();
    lease.write_credential("auth.slot.1", Some(TOKEN)).unwrap();
    ops.fail("copy", INTERACTION_NOT_ALLOWED);
    assert!(matches!(
        lease.read_credential("auth.slot.1"),
        Err(SecretError::UnavailableBeforeFirstUnlock(_))
    ));
    assert_eq!(
        keychain.read_typed("auth.subject").unwrap().as_deref(),
        Some("alice")
    );
    assert_eq!(
        lease.read_credential("auth.slot.1").unwrap().as_deref(),
        Some(TOKEN)
    );
}

#[test]
fn values_round_trip_and_forgetting_an_absent_item_succeeds() {
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let keychain = store(&ops, dir.path());
    assert_eq!(keychain.read_typed("auth.subject").unwrap(), None);
    keychain.write_typed("auth.subject", Some("alice")).unwrap();
    keychain.write_typed("auth.subject", Some("bob")).unwrap();
    assert_eq!(
        keychain.read_typed("auth.subject").unwrap().as_deref(),
        Some("bob")
    );
    keychain.write_typed("auth.subject", None).unwrap();
    keychain.write_typed("auth.subject", None).unwrap();
    assert_eq!(keychain.read_typed("auth.subject").unwrap(), None);
    assert!(matches!(
        keychain.write_typed("Bad Name", Some("x")),
        Err(SecretError::InvalidName(_))
    ));
    assert!(matches!(
        keychain.read_typed(""),
        Err(SecretError::InvalidName(_))
    ));
    let calls = ops.calls.lock().unwrap().len();
    assert_eq!(calls, 8, "an invalid name never reaches the Keychain");
}

#[test]
fn a_failed_write_keeps_the_prior_value() {
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let keychain = store(&ops, dir.path());
    let lease = keychain.try_lease().unwrap();
    lease.write_credential("auth.slot.1", Some("old")).unwrap();
    for status in STATUSES.into_iter().filter(|s| *s != DUPLICATE_ITEM) {
        ops.fail("update", status);
        assert!(lease.write_credential("auth.slot.1", Some("new")).is_err());
        ops.fail("delete", status);
        assert!(lease.write_credential("auth.slot.1", None).is_err());
        assert_eq!(
            lease.read_credential("auth.slot.1").unwrap().as_deref(),
            Some("old")
        );
    }
    ops.fail("update", INTERACTION_NOT_ALLOWED);
    assert!(matches!(
        lease.write_credential("auth.slot.1", Some("new")),
        Err(SecretError::UnavailableBeforeFirstUnlock(_))
    ));
}

#[test]
fn an_item_another_handle_added_first_is_replaced() {
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let keychain = store(&ops, dir.path());
    // The first update finds nothing; another handle adds the item before this one does.
    ops.fail("update", ITEM_NOT_FOUND);
    ops.items.lock().unwrap().insert(
        (
            "com.exact.notebook/exact.secrets".into(),
            "auth.subject".into(),
        ),
        b"theirs".to_vec(),
    );
    keychain.write_typed("auth.subject", Some("ours")).unwrap();
    assert_eq!(*ops.calls.lock().unwrap(), ["update", "add", "update"]);
    assert_eq!(
        keychain.read_typed("auth.subject").unwrap().as_deref(),
        Some("ours")
    );
}

#[test]
fn items_are_scoped_by_app_service_and_namespace() {
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let notebook = store(&ops, dir.path());
    let open = |app, service| KeychainBackend::in_directory(ops.clone(), app, service, dir.path());
    let notes = open("com.exact.notes", "exact.secrets").unwrap();
    let other = open("com.exact.notebook", "other").unwrap();
    notebook.write_typed("auth.subject", Some("alice")).unwrap();
    notebook
        .try_lease()
        .unwrap()
        .write_credential("auth.subject", Some(TOKEN))
        .unwrap();
    assert_eq!(notes.read_typed("auth.subject").unwrap(), None);
    assert_eq!(other.read_typed("auth.subject").unwrap(), None);
    assert_eq!(
        notebook.read_typed("auth.subject").unwrap().as_deref(),
        Some("alice")
    );
    let mut services: Vec<_> = ops
        .items
        .lock()
        .unwrap()
        .keys()
        .map(|k| k.0.clone())
        .collect();
    services.dedup();
    assert_eq!(
        services,
        [
            "com.exact.notebook/exact.secrets",
            "com.exact.notebook/exact.secrets/credentials"
        ]
    );
    for app in ["", ".", "..", "../x", "a/b", ".hidden"] {
        assert!(open(app, "exact.secrets").is_err(), "{app}");
    }
    assert!(open("com.exact.notes", "Upper").is_err());
}

/// Handles for one app and service lease in the app's one support directory: the caller names
/// no directory, so two production handles cannot lease apart.
#[test]
fn every_handle_for_an_app_leases_in_its_one_support_directory() {
    let Some(home) = std::env::var_os("HOME") else {
        eprintln!("no HOME; nothing to derive the support directory from");
        return;
    };
    let ops = Double::default();
    let open = |app| KeychainBackend::for_app(ops.clone(), app, "exact.secrets");
    let (first, second) = (
        open("com.exact.notebook").unwrap(),
        open("com.exact.notebook").unwrap(),
    );
    assert_eq!(first.lease_path(), second.lease_path());
    assert_eq!(
        first.lease_path(),
        std::path::Path::new(&home).join(
            "Library/Application Support/com.exact.notebook/.com.exact.notebook.exact.secrets.lease"
        )
    );
    assert_ne!(
        open("com.exact.notes").unwrap().lease_path(),
        first.lease_path()
    );
    for app in ["", "..", "../com.exact.notebook", "a/b"] {
        assert!(open(app).is_err(), "{app}");
    }
}

#[test]
fn the_lease_excludes_another_handle_at_once_and_frees_on_drop() {
    use std::os::unix::fs::PermissionsExt;
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let (first, second) = (store(&ops, dir.path()), store(&ops, dir.path()));
    let held = first.try_lease().unwrap();
    let started = std::time::Instant::now();
    assert!(matches!(second.try_lease().err(), Some(SecretError::Busy)));
    assert!(matches!(first.try_lease().err(), Some(SecretError::Busy)));
    assert!(started.elapsed() < std::time::Duration::from_millis(500));
    let lease = dir
        .path()
        .join(lease_directory("com.exact.notebook", "exact.secrets"));
    let mode = |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode(&lease) & 0o777, 0o700);
    assert_eq!(mode(&lease.join(LEASE_FILE)) & 0o777, 0o600);
    drop(held);
    let lease = second.lease().unwrap();
    lease.confirm_durability().unwrap();
}

#[test]
fn the_lease_directory_is_the_namespace_s() {
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let open = |app, service| {
        KeychainBackend::in_directory(ops.clone(), app, service, dir.path()).unwrap()
    };
    let held = open("com.exact.notebook", "exact.secrets");
    let _lease = held.try_lease().unwrap();
    let same = open("com.exact.notebook", "exact.secrets");
    assert!(matches!(same.try_lease().err(), Some(SecretError::Busy)));
    // Another app or service is another namespace, with its own records and its own lease.
    open("com.exact.notes", "exact.secrets")
        .try_lease()
        .unwrap();
    open("com.exact.notebook", "other").try_lease().unwrap();
    assert_eq!(
        lease_directory("com.exact.notebook", "exact.secrets"),
        ".com.exact.notebook.exact.secrets.lease"
    );
    assert_eq!(
        same.lease_path(),
        dir.path()
            .join(lease_directory("com.exact.notebook", "exact.secrets"))
    );
}

/// The lock is on the namespace's directory, so a lease file unlinked or replaced while held
/// frees nothing: a second handle stays `Busy` until the first lease drops, and the first goes
/// on writing.
#[test]
fn a_second_handle_waits_while_the_lease_file_is_unlinked_or_replaced() {
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let file = dir
        .path()
        .join(lease_directory("com.exact.notebook", "exact.secrets"))
        .join(LEASE_FILE);
    let (first, second) = (store(&ops, dir.path()), store(&ops, dir.path()));
    let replace = || {
        let staged = dir.path().join("staged");
        std::fs::write(&staged, b"").unwrap();
        std::fs::rename(&staged, &file).unwrap();
    };
    let unlink = || std::fs::remove_file(&file).unwrap();
    for change in [&replace as &dyn Fn(), &unlink] {
        let held = first.try_lease().unwrap();
        change();
        assert!(matches!(second.try_lease().err(), Some(SecretError::Busy)));
        assert!(matches!(first.try_lease().err(), Some(SecretError::Busy)));
        held.write_credential("auth.slot.1", Some("first")).unwrap();
        drop(held);
        let next = second.try_lease().unwrap();
        next.write_credential("auth.slot.1", Some("second"))
            .unwrap();
        assert!(file.is_file(), "a lease keeps its file in the directory");
    }
}

/// The fence's law: once the directory `held` locked is moved, by `replace`, `held` reads and
/// writes nothing and never asks its permit, while a lease on the directory now at the path
/// writes; so two leases never act at once.
fn a_replaced_lease_is_fenced(
    held: &dyn CredentialLease,
    replace: impl FnOnce(),
    next: impl FnOnce() -> Result<(), SecretError>,
) -> Result<(), String> {
    held.write_credential("auth.slot.1", Some("held")).unwrap();
    replace();
    if held.read_credential("auth.slot.1").is_ok() {
        return Err("a replaced lease still reads".into());
    }
    if held.write_credential("auth.slot.1", Some("stale")).is_ok() {
        return Err("a replaced lease still writes".into());
    }
    let mut asked = false;
    let fenced = held.write_credential_if("auth.slot.1", None, &mut || {
        asked = true;
        true
    });
    if fenced.is_ok() || asked {
        return Err("a replaced lease still forgets".into());
    }
    next().map_err(|e| format!("the lease on the new directory does not write: {e}"))
}

/// The permit's law: a lease whose directory is moved while it asks its permit, by `replace`,
/// writes nothing after the permit, so the value it held stays.
fn a_lease_moved_during_its_permit_writes_nothing(
    held: &dyn CredentialLease,
    ops: &Double,
    replace: impl FnOnce(),
) -> Result<(), String> {
    held.write_credential("auth.slot.1", Some("held")).unwrap();
    let mut replace = Some(replace);
    let written = held.write_credential_if("auth.slot.1", Some("stale"), &mut || {
        replace.take().map(|replace| replace());
        true
    });
    let values: Vec<_> = ops.items.lock().unwrap().values().cloned().collect();
    if written.is_ok() || values.iter().any(|v| v == b"stale") {
        return Err("a lease moved during its permit still writes".into());
    }
    Ok(())
}

#[test]
fn a_lease_whose_directory_is_moved_or_removed_ends() {
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let path = dir
        .path()
        .join(lease_directory("com.exact.notebook", "exact.secrets"));
    let (first, second) = (store(&ops, dir.path()), store(&ops, dir.path()));
    let moved = std::cell::Cell::new(0);
    let relocate = || {
        moved.set(moved.get() + 1);
        std::fs::rename(&path, dir.path().join(format!("moved-{}", moved.get()))).unwrap();
    };
    let remove = || {
        std::fs::remove_file(path.join(LEASE_FILE)).unwrap();
        std::fs::remove_dir(&path).unwrap();
    };
    for change in [&relocate as &dyn Fn(), &remove] {
        let held = first.try_lease().unwrap();
        a_replaced_lease_is_fenced(&held, change, || {
            let next = second.try_lease()?;
            next.write_credential("auth.slot.1", Some("next"))?;
            assert!(matches!(first.try_lease().err(), Some(SecretError::Busy)));
            Ok(())
        })
        .unwrap();
        let value = ops
            .items
            .lock()
            .unwrap()
            .get(&(
                "com.exact.notebook/exact.secrets/credentials".into(),
                "auth.slot.1".into(),
            ))
            .cloned();
        assert_eq!(value.as_deref(), Some(&b"next"[..]));
    }
    for change in [&relocate as &dyn Fn(), &remove] {
        let held = first.try_lease().unwrap();
        a_lease_moved_during_its_permit_writes_nothing(&held, &ops, change).unwrap();
    }
}

/// If the lease directory moves between `update` (`ITEM_NOT_FOUND`) and `add`, or between `add`
/// (`DUPLICATE_ITEM`) and the retry `update`, the stale lease refuses the next Keychain step so it
/// never overwrites a credential committed under the new lease.
#[test]
fn a_lease_moved_between_keychain_write_steps_does_not_overwrite() {
    use exact_apple_auth::DUPLICATE_ITEM;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex};
    #[derive(Clone)]
    struct Hooked {
        inner: Double,
        add_calls: Arc<AtomicUsize>,
        on_missing_update: Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>,
        on_duplicate_add: Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>,
    }
    impl SecOps for Hooked {
        fn copy(&self, item: Item) -> Result<Vec<u8>, i32> {
            self.inner.copy(item)
        }
        fn add(&self, item: Item, data: &[u8]) -> Result<(), i32> {
            self.add_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(hook) = self.on_duplicate_add.lock().unwrap().take() {
                hook();
                return Err(DUPLICATE_ITEM);
            }
            self.inner.add(item, data)
        }
        fn update(&self, item: Item, data: &[u8]) -> Result<(), i32> {
            let res = self.inner.update(item, data);
            if res == Err(ITEM_NOT_FOUND) {
                if let Some(hook) = self.on_missing_update.lock().unwrap().take() {
                    hook();
                }
            }
            res
        }
        fn delete(&self, item: Item) -> Result<(), i32> {
            self.inner.delete(item)
        }
    }

    // Case 1: lease directory moves after `update` returns ITEM_NOT_FOUND, before `add`.
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let hooked = Hooked {
        inner: ops.clone(),
        add_calls: Arc::new(AtomicUsize::new(0)),
        on_missing_update: Arc::new(Mutex::new(None)),
        on_duplicate_add: Arc::new(Mutex::new(None)),
    };
    let first = KeychainBackend::in_directory(
        hooked.clone(),
        "com.exact.notebook",
        "exact.secrets",
        dir.path(),
    )
    .unwrap();
    let second = store(&ops, dir.path());
    let held = first.try_lease().unwrap();
    let lease_path = first.lease_path().to_path_buf();
    let moved_path = dir.path().join("moved-after-update");
    let ops_for_second = ops.clone();
    let root = dir.path().to_path_buf();
    *hooked.on_missing_update.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&lease_path, &moved_path).unwrap();
        let next = store(&ops_for_second, &root);
        next.try_lease()
            .unwrap()
            .write_credential("auth.slot.1", Some("next-1"))
            .unwrap();
    }));
    let stale = {
        hooked.add_calls.store(0, Ordering::SeqCst);
        held.write_credential_if("auth.slot.1", Some("stale-1"), &mut || true)
    };
    assert!(stale.is_err(), "stale lease wrote after missing update");
    assert_eq!(
        hooked.add_calls.load(Ordering::SeqCst),
        0,
        "stale lease must not call add after lease directory moved"
    );
    assert_eq!(
        second
            .try_lease()
            .unwrap()
            .read_credential("auth.slot.1")
            .unwrap()
            .as_deref(),
        Some("next-1")
    );

    // Case 2: lease directory moves on DUPLICATE_ITEM before the retry `update`.
    let (ops2, dir2) = (Double::default(), tempfile::tempdir().unwrap());
    let hooked2 = Hooked {
        inner: ops2.clone(),
        add_calls: Arc::new(AtomicUsize::new(0)),
        on_missing_update: Arc::new(Mutex::new(None)),
        on_duplicate_add: Arc::new(Mutex::new(None)),
    };
    let first2 = KeychainBackend::in_directory(
        hooked2.clone(),
        "com.exact.notebook",
        "exact.secrets",
        dir2.path(),
    )
    .unwrap();
    let second2 = store(&ops2, dir2.path());
    let held2 = first2.try_lease().unwrap();
    let lease_path2 = first2.lease_path().to_path_buf();
    let moved_path2 = dir2.path().join("moved-after-dup");
    let ops2_for_second = ops2.clone();
    let root2 = dir2.path().to_path_buf();
    *hooked2.on_duplicate_add.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&lease_path2, &moved_path2).unwrap();
        let next = store(&ops2_for_second, &root2);
        next.try_lease()
            .unwrap()
            .write_credential("auth.slot.2", Some("next-2"))
            .unwrap();
    }));
    let stale2 = held2.write_credential_if("auth.slot.2", Some("stale-2"), &mut || true);
    assert!(stale2.is_err(), "stale lease overwrote on duplicate retry");
    assert_eq!(
        second2
            .try_lease()
            .unwrap()
            .read_credential("auth.slot.2")
            .unwrap()
            .as_deref(),
        Some("next-2")
    );
}

/// A lease that writes the Keychain whatever became of its directory, or that looks only before
/// its permit.
struct Unfenced {
    ops: Double,
    checks_first: bool,
}

impl CredentialLease for Unfenced {
    fn read_credential(&self, _: &str) -> Result<Option<String>, SecretError> {
        Ok(None)
    }
    fn write_credential(&self, _: &str, value: Option<&str>) -> Result<(), SecretError> {
        let key = ("svc".to_owned(), "auth.slot.1".to_owned());
        let value = value.unwrap_or_default().as_bytes().to_vec();
        self.ops.items.lock().unwrap().insert(key, value);
        Ok(())
    }
    fn write_credential_if(
        &self,
        name: &str,
        value: Option<&str>,
        permit: &mut dyn FnMut() -> bool,
    ) -> Result<bool, SecretError> {
        if self.checks_first && !permit() {
            return Ok(false);
        }
        self.write_credential(name, value).map(|()| true)
    }
    fn confirm_durability(&self) -> Result<(), SecretError> {
        Ok(())
    }
}

#[test]
fn seeded_a_lease_that_outlives_its_directory_is_caught() {
    let ops = Double::default();
    let unfenced = Unfenced {
        ops: ops.clone(),
        checks_first: false,
    };
    let refused = a_replaced_lease_is_fenced(&unfenced, || {}, || Ok(()));
    assert!(refused.unwrap_err().contains("still reads"));
    // A lease that checks only before its permit writes after losing its directory in it.
    let before_only = Unfenced {
        ops: ops.clone(),
        checks_first: true,
    };
    let refused = a_lease_moved_during_its_permit_writes_nothing(&before_only, &ops, || {});
    assert!(refused.unwrap_err().contains("during its permit"));
}

type TakeFlight<'a> = &'a dyn Fn(&str) -> Result<Flight, SecretError>;

/// The flight's law: a flight held through `first` answers `Busy` to `second` at once, another
/// name is free, and a dropped flight is taken again.
fn flights_exclude(first: TakeFlight, second: TakeFlight) -> Result<(), String> {
    let held = first("auth.flight.a").map_err(|e| format!("a free flight is refused: {e}"))?;
    if !matches!(second("auth.flight.a"), Err(SecretError::Busy)) {
        return Err("a second handle takes a held flight".into());
    }
    if let Err(e) = second("auth.flight.b") {
        return Err(format!("another flight waits on a held one: {e}"));
    }
    drop(held);
    second("auth.flight.a")
        .map(drop)
        .map_err(|e| format!("a dropped flight is not taken again: {e}"))
}

#[test]
fn a_flight_excludes_another_handle_at_once_and_stands_apart_from_the_lease() {
    use std::os::unix::fs::PermissionsExt;
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let (first, second) = (store(&ops, dir.path()), store(&ops, dir.path()));
    flights_exclude(&|name| first.try_flight(name), &|name| {
        second.try_flight(name)
    })
    .unwrap();
    // Neither the lease nor a flight waits for the other.
    let lease = first.try_lease().unwrap();
    let flight = second.try_flight("auth.flight.a").unwrap();
    drop(lease);
    let lease = second.try_lease().unwrap();
    assert!(matches!(
        first.try_flight("auth.flight.a").err(),
        Some(SecretError::Busy)
    ));
    drop((lease, flight));
    let file = first.flight_path("auth.flight.a");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // Moving the lease directory while a flight is held must not let a second handle take it.
    let held = first.try_flight("auth.flight.a").unwrap();
    std::fs::rename(first.lease_path(), dir.path().join("moved-lease-dir")).unwrap();
    assert!(matches!(
        second.try_flight("auth.flight.a").err(),
        Some(SecretError::Busy)
    ));
    drop(held);
    drop(second.try_flight("auth.flight.a").unwrap());
    assert!(matches!(
        first.try_flight("Bad/Name").err(),
        Some(SecretError::InvalidName(_))
    ));
    // Another app's flight of the same name is its own.
    let notes = KeychainBackend::in_directory(ops, "com.exact.notes", "exact.secrets", dir.path());
    let _held = first.try_flight("auth.flight.a").unwrap();
    notes.unwrap().try_flight("auth.flight.a").unwrap();
}

#[test]
fn seeded_a_flight_granted_to_every_handle_is_caught() {
    let granted: TakeFlight = &|_| Ok(Flight::new(()));
    let refused = flights_exclude(granted, granted).unwrap_err();
    assert!(refused.contains("takes a held flight"), "{refused}");
}

/// Before first unlock the lease opens, its files kept readable then, and the Keychain itself
/// answers: a record that exists is `UnavailableBeforeFirstUnlock`, never absent, and a record
/// that does not exist reads absent, as a real Keychain may answer.
#[test]
fn before_first_unlock_the_lease_opens_and_a_stored_record_answers_locked() {
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let keychain = store(&ops, dir.path());
    keychain
        .try_lease()
        .unwrap()
        .write_credential("auth.slot.1", Some(TOKEN))
        .unwrap();
    ops.locked.store(true, Ordering::SeqCst);
    let lease = keychain.try_lease().unwrap();
    assert!(matches!(
        lease.read_credential("auth.slot.1"),
        Err(SecretError::UnavailableBeforeFirstUnlock(_))
    ));
    assert_eq!(lease.read_credential("auth.slot.2").unwrap(), None);
    assert!(matches!(
        lease.write_credential("auth.slot.1", Some("new")),
        Err(SecretError::UnavailableBeforeFirstUnlock(_))
    ));
    ops.locked.store(false, Ordering::SeqCst);
    assert_eq!(
        lease.read_credential("auth.slot.1").unwrap().as_deref(),
        Some(TOKEN)
    );
}

/// The lease asks for data protection class D on its directory and file; a volume without
/// classes refuses the request as unsupported, which keeps the lease, and any other refusal
/// fails it. (A Mac volume reads every file back as class C, so the class itself shows only on
/// a device.)
#[cfg(unix)]
#[test]
fn the_lease_asks_to_be_readable_before_first_unlock() {
    use exact_apple_auth::keep_readable_with;
    use std::os::fd::AsRawFd;
    let file = tempfile::tempfile().unwrap();
    let mut asked = None;
    keep_readable_with(&file, |fd, command, class| {
        asked = Some((fd, command, class));
        0
    })
    .unwrap();
    assert_eq!(asked, Some((file.as_raw_fd(), 64, 4)));
    // A failing call leaves its errno: an unknown command's EINVAL, a closed descriptor's EBADF.
    // SAFETY: `fcntl` with these arguments only fails.
    let unsupported = keep_readable_with(&file, |fd, _, _| unsafe { libc::fcntl(fd, 9999) });
    assert!(unsupported.is_ok(), "{unsupported:?}");
    let failed = keep_readable_with(&file, |_, _, _| unsafe { libc::fcntl(-1, libc::F_GETFD) });
    assert_eq!(failed.unwrap_err().raw_os_error(), Some(libc::EBADF));
    #[cfg(target_vendor = "apple")]
    {
        let dir = tempfile::tempdir().unwrap();
        let keychain = store(&Double::default(), dir.path());
        drop(keychain.try_lease().unwrap());
        assert!(keychain.lease_path().join(LEASE_FILE).is_file());
    }
}

/// When data protection still refuses the lease (its directory taken by a stricter class), the
/// store's own mark, a record that exists once a lease was held, says whether the device is
/// before first unlock: then the refusal is `UnavailableBeforeFirstUnlock`; with no mark, or once
/// unlocked, it is an ordinary failure. A directory the process may not enter stands in for the
/// device.
#[cfg(unix)]
#[test]
fn a_lease_refused_before_first_unlock_is_locked() {
    use std::os::unix::fs::PermissionsExt;
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let refusing = dir.path().join("support");
    let keychain = store(&ops, &refusing);
    drop(keychain.try_lease().unwrap());
    let marked = ops
        .items
        .lock()
        .unwrap()
        .keys()
        .any(|(_, name)| name == LEASE_MARK);
    assert!(marked, "a held lease leaves its mark");
    let unmarked =
        KeychainBackend::in_directory(ops.clone(), "com.exact.notes", "exact.secrets", &refusing)
            .unwrap();
    std::fs::set_permissions(&refusing, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::create(refusing.join("probe")).is_ok() {
        eprintln!("this process ignores permissions; nothing refuses the lease");
        return;
    }
    ops.locked.store(true, Ordering::SeqCst);
    let locked = keychain.try_lease().err();
    let guessed = unmarked.try_lease().err();
    ops.locked.store(false, Ordering::SeqCst);
    let refused = keychain.lease().err();
    std::fs::set_permissions(&refusing, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        matches!(locked, Some(SecretError::UnavailableBeforeFirstUnlock(_))),
        "{locked:?}"
    );
    assert!(matches!(guessed, Some(SecretError::Io(_))), "{guessed:?}");
    assert!(matches!(refused, Some(SecretError::Io(_))), "{refused:?}");
}

/// Even if `lease.mark` was never created, a persisted `auth.session` record still identifies a
/// locked device before first unlock when the lease directory refuses entry.
#[cfg(unix)]
#[test]
fn a_persisted_session_without_a_mark_still_reports_locked_when_lease_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let refusing = dir.path().join("support");
    std::fs::create_dir_all(&refusing).unwrap();
    ops.items.lock().unwrap().insert(
        (
            "com.exact.notebook/exact.secrets/credentials".into(),
            "auth.session".into(),
        ),
        b"{\"v\":1}".to_vec(),
    );
    let keychain = store(&ops, &refusing);
    std::fs::set_permissions(&refusing, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::create(refusing.join("probe")).is_ok() {
        eprintln!("this process ignores permissions; nothing refuses the lease");
        return;
    }
    ops.locked.store(true, Ordering::SeqCst);
    let locked = keychain.try_lease().err();
    ops.locked.store(false, Ordering::SeqCst);
    let refused = keychain.try_lease().err();
    std::fs::set_permissions(&refusing, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        matches!(locked, Some(SecretError::UnavailableBeforeFirstUnlock(_))),
        "{locked:?}"
    );
    assert!(matches!(refused, Some(SecretError::Io(_))), "{refused:?}");
}

#[test]
fn a_refused_permit_writes_nothing() {
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let keychain = store(&ops, dir.path());
    let lease = keychain.try_lease().unwrap();
    let mut asked = 0;
    let written = lease
        .write_credential_if("auth.slot.1", Some(TOKEN), &mut || {
            asked += 1;
            false
        })
        .unwrap();
    assert!(!written && asked == 1);
    assert_eq!(lease.read_credential("auth.slot.1").unwrap(), None);
    assert!(lease
        .write_credential_if("auth.slot.1", Some(TOKEN), &mut || true)
        .unwrap());
    assert_eq!(
        lease.read_credential("auth.slot.1").unwrap().as_deref(),
        Some(TOKEN)
    );
}

/// Every refusal of a write of [`TOKEN`], printed and debugged, and the store's own `Debug`.
fn printed_refusals(store: &dyn TypedBackend, ops: &Double) -> Vec<String> {
    let mut printed = Vec::new();
    for status in STATUSES {
        for op in ["update", "add"] {
            if op == "add" {
                ops.fail("update", ITEM_NOT_FOUND);
            }
            ops.fail(op, status);
            if let Err(e) = store.write_typed("auth.access_token", Some(TOKEN)) {
                printed.extend([e.to_string(), format!("{e:?}")]);
            }
            ops.fail.lock().unwrap().clear();
        }
    }
    printed
}

fn leaks(printed: &[String]) -> bool {
    printed.iter().any(|text| text.contains(TOKEN))
}

#[test]
fn no_refusal_names_the_value() {
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let keychain = store(&ops, dir.path());
    let mut printed = printed_refusals(&keychain, &ops);
    assert_eq!(printed.len(), 4 * STATUSES.len());
    keychain
        .write_typed("auth.access_token", Some(TOKEN))
        .unwrap();
    printed.push(format!("{keychain:?}"));
    assert!(!leaks(&printed), "{printed:?}");
}

#[test]
fn seeded_b_a_refusal_that_names_the_value_is_caught() {
    /// The store with a refusal that says what it was writing.
    struct Telling(KeychainBackend<Double>);
    impl TypedBackend for Telling {
        fn read_typed(&self, name: &str) -> Result<Option<String>, SecretError> {
            self.0.read_typed(name)
        }
        fn write_typed(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
            self.0
                .write_typed(name, value)
                .map_err(|e| SecretError::Io(format!("{e} writing {}", value.unwrap_or_default())))
        }
    }
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let telling = Telling(store(&ops, dir.path()));
    assert!(leaks(&printed_refusals(&telling, &ops)));
}

/// The real Keychain, asked only in ways that cannot prompt: every query names the data
/// protection Keychain, which an unsigned test process is refused, so the answer is the
/// entitlement refusal (or, entitled, absence), never `errSecParam` for a malformed query.
#[cfg(target_os = "macos")]
#[test]
fn the_real_keychain_takes_the_queries_and_refuses_without_asking() {
    use exact_apple_auth::Security;
    let service = format!("org.exact.apple-auth-check/{}", std::process::id());
    let item = Item {
        service: &service,
        account: "auth.probe",
    };
    let copied = Security.copy(item);
    assert!(
        matches!(copied, Err(MISSING_ENTITLEMENT | ITEM_NOT_FOUND)),
        "{copied:?}"
    );
    match Security.add(item, b"probe") {
        Err(MISSING_ENTITLEMENT) => {}
        Ok(()) => Security.delete(item).unwrap(),
        other => panic!("{other:?}"),
    }
    let dir = tempfile::tempdir().unwrap();
    let keychain =
        KeychainBackend::in_directory(Security, "org.exact.apple-auth-check", "probe", dir.path())
            .unwrap();
    assert!(matches!(
        keychain.read_typed("auth.probe"),
        Err(SecretError::Unavailable(_)) | Ok(None)
    ));
}
