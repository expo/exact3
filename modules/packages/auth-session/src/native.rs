//! Session-scoped native host adapter for `@exact/auth-session`
//! (LLP 1209.003 D1 row 1, LLP 1172.008 E2/E3/E7/E12).
//!
//! Enforces HTTPS/loopback authorization URLs, redirect callback allowlists, CSRF state
//! correlation, single active interactive presentation per session, and deterministic
//! cancellation + loopback socket teardown on `destroy()`.
#![forbid(unsafe_code)]

use crate::{AuthSessionError, AuthSessionRequest, AuthSessionResult, PACKAGE_ID};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::{CallContext, CallOrigin, DoorError, ModuleDoor};
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, BTreeSet};

/// Thin host browser-sheet edge injected into `AuthSessionNativeHost`.
/// Platform bridges (`ASWebAuthenticationSession`, Android Auth Tab / Custom Tabs, Web popup)
/// implement the same contract behind `ModuleDoor`.
pub trait AuthSessionEdge: Send {
    fn launch_sheet(
        &mut self,
        request_id: u64,
        req: &AuthSessionRequest,
        ctx: &CallContext,
    ) -> Result<String, AuthSessionError>;
    fn cancel_active(&mut self, request_id: u64);
    fn destroy(&mut self);
    fn is_destroyed(&self) -> bool;
}

/// Honest refusal edge used when no platform browser-sheet bridge is bound (LLP 1172.008 E12).
#[derive(Default)]
pub struct UnboundAuthSessionEdge {
    destroyed: bool,
}

impl AuthSessionEdge for UnboundAuthSessionEdge {
    fn launch_sheet(
        &mut self,
        _request_id: u64,
        _req: &AuthSessionRequest,
        _ctx: &CallContext,
    ) -> Result<String, AuthSessionError> {
        if self.destroyed {
            return Err(AuthSessionError::Destroyed);
        }
        Err(AuthSessionError::Unavailable(
            "no platform auth-session browser bridge bound".into(),
        ))
    }

    fn cancel_active(&mut self, _request_id: u64) {}

    fn destroy(&mut self) {
        self.destroyed = true;
    }

    fn is_destroyed(&self) -> bool {
        self.destroyed
    }
}

/// Session-scoped native host for `@exact/auth-session` executing behind `ModuleDoor` (`Binding::Real`).
/// The host holds the session's `auth.callback` grants and refuses a request before the
/// platform sheet is launched, so an invalid URL or ungranted callback never reaches the edge.
pub struct AuthSessionNativeHost<E: AuthSessionEdge> {
    edge: E,
    granted_callbacks: BTreeSet<String>,
    in_flight_request: Option<u64>,
    last_result: Option<AuthSessionResult>,
}

impl<E: AuthSessionEdge> AuthSessionNativeHost<E> {
    pub fn new(edge: E, granted_callbacks: BTreeSet<String>) -> Self {
        Self {
            edge,
            granted_callbacks,
            in_flight_request: None,
            last_result: None,
        }
    }

    pub fn edge(&self) -> &E {
        &self.edge
    }

    pub fn is_destroyed(&self) -> bool {
        self.edge.is_destroyed()
    }

    pub fn last_result(&self) -> Option<&AuthSessionResult> {
        self.last_result.as_ref()
    }

    /// Executes `openAuthSession` through `ModuleDoor` (enforces `auth.callback` grant,
    /// user activation, foreground, single-sheet `Busy` contention, URL/callback validation,
    /// and CSRF `state` verification).
    #[allow(clippy::too_many_arguments)]
    pub fn open_auth_session(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        user_activation: bool,
        foreground: bool,
        req: &AuthSessionRequest,
    ) -> Result<Json, DoorError> {
        let args = BTreeMap::from([
            ("url".into(), json!(req.auth_url)),
            ("callback".into(), json!(req.callback_url)),
            ("state".into(), json!(req.state)),
            ("ephemeral".into(), json!(req.ephemeral)),
        ]);
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            "openAuthSession",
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
                resource: "auth-sheet".into(),
            });
        }
        crate::validate_request(req, &self.granted_callbacks, &ctx)
            .map_err(|err| map_auth_error(err, door, coords, ctx.request_id))?;
        self.in_flight_request = Some(ctx.request_id);
        let outcome = self.edge.launch_sheet(ctx.request_id, req, &ctx);
        self.in_flight_request = None;

        match outcome {
            Ok(callback_url) => {
                let verified =
                    crate::verify_callback_redirect(&req.callback_url, &req.state, &callback_url)
                        .map_err(|err| map_auth_error(err, door, coords, ctx.request_id))?;
                self.last_result = Some(verified);
                let value = json!({
                    "callbackUrl": callback_url,
                    "ephemeral": req.ephemeral,
                });
                door.deliver_reply(coords, ctx.request_id, &Ok(value.clone()))?;
                Ok(value)
            }
            Err(err) => Err(map_auth_error(err, door, coords, ctx.request_id)),
        }
    }

    /// Cancels any active session sheet, releases loopback sockets, and destroys the door.
    pub fn destroy(&mut self, door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry) {
        if let Some(req_id) = self.in_flight_request.take() {
            self.edge.cancel_active(req_id);
        }
        self.edge.destroy();
        door.destroy(coords);
    }

    /// Runs the canonical `@exact/auth-session` scenario for L0/L1/Real door-alphabet trace parity (E12).
    pub fn run_canonical_scenario(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
    ) -> Result<Json, DoorError> {
        let req = AuthSessionRequest {
            auth_url: "https://auth.exact.example/authorize".into(),
            callback_url: "exactapp://auth/callback".into(),
            state: "csrf-state-canonical-01".into(),
            ephemeral: true,
        };
        let result = self.open_auth_session(door, coords, 1, true, true, &req)?;
        self.destroy(door, coords);
        Ok(result)
    }
}

fn map_auth_error(
    err: AuthSessionError,
    door: &mut ModuleDoor,
    coords: &mut HostCoordinatorRegistry,
    request_id: u64,
) -> DoorError {
    let code = match &err {
        AuthSessionError::Busy => "Busy",
        AuthSessionError::Cancelled => "Cancelled",
        AuthSessionError::GrantDenied(_) => "GrantDenied",
        AuthSessionError::StateMismatch { .. } => "StateMismatch",
        AuthSessionError::CallbackMismatch { .. } => "CallbackMismatch",
        AuthSessionError::InvalidUrl(_) => "InvalidUrl",
        AuthSessionError::UserActivationRequired => "UserActivationRequired",
        AuthSessionError::Destroyed => "SessionDestroyed",
        AuthSessionError::Unavailable(_) => "Unavailable",
        AuthSessionError::Loopback(_) => "LoopbackError",
    };
    let _ = door.deliver_reply(coords, request_id, &Err(code.into()));
    DoorError::Custom {
        code: code.into(),
        message: format!("{err:?}"),
    }
}
