//! Session-scoped native host adapter for `@exact/sign-in`
//! (LLP 1209.003 D1 row 3, LLP 1172.008 E2/E3/E7/E12).
//!
//! Enforces per-provider capability slices (`apple` and `google`), SHA-256 nonce binding,
//! client-ID allowlists, credential revocation fencing, and deterministic `destroy()` teardown.
#![forbid(unsafe_code)]

use crate::{
    authorize_request, verify_assertion_nonce, AppleCredentialState, SignInAssertion, SignInError,
    SignInProvider, PACKAGE_ID,
};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::{CallOrigin, DoorError, ModuleDoor};
use exact_module_schema::Target;
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, BTreeSet};

/// Thin native sign-in sheet edge injected into `SignInNativeHost`.
pub trait SignInEdge: Send {
    fn present_apple(
        &mut self,
        client_id: &str,
        hashed_nonce: &str,
    ) -> Result<SignInAssertion, SignInError>;
    fn apple_credential_state(&self, user_id: &str) -> AppleCredentialState;
    fn present_google(
        &mut self,
        client_id: &str,
        hashed_nonce: &str,
    ) -> Result<SignInAssertion, SignInError>;
    fn revoke_user(&mut self, user_id: &str);
    fn destroy(&mut self);
    fn is_destroyed(&self) -> bool;
}

/// Honest refusal edge used when no platform sign-in bridge is bound (LLP 1172.008 E12).
#[derive(Default)]
pub struct UnboundSignInEdge {
    destroyed: bool,
}

impl SignInEdge for UnboundSignInEdge {
    fn present_apple(
        &mut self,
        _client_id: &str,
        _hashed_nonce: &str,
    ) -> Result<SignInAssertion, SignInError> {
        Err(SignInError::Unavailable(
            "no platform Apple sign-in bridge bound".into(),
        ))
    }

    fn apple_credential_state(&self, _user_id: &str) -> AppleCredentialState {
        AppleCredentialState::NotFound
    }

    fn present_google(
        &mut self,
        _client_id: &str,
        _hashed_nonce: &str,
    ) -> Result<SignInAssertion, SignInError> {
        Err(SignInError::Unavailable(
            "no platform Google sign-in bridge bound".into(),
        ))
    }

    fn revoke_user(&mut self, _user_id: &str) {}

    fn destroy(&mut self) {
        self.destroyed = true;
    }

    fn is_destroyed(&self) -> bool {
        self.destroyed
    }
}

/// Session-scoped native host for `@exact/sign-in` executing behind `ModuleDoor` (`Binding::Real`).
pub struct SignInNativeHost<E: SignInEdge> {
    edge: E,
    apple_client_id: String,
    google_client_id: String,
    granted_client_ids: BTreeSet<String>,
    signed_out_users: BTreeSet<String>,
}

impl<E: SignInEdge> SignInNativeHost<E> {
    pub fn new(
        edge: E,
        apple_client_id: impl Into<String>,
        google_client_id: impl Into<String>,
        granted_client_ids: BTreeSet<String>,
    ) -> Self {
        Self {
            edge,
            apple_client_id: apple_client_id.into(),
            google_client_id: google_client_id.into(),
            granted_client_ids,
            signed_out_users: BTreeSet::new(),
        }
    }

    pub fn is_destroyed(&self) -> bool {
        self.edge.is_destroyed()
    }

    /// Fences a signed-out/revoked subject so subsequent credential queries reflect revocation.
    pub fn revoke_credential(&mut self, user_id: &str) {
        self.signed_out_users.insert(user_id.to_string());
        self.edge.revoke_user(user_id);
    }

    pub fn sign_in_with_apple(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        user_activation: bool,
        foreground: bool,
        raw_nonce: &str,
    ) -> Result<Json, DoorError> {
        let target = door.target;
        let args = BTreeMap::from([("nonce".into(), json!(raw_nonce))]);
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            "signInWithApple",
            &args,
            owner,
            if user_activation {
                CallOrigin::UserGesture
            } else {
                CallOrigin::App
            },
            user_activation,
            foreground,
            false,
            None,
            None,
        )?;
        if !matches!(admission, Admission::Acquired(_) | Admission::Inherited(_)) {
            door.cancel_call(coords, ctx.request_id);
            return Err(DoorError::Busy {
                resource: "apple-sheet".into(),
            });
        }
        self.complete_sign_in(
            door,
            coords,
            ctx.request_id,
            SignInProvider::Apple,
            target,
            raw_nonce,
        )
    }

    pub fn get_apple_credential_state(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        user_id: &str,
    ) -> Result<Json, DoorError> {
        let args = BTreeMap::from([("userId".into(), json!(user_id))]);
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            "getAppleCredentialState",
            &args,
            owner,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )?;
        if !matches!(admission, Admission::Acquired(_) | Admission::Inherited(_)) {
            door.cancel_call(coords, ctx.request_id);
            return Err(DoorError::Busy {
                resource: "apple-sheet".into(),
            });
        }
        let state = if self.signed_out_users.contains(user_id) {
            AppleCredentialState::Revoked
        } else {
            self.edge.apple_credential_state(user_id)
        };
        let value = json!(match state {
            AppleCredentialState::Authorized => "authorized",
            AppleCredentialState::Revoked => "revoked",
            AppleCredentialState::NotFound => "not-found",
            AppleCredentialState::Transferred => "transferred",
        });
        door.deliver_reply(coords, ctx.request_id, &Ok(value.clone()))?;
        Ok(value)
    }

    pub fn sign_in_with_google(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        user_activation: bool,
        foreground: bool,
        raw_nonce: &str,
    ) -> Result<Json, DoorError> {
        let target = door.target;
        let args = BTreeMap::from([("nonce".into(), json!(raw_nonce))]);
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            "signInWithGoogle",
            &args,
            owner,
            if user_activation {
                CallOrigin::UserGesture
            } else {
                CallOrigin::App
            },
            user_activation,
            foreground,
            false,
            None,
            None,
        )?;
        if !matches!(admission, Admission::Acquired(_) | Admission::Inherited(_)) {
            door.cancel_call(coords, ctx.request_id);
            return Err(DoorError::Busy {
                resource: "google-sheet".into(),
            });
        }
        self.complete_sign_in(
            door,
            coords,
            ctx.request_id,
            SignInProvider::Google,
            target,
            raw_nonce,
        )
    }

    fn complete_sign_in(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        request_id: u64,
        provider: SignInProvider,
        target: Target,
        raw_nonce: &str,
    ) -> Result<Json, DoorError> {
        let client_id = match provider {
            SignInProvider::Apple => self.apple_client_id.clone(),
            SignInProvider::Google => self.google_client_id.clone(),
        };
        let hashed = authorize_request(
            provider,
            target,
            &client_id,
            raw_nonce,
            &self.granted_client_ids,
        )
        .map_err(|err| map_signin_error(err, door, coords, request_id))?;
        let assertion = match provider {
            SignInProvider::Apple => self.edge.present_apple(&client_id, &hashed),
            SignInProvider::Google => self.edge.present_google(&client_id, &hashed),
        }
        .map_err(|err| map_signin_error(err, door, coords, request_id))?;

        verify_assertion_nonce(raw_nonce, &assertion)
            .map_err(|err| map_signin_error(err, door, coords, request_id))?;
        self.signed_out_users.remove(&assertion.user_id);

        let provider_str = match assertion.provider {
            SignInProvider::Apple => "apple",
            SignInProvider::Google => "google",
        };
        let value = json!({
            "provider": provider_str,
            "identityToken": assertion.identity_token,
            "userId": assertion.user_id,
        });
        door.deliver_reply(coords, request_id, &Ok(value.clone()))?;
        Ok(value)
    }

    pub fn destroy(&mut self, door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry) {
        self.signed_out_users.clear();
        self.edge.destroy();
        door.destroy(coords);
    }

    /// Runs the canonical Apple + Google scenario for L0/L1/Real door-alphabet trace parity (E12).
    pub fn run_canonical_scenario(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
    ) -> Result<(Json, Json, Json), DoorError> {
        let apple =
            self.sign_in_with_apple(door, coords, 1, true, true, "fresh-apple-nonce-0123456789")?;
        let uid = apple["userId"]
            .as_str()
            .unwrap_or("apple-user-001")
            .to_string();
        let state = self.get_apple_credential_state(door, coords, 1, &uid)?;
        let google =
            self.sign_in_with_google(door, coords, 1, true, true, "fresh-google-nonce-0123456789")?;
        self.destroy(door, coords);
        Ok((apple, state, google))
    }
}

fn map_signin_error(
    err: SignInError,
    door: &mut ModuleDoor,
    coords: &mut HostCoordinatorRegistry,
    request_id: u64,
) -> DoorError {
    let code = match &err {
        SignInError::NonceMismatch => "NonceMismatch",
        SignInError::InvalidNonce => "InvalidNonce",
        SignInError::ClientIdGrantDenied { .. } => "ClientIdGrantDenied",
        SignInError::Unavailable(_) => "Unavailable",
        SignInError::UnsupportedOnTarget(_) => "UnsupportedOnTarget",
    };
    let _ = door.deliver_reply(coords, request_id, &Err(code.into()));
    DoorError::Custom {
        code: code.into(),
        message: format!("{err:?}"),
    }
}
