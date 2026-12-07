use exact_auth_oauth::{
    account_key, AccountSnapshot, AccountState, AuthConfig, AuthError, AuthSessionController,
    HttpsTokenTransport, LoopbackHttpTransport, PendingAuthRequest, TokenResponse, TokenTransport,
};
use exact_auth_test_idp::{FaultConfig, IdpConfig, TestIdp};
use exact_secrets::{CredentialLease, LeasedBackend, OAuthMemoryStore, SecretError, TypedBackend};
#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
use exact_secrets::{LoggedFileBackend, OAuthFileStore};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
use std::cell::Cell;
use std::sync::Mutex;
use std::time::Instant;
use ureq::Agent;
use url::Url;

const SESSION: &str = "auth.session";
const ACCESS: &str = "auth.access_token";
const ACCESS_0: &str = "auth.slot.1ab196fdd4d9b433.0";
const REFRESH_0: &str = "auth.rslot.1ab196fdd4d9b433.0";
const ACCESS_1: &str = "auth.slot.1ab196fdd4d9b433.1";
const REFRESH_1: &str = "auth.rslot.1ab196fdd4d9b433.1";
const KEYS: [&str; 5] = [SESSION, ACCESS_0, REFRESH_0, ACCESS_1, REFRESH_1];

type Controller<'a, T = LoopbackHttpTransport> = AuthSessionController<'a, Store, T>;

fn fixture(faults: FaultConfig) -> TestIdp {
    TestIdp::spawn(IdpConfig {
        faults,
        ..IdpConfig::default()
    })
    .unwrap()
}

fn config(idp: &TestIdp) -> AuthConfig {
    AuthConfig {
        issuer: idp.issuer().to_owned(),
        authorization_endpoint: format!("{}/oauth/authorize?fixture=1", idp.issuer()),
        token_endpoint: format!("{}/oauth/token", idp.issuer()),
        client_id: "notes client & fixture".into(),
        scopes: vec!["profile".into(), "offline_access".into()],
        callback_uri: "notes://login/callback?from=fixture".into(),
        access_secret: ACCESS.into(),
    }
}

fn agent() -> Agent {
    Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .build()
        .new_agent()
}

fn callback(request: &PendingAuthRequest, account: &str) -> Url {
    let mut url = Url::parse(&request.authorize_url).unwrap();
    url.query_pairs_mut().append_pair("account", account);
    let response = agent().get(url.as_str()).call().unwrap();
    assert_eq!(response.status(), 302);
    Url::parse(response.headers()["Location"].to_str().unwrap()).unwrap()
}

fn log(idp: &TestIdp) -> Value {
    let mut response = agent()
        .get(&format!("{}/fixture/log", idp.issuer()))
        .call()
        .unwrap();
    serde_json::from_slice(&response.body_mut().read_to_vec().unwrap()).unwrap()
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
fn private_tempdir() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    use std::os::unix::fs::PermissionsExt;
    builder.permissions(std::fs::Permissions::from_mode(0o700));
    builder.tempdir().unwrap()
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
fn oauth_file(path: impl Into<std::path::PathBuf>) -> OAuthFileStore {
    LoggedFileBackend::new(path, Default::default())
        .oauth_store()
        .unwrap()
}

fn sign_in<B: LeasedBackend>(
    controller: &mut AuthSessionController<'_, B, LoopbackHttpTransport>,
    account: &str,
) -> AccountSnapshot {
    let request = controller.begin_sign_in().unwrap();
    assert!(
        controller
            .complete_callback(
                request.nonce_generation,
                callback(&request, account).as_str()
            )
            .unwrap()
            .ok
    );
    controller.snapshot().clone()
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn oauth_sign_in_and_sign_out_against_real_loopback_idp() {
    let idp = fixture(FaultConfig::default());
    let config_at_boot = config(&idp);
    let port = Url::parse(idp.issuer()).unwrap().port().unwrap();
    let store = private_tempdir();
    let path = store.path().join("app").join("secrets");
    assert!(!path.exists());
    let open = || oauth_file(&path);
    let backend = open();
    let mut controller =
        AuthSessionController::new(config_at_boot.clone(), &backend, LoopbackHttpTransport)
            .unwrap();
    assert_eq!(
        controller.load_initial().unwrap().state,
        AccountState::SignedOut
    );
    let request = controller.begin_sign_in().unwrap();
    assert_eq!(request.state.len(), 32);
    let url = Url::parse(&request.authorize_url).unwrap();
    let query: std::collections::BTreeMap<_, _> = url.query_pairs().collect();
    assert_eq!(query["fixture"], "1");
    assert_eq!(query["code_challenge_method"], "S256");
    assert_eq!(query["code_challenge"].len(), 43);
    assert_eq!(query["scope"], "profile offline_access");
    let redirect = callback(&request, "alice");
    assert_eq!(
        controller.begin_sign_in().unwrap_err(),
        AuthError::SignInInProgress
    );
    let outcome = controller
        .complete_callback(request.nonce_generation, redirect.as_str())
        .unwrap();
    assert!(outcome.ok);
    let alice = controller.snapshot().clone();
    assert_eq!(alice.state, AccountState::SignedIn);
    assert_eq!(alice.subject, "alice");
    assert_eq!(alice.issuer, config_at_boot.issuer);
    assert_eq!(alice.account_key, account_key(&alice.issuer, "alice"));
    assert_eq!(alice.generation, 1);
    assert_eq!(
        controller.read_secret_for_header("unrelated").unwrap(),
        None
    );

    let access = controller.read_secret_for_header(ACCESS).unwrap().unwrap();
    let mut me = agent()
        .get(&format!("{}/api/me", idp.issuer()))
        .header("Authorization", &format!("Bearer {access}"))
        .call()
        .unwrap();
    assert_eq!(
        me.body_mut().read_to_string().unwrap(),
        r#"{"subject":"alice"}"#
    );

    let counters = log(&idp);
    assert_eq!(
        counters,
        json!({"authorize_count":1,"token_count":1,"refresh_count":0,"me_count":1,"last_error":null})
    );
    let secret_store = open();
    let refresh = secret_store
        .lease()
        .unwrap()
        .read_credential(REFRESH_0)
        .unwrap()
        .unwrap();
    let raw = secret_store
        .lease()
        .unwrap()
        .read_credential(SESSION)
        .unwrap()
        .unwrap();
    let metadata: Value = serde_json::from_str(&raw).unwrap();
    let until: std::time::Duration =
        serde_json::from_value(metadata["expires_at"].clone()).unwrap();
    assert_eq!(
        metadata,
        json!({
            "v":1, "issuer":alice.issuer, "subject":"alice", "rev":1, "expires_at":until,
            "access_secret":ACCESS, "client_id":config_at_boot.client_id, "slot":0,
            "refresh_hash":format!("{:x}", Sha256::digest(&refresh)),
        })
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    assert!((now..=now + std::time::Duration::from_secs(3600)).contains(&until));
    let code = redirect
        .query_pairs()
        .find(|(key, _)| key == "code")
        .unwrap()
        .1;
    let diagnostic = format!("{alice:?} {outcome:?} {counters}");
    assert_redacted(&diagnostic, &[&access, &refresh, &code]).unwrap();
    drop(controller);
    drop(idp);

    let reopened = open();
    let calls = Cell::new(0);
    let mut reloaded = AuthSessionController::new(
        config_at_boot.clone(),
        &reopened,
        RecordingTransport(&calls),
    )
    .unwrap();
    assert_eq!(reloaded.load_initial().unwrap(), &alice);
    assert_eq!(calls.get(), 0);
    reloaded.sign_out().unwrap();
    assert_eq!(reloaded.snapshot().generation, 2);
    assert_eq!(reloaded.read_secret_for_header(ACCESS).unwrap(), None);
    let tombstone: Value = serde_json::from_str(
        &open()
            .lease()
            .unwrap()
            .read_credential(SESSION)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(tombstone["state"], "signed_out");
    assert_eq!(tombstone["rev"], 2);
    assert!(KEYS[1..].iter().all(|key| open()
        .lease()
        .unwrap()
        .read_credential(key)
        .unwrap()
        .is_none()));
    let mut cold =
        AuthSessionController::new(config_at_boot, &reopened, LoopbackHttpTransport).unwrap();
    assert_eq!(cold.load_initial().unwrap().state, AccountState::SignedOut);

    let bob_idp = TestIdp::listen(port, IdpConfig::default()).unwrap();
    let bob = sign_in(&mut cold, "bob");
    assert_eq!(bob.state, AccountState::SignedIn);
    assert_eq!(bob.subject, "bob");
    assert_eq!(bob.issuer, alice.issuer);
    assert_ne!(bob.account_key, alice.account_key);
    assert_eq!(log(&bob_idp)["token_count"], 1);
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Call {
    Read(String),
    Write(String),
    Delete(String),
}

struct Store {
    memory: OAuthMemoryStore,
    calls: Mutex<Vec<Call>>,
    fail: Mutex<Vec<Call>>,
    lock_on_write: Mutex<Option<Call>>,
    fail_after_write: Mutex<Option<Call>>,
    refuse_login_commit: Mutex<bool>,
    fail_confirmation: Mutex<bool>,
    fail_confirmation_after_write: Mutex<bool>,
    confirmations: Mutex<usize>,
    lease_failure: Mutex<Option<SecretError>>,
    read_failure: Mutex<Option<SecretError>>,
    fail_read_of: Mutex<Option<String>>,
    lock_after_read: Mutex<Option<String>>,
    early_session: Mutex<Option<String>>,
    hide_lock: bool,
}

impl Store {
    fn new() -> Self {
        Self {
            memory: OAuthMemoryStore::new(),
            calls: Mutex::default(),
            fail: Mutex::default(),
            lock_on_write: Mutex::default(),
            fail_after_write: Mutex::default(),
            refuse_login_commit: Mutex::default(),
            fail_confirmation: Mutex::default(),
            fail_confirmation_after_write: Mutex::default(),
            confirmations: Mutex::default(),
            lease_failure: Mutex::default(),
            read_failure: Mutex::default(),
            fail_read_of: Mutex::default(),
            lock_after_read: Mutex::default(),
            early_session: Mutex::default(),
            hide_lock: false,
        }
    }

    fn calls(&self) -> Vec<Call> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }

    fn records(&self) -> [Option<String>; 5] {
        let lease = self.memory.lease().unwrap();
        KEYS.map(|name| lease.read_credential(name).unwrap())
    }
}

impl LeasedBackend for Store {
    fn lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        if let Some(error) = self.lease_failure.lock().unwrap().take() {
            return Err(error);
        }
        Ok(StoreLease {
            store: self,
            memory: self.memory.lease()?,
        })
    }

    fn try_lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        if let Some(error) = self.lease_failure.lock().unwrap().take() {
            return Err(error);
        }
        Ok(StoreLease {
            store: self,
            memory: self.memory.try_lease()?,
        })
    }

    fn try_flight(&self, name: &str) -> Result<exact_secrets::Flight, SecretError> {
        self.memory.try_flight(name)
    }
}

struct StoreLease<'a, L> {
    store: &'a Store,
    memory: L,
}

impl<L: CredentialLease> CredentialLease for StoreLease<'_, L> {
    fn read_credential(&self, name: &str) -> Result<Option<String>, SecretError> {
        self.store
            .calls
            .lock()
            .unwrap()
            .push(Call::Read(name.into()));
        if let Some(error) = self.store.read_failure.lock().unwrap().take() {
            return Err(error);
        }
        let mut fail_read_of = self.store.fail_read_of.lock().unwrap();
        if fail_read_of.as_deref() == Some(name) {
            fail_read_of.take();
            return Err(SecretError::Io("test credential read failure".into()));
        }
        let result = self.memory.read_credential(name);
        let mut lock_after_read = self.store.lock_after_read.lock().unwrap();
        if lock_after_read.as_deref() == Some(name) && result.is_ok() {
            lock_after_read.take();
            self.store.memory.set_locked(true);
        }
        match result {
            Err(SecretError::UnavailableBeforeFirstUnlock(_)) if self.store.hide_lock => Ok(None),
            result => result,
        }
    }

    fn write_credential(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        self.write_credential_if(name, value, &mut || true)
            .map(|_| ())
    }

    fn write_credential_if(
        &self,
        name: &str,
        value: Option<&str>,
        permit: &mut dyn FnMut() -> bool,
    ) -> Result<bool, SecretError> {
        let call = match value {
            Some(_) => Call::Write(name.into()),
            None => Call::Delete(name.into()),
        };
        self.store.calls.lock().unwrap().push(call.clone());
        let mut lock_on_write = self.store.lock_on_write.lock().unwrap();
        if lock_on_write.as_ref() == Some(&call) {
            lock_on_write.take();
            self.store.memory.set_locked(true);
        }
        drop(lock_on_write);
        let mut fail = self.store.fail.lock().unwrap();
        if fail.first() == Some(&call) {
            fail.remove(0);
            return Err(SecretError::Io("test credential write failure".into()));
        }
        if name == SESSION
            && value.is_some_and(|raw| {
                serde_json::from_str::<Value>(raw)
                    .unwrap()
                    .get("subject")
                    .is_some()
            })
            && std::mem::take(&mut *self.store.refuse_login_commit.lock().unwrap())
        {
            return Err(SecretError::Io("test login metadata write failure".into()));
        }
        let early = self.store.early_session.lock().unwrap();
        if let Some(metadata) = early
            .as_deref()
            .filter(|_| name == ACCESS_1 && value.is_some())
        {
            self.memory.write_credential(SESSION, Some(metadata))?;
        }
        if !self.memory.write_credential_if(name, value, permit)? {
            return Ok(false);
        }
        let mut failure = self.store.fail_after_write.lock().unwrap();
        if failure.as_ref() == Some(&call) {
            failure.take();
            if std::mem::take(&mut *self.store.fail_confirmation_after_write.lock().unwrap()) {
                *self.store.fail_confirmation.lock().unwrap() = true;
            }
            return Err(SecretError::DurabilityUnknown(
                "test directory flush after write".into(),
            ));
        }
        Ok(true)
    }

    fn confirm_durability(&self) -> Result<(), SecretError> {
        *self.store.confirmations.lock().unwrap() += 1;
        if *self.store.fail_confirmation.lock().unwrap() {
            Err(SecretError::DurabilityUnknown(
                "test directory flush retry".into(),
            ))
        } else {
            Ok(())
        }
    }
}

impl TypedBackend for Store {
    fn read_typed(&self, name: &str) -> Result<Option<String>, SecretError> {
        self.memory.read_typed(name)
    }

    fn write_typed(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        self.memory.write_typed(name, value)
    }
}

fn controller<'a>(idp: &TestIdp, backend: &'a Store) -> Controller<'a> {
    AuthSessionController::new(config(idp), backend, LoopbackHttpTransport).unwrap()
}

fn locked_case(store: &Store) -> Result<(), &'static str> {
    let idp = fixture(FaultConfig::default());
    let original = sign_in(&mut controller(&idp, store), "alice");
    let before = store.records();
    store.memory.set_locked(true);
    let mut fresh = controller(&idp, store);
    if fresh.load_initial().unwrap().state != AccountState::Locked {
        return Err("pre-unlock boot must publish Locked");
    }
    assert_eq!(fresh.read_secret_for_header(ACCESS), Err(AuthError::Locked));
    store.memory.set_locked(false);
    assert!(before == store.records(), "locked boot changed credentials");
    assert_eq!(fresh.retry_unlock().unwrap(), &original);
    Ok(())
}

#[test]
fn locked_keychain_defers_without_clearing_session() {
    locked_case(&Store::new()).unwrap();
}

#[test]
fn unlock_of_an_empty_store_publishes_signed_out() {
    let store = Store::new();
    let idp = fixture(FaultConfig::default());
    store.memory.set_locked(true);
    let mut live = controller(&idp, &store);
    assert_eq!(live.load_initial().unwrap().state, AccountState::Locked);
    store.memory.set_locked(false);
    assert_eq!(live.retry_unlock().unwrap().state, AccountState::SignedOut);
    assert_eq!(
        store.calls(),
        [Call::Read(SESSION.into()), Call::Read(SESSION.into())]
    );
    assert!(store.records().iter().all(Option::is_none));
}

#[test]
fn seeded_treats_locked_as_signed_out() {
    assert_eq!(
        locked_case(&Store {
            hide_lock: true,
            ..Store::new()
        }),
        Err("pre-unlock boot must publish Locked")
    );
}

fn mid_commit_case(store: &Store, idp: &TestIdp) -> Result<(), &'static str> {
    let mut live = controller(idp, store);
    let previous = live.load_initial().unwrap().clone();
    let previous_access = live.read_secret_for_header(ACCESS).unwrap();
    let before = store.records();
    store.calls();
    *store.refuse_login_commit.lock().unwrap() = true;
    let pending = live.begin_sign_in().unwrap();
    let reply = callback(&pending, "bob");
    assert_eq!(
        live.complete_callback(pending.nonce_generation, reply.as_str()),
        Err(AuthError::Storage)
    );
    let signed_in = previous.state == AccountState::SignedIn;
    let slot = if signed_in { 3 } else { 1 };
    let mut expected = vec![Call::Read(SESSION.into()); 3];
    if signed_in {
        expected.extend([Call::Read(ACCESS_0.into()), Call::Read(REFRESH_0.into())]);
    }
    expected.extend([
        Call::Read(KEYS[slot].into()),
        Call::Read(KEYS[slot + 1].into()),
    ]);
    if !signed_in {
        expected.push(Call::Write(SESSION.into()));
    }
    expected.extend([
        Call::Write(KEYS[slot].into()),
        Call::Write(KEYS[slot + 1].into()),
        Call::Write(SESSION.into()),
    ]);
    assert_eq!(store.calls(), expected);
    let after = store.records();
    if signed_in && after[0] != before[0] {
        return Err("failed commit must leave the metadata unchanged");
    }
    if signed_in {
        assert!(
            after[1..3] == before[1..3],
            "staging changed the active pair"
        );
    }
    assert!(after[slot..slot + 2].iter().all(Option::is_some));
    assert_eq!(live.snapshot(), &previous);
    let mut reopened = controller(idp, store);
    let restored = reopened.load_initial().unwrap();
    assert_eq!(restored.state, previous.state);
    if signed_in {
        assert_eq!(restored, &previous);
    } else {
        assert!(store.records()[1..].iter().all(Option::is_none));
        live.load_initial().unwrap();
    }
    let access = reopened.read_secret_for_header(ACCESS).unwrap();
    assert!(access == previous_access);
    live.begin_sign_in().unwrap();
    Ok(())
}

#[test]
fn metadata_write_failure_leaves_the_previous_slot_active() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    mid_commit_case(&store, &idp).unwrap();
    let mut live = controller(&idp, &store);
    live.load_initial().unwrap();
    sign_in(&mut live, "alice");
    mid_commit_case(&store, &idp).unwrap();
}

#[test]
fn seeded_writes_session_before_token() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    sign_in(&mut controller(&idp, &store), "alice");
    let mut early: Value = serde_json::from_str(store.records()[0].as_ref().unwrap()).unwrap();
    early["slot"] = json!(1);
    *store.early_session.lock().unwrap() = Some(early.to_string());
    assert_eq!(
        mid_commit_case(&store, &idp),
        Err("failed commit must leave the metadata unchanged")
    );
}

fn check_refusal(
    live: &mut Controller<'_>,
    store: &Store,
    pending: &PendingAuthRequest,
    reply: Url,
    expected: AuthError,
) -> Result<(), &'static str> {
    let before = live.snapshot().clone();
    let records = store.records();
    store.calls();
    if live.complete_callback(pending.nonce_generation, reply.as_str()) != Err(expected) {
        return Err("callback must be refused by the expected error");
    }
    assert_eq!(live.snapshot(), &before);
    assert!(
        store.records() == records,
        "refused callback changed credentials"
    );
    if matches!(
        expected,
        AuthError::InvalidTokenResponse | AuthError::ExpiredToken
    ) {
        assert_eq!(store.calls(), [Call::Read(SESSION.into())]);
    } else {
        assert!(store.calls().is_empty());
    }
    live.begin_sign_in().unwrap();
    Ok(())
}

#[test]
fn callback_faults_preserve_committed_account_and_clear_the_flight() {
    for (faults, error, token_count) in [
        (
            FaultConfig {
                wrong_state: true,
                ..FaultConfig::default()
            },
            AuthError::StateMismatch,
            0,
        ),
        (
            FaultConfig {
                wrong_iss: true,
                ..FaultConfig::default()
            },
            AuthError::IssuerMismatch,
            0,
        ),
        (
            FaultConfig {
                access_denied: true,
                ..FaultConfig::default()
            },
            AuthError::AccessDenied,
            0,
        ),
        (
            FaultConfig {
                malformed_token_json: true,
                ..FaultConfig::default()
            },
            AuthError::InvalidTokenResponse,
            1,
        ),
        (
            FaultConfig {
                expired_token: true,
                ..FaultConfig::default()
            },
            AuthError::ExpiredToken,
            1,
        ),
    ] {
        let idp = fixture(FaultConfig::default());
        let store = Store::new();
        let mut live = controller(&idp, &store);
        sign_in(&mut live, "alice");
        idp.set_faults(faults);
        let pending = live.begin_sign_in().unwrap();
        let reply = callback(&pending, "bob");
        check_refusal(&mut live, &store, &pending, reply, error).unwrap();
        assert_eq!(log(&idp)["token_count"], 1 + token_count);
    }
}

#[test]
fn definite_sign_out_refusals_leave_the_account_and_callback_unchanged() {
    for refusal in [AuthError::StorageBusy, AuthError::Storage] {
        let idp = fixture(FaultConfig::default());
        let store = Store::new();
        let mut live = controller(&idp, &store);
        let before = sign_in(&mut live, "alice");
        let records = store.records();
        let access = live.read_secret_for_header(ACCESS).unwrap();
        let pending = live.begin_sign_in().unwrap();
        let reply = callback(&pending, "bob");
        if refusal == AuthError::StorageBusy {
            let held = store.memory.lease().unwrap();
            assert_eq!(live.sign_out(), Err(refusal));
            drop(held);
        } else {
            store.fail.lock().unwrap().push(Call::Write(SESSION.into()));
            assert_eq!(live.sign_out(), Err(refusal));
        }
        assert_eq!(live.snapshot(), &before);
        assert!(live.read_secret_for_header(ACCESS).unwrap() == access);
        assert!(store.records() == records, "refusal changed credentials");
        assert_eq!(
            live.begin_sign_in().unwrap_err(),
            AuthError::SignInInProgress
        );
        assert_eq!(log(&idp)["token_count"], 1);
        assert!(
            live.complete_callback(pending.nonce_generation, reply.as_str())
                .unwrap()
                .ok
        );
        assert_eq!(live.snapshot().subject, "bob");
        assert_eq!(live.snapshot().generation, before.generation + 1);
        assert_eq!(log(&idp)["token_count"], 2);
    }
}

#[test]
fn late_callback_leaves_the_newer_sign_in_pending() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let first = live.begin_sign_in().unwrap();
    let late = callback(&first, "alice");
    live.sign_out().unwrap();
    let second = live.begin_sign_in().unwrap();
    store.calls();
    assert_eq!(
        live.complete_callback(first.nonce_generation, late.as_str()),
        Err(AuthError::StaleSignIn)
    );
    assert!(store.calls().is_empty());
    assert_eq!(log(&idp)["token_count"], 0);
    let reply = callback(&second, "bob");
    assert!(
        live.complete_callback(second.nonce_generation, reply.as_str())
            .unwrap()
            .ok
    );
    assert_eq!(live.snapshot().subject, "bob");
    assert_eq!(log(&idp)["token_count"], 1);
}

#[test]
fn stale_controller_cannot_read_delete_or_replace_the_new_login() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut stale = controller(&idp, &store);
    let alice = sign_in(&mut stale, "alice");
    assert_eq!(stale.load_initial().unwrap(), &alice);
    let mut current = controller(&idp, &store);
    assert_eq!(current.load_initial().unwrap(), &alice);

    let pending = stale.begin_sign_in().unwrap();
    let reply = callback(&pending, "alice");
    assert_eq!(sign_in(&mut current, "bob").subject, "bob");
    let exchanges = log(&idp)["token_count"].clone();
    let bob_access = current.read_secret_for_header(ACCESS).unwrap().unwrap();
    let before = store.records();
    store.calls();
    assert_eq!(
        stale.read_secret_for_header(ACCESS),
        Err(AuthError::StaleGeneration)
    );
    assert_eq!(
        stale.complete_callback(pending.nonce_generation, reply.as_str()),
        Err(AuthError::StaleGeneration)
    );
    assert_eq!(log(&idp)["token_count"], exchanges);
    assert_eq!(stale.sign_out(), Err(AuthError::StaleGeneration));
    assert_eq!(
        store.calls(),
        [
            Call::Read(SESSION.into()),
            Call::Read(SESSION.into()),
            Call::Read(SESSION.into())
        ]
    );
    assert_eq!(stale.snapshot().subject, "alice");
    assert!(
        store.records() == before,
        "a stale controller changed credentials"
    );
    assert!(current.read_secret_for_header(ACCESS).unwrap().as_ref() == Some(&bob_access));

    store.calls();
    current.sign_out().unwrap();
    assert_eq!(store.calls(), cost::sign_out_calls());
    assert_eq!(
        stale.read_secret_for_header(ACCESS),
        Err(AuthError::StaleGeneration)
    );
    assert!(matches!(store.records(), [Some(_), None, None, None, None]));
}

struct PausedExchange<T> {
    inner: T,
    received: std::sync::mpsc::Sender<()>,
    resume: std::sync::mpsc::Receiver<()>,
}

impl<T: TokenTransport> TokenTransport for PausedExchange<T> {
    fn exchange(&self, endpoint: &Url, form: &str) -> Result<TokenResponse, AuthError> {
        let reply = self.inner.exchange(endpoint, form)?;
        self.received.send(()).unwrap();
        self.resume
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        Ok(reply)
    }
}

#[test]
fn callback_rechecks_the_login_after_token_exchange() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut current = controller(&idp, &store);
    sign_in(&mut current, "alice");
    let (received, wait) = std::sync::mpsc::channel();
    let (proceed, resume) = std::sync::mpsc::channel();
    let transport = PausedExchange {
        inner: LoopbackHttpTransport,
        received,
        resume,
    };
    let mut stale = AuthSessionController::new(config(&idp), &store, transport).unwrap();
    assert_eq!(stale.load_initial().unwrap(), current.snapshot());
    let pending = stale.begin_sign_in().unwrap();
    let reply = callback(&pending, "alice");

    std::thread::scope(|scope| {
        let completion =
            scope.spawn(move || stale.complete_callback(pending.nonce_generation, reply.as_str()));
        wait.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(sign_in(&mut current, "bob").subject, "bob");
        let records = store.records();
        store.calls();
        proceed.send(()).unwrap();
        assert_eq!(completion.join().unwrap(), Err(AuthError::StaleGeneration));
        assert_eq!(store.calls(), [Call::Read(SESSION.into())]);
        assert!(store.records() == records);
    });
}

#[test]
fn replacement_access_name_cannot_read_or_delete_unrelated_secrets() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut original = controller(&idp, &store);
    let alice = sign_in(&mut original, "alice");
    let name = "another.access";
    let unrelated = [name, "another.access.0", "another.access.1"];
    for key in unrelated {
        store.memory.write_typed(key, Some("unrelated")).unwrap();
    }
    let before = store.records();
    store.calls();
    let changed = AuthConfig {
        access_secret: name.into(),
        ..config(&idp)
    };
    let mut changed = AuthSessionController::new(changed, &store, LoopbackHttpTransport).unwrap();
    assert_eq!(changed.load_initial(), Err(AuthError::CredentialRecovery));
    assert_eq!(
        changed.read_secret_for_header(name),
        Err(AuthError::CredentialRecovery)
    );
    assert_eq!(changed.sign_out(), Err(AuthError::CredentialRecovery));
    assert_eq!(
        store.calls(),
        [Call::Read(SESSION.into()), Call::Read(SESSION.into())]
    );
    assert!(store.records() == before);
    for key in unrelated {
        assert!(store.memory.read_typed(key).unwrap().as_deref() == Some("unrelated"));
    }
    assert_eq!(original.load_initial().unwrap(), &alice);
}

#[test]
fn committed_hashes_refuse_missing_or_replaced_credentials_after_restart() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let alice = sign_in(&mut live, "alice");
    for key in [ACCESS_0, REFRESH_0] {
        let original = store
            .memory
            .lease()
            .unwrap()
            .read_credential(key)
            .unwrap()
            .unwrap();
        let different = if key == ACCESS_0 {
            let (tag, _) = original.split_once('\n').unwrap();
            format!("{tag}\na-different-credential")
        } else {
            "a-different-credential".into()
        };
        for bad in [None, Some(different.as_str())] {
            store
                .memory
                .lease()
                .unwrap()
                .write_credential(key, bad)
                .unwrap();
            let before = store.records();
            if key == ACCESS_0 {
                assert_eq!(
                    live.read_secret_for_header(ACCESS),
                    Err(AuthError::CredentialRecovery)
                );
            }
            let mut fresh = controller(&idp, &store);
            assert_eq!(fresh.load_initial(), Err(AuthError::CredentialRecovery));
            assert_eq!(fresh.snapshot().state, AccountState::Unavailable);
            assert_eq!(
                fresh.read_secret_for_header(ACCESS),
                Err(AuthError::CredentialRecovery)
            );
            assert_eq!(fresh.retry_unlock(), Err(AuthError::CredentialRecovery));
            assert!(store.records() == before);
            store
                .memory
                .lease()
                .unwrap()
                .write_credential(key, Some(&original))
                .unwrap();
            assert_eq!(fresh.retry_unlock().unwrap(), &alice);
        }
    }
}

#[test]
fn refused_refresh_write_preserves_the_active_pair_without_rollback() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let alice = sign_in(&mut live, "alice");
    let alice_access = live.read_secret_for_header(ACCESS).unwrap().unwrap();
    let before = store.records();
    store.calls();
    store
        .fail
        .lock()
        .unwrap()
        .push(Call::Write(REFRESH_1.into()));
    let pending = live.begin_sign_in().unwrap();
    let reply = callback(&pending, "bob");
    assert_eq!(
        live.complete_callback(pending.nonce_generation, reply.as_str()),
        Err(AuthError::Storage)
    );
    assert_eq!(
        store.calls(),
        [
            Call::Read(SESSION.into()),
            Call::Read(SESSION.into()),
            Call::Read(SESSION.into()),
            Call::Read(ACCESS_0.into()),
            Call::Read(REFRESH_0.into()),
            Call::Read(ACCESS_1.into()),
            Call::Read(REFRESH_1.into()),
            Call::Write(ACCESS_1.into()),
            Call::Write(REFRESH_1.into()),
        ]
    );
    let after = store.records();
    assert!(after[..3] == before[..3] && after[3].is_some() && after[4].is_none());
    let mut fresh = controller(&idp, &store);
    assert_eq!(fresh.load_initial().unwrap(), &alice);
    assert!(fresh.read_secret_for_header(ACCESS).unwrap().as_ref() == Some(&alice_access));
}

#[test]
fn boot_refuses_corrupt_or_unreadable_metadata() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    for raw in [
        "{",
        r#"{"v":2,"issuer":"example","subject":"fixture","generation":1,"expires_at":null}"#,
    ] {
        store
            .memory
            .lease()
            .unwrap()
            .write_credential(SESSION, Some(raw))
            .unwrap();
        let mut live = controller(&idp, &store);
        assert_eq!(live.load_initial(), Err(AuthError::CorruptSession));
        assert_eq!(live.snapshot().state, AccountState::Unavailable);
        assert_eq!(live.retry_unlock(), Err(AuthError::CorruptSession));
        assert_eq!(
            live.read_secret_for_header(ACCESS),
            Err(AuthError::CorruptSession)
        );
        assert_eq!(
            store
                .memory
                .lease()
                .unwrap()
                .read_credential(SESSION)
                .unwrap()
                .as_deref(),
            Some(raw)
        );
    }
    let records = store.records();
    *store.read_failure.lock().unwrap() = Some(SecretError::Unavailable("fixture storage".into()));
    assert_eq!(
        controller(&idp, &store).load_initial(),
        Err(AuthError::StorageUnavailable)
    );
    assert!(store.records() == records, "unreadable storage was changed");
    assert!(store
        .calls()
        .into_iter()
        .all(|call| call == Call::Read(SESSION.into())));
    let mut live = controller(&idp, &store);
    assert_eq!(live.load_initial(), Err(AuthError::CorruptSession));
    store
        .memory
        .lease()
        .unwrap()
        .write_credential(SESSION, None)
        .unwrap();
    assert_eq!(live.retry_unlock().unwrap().state, AccountState::SignedOut);
}

#[test]
fn returned_credentials_are_refused_in_account_identity() {
    let access = "fixture-access";
    let refresh = "fixture-refresh";
    for (subject, issuer) in [
        (refresh.to_owned(), "https://issuer.test".to_owned()),
        (format!("acct-{access}"), "https://issuer.test".to_owned()),
        ("alice".into(), format!("https://issuer.test/{refresh}")),
        ("alice".into(), access.into()),
    ] {
        let body = json!({
            "access_token": access, "refresh_token": refresh, "token_type": "Bearer",
            "subject": subject, "issuer": issuer,
        });
        assert!(matches!(
            TokenResponse::from_json(body.to_string().as_bytes()),
            Err(AuthError::InvalidTokenResponse)
        ));
    }
}

struct JsonReply(Value);

impl TokenTransport for JsonReply {
    fn exchange(&self, _: &Url, _: &str) -> Result<TokenResponse, AuthError> {
        TokenResponse::from_json(self.0.to_string().as_bytes())
    }
}

#[test]
fn a_reused_identity_and_token_do_not_reauthorize_the_previous_controller() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let config = config(&idp);
    let reply = json!({
        "access_token": "fixture-reused-access", "token_type": "Bearer",
        "issuer": config.issuer, "subject": "alice",
    });
    let open =
        || AuthSessionController::new(config.clone(), &store, JsonReply(reply.clone())).unwrap();
    let complete = |controller: &mut Controller<'_, JsonReply>| {
        let pending = controller.begin_sign_in().unwrap();
        assert!(
            controller
                .complete_callback(
                    pending.nonce_generation,
                    callback(&pending, "alice").as_str()
                )
                .unwrap()
                .ok
        );
    };
    let mut old = open();
    complete(&mut old);
    let mut stale = open();
    let previous = stale.load_initial().unwrap().clone();
    old.sign_out().unwrap();
    let mut current = open();
    current.load_initial().unwrap();
    complete(&mut current);
    assert_eq!(current.snapshot().subject, previous.subject);
    assert!(current.snapshot().generation > previous.generation);
    let before = store.records();
    assert!(matches!(
        stale.read_secret_for_header(ACCESS),
        Err(AuthError::StaleGeneration)
    ));
    assert_eq!(stale.sign_out(), Err(AuthError::StaleGeneration));
    assert!(store.records() == before);
}

#[test]
fn returned_refresh_token_in_subject_never_reaches_the_account_projection() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let alice = sign_in(&mut live, "alice");
    let before = store.records();
    idp.set_faults(FaultConfig {
        token_in_subject: true,
        ..FaultConfig::default()
    });
    let pending = live.begin_sign_in().unwrap();
    let reply = callback(&pending, "bob");
    check_refusal(
        &mut live,
        &store,
        &pending,
        reply,
        AuthError::InvalidTokenResponse,
    )
    .unwrap();
    assert_eq!(live.snapshot(), &alice);
    assert!(store.records() == before);
    assert_eq!(log(&idp)["token_count"], 2);
}

fn assert_account_keys(key: impl Fn(&str, &str) -> String) -> Result<(), &'static str> {
    if key("ab", "c") == key("a", "bc") {
        return Err("issuer and subject must be independently length-prefixed");
    }
    assert_eq!(
        key("ab", "c"),
        "f2939f903016e5bb29b1e4a61cdbd376220ca03a24180b39995f2d50f2e0a647"
    );
    Ok(())
}

#[test]
fn account_identity_has_canonical_length_prefixed_bytes() {
    assert_account_keys(account_key).unwrap();
}

#[test]
fn seeded_account_key_without_length_prefix() {
    use sha2::{Digest, Sha256};
    let seeded =
        |issuer: &str, subject: &str| format!("{:x}", Sha256::digest(format!("{issuer}{subject}")));
    assert_eq!(
        assert_account_keys(seeded),
        Err("issuer and subject must be independently length-prefixed")
    );
}

fn assert_redacted(diagnostic: &str, secrets: &[&str]) -> Result<(), &'static str> {
    if secrets.iter().any(|secret| diagnostic.contains(secret)) {
        return Err("diagnostic contains a credential");
    }
    Ok(())
}

struct CaptureMalformedReply<'a>(&'a Mutex<Option<String>>);

impl TokenTransport for CaptureMalformedReply<'_> {
    fn exchange(&self, endpoint: &Url, form: &str) -> Result<TokenResponse, AuthError> {
        let mut response = agent()
            .post(endpoint.as_str())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(form)
            .unwrap();
        assert_eq!(response.status(), 200);
        let body = response.body_mut().read_to_vec().unwrap();
        let reply: Value = serde_json::from_slice(&body).unwrap();
        let refresh = reply["refresh_token"].as_str().unwrap();
        assert!(reply["subject"].as_str() == Some(refresh));
        assert_eq!(
            assert_redacted(reply["subject"].as_str().unwrap(), &[refresh]),
            Err("diagnostic contains a credential")
        );
        *self.0.lock().unwrap() = Some(refresh.to_owned());
        TokenResponse::from_json(&body)
    }
}

#[test]
fn seeded_leaks_token_in_debug_or_log() {
    let idp = fixture(FaultConfig {
        token_in_subject: true,
        ..FaultConfig::default()
    });
    let store = Store::new();
    let token = Mutex::new(None);
    let mut live =
        AuthSessionController::new(config(&idp), &store, CaptureMalformedReply(&token)).unwrap();
    let pending = live.begin_sign_in().unwrap();
    let reply = callback(&pending, "alice");
    let result = live.complete_callback(pending.nonce_generation, reply.as_str());
    assert_eq!(result, Err(AuthError::InvalidTokenResponse));
    let refresh = token.lock().unwrap().take().unwrap();
    assert_redacted(
        &format!("{:?} {result:?} {}", live.snapshot(), log(&idp)),
        &[&refresh],
    )
    .unwrap();
    assert_eq!(live.snapshot().state, AccountState::SignedOut);
    assert!(store.records().iter().all(Option::is_none));
}

#[test]
fn config_cannot_admit_plaintext_nonlocal_or_unsafe_callbacks() {
    let idp = fixture(FaultConfig::default());
    let good = config(&idp);
    for url in [
        "http://example.test/authorize",
        "http://localhost.example.test/oauth",
        "http://127.0.0.2/oauth",
        "http://127.1/oauth",
        "http:example.test/authorize://127.0.0.1",
        "https://@example.test/oauth",
        "https://user:pass@example.test/oauth",
        "https://example.test/oauth#fragment",
    ] {
        for config in [
            AuthConfig {
                issuer: url.into(),
                ..good.clone()
            },
            AuthConfig {
                authorization_endpoint: url.into(),
                ..good.clone()
            },
            AuthConfig {
                token_endpoint: url.into(),
                ..good.clone()
            },
        ] {
            assert!(
                matches!(config.validate(), Err(AuthError::InvalidConfig(_))),
                "{url}"
            );
        }
    }
    for uri in [
        "http://localhost/cb",
        "ws://example.test/cb",
        "wss://example.test/cb",
        "mailto:fixture@example.test",
        "mailto://login/callback",
        "tel:1234",
        "tel:/callback",
        "sms:/callback",
        "about:/callback",
        "blob:/callback",
        "https://example.test/cb",
        "javascript:alert(1)",
        "data:text/plain,x",
        "file:///tmp/file",
        "notes://user@host/cb",
    ] {
        assert!(
            matches!(
                AuthConfig {
                    callback_uri: uri.into(),
                    ..good.clone()
                }
                .validate(),
                Err(AuthError::InvalidConfig(_))
            ),
            "{uri}"
        );
    }
    let too_long = "a".repeat(65);
    for name in [
        "Auth.Token",
        ".oauth",
        ".hidden",
        "auth/session",
        "auth\\session",
        &too_long,
    ] {
        assert!(matches!(
            AuthConfig {
                access_secret: name.into(),
                ..good.clone()
            }
            .validate(),
            Err(AuthError::InvalidConfig(_))
        ));
    }
    assert!(AuthConfig {
        authorization_endpoint: format!(
            "{}&code_challenge_method=plain",
            good.authorization_endpoint
        ),
        ..good.clone()
    }
    .validate()
    .is_err());
    assert!(good.validate().is_ok());
    for name in [SESSION, REFRESH_0, ACCESS_1] {
        assert!(AuthConfig {
            access_secret: name.into(),
            ..good.clone()
        }
        .validate()
        .is_ok());
    }
    assert!(AuthConfig {
        access_secret: "a".repeat(64),
        ..good
    }
    .validate()
    .is_ok());
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
struct RecordingTransport<'a>(&'a Cell<usize>);

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
impl TokenTransport for RecordingTransport<'_> {
    fn exchange(&self, _: &Url, _: &str) -> Result<TokenResponse, AuthError> {
        self.0.set(self.0.get() + 1);
        Err(AuthError::TokenTransport)
    }
}

struct RefusingTransport;

impl TokenTransport for RefusingTransport {
    fn exchange(&self, _endpoint: &Url, _form: &str) -> Result<TokenResponse, AuthError> {
        Err(AuthError::TokenTransport)
    }
}

#[test]
fn changed_callback_target_or_duplicate_fields_never_exchange() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    for (target, fields, expected) in [
        ("other://login/callback", "", AuthError::InvalidCallback),
        ("notes://other/callback", "", AuthError::InvalidCallback),
        ("notes://login/other", "", AuthError::InvalidCallback),
        (
            "notes://login/callback",
            "&state=extra",
            AuthError::InvalidCallback,
        ),
        (
            "notes://login/callback",
            "&code=extra",
            AuthError::InvalidCallback,
        ),
        ("notes://login/callback", "&iss=", AuthError::IssuerMismatch),
    ] {
        let mut live = AuthSessionController::new(config(&idp), &store, RefusingTransport).unwrap();
        let pending = live.begin_sign_in().unwrap();
        let reply = format!(
            "{target}?from=fixture&state={}&code=abc{fields}",
            pending.state
        );
        assert!(
            matches!(live.complete_callback(pending.nonce_generation, &reply), Err(error) if error == expected),
            "{target} {fields}"
        );
        assert_eq!(live.snapshot().state, AccountState::SignedOut);
        assert_eq!(store.calls(), [Call::Read(SESSION.into())]);
    }
}

#[test]
fn absent_issuer_allows_sign_in_but_a_consumed_code_is_refused() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut config = config(&idp);
    let mut endpoint = Url::parse(&config.token_endpoint).unwrap();
    endpoint.set_host(Some("localhost")).unwrap();
    config.token_endpoint = endpoint.into();
    let mut live = AuthSessionController::new(config, &store, LoopbackHttpTransport).unwrap();
    let pending = live.begin_sign_in().unwrap();
    let reply = callback(&pending, "alice");
    let mut without_issuer = reply.clone();
    without_issuer
        .query_pairs_mut()
        .clear()
        .extend_pairs(reply.query_pairs().filter(|(name, _)| name != "iss"));
    assert!(
        live.complete_callback(pending.nonce_generation, without_issuer.as_str())
            .unwrap()
            .ok
    );
    let before = live.snapshot().clone();
    let records = store.records();
    assert_eq!(
        live.complete_callback(pending.nonce_generation, reply.as_str()),
        Err(AuthError::NoPendingSignIn)
    );
    let next = live.begin_sign_in().unwrap();
    assert_ne!(next.nonce_generation, pending.nonce_generation);
    assert_ne!(next.state, pending.state);
    let mut replay = reply.clone();
    replay
        .query_pairs_mut()
        .clear()
        .extend_pairs(reply.query_pairs().filter(|(name, _)| name != "state"))
        .append_pair("state", &next.state);
    assert_eq!(
        live.complete_callback(next.nonce_generation, replay.as_str()),
        Err(AuthError::InvalidGrant)
    );
    assert_eq!(live.snapshot(), &before);
    assert!(
        store.records() == records,
        "replay changed committed credentials"
    );
    assert_eq!(log(&idp)["last_error"], "invalid_grant");
}

#[test]
fn sign_out_commits_before_cleanup_and_a_retry_deletes_the_residue() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    sign_in(&mut live, "alice");
    store
        .fail
        .lock()
        .unwrap()
        .push(Call::Delete(ACCESS_0.into()));
    store.calls();
    assert_eq!(live.sign_out(), Err(AuthError::CredentialCleanup));
    assert_eq!(store.calls(), cost::sign_out_calls());
    assert_eq!(live.snapshot().state, AccountState::Unavailable);
    assert_eq!(
        live.read_secret_for_header(ACCESS),
        Err(AuthError::CredentialCleanup)
    );
    assert!(matches!(
        store.records(),
        [Some(_), Some(_), None, None, None]
    ));
    live.sign_out().unwrap();
    let mut reopened = controller(&idp, &store);
    assert_eq!(
        reopened.load_initial().unwrap().state,
        AccountState::SignedOut
    );
    assert_eq!(reopened.snapshot(), live.snapshot());
    assert!(matches!(store.records(), [Some(_), None, None, None, None]));
}

#[test]
fn https_transport_refuses_cleartext_without_sending_the_form() {
    let idp = fixture(FaultConfig::default());
    let url = Url::parse(&config(&idp).token_endpoint).unwrap();
    assert!(matches!(
        HttpsTokenTransport.exchange(&url, ""),
        Err(AuthError::InvalidConfig(_))
    ));
    assert_eq!(log(&idp)["token_count"], 0);
}

#[path = "session/cost.rs"]
mod cost;

#[path = "session/regressions.rs"]
mod regressions;

#[path = "session/storage_regressions.rs"]
mod storage_regressions;
