use super::*;
#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
use exact_secrets::{LoggedFileBackend, OAuthFileStore, TypedBackend};
use serde_json::json;
#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
use std::fs;
#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
use std::sync::Mutex;

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
fn private_tempdir() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    use std::os::unix::fs::PermissionsExt;
    builder.permissions(std::fs::Permissions::from_mode(0o700));
    builder.tempdir().unwrap()
}

const ACCESS: &str = "auth.access";

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    LeaseTimeout,
    MetadataFlushed,
    MetadataDiscard,
    AccessRead,
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
struct Store<'a> {
    directory: PathBuf,
    file: OAuthFileStore,
    time: &'a AtomicU64,
    advance_at: Mutex<Option<Phase>>,
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
impl<'a> Store<'a> {
    fn new(root: &std::path::Path, time: &'a AtomicU64) -> Self {
        Self {
            directory: root.join(".oauth~"),
            file: LoggedFileBackend::new(root, Default::default())
                .oauth_store()
                .unwrap(),
            time,
            advance_at: Mutex::new(None),
        }
    }

    fn advance(&self, phase: Phase) -> bool {
        let mut pending = self.advance_at.lock().unwrap();
        if *pending != Some(phase) {
            return false;
        }
        *pending = None;
        self.time.fetch_add(2, Relaxed);
        true
    }

    fn records(&self) -> [Option<String>; 5] {
        let [a, r] = slot_keys(ACCESS, 0);
        let [b, s] = slot_keys(ACCESS, 1);
        let lease = self.file.lease().unwrap();
        [SESSION, &a, &r, &b, &s].map(|key| lease.read_credential(key).unwrap())
    }
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
impl TypedBackend for Store<'_> {
    fn read_typed(&self, name: &str) -> Result<Option<String>, SecretError> {
        self.file.read_typed(name)
    }

    fn write_typed(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        self.file.write_typed(name, value)
    }
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
impl LeasedBackend for Store<'_> {
    fn lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        let lease = self.file.lease().inspect_err(|error| {
            if *error == SecretError::Busy {
                self.advance(Phase::LeaseTimeout);
            }
        })?;
        Ok(Lease { store: self, lease })
    }

    fn try_lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        let lease = self.file.try_lease()?;
        Ok(Lease { store: self, lease })
    }

    fn try_flight(&self, name: &str) -> Result<exact_secrets::Flight, SecretError> {
        self.file.try_flight(name)
    }
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
struct Lease<'a, L> {
    store: &'a Store<'a>,
    lease: L,
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
impl<L: CredentialLease> CredentialLease for Lease<'_, L> {
    fn read_credential(&self, name: &str) -> Result<Option<String>, SecretError> {
        let result = self.lease.read_credential(name)?;
        if name.starts_with("auth.slot.") && result.is_some() {
            self.store.advance(Phase::AccessRead);
        }
        Ok(result)
    }

    fn write_credential(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        self.lease.write_credential(name, value)
    }

    fn write_credential_if(
        &self,
        name: &str,
        value: Option<&str>,
        permit: &mut dyn FnMut() -> bool,
    ) -> Result<bool, SecretError> {
        let stage = self.store.directory.join(".staging~");
        let held = stage.with_file_name(".held~");
        let block_discard = *self.store.advance_at.lock().unwrap() == Some(Phase::MetadataDiscard);
        let mut blocked = false;
        let result = self.lease.write_credential_if(name, value, &mut || {
            if name == SESSION
                && (self.store.advance(Phase::MetadataFlushed)
                    || self.store.advance(Phase::MetadataDiscard))
            {
                let raw = value.unwrap();
                assert_eq!(fs::read_to_string(&stage).unwrap(), raw);
                assert_ne!(
                    self.lease.read_credential(SESSION).unwrap().as_deref(),
                    Some(raw)
                );
            }
            let allowed = permit();
            if name == SESSION && block_discard {
                assert!(!allowed);
                fs::rename(&stage, &held).unwrap();
                fs::create_dir(&stage).unwrap();
                blocked = true;
            }
            allowed
        });
        if blocked {
            fs::remove_dir(&stage).unwrap();
            fs::rename(held, stage).unwrap();
            assert_eq!(result, Ok(false));
        }
        result
    }

    fn confirm_durability(&self) -> Result<(), SecretError> {
        self.lease.confirm_durability()
    }
}

struct Reply<'a> {
    time: &'a AtomicU64,
    delay: u64,
    lifetime: u64,
    subject: &'static str,
}

impl TokenTransport for Reply<'_> {
    fn exchange(&self, _: &Url, _: &str) -> Result<crate::TokenResponse, AuthError> {
        self.time.fetch_add(self.delay, Relaxed);
        crate::TokenResponse::from_json(
            &serde_json::to_vec(&json!({
                "access_token": "fixture-access", "refresh_token": "fixture-refresh",
                "token_type": "Bearer", "issuer": "https://issuer.test",
                "subject": self.subject, "expires_in": self.lifetime,
            }))
            .unwrap(),
        )
    }
}

struct AfterExchange<T, F>(T, F);

impl<T: TokenTransport, F: Fn()> TokenTransport for AfterExchange<T, F> {
    fn exchange(&self, endpoint: &Url, form: &str) -> Result<crate::TokenResponse, AuthError> {
        let response = self.0.exchange(endpoint, form)?;
        self.1();
        Ok(response)
    }
}

fn callback(pending: &PendingAuthRequest) -> String {
    format!(
        "fixture://login/callback?state={}&code=fixture-code",
        pending.state
    )
}

#[test]
fn expired_retained_callback_allows_a_fresh_sign_in() {
    let time = AtomicU64::new(100);
    let now = || Duration::from_secs(time.load(Relaxed));
    let store = exact_secrets::OAuthMemoryStore::new();
    let reply = Reply {
        time: &time,
        delay: 0,
        lifetime: 1,
        subject: "alice",
    };
    let first = std::cell::Cell::new(true);
    let reply = AfterExchange(reply, || {
        if first.replace(false) {
            store.set_locked(true);
        }
    });
    let mut live = AuthSessionController::new(settings(), &store, reply).unwrap();
    live.test_clock = Some(&now);
    let pending = live.begin_sign_in().unwrap();
    assert_eq!(
        live.complete_callback(pending.nonce_generation, &callback(&pending)),
        Err(AuthError::Locked)
    );
    store.set_locked(false);
    assert!(!live.cancel_sign_in(pending.nonce_generation));
    assert!(matches!(
        live.begin_sign_in(),
        Err(AuthError::SignInInProgress)
    ));
    assert!(store
        .lease()
        .unwrap()
        .read_credential(SESSION)
        .unwrap()
        .is_none());
    time.store(102, Relaxed);
    let fresh = live.begin_sign_in().unwrap();
    assert_ne!(fresh.state, pending.state);
    assert_eq!(
        live.complete_callback(pending.nonce_generation, &callback(&pending)),
        Err(AuthError::StaleSignIn)
    );
    assert!(
        live.complete_callback(fresh.nonce_generation, &callback(&fresh))
            .unwrap()
            .ok
    );
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn subsecond_expiry_survives_reload() {
    let time = AtomicU64::new(100_990);
    let now = || Duration::from_millis(time.load(Relaxed));
    let root = private_tempdir();
    let store = Store::new(root.path(), &time);
    let reply = Reply {
        time: &time,
        delay: 0,
        lifetime: 1,
        subject: "alice",
    };
    let mut live = AuthSessionController::new(settings(), &store, reply).unwrap();
    live.test_clock = Some(&now);
    let pending = live.begin_sign_in().unwrap();
    assert!(
        live.complete_callback(pending.nonce_generation, &callback(&pending))
            .unwrap()
            .ok
    );
    time.store(101_010, Relaxed);
    assert_eq!(
        live.read_secret_for_header(ACCESS).unwrap().as_deref(),
        Some("fixture-access")
    );

    let reopened_store = Store::new(root.path(), &time);
    let mut reopened =
        AuthSessionController::new(settings(), &reopened_store, super::Reply).unwrap();
    reopened.test_clock = Some(&now);
    assert_eq!(reopened.load_initial().unwrap(), live.snapshot());
    assert_eq!(
        reopened.read_secret_for_header(ACCESS).unwrap().as_deref(),
        Some("fixture-access")
    );
    time.store(101_989, Relaxed);
    assert!(reopened.read_secret_for_header(ACCESS).unwrap().is_some());
    time.store(101_990, Relaxed);
    assert_eq!(
        reopened.read_secret_for_header(ACCESS),
        Err(AuthError::ExpiredToken)
    );
    time.store(102_000, Relaxed);
    assert_eq!(
        live.read_secret_for_header(ACCESS),
        Err(AuthError::ExpiredToken)
    );
    assert_eq!(
        reopened.read_secret_for_header(ACCESS),
        Err(AuthError::ExpiredToken)
    );
}

#[test]
fn legacy_integer_deadline_keeps_its_access_tag_after_reload() {
    const METADATA: &str = r#"{"v":1,"access_secret":"auth.access","slot":0,"rev":1,"issuer":"https://issuer.test","subject":"alice","client_id":"fixture","expires_at":101,"refresh_hash":null}"#;
    const ACCESS_KEY: &str = "auth.slot.e0030a19e74580a6.0";
    const TAGGED_ACCESS: &str =
        "03ab30e86861688c28d0b95310457317ceabf7f2990a518c3675982c837cad35\nfixture-access";
    let time = AtomicU64::new(100);
    let now = || Duration::from_secs(time.load(Relaxed));
    let store = exact_secrets::OAuthMemoryStore::new();
    {
        let lease = store.lease().unwrap();
        lease.write_credential(SESSION, Some(METADATA)).unwrap();
        lease
            .write_credential(ACCESS_KEY, Some(TAGGED_ACCESS))
            .unwrap();
    }
    let mut reopened = AuthSessionController::new(settings(), &store, super::Reply).unwrap();
    reopened.test_clock = Some(&now);
    assert_eq!(reopened.load_initial().unwrap().subject, "alice");
    assert_eq!(reopened.snapshot().state, AccountState::SignedIn);
    assert_eq!(reopened.snapshot().generation, 1);
    assert_eq!(
        reopened.read_secret_for_header(ACCESS).unwrap().as_deref(),
        Some("fixture-access")
    );
    time.store(101, Relaxed);
    assert_eq!(
        reopened.read_secret_for_header(ACCESS),
        Err(AuthError::ExpiredToken)
    );
    let lease = store.lease().unwrap();
    assert_eq!(
        lease.read_credential(SESSION).unwrap().as_deref(),
        Some(METADATA)
    );
    assert_eq!(
        lease.read_credential(ACCESS_KEY).unwrap().as_deref(),
        Some(TAGGED_ACCESS)
    );
}

#[test]
fn seeded_out_of_range_wire_expiry_refuses_without_writing() {
    let store = OAuthMemoryStore::new();
    let time = AtomicU64::new(0);
    let mut live = AuthSessionController::new(
        settings(),
        &store,
        Reply {
            time: &time,
            delay: 0,
            lifetime: 18_446_744_074,
            subject: "alice",
        },
    )
    .unwrap();
    let now = || Duration::ZERO;
    live.test_clock = Some(&now);
    let pending = live.begin_sign_in().unwrap();
    assert_eq!(
        live.complete_callback(pending.nonce_generation, &callback(&pending)),
        Err(AuthError::InvalidTokenResponse)
    );
    let lease = store.lease().unwrap();
    for key in [
        SESSION.to_owned(),
        slot_keys(ACCESS, 0)[0].clone(),
        slot_keys(ACCESS, 0)[1].clone(),
    ] {
        assert_eq!(lease.read_credential(&key).unwrap(), None);
    }
}

#[test]
fn seeded_out_of_range_disk_expiry_is_corrupt() {
    let store = OAuthMemoryStore::new();
    let raw = r#"{"v":1,"access_secret":"auth.access","slot":0,"rev":1,"issuer":"https://issuer.test","subject":"alice","client_id":"fixture","expires_at":18446744074,"refresh_hash":null}"#;
    let [access, _] = slot_keys(ACCESS, 0);
    {
        let lease = store.lease().unwrap();
        lease.write_credential(SESSION, Some(raw)).unwrap();
        let tagged_access = format!("{}\nfixture-access", access_tag(raw, "fixture-access"));
        lease
            .write_credential(&access, Some(&tagged_access))
            .unwrap();
    }
    let mut reopened = AuthSessionController::new(settings(), &store, super::Reply).unwrap();
    assert_eq!(reopened.load_initial(), Err(AuthError::CorruptSession));
    assert_ne!(reopened.snapshot().state, AccountState::SignedIn);
    assert_eq!(
        store
            .lease()
            .unwrap()
            .read_credential(SESSION)
            .unwrap()
            .as_deref(),
        Some(raw)
    );
}

#[test]
fn seeded_replacement_identity_cannot_project_either_committed_credential() {
    struct Replacement(&'static str);
    impl TokenTransport for Replacement {
        fn exchange(&self, _: &Url, _: &str) -> Result<crate::TokenResponse, AuthError> {
            crate::TokenResponse::from_json(
                &serde_json::to_vec(&json!({
                    "access_token": "replacement-access", "refresh_token": "replacement-refresh",
                    "token_type": "Bearer", "issuer": "https://issuer.test", "subject": self.0,
                }))
                .unwrap(),
            )
        }
    }
    let time = AtomicU64::new(100);
    let store = OAuthMemoryStore::new();
    let mut live = AuthSessionController::new(
        settings(),
        &store,
        Reply {
            time: &time,
            delay: 0,
            lifetime: 100,
            subject: "alice",
        },
    )
    .unwrap();
    let pending = live.begin_sign_in().unwrap();
    assert!(
        live.complete_callback(pending.nonce_generation, &callback(&pending))
            .unwrap()
            .ok
    );
    let original = live.snapshot().clone();
    let records = || {
        let lease = store.lease().unwrap();
        let [access, refresh] = slot_keys(ACCESS, 0);
        let [next_access, next_refresh] = slot_keys(ACCESS, 1);
        [SESSION, &access, &refresh, &next_access, &next_refresh]
            .map(|key| lease.read_credential(key).unwrap())
    };
    let committed = records();
    for subject in ["prefix-fixture-access", "fixture-refresh"] {
        let mut replacement =
            AuthSessionController::new(settings(), &store, Replacement(subject)).unwrap();
        assert_eq!(replacement.load_initial().unwrap(), &original);
        let pending = replacement.begin_sign_in().unwrap();
        assert_eq!(
            replacement.complete_callback(pending.nonce_generation, &callback(&pending)),
            Err(AuthError::InvalidTokenResponse)
        );
        assert_eq!(replacement.snapshot(), &original);
        assert!(records() == committed);
        let next = replacement.begin_sign_in().unwrap();
        assert!(replacement.cancel_sign_in(next.nonce_generation));
    }
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn seeded_slow_exchange_counts_against_token_lifetime() {
    let root = private_tempdir();
    let time = AtomicU64::new(100);
    let now = || Duration::from_secs(time.load(Relaxed));
    let store = Store::new(root.path(), &time);
    let reply = Reply {
        time: &time,
        delay: 2,
        lifetime: 1,
        subject: "alice",
    };
    let mut live = AuthSessionController::new(settings(), &store, reply).unwrap();
    live.test_clock = Some(&now);
    let pending = live.begin_sign_in().unwrap();
    assert_eq!(
        live.complete_callback(pending.nonce_generation, &callback(&pending)),
        Err(AuthError::ExpiredToken)
    );
    assert_eq!(time.load(Relaxed), 102);
    assert_eq!(live.snapshot().state, AccountState::SignedOut);
    assert!(store.records().iter().all(Option::is_none));
    assert!(live.begin_sign_in().is_ok());
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn seeded_lease_timeout_discards_an_expired_callback() {
    expired_callback_after_timeout(true);
    expired_callback_after_timeout(false);
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
fn expired_callback_after_timeout(expires_during_wait: bool) {
    let root = private_tempdir();
    let time = AtomicU64::new(100);
    let now = || Duration::from_secs(time.load(Relaxed));
    let store = Store::new(root.path(), &time);
    let reply = Reply {
        time: &time,
        delay: 0,
        lifetime: 1,
        subject: "alice",
    };
    let blocker = store.file.clone();
    let held = std::cell::RefCell::new(None);
    let reply = AfterExchange(reply, || {
        held.replace(Some(blocker.lease().unwrap()));
    });
    let mut live = AuthSessionController::new(settings(), &store, reply).unwrap();
    live.test_clock = Some(&now);
    let pending = live.begin_sign_in().unwrap();
    if expires_during_wait {
        *store.advance_at.lock().unwrap() = Some(Phase::LeaseTimeout);
    }
    let url = callback(&pending);
    let mut refused = live.complete_callback(pending.nonce_generation, &url);
    if !expires_during_wait {
        assert_eq!(refused, Err(AuthError::StorageBusy));
        assert_eq!(live.load_initial(), Err(AuthError::StorageBusy));
        time.store(102, Relaxed);
        refused = live.complete_callback(pending.nonce_generation, &url);
    }
    drop(held.take());
    assert_eq!(time.load(Relaxed), 102);
    assert_eq!(refused, Err(AuthError::ExpiredToken));
    live.retry_unlock().unwrap();
    assert_eq!(live.snapshot().state, AccountState::SignedOut);
    assert!(store.records().iter().all(Option::is_none));
    assert!(live.begin_sign_in().is_ok());
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn seeded_expiry_during_metadata_staging_refuses_the_rename() {
    let root = private_tempdir();
    let time = AtomicU64::new(100);
    let now = || Duration::from_secs(time.load(Relaxed));
    let store = Store::new(root.path(), &time);
    let reply = Reply {
        time: &time,
        delay: 0,
        lifetime: 60,
        subject: "alice",
    };
    let mut live = AuthSessionController::new(settings(), &store, reply).unwrap();
    live.test_clock = Some(&now);
    let original = live.begin_sign_in().unwrap();
    live.complete_callback(original.nonce_generation, &callback(&original))
        .unwrap();
    let before = store.records();
    let previous = live.snapshot().clone();
    let access = live.read_secret_for_header(ACCESS).unwrap();
    live.transport.lifetime = 1;
    live.transport.subject = "bob";
    let pending = live.begin_sign_in().unwrap();
    *store.advance_at.lock().unwrap() = Some(Phase::MetadataFlushed);
    assert_eq!(
        live.complete_callback(pending.nonce_generation, &callback(&pending)),
        Err(AuthError::ExpiredToken)
    );
    assert_eq!(time.load(Relaxed), 102);
    assert!(!store.directory.join(".staging~").exists());
    assert!(store.records() == before);
    assert_eq!(live.snapshot(), &previous);
    assert!(live.read_secret_for_header(ACCESS).unwrap() == access);
    let mut reopened = AuthSessionController::new(settings(), &store, super::Reply).unwrap();
    assert_eq!(reopened.load_initial().unwrap(), &previous);
    assert!(live.begin_sign_in().is_ok());
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn seeded_first_sign_in_expiry_at_install_rolls_back_every_record() {
    first_sign_in_expiry_rolls_back(Phase::MetadataFlushed);
    first_sign_in_expiry_rolls_back(Phase::MetadataDiscard);
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
fn first_sign_in_expiry_rolls_back(phase: Phase) {
    let root = private_tempdir();
    let time = AtomicU64::new(100);
    let now = || Duration::from_secs(time.load(Relaxed));
    let store = Store::new(root.path(), &time);
    let reply = Reply {
        time: &time,
        delay: 0,
        lifetime: 1,
        subject: "alice",
    };
    let mut live = AuthSessionController::new(settings(), &store, reply).unwrap();
    live.test_clock = Some(&now);
    let previous = live.snapshot().clone();
    let pending = live.begin_sign_in().unwrap();
    *store.advance_at.lock().unwrap() = Some(phase);
    assert_eq!(
        live.complete_callback(pending.nonce_generation, &callback(&pending)),
        Err(AuthError::ExpiredToken)
    );
    assert_eq!(time.load(Relaxed), 102);
    assert_eq!(live.snapshot(), &previous);
    let stage = store.directory.join(".staging~");
    assert_eq!(stage.exists(), phase == Phase::MetadataDiscard);
    let [access, refresh] = slot_keys(ACCESS, 0);
    let [other_access, other_refresh] = slot_keys(ACCESS, 1);
    for name in [SESSION, &access, &refresh, &other_access, &other_refresh] {
        assert!(!store.directory.join(name).exists());
    }
    assert!(live.begin_sign_in().is_ok());
    assert!(!stage.exists());
    assert!(store.records().iter().all(Option::is_none));
    let mut reopened = AuthSessionController::new(settings(), &store, super::Reply).unwrap();
    assert_eq!(reopened.load_initial().unwrap(), &previous);
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn seeded_header_access_read_cannot_return_a_bearer_that_just_expired() {
    let root = private_tempdir();
    let time = AtomicU64::new(100);
    let now = || Duration::from_secs(time.load(Relaxed));
    let store = Store::new(root.path(), &time);
    let reply = Reply {
        time: &time,
        delay: 0,
        lifetime: 1,
        subject: "alice",
    };
    let mut live = AuthSessionController::new(settings(), &store, reply).unwrap();
    live.test_clock = Some(&now);
    let pending = live.begin_sign_in().unwrap();
    live.complete_callback(pending.nonce_generation, &callback(&pending))
        .unwrap();
    assert!(live.read_secret_for_header(ACCESS).unwrap().is_some());
    let before = store.records();
    let previous = live.snapshot().clone();
    *store.advance_at.lock().unwrap() = Some(Phase::AccessRead);
    assert_eq!(
        live.read_secret_for_header(ACCESS),
        Err(AuthError::ExpiredToken)
    );
    assert_eq!(time.load(Relaxed), 102);
    assert!(store.records() == before);
    assert_eq!(live.snapshot(), &previous);
}

#[test]
fn seeded_cancel_sign_in_only_releases_the_matching_browser_request() {
    let store = OAuthMemoryStore::new();
    let mut live = AuthSessionController::new(settings(), &store, super::Reply).unwrap();

    let abandoned = live.begin_sign_in().unwrap();
    assert!(matches!(
        live.begin_sign_in(),
        Err(AuthError::SignInInProgress)
    ));
    assert!(live.cancel_sign_in(abandoned.nonce_generation));
    assert_eq!(
        live.complete_callback(abandoned.nonce_generation, &callback(&abandoned)),
        Err(AuthError::NoPendingSignIn)
    );

    let first = live.begin_sign_in().unwrap();
    assert!(!live.cancel_sign_in(abandoned.nonce_generation));
    assert!(matches!(
        live.begin_sign_in(),
        Err(AuthError::SignInInProgress)
    ));
    assert!(
        live.complete_callback(first.nonce_generation, &callback(&first))
            .unwrap()
            .ok
    );
    let committed = live.snapshot().clone();
    let header = live.read_secret_for_header(ACCESS).unwrap();
    let raw = store.lease().unwrap().read_credential(SESSION).unwrap();

    let replacement = live.begin_sign_in().unwrap();
    assert!(!live.cancel_sign_in(first.nonce_generation));
    assert!(live.cancel_sign_in(replacement.nonce_generation));
    assert_eq!(live.snapshot(), &committed);
    assert!(live.read_secret_for_header(ACCESS).unwrap() == header);
    assert!(store.lease().unwrap().read_credential(SESSION).unwrap() == raw);
    assert!(live.begin_sign_in().is_ok());
}

#[cfg(target_os = "linux")]
#[test]
fn seeded_restrictive_umask_keeps_installed_credentials_readable() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    const ROOT: &str = "EXACT_AUTH_UMASK_FIXTURE_ROOT";
    let Some(root) = std::env::var_os(ROOT) else {
        let temp = private_tempdir();
        assert!(!temp.path().join(".oauth~").exists());
        let child = Command::new("/bin/sh")
            .args(["-c", r#"umask 400 && exec "$@""#, "fixture"])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "session::tests::expiry::seeded_restrictive_umask_keeps_installed_credentials_readable",
            ])
            .env(ROOT, temp.path())
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stdout)
        );
        assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
        return;
    };
    let time = AtomicU64::new(100);
    let store = Store::new(std::path::Path::new(&root), &time);
    assert!(!store.directory.exists());
    let mut live = AuthSessionController::new(settings(), &store, super::Reply).unwrap();
    let pending = live.begin_sign_in().unwrap();
    assert!(
        live.complete_callback(pending.nonce_generation, &callback(&pending))
            .unwrap()
            .ok
    );
    assert_eq!(
        store.directory.metadata().unwrap().permissions().mode() & 0o7777,
        0o700
    );
    for name in [SESSION, &slot_keys(ACCESS, 0)[0]] {
        assert_eq!(
            store
                .directory
                .join(name)
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    assert_eq!(
        live.read_secret_for_header(ACCESS).unwrap().as_deref(),
        Some("fixture-access")
    );
}
