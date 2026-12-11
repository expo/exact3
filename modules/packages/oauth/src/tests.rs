use super::*;
use crate::native::{FinishRefreshError, ForeignRefreshFlight, OAuthEdge, UnboundOAuthEdge};
use exact_module_schema::codegen::generate_typescript_dts;

struct TestOAuthEdge {
    issuer: String,
    exchange_count: u64,
    refresh_exchange_count: u64,
    revoked_count: u64,
    seen_states: Vec<String>,
    seen_verifiers: Vec<String>,
    events: Vec<String>,
    seen_logout_urls: Vec<String>,
    emit_id_token: bool,
    fail_end_session: bool,
    destroyed: bool,
}

impl TestOAuthEdge {
    fn new(issuer: impl Into<String>) -> Self {
        Self {
            issuer: issuer.into(),
            exchange_count: 0,
            refresh_exchange_count: 0,
            revoked_count: 0,
            seen_states: Vec::new(),
            seen_verifiers: Vec::new(),
            events: Vec::new(),
            seen_logout_urls: Vec::new(),
            emit_id_token: false,
            fail_end_session: false,
            destroyed: false,
        }
    }

    fn refresh_exchange_count(&self) -> u64 {
        self.refresh_exchange_count
    }

    fn revoked_count(&self) -> u64 {
        self.revoked_count
    }
}

impl OAuthEdge for TestOAuthEdge {
    fn exchange_code(
        &mut self,
        _authorize_url: &str,
        code_verifier: &str,
        expected_state: &str,
        now_unix_secs: i64,
    ) -> Result<(BTreeMap<String, String>, TokenSet), OAuthError> {
        let _ = pkce_s256_challenge(code_verifier)?;
        self.seen_states.push(expected_state.into());
        self.seen_verifiers.push(code_verifier.into());
        self.exchange_count += 1;
        let mut params = BTreeMap::new();
        params.insert("state".into(), expected_state.into());
        params.insert("code".into(), format!("auth-code-{}", self.exchange_count));
        params.insert("iss".into(), self.issuer.clone());
        let id_token = self.emit_id_token.then(|| {
            make_jwt(&json!({
                "iss": self.issuer,
                "aud": "notes-app",
                "sub": format!("user-{}", self.exchange_count),
                "exp": now_unix_secs + 3600,
            }))
        });
        let tokens = TokenSet {
            access_token: format!("access-tok-{}", self.exchange_count),
            refresh_token: Some(format!("refresh-tok-{}", self.exchange_count)),
            id_token,
            expires_at_secs: now_unix_secs + 3600,
            rotation_epoch: 0,
        };
        Ok((params, tokens))
    }

    fn exchange_refresh(
        &mut self,
        _token_endpoint: &str,
        _refresh_token: &str,
        now_unix_secs: i64,
    ) -> Result<TokenSet, OAuthError> {
        self.refresh_exchange_count += 1;
        let n = self.exchange_count + self.refresh_exchange_count;
        Ok(TokenSet {
            access_token: format!("access-tok-rot-{n}"),
            refresh_token: Some(format!("refresh-tok-rot-{n}")),
            id_token: None,
            expires_at_secs: now_unix_secs + 3600,
            rotation_epoch: 0,
        })
    }

    fn revoke_token(&mut self, _revocation_endpoint: &str, _token: &str) -> Result<(), OAuthError> {
        self.revoked_count += 1;
        self.events.push("revoke".into());
        Ok(())
    }

    fn end_session(
        &mut self,
        logout_url: &str,
        _post_logout_redirect_uri: &str,
        _expected_state: &str,
    ) -> Result<(), OAuthError> {
        self.events.push("end_session".into());
        self.seen_logout_urls.push(logout_url.into());
        if self.fail_end_session {
            return Err(OAuthError::Unavailable("browser closed".into()));
        }
        Ok(())
    }

    fn destroy(&mut self) {
        self.destroyed = true;
    }
}

fn sample_config() -> ProviderConfig {
    ProviderConfig {
        issuer: "https://idp.example".into(),
        authorization_endpoint: "https://idp.example/authorize".into(),
        token_endpoint: "https://idp.example/token".into(),
        revocation_endpoint: Some("https://idp.example/revoke".into()),
        end_session_endpoint: Some("https://idp.example/logout".into()),
        client_id: "client-123".into(),
        redirect_uri: "myapp://cb".into(),
        require_rfc9207_iss: true,
        allow_lan_dev_http: false,
    }
}

fn make_jwt(claims: &Json) -> String {
    let hdr = base64url_encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let body = base64url_encode(claims.to_string().as_bytes());
    format!("{hdr}.{body}.sig")
}

#[test]
fn pkce_rfc7636_vector_oauth_flow_refresh_and_ts_codegen() {
    let s = schema();
    s.validate().unwrap();
    let ts = generate_typescript_dts(&s);
    assert!(ts.content.contains("signIn"));
    assert!(ts.content.contains("refresh"));

    // RFC 7636 Appendix B official S256 test vector.
    let challenge = pkce_s256_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk").unwrap();
    assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");

    let mut origins = BTreeSet::new();
    origins.insert(Origin::new("https", "idp.example", 443));

    // Two independent instances share zero global state.
    let mut client_a = OAuthClient::new(sample_config());
    let mut client_b = OAuthClient::new(sample_config());

    let mut extra = BTreeMap::new();
    extra.insert("prompt".into(), "consent".into());
    let pending = client_a
        .begin_authorize(
            "state-a",
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
            Some("nonce-a"),
            &extra,
            &origins,
        )
        .unwrap();
    assert!(pending.authorize_url.contains("prompt=consent"));
    assert!(pending.authorize_url.contains("code_challenge_method=S256"));

    // client_b does not see client_a's pending state.
    let mut cb = BTreeMap::new();
    cb.insert("state".into(), "state-a".into());
    cb.insert("code".into(), "code-1".into());
    cb.insert("iss".into(), "https://idp.example".into());
    assert_eq!(
        client_b.verify_callback(&cb),
        Err(OAuthError::StateMismatch)
    );

    let (code, consumed) = client_a.verify_callback(&cb).unwrap();
    assert_eq!(code, "code-1");
    assert_eq!(consumed.nonce.as_deref(), Some("nonce-a"));

    let id_token = make_jwt(&json!({
        "iss": "https://idp.example",
        "aud": "client-123",
        "nonce": "nonce-a",
        "exp": 1_800_000_000i64,
    }));
    let stored = client_a
        .store_tokens(
            TokenSet {
                access_token: "acc-1".into(),
                refresh_token: Some("ref-1".into()),
                id_token: Some(id_token),
                expires_at_secs: 1_800_000_000,
                rotation_epoch: 0,
            },
            Some("nonce-a"),
            1_799_999_000,
        )
        .unwrap();
    assert_eq!(stored.rotation_epoch, 1);

    let (tok_ep, rt) = client_a.prepare_refresh(&origins).unwrap();
    assert_eq!(tok_ep, "https://idp.example/token");
    assert_eq!(rt, "ref-1");

    // Logout URL only emitted AFTER revocation finishes.
    client_a.complete_revocation(true).unwrap();
    let logout = client_a
        .build_logout_url("myapp://logged-out", None, "logout-state-1", &origins)
        .unwrap()
        .unwrap();
    assert!(logout.contains("https://idp.example/logout"));
}

#[test]
fn seeded_refuses_rfc9207_mismatch_expired_token_without_date_and_premature_logout() {
    let mut origins = BTreeSet::new();
    origins.insert(Origin::new("https", "idp.example", 443));
    let mut client = OAuthClient::new(sample_config());

    client
        .begin_authorize(
            "st-99",
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
            Some("n-99"),
            &BTreeMap::new(),
            &origins,
        )
        .unwrap();

    // Missing or wrong RFC 9207 `iss` refused.
    let mut bad_iss = BTreeMap::new();
    bad_iss.insert("state".into(), "st-99".into());
    bad_iss.insert("code".into(), "c".into());
    bad_iss.insert("iss".into(), "https://attacker.example".into());
    assert!(matches!(
        client.verify_callback(&bad_iss),
        Err(OAuthError::IssuerMismatch { .. })
    ));

    // Expired ID token refused using explicit clock (never skipped when HTTP Date is absent).
    let expired = make_jwt(&json!({
        "iss": "https://idp.example",
        "aud": "client-123",
        "nonce": "n-99",
        "exp": 1_700_000_000i64,
    }));
    assert!(matches!(
        client.store_tokens(
            TokenSet {
                access_token: "a".into(),
                refresh_token: Some("r".into()),
                id_token: Some(expired),
                expires_at_secs: 1_700_000_000,
                rotation_epoch: 0,
            },
            Some("n-99"),
            1_700_001_000,
        ),
        Err(OAuthError::TokenExpired { .. })
    ));

    // Logout popup before revocation refused.
    assert_eq!(
        client.build_logout_url("myapp://done", None, "logout-state-0", &origins),
        Err(OAuthError::RevocationRequiredBeforeLogout)
    );
}

#[test]
fn native_oauth_host_matches_l1_parity_coalesces_refresh_redacts_debug_and_isolates_sessions() {
    use crate::native::OAuthNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{
        Binding, CallOrigin, DoorError, ModuleDoor, PermissionState, SessionGrants,
    };
    use exact_module_doubles::{compare_door_traces, L0Interpreter, L1SessionHost};

    let l0 = L0Interpreter::new(schema());
    assert!(l0.evaluate_operation("signIn").is_ok());
    assert!(l0.evaluate_operation("refresh").is_ok());

    let cfg = ProviderConfig {
        issuer: "https://idp.exact.example".into(),
        authorization_endpoint: "https://idp.exact.example/authorize".into(),
        token_endpoint: "https://idp.exact.example/token".into(),
        revocation_endpoint: Some("https://idp.exact.example/revoke".into()),
        end_session_endpoint: Some("https://idp.exact.example/logout".into()),
        client_id: "notes-app".into(),
        redirect_uri: "exactapp://auth/cb".into(),
        require_rfc9207_iss: true,
        allow_lan_dev_http: false,
    };
    let origin = Origin::new("https", "idp.exact.example", 443);
    let granted_origins = BTreeSet::from([origin.clone()]);

    let make_door = |session_id: u64, binding: Binding| {
        let mut grants = SessionGrants::default();
        grants
            .url_origins
            .insert("net.fetch".into(), vec![origin.clone()]);
        let mut door =
            ModuleDoor::new(session_id, 1, Target::Ios, vec![schema()], grants, false).unwrap();
        door.bind_package(
            PACKAGE_ID,
            "default",
            binding,
            BTreeSet::from(["protocol".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        door
    };

    // Canonical scenario under Binding::Double (L1SessionHost).
    let mut coords_d = HostCoordinatorRegistry::default();
    let mut door_d = make_door(1, Binding::Double);
    let mut l1 = L1SessionHost::new(PACKAGE_ID, "default", Binding::Double, OAuthReducer);
    l1.call(
        &mut door_d,
        &mut coords_d,
        "signIn",
        BTreeMap::from([("issuer".into(), json!("https://idp.exact.example"))]),
        1,
        CallOrigin::App,
        false,
        true,
        None,
    )
    .unwrap();
    l1.call(
        &mut door_d,
        &mut coords_d,
        "refresh",
        BTreeMap::from([("issuer".into(), json!("https://idp.exact.example"))]),
        1,
        CallOrigin::App,
        false,
        true,
        None,
    )
    .unwrap();
    door_d.destroy(&mut coords_d);

    // Canonical scenario under Binding::Real (OAuthNativeHost).
    let mut coords_r = HostCoordinatorRegistry::default();
    let mut door_r = make_door(2, Binding::Real);
    let mut native = OAuthNativeHost::new(
        cfg.clone(),
        TestOAuthEdge::new(&cfg.issuer),
        granted_origins.clone(),
        1_700_000_000,
    );
    let (signed, refreshed) = native
        .run_canonical_scenario(&mut door_r, &mut coords_r)
        .unwrap();
    assert_ne!(signed["accessToken"], refreshed["accessToken"]);
    assert!(native.is_destroyed());
    compare_door_traces(door_d.trace(), door_r.trace()).unwrap();

    // Single-flight refresh coalescing, zero Debug token leak, sign-out revocation, two-session isolation.
    let mut coords_a = HostCoordinatorRegistry::default();
    let mut coords_b = HostCoordinatorRegistry::default();
    let mut door_a = make_door(10, Binding::Real);
    let mut door_b = make_door(11, Binding::Real);
    let mut host_a = OAuthNativeHost::new(
        cfg.clone(),
        TestOAuthEdge::new(&cfg.issuer),
        granted_origins.clone(),
        1_700_000_000,
    );
    let mut host_b = OAuthNativeHost::new(
        cfg.clone(),
        TestOAuthEdge::new(&cfg.issuer),
        granted_origins,
        1_700_000_000,
    );

    let tok_a = host_a
        .sign_in(&mut door_a, &mut coords_a, 1, "https://idp.exact.example")
        .unwrap();
    let epoch_before = host_a.rotation_epoch();
    let dbg = format!("{host_a:?}");
    assert!(!dbg.contains(tok_a["accessToken"].as_str().unwrap()));
    assert!(!dbg.contains("refresh-tok"));

    // First refresh rotates epoch; second coalesced caller observing stale epoch reuses rotated token without second exchange.
    let r1 = host_a
        .refresh_coalesced(&mut door_a, &mut coords_a, 1, Some(epoch_before))
        .unwrap();
    let r2 = host_a
        .refresh_coalesced(&mut door_a, &mut coords_a, 1, Some(epoch_before))
        .unwrap();
    assert_eq!(r1, r2);
    assert_eq!(host_a.edge().refresh_exchange_count(), 1);

    // Sign out revokes and clears refresh token.
    host_a.sign_out().unwrap();
    assert_eq!(host_a.edge().revoked_count(), 1);
    assert!(matches!(
        host_a.refresh_coalesced(&mut door_a, &mut coords_a, 1, None),
        Err(DoorError::Custom { code, .. }) if code == "NoRefreshToken"
    ));

    // Destroying A leaves B live.
    host_a.destroy(&mut door_a, &mut coords_a);
    assert!(matches!(
        host_a.sign_in(&mut door_a, &mut coords_a, 1, "https://idp.exact.example"),
        Err(DoorError::SessionDestroyed { session_id: 10 })
    ));
    assert!(host_b
        .sign_in(&mut door_b, &mut coords_b, 1, "https://idp.exact.example")
        .is_ok());
    host_b.destroy(&mut door_b, &mut coords_b);
}

#[test]
fn seeded_oauth_refuses_ungranted_issuer_origin() {
    use crate::native::OAuthNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, DoorError, ModuleDoor, PermissionState, SessionGrants};

    let cfg = ProviderConfig {
        issuer: "https://evil.example".into(),
        authorization_endpoint: "https://evil.example/authorize".into(),
        token_endpoint: "https://evil.example/token".into(),
        revocation_endpoint: None,
        end_session_endpoint: None,
        client_id: "notes-app".into(),
        redirect_uri: "exactapp://auth/cb".into(),
        require_rfc9207_iss: true,
        allow_lan_dev_http: false,
    };
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = ModuleDoor::new(
        30,
        1,
        Target::Web,
        vec![schema()],
        SessionGrants::default(),
        false,
    )
    .unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["protocol".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut host = OAuthNativeHost::new(
        cfg.clone(),
        TestOAuthEdge::new(&cfg.issuer),
        BTreeSet::new(),
        1_700_000_000,
    );
    assert!(matches!(
        host.sign_in(&mut door, &mut coords, 1, "https://evil.example"),
        Err(DoorError::UrlScopeDenied { .. })
    ));

    // Unbound production edge honestly refuses without fabricating tokens.
    let origin = Origin::new("https", "idp.exact.example", 443);
    let mut ok_grants = SessionGrants::default();
    ok_grants
        .url_origins
        .insert("net.fetch".into(), vec![origin.clone()]);
    let mut door_u = ModuleDoor::new(31, 1, Target::Ios, vec![schema()], ok_grants, false).unwrap();
    door_u
        .bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["protocol".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
    let mut ok_cfg = sample_config();
    ok_cfg.issuer = "https://idp.exact.example".into();
    ok_cfg.authorization_endpoint = "https://idp.exact.example/authorize".into();
    ok_cfg.token_endpoint = "https://idp.exact.example/token".into();
    ok_cfg.revocation_endpoint = Some("https://idp.exact.example/revoke".into());
    let mut unbound = OAuthNativeHost::new(
        ok_cfg,
        UnboundOAuthEdge::default(),
        BTreeSet::from([origin]),
        1_700_000_000,
    );
    assert!(matches!(
        unbound.sign_in(&mut door_u, &mut coords, 1, "https://idp.exact.example"),
        Err(DoorError::Custom { code, .. }) if code == "Unavailable"
    ));
}

#[test]
fn oauth_csprng_pkce_epoch_fencing_revocation_origin_and_queue_cancel_no_deadlock() {
    use crate::native::OAuthNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, DoorError, ModuleDoor, PermissionState, SessionGrants};

    let origin = Origin::new("https", "idp.exact.example", 443);
    let granted_origins = BTreeSet::from([origin.clone()]);
    let mut grants = SessionGrants::default();
    grants
        .url_origins
        .insert("net.fetch".into(), vec![origin.clone()]);
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = ModuleDoor::new(50, 1, Target::Ios, vec![schema()], grants, false).unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["protocol".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();

    let cfg = ProviderConfig {
        issuer: "https://idp.exact.example".into(),
        authorization_endpoint: "https://idp.exact.example/authorize".into(),
        token_endpoint: "https://idp.exact.example/token".into(),
        revocation_endpoint: Some("https://idp.exact.example/revoke".into()),
        end_session_endpoint: None,
        client_id: "notes-app".into(),
        redirect_uri: "exactapp://auth/cb".into(),
        require_rfc9207_iss: true,
        allow_lan_dev_http: false,
    };

    let mut host = OAuthNativeHost::new(
        cfg.clone(),
        TestOAuthEdge::new(&cfg.issuer),
        granted_origins.clone(),
        1_700_000_000,
    );

    // 1. OS CSPRNG generates independent, unpredictable 43-char state and PKCE code_verifier.
    host.sign_in(&mut door, &mut coords, 1, "https://idp.exact.example")
        .unwrap();
    host.sign_in(&mut door, &mut coords, 1, "https://idp.exact.example")
        .unwrap();
    assert_eq!(host.edge().seen_states.len(), 2);
    assert_eq!(host.edge().seen_verifiers.len(), 2);
    assert_eq!(host.edge().seen_states[0].len(), 43);
    assert_eq!(host.edge().seen_verifiers[0].len(), 43);
    assert_ne!(host.edge().seen_states[0], host.edge().seen_states[1]);
    assert_ne!(host.edge().seen_verifiers[0], host.edge().seen_verifiers[1]);
    assert_ne!(host.edge().seen_states[0], host.edge().seen_verifiers[0]);
    assert!(!host.edge().seen_states[0].starts_with("exact-oauth-st-"));

    // 2. Admission::Queued cancellation prevents lease deadlock:
    // Call 1 acquires the session lease via begin_refresh; call 2 gets Busy & cancels its waiter;
    // Call 1 finishes and call 3 immediately acquires the lease without deadlocking!
    let flight1 = host
        .begin_refresh(&mut door, &mut coords, 1, None)
        .unwrap()
        .expect_err("expected in-flight refresh handle");
    assert!(matches!(
        host.refresh_coalesced(&mut door, &mut coords, 1, None),
        Err(DoorError::Busy { .. })
    ));
    let fresh1 = host
        .edge_mut()
        .exchange_refresh(
            flight1.token_endpoint(),
            flight1.refresh_token(),
            1_700_000_000,
        )
        .unwrap();
    host.finish_refresh(&mut door, &mut coords, flight1, Ok(fresh1))
        .unwrap();
    // Call 3 must NOT deadlock on a ghost queued waiter from call 2.
    assert!(host
        .refresh_coalesced(&mut door, &mut coords, 1, None)
        .is_ok());

    // 3. In-flight refresh completing after sign_out() CANNOT resurrect credentials (auth_epoch fence).
    let stale_flight = host
        .begin_refresh(&mut door, &mut coords, 1, None)
        .unwrap()
        .expect_err("expected in-flight refresh handle");
    let slow_tokens = host
        .edge_mut()
        .exchange_refresh(
            stale_flight.token_endpoint(),
            stale_flight.refresh_token(),
            1_700_000_000,
        )
        .unwrap();
    host.sign_out().unwrap();
    assert!(!host.has_tokens());
    assert!(matches!(
        host.finish_refresh(&mut door, &mut coords, stale_flight, Ok(slow_tokens)),
        Err(FinishRefreshError::Door(DoorError::Custom { code, .. })) if code == "AuthEpochStale"
    ));
    assert!(
        !host.has_tokens(),
        "stale refresh must never resurrect tokens after sign_out"
    );
    assert_eq!(host.rotation_epoch(), 0);

    // 4. W1 seeded test: ungranted revocation_endpoint origin MUST be refused BEFORE calling edge.revoke_token.
    let mut bad_revoke_cfg = cfg;
    bad_revoke_cfg.revocation_endpoint = Some("https://evil.attacker.example/revoke".into());
    let mut host_bad = OAuthNativeHost::new(
        bad_revoke_cfg.clone(),
        TestOAuthEdge::new(&bad_revoke_cfg.issuer),
        granted_origins,
        1_700_000_000,
    );
    host_bad
        .sign_in(&mut door, &mut coords, 1, "https://idp.exact.example")
        .unwrap();
    assert!(matches!(
        host_bad.sign_out(),
        Err(OAuthError::UngrantedOrigin(_))
    ));
    assert_eq!(
        host_bad.edge().revoked_count(),
        0,
        "token must NEVER be transmitted to an ungranted revocation endpoint"
    );
}

#[test]
fn seeded_refresh_flight_is_bound_to_its_session_and_redacts_its_token() {
    use crate::native::OAuthNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, DoorError, ModuleDoor, PermissionState, SessionGrants};

    let origin = Origin::new("https", "idp.exact.example", 443);
    let granted_origins = BTreeSet::from([origin.clone()]);
    let open_door = |session_id: u64| {
        let mut grants = SessionGrants::default();
        grants
            .url_origins
            .insert("net.fetch".into(), vec![origin.clone()]);
        let mut door =
            ModuleDoor::new(session_id, 1, Target::Ios, vec![schema()], grants, false).unwrap();
        door.bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["protocol".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        door
    };
    let cfg = ProviderConfig {
        issuer: "https://idp.exact.example".into(),
        authorization_endpoint: "https://idp.exact.example/authorize".into(),
        token_endpoint: "https://idp.exact.example/token".into(),
        revocation_endpoint: None,
        end_session_endpoint: None,
        client_id: "notes-app".into(),
        redirect_uri: "exactapp://auth/cb".into(),
        require_rfc9207_iss: true,
        allow_lan_dev_http: false,
    };
    let mut coords_a = HostCoordinatorRegistry::default();
    let mut coords_b = HostCoordinatorRegistry::default();
    let mut door_a = open_door(71);
    let mut door_b = open_door(72);
    let mut host_a = OAuthNativeHost::new(
        cfg.clone(),
        TestOAuthEdge::new(&cfg.issuer),
        granted_origins.clone(),
        1_700_000_000,
    );
    let mut host_b = OAuthNativeHost::new(
        cfg.clone(),
        TestOAuthEdge::new(&cfg.issuer),
        granted_origins,
        1_700_000_000,
    );
    host_a
        .sign_in(&mut door_a, &mut coords_a, 1, &cfg.issuer)
        .unwrap();
    host_b
        .sign_in(&mut door_b, &mut coords_b, 1, &cfg.issuer)
        .unwrap();

    let flight_a = host_a
        .begin_refresh(&mut door_a, &mut coords_a, 1, None)
        .unwrap()
        .expect_err("expected in-flight refresh handle");
    let flight_b = host_b
        .begin_refresh(&mut door_b, &mut coords_b, 1, None)
        .unwrap()
        .expect_err("expected in-flight refresh handle");
    assert_eq!(flight_a.session_id(), 71);
    assert_eq!(flight_a.generation(), 1);

    // The refresh token never appears in Debug output.
    let printed = format!("{flight_a:?}");
    assert!(printed.contains("<redacted>"), "{printed}");
    assert!(!printed.contains(flight_a.refresh_token()), "{printed}");

    // Session A's flight replayed into session B is refused, leaves B untouched, and comes
    // back with its outcome.
    let rotation_a = host_a.rotation_epoch();
    let rotation_b = host_b.rotation_epoch();
    let forged = host_a
        .edge_mut()
        .exchange_refresh(flight_a.token_endpoint(), flight_a.refresh_token(), 1)
        .unwrap();
    let Err(FinishRefreshError::Foreign(foreign)) =
        host_b.finish_refresh(&mut door_b, &mut coords_b, flight_a, Ok(forged))
    else {
        panic!("session B must hand session A's flight back");
    };
    let ForeignRefreshFlight {
        flight: flight_a,
        outcome,
        error: DoorError::Custom { code, .. },
    } = *foreign
    else {
        panic!("expected a custom door error");
    };
    assert_eq!(code, "ForeignRefreshFlight");
    let printed = format!(
        "{:?}",
        FinishRefreshError::Door(DoorError::Busy {
            resource: "x".into()
        })
    );
    assert!(printed.starts_with("Door("), "{printed}");
    assert_eq!(host_b.rotation_epoch(), rotation_b);
    // B's own flight is still the active one and completes normally.
    let fresh_b = host_b
        .edge_mut()
        .exchange_refresh(flight_b.token_endpoint(), flight_b.refresh_token(), 1)
        .unwrap();
    host_b
        .finish_refresh(&mut door_b, &mut coords_b, flight_b, Ok(fresh_b))
        .unwrap();
    assert_eq!(host_b.rotation_epoch(), rotation_b + 1);

    // A flight from a previous generation of the same session is refused, and the request it
    // held is released: a fresh refresh on the same door succeeds.
    let flight_old = host_b
        .begin_refresh(&mut door_b, &mut coords_b, 1, None)
        .unwrap()
        .expect_err("expected in-flight refresh handle");
    door_b.advance_generation();
    let rotation_b = host_b.rotation_epoch();
    let late = host_b
        .edge_mut()
        .exchange_refresh(flight_old.token_endpoint(), flight_old.refresh_token(), 1)
        .unwrap();
    assert!(matches!(
        host_b.finish_refresh(&mut door_b, &mut coords_b, flight_old, Ok(late)),
        Err(FinishRefreshError::Door(DoorError::Custom { code, .. })) if code == "StaleRefreshFlight"
    ));
    assert_eq!(host_b.rotation_epoch(), rotation_b);
    host_b
        .refresh_coalesced(&mut door_b, &mut coords_b, 1, None)
        .unwrap();
    assert_eq!(host_b.rotation_epoch(), rotation_b + 1);

    // A stale flight that never comes back does not strand the door either: the next refresh
    // retires it, and its late arrival is refused without touching the tokens.
    let flight_lost = host_b
        .begin_refresh(&mut door_b, &mut coords_b, 1, None)
        .unwrap()
        .expect_err("expected in-flight refresh handle");
    door_b.advance_generation();
    host_b
        .refresh_coalesced(&mut door_b, &mut coords_b, 1, None)
        .unwrap();
    let rotation_b = host_b.rotation_epoch();
    let lost = host_b
        .edge_mut()
        .exchange_refresh(flight_lost.token_endpoint(), flight_lost.refresh_token(), 1)
        .unwrap();
    assert!(matches!(
        host_b.finish_refresh(&mut door_b, &mut coords_b, flight_lost, Ok(lost)),
        Err(FinishRefreshError::Door(DoorError::Custom { code, .. })) if code == "StaleRefreshFlight"
    ));
    assert_eq!(host_b.rotation_epoch(), rotation_b);

    // Sign-out keeps the pending refresh's handle, so after the generation passes a fresh
    // sign-in retires the lost flight's request instead of finding the door busy.
    let flight_signed_out = host_b
        .begin_refresh(&mut door_b, &mut coords_b, 1, None)
        .unwrap()
        .expect_err("expected in-flight refresh handle");
    host_b.sign_out().unwrap();
    assert!(!host_b.has_tokens());
    door_b.advance_generation();
    host_b
        .sign_in(&mut door_b, &mut coords_b, 1, &cfg.issuer)
        .expect("sign-in after sign-out must not be Busy");
    let rotation_b = host_b.rotation_epoch();
    let late = host_b
        .edge_mut()
        .exchange_refresh(
            flight_signed_out.token_endpoint(),
            flight_signed_out.refresh_token(),
            1,
        )
        .unwrap();
    assert!(matches!(
        host_b.finish_refresh(&mut door_b, &mut coords_b, flight_signed_out, Ok(late)),
        Err(FinishRefreshError::Door(DoorError::Custom { code, .. })) if code == "StaleRefreshFlight"
    ));
    assert_eq!(host_b.rotation_epoch(), rotation_b);

    // A destroyed host still hands another session's flight back intact.
    host_b.destroy(&mut door_b, &mut coords_b);
    let Err(FinishRefreshError::Foreign(foreign)) =
        host_b.finish_refresh(&mut door_b, &mut coords_b, flight_a, outcome)
    else {
        panic!("destroyed session B must hand session A's flight back");
    };
    let ForeignRefreshFlight {
        flight: flight_a,
        outcome,
        ..
    } = *foreign;
    // Session A can still finish its own flight on its own door.
    host_a
        .finish_refresh(&mut door_a, &mut coords_a, flight_a, outcome)
        .unwrap();
    assert_eq!(host_a.rotation_epoch(), rotation_a + 1);
    assert!(host_a
        .refresh_coalesced(&mut door_a, &mut coords_a, 1, None)
        .is_ok());
}

#[test]
fn seeded_sign_out_end_session_validates_origin_carries_hint_and_state_after_revocation() {
    let origins = BTreeSet::from([Origin::new("https", "idp.example", 443)]);

    // 1. Untrusted cross-origin end_session_endpoint must be refused fail-closed.
    let mut bad_cfg = sample_config();
    bad_cfg.end_session_endpoint = Some("https://evil.example/logout".into());
    let mut bad_client = OAuthClient::new(bad_cfg);
    bad_client.complete_revocation(true).unwrap();
    assert!(
        matches!(
            bad_client.build_logout_url(
                "myapp://logged-out",
                Some("id-tok-hint"),
                "logout-csrf-state-123456789012345678901234567",
                &origins,
            ),
            Err(OAuthError::UngrantedOrigin(_))
        ),
        "cross-origin end_session_endpoint must be refused"
    );

    // 2. Trusted end_session_endpoint emits id_token_hint, client_id, post_logout_redirect_uri, state.
    let mut client = OAuthClient::new(sample_config());
    client.complete_revocation(true).unwrap();
    let url = client
        .build_logout_url(
            "myapp://logged-out",
            Some("hdr.payload.sig"),
            "logout-csrf-state-123456789012345678901234567",
            &origins,
        )
        .unwrap()
        .expect("logout URL");
    assert!(url.starts_with("https://idp.example/logout?"), "{url}");
    assert!(url.contains("id_token_hint=hdr.payload.sig"), "{url}");
    assert!(url.contains("client_id=client-123"), "{url}");
    assert!(
        url.contains("post_logout_redirect_uri=myapp%3A%2F%2Flogged-out"),
        "{url}"
    );
    assert!(
        url.contains("state=logout-csrf-state-123456789012345678901234567"),
        "{url}"
    );

    // 3. OAuthNativeHost::sign_out_with({ end_session: true }) revokes first, then launches
    //    validated end_session_endpoint with id_token_hint, client_id, post_logout_redirect_uri,
    //    and a 43-char CSPRNG state; cross-origin end_session_endpoint is refused fail-closed.
    use crate::native::{OAuthNativeHost, SignOutOptions};
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, ModuleDoor, PermissionState, SessionGrants};

    let origin = Origin::new("https", "idp.exact.example", 443);
    let granted = BTreeSet::from([origin.clone()]);
    let open_door = |session_id: u64| {
        let mut grants = SessionGrants::default();
        grants
            .url_origins
            .insert("net.fetch".into(), vec![origin.clone()]);
        let mut door =
            ModuleDoor::new(session_id, 1, Target::Ios, vec![schema()], grants, false).unwrap();
        door.bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["protocol".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        door
    };

    let mut cfg = ProviderConfig {
        issuer: "https://idp.exact.example".into(),
        authorization_endpoint: "https://idp.exact.example/authorize".into(),
        token_endpoint: "https://idp.exact.example/token".into(),
        revocation_endpoint: Some("https://idp.exact.example/revoke".into()),
        end_session_endpoint: Some("https://idp.exact.example/logout".into()),
        client_id: "notes-app".into(),
        redirect_uri: "exactapp://auth/cb".into(),
        require_rfc9207_iss: true,
        allow_lan_dev_http: false,
    };
    let mut edge = TestOAuthEdge::new(&cfg.issuer);
    edge.emit_id_token = true;
    let mut host = OAuthNativeHost::new(cfg.clone(), edge, granted.clone(), 1_700_000_000);
    let mut door = open_door(91);
    let mut coords = HostCoordinatorRegistry::default();
    host.sign_in(&mut door, &mut coords, 1, &cfg.issuer)
        .unwrap();
    let outcome = host
        .sign_out_with(SignOutOptions {
            end_session: true,
            post_logout_redirect_uri: None,
        })
        .unwrap();
    assert!(outcome.revoked);
    assert!(outcome.end_session_completed);
    assert_eq!(outcome.code, None);
    assert!(!host.has_tokens());
    assert_eq!(host.edge().events, vec!["revoke", "end_session"]);
    let launched = host.edge().seen_logout_urls.last().unwrap();
    assert!(launched.starts_with("https://idp.exact.example/logout?"));
    assert!(launched.contains("id_token_hint="), "{launched}");
    assert!(launched.contains("client_id=notes-app"), "{launched}");
    assert!(
        launched.contains("post_logout_redirect_uri=exactapp%3A%2F%2Fauth%2Fcb"),
        "{launched}"
    );
    assert!(launched.contains("state="), "{launched}");

    // Failed browser logout leaves local sign-out intact and reports code = Some("end_session").
    let mut fail_edge = TestOAuthEdge::new(&cfg.issuer);
    fail_edge.emit_id_token = true;
    fail_edge.fail_end_session = true;
    let mut fail_host =
        OAuthNativeHost::new(cfg.clone(), fail_edge, granted.clone(), 1_700_000_000);
    let mut door2 = open_door(92);
    fail_host
        .sign_in(&mut door2, &mut coords, 1, &cfg.issuer)
        .unwrap();
    let partial = fail_host
        .sign_out_with(SignOutOptions {
            end_session: true,
            post_logout_redirect_uri: None,
        })
        .unwrap();
    assert!(partial.revoked);
    assert!(!partial.end_session_completed);
    assert_eq!(partial.code.as_deref(), Some("end_session"));
    assert!(!fail_host.has_tokens());

    // Untrusted cross-origin end_session_endpoint fails closed without calling edge.end_session.
    cfg.end_session_endpoint = Some("https://evil.example/logout".into());
    let mut evil_edge = TestOAuthEdge::new(&cfg.issuer);
    evil_edge.emit_id_token = true;
    let mut evil_host = OAuthNativeHost::new(cfg.clone(), evil_edge, granted, 1_700_000_000);
    let mut door3 = open_door(93);
    evil_host
        .sign_in(&mut door3, &mut coords, 1, &cfg.issuer)
        .unwrap();
    assert!(matches!(
        evil_host.sign_out_with(SignOutOptions {
            end_session: true,
            post_logout_redirect_uri: None,
        }),
        Err(OAuthError::UngrantedOrigin(_))
    ));
    assert!(evil_host.edge().seen_logout_urls.is_empty());
    assert_eq!(evil_host.edge().revoked_count(), 1);
    assert!(!evil_host.has_tokens());
}

#[test]
fn seeded_account_switch_401_retry_rejects_session_changed_and_signed_out() {
    use crate::native::OAuthNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, ModuleDoor, PermissionState, SessionGrants};

    let origin = Origin::new("https", "idp.exact.example", 443);
    let granted = BTreeSet::from([origin.clone()]);
    let mut grants = SessionGrants::default();
    grants.url_origins.insert("net.fetch".into(), vec![origin]);
    let mut door = ModuleDoor::new(99, 1, Target::Ios, vec![schema()], grants, false).unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["protocol".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut coords = HostCoordinatorRegistry::default();
    let cfg = ProviderConfig {
        issuer: "https://idp.exact.example".into(),
        authorization_endpoint: "https://idp.exact.example/authorize".into(),
        token_endpoint: "https://idp.exact.example/token".into(),
        revocation_endpoint: Some("https://idp.exact.example/revoke".into()),
        end_session_endpoint: None,
        client_id: "notes-app".into(),
        redirect_uri: "exactapp://auth/cb".into(),
        require_rfc9207_iss: true,
        allow_lan_dev_http: false,
    };
    let mut host = OAuthNativeHost::new(
        cfg.clone(),
        TestOAuthEdge::new(&cfg.issuer),
        granted,
        1_700_000_000,
    );

    // Account A signs in; request captures login_a.
    host.sign_in(&mut door, &mut coords, 1, &cfg.issuer)
        .unwrap();
    let login_a = host.login_id().expect("login A id");
    // Refresh within the same login preserves login_a and allows retry with rotated bearer.
    let rotated = host
        .refresh_coalesced(&mut door, &mut coords, 1, None)
        .unwrap();
    assert_eq!(host.login_id(), Some(login_a));
    assert_eq!(
        host.authorize_retry_after_401(login_a).unwrap(),
        rotated["accessToken"].as_str().unwrap()
    );

    // Account A signs out: 401 retry rejects with SignedOut.
    host.sign_out().unwrap();
    assert_eq!(
        host.authorize_retry_after_401(login_a),
        Err(OAuthError::SignedOut)
    );

    // Account B signs in: Account A's 401 retry rejects with SessionChanged and never yields B's token.
    let tok_b = host
        .sign_in(&mut door, &mut coords, 1, &cfg.issuer)
        .unwrap();
    let login_b = host.login_id().expect("login B id");
    assert_ne!(login_a, login_b);
    assert_eq!(
        host.authorize_retry_after_401(login_a),
        Err(OAuthError::SessionChanged)
    );
    assert_eq!(
        host.authorize_retry_after_401(login_b).unwrap(),
        tok_b["accessToken"].as_str().unwrap()
    );
}

#[test]
fn regression_authorize_encodes_query_blocks_reserved_overrides_handles_fragments_and_clears_tokens_on_revoke_err(
) {
    use crate::native::OAuthNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, ModuleDoor, PermissionState, SessionGrants};

    let mut cfg = sample_config();
    cfg.authorization_endpoint = "https://idp.example/authorize#frag".into();
    cfg.end_session_endpoint = Some("https://idp.example/logout#end".into());
    cfg.redirect_uri = "https://app.example/cb?a=1&b=2".into();
    let origins = BTreeSet::from([Origin::new("https", "idp.example", 443)]);
    let mut client = OAuthClient::new(cfg.clone());

    let mut extra = BTreeMap::new();
    extra.insert(
        "login_hint".into(),
        "user@example.com&redirect_uri=https://evil.example/steal".into(),
    );
    let pending = client
        .begin_authorize(
            "state-1",
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
            Some("nonce-1"),
            &extra,
            &origins,
        )
        .unwrap();
    // Query must be placed BEFORE `#frag` and percent-encoded so `&` / `=` cannot inject params.
    let (before_frag, frag) = pending.authorize_url.split_once('#').unwrap();
    assert_eq!(frag, "frag");
    assert!(before_frag.contains("redirect_uri=https%3A%2F%2Fapp.example%2Fcb%3Fa%3D1%26b%3D2"));
    assert!(before_frag.contains(
        "login_hint=user%40example.com%26redirect_uri%3Dhttps%3A%2F%2Fevil.example%2Fsteal"
    ));
    assert!(!before_frag.contains("&redirect_uri=https://evil.example"));

    // Reserved parameter override via extra_params must be refused.
    for reserved in [
        "redirect_uri",
        "client_id",
        "state",
        "code_challenge",
        "code_challenge_method",
        "response_type",
        "nonce",
    ] {
        let bad = BTreeMap::from([(reserved.into(), "evil".into())]);
        assert!(
            matches!(
                client.begin_authorize(
                    "state-2",
                    "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
                    None,
                    &bad,
                    &origins,
                ),
                Err(OAuthError::InvalidPkce(_))
            ),
            "reserved extra_param `{reserved}` must be rejected"
        );
    }

    // build_logout_url must insert query parameters before `#end`.
    client.complete_revocation(true).unwrap();
    let logout = client
        .build_logout_url("https://app.example/done?x=1", None, "st-log", &origins)
        .unwrap()
        .unwrap();
    let (logout_before, logout_frag) = logout.split_once('#').unwrap();
    assert_eq!(logout_frag, "end");
    assert!(logout_before.contains("state=st-log"));

    // Native sign_out_with must clear local tokens even when remote revoke_token fails.
    struct FailingRevokeEdge(TestOAuthEdge);
    impl OAuthEdge for FailingRevokeEdge {
        fn exchange_code(
            &mut self,
            a: &str,
            v: &str,
            s: &str,
            now: i64,
        ) -> Result<(BTreeMap<String, String>, TokenSet), OAuthError> {
            self.0.exchange_code(a, v, s, now)
        }
        fn exchange_refresh(
            &mut self,
            ep: &str,
            rt: &str,
            now: i64,
        ) -> Result<TokenSet, OAuthError> {
            self.0.exchange_refresh(ep, rt, now)
        }
        fn revoke_token(&mut self, _ep: &str, _tok: &str) -> Result<(), OAuthError> {
            Err(OAuthError::RevocationFailed("network down".into()))
        }
        fn destroy(&mut self) {
            self.0.destroy();
        }
    }

    let origin = Origin::new("https", "idp.example", 443);
    let mut grants = SessionGrants::default();
    grants
        .url_origins
        .insert("net.fetch".into(), vec![origin.clone()]);
    let mut door = ModuleDoor::new(91, 1, Target::Ios, vec![schema()], grants, false).unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["protocol".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut coords = HostCoordinatorRegistry::default();
    let mut host = OAuthNativeHost::new(
        cfg.clone(),
        FailingRevokeEdge(TestOAuthEdge::new(&cfg.issuer)),
        BTreeSet::from([origin]),
        1_700_000_000,
    );
    host.sign_in(&mut door, &mut coords, 1, &cfg.issuer)
        .unwrap();
    assert!(host.has_tokens());
    assert!(matches!(
        host.sign_out(),
        Err(OAuthError::RevocationFailed(_))
    ));
    assert!(
        !host.has_tokens(),
        "local tokens must be cleared even when remote revocation fails"
    );
    assert_eq!(host.login_id(), None);
}
