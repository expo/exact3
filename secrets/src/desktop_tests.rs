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

    let latest = fb_dir.join("secrets.slot0.json");
    let slot: ChecksummedSlot = serde_json::from_slice(&fs::read(&latest).unwrap()).unwrap();
    assert_eq!(
        slot.sha256,
        "cb0e2e0c46078533a961adfb9fa04966eb3322fd2dc360a0b98148d7ed0496b4"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&latest).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Journal records fallback usage without logging the secret value.
    let journal = store.fallback_journal().unwrap();
    assert_eq!(journal.len(), 2);
    let raw_journal = fs::read_to_string(fb_dir.join("fallback.journal.jsonl")).unwrap();
    assert!(!raw_journal.contains("v1"));
    assert!(!raw_journal.contains("v2"));

    // Seed torn write on latest slot (seq=2 -> slot0): recovers cleanly from intact slot1 (v1)!
    fs::write(latest, b"{torn-json").unwrap();
    assert_eq!(store.read_secret("api_key").unwrap().as_deref(), Some("v1"));
}

#[test]
fn drive_scoping_and_app_group_sharing_isolate_secrets_cleanly() {
    let shared = FakeOsBackend::new(
        DesktopPlatform::WindowsCredentialManager,
        OsStoreProbe::Available,
    );
    let scoped = |drive: Option<&str>, group: Option<&str>| {
        DesktopSecretStore::new(
            SecretScope {
                app_id: "com.example.app".into(),
                drive_scope: drive.map(Into::into),
                app_group: group.map(Into::into),
            },
            shared.clone(),
            None,
        )
        .unwrap()
    };
    let drive_a = scoped(Some("drive-1"), None);
    let drive_b = scoped(Some("drive-2"), None);

    drive_a.write_secret("oauth", Some("tok-a")).unwrap();
    assert_eq!(
        drive_a.read_secret("oauth").unwrap().as_deref(),
        Some("tok-a")
    );
    // Fresh drive sees none of drive A's module secrets (E13).
    assert_eq!(drive_b.read_secret("oauth").unwrap(), None);

    // App Group sharing lets main app and extension read the same group-scoped secret.
    let ext = scoped(None, Some("group.com.example.shared"));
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

#[test]
fn canonical_target_name_prevents_delimiter_and_prefix_injection() {
    let bare = SecretScope {
        app_id: "app1".into(),
        drive_scope: None,
        app_group: None,
    };
    let with_drive = SecretScope {
        app_id: "app1".into(),
        drive_scope: Some("d1".into()),
        app_group: None,
    };
    let with_group = SecretScope {
        app_id: "app1".into(),
        drive_scope: None,
        app_group: Some("g1".into()),
    };
    let other_app = SecretScope {
        app_id: "app1/drive:d1".into(),
        drive_scope: None,
        app_group: None,
    };

    assert_ne!(
        bare.canonical_target_name("drive:d1/token").unwrap(),
        with_drive.canonical_target_name("token").unwrap()
    );
    assert_ne!(
        bare.canonical_target_name("group:g1/secret").unwrap(),
        with_group.canonical_target_name("secret").unwrap()
    );
    assert_ne!(
        other_app.canonical_target_name("token").unwrap(),
        with_drive.canonical_target_name("token").unwrap()
    );
    assert_ne!(
        bare.canonical_target_name("group:g1/drive:d1/token")
            .unwrap(),
        SecretScope {
            app_id: "app1".into(),
            drive_scope: Some("d1".into()),
            app_group: Some("g1".into()),
        }
        .canonical_target_name("token")
        .unwrap()
    );
    // Keys containing `/` (such as module-scoped `local/audio-fx:apiKey`) remain valid and isolated.
    assert!(with_drive
        .canonical_target_name("local/audio-fx:apiKey")
        .is_ok());
    // Control characters in scope fields are rejected.
    let bad_drive = SecretScope {
        app_id: "app1".into(),
        drive_scope: Some("d1\n".into()),
        app_group: None,
    };
    assert!(matches!(
        bad_drive.canonical_target_name("token"),
        Err(SecretStoreError::InvalidKey { .. })
    ));
}

#[cfg(unix)]
#[test]
fn journaled_fallback_hardens_modes_refuses_journal_symlink_and_locks_across_handles() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new();
    let fb_dir = tmp.0.join("fb");
    let fb1 = JournaledFileFallback::open(fb_dir.clone()).unwrap();
    let fb2 = JournaledFileFallback::open(fb_dir.clone()).unwrap();

    // Pre-existing permissive slot file gets tightened to 0600 via atomic temp+rename.
    fb1.write("k0", Some("v0")).unwrap();
    let slot0 = fb_dir.join("secrets.slot0.json");
    let slot1 = fb_dir.join("secrets.slot1.json");
    fs::set_permissions(&slot1, fs::Permissions::from_mode(0o644)).unwrap();

    fb1.write("k1", Some("v1")).unwrap();
    fb1.write("k2", Some("v2")).unwrap();
    let mode0 = fs::metadata(&slot0).unwrap().permissions().mode() & 0o777;
    let mode1 = fs::metadata(&slot1).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode0, 0o600);
    assert_eq!(mode1, 0o600);

    // Independent handles serialize cleanly via flock without losing updates or corrupting slots.
    std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            for i in 0..10 {
                fb1.write(&format!("a-{i}"), Some("va")).unwrap();
            }
        });
        let b = scope.spawn(|| {
            for i in 0..10 {
                fb2.write(&format!("b-{i}"), Some("vb")).unwrap();
            }
        });
        a.join().unwrap();
        b.join().unwrap();
    });
    for i in 0..10 {
        assert_eq!(fb1.read(&format!("a-{i}")).unwrap().as_deref(), Some("va"));
        assert_eq!(fb2.read(&format!("b-{i}")).unwrap().as_deref(), Some("vb"));
    }

    // Symlinked journal file is refused directly by openat(O_NOFOLLOW).
    let journal = fb_dir.join("fallback.journal.jsonl");
    let decoy = tmp.0.join("decoy.jsonl");
    fs::write(&decoy, b"").unwrap();
    fs::remove_file(&journal).unwrap();
    std::os::unix::fs::symlink(&decoy, &journal).unwrap();
    assert!(matches!(
        fb1.read_journal(),
        Err(SecretStoreError::SymlinkRefused { .. })
    ));
}
