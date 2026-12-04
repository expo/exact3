use super::*;
use std::collections::BTreeMap;
use std::sync::Mutex;

struct MemSecretStore {
    entries: Mutex<BTreeMap<String, String>>,
}

impl MemSecretStore {
    fn new() -> Self {
        Self {
            entries: Mutex::new(BTreeMap::new()),
        }
    }
}

impl ProtectedSecretStore for MemSecretStore {
    fn read_secret(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.entries.lock().unwrap().get(key).cloned())
    }

    fn write_secret(&self, key: &str, value: Option<&str>) -> Result<(), String> {
        let mut map = self.entries.lock().unwrap();
        match value {
            Some(v) => {
                map.insert(key.into(), v.into());
            }
            None => {
                map.remove(key);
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

fn memory_store() -> MemSecretStore {
    MemSecretStore::new()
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
