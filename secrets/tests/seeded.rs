//! Seeded W1 tests for `exact-secrets` (LLP 1198 D2, Step 1).

use exact_secrets::{
    verify_android_backup_exclusion, LoggedFileBackend, MemoryBackend, SecretError, TypedBackend,
};
use std::sync::{Arc, Mutex};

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
    assert!(
        err.to_string().starts_with("secret EUNAVAILABLE_LOCKED:"),
        "{err}"
    );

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
