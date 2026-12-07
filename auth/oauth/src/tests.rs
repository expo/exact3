use super::*;
use exact_secrets::OAuthMemoryStore;

fn settings() -> AuthConfig {
    AuthConfig {
        issuer: "https://issuer.test".into(),
        authorization_endpoint: "https://issuer.test/authorize".into(),
        token_endpoint: "https://issuer.test/token".into(),
        client_id: "fixture".into(),
        scopes: Vec::new(),
        callback_uri: "fixture://login/callback".into(),
        access_secret: "auth.access".into(),
    }
}

struct Reply;

impl TokenTransport for Reply {
    fn exchange(&self, _: &Url, _: &str) -> Result<crate::TokenResponse, AuthError> {
        crate::TokenResponse::from_json(
            br#"{"access_token":"fixture-access","token_type":"Bearer","subject":"alice","issuer":"https://issuer.test"}"#,
        )
    }
}

fn expect_state_refusal(result: Result<AuthOutcome, AuthError>) -> Result<(), &'static str> {
    match result {
        Err(AuthError::StateMismatch) => Ok(()),
        Ok(_) => Err("wrong-state callback was accepted"),
        Err(_) => Err("wrong-state callback failed for another reason"),
    }
}

#[test]
fn seeded_skips_state_check() {
    let backend = OAuthMemoryStore::new();
    let config = settings();
    let mut checked = AuthSessionController::new(config.clone(), &backend, Reply).unwrap();
    let mut seeded = AuthSessionController::new(config, &backend, Reply).unwrap();
    let check = checked.begin_sign_in().unwrap();
    let seed = seeded.begin_sign_in().unwrap();
    let callback = "fixture://login/callback?state=incorrect-state&code=fixture-code";
    expect_state_refusal(checked.complete_callback(check.nonce_generation, callback)).unwrap();
    let result = seeded.complete_callback_with(seed.nonce_generation, callback, |_, _| true);
    assert_eq!(
        expect_state_refusal(result),
        Err("wrong-state callback was accepted")
    );
    assert_eq!(seeded.snapshot().subject, "alice");
}

#[path = "tests/expiry.rs"]
mod expiry;

#[path = "tests/refresh.rs"]
mod refresh;
