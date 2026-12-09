//! Seeded W1 tests for `exact-secrets` (LLP 1198 D2, Step 1).

#[cfg(feature = "broker")]
use exact_data::secrets::{Backend, Namespace};
#[cfg(feature = "broker")]
use exact_data_seam::SharedSecrets;
use exact_secrets::{
    verify_android_backup_exclusion, LoggedFileBackend, MemoryBackend, SecretError, TypedBackend,
};
#[cfg(feature = "broker")]
use exact_secrets::{SessionSecretBroker, MAX_LEASES_PER_SESSION};
#[cfg(feature = "broker")]
use std::sync::Condvar;
use std::sync::{Arc, Mutex};
#[cfg(feature = "broker")]
use std::time::Duration;

#[cfg(feature = "broker")]
fn acquire_sync(
    broker: &SessionSecretBroker,
    name: &str,
) -> Result<Arc<dyn exact_data_seam::SecretLease>, String> {
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let sig_c = Arc::clone(&signal);
    let mut wait = broker.acquire(
        name,
        Arc::new(move || {
            let (lock, cv) = &*sig_c;
            *lock.lock().unwrap() = true;
            cv.notify_one();
        }),
    );
    let (lock, cv) = &*signal;
    let mut ready = lock.lock().unwrap();
    while !*ready {
        let (g, res) = cv.wait_timeout(ready, Duration::from_secs(2)).unwrap();
        assert!(!res.timed_out(), "lease wait timed out");
        ready = g;
    }
    wait.take().expect("wake delivered result")
}

/// W1 (targeting `data/src/secrets.rs:432–585` global `BROKER`): exhausting all 256 leases in
/// Session A refuses the 257th lease in Session A without refusing or starving Session B.
#[cfg(feature = "broker")]
#[test]
fn seeded_two_sessions_have_isolated_secret_lease_brokers() {
    let backend_a = Arc::new(MemoryBackend::new());
    let backend_b = Arc::new(MemoryBackend::new());
    let broker_a = SessionSecretBroker::new(Namespace::memory(), backend_a);
    let broker_b = SessionSecretBroker::new(Namespace::memory(), backend_b);

    let mut held_a = Vec::with_capacity(MAX_LEASES_PER_SESSION);
    for i in 0..MAX_LEASES_PER_SESSION {
        held_a.push(acquire_sync(&broker_a, &format!("tok.{i}")).unwrap());
    }
    // Session A's 257th lease is refused immediately.
    let overflow = acquire_sync(&broker_a, "tok.overflow");
    assert!(
        matches!(overflow, Err(ref m) if m.contains("too many shared secret transactions")),
        "expected cap refusal in Session A"
    );

    // Session B acquires, writes, reads, and finishes immediately without refusal or starvation!
    let lease_b = acquire_sync(&broker_b, "session.b").unwrap();
    lease_b.write(Some("secret-b")).unwrap();
    assert_eq!(lease_b.read().unwrap().as_deref(), Some("secret-b"));
    lease_b.finish().unwrap();
    drop(held_a);
}

/// W1: `UnavailableBeforeFirstUnlock` is typed and never conflated with absent (`Ok(None)`).
#[test]
fn seeded_unavailable_before_first_unlock_is_distinct_from_not_found() {
    let backend = MemoryBackend::new();
    assert_eq!(backend.read_typed("token").unwrap(), None);
    backend.write_typed("token", Some("abc")).unwrap();
    assert_eq!(backend.read_typed("token").unwrap().as_deref(), Some("abc"));

    backend.set_locked(true);
    let err = backend.read_typed("token").unwrap_err();
    assert!(matches!(err, SecretError::UnavailableBeforeFirstUnlock(_)));
    #[cfg(feature = "broker")]
    {
        // Through `exact_data::secrets::Backend`, locked state stays a distinguishable error string.
        let dyn_backend: &dyn Backend = &backend;
        let err_str = dyn_backend.read("token").unwrap_err();
        assert!(
            err_str.starts_with("secret EUNAVAILABLE_LOCKED:"),
            "{err_str}"
        );
    }

    // Invalid names are rejected with InvalidName, never conflated with NotFound.
    backend.set_locked(false);
    assert!(matches!(
        backend.read_typed("../escape"),
        Err(SecretError::InvalidName(_))
    ));
}

/// W1: Android backup configuration omitting secret exclusion is refused.
#[test]
fn seeded_android_backup_config_must_exclude_secrets() {
    let bad_xml = r#"<full-backup-content><include domain="file" path="."/></full-backup-content>"#;
    assert!(verify_android_backup_exclusion(bad_xml).is_err());

    let good_xml = r#"<full-backup-content><exclude domain="file" path="exact_secrets"/></full-backup-content>"#;
    assert!(verify_android_backup_exclusion(good_xml).is_ok());
}

/// W1: Linux fallback `0600` file backend logs its fallback explicitly and rejects symlinks.
#[test]
fn seeded_logged_file_backend_enforces_0600_and_logs_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let store_dir = dir.path().join("secrets");
    let journal = Arc::new(Mutex::new(Vec::new()));
    let backend = LoggedFileBackend::new(&store_dir, Arc::clone(&journal));
    assert_eq!(journal.lock().unwrap().len(), 1);
    assert!(journal.lock().unwrap()[0].contains("falling back to 0600 files"));

    assert_eq!(backend.read_typed("api.token").unwrap(), None);
    backend.write_typed("api.token", Some("v1")).unwrap();
    assert_eq!(
        backend.read_typed("api.token").unwrap().as_deref(),
        Some("v1")
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(store_dir.join("api.token"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    backend.write_typed("api.token", None).unwrap();
    assert_eq!(backend.read_typed("api.token").unwrap(), None);
}
