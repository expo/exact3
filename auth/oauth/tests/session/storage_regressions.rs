use super::*;

#[test]
fn seeded_definite_first_metadata_write_refusal_allows_callback_replay() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let pending = live.begin_sign_in().unwrap();
    let url = callback(&pending, "alice");
    store.fail.lock().unwrap().push(Call::Write(SESSION.into()));
    assert_eq!(
        live.complete_callback(pending.nonce_generation, url.as_str()),
        Err(AuthError::Storage)
    );
    assert_eq!(live.snapshot().state, AccountState::SignedOut);
    assert!(store.records().iter().all(Option::is_none));
    assert_eq!(log(&idp)["token_count"], 1);
    assert!(
        live.complete_callback(pending.nonce_generation, url.as_str())
            .unwrap()
            .ok
    );
    assert_eq!(live.snapshot().subject, "alice");
    assert_eq!(log(&idp)["token_count"], 1);
}
#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
use std::fs;

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn seeded_exposed_credential_directory_cannot_restore_an_account() {
    use std::os::unix::fs::PermissionsExt;
    let idp = fixture(FaultConfig::default());
    let root = private_tempdir();
    let store = oauth_file(root.path());
    let mut live = AuthSessionController::new(config(&idp), &store, LoopbackHttpTransport).unwrap();
    sign_in(&mut live, "alice");
    let directory = root.path().join(".oauth~");
    let files = [SESSION, ACCESS_0, REFRESH_0].map(|key| directory.join(key));
    let records = files.each_ref().map(|path| fs::read(path).unwrap());
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o770)).unwrap();

    let store = oauth_file(root.path());
    let mut cold = AuthSessionController::new(config(&idp), &store, LoopbackHttpTransport).unwrap();
    assert_eq!(cold.load_initial(), Err(AuthError::Storage));
    assert_eq!(cold.snapshot().state, AccountState::Unavailable);
    assert_eq!(cold.read_secret_for_header(ACCESS), Err(AuthError::Storage));
    assert!(cold.snapshot().subject.is_empty());
    assert_eq!(
        directory.metadata().unwrap().permissions().mode() & 0o777,
        0o770
    );
    assert!(files.each_ref().map(|path| fs::read(path).unwrap()) == records);
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn seeded_replaced_directory_cannot_receive_an_open_sign_in() {
    let idp = fixture(FaultConfig::default());
    let root = private_tempdir();
    let path = root.path().join(".oauth~");
    let moved = root.path().join("moved");
    let store = oauth_file(root.path());
    let clone = store.clone();
    let mut live = AuthSessionController::new(config(&idp), &clone, LoopbackHttpTransport).unwrap();
    let pending = live.begin_sign_in().unwrap();
    let reply = callback(&pending, "alice");
    fs::rename(&path, &moved).unwrap();
    fs::create_dir(&path).unwrap();

    assert_eq!(
        live.complete_callback(pending.nonce_generation, reply.as_str()),
        Err(AuthError::Storage)
    );
    assert_eq!(live.snapshot().state, AccountState::SignedOut);
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
    assert!(matches!(store.lease(), Err(SecretError::Io(_))));
    assert!(!moved.join(SESSION).exists());

    fs::remove_dir(&path).unwrap();
    fs::rename(&moved, &path).unwrap();
    assert!(
        live.complete_callback(pending.nonce_generation, reply.as_str())
            .unwrap()
            .ok
    );
    assert_eq!(live.snapshot().generation, 1);
    assert_eq!(log(&idp)["token_count"], 1);
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn seeded_missing_readiness_marker_does_not_release_the_directory_lease() {
    let idp = fixture(FaultConfig::default());
    let root = private_tempdir();
    let store = oauth_file(root.path());
    let reopened = oauth_file(root.path());
    let mut other =
        AuthSessionController::new(config(&idp), &reopened, LoopbackHttpTransport).unwrap();
    let lease = store.lease().unwrap();
    fs::remove_file(root.path().join(".oauth~/.lease~")).unwrap();
    assert_eq!(other.sign_out(), Err(AuthError::StorageBusy));
    assert_eq!(other.snapshot().generation, 0);
    assert_eq!(lease.read_credential(SESSION).unwrap(), None);
    drop(lease);
    assert!(other.sign_out().unwrap().ok);
}

#[test]
fn seeded_callback_retries_prewrite_lease_and_metadata_read_errors() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let before = sign_in(&mut live, "alice");
    let records = store.records();
    let pending = live.begin_sign_in().unwrap();
    let reply = callback(&pending, "bob");
    store.calls();
    *store.lease_failure.lock().unwrap() =
        Some(SecretError::DurabilityUnknown("test lease flush".into()));
    assert_eq!(
        live.complete_callback(pending.nonce_generation, reply.as_str()),
        Err(AuthError::StorageIndeterminate)
    );
    assert!(store.calls().is_empty());
    assert!(store.records() == records);
    assert_eq!(live.snapshot(), &before);

    *store.read_failure.lock().unwrap() = Some(SecretError::Io("test metadata read".into()));
    assert_eq!(
        live.complete_callback(pending.nonce_generation, reply.as_str()),
        Err(AuthError::Storage)
    );
    assert_eq!(store.calls(), [Call::Read(SESSION.into())]);
    assert!(store.records() == records);
    assert_eq!(live.snapshot(), &before);

    assert!(
        live.complete_callback(pending.nonce_generation, reply.as_str())
            .unwrap()
            .ok
    );
    assert_eq!(log(&idp)["token_count"], 2);
    assert_eq!(live.snapshot().subject, "bob");
    assert_eq!(live.snapshot().generation, 2);
    assert_eq!(
        controller(&idp, &store).load_initial().unwrap(),
        live.snapshot()
    );
}

#[test]
fn seeded_unlock_restores_the_same_committed_generation() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let original = sign_in(&mut live, "alice");
    let records = store.records();
    store.memory.set_locked(true);
    assert_eq!(live.load_initial().unwrap().state, AccountState::Locked);
    store.memory.set_locked(false);
    let mut cold = controller(&idp, &store);
    assert_eq!(cold.load_initial().unwrap(), &original);
    assert_eq!(live.retry_unlock().unwrap(), cold.snapshot());
    assert_eq!(live.snapshot().generation, 1);
    assert!(store.records() == records);
}

#[test]
fn seeded_sign_out_recovery_publishes_the_revision_that_survived() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    let original = sign_in(&mut live, "alice");
    let before = store.records();
    let access = live.read_secret_for_header(ACCESS).unwrap().unwrap();
    *store.fail_after_write.lock().unwrap() = Some(Call::Write(SESSION.into()));
    *store.fail_confirmation.lock().unwrap() = true;
    assert_eq!(live.sign_out(), Err(AuthError::StorageIndeterminate));
    assert_eq!(
        live.read_secret_for_header(ACCESS),
        Err(AuthError::StaleGeneration)
    );
    {
        let lease = store.memory.lease().unwrap();
        let attempted = lease.read_credential(SESSION).unwrap().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&attempted).unwrap()["rev"], 2);
        lease
            .write_credential(SESSION, before[0].as_deref())
            .unwrap();
    }
    *store.fail_confirmation.lock().unwrap() = false;
    let mut cold = controller(&idp, &store);
    assert_eq!(cold.load_initial().unwrap(), &original);
    assert_eq!(live.retry_unlock().unwrap(), cold.snapshot());
    assert!(live.read_secret_for_header(ACCESS).unwrap().as_ref() == Some(&access));
    assert!(store.records() == before);
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
#[test]
fn seeded_invalid_utf8_is_reported_as_corrupt_session_metadata() {
    let idp = fixture(FaultConfig::default());
    let root = private_tempdir();
    let store = oauth_file(root.path());
    store
        .lease()
        .unwrap()
        .write_credential(SESSION, Some("fixture"))
        .unwrap();
    let path = root.path().join(".oauth~").join(SESSION);
    let invalid = [b'{', 0xff, b'}'];
    fs::write(&path, invalid).unwrap();
    let mut live = AuthSessionController::new(config(&idp), &store, LoopbackHttpTransport).unwrap();
    assert_eq!(live.load_initial(), Err(AuthError::CorruptSession));
    assert_eq!(live.snapshot().state, AccountState::Unavailable);
    assert_eq!(live.snapshot().error, "corrupt_session");
    assert_eq!(fs::read(path).unwrap(), invalid);
    assert_eq!(log(&idp)["token_count"], 0);
}

#[test]
fn seeded_snapshot_account_key_cannot_contain_a_bearer() {
    struct Reply(String);
    impl TokenTransport for Reply {
        fn exchange(&self, _: &Url, _: &str) -> Result<TokenResponse, AuthError> {
            TokenResponse::from_json(
                json!({
                    "token_type": "Bearer", "access_token": account_key(&self.0, "bob"),
                    "issuer": self.0, "subject": "bob",
                })
                .to_string()
                .as_bytes(),
            )
        }
    }

    let idp = fixture(FaultConfig::default());
    let bearer = account_key(idp.issuer(), "bob");
    for replacing in [false, true] {
        let store = Store::new();
        if replacing {
            sign_in(&mut controller(&idp, &store), "alice");
        }
        let mut live =
            AuthSessionController::new(config(&idp), &store, Reply(idp.issuer().into())).unwrap();
        let snapshot = live.load_initial().unwrap().clone();
        let records = store.records();
        let pending = live.begin_sign_in().unwrap();
        let reply = callback(&pending, "bob");
        let result = live.complete_callback(pending.nonce_generation, reply.as_str());
        assert_redacted(&format!("{:?} {result:?}", live.snapshot()), &[&bearer]).unwrap();
        assert_eq!(result, Err(AuthError::InvalidTokenResponse));
        assert_eq!(live.snapshot(), &snapshot);
        assert!(store.records() == records);
    }

    let store = Store::new();
    sign_in(&mut controller(&idp, &store), "bob");
    let [Some(raw), ..] = store.records() else {
        panic!("missing committed session");
    };
    let tag = Sha256::new()
        .chain_update(&raw)
        .chain_update(b"\n")
        .chain_update(&bearer)
        .finalize();
    store
        .memory
        .lease()
        .unwrap()
        .write_credential(ACCESS_0, Some(&format!("{tag:x}\n{bearer}")))
        .unwrap();
    let records = store.records();
    let mut cold = controller(&idp, &store);
    let result = cold.load_initial().map(|snapshot| snapshot.state);
    assert_redacted(&format!("{:?} {result:?}", cold.snapshot()), &[&bearer]).unwrap();
    assert_eq!(result, Err(AuthError::CredentialRecovery));
    assert_eq!(cold.snapshot().state, AccountState::Unavailable);
    assert!(store.records() == records);
}

#[test]
fn seeded_failed_restore_keeps_the_account_generation_advance_pending() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let replacement = Store::new();
    let mut live = controller(&idp, &store);
    let alice = sign_in(&mut live, "alice");
    let bob = sign_in(&mut controller(&idp, &replacement), "bob");
    assert_eq!(alice.generation, bob.generation);
    let records = replacement.records();
    {
        let lease = store.memory.lease().unwrap();
        for (key, value) in KEYS.iter().zip(&records) {
            lease.write_credential(key, value.as_deref()).unwrap();
        }
    }
    *store.fail_read_of.lock().unwrap() = Some(ACCESS_0.into());
    assert_eq!(live.load_initial(), Err(AuthError::Storage));
    assert_eq!(live.snapshot().state, AccountState::Unavailable);
    assert_eq!(live.snapshot().generation, alice.generation);
    assert!(store.records() == records);
    assert_eq!(
        live.retry_unlock().unwrap(),
        &AccountSnapshot {
            generation: alice.generation + 1,
            ..bob
        }
    );
    assert!(store.records() == records);
}

#[test]
fn seeded_a_vault_lock_during_inactive_slot_access_defers_restore() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let original = sign_in(&mut controller(&idp, &store), "alice");
    for lock_on_delete in [false, true] {
        store
            .memory
            .lease()
            .unwrap()
            .write_credential(ACCESS_1, Some("inactive fixture"))
            .unwrap();
        let records = store.records();
        if lock_on_delete {
            *store.lock_on_write.lock().unwrap() = Some(Call::Delete(ACCESS_1.into()));
        } else {
            *store.lock_after_read.lock().unwrap() = Some(REFRESH_0.into());
        }
        let mut cold = controller(&idp, &store);
        assert_eq!(cold.load_initial().unwrap().state, AccountState::Locked);
        assert_eq!(cold.retry_unlock().unwrap().state, AccountState::Locked);
        store.memory.set_locked(false);
        assert!(store.records() == records);
        assert_eq!(cold.retry_unlock().unwrap(), &original);
        assert!(store.records()[3].is_none());
    }
}

#[test]
fn seeded_replacement_refuses_a_retained_inactive_credential_in_the_projection() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let mut live = controller(&idp, &store);
    sign_in(&mut live, "alice");
    let alice_refresh = store.records()[2].clone().unwrap();
    store
        .fail
        .lock()
        .unwrap()
        .push(Call::Delete(REFRESH_0.into()));
    let bob = sign_in(&mut live, "bob");
    let records = store.records();
    assert_eq!(records[2].as_deref(), Some(alice_refresh.as_str()));
    let settings = config(&idp);
    let digest = account_key(&settings.issuer, "projected-account");
    for (key, credential, subject) in [
        (REFRESH_0, alice_refresh.as_str(), alice_refresh.as_str()),
        (ACCESS_0, "tag\nretained-access", "retained-access"),
        (REFRESH_0, digest.as_str(), "projected-account"),
        (REFRESH_0, settings.issuer.as_str(), "projected-issuer"),
    ] {
        let lease = store.memory.lease().unwrap();
        for inactive in [ACCESS_0, REFRESH_0] {
            lease
                .write_credential(inactive, (inactive == key).then_some(credential))
                .unwrap();
        }
        drop(lease);
        let records = store.records();
        let reply = JsonReply(json!({
            "issuer": settings.issuer, "subject": subject,
            "access_token": "candidate-access", "token_type": "Bearer"
        }));
        let mut candidate = AuthSessionController::new(settings.clone(), &store, reply).unwrap();
        // Cleanup is optional on a definite storage refusal. Retain the fixture for replacement.
        store.fail.lock().unwrap().push(Call::Delete(key.into()));
        assert_eq!(candidate.load_initial().unwrap(), &bob);
        let pending = candidate.begin_sign_in().unwrap();
        let response = callback(&pending, "alice");
        store.calls();
        assert_eq!(
            candidate.complete_callback(pending.nonce_generation, response.as_str()),
            Err(AuthError::InvalidTokenResponse)
        );
        assert_eq!(candidate.snapshot(), &bob);
        assert!(store
            .calls()
            .iter()
            .all(|call| matches!(call, Call::Read(_))));
        assert!(store.records() == records);
    }
}

#[test]
fn seeded_indeterminate_sign_out_preserves_or_advances_the_live_generation() {
    let idp = fixture(FaultConfig::default());
    for recovered in ["bob", "alice"] {
        let store = Store::new();
        let independent = Store::new();
        let mut live = controller(&idp, &store);
        let a = sign_in(&mut live, "alice");
        let b = sign_in(&mut controller(&idp, &independent), "bob");
        assert_eq!((a.generation, b.generation), (1, 1));
        let install = |records: &[Option<String>; 5]| {
            let lease = store.memory.lease().unwrap();
            for (key, value) in KEYS.iter().zip(records) {
                lease.write_credential(key, value.as_deref()).unwrap();
            }
        };
        let alice_records = store.records();
        let bob_records = independent.records();
        install(&bob_records);
        assert_eq!(live.load_initial().unwrap().generation, 2);
        assert_eq!(live.snapshot().subject, "bob");
        *store.fail_after_write.lock().unwrap() = Some(Call::Write(SESSION.into()));
        *store.fail_confirmation.lock().unwrap() = true;
        assert_eq!(live.sign_out(), Err(AuthError::StorageIndeterminate));
        assert_eq!(
            live.read_secret_for_header(ACCESS),
            Err(AuthError::StaleGeneration)
        );
        let (records, snapshot, generation) = if recovered == "bob" {
            (bob_records, b, 2)
        } else {
            (alice_records, a, 3)
        };
        install(&records);
        *store.fail_confirmation.lock().unwrap() = false;
        assert_eq!(
            live.retry_unlock().unwrap(),
            &AccountSnapshot {
                generation,
                ..snapshot
            }
        );
        assert!(store.records() == records);
    }
}

#[test]
fn seeded_indeterminate_inactive_cleanup_blocks_restore_until_confirmed() {
    let idp = fixture(FaultConfig::default());
    let store = Store::new();
    let original = sign_in(&mut controller(&idp, &store), "alice");
    let settled = store.records();
    store
        .memory
        .lease()
        .unwrap()
        .write_credential(REFRESH_1, Some("retained-refresh"))
        .unwrap();
    *store.fail_after_write.lock().unwrap() = Some(Call::Delete(REFRESH_1.into()));
    let mut cold = controller(&idp, &store);
    // Fail confirmation only once the cleanup itself reaches the injected post-write failure.
    *store.fail_confirmation_after_write.lock().unwrap() = true;
    assert_eq!(cold.load_initial(), Err(AuthError::StorageIndeterminate));
    assert_eq!(cold.snapshot().state, AccountState::Unavailable);
    assert!(cold.snapshot().account_key.is_empty());
    assert!(store.records() == settled);
    assert_eq!(cold.retry_unlock(), Err(AuthError::StorageIndeterminate));
    *store.fail_confirmation.lock().unwrap() = false;
    assert_eq!(cold.retry_unlock().unwrap(), &original);
    assert!(store.records() == settled);
}

#[test]
fn seeded_retryable_exchange_preserves_the_pending_verifier() {
    struct FailOnce(std::cell::Cell<Option<AuthError>>);
    impl TokenTransport for FailOnce {
        fn exchange(&self, endpoint: &Url, form: &str) -> Result<TokenResponse, AuthError> {
            if let Some(error) = self.0.take() {
                return Err(error);
            }
            LoopbackHttpTransport.exchange(endpoint, form)
        }
    }
    for failure in [
        AuthError::TokenTransport,
        AuthError::TokenHttp(429),
        AuthError::TokenHttp(500),
        AuthError::TokenHttp(400),
    ] {
        let idp = fixture(FaultConfig::default());
        let store = Store::new();
        let mut live = AuthSessionController::new(
            config(&idp),
            &store,
            FailOnce(std::cell::Cell::new(Some(failure))),
        )
        .unwrap();
        let pending = live.begin_sign_in().unwrap();
        let reply = callback(&pending, "alice");
        let before = store.records();
        assert_eq!(
            live.complete_callback(pending.nonce_generation, reply.as_str()),
            Err(failure)
        );
        assert_eq!(live.snapshot().state, AccountState::SignedOut);
        assert!(store.records() == before);
        assert_eq!(log(&idp)["token_count"], 0);
        let result = live.complete_callback(pending.nonce_generation, reply.as_str());
        if failure == AuthError::TokenHttp(400) {
            assert_eq!(result, Err(AuthError::NoPendingSignIn));
            assert_eq!(log(&idp)["token_count"], 0);
        } else {
            assert!(result.unwrap().ok);
            assert_eq!(live.snapshot().subject, "alice");
            assert_eq!(log(&idp)["token_count"], 1);
        }
    }
}

#[test]
fn halfway_failure_after_commit_login_tombstone_recovers_without_wedging() {
    let idp = fixture(FaultConfig::default());

    // Case 1: Transient Locked while writing access_key immediately after SESSION tombstone.
    // The rollback cannot run while locked, so retry_unlock() must reconcile cleanup cleanly.
    {
        let store = Store::new();
        let mut live = controller(&idp, &store);
        let pending = live.begin_sign_in().unwrap();
        let reply = callback(&pending, "alice");
        *store.lock_on_write.lock().unwrap() = Some(Call::Write(ACCESS_0.into()));
        assert_eq!(
            live.complete_callback(pending.nonce_generation, reply.as_str()),
            Err(AuthError::Locked)
        );
        // Unlock the vault: retry_unlock() reconciles the tombstone cleanup and un-wedges begin_sign_in.
        store.memory.set_locked(false);
        assert_eq!(live.retry_unlock().unwrap().state, AccountState::SignedOut);
        assert!(store.records()[1..].iter().all(Option::is_none));
        let signed = sign_in(&mut live, "alice");
        assert_eq!(signed.state, AccountState::SignedIn);
        assert_eq!(signed.subject, "alice");
    }

    // Case 2: Transient failure while writing refresh_key immediately after access_key.
    // The tombstone cleanup fence is armed so retry_unlock() cleans slot 0 and un-wedges begin_sign_in().
    {
        let store = Store::new();
        let mut live = controller(&idp, &store);
        let pending = live.begin_sign_in().unwrap();
        let reply = callback(&pending, "bob");
        store
            .fail
            .lock()
            .unwrap()
            .push(Call::Write(REFRESH_0.into()));
        assert_eq!(
            live.complete_callback(pending.nonce_generation, reply.as_str()),
            Err(AuthError::Storage)
        );
        assert_eq!(live.retry_unlock().unwrap().state, AccountState::SignedOut);
        assert!(store.records()[1..].iter().all(Option::is_none));
        let signed = sign_in(&mut live, "bob");
        assert_eq!(signed.state, AccountState::SignedIn);
        assert_eq!(signed.subject, "bob");
    }
}
