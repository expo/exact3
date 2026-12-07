use super::*;
use std::sync::mpsc;
#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
use std::sync::mpsc::{Receiver, SyncSender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
const CHANNEL_WAIT: Duration = Duration::from_secs(8);

#[test]
fn replacement_then_sign_out_clears_both_reserved_slots() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    sign_in(&mut live, "alice");
    sign_in(&mut live, "bob");
    assert!(matches!(
        store.records(),
        [Some(_), None, None, Some(_), Some(_)]
    ));
    live.sign_out().unwrap();
    assert!(store.records()[1..].iter().all(Option::is_none));
}

#[test]
fn sign_out_retries_cleanup_after_a_refused_first_login() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let flight = live.begin_sign_in().unwrap();
    *store.refuse_login_commit.lock().unwrap() = true;
    assert_eq!(
        live.complete_callback(flight.nonce_generation, callback(&flight, "alice").as_str()),
        Err(AuthError::Storage)
    );
    assert!(matches!(
        store.records(),
        [Some(_), Some(_), Some(_), None, None]
    ));
    live.sign_out().unwrap();
    assert_eq!(live.snapshot().state, AccountState::SignedOut);
    assert!(store.records()[1..].iter().all(Option::is_none));
}

fn refused_first_login_is_cleaned_before_admitting(binding: &str) {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut first = controller(&idp, &store);
    let flight = first.begin_sign_in().unwrap();
    *store.refuse_login_commit.lock().unwrap() = true;
    assert_eq!(
        first.complete_callback(flight.nonce_generation, callback(&flight, "alice").as_str()),
        Err(AuthError::Storage)
    );
    let [_, Some(_), Some(_), ..] = store.records() else {
        panic!("failure must follow staging the token pair");
    };
    drop(first);

    let config = AuthConfig {
        access_secret: binding.into(),
        ..config(&idp)
    };
    let mut cold = AuthSessionController::new(config, &store, LoopbackHttpTransport).unwrap();
    if binding != ACCESS {
        store
            .fail
            .lock()
            .unwrap()
            .push(Call::Delete(REFRESH_0.into()));
        assert_eq!(cold.load_initial(), Err(AuthError::CredentialCleanup));
        assert_eq!(cold.snapshot().state, AccountState::Unavailable);
        assert!(matches!(
            cold.begin_sign_in(),
            Err(AuthError::CredentialCleanup)
        ));
        assert!(store.records()[2].is_some());
    }
    assert_eq!(cold.load_initial().unwrap().state, AccountState::SignedOut);
    assert_eq!(cold.read_secret_for_header(binding).unwrap(), None);
    assert!(store.records()[1..].iter().all(Option::is_none));
    let bob = sign_in(&mut cold, "bob");
    assert_eq!(bob.subject, "bob");
    assert!(cold.read_secret_for_header(binding).unwrap().is_some());
    cold.sign_out().unwrap();
    assert!(store.records()[1..].iter().all(Option::is_none));
}

#[test]
fn refused_first_login_is_cleaned_on_reload() {
    refused_first_login_is_cleaned_before_admitting(ACCESS);
}

#[test]
fn refused_first_login_is_cleaned_before_signing_in_with_a_new_binding() {
    refused_first_login_is_cleaned_before_admitting("auth.other_access");
}

#[test]
fn restore_refuses_to_publish_signed_out_until_cleanup_succeeds() {
    for retained in [8, 64] {
        let idp = fixture(FaultConfig::default());
        let store = Store::new();
        for key in 0..retained {
            store
                .write_typed(&format!("other.{key}"), Some("retained"))
                .unwrap();
        }
        let mut live = controller(&idp, &store);
        sign_in(&mut live, "alice");
        *store.fail.lock().unwrap() = vec![Call::Delete(ACCESS_0.into()); 2];
        assert_eq!(live.sign_out(), Err(AuthError::CredentialCleanup));
        assert!(matches!(
            live.begin_sign_in(),
            Err(AuthError::CredentialCleanup)
        ));
        let [Some(raw), ..] = store.records() else {
            panic!("missing tombstone");
        };
        let tombstone: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(tombstone["cleanup"], json!([0]));
        store.calls();

        let mut reopened = controller(&idp, &store);
        let start = Instant::now();
        assert_eq!(reopened.load_initial(), Err(AuthError::CredentialCleanup));
        let refused = start.elapsed();
        assert_eq!(reopened.snapshot().state, AccountState::Unavailable);
        assert!(store.records()[1].is_some());
        assert_eq!(
            store.calls(),
            [
                Call::Read(SESSION.into()),
                Call::Delete(ACCESS_0.into()),
                Call::Delete(REFRESH_0.into()),
            ]
        );
        let start = Instant::now();
        assert_eq!(
            reopened.retry_unlock().unwrap().state,
            AccountState::SignedOut
        );
        let retried = start.elapsed();
        assert_eq!(
            store.calls(),
            [
                Call::Read(SESSION.into()),
                Call::Delete(ACCESS_0.into()),
                Call::Delete(REFRESH_0.into()),
                Call::Write(SESSION.into()),
            ]
        );
        assert_eq!(reopened.snapshot(), live.load_initial().unwrap());
        assert!(store.records()[1..].iter().all(Option::is_none));
        let [Some(raw), ..] = store.records() else {
            panic!("missing tombstone");
        };
        let cleaned: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(cleaned["cleanup"], json!([]));
        assert_eq!(cleaned["rev"], tombstone["rev"]);
        println!("N={retained} pending tombstone 1 read/2 mutations on refusal {refused:?}, 1 read/3 mutations on retry {retried:?}");
    }
}

#[test]
fn failed_sign_out_cleanup_remains_visible_when_reload_cannot_take_the_lease() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let alice = sign_in(&mut live, "alice");
    store
        .fail
        .lock()
        .unwrap()
        .push(Call::Delete(REFRESH_0.into()));
    assert_eq!(live.sign_out(), Err(AuthError::CredentialCleanup));
    let unavailable = live.snapshot().clone();
    let lease = store.memory.lease().unwrap();
    assert_eq!(live.load_initial(), Err(AuthError::CredentialCleanup));
    assert_eq!(live.snapshot(), &unavailable);
    assert_eq!(
        live.read_secret_for_header(ACCESS),
        Err(AuthError::CredentialCleanup)
    );
    drop(lease);
    assert_eq!(live.load_initial().unwrap().state, AccountState::SignedOut);
    assert_eq!(live.snapshot().generation, alice.generation + 1);
    assert!(store.records()[1..].iter().all(Option::is_none));
}

#[test]
fn reloading_a_cleared_store_advances_the_live_account_generation() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let alice = sign_in(&mut live, "alice");
    let lease = store.memory.lease().unwrap();
    for key in KEYS {
        lease.write_credential(key, None).unwrap();
    }
    drop(lease);
    let empty = live.load_initial().unwrap();
    assert_eq!(empty.state, AccountState::SignedOut);
    assert_eq!(empty.generation, alice.generation + 1);
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn busy_callback_reuses_the_exchanged_payload_and_expiry() {
    let idp = fixture(FaultConfig::default());
    let dir = private_tempdir();
    let open = || oauth_file(dir.path());
    let backend = open();
    let (received, exchanged) = mpsc::channel();
    let (resume, proceed) = mpsc::channel();
    let transport = PausedExchange {
        inner: LoopbackHttpTransport,
        received,
        resume: proceed,
    };
    let mut live = AuthSessionController::new(config(&idp), &backend, transport).unwrap();
    let flight = live.begin_sign_in().unwrap();
    let reply = callback(&flight, "alice");
    let blocker = open();
    std::thread::scope(|scope| {
        let completion =
            scope.spawn(|| live.complete_callback(flight.nonce_generation, reply.as_str()));
        exchanged.recv_timeout(CHANNEL_WAIT).unwrap();
        let guard = blocker.lease().unwrap();
        resume.send(()).unwrap();
        assert_eq!(completion.join().unwrap(), Err(AuthError::StorageBusy));
        drop(guard);
    });
    assert_eq!(log(&idp)["token_count"], 1);
    assert!(!dir.path().join(".oauth~").join(SESSION).exists());
    let ready_at = SystemTime::now();
    std::thread::sleep(Duration::from_millis(1050));
    let mut substituted = reply.clone();
    substituted
        .query_pairs_mut()
        .clear()
        .extend_pairs(reply.query_pairs().filter(|(name, _)| name != "code"))
        .append_pair("code", "substituted-code");
    assert_eq!(
        live.complete_callback(flight.nonce_generation, substituted.as_str()),
        Err(AuthError::InvalidCallback)
    );
    assert!(
        live.complete_callback(flight.nonce_generation, reply.as_str())
            .unwrap()
            .ok
    );
    assert_eq!(log(&idp)["token_count"], 1);
    let raw = open()
        .lease()
        .unwrap()
        .read_credential(SESSION)
        .unwrap()
        .unwrap();
    let record: Value = serde_json::from_str(&raw).unwrap();
    let expires: Duration = serde_json::from_value(record["expires_at"].clone()).unwrap();
    assert!(expires <= ready_at.duration_since(UNIX_EPOCH).unwrap() + Duration::from_secs(3600));
    assert_eq!(live.snapshot().subject, "alice");
}

#[test]
fn shared_memory_handle_stops_waiting_for_a_held_lease() {
    let idp = fixture(FaultConfig::default());
    let store = OAuthMemoryStore::new();
    let mut live = AuthSessionController::new(config(&idp), &store, LoopbackHttpTransport).unwrap();
    let lease = store.lease().unwrap();
    let (result, completed) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| result.send(live.begin_sign_in().map(|_| ())).unwrap());
        let outcome = completed.recv_timeout(Duration::from_secs(5));
        drop(lease);
        assert_eq!(outcome, Ok(Err(AuthError::StorageBusy)));
    });
    assert!(live.begin_sign_in().is_ok());
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
struct ObservedFile {
    file: OAuthFileStore,
    release_early: bool,
    before_lease: Mutex<Option<SyncSender<()>>>,
    before_session_write: Mutex<Option<(SyncSender<()>, Receiver<()>)>>,
    after_refresh_stage: Mutex<Option<(SyncSender<()>, Receiver<()>)>>,
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
impl ObservedFile {
    fn new(file: OAuthFileStore) -> Self {
        Self {
            file,
            release_early: false,
            before_lease: Mutex::default(),
            before_session_write: Mutex::default(),
            after_refresh_stage: Mutex::default(),
        }
    }
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
impl TypedBackend for ObservedFile {
    fn read_typed(&self, name: &str) -> Result<Option<String>, SecretError> {
        self.file.read_typed(name)
    }

    fn write_typed(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        self.file.write_typed(name, value)
    }
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
impl LeasedBackend for ObservedFile {
    fn lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        if let Some(started) = self.before_lease.lock().unwrap().take() {
            started.send(()).unwrap();
        }
        Ok(ObservedLease {
            store: self,
            lease: (!self.release_early).then_some(self.file.lease()?),
        })
    }

    fn try_lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        Ok(ObservedLease {
            store: self,
            lease: (!self.release_early).then_some(self.file.try_lease()?),
        })
    }

    fn try_flight(&self, name: &str) -> Result<exact_secrets::Flight, SecretError> {
        self.file.try_flight(name)
    }
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
struct ObservedLease<'a, L> {
    store: &'a ObservedFile,
    lease: Option<L>,
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
impl<L: CredentialLease> ObservedLease<'_, L> {
    // The seed releases the operation's lease and locks separately for each I/O.
    fn with<T>(
        &self,
        io: impl FnOnce(&dyn CredentialLease) -> Result<T, SecretError>,
    ) -> Result<T, SecretError> {
        match &self.lease {
            Some(lease) => io(lease),
            None => io(&self.store.file.lease()?),
        }
    }
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
impl<L: CredentialLease> CredentialLease for ObservedLease<'_, L> {
    fn read_credential(&self, name: &str) -> Result<Option<String>, SecretError> {
        self.with(|lease| lease.read_credential(name))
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
        if let Some(raw) = value.filter(|_| name == SESSION) {
            if let Some((entered, proceed)) = self.store.before_session_write.lock().unwrap().take()
            {
                let record: Value = serde_json::from_str(raw).unwrap();
                assert_eq!(record["state"], "signed_out");
                entered.send(()).unwrap();
                proceed.recv_timeout(CHANNEL_WAIT).unwrap();
            }
        }
        let installed = self.with(|lease| lease.write_credential_if(name, value, permit))?;
        if installed && matches!(name, REFRESH_0 | REFRESH_1) {
            if let Some((staged, proceed)) = self.store.after_refresh_stage.lock().unwrap().take() {
                staged.send(()).unwrap();
                proceed.recv_timeout(CHANNEL_WAIT).unwrap();
            }
        }
        Ok(installed)
    }

    fn confirm_durability(&self) -> Result<(), SecretError> {
        self.with(|lease| lease.confirm_durability())
    }
}

#[test]
fn omitted_refresh_hash_cannot_expose_the_refresh_token_as_identity() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    sign_in(&mut controller(&idp, &store), "alice");
    let [Some(raw), _, Some(refresh), ..] = store.records() else {
        panic!("fixture did not commit a refresh token");
    };
    let mut damaged: Value = serde_json::from_str(&raw).unwrap();
    damaged["subject"] = json!(refresh);
    damaged.as_object_mut().unwrap().remove("refresh_hash");
    store
        .memory
        .lease()
        .unwrap()
        .write_credential(SESSION, Some(&damaged.to_string()))
        .unwrap();
    let before = store.records();
    let mut reopened = controller(&idp, &store);
    assert!(matches!(
        reopened.load_initial(),
        Err(AuthError::CredentialRecovery)
    ));
    assert_eq!(reopened.snapshot().state, AccountState::Unavailable);
    assert_redacted(&format!("{:?}", reopened.snapshot()), &[&refresh]).unwrap();
    assert!(store.records() == before);
}

#[test]
fn ordinary_secrets_are_disjoint_and_do_not_wait_for_oauth() {
    let memory = OAuthMemoryStore::new();
    fn check(store: &impl LeasedBackend) {
        for name in [".token", ".oauth"] {
            store.write_typed(name, Some(name)).unwrap();
        }
        let lease = store.lease().unwrap();
        for key in [ACCESS_0, REFRESH_0, SESSION] {
            lease.write_credential(key, Some("oauth")).unwrap();
            store.write_typed(key, Some("ordinary")).unwrap();
            assert_eq!(store.read_typed(key).unwrap().as_deref(), Some("ordinary"));
            store.write_typed(key, None).unwrap();
            assert_eq!(store.read_typed(key).unwrap(), None);
            assert_eq!(
                lease.read_credential(key).unwrap().as_deref(),
                Some("oauth")
            );
        }
        for name in [".token", ".oauth"] {
            assert_eq!(store.read_typed(name).unwrap().as_deref(), Some(name));
        }
        for key in [".lease~", ".oauth/auth.session", ".oauth\\auth.session"] {
            assert!(matches!(
                store.read_typed(key),
                Err(SecretError::InvalidName(_))
            ));
            assert!(matches!(
                store.write_typed(key, Some("replacement")),
                Err(SecretError::InvalidName(_))
            ));
        }
    }
    check(&memory);
    #[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
    {
        let dir = private_tempdir();
        let ordinary = LoggedFileBackend::new(dir.path(), Default::default());
        ordinary.write_typed(SESSION, Some("ordinary")).unwrap();
        assert!(!dir.path().join(".oauth~").exists());
        assert!(!dir.path().join(".ready~").exists());
        assert!(!dir.path().join(".lease~").exists());
        check(&ordinary.oauth_store().unwrap());
        assert!(dir.path().join(".oauth~/.lease~").is_file());
        assert!(dir.path().join(".oauth~/auth.session").is_file());
        assert!(!dir.path().join(SESSION).exists());
    }
}

#[test]
fn signed_out_flight_cannot_survive_another_login_and_sign_out() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut a = controller(&idp, &store);
    let mut b = controller(&idp, &store);
    a.load_initial().unwrap();
    let flight = a.begin_sign_in().unwrap();
    let late = callback(&flight, "alice");
    sign_in(&mut b, "bob");
    b.sign_out().unwrap();

    let records = store.records();
    assert_eq!(
        a.complete_callback(flight.nonce_generation, late.as_str()),
        Err(AuthError::StaleGeneration)
    );
    assert!(store.records() == records);
    assert_eq!(a.snapshot().state, AccountState::SignedOut);
    assert_eq!(
        controller(&idp, &store).load_initial().unwrap(),
        b.snapshot()
    );
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn independent_file_handles_preserve_bob_across_a_stale_sign_out() {
    callback_during_sign_out(false).unwrap();
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn seeded_early_lease_drop_allows_a_second_callback_to_commit() {
    assert_eq!(
        callback_during_sign_out(true),
        Err("callback committed while sign-out was paused")
    );
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
fn callback_during_sign_out(release_early: bool) -> Result<(), &'static str> {
    let idp = fixture(FaultConfig::default());
    let dir = private_tempdir();
    let open = || oauth_file(dir.path());
    let a_store = ObservedFile {
        release_early,
        ..ObservedFile::new(open())
    };
    let b_store = open();
    let mut a = AuthSessionController::new(config(&idp), &a_store, LoopbackHttpTransport).unwrap();
    let mut b = AuthSessionController::new(config(&idp), &b_store, LoopbackHttpTransport).unwrap();
    assert_eq!(sign_in(&mut a, "alice").generation, 1);
    b.load_initial().unwrap();
    let flight = b.begin_sign_in().unwrap();
    let reply = callback(&flight, "bob");
    let (entered, paused) = mpsc::sync_channel(0);
    let (resume, proceed) = mpsc::sync_channel(0);
    *a_store.before_session_write.lock().unwrap() = Some((entered, proceed));
    let completion = std::thread::scope(|scope| {
        let sign_out = scope.spawn(|| a.sign_out());
        paused.recv_timeout(CHANNEL_WAIT).unwrap();
        let started = Instant::now();
        let completion = b.complete_callback(flight.nonce_generation, reply.as_str());
        let elapsed = started.elapsed();
        let record = std::fs::read_to_string(dir.path().join(".oauth~").join(SESSION)).unwrap();
        resume.send(()).unwrap();
        sign_out.join().unwrap().unwrap();
        assert!(elapsed < Duration::from_secs(5));
        let record: Value = serde_json::from_str(&record).unwrap();
        let expected = if completion.is_ok() { "bob" } else { "alice" };
        assert_eq!(record["subject"], expected);
        completion
    });
    if completion.is_ok() {
        return Err("callback committed while sign-out was paused");
    }
    assert_eq!(completion, Err(AuthError::StorageBusy));
    assert!(exact_auth_oauth::AuthOutcome::from(AuthError::StorageBusy).retryable);
    assert_eq!(
        b.complete_callback(flight.nonce_generation, reply.as_str()),
        Err(AuthError::StaleGeneration)
    );
    assert_eq!(log(&idp)["token_count"], 1);
    assert!(open()
        .lease()
        .unwrap()
        .read_credential(ACCESS_0)
        .unwrap()
        .is_none());
    assert!(open()
        .lease()
        .unwrap()
        .read_credential(REFRESH_0)
        .unwrap()
        .is_none());
    assert_eq!(b.load_initial().unwrap().state, AccountState::SignedOut);
    assert_eq!(sign_in(&mut b, "bob").generation, 3);
    let bob = b.read_secret_for_header(ACCESS).unwrap().unwrap();

    assert_eq!(a.sign_out(), Err(AuthError::StaleGeneration));
    assert_eq!(a.snapshot().generation, 2);
    assert_eq!(a.read_secret_for_header(ACCESS).unwrap(), None);
    assert!(b.read_secret_for_header(ACCESS).unwrap().as_ref() == Some(&bob));
    let reloaded = a.load_initial().unwrap();
    assert_eq!(reloaded.subject, "bob");
    assert_eq!(reloaded.generation, b.snapshot().generation);
    assert!(a.read_secret_for_header(ACCESS).unwrap().as_ref() == Some(&bob));
    Ok(())
}

#[test]
fn recreated_controller_refuses_old_callback_without_consuming_new_flight() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let first = controller(&idp, &store).begin_sign_in().unwrap();
    let late = callback(&first, "alice");
    let mut recreated = controller(&idp, &store);
    let next = recreated.begin_sign_in().unwrap();
    assert_eq!(
        recreated.complete_callback(first.nonce_generation, late.as_str()),
        Err(AuthError::StaleSignIn)
    );
    assert_eq!(log(&idp)["token_count"], 0);
    recreated
        .complete_callback(next.nonce_generation, callback(&next, "bob").as_str())
        .unwrap();
    assert_eq!(recreated.snapshot().subject, "bob");
    assert_eq!(log(&idp)["token_count"], 1);
}

#[test]
fn app_secret_with_slot_suffix_is_neither_overwritten_nor_available_as_a_header() {
    let idp = fixture(FaultConfig::default());
    let store = OAuthMemoryStore::new();
    store.write_typed("mail.0", Some("app-value")).unwrap();
    let config = AuthConfig {
        access_secret: "mail".into(),
        ..config(&idp)
    };
    let mut live = AuthSessionController::new(config, &store, LoopbackHttpTransport).unwrap();
    sign_in(&mut live, "alice");
    assert!(live.read_secret_for_header("mail").unwrap().unwrap() != "app-value");
    assert_eq!(live.read_secret_for_header("mail.0").unwrap(), None);
    assert!(store.read_typed("mail.0").unwrap().as_deref() == Some("app-value"));
}

#[test]
fn restore_refuses_credentials_in_identity_even_with_valid_hashes() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    sign_in(&mut controller(&idp, &store), "alice");
    let [Some(raw), Some(access), Some(refresh), ..] = store.records() else {
        panic!("fixture did not commit its session and credentials");
    };
    let (_, access) = access.split_once('\n').unwrap();
    let subject = r#""subject":"alice""#;
    assert_eq!(raw.matches(subject).count(), 1);
    for token in [access, &refresh] {
        let tampered = raw.replacen(subject, &format!(r#""subject":{}"#, json!(token)), 1);
        let tag = Sha256::new()
            .chain_update(&tampered)
            .chain_update(b"\n")
            .chain_update(access)
            .finalize();
        let credential = format!("{tag:x}\n{access}");
        store
            .memory
            .lease()
            .unwrap()
            .write_credential(SESSION, Some(&tampered))
            .unwrap();
        store
            .memory
            .lease()
            .unwrap()
            .write_credential(ACCESS_0, Some(&credential))
            .unwrap();
        let before = store.records();
        let mut live = controller(&idp, &store);
        let result = live.load_initial().map(|snapshot| snapshot.state);
        assert_redacted(
            &format!("{:?} {result:?}", live.snapshot()),
            &[access, &refresh],
        )
        .unwrap();
        assert_eq!(result, Err(AuthError::CredentialRecovery));
        assert_eq!(live.snapshot().state, AccountState::Unavailable);
        assert_eq!(live.retry_unlock(), Err(AuthError::CredentialRecovery));
        assert!(store.records() == before);
    }
}

#[test]
fn relaunch_with_changed_issuer_can_sign_out_the_same_binding() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    sign_in(&mut controller(&idp, &store), "alice");
    let changed = AuthConfig {
        issuer: "https://new-issuer.test".into(),
        ..config(&idp)
    };
    let mut reopened = AuthSessionController::new(changed, &store, LoopbackHttpTransport).unwrap();
    assert_eq!(reopened.load_initial(), Err(AuthError::CorruptSession));
    assert_eq!(
        reopened.read_secret_for_header(ACCESS),
        Err(AuthError::CorruptSession)
    );
    reopened.sign_out().unwrap();
    assert_eq!(
        reopened.load_initial().unwrap().state,
        AccountState::SignedOut
    );
    assert!(store.records()[1..].iter().all(Option::is_none));
}

#[test]
fn header_refuses_access_at_expiry_after_relaunch() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let config = config(&idp);
    let response = JsonReply(json!({
        "access_token": "fixture-access", "token_type": "Bearer", "expires_in": 1,
        "issuer": config.issuer, "subject": "alice",
    }));
    let mut live = AuthSessionController::new(config, &store, response).unwrap();
    let flight = live.begin_sign_in().unwrap();
    live.complete_callback(flight.nonce_generation, callback(&flight, "alice").as_str())
        .unwrap();
    let raw = store
        .memory
        .lease()
        .unwrap()
        .read_credential(SESSION)
        .unwrap()
        .unwrap();
    let login: Value = serde_json::from_str(&raw).unwrap();
    let expiry: Duration = serde_json::from_value(login["expires_at"].clone()).unwrap();
    let deadline = UNIX_EPOCH + expiry;
    if let Ok(remaining) = deadline.duration_since(SystemTime::now()) {
        std::thread::sleep(remaining + Duration::from_millis(5));
    }
    let mut fresh = controller(&idp, &store);
    assert_eq!(fresh.load_initial().unwrap(), live.snapshot());
    assert_eq!(
        fresh.read_secret_for_header(ACCESS),
        Err(AuthError::ExpiredToken)
    );
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn exchange_expiry_runs_while_callback_waits_for_the_file_lease() {
    for refresh in [false, true] {
        expired_replacement(refresh);
    }
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
fn expired_replacement(refresh: bool) {
    let idp = fixture(FaultConfig::default());
    let dir = private_tempdir();
    let open = || oauth_file(dir.path());
    let store = ObservedFile::new(open());
    let config = config(&idp);
    let mut response = json!({
        "access_token": "fixture-access", "token_type": "Bearer", "expires_in": 1,
        "issuer": config.issuer, "subject": "bob",
    });
    if refresh {
        response["refresh_token"] = json!("fixture-refresh");
    }
    let mut original =
        AuthSessionController::new(config.clone(), &store, LoopbackHttpTransport).unwrap();
    let alice = sign_in(&mut original, "alice");
    let access = original.read_secret_for_header(ACCESS).unwrap().unwrap();
    let (received, exchanged) = mpsc::channel();
    let (resume, proceed) = mpsc::channel();
    let transport = PausedExchange {
        inner: JsonReply(response),
        received,
        resume: proceed,
    };
    let mut live = AuthSessionController::new(config, &store, transport).unwrap();
    live.load_initial().unwrap();
    let before = open().lease().unwrap().read_credential(SESSION).unwrap();
    let flight = live.begin_sign_in().unwrap();
    let reply = callback(&flight, "bob");
    let blocker = open();
    let (started, waiting) = mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        let callback =
            scope.spawn(|| live.complete_callback(flight.nonce_generation, reply.as_str()));
        exchanged.recv_timeout(CHANNEL_WAIT).unwrap();
        let lease = blocker.lease().unwrap();
        *store.before_lease.lock().unwrap() = Some(started);
        resume.send(()).unwrap();
        waiting.recv_timeout(CHANNEL_WAIT).unwrap();
        std::thread::sleep(Duration::from_millis(1050));
        drop(lease);
        assert_eq!(callback.join().unwrap(), Err(AuthError::ExpiredToken));
    });
    assert_eq!(live.snapshot(), &alice);
    assert!(live.read_secret_for_header(ACCESS).unwrap().as_ref() == Some(&access));
    assert_eq!(
        open().lease().unwrap().read_credential(SESSION).unwrap(),
        before
    );
    for key in [ACCESS_1, REFRESH_1] {
        assert!(open()
            .lease()
            .unwrap()
            .read_credential(key)
            .unwrap()
            .is_none());
    }
    assert!(live.begin_sign_in().is_ok());
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn seeded_expiry_during_staging_preserves_the_committed_records() {
    for (replacing, refresh) in [(true, true), (true, false), (false, true)] {
        let idp = fixture(FaultConfig::default());
        let dir = private_tempdir();
        let store = ObservedFile::new(oauth_file(dir.path()));
        let settings = config(&idp);
        let mut original =
            AuthSessionController::new(settings.clone(), &store, LoopbackHttpTransport).unwrap();
        if replacing {
            sign_in(&mut original, "alice");
        }
        let access = original.read_secret_for_header(ACCESS).unwrap();
        let mut response = json!({
            "access_token": "fixture-access", "token_type": "Bearer", "expires_in": 2,
            "issuer": settings.issuer, "subject": "bob",
        });
        if refresh {
            response["refresh_token"] = json!("fixture-refresh");
        }
        let mut live = AuthSessionController::new(settings, &store, JsonReply(response)).unwrap();
        let prior = live.load_initial().unwrap().clone();
        let records = || {
            let lease = store.file.lease().unwrap();
            KEYS.map(|name| lease.read_credential(name).unwrap())
        };
        let before = records();
        let flight = live.begin_sign_in().unwrap();
        let reply = callback(&flight, "bob");
        let (staged, entered) = mpsc::sync_channel(0);
        let (resume, proceed) = mpsc::sync_channel(0);
        *store.after_refresh_stage.lock().unwrap() = Some((staged, proceed));
        std::thread::scope(|scope| {
            let callback =
                scope.spawn(|| live.complete_callback(flight.nonce_generation, reply.as_str()));
            entered.recv_timeout(CHANNEL_WAIT).unwrap();
            let slot = if replacing {
                [ACCESS_1, REFRESH_1]
            } else {
                [ACCESS_0, REFRESH_0]
            };
            let path = dir.path().join(".oauth~");
            assert!(path.join(slot[0]).is_file());
            assert_eq!(path.join(slot[1]).is_file(), refresh);
            std::thread::sleep(Duration::from_millis(2050));
            resume.send(()).unwrap();
            assert_eq!(callback.join().unwrap(), Err(AuthError::ExpiredToken));
        });
        assert_eq!(live.snapshot(), &prior);
        assert!(live.read_secret_for_header(ACCESS).unwrap() == access);
        assert!(records() == before);
        let mut cold =
            AuthSessionController::new(config(&idp), &store, LoopbackHttpTransport).unwrap();
        assert_eq!(cold.load_initial().unwrap(), &prior);
        assert!(live.begin_sign_in().is_ok());
    }
}

#[test]
fn sign_in_recovers_or_reports_indeterminate_after_metadata_rename() {
    for persistent in [false, true] {
        let idp = fixture(FaultConfig::default());
        let store = Store::new();
        let mut live = controller(&idp, &store);
        let alice = sign_in(&mut live, "alice");
        let flight = live.begin_sign_in().unwrap();
        let reply = callback(&flight, "bob");
        *store.fail_after_write.lock().unwrap() = Some(Call::Write(SESSION.into()));
        *store.fail_confirmation.lock().unwrap() = persistent;
        let result = live.complete_callback(flight.nonce_generation, reply.as_str());
        assert_eq!(*store.confirmations.lock().unwrap(), 1);
        let records = store.records();
        let metadata: Value = serde_json::from_str(records[0].as_ref().unwrap()).unwrap();
        assert_eq!(metadata["subject"], "bob");
        let mut fresh = controller(&idp, &store);
        if persistent {
            assert_eq!(result, Err(AuthError::StorageIndeterminate));
            assert_eq!(live.snapshot(), &alice);
            assert_eq!(
                live.read_secret_for_header(ACCESS),
                Err(AuthError::StaleGeneration)
            );
            assert_eq!(fresh.load_initial(), Err(AuthError::StorageIndeterminate));
            assert_eq!(fresh.snapshot().state, AccountState::Unavailable);
            assert!(store.records() == records);
            *store.fail_confirmation.lock().unwrap() = false;
            assert_eq!(live.retry_unlock().unwrap().subject, "bob");
            assert!(store.records()[1..3].iter().all(Option::is_none));
        } else {
            assert!(result.unwrap().ok);
            assert_eq!(live.snapshot().subject, "bob");
        }
        assert_eq!(fresh.load_initial().unwrap(), live.snapshot());
        assert!(fresh.read_secret_for_header(ACCESS).unwrap().is_some());
        assert_eq!(log(&idp)["token_count"], 2);
    }
}

#[test]
fn sign_out_waits_for_metadata_durability_before_deleting_slots() {
    for (persistent, retry_sign_out) in [(false, false), (true, false), (true, true)] {
        let idp = fixture(FaultConfig::default());
        let store = Store::new();
        let mut live = controller(&idp, &store);
        sign_in(&mut live, "alice");
        let records = store.records();
        let pending = live.begin_sign_in().unwrap();
        let reply = callback(&pending, "bob");
        *store.fail_after_write.lock().unwrap() = Some(Call::Write(SESSION.into()));
        *store.fail_confirmation.lock().unwrap() = persistent;
        let result = live.sign_out();
        assert_eq!(*store.confirmations.lock().unwrap(), 1);
        let after = store.records();
        let metadata: Value = serde_json::from_str(after[0].as_ref().unwrap()).unwrap();
        assert_eq!(metadata["state"], "signed_out");
        assert_eq!(metadata["rev"], 2);
        assert_eq!(live.snapshot().generation, if persistent { 1 } else { 2 });
        assert_eq!(
            live.complete_callback(pending.nonce_generation, reply.as_str()),
            Err(AuthError::NoPendingSignIn)
        );
        assert_eq!(log(&idp)["token_count"], 1);
        let mut fresh = controller(&idp, &store);
        if persistent {
            assert_eq!(result, Err(AuthError::StorageIndeterminate));
            assert_eq!(live.snapshot().subject, "alice");
            assert_eq!(
                live.read_secret_for_header(ACCESS),
                Err(AuthError::StaleGeneration)
            );
            assert!(after[1..] == records[1..]);
            assert_eq!(fresh.load_initial(), Err(AuthError::StorageIndeterminate));
            assert_eq!(fresh.snapshot().state, AccountState::Unavailable);
            *store.fail_confirmation.lock().unwrap() = false;
            if retry_sign_out {
                live.sign_out().unwrap();
            } else {
                live.retry_unlock().unwrap();
            }
            assert_eq!(fresh.retry_unlock().unwrap(), live.snapshot());
            assert_eq!(
                controller(&idp, &store).load_initial().unwrap(),
                live.snapshot()
            );
            assert_eq!(
                serde_json::from_str::<Value>(store.records()[0].as_ref().unwrap()).unwrap()["rev"],
                2
            );
            assert_eq!(live.snapshot().generation, 2);
        } else {
            assert!(result.unwrap().ok);
            assert_eq!(live.snapshot().state, AccountState::SignedOut);
            assert_eq!(fresh.load_initial().unwrap(), live.snapshot());
        }
        assert!(store.records()[1..].iter().all(Option::is_none));
        assert_eq!(fresh.read_secret_for_header(ACCESS).unwrap(), None);
    }
}

#[test]
fn replacement_cleanup_failure_leaves_bob_available_across_restart() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let alice = sign_in(&mut live, "alice");
    let alice_access = live.read_secret_for_header(ACCESS).unwrap().unwrap();
    let alice_refresh = store.records()[2].clone().unwrap();
    *store.fail.lock().unwrap() = vec![Call::Delete(REFRESH_0.into()); 2];
    let bob = sign_in(&mut live, "bob");
    assert_eq!(bob.subject, "bob");
    assert_eq!(bob.generation, alice.generation + 1);
    let access = live.read_secret_for_header(ACCESS).unwrap().unwrap();
    assert!(access != alice_access);
    assert!(store.records()[2].as_ref() == Some(&alice_refresh));
    drop(live);
    let mut reopened = controller(&idp, &store);
    assert_eq!(reopened.load_initial().unwrap(), &bob);
    assert!(store.records()[2].as_ref() == Some(&alice_refresh));
    let mut me = agent()
        .get(&format!("{}/api/me", idp.issuer()))
        .header(
            "Authorization",
            &format!(
                "Bearer {}",
                reopened.read_secret_for_header(ACCESS).unwrap().unwrap()
            ),
        )
        .call()
        .unwrap();
    assert_eq!(
        me.body_mut().read_to_string().unwrap(),
        r#"{"subject":"bob"}"#
    );
    reopened.sign_out().unwrap();
    assert!(store.records()[1..].iter().all(Option::is_none));
}

#[test]
fn memory_debug_redacts_app_and_oauth_values_even_while_locked() {
    let idp = fixture(FaultConfig::default());
    let store = OAuthMemoryStore::new();
    store
        .write_typed("private", Some("app-fixture-value"))
        .unwrap();
    let mut live = AuthSessionController::new(config(&idp), &store, LoopbackHttpTransport).unwrap();
    sign_in(&mut live, "alice");
    let access = live.read_secret_for_header(ACCESS).unwrap().unwrap();
    let refresh = store
        .lease()
        .unwrap()
        .read_credential(REFRESH_0)
        .unwrap()
        .unwrap();
    for locked in [false, true] {
        store.set_locked(locked);
        for diagnostic in [format!("{store:?}"), format!("{store:#?}")] {
            assert_redacted(&diagnostic, &[&access, &refresh, "app-fixture-value"]).unwrap();
        }
    }
}

#[test]
fn restore_refuses_another_schema_version_and_the_old_record_shape() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    sign_in(&mut controller(&idp, &store), "alice");
    let [Some(raw), ..] = store.records() else {
        panic!("missing login")
    };
    let mut record: Value = serde_json::from_str(&raw).unwrap();
    for version in [2, 3] {
        record["v"] = json!(version);
        store
            .memory
            .lease()
            .unwrap()
            .write_credential(SESSION, Some(&record.to_string()))
            .unwrap();
        assert_eq!(
            controller(&idp, &store).load_initial(),
            Err(AuthError::CorruptSession)
        );
    }
    record["v"] = json!(1);
    let fields = record.as_object_mut().unwrap();
    let revision = fields.remove("rev").unwrap();
    fields.insert("generation".into(), revision);
    store
        .memory
        .lease()
        .unwrap()
        .write_credential(SESSION, Some(&record.to_string()))
        .unwrap();
    assert_eq!(
        controller(&idp, &store).load_initial(),
        Err(AuthError::CorruptSession)
    );
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
mod file_lease {
    use super::*;
    use std::{
        fs,
        path::Path,
        process::{Command, Output},
    };

    const STORE: &str = "EXACT_AUTH_LEASE_TEST_STORE";

    fn probe(dir: &Path) -> Output {
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "regressions::file_lease::logged_file_lease_is_exclusive_between_processes",
            ])
            .env(STORE, dir)
            .output()
            .unwrap()
    }

    #[test]
    fn another_thread_acquires_the_lease_only_after_the_first_handle_releases_it() {
        let dir = private_tempdir();
        let first = oauth_file(dir.path());
        let second = oauth_file(dir.path().join("."));
        let lease = first.lease().unwrap();
        let (attempt, started) = mpsc::sync_channel(0);
        let (result, completed) = mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                attempt.send(()).unwrap();
                result.send(second.lease().map(|_| ())).unwrap();
            });
            started.recv_timeout(CHANNEL_WAIT).unwrap();
            assert_eq!(
                completed.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            drop(lease);
            completed.recv_timeout(CHANNEL_WAIT).unwrap().unwrap();
        });
    }

    #[test]
    fn held_file_lease_returns_busy_within_the_wait_bound() {
        let dir = private_tempdir();
        let first = oauth_file(dir.path());
        let second = oauth_file(dir.path());
        let lease = first.lease().unwrap();
        let (result, completed) = mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| result.send(second.lease().map(|_| ())).unwrap());
            let outcome = completed.recv_timeout(Duration::from_secs(5));
            drop(lease);
            assert_eq!(outcome, Ok(Err(SecretError::Busy)));
        });
        assert!(second.lease().is_ok());
    }

    #[test]
    fn logged_file_lease_is_exclusive_between_processes() {
        if let Some(dir) = std::env::var_os(STORE) {
            let file = fs::File::open(Path::new(&dir).join(".oauth~")).unwrap();
            match file.try_lock() {
                Err(fs::TryLockError::WouldBlock) => return,
                Ok(()) => panic!("another process acquired the held store lease"),
                Err(error) => panic!("lease probe failed: {error}"),
            }
        }

        let dir = private_tempdir();
        let backend = oauth_file(dir.path());
        let lease = backend.lease().unwrap();
        let result = probe(dir.path());
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        drop(lease);
        let reopened = oauth_file(dir.path());
        let _lease = reopened.lease().unwrap();
        assert!(probe(dir.path()).status.success());
    }

    #[test]
    fn seeded_missing_file_lock_is_detected_by_the_other_process() {
        let dir = private_tempdir();
        // A fork in another test can briefly inherit a previously held file lock.
        // Build the unlocked fixture without ever acquiring its lease.
        let oauth = dir.path().join(".oauth~");
        fs::create_dir(&oauth).unwrap();
        let result = probe(dir.path());
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout)
            .contains("another process acquired the held store lease"));
    }
}

#[test]
fn load_reports_a_lock_after_cleanup_failed() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    sign_in(&mut live, "alice");
    store
        .fail
        .lock()
        .unwrap()
        .push(Call::Delete(REFRESH_0.into()));
    assert_eq!(live.sign_out(), Err(AuthError::CredentialCleanup));
    let before = store.records();

    store.memory.set_locked(true);
    let mut cold = controller(&idp, &store);
    assert_eq!(cold.load_initial().unwrap().state, AccountState::Locked);
    assert_eq!(live.load_initial().unwrap().state, AccountState::Locked);
    assert_eq!(live.snapshot().error, cold.snapshot().error);
    assert_eq!(live.snapshot().generation, 2);
    store.memory.set_locked(false);
    assert!(store.records() == before);
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn load_reports_a_corrupt_session_file_after_cleanup_failed() {
    use std::fs;
    let idp = fixture(FaultConfig::default());
    let dir = private_tempdir();
    let backend = oauth_file(dir.path());
    let oauth = dir.path().join(".oauth~");
    let mut live =
        AuthSessionController::new(config(&idp), &backend, LoopbackHttpTransport).unwrap();
    sign_in(&mut live, "alice");
    let refresh = oauth.join(REFRESH_0);
    fs::remove_file(&refresh).unwrap();
    fs::create_dir(&refresh).unwrap();
    assert_eq!(live.sign_out(), Err(AuthError::CredentialCleanup));

    fs::write(oauth.join(SESSION), "{").unwrap();
    let mut cold =
        AuthSessionController::new(config(&idp), &backend, LoopbackHttpTransport).unwrap();
    assert_eq!(cold.load_initial(), Err(AuthError::CorruptSession));
    assert_eq!(live.load_initial(), Err(AuthError::CorruptSession));
    assert_eq!(live.snapshot().state, cold.snapshot().state);
    assert_eq!(live.snapshot().error, cold.snapshot().error);
    assert_eq!(live.snapshot().generation, 2);
    assert!(refresh.is_dir());
    assert_eq!(fs::read_to_string(oauth.join(SESSION)).unwrap(), "{");
}

#[test]
fn lock_during_slot_cleanup_is_retained_as_a_lock_error() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    sign_in(&mut live, "alice");
    *store.lock_on_write.lock().unwrap() = Some(Call::Delete(ACCESS_0.into()));
    assert_eq!(live.sign_out(), Err(AuthError::Locked));
    let mut cold = controller(&idp, &store);
    assert_eq!(cold.load_initial().unwrap().state, AccountState::Locked);
    assert_eq!(live.snapshot().error, cold.snapshot().error);
    store.memory.set_locked(false);
    assert!(store.records()[1..3].iter().all(Option::is_some));
    assert_eq!(live.retry_unlock().unwrap(), cold.retry_unlock().unwrap());
    assert_eq!(live.snapshot().state, AccountState::SignedOut);
    assert!(store.records()[1..].iter().all(Option::is_none));
}

#[test]
fn authorization_credentials_cannot_become_account_identity() {
    struct Echo<'a> {
        field: &'a str,
        issuer: &'a str,
        echoed: &'a std::cell::RefCell<String>,
    }
    impl TokenTransport for Echo<'_> {
        fn exchange(&self, _: &Url, form: &str) -> Result<TokenResponse, AuthError> {
            let value = url::form_urlencoded::parse(form.as_bytes())
                .find(|(name, _)| name == self.field)
                .unwrap()
                .1
                .into_owned();
            let reply = json!({
                "token_type": "Bearer", "access_token": "fixture-access",
                "issuer": self.issuer, "subject": format!("account-{value}"),
            });
            self.echoed.replace(value);
            TokenResponse::from_json(reply.to_string().as_bytes())
        }
    }

    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    for field in ["code", "code_verifier"] {
        let echoed = std::cell::RefCell::new(String::new());
        let mut live = AuthSessionController::new(
            config(&idp),
            &store,
            Echo {
                field,
                issuer: idp.issuer(),
                echoed: &echoed,
            },
        )
        .unwrap();
        let pending = live.begin_sign_in().unwrap();
        let reply = callback(&pending, "alice");
        store.calls();
        let result = live.complete_callback(pending.nonce_generation, reply.as_str());
        assert_eq!(result, Err(AuthError::InvalidTokenResponse));
        assert_redacted(
            &format!("{:?} {result:?}", live.snapshot()),
            &[&echoed.borrow()],
        )
        .unwrap();
        assert_eq!(live.snapshot().state, AccountState::SignedOut);
        assert_eq!(store.calls(), [Call::Read(SESSION.into())]);
        assert!(store.records().iter().all(Option::is_none));
    }
}

#[test]
fn only_the_issuing_client_can_restore_the_bearer() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let account = sign_in(&mut live, "alice");
    let records = store.records();
    let mut other = AuthSessionController::new(
        AuthConfig {
            client_id: "other client".into(),
            ..config(&idp)
        },
        &store,
        LoopbackHttpTransport,
    )
    .unwrap();
    assert_eq!(other.load_initial(), Err(AuthError::CredentialRecovery));
    assert_eq!(other.snapshot().state, AccountState::Unavailable);
    assert_eq!(
        other.read_secret_for_header(ACCESS),
        Err(AuthError::CredentialRecovery)
    );
    assert!(store.records() == records);
    let mut same = controller(&idp, &store);
    assert_eq!(same.load_initial().unwrap(), &account);
    assert!(same.read_secret_for_header(ACCESS).unwrap().is_some());

    let mut legacy: Value = serde_json::from_str(records[0].as_ref().unwrap()).unwrap();
    assert_eq!(
        legacy.as_object_mut().unwrap().remove("client_id"),
        Some(json!(config(&idp).client_id))
    );
    store
        .memory
        .lease()
        .unwrap()
        .write_credential(SESSION, Some(&legacy.to_string()))
        .unwrap();
    let mut reopened = controller(&idp, &store);
    assert_eq!(reopened.load_initial(), Err(AuthError::CredentialRecovery));
    assert_eq!(
        reopened.read_secret_for_header(ACCESS),
        Err(AuthError::CredentialRecovery)
    );
    reopened.sign_out().unwrap();
    assert!(store.records()[1..].iter().all(Option::is_none));
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn relative_file_store_remains_bound_across_callback_leases() {
    const CHILD: &str = "EXACT_AUTH_RELATIVE_CALLBACK_TEST";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "regressions::relative_file_store_remains_bound_across_callback_leases",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    }
    let idp = fixture(FaultConfig::default());
    let temp = private_tempdir();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    for dir in [&first, &second] {
        std::fs::create_dir(dir).unwrap();
    }
    std::env::set_current_dir(&first).unwrap();
    let backend = oauth_file("secrets");
    let mut live =
        AuthSessionController::new(config(&idp), &backend, LoopbackHttpTransport).unwrap();
    live.load_initial().unwrap();
    let flight = live.begin_sign_in().unwrap();
    let reply = callback(&flight, "alice");
    std::env::set_current_dir(&second).unwrap();
    assert!(
        live.complete_callback(flight.nonce_generation, reply.as_str())
            .unwrap()
            .ok
    );
    let first_store = oauth_file(first.join("secrets"));
    let mut cold =
        AuthSessionController::new(config(&idp), &first_store, LoopbackHttpTransport).unwrap();
    assert_eq!(cold.load_initial().unwrap(), live.snapshot());
    assert!(cold.read_secret_for_header(ACCESS).unwrap().is_some());
    let clone = backend.clone();
    assert!(clone
        .lease()
        .unwrap()
        .read_credential(SESSION)
        .unwrap()
        .is_some());
    assert!(!second.join("secrets").exists());
    std::env::set_current_dir(temp.path()).unwrap();
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn restore_unlinks_unreadable_inactive_refresh_in_a_writable_directory() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let idp = fixture(FaultConfig::default());
    let dir = private_tempdir();
    let backend = oauth_file(dir.path());
    let oauth = dir.path().join(".oauth~");
    let mut live =
        AuthSessionController::new(config(&idp), &backend, LoopbackHttpTransport).unwrap();
    sign_in(&mut live, "alice");
    let old = oauth.join(REFRESH_0);
    let inactive = fs::read(&old).unwrap();
    let bob = sign_in(&mut live, "bob");
    assert!(!old.exists());
    // Recreate an inactive slot left behind by a crash after the metadata commit.
    fs::write(&old, inactive).unwrap();
    fs::set_permissions(&old, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(backend.lease().unwrap().read_credential(REFRESH_0).is_err());
    let mut cold =
        AuthSessionController::new(config(&idp), &backend, LoopbackHttpTransport).unwrap();
    assert_eq!(cold.load_initial().unwrap(), &bob);
    assert!(!old.exists());
    assert!(cold.read_secret_for_header(ACCESS).unwrap().is_some());
}
