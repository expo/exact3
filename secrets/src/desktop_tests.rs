use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

struct FakeOsBackend {
    platform: DesktopPlatform,
    probe: Mutex<OsStoreProbe>,
    values: Mutex<BTreeMap<String, String>>,
}

impl FakeOsBackend {
    fn new(platform: DesktopPlatform, probe: OsStoreProbe) -> Arc<Self> {
        Arc::new(Self {
            platform,
            probe: Mutex::new(probe),
            values: Mutex::new(BTreeMap::new()),
        })
    }
}

impl OsCredentialBackend for Arc<FakeOsBackend> {
    fn platform(&self) -> DesktopPlatform {
        self.platform
    }
    fn probe(&self) -> OsStoreProbe {
        self.probe.lock().unwrap().clone()
    }
    fn read_target(&self, target_name: &str) -> Result<Option<String>, SecretStoreError> {
        Ok(self.values.lock().unwrap().get(target_name).cloned())
    }
    fn write_target(&self, target_name: &str, value: Option<&str>) -> Result<(), SecretStoreError> {
        let mut map = self.values.lock().unwrap();
        match value {
            Some(v) => {
                map.insert(target_name.into(), v.into());
            }
            None => {
                map.remove(target_name);
            }
        }
        Ok(())
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "exact-desktop-secrets-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn seeded_locked_os_store_returns_unavailable_and_never_falls_back_to_file() {
    let tmp = TempDir::new();
    let os = FakeOsBackend::new(
        DesktopPlatform::LinuxSecretService,
        OsStoreProbe::Locked {
            reason: "keyring locked".into(),
        },
    );
    let store = DesktopSecretStore::new(
        SecretScope {
            app_id: "com.example.notes".into(),
            drive_scope: None,
            app_group: None,
        },
        os,
        Some(tmp.0.join("fb")),
    )
    .unwrap();

    // Locked store MUST refuse with typed Unavailable and write zero fallback files!
    let err = store
        .write_secret("token", Some("secret-value"))
        .unwrap_err();
    assert!(
        matches!(err, SecretStoreError::Unavailable { .. }),
        "{err:?}"
    );
    assert!(store.fallback_journal().unwrap().is_empty());
    assert!(!tmp.0.join("fb/secrets.slot0.json").exists());
    assert!(!tmp.0.join("fb/secrets.slot1.json").exists());
}

#[test]
fn linux_absent_secret_service_uses_journaled_0600_fallback_and_recovers_torn_slot() {
    let tmp = TempDir::new();
    let fb_dir = tmp.0.join("linux-fallback");
    let os = FakeOsBackend::new(DesktopPlatform::LinuxSecretService, OsStoreProbe::Absent);
    let store = DesktopSecretStore::new(
        SecretScope {
            app_id: "com.example.notes".into(),
            drive_scope: None,
            app_group: None,
        },
        os,
        Some(fb_dir.clone()),
    )
    .unwrap();

    store.write_secret("api_key", Some("v1")).unwrap();
    store.write_secret("api_key", Some("v2")).unwrap();
    assert_eq!(store.read_secret("api_key").unwrap().as_deref(), Some("v2"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(fb_dir.join("secrets.slot0.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Journal records fallback usage without logging the secret value.
    let journal = store.fallback_journal().unwrap();
    assert_eq!(journal.len(), 2);
    let raw_journal = fs::read_to_string(fb_dir.join("fallback.journal.jsonl")).unwrap();
    assert!(!raw_journal.contains("v1"));
    assert!(!raw_journal.contains("v2"));

    // Seed torn write on latest slot (seq=2 -> slot0): recovers cleanly from intact slot1 (v1)!
    fs::write(fb_dir.join("secrets.slot0.json"), b"{torn-json").unwrap();
    assert_eq!(store.read_secret("api_key").unwrap().as_deref(), Some("v1"));
}

#[test]
fn drive_scoping_and_app_group_sharing_isolate_secrets_cleanly() {
    let shared = FakeOsBackend::new(
        DesktopPlatform::WindowsCredentialManager,
        OsStoreProbe::Available,
    );
    let drive_a = DesktopSecretStore::new(
        SecretScope {
            app_id: "com.example.app".into(),
            drive_scope: Some("drive-1".into()),
            app_group: None,
        },
        shared.clone(),
        None,
    )
    .unwrap();
    let drive_b = DesktopSecretStore::new(
        SecretScope {
            app_id: "com.example.app".into(),
            drive_scope: Some("drive-2".into()),
            app_group: None,
        },
        shared.clone(),
        None,
    )
    .unwrap();

    // Backend trait integration check.
    Backend::write(&drive_a, "oauth", Some("tok-a")).unwrap();
    assert_eq!(
        Backend::read(&drive_a, "oauth").unwrap().as_deref(),
        Some("tok-a")
    );
    // Fresh drive sees none of drive A's module secrets (E13).
    assert_eq!(Backend::read(&drive_b, "oauth").unwrap(), None);

    // App Group sharing lets main app and extension read the same group-scoped secret.
    let ext = DesktopSecretStore::new(
        SecretScope {
            app_id: "com.example.app".into(),
            drive_scope: None,
            app_group: Some("group.com.example.shared".into()),
        },
        shared,
        None,
    )
    .unwrap();
    ext.write_secret("session", Some("shared-tok")).unwrap();
    assert_eq!(
        ext.read_secret("session").unwrap().as_deref(),
        Some("shared-tok")
    );
}

#[cfg(unix)]
#[test]
fn seeded_symlink_fallback_target_is_refused() {
    let tmp = TempDir::new();
    let real_target = tmp.0.join("outside.txt");
    fs::write(&real_target, b"outside").unwrap();
    let fb_dir = tmp.0.join("fb");
    fs::create_dir_all(&fb_dir).unwrap();
    std::os::unix::fs::symlink(&real_target, fb_dir.join("secrets.slot1.json")).unwrap();

    let fb = JournaledFileFallback::open(fb_dir).unwrap();
    let err = fb.write("k", Some("v")).unwrap_err();
    assert!(
        matches!(err, SecretStoreError::SymlinkRefused { .. }),
        "{err:?}"
    );
}
