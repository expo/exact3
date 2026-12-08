use super::*;
use exact_secrets::desktop::{DesktopPlatform, OsStoreProbe, SecretScope};
use std::collections::BTreeMap;
use std::sync::Mutex;

struct MemOsBackend {
    entries: Mutex<BTreeMap<String, String>>,
}

impl MemOsBackend {
    fn new() -> Self {
        Self {
            entries: Mutex::new(BTreeMap::new()),
        }
    }
}

impl OsCredentialBackend for MemOsBackend {
    fn platform(&self) -> DesktopPlatform {
        DesktopPlatform::AppleKeychain
    }

    fn probe(&self) -> OsStoreProbe {
        OsStoreProbe::Available
    }

    fn read_target(&self, target_name: &str) -> Result<Option<String>, SecretStoreError> {
        Ok(self.entries.lock().unwrap().get(target_name).cloned())
    }

    fn write_target(&self, target_name: &str, value: Option<&str>) -> Result<(), SecretStoreError> {
        let mut map = self.entries.lock().unwrap();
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

struct TestEvaluator {
    caps: LocalAuthCapabilities,
    prompt_ok: bool,
}

impl AuthEvaluator for TestEvaluator {
    fn capabilities(&self) -> LocalAuthCapabilities {
        self.caps.clone()
    }

    fn evaluate_prompt(
        &self,
        _reason: &str,
        _require_strong_for_secret: bool,
        _ctx: &CallContext,
    ) -> Result<(), LocalAuthError> {
        if self.prompt_ok {
            Ok(())
        } else {
            Err(LocalAuthError::UserCancelled)
        }
    }
}

fn fg_user_ctx() -> CallContext {
    CallContext {
        session_id: 1,
        generation: 1,
        owner: 1,
        request_id: 1,
        origin: CallOrigin::UserGesture,
        user_activation: true,
        foreground: true,
        parent_lease: None,
        presentation_id: None,
    }
}

fn memory_store() -> DesktopSecretStore<MemOsBackend> {
    DesktopSecretStore::new(
        SecretScope {
            app_id: "app.example".into(),
            drive_scope: Some("session-1".into()),
            app_group: None,
        },
        MemOsBackend::new(),
        None,
    )
    .unwrap()
}

#[test]
fn strong_class3_local_auth_pairs_with_scoped_secret_keep() {
    schema().validate().unwrap();
    let eval = TestEvaluator {
        caps: LocalAuthCapabilities::evaluate(
            BiometricStrength::StrongClass3,
            true,
            EvaluationEnvironment::Device,
        ),
        prompt_ok: true,
    };
    assert!(eval.caps.can_protect_secrets);

    let svc = LocalAuthService::new(eval, memory_store());
    let ctx = fg_user_ctx();
    svc.authenticate("Unlock account", &ctx).unwrap();
    svc.protect_secret("refresh-key", "secret-val-9", "Save key", &ctx)
        .unwrap();
    assert_eq!(
        svc.unprotect_secret("refresh-key", "Read key", &ctx)
            .unwrap(),
        "secret-val-9"
    );
}

#[test]
fn seeded_refuses_weak_class2_background_calls_and_cancelled_prompt() {
    let weak_eval = TestEvaluator {
        caps: LocalAuthCapabilities::evaluate(
            BiometricStrength::WeakClass2,
            false,
            EvaluationEnvironment::Device,
        ),
        prompt_ok: true,
    };
    assert!(!weak_eval.caps.can_protect_secrets);
    let weak_svc = LocalAuthService::new(weak_eval, memory_store());
    assert_eq!(
        weak_svc.protect_secret("k", "v", "Save", &fg_user_ctx()),
        Err(LocalAuthError::WeakBiometryRefused)
    );

    let mut bg = fg_user_ctx();
    bg.foreground = false;
    assert_eq!(
        weak_svc.authenticate("Unlock", &bg),
        Err(LocalAuthError::ForegroundRequired)
    );

    let cancel_eval = TestEvaluator {
        caps: LocalAuthCapabilities::evaluate(
            BiometricStrength::StrongClass3,
            true,
            EvaluationEnvironment::Device,
        ),
        prompt_ok: false,
    };
    let cancel_svc = LocalAuthService::new(cancel_eval, memory_store());
    assert_eq!(
        cancel_svc.protect_secret("k", "v", "Save", &fg_user_ctx()),
        Err(LocalAuthError::UserCancelled)
    );
}

#[test]
fn native_local_auth_host_matches_l1_parity_enforces_web_refusal_and_isolates_sessions() {
    use crate::native::{LocalAuthEdge, LocalAuthNativeHost, UnboundLocalAuthEdge};
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{
        Binding, CallOrigin, DoorError, ModuleDoor, PermissionState, SessionGrants,
    };
    use exact_module_doubles::{compare_door_traces, L0Interpreter, L1SessionHost};
    use std::collections::{BTreeMap, BTreeSet};

    struct TestLocalAuthEdge {
        capabilities: LocalAuthCapabilities,
        outcome: Result<(), LocalAuthError>,
        invalidated: bool,
    }

    impl TestLocalAuthEdge {
        fn new(
            biometry: BiometricStrength,
            device_passcode_set: bool,
            environment: EvaluationEnvironment,
        ) -> Self {
            Self {
                capabilities: LocalAuthCapabilities::evaluate(
                    biometry,
                    device_passcode_set,
                    environment,
                ),
                outcome: Ok(()),
                invalidated: false,
            }
        }

        fn with_outcome(mut self, outcome: Result<(), LocalAuthError>) -> Self {
            self.outcome = outcome;
            self
        }
    }

    impl AuthEvaluator for TestLocalAuthEdge {
        fn capabilities(&self) -> LocalAuthCapabilities {
            self.capabilities.clone()
        }

        fn evaluate_prompt(
            &self,
            reason: &str,
            _require_strong_for_secret: bool,
            ctx: &CallContext,
        ) -> Result<(), LocalAuthError> {
            if self.invalidated {
                return Err(LocalAuthError::UserCancelled);
            }
            if !ctx.foreground {
                return Err(LocalAuthError::ForegroundRequired);
            }
            if !ctx.user_activation && ctx.origin != CallOrigin::UserGesture {
                return Err(LocalAuthError::UserActivationRequired);
            }
            if reason.trim().is_empty() {
                return Err(LocalAuthError::UserCancelled);
            }
            self.outcome.clone()
        }
    }

    impl LocalAuthEdge for TestLocalAuthEdge {
        fn invalidate(&mut self) {
            self.invalidated = true;
        }

        fn is_invalidated(&self) -> bool {
            self.invalidated
        }
    }

    let l0 = L0Interpreter::new(schema());
    assert!(l0.evaluate_operation("canAuthenticate").is_ok());
    assert!(l0.evaluate_operation("authenticate").is_ok());

    let make_door = |session_id: u64, target: Target, binding: Binding| {
        let mut grants = SessionGrants::default();
        grants.capabilities.insert("local-auth".into());
        let mut door =
            ModuleDoor::new(session_id, 1, target, vec![schema()], grants, false).unwrap();
        door.bind_package(
            PACKAGE_ID,
            "default",
            binding,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        door
    };

    // Canonical scenario under Binding::Double (L1SessionHost).
    let mut coords_d = HostCoordinatorRegistry::default();
    let mut door_d = make_door(1, Target::Ios, Binding::Double);
    let mut l1 = L1SessionHost::new(PACKAGE_ID, "default", Binding::Double, LocalAuthReducer);
    l1.call(
        &mut door_d,
        &mut coords_d,
        "canAuthenticate",
        BTreeMap::new(),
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
        "authenticate",
        BTreeMap::from([("reason".into(), json!("Unlock your notes"))]),
        1,
        CallOrigin::UserGesture,
        true,
        true,
        None,
    )
    .unwrap();
    door_d.destroy(&mut coords_d);

    // Canonical scenario under Binding::Real (LocalAuthNativeHost).
    let mut coords_r = HostCoordinatorRegistry::default();
    let mut door_r = make_door(2, Target::Ios, Binding::Real);
    let mut native = LocalAuthNativeHost::new(TestLocalAuthEdge::new(
        BiometricStrength::StrongClass3,
        true,
        EvaluationEnvironment::Device,
    ));
    let (caps, ok) = native
        .run_canonical_scenario(&mut door_r, &mut coords_r)
        .unwrap();
    assert_eq!(caps["biometry"], "strong-class3");
    assert_eq!(caps["canProtectSecrets"], true);
    assert_eq!(ok, json!(true));
    assert!(native.is_destroyed());
    compare_door_traces(door_d.trace(), door_r.trace()).unwrap();

    // Two sessions never share cached unlock state; destroying A leaves B operational.
    let mut coords_a = HostCoordinatorRegistry::default();
    let mut coords_b = HostCoordinatorRegistry::default();
    let mut door_a = make_door(10, Target::Ios, Binding::Real);
    let mut door_b = make_door(11, Target::Android, Binding::Real);
    let mut host_a = LocalAuthNativeHost::new(TestLocalAuthEdge::new(
        BiometricStrength::StrongClass3,
        true,
        EvaluationEnvironment::Device,
    ));
    let mut host_b = LocalAuthNativeHost::new(
        TestLocalAuthEdge::new(
            BiometricStrength::StrongClass3,
            true,
            EvaluationEnvironment::Device,
        )
        .with_outcome(Err(LocalAuthError::BiometryLockedOut)),
    );

    assert_eq!(
        host_a
            .authenticate(&mut door_a, &mut coords_a, 1, true, true, "Unlock A")
            .unwrap(),
        json!(true)
    );
    assert_eq!(host_a.authenticated_count(), 1);
    assert_eq!(host_b.authenticated_count(), 0);
    assert!(matches!(
        host_b.authenticate(&mut door_b, &mut coords_b, 1, true, true, "Unlock B"),
        Err(DoorError::Custom { code, .. }) if code == "BiometryLockedOut"
    ));

    host_a.destroy(&mut door_a, &mut coords_a);
    assert!(matches!(
        host_a.can_authenticate(&mut door_a, &mut coords_a, 1),
        Err(DoorError::SessionDestroyed { session_id: 10 })
    ));
    assert!(host_b
        .can_authenticate(&mut door_b, &mut coords_b, 1)
        .is_ok());
    host_b.destroy(&mut door_b, &mut coords_b);

    // Seeded: Target::Web Binding::Real refuses without fallback; Binding::Double sees DeclaredRefusal.
    let mut grants_web = SessionGrants::default();
    grants_web.capabilities.insert("local-auth".into());
    let mut door_web_real = ModuleDoor::new(
        20,
        1,
        Target::Web,
        vec![schema()],
        grants_web.clone(),
        false,
    )
    .unwrap();
    assert!(matches!(
        door_web_real.bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        ),
        Err(DoorError::ProviderFallbackRefused { .. })
    ));

    let mut coords_web = HostCoordinatorRegistry::default();
    let mut door_web_dbl =
        ModuleDoor::new(21, 1, Target::Web, vec![schema()], grants_web, false).unwrap();
    door_web_dbl
        .bind_package(
            PACKAGE_ID,
            "default",
            Binding::Double,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
    let mut web_host = LocalAuthNativeHost::new(UnboundLocalAuthEdge::default());
    assert!(matches!(
        web_host.can_authenticate(&mut door_web_dbl, &mut coords_web, 1),
        Err(DoorError::DeclaredRefusal { .. })
    ));

    // Unbound production edge honestly refuses without fabricating unlock approval.
    let mut coords_u = HostCoordinatorRegistry::default();
    let mut door_u = make_door(22, Target::Ios, Binding::Real);
    let mut unbound = LocalAuthNativeHost::new(UnboundLocalAuthEdge::default());
    assert!(matches!(
        unbound.authenticate(&mut door_u, &mut coords_u, 1, true, true, "Unlock"),
        Err(DoorError::Custom { code, .. }) if code == "Unavailable"
    ));
}
